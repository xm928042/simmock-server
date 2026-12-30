use std::collections::BTreeSet;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde_json::{json, Value};
use simmock_protocol::EnvVariableSpec;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{
    audit_snapshot_aad, contains_redacted_placeholder, detect_truncated_fields,
    is_audit_entry_restorable, normalize_audit_action_verb, record_audit_log, AuditLogEntry,
    AUDIT_SNAPSHOT_CRYPTO_DOMAIN, RESTORABLE_TARGET_TYPES,
};
use crate::auth::{
    authorize_project_access, resolve_project, validate_project_code, AuthPrincipal,
    ProjectRecord, ProjectRole,
};
use crate::bank::validate_env_scope;
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::apis::{
    api_audit_snapshot, compute_api_hash, validate_api_name, validate_api_path,
    validate_match_type, validate_method, validate_protocol, ApiRecord,
};
use crate::routers::directories::{
    acquire_directory_tree_lock, compute_directory_hash, directory_audit_snapshot,
    normalize_directory_path, validate_directory_name, DirectoryRecord,
};
use crate::routers::environments::{
    compute_env_hash, decrypt_env_secrets_map, encrypt_env_secrets_map, env_scope_str,
    environment_audit_snapshot, parse_variables_json, row_to_dto,
    validate_and_sanitize_env_variables, validate_env_name, validate_env_slug, EnvironmentRow,
};
use crate::routers::examples::{
    example_audit_snapshot, lock_api_in_project, next_version_number, trim_example_versions,
    ExampleRecord, ExampleSnapshot,
};
use crate::routers::projects::project_audit_snapshot;
use crate::routers::{
    escape_like_pattern, extract_uuid_prefix_filter, is_foreign_key_violation, parse_uuid_param,
    push_uuid_filter, unique_violation_constraint, validate_max_chars, RequestContext, UuidFilter,
};

#[derive(Debug, Clone, FromRow)]
struct AuditLogRow {
    id: Uuid,
    project_id: Option<Uuid>,
    actor_type: String,
    actor_id: Option<Uuid>,
    actor_label: String,
    action: String,
    target_type: String,
    target_id: Option<String>,
    detail: Value,
    request_id: Option<String>,
    client_ip: Option<String>,
    created_at: DateTime<Utc>,
    snapshot_before: Option<Value>,
    snapshot_after: Option<Value>,
    has_snapshot_before_raw: bool,
}

#[derive(Debug, Clone, FromRow)]
struct AuditLogRestoreRow {
    id: Uuid,
    project_id: Option<Uuid>,
    action: String,
    target_type: String,
    target_id: Option<String>,
    detail: Value,
    snapshot_before: Option<Value>,
    snapshot_before_raw: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
struct AuditLogSummaryRow {
    id: Uuid,
    project_id: Option<Uuid>,
    actor_type: String,
    actor_id: Option<Uuid>,
    actor_label: String,
    action: String,
    target_type: String,
    target_id: Option<String>,
    detail: Value,
    request_id: Option<String>,
    client_ip: Option<String>,
    created_at: DateTime<Utc>,
    has_snapshots: bool,
    resource_name: Option<String>,
    can_restore: bool,
}

#[derive(Debug, Clone, Serialize)]
struct AuditLogResponseItem {
    id: Uuid,
    project_id: Option<Uuid>,
    actor_type: String,
    actor_id: Option<Uuid>,
    actor_label: String,
    action: String,
    target_type: String,
    target_id: Option<String>,
    detail: Value,
    request_id: Option<String>,
    client_ip: Option<String>,
    created_at: DateTime<Utc>,
    snapshot_before: Option<Value>,
    snapshot_after: Option<Value>,
    has_snapshots: bool,
    resource_name: Option<String>,
    can_restore: bool,
    ai_step_id: Option<String>,
    ai_actor: Option<String>,
}

fn extract_audit_resource_name(
    target_type: &str,
    target_id: Option<&str>,
    detail: &Value,
    snapshot_before: Option<&Value>,
    snapshot_after: Option<&Value>,
) -> Option<String> {
    let pick_str = |key: &str| -> Option<String> {
        for src in [Some(detail), snapshot_after, snapshot_before]
            .into_iter()
            .flatten()
        {
            if let Some(s) = src.get(key).and_then(Value::as_str) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    };

    if target_type == "api" {
        if let (Some(method), Some(path)) = (pick_str("method"), pick_str("path")) {
            return Some(format!("{method} {path}"));
        }
        if let Some(name) = pick_str("name") {
            return Some(name);
        }
    }
    if target_type == "environment" {
        match (pick_str("name"), pick_str("slug")) {
            (Some(name), Some(slug)) if name != slug => return Some(format!("{name} ({slug})")),
            (Some(name), _) => return Some(name),
            (None, Some(slug)) => return Some(slug),
            _ => {}
        }
    }
    pick_str("name")
        .or_else(|| pick_str("path"))
        .or_else(|| pick_str("slug"))
        .or_else(|| pick_str("code"))
        .or_else(|| pick_str("title"))
        .or_else(|| target_id.map(ToString::to_string))
}

impl AuditLogRow {
    fn into_response_item(self) -> AuditLogResponseItem {
        let actor_label = crypto::scrub_secrets(&self.actor_label);
        let target_id = self.target_id.map(|s| crypto::scrub_secrets(&s));
        let detail = crypto::scrub_json_secrets(&self.detail);
        let ai_step_id = detail
            .get("ai_step_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let ai_actor = detail
            .get("ai_actor")
            .and_then(Value::as_str)
            .map(str::to_string);
        let snapshot_before = self.snapshot_before.as_ref().map(crypto::scrub_json_secrets);
        let snapshot_after = self.snapshot_after.as_ref().map(crypto::scrub_json_secrets);
        let has_snapshots = snapshot_before.is_some() || snapshot_after.is_some();
        let resource_name = extract_audit_resource_name(
            &self.target_type,
            target_id.as_deref(),
            &detail,
            snapshot_before.as_ref(),
            snapshot_after.as_ref(),
        )
        .map(|s| crypto::scrub_secrets(&s));
        let can_restore = is_audit_entry_restorable(
            &self.action,
            &self.target_type,
            snapshot_before.as_ref(),
            snapshot_after.as_ref(),
            self.has_snapshot_before_raw,
        );
        AuditLogResponseItem {
            id: self.id,
            project_id: self.project_id,
            actor_type: self.actor_type,
            actor_id: self.actor_id,
            actor_label,
            action: self.action,
            target_type: self.target_type,
            target_id,
            detail,
            request_id: self.request_id,
            client_ip: self.client_ip,
            created_at: self.created_at,
            snapshot_before,
            snapshot_after,
            has_snapshots,
            resource_name,
            can_restore,
            ai_step_id,
            ai_actor,
        }
    }
}

impl AuditLogSummaryRow {
    fn into_response_item(self) -> AuditLogResponseItem {
        let actor_label = crypto::scrub_secrets(&self.actor_label);
        let target_id = self.target_id.map(|s| crypto::scrub_secrets(&s));
        let detail = crypto::scrub_json_secrets(&self.detail);
        let ai_step_id = detail
            .get("ai_step_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let ai_actor = detail
            .get("ai_actor")
            .and_then(Value::as_str)
            .map(str::to_string);
        let resource_name = self
            .resource_name
            .map(|s| crypto::scrub_secrets(&s))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| target_id.clone());
        AuditLogResponseItem {
            id: self.id,
            project_id: self.project_id,
            actor_type: self.actor_type,
            actor_id: self.actor_id,
            actor_label,
            action: self.action,
            target_type: self.target_type,
            target_id,
            detail,
            request_id: self.request_id,
            client_ip: self.client_ip,
            created_at: self.created_at,
            snapshot_before: None,
            snapshot_after: None,
            has_snapshots: self.has_snapshots,
            resource_name,
            can_restore: self.can_restore,
            ai_step_id,
            ai_actor,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct RestoreWarning {
    code: &'static str,
    message: String,
    message_en: String,
}

struct AuditQueryFilters {
    project_id: Option<Uuid>,
    action: Option<String>,
    actor_id: Option<Uuid>,
    resource_type: Option<String>,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    keyword: Option<String>,
}

fn parse_optional_datetime(
    raw: Option<String>,
    field_zh: &str,
    field_en: &str,
) -> Result<Option<DateTime<Utc>>, ServerError> {
    let Some(s) = raw else {
        return Ok(None);
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let dt = DateTime::parse_from_rfc3339(trimmed).map_err(|_| {
        ServerError::validation_failed(
            format!("{field_zh} 时间格式无效（需为 RFC3339 / ISO-8601 格式）"),
            format!("Invalid `{field_en}` timestamp (must be RFC3339 / ISO-8601)"),
        )
    })?;
    Ok(Some(dt.with_timezone(&Utc)))
}

async fn query_audit_logs_page(
    ctx: &RequestContext,
    filters: AuditQueryFilters,
    page: i64,
    page_size: i64,
    offset: i64,
    include_snapshots: bool,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let keyword_id_filter = filters
        .keyword
        .as_deref()
        .and_then(extract_uuid_prefix_filter);
    let keyword_pattern = filters
        .keyword
        .map(|s| format!("%{}%", escape_like_pattern(&s)));

    let push_audit_filters = |qb: &mut QueryBuilder<'_, Postgres>,
                              pid: Option<Uuid>,
                              act: &Option<String>,
                              aid: Option<Uuid>,
                              rtype: &Option<String>,
                              since: Option<DateTime<Utc>>,
                              until: Option<DateTime<Utc>>,
                              kw_pat: &Option<String>,
                              kw_uid: &Option<UuidFilter>| {
        if let Some(pid) = pid {
            qb.push(" AND project_id = ");
            qb.push_bind(pid);
        }
        if let Some(ref act) = act {
            if act.contains('.') {
                qb.push(" AND action = ");
                qb.push_bind(act.clone());
            } else {
                let suffix = format!("%.{}", escape_like_pattern(act));
                qb.push(" AND (action = ");
                qb.push_bind(act.clone());
                qb.push(" OR action LIKE ");
                qb.push_bind(suffix);
                qb.push(" ESCAPE '\\')");
            }
        }
        if let Some(aid) = aid {
            qb.push(" AND actor_id = ");
            qb.push_bind(aid);
        }
        if let Some(ref rtype) = rtype {
            qb.push(" AND target_type = ");
            qb.push_bind(rtype.clone());
        }
        if let Some(since_dt) = since {
            qb.push(" AND created_at >= ");
            qb.push_bind(since_dt);
        }
        if let Some(until_dt) = until {
            qb.push(" AND created_at <= ");
            qb.push_bind(until_dt);
        }
        if let Some(ref pat) = kw_pat {
            qb.push(" AND (COALESCE(target_id, '') ILIKE ");
            qb.push_bind(pat.clone());
            qb.push(" ESCAPE '\\' OR actor_label ILIKE ");
            qb.push_bind(pat.clone());
            qb.push(" ESCAPE '\\' OR detail::text ILIKE ");
            qb.push_bind(pat.clone());
            qb.push(" ESCAPE '\\'");
            if let Some(ref uf) = kw_uid {
                qb.push(" OR");
                push_uuid_filter(qb, "id", uf);
            }
            qb.push(")");
        }
    };

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_audit_logs WHERE 1=1");
    push_audit_filters(
        &mut count_qb,
        filters.project_id,
        &filters.action,
        filters.actor_id,
        &filters.resource_type,
        filters.since,
        filters.until,
        &keyword_pattern,
        &keyword_id_filter,
    );

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let items: Vec<AuditLogResponseItem> = if include_snapshots {
        let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            r#"
            SELECT
                id, project_id, actor_type, actor_id, actor_label,
                action, target_type, target_id, detail, request_id, client_ip,
                created_at, snapshot_before, snapshot_after,
                (snapshot_before_raw IS NOT NULL) AS has_snapshot_before_raw
            FROM simmock_audit_logs
            WHERE 1=1
            "#,
        );
        push_audit_filters(
            &mut list_qb,
            filters.project_id,
            &filters.action,
            filters.actor_id,
            &filters.resource_type,
            filters.since,
            filters.until,
            &keyword_pattern,
            &keyword_id_filter,
        );
        list_qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
        list_qb.push_bind(page_size);
        list_qb.push(" OFFSET ");
        list_qb.push_bind(offset);

        list_qb
            .build_query_as::<AuditLogRow>()
            .fetch_all(&ctx.state.pool)
            .await?
            .into_iter()
            .map(AuditLogRow::into_response_item)
            .collect()
    } else {
        let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            r#"
            SELECT
                id, project_id, actor_type, actor_id, actor_label,
                action, target_type, target_id, detail, request_id, client_ip,
                created_at,
                (snapshot_before IS NOT NULL OR snapshot_after IS NOT NULL) AS has_snapshots,
                CASE
                    WHEN target_type = 'api'
                         AND NULLIF(btrim(detail->>'method'), '') IS NOT NULL
                         AND NULLIF(btrim(detail->>'path'), '') IS NOT NULL
                        THEN btrim(detail->>'method') || ' ' || btrim(detail->>'path')
                    WHEN target_type = 'environment'
                         AND NULLIF(btrim(detail->>'name'), '') IS NOT NULL
                         AND NULLIF(btrim(detail->>'slug'), '') IS NOT NULL
                         AND btrim(detail->>'name') <> btrim(detail->>'slug')
                        THEN btrim(detail->>'name') || ' (' || btrim(detail->>'slug') || ')'
                    ELSE COALESCE(
                        NULLIF(btrim(detail->>'name'), ''),
                        NULLIF(btrim(snapshot_after->>'name'), ''),
                        NULLIF(btrim(snapshot_before->>'name'), ''),
                        NULLIF(btrim(detail->>'path'), ''),
                        NULLIF(btrim(snapshot_after->>'path'), ''),
                        NULLIF(btrim(snapshot_before->>'path'), ''),
                        NULLIF(btrim(detail->>'slug'), ''),
                        NULLIF(btrim(snapshot_after->>'slug'), ''),
                        NULLIF(btrim(snapshot_before->>'slug'), ''),
                        NULLIF(btrim(detail->>'code'), ''),
                        NULLIF(btrim(detail->>'title'), ''),
                        target_id
                    )
                END AS resource_name,
                (
                    target_type IN ('api', 'example', 'directory', 'environment', 'project')
                    AND regexp_replace(lower(btrim(action)), '^.*\.', '') IN ('update', 'delete', 'rollback', 'restore')
                    AND snapshot_before IS NOT NULL
                    AND jsonb_typeof(snapshot_before) = 'object'
                    AND NOT (snapshot_before ? 'undone_action_id')
                    AND COALESCE(snapshot_before->'__restore_blocked__' = 'true'::jsonb, false) = false
                    AND NOT (snapshot_before ? '__truncated_fields__')
                    AND NOT jsonb_path_exists(snapshot_before, '$.** ? (@.__truncated__ == true)')
                    AND (
                        snapshot_before_raw IS NOT NULL
                        OR (
                            snapshot_before::text NOT LIKE '%[REDACTED]%'
                            AND snapshot_before::text NOT LIKE '%[REDACTED_JWT]%'
                        )
                    )
                ) AS can_restore
            FROM simmock_audit_logs
            WHERE 1=1
            "#,
        );
        push_audit_filters(
            &mut list_qb,
            filters.project_id,
            &filters.action,
            filters.actor_id,
            &filters.resource_type,
            filters.since,
            filters.until,
            &keyword_pattern,
            &keyword_id_filter,
        );
        list_qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
        list_qb.push_bind(page_size);
        list_qb.push(" OFFSET ");
        list_qb.push_bind(offset);

        list_qb
            .build_query_as::<AuditLogSummaryRow>()
            .fetch_all(&ctx.state.pool)
            .await?
            .into_iter()
            .map(AuditLogSummaryRow::into_response_item)
            .collect()
    };

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "items": items,
            "total": total,
            "page": page,
            "page_size": page_size
        }),
    ))
}

fn parse_include_snapshots(ctx: &RequestContext) -> bool {
    matches!(
        ctx.query_param("include_snapshots")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref(),
        Some("true" | "1" | "yes")
    )
}

/// `GET /api/audit-logs` — `super_admin` JWT only global audit log search.
pub async fn list_global_audit_logs(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let (page, page_size, offset) = ctx.pagination()?;

    let project_id_filter = match ctx.query_param("project_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "项目 ID", "project_id")?)
        }
        _ => None,
    };
    let action_filter = ctx
        .query_param("action")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let actor_id_filter = match ctx.query_param("actor_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "操作者 ID", "actor_id")?)
        }
        _ => None,
    };
    let resource_type_filter = ctx
        .query_param("resource_type")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let since_filter = parse_optional_datetime(ctx.query_param("since"), "起始时间", "since")?;
    let until_filter = parse_optional_datetime(ctx.query_param("until"), "结束时间", "until")?;
    let keyword_filter = ctx
        .query_param("keyword")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let include_snapshots = parse_include_snapshots(ctx);
    query_audit_logs_page(
        ctx,
        AuditQueryFilters {
            project_id: project_id_filter,
            action: action_filter,
            actor_id: actor_id_filter,
            resource_type: resource_type_filter,
            since: since_filter,
            until: until_filter,
            keyword: keyword_filter,
        },
        page,
        page_size,
        offset,
        include_snapshots,
    )
    .await
}

/// `GET /api/audit-logs/{audit_id}` — `super_admin` JWT only audit detail with scrubbed snapshots.
pub async fn get_global_audit_log(
    ctx: &RequestContext,
    audit_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let audit_id = parse_uuid_param(audit_id_raw, "审计日志 ID", "audit_id")?;
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let row = sqlx::query_as::<_, AuditLogRow>(
        r#"
        SELECT
            id, project_id, actor_type, actor_id, actor_label,
            action, target_type, target_id, detail, request_id, client_ip,
            created_at, snapshot_before, snapshot_after,
            (snapshot_before_raw IS NOT NULL) AS has_snapshot_before_raw
        FROM simmock_audit_logs
        WHERE id = $1
        "#,
    )
    .bind(audit_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| {
        ServerError::not_found(
            format!("审计日志 {audit_id} 不存在"),
            format!("Audit entry {audit_id} does not exist"),
        )
    })?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "item": row.into_response_item() }),
    ))
}

/// `GET /api/projects/{project_ref}/audit-logs` — `Admin+` JWT only project-scoped audit log search.
pub async fn list_project_audit_logs(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let (page, page_size, offset) = ctx.pagination()?;

    let action_filter = ctx
        .query_param("action")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let actor_id_filter = match ctx.query_param("actor_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "操作者 ID", "actor_id")?)
        }
        _ => None,
    };
    let resource_type_filter = ctx
        .query_param("resource_type")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let since_filter = parse_optional_datetime(ctx.query_param("since"), "起始时间", "since")?;
    let until_filter = parse_optional_datetime(ctx.query_param("until"), "结束时间", "until")?;
    let keyword_filter = ctx
        .query_param("keyword")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let include_snapshots = parse_include_snapshots(ctx);
    query_audit_logs_page(
        ctx,
        AuditQueryFilters {
            project_id: Some(project.id),
            action: action_filter,
            actor_id: actor_id_filter,
            resource_type: resource_type_filter,
            since: since_filter,
            until: until_filter,
            keyword: keyword_filter,
        },
        page,
        page_size,
        offset,
        include_snapshots,
    )
    .await
}

/// `GET /api/projects/{project_ref}/audit-logs/{audit_id}` — `Admin+` project audit detail with scrubbed snapshots.
pub async fn get_project_audit_log(
    ctx: &RequestContext,
    project_ref: &str,
    audit_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let audit_id = parse_uuid_param(audit_id_raw, "审计日志 ID", "audit_id")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let row = sqlx::query_as::<_, AuditLogRow>(
        r#"
        SELECT
            id, project_id, actor_type, actor_id, actor_label,
            action, target_type, target_id, detail, request_id, client_ip,
            created_at, snapshot_before, snapshot_after,
            (snapshot_before_raw IS NOT NULL) AS has_snapshot_before_raw
        FROM simmock_audit_logs
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(audit_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| {
        ServerError::not_found(
            format!("审计日志 {audit_id} 不存在"),
            format!("Audit entry {audit_id} does not exist"),
        )
    })?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "item": row.into_response_item() }),
    ))
}

/// Batched cleanup of expired audit log entries older than `retention_days`.
pub async fn cleanup_expired_audit_logs(
    pool: &PgPool,
    retention_days: i64,
    batch_size: i64,
    keep_deletes: bool,
) -> Result<u64, ServerError> {
    if retention_days <= 0 {
        return Ok(0);
    }
    let limit = batch_size.clamp(100, 50_000);
    let mut total_deleted: u64 = 0;

    loop {
        let deleted = if keep_deletes {
            sqlx::query(
                r#"
                WITH doomed AS (
                    SELECT id
                    FROM simmock_audit_logs
                    WHERE created_at < NOW() - make_interval(days => $1)
                      AND action <> 'delete'
                      AND action NOT LIKE '%.delete'
                    ORDER BY created_at ASC
                    LIMIT $2
                )
                DELETE FROM simmock_audit_logs a
                USING doomed
                WHERE a.id = doomed.id
                "#,
            )
            .bind(i32::try_from(retention_days).unwrap_or(3650))
            .bind(limit)
            .execute(pool)
            .await?
            .rows_affected()
        } else {
            sqlx::query(
                r#"
                WITH doomed AS (
                    SELECT id
                    FROM simmock_audit_logs
                    WHERE created_at < NOW() - make_interval(days => $1)
                    ORDER BY created_at ASC
                    LIMIT $2
                )
                DELETE FROM simmock_audit_logs a
                USING doomed
                WHERE a.id = doomed.id
                "#,
            )
            .bind(i32::try_from(retention_days).unwrap_or(3650))
            .bind(limit)
            .execute(pool)
            .await?
            .rows_affected()
        };

        total_deleted = total_deleted.saturating_add(deleted);
        if deleted < u64::try_from(limit).unwrap_or(u64::MAX) {
            break;
        }
    }

    Ok(total_deleted)
}

/// `DELETE /api/audit-logs/expired` — `super_admin` JWT only manual audit retention purge.
pub async fn delete_expired_audit_logs(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let snap = ctx.state.settings_snapshot();
    let retention_days = match ctx.query_param("days") {
        Some(raw) if !raw.trim().is_empty() => {
            let parsed: i64 = raw.trim().parse().map_err(|_| {
                ServerError::validation_failed(
                    "`days` 必须为 1 到 3650 之间的整数",
                    "`days` must be an integer between 1 and 3650",
                )
            })?;
            if !(1..=3650).contains(&parsed) {
                return Err(ServerError::validation_failed(
                    "`days` 必须在 1 到 3650 之间",
                    "`days` must be between 1 and 3650",
                ));
            }
            parsed
        }
        _ => snap.audit_log_retention_days.clamp(1, 3650),
    };

    let keep_deletes = !matches!(
        ctx.query_param("keep_deletes")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref(),
        Some("false" | "0" | "no")
    );

    let deleted = cleanup_expired_audit_logs(
        &ctx.state.pool,
        retention_days,
        snap.log_cleanup_batch,
        keep_deletes,
    )
    .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "deleted": deleted,
            "retention_days": retention_days,
            "keep_deletes": keep_deletes
        }),
    ))
}

// ============================================================================
// Audit Restore Endpoints & Engine
// ============================================================================

/// `POST /api/audit-logs/{audit_id}/restore` — `super_admin` JWT only global audit restore.
pub async fn restore_global_audit_log(
    ctx: &RequestContext,
    audit_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let audit_id = parse_uuid_param(audit_id_raw, "审计日志 ID", "audit_id")?;
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;
    execute_audit_restore(ctx, &principal, audit_id, None, true).await
}

/// `POST /api/projects/{project_ref}/audit-logs/{audit_id}/restore` — project-scoped restore (`Admin+`).
pub async fn restore_project_audit_log(
    ctx: &RequestContext,
    project_ref: &str,
    audit_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let audit_id = parse_uuid_param(audit_id_raw, "审计日志 ID", "audit_id")?;
    let principal = ctx.authenticate().await?;
    let _user = require_user_for_restore(&principal)?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;
    let can_toggle_privileged =
        principal.is_platform_super_admin() || access.effective_role >= ProjectRole::Owner;
    execute_audit_restore(
        ctx,
        &principal,
        audit_id,
        Some(project.id),
        can_toggle_privileged,
    )
    .await
}

fn require_user_for_restore(
    principal: &AuthPrincipal,
) -> Result<&crate::auth::AuthenticatedUser, ServerError> {
    principal.as_user().ok_or_else(|| {
        ServerError::forbidden(
            "项目令牌不支持执行审计还原，请使用用户账号登录",
            "Project tokens cannot perform audit restore; sign in with a user account",
        )
    })
}

fn snap_opt_str<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn snap_req_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<&'a str, ServerError> {
    snap_opt_str(obj, key)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            ServerError::bad_request(
                format!("审计快照缺少必要字段 `{key}`，无法还原"),
                format!("Audit snapshot is missing required field `{key}` and cannot be restored"),
            )
        })
}

fn snap_opt_uuid(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Uuid>, ServerError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            Uuid::parse_str(trimmed).map(Some).map_err(|_| {
                ServerError::bad_request(
                    format!("审计快照字段 `{key}` 不是合法 UUID"),
                    format!("Audit snapshot field `{key}` is not a valid UUID"),
                )
            })
        }
        Some(_) => Err(ServerError::bad_request(
            format!("审计快照字段 `{key}` 格式无效"),
            format!("Audit snapshot field `{key}` has invalid format"),
        )),
    }
}

fn snap_req_uuid(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    fallback: Option<&str>,
) -> Result<Uuid, ServerError> {
    if let Some(id) = snap_opt_uuid(obj, key)? {
        return Ok(id);
    }
    if let Some(raw) = fallback {
        if let Ok(id) = Uuid::parse_str(raw.trim()) {
            return Ok(id);
        }
    }
    Err(ServerError::bad_request(
        format!("审计快照缺少合法的 `{key}` 标识，无法还原"),
        format!("Audit snapshot is missing a valid `{key}` identifier and cannot be restored"),
    ))
}

fn snap_opt_str_strict<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, ServerError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(ServerError::bad_request(
            format!("审计快照字段 `{key}` 必须为字符串"),
            format!("Audit snapshot field `{key}` must be a string"),
        )),
    }
}

fn snap_opt_i32_strict(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<i32>, ServerError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| {
                ServerError::bad_request(
                    format!("审计快照字段 `{key}` 必须为有效整数"),
                    format!("Audit snapshot field `{key}` must be a valid integer"),
                )
            }),
    }
}

fn snap_opt_bool_strict(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<bool>, ServerError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(ServerError::bad_request(
            format!("审计快照字段 `{key}` 必须为布尔值"),
            format!("Audit snapshot field `{key}` must be a boolean"),
        )),
    }
}

fn snap_opt_array_strict(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Value>, ServerError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v @ Value::Array(_)) => Ok(Some(v.clone())),
        Some(_) => Err(ServerError::bad_request(
            format!("审计快照字段 `{key}` 必须为数组"),
            format!("Audit snapshot field `{key}` must be an array"),
        )),
    }
}

fn snap_opt_object_strict(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Value>, ServerError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v @ Value::Object(_)) => Ok(Some(v.clone())),
        Some(_) => Err(ServerError::bad_request(
            format!("审计快照字段 `{key}` 必须为 JSON 对象"),
            format!("Audit snapshot field `{key}` must be a JSON object"),
        )),
    }
}

fn validate_example_snapshot_fields(snap: &ExampleSnapshot) -> Result<(), ServerError> {
    let trimmed_name = snap.name.trim();
    if trimmed_name.is_empty() {
        return Err(ServerError::bad_request(
            "快照中示例名称不能为空",
            "Example snapshot name must not be empty",
        ));
    }
    validate_max_chars(trimmed_name, 120, "示例名称", "Example name")?;
    if !(100..=599).contains(&snap.status_code) {
        return Err(ServerError::bad_request(
            "快照中状态码必须在 100 到 599 之间",
            "Example snapshot status_code must be between 100 and 599",
        ));
    }
    if !matches!(snap.match_mode.as_str(), "all" | "any") {
        return Err(ServerError::bad_request(
            "快照中 match_mode 仅支持 all 或 any",
            "Example snapshot match_mode must be `all` or `any`",
        ));
    }
    if snap.response_delay < 0 {
        return Err(ServerError::bad_request(
            "快照中 response_delay 不能为负数",
            "Example snapshot response_delay must be non-negative",
        ));
    }
    if let Some(v) = snap.delay_min {
        if v < 0 {
            return Err(ServerError::bad_request(
                "快照中 delay_min 不能为负数",
                "Example snapshot delay_min must be non-negative",
            ));
        }
    }
    if let Some(v) = snap.delay_max {
        if v < 0 {
            return Err(ServerError::bad_request(
                "快照中 delay_max 不能为负数",
                "Example snapshot delay_max must be non-negative",
            ));
        }
    }
    if let Some(ref delivery) = snap.asset_delivery {
        if !matches!(delivery.as_str(), "inline" | "attachment") {
            return Err(ServerError::bad_request(
                "快照中 asset_delivery 格式无效",
                "Example snapshot asset_delivery is invalid",
            ));
        }
    }
    Ok(())
}

async fn lock_project_for_audit_restore(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    project_id: Uuid,
) -> Result<(), ServerError> {
    let locked: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1 FOR UPDATE")
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
    if locked.is_none() {
        return Err(ServerError::not_found(
            "所属项目已不存在，请先还原对应项目",
            "Parent project not found; restore the project first",
        ));
    }
    Ok(())
}

async fn execute_audit_restore(
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    audit_id: Uuid,
    scoped_project_id: Option<Uuid>,
    can_toggle_privileged: bool,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let user = require_user_for_restore(principal)?;

    let row = sqlx::query_as::<_, AuditLogRestoreRow>(
        r#"
        SELECT
            id, project_id, action, target_type, target_id, detail,
            snapshot_before, snapshot_before_raw
        FROM simmock_audit_logs
        WHERE id = $1
        "#,
    )
    .bind(audit_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| {
        ServerError::not_found(
            format!("审计日志 {audit_id} 不存在"),
            format!("Audit entry {audit_id} does not exist"),
        )
    })?;

    if let Some(expected_pid) = scoped_project_id {
        if row.project_id != Some(expected_pid) {
            return Err(ServerError::not_found(
                format!("审计日志 {audit_id} 不存在"),
                format!("Audit entry {audit_id} does not exist"),
            ));
        }
    }

    let target_type = row.target_type.as_str();
    let verb = normalize_audit_action_verb(&row.action);

    // Enforce RBAC BEFORE inspecting/validating target_type, action, or snapshot contents
    // to prevent cross-project or global audit metadata probing via error differences.
    let resolved_project_id: Option<Uuid> = if target_type == "project" && verb == "delete" {
        principal.require_super_admin()?;
        None
    } else if let Some(pid) = row.project_id {
        if scoped_project_id.is_none() {
            let project = resolve_project(&ctx.state.pool, &pid.to_string()).await?;
            let _access = authorize_project_access(
                &ctx.state.pool,
                principal,
                &project,
                ProjectRole::Admin,
            )
            .await?;
        }
        Some(pid)
    } else if target_type == "project" {
        let candidate_pid = row
            .snapshot_before
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|o| snap_opt_uuid(o, "id").ok().flatten())
            .or_else(|| {
                row.target_id
                    .as_deref()
                    .and_then(|s| Uuid::parse_str(s.trim()).ok())
            });
        if let Some(pid) = candidate_pid {
            let project = resolve_project(&ctx.state.pool, &pid.to_string()).await?;
            let _access = authorize_project_access(
                &ctx.state.pool,
                principal,
                &project,
                ProjectRole::Admin,
            )
            .await?;
            Some(pid)
        } else {
            principal.require_super_admin()?;
            None
        }
    } else {
        principal.require_super_admin()?;
        None
    };

    if !RESTORABLE_TARGET_TYPES.contains(&target_type) {
        return Err(ServerError::bad_request(
            format!(
                "资源类型 `{target_type}` 不支持还原（仅支持 {}）",
                RESTORABLE_TARGET_TYPES.join(", ")
            ),
            format!(
                "Restore is not supported for resource_type={target_type} (supported: {})",
                RESTORABLE_TARGET_TYPES.join(", ")
            ),
        ));
    }

    if verb == "create" {
        return Err(ServerError::bad_request(
            "create 操作不支持还原，请直接删除资源",
            "A create action cannot be restored — delete the resource instead",
        ));
    }
    if !matches!(verb, "update" | "delete" | "rollback" | "restore") {
        return Err(ServerError::bad_request(
            format!("操作 `{}` 不支持还原", row.action),
            format!("Restore is not supported for action={}", row.action),
        ));
    }

    let decrypted_raw_val: Option<Value> = if let Some(ref raw_ct) = row.snapshot_before_raw {
        let aad = audit_snapshot_aad(row.project_id, &row.target_type, row.target_id.as_deref());
        let json_str = crypto::decrypt_with_aad(
            &ctx.state.config.master_key,
            AUDIT_SNAPSHOT_CRYPTO_DOMAIN,
            &aad,
            raw_ct,
        )?;
        let parsed: Value = serde_json::from_str(&json_str).map_err(|_| ServerError::internal_error())?;
        Some(parsed)
    } else {
        None
    };

    let snap_val = decrypted_raw_val
        .as_ref()
        .or(row.snapshot_before.as_ref())
        .ok_or_else(|| {
            ServerError::bad_request(
                "该日志无变更前快照，无法还原",
                "This entry has no pre-change snapshot, so it cannot be restored",
            )
        })?;

    let Some(snap_obj) = snap_val.as_object() else {
        return Err(ServerError::bad_request(
            "该审计快照格式无效，无法还原",
            "Audit snapshot format is invalid and cannot be restored",
        ));
    };

    if snap_obj.contains_key("undone_action_id")
        || snap_obj
            .get("__restore_blocked__")
            .and_then(Value::as_bool)
            == Some(true)
    {
        return Err(ServerError::bad_request(
            "该审计记录仅用于留痕，不支持一键还原",
            "This audit entry is informational only and cannot be restored",
        ));
    }

    let truncated_fields = detect_truncated_fields(snap_val);
    if !truncated_fields.is_empty() {
        let joined = truncated_fields.join(", ");
        return Err(ServerError::bad_request(
            format!(
                "这条审计的改前快照中字段（{joined}）过大已被截断，无法完整还原；请直接编辑当前内容或重新保存"
            ),
            format!(
                "The pre-change snapshot fields ({joined}) were truncated because they exceeded 256 KiB and cannot be restored in full; edit the current resource directly instead"
            ),
        ));
    }

    if decrypted_raw_val.is_none() && contains_redacted_placeholder(snap_val) {
        return Err(ServerError::bad_request(
            "该历史审计日志的改前快照包含 `[REDACTED]` 脱敏占位符且无原始加密快照，为避免误写入占位符已禁止还原",
            "This legacy audit entry contains `[REDACTED]` placeholders without an encrypted raw snapshot and cannot be restored safely",
        ));
    }

    let mut tx = ctx.state.pool.begin().await?;
    let mut warnings: Vec<RestoreWarning> = Vec::new();

    let (restored_target_id, new_audit_id, noop) = match target_type {
        "api" => {
            let project_id = resolved_project_id.ok_or_else(|| {
                ServerError::bad_request(
                    "该审计记录所属项目已不存在，请先还原对应项目",
                    "The project associated with this audit entry no longer exists; restore the project first",
                )
            })?;
            restore_api_in_tx(
                &mut tx,
                ctx,
                principal,
                &row,
                verb,
                project_id,
                snap_obj,
                &mut warnings,
            )
            .await?
        }
        "example" => {
            let project_id = resolved_project_id.ok_or_else(|| {
                ServerError::bad_request(
                    "该审计记录所属项目已不存在，请先还原对应项目",
                    "The project associated with this audit entry no longer exists; restore the project first",
                )
            })?;
            restore_example_in_tx(
                &mut tx,
                ctx,
                principal,
                &row,
                verb,
                project_id,
                snap_obj,
                &mut warnings,
            )
            .await?
        }
        "directory" => {
            let project_id = resolved_project_id.ok_or_else(|| {
                ServerError::bad_request(
                    "该审计记录所属项目已不存在，请先还原对应项目",
                    "The project associated with this audit entry no longer exists; restore the project first",
                )
            })?;
            restore_directory_in_tx(
                &mut tx,
                ctx,
                principal,
                &row,
                verb,
                project_id,
                snap_obj,
                &mut warnings,
            )
            .await?
        }
        "environment" => {
            let project_id = resolved_project_id.ok_or_else(|| {
                ServerError::bad_request(
                    "该审计记录所属项目已不存在，请先还原对应项目",
                    "The project associated with this audit entry no longer exists; restore the project first",
                )
            })?;
            restore_environment_in_tx(
                &mut tx,
                ctx,
                principal,
                &row,
                verb,
                project_id,
                snap_obj,
                &mut warnings,
            )
            .await?
        }
        "project" => {
            restore_project_in_tx(
                &mut tx,
                ctx,
                principal,
                user.user_id,
                &row,
                verb,
                snap_obj,
                can_toggle_privileged,
                &mut warnings,
            )
            .await?
        }
        _ => {
            return Err(ServerError::bad_request(
                "不支持的资源类型",
                "Unsupported resource type",
            ));
        }
    };

    tx.commit().await?;
    ctx.state.invalidate_all_gateway_caches().await;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "restored": true,
            "noop": noop,
            "audit_id": new_audit_id,
            "restored_from_audit_id": row.id,
            "target_type": row.target_type,
            "target_id": restored_target_id.to_string(),
            "warnings": warnings
        }),
    ))
}

#[allow(clippy::too_many_arguments)]
async fn restore_api_in_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    source_row: &AuditLogRestoreRow,
    verb: &str,
    project_id: Uuid,
    snap_obj: &serde_json::Map<String, Value>,
    warnings: &mut Vec<RestoreWarning>,
) -> Result<(Uuid, Option<Uuid>, bool), ServerError> {
    let api_id = snap_req_uuid(snap_obj, "id", source_row.target_id.as_deref())?;
    let protocol = validate_protocol(snap_req_str(snap_obj, "protocol")?)?;
    let method = validate_method(snap_req_str(snap_obj, "method")?)?;
    let opt_match_type = snap_opt_str_strict(snap_obj, "match_type")?;
    let opt_description = snap_opt_str_strict(snap_obj, "description")?;
    let opt_priority = snap_opt_i32_strict(snap_obj, "priority")?;
    let opt_sort_order = snap_opt_i32_strict(snap_obj, "sort_order")?;
    let opt_pre_steps = snap_opt_array_strict(snap_obj, "pre_steps")?;
    let opt_post_steps = snap_opt_array_strict(snap_obj, "post_steps")?;
    let opt_assertions = snap_opt_array_strict(snap_obj, "assertions")?;
    let opt_grpc_spec = snap_opt_object_strict(snap_obj, "grpc_spec")?;
    let has_directory_key = snap_obj.contains_key("directory_id");
    let parsed_directory_id = snap_opt_uuid(snap_obj, "directory_id")?;

    lock_project_for_audit_restore(tx, project_id).await?;

    let current: Option<ApiRecord> = if verb == "delete" {
        None
    } else {
        Some(
            sqlx::query_as::<_, ApiRecord>(
                r#"
                SELECT
                    id, project_id, directory_id, protocol, method, path, match_type,
                    priority, sort_order, name, description, pre_steps, post_steps,
                    grpc_spec, assertions, canonical_hash, created_at, updated_at
                FROM simmock_apis
                WHERE id = $1 AND project_id = $2
                FOR UPDATE
                "#,
            )
            .bind(api_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                ServerError::not_found(
                    format!("接口 {api_id} 已不存在，无法还原变更"),
                    format!("API {api_id} no longer exists, so this update cannot be restored"),
                )
            })?,
        )
    };

    let match_type = match opt_match_type {
        Some(v) => validate_match_type(v)?,
        None => current
            .as_ref()
            .map_or_else(|| "exact".to_string(), |c| c.match_type.clone()),
    };
    let path = validate_api_path(snap_req_str(snap_obj, "path")?, &protocol, &match_type)?;
    let name = validate_api_name(snap_req_str(snap_obj, "name")?)?;
    let description = match opt_description {
        Some(v) => v.to_string(),
        None if snap_obj.contains_key("description") => String::new(),
        None => current
            .as_ref()
            .map_or_else(String::new, |c| c.description.clone()),
    };
    let priority = opt_priority.unwrap_or_else(|| current.as_ref().map_or(0, |c| c.priority));
    let sort_order = opt_sort_order.unwrap_or_else(|| current.as_ref().map_or(0, |c| c.sort_order));
    let pre_steps = opt_pre_steps.unwrap_or_else(|| {
        if !snap_obj.contains_key("pre_steps") {
            current
                .as_ref()
                .map_or_else(|| json!([]), |c| c.pre_steps.clone())
        } else {
            json!([])
        }
    });
    let post_steps = opt_post_steps.unwrap_or_else(|| {
        if !snap_obj.contains_key("post_steps") {
            current
                .as_ref()
                .map_or_else(|| json!([]), |c| c.post_steps.clone())
        } else {
            json!([])
        }
    });
    let assertions = opt_assertions.unwrap_or_else(|| {
        if !snap_obj.contains_key("assertions") {
            current
                .as_ref()
                .map_or_else(|| json!([]), |c| c.assertions.clone())
        } else {
            json!([])
        }
    });
    let grpc_spec = if has_directory_key && !snap_obj.contains_key("grpc_spec") {
        current.as_ref().and_then(|c| c.grpc_spec.clone())
    } else if !snap_obj.contains_key("grpc_spec") {
        current.as_ref().and_then(|c| c.grpc_spec.clone())
    } else {
        opt_grpc_spec
    };

    let mut directory_id = if has_directory_key {
        parsed_directory_id
    } else {
        current.as_ref().and_then(|c| c.directory_id)
    };
    if let Some(did) = directory_id {
        let dir_exists: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2 FOR SHARE",
        )
        .bind(did)
        .bind(project_id)
        .fetch_optional(&mut **tx)
        .await?;
        if dir_exists.is_none() {
            directory_id = None;
            warnings.push(RestoreWarning {
                code: "api_directory_missing",
                message: "原所属目录已不存在，该接口已还原至项目根目录".to_string(),
                message_en: "Original directory no longer exists; API was restored to the project root".to_string(),
            });
        }
    }

    let canonical_hash = compute_api_hash(
        directory_id,
        &protocol,
        &method,
        &path,
        &match_type,
        priority,
        sort_order,
        &name,
        &description,
        &pre_steps,
        &post_steps,
        &grpc_spec,
        &assertions,
    )?;

    if verb == "delete" {
        let insert_res = sqlx::query_as::<_, ApiRecord>(
            r#"
            INSERT INTO simmock_apis (
                id, project_id, directory_id, protocol, method, path, match_type,
                priority, sort_order, name, description, pre_steps, post_steps,
                grpc_spec, assertions, canonical_hash
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
            RETURNING
                id, project_id, directory_id, protocol, method, path, match_type,
                priority, sort_order, name, description, pre_steps, post_steps,
                grpc_spec, assertions, canonical_hash, created_at, updated_at
            "#,
        )
        .bind(api_id)
        .bind(project_id)
        .bind(directory_id)
        .bind(&protocol)
        .bind(&method)
        .bind(&path)
        .bind(&match_type)
        .bind(priority)
        .bind(sort_order)
        .bind(&name)
        .bind(&description)
        .bind(&pre_steps)
        .bind(&post_steps)
        .bind(&grpc_spec)
        .bind(&assertions)
        .bind(&canonical_hash)
        .fetch_one(&mut **tx)
        .await;

        let restored = match insert_res {
            Ok(rec) => rec,
            Err(err) => {
                if unique_violation_constraint(&err).is_some() {
                    return Err(ServerError::conflict(
                        "该接口已存在，或同项目下相同协议、方法与路径的接口已存在",
                        "This API already exists, or another API with the same protocol, method, and path already exists in the project",
                    ));
                }
                if is_foreign_key_violation(&err) {
                    return Err(ServerError::not_found(
                        "所属项目或目录不存在",
                        "Parent project or directory not found",
                    ));
                }
                return Err(ServerError::from(err));
            }
        };

        // Restore cascaded examples captured in `api.delete` snapshot.
        let mut restored_examples_count = 0usize;
        let mut skipped_examples_count = 0usize;
        if let Some(examples_val) = snap_obj.get("examples") {
            let Some(examples_arr) = examples_val.as_array() else {
                return Err(ServerError::bad_request(
                    "审计快照字段 `examples` 必须为数组",
                    "Audit snapshot field `examples` must be an array",
                ));
            };
            let mut default_claimed = false;
            for item in examples_arr {
                let Ok(mut ex_snap) = serde_json::from_value::<ExampleSnapshot>(item.clone())
                else {
                    skipped_examples_count += 1;
                    continue;
                };
                if validate_example_snapshot_fields(&ex_snap).is_err() {
                    skipped_examples_count += 1;
                    continue;
                }
                if ex_snap.is_default {
                    if default_claimed {
                        ex_snap.is_default = false;
                    } else {
                        default_claimed = true;
                    }
                }
                let ex_id = item
                    .as_object()
                    .and_then(|o| snap_opt_uuid(o, "id").ok().flatten())
                    .unwrap_or_else(Uuid::new_v4);
                let ex_rec = sqlx::query_as::<_, ExampleRecord>(
                    r#"
                    INSERT INTO simmock_api_examples (
                        id, api_id, name, match_headers, match_query, match_body, match_mode,
                        match_path_params, pre_steps, status_code, response_headers, response_body,
                        response_format, asset_refs, response_delay, delay_strategy, delay_min,
                        delay_max, asset_delivery, is_recorded, is_default, sort_order,
                        sse_events, ws_rules, latest_version_no
                    )
                    VALUES (
                        $1, $2, $3, $4, $5, $6, $7,
                        $8, $9, $10, $11, $12,
                        $13, $14, $15, $16, $17,
                        $18, $19, $20, $21, $22,
                        $23, $24, 1
                    )
                    RETURNING
                        id, api_id, name, match_headers, match_query, match_body, match_mode,
                        match_path_params, pre_steps, status_code, response_headers, response_body,
                        response_format, asset_refs, response_delay, delay_strategy, delay_min,
                        delay_max, asset_delivery, is_recorded, is_default, sort_order,
                        sse_events, ws_rules, latest_version_no, created_at, updated_at
                    "#,
                )
                .bind(ex_id)
                .bind(restored.id)
                .bind(&ex_snap.name)
                .bind(&ex_snap.match_headers)
                .bind(&ex_snap.match_query)
                .bind(&ex_snap.match_body)
                .bind(&ex_snap.match_mode)
                .bind(&ex_snap.match_path_params)
                .bind(&ex_snap.pre_steps)
                .bind(ex_snap.status_code)
                .bind(&ex_snap.response_headers)
                .bind(&ex_snap.response_body)
                .bind(&ex_snap.response_format)
                .bind(&ex_snap.asset_refs)
                .bind(ex_snap.response_delay)
                .bind(&ex_snap.delay_strategy)
                .bind(ex_snap.delay_min)
                .bind(ex_snap.delay_max)
                .bind(&ex_snap.asset_delivery)
                .bind(ex_snap.is_recorded)
                .bind(ex_snap.is_default)
                .bind(ex_snap.sort_order)
                .bind(&ex_snap.sse_events)
                .bind(&ex_snap.ws_rules)
                .fetch_one(&mut **tx)
                .await
                .map_err(|err| {
                    if unique_violation_constraint(&err).is_some() {
                        ServerError::conflict(
                            "恢复接口下的响应模板时发生名称或 ID 冲突",
                            "Name or ID conflict while restoring cascaded response templates",
                        )
                    } else {
                        ServerError::from(err)
                    }
                })?;

                let ver_snapshot = serde_json::to_value(ExampleSnapshot::from(&ex_rec))
                    .map_err(|_| ServerError::internal_error())?;
                sqlx::query(
                    r#"
                    INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
                    VALUES ($1, 1, $2, 'rollback', $3)
                    "#,
                )
                .bind(ex_rec.id)
                .bind(&ver_snapshot)
                .bind(principal.as_user().map(|u| u.user_id))
                .execute(&mut **tx)
                .await?;
                restored_examples_count += 1;
            }
        }
        if skipped_examples_count > 0 {
            warnings.push(RestoreWarning {
                code: "api_cascaded_example_skipped",
                message: format!(
                    "接口已还原，但有 {skipped_examples_count} 个关联响应模板因快照格式异常被跳过，请检查响应模板列表"
                ),
                message_en: format!(
                    "API restored, but {skipped_examples_count} cascaded response template(s) were skipped due to malformed snapshot data"
                ),
            });
        }

        let new_audit_id = record_audit_log(
            &mut **tx,
            AuditLogEntry::from_principal(principal, "api.restore", "api")
                .with_project_id(Some(project_id))
                .with_target_id(restored.id.to_string())
                .with_detail(json!({
                    "protocol": restored.protocol,
                    "method": restored.method,
                    "path": restored.path,
                    "name": restored.name,
                    "restored_from_audit_id": source_row.id,
                    "restored_from_action": source_row.action,
                    "restored_examples_count": restored_examples_count
                }))
                .with_snapshots(None, Some(api_audit_snapshot(&restored)))
                .with_snapshot_encryption(&ctx.state.config.master_key)
                .with_request_id(Some(ctx.request_id.clone()))
                .with_client_ip(ctx.client_ip.clone()),
        )
        .await?;

        return Ok((restored.id, Some(new_audit_id), false));
    }

    let current = current.expect("checked above for non-delete");
    if canonical_hash == current.canonical_hash {
        return Ok((current.id, None, true));
    }

    let before_snapshot = api_audit_snapshot(&current);

    let update_res = sqlx::query_as::<_, ApiRecord>(
        r#"
        UPDATE simmock_apis
        SET directory_id = $1,
            protocol = $2,
            method = $3,
            path = $4,
            match_type = $5,
            priority = $6,
            sort_order = $7,
            name = $8,
            description = $9,
            pre_steps = $10,
            post_steps = $11,
            grpc_spec = $12,
            assertions = $13,
            canonical_hash = $14,
            updated_at = NOW()
        WHERE id = $15 AND project_id = $16
        RETURNING
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        "#,
    )
    .bind(directory_id)
    .bind(&protocol)
    .bind(&method)
    .bind(&path)
    .bind(&match_type)
    .bind(priority)
    .bind(sort_order)
    .bind(&name)
    .bind(&description)
    .bind(&pre_steps)
    .bind(&post_steps)
    .bind(&grpc_spec)
    .bind(&assertions)
    .bind(&canonical_hash)
    .bind(api_id)
    .bind(project_id)
    .fetch_one(&mut **tx)
    .await;

    let updated = match update_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "还原后的协议、方法与路径与同项目下现有接口冲突",
                    "Restored API protocol, method, and path conflict with an existing API in this project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "指定目录不存在或已被并发删除",
                    "Directory not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let new_audit_id = record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "api.restore", "api")
            .with_project_id(Some(project_id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "protocol": updated.protocol,
                "method": updated.method,
                "path": updated.path,
                "name": updated.name,
                "restored_from_audit_id": source_row.id,
                "restored_from_action": source_row.action
            }))
            .with_snapshots(Some(before_snapshot), Some(api_audit_snapshot(&updated)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok((updated.id, Some(new_audit_id), false))
}

#[allow(clippy::too_many_arguments)]
async fn restore_example_in_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    source_row: &AuditLogRestoreRow,
    verb: &str,
    project_id: Uuid,
    snap_obj: &serde_json::Map<String, Value>,
    _warnings: &mut Vec<RestoreWarning>,
) -> Result<(Uuid, Option<Uuid>, bool), ServerError> {
    let example_id = snap_req_uuid(snap_obj, "id", source_row.target_id.as_deref())?;
    let detail_api_id = source_row
        .detail
        .as_object()
        .and_then(|d| snap_opt_str(d, "api_id"));
    let api_id = snap_req_uuid(snap_obj, "api_id", detail_api_id)?;

    lock_project_for_audit_restore(tx, project_id).await?;
    // Lock parent API first (same order as `examples.rs`).
    lock_api_in_project(&mut **tx, project_id, api_id).await?;

    if verb == "delete" {
        let ex_snap: ExampleSnapshot = serde_json::from_value(Value::Object(snap_obj.clone()))
            .map_err(|_| {
                ServerError::bad_request(
                    "响应模板快照字段不完整或格式无效，无法还原",
                    "Response template snapshot is incomplete or malformed and cannot be restored",
                )
            })?;
        validate_example_snapshot_fields(&ex_snap)?;

        if ex_snap.is_default {
            sqlx::query(
                "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW() WHERE api_id = $1 AND is_default = TRUE",
            )
            .bind(api_id)
            .execute(&mut **tx)
            .await?;
        }

        let insert_res = sqlx::query_as::<_, ExampleRecord>(
            r#"
            INSERT INTO simmock_api_examples (
                id, api_id, name, match_headers, match_query, match_body, match_mode,
                match_path_params, pre_steps, status_code, response_headers, response_body,
                response_format, asset_refs, response_delay, delay_strategy, delay_min,
                delay_max, asset_delivery, is_recorded, is_default, sort_order,
                sse_events, ws_rules, latest_version_no
            )
            VALUES (
                $1, $2, $3, $4, $5, $6, $7,
                $8, $9, $10, $11, $12,
                $13, $14, $15, $16, $17,
                $18, $19, $20, $21, $22,
                $23, $24, 1
            )
            RETURNING
                id, api_id, name, match_headers, match_query, match_body, match_mode,
                match_path_params, pre_steps, status_code, response_headers, response_body,
                response_format, asset_refs, response_delay, delay_strategy, delay_min,
                delay_max, asset_delivery, is_recorded, is_default, sort_order,
                sse_events, ws_rules, latest_version_no, created_at, updated_at
            "#,
        )
        .bind(example_id)
        .bind(api_id)
        .bind(&ex_snap.name)
        .bind(&ex_snap.match_headers)
        .bind(&ex_snap.match_query)
        .bind(&ex_snap.match_body)
        .bind(&ex_snap.match_mode)
        .bind(&ex_snap.match_path_params)
        .bind(&ex_snap.pre_steps)
        .bind(ex_snap.status_code)
        .bind(&ex_snap.response_headers)
        .bind(&ex_snap.response_body)
        .bind(&ex_snap.response_format)
        .bind(&ex_snap.asset_refs)
        .bind(ex_snap.response_delay)
        .bind(&ex_snap.delay_strategy)
        .bind(ex_snap.delay_min)
        .bind(ex_snap.delay_max)
        .bind(&ex_snap.asset_delivery)
        .bind(ex_snap.is_recorded)
        .bind(ex_snap.is_default)
        .bind(ex_snap.sort_order)
        .bind(&ex_snap.sse_events)
        .bind(&ex_snap.ws_rules)
        .fetch_one(&mut **tx)
        .await;

        let restored = match insert_res {
            Ok(rec) => rec,
            Err(err) => {
                if unique_violation_constraint(&err).is_some() {
                    return Err(ServerError::conflict(
                        "该响应模板已存在，或同接口下已有同名响应模板",
                        "This response template already exists, or another template with the same name exists on this API",
                    ));
                }
                if is_foreign_key_violation(&err) {
                    return Err(ServerError::not_found(
                        "所属接口不存在",
                        "Parent API not found",
                    ));
                }
                return Err(ServerError::from(err));
            }
        };

        let ver_snapshot = serde_json::to_value(ExampleSnapshot::from(&restored))
            .map_err(|_| ServerError::internal_error())?;
        sqlx::query(
            r#"
            INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
            VALUES ($1, 1, $2, 'rollback', $3)
            "#,
        )
        .bind(restored.id)
        .bind(&ver_snapshot)
        .bind(principal.as_user().map(|u| u.user_id))
        .execute(&mut **tx)
        .await?;

        let new_audit_id = record_audit_log(
            &mut **tx,
            AuditLogEntry::from_principal(principal, "example.restore", "example")
                .with_project_id(Some(project_id))
                .with_target_id(restored.id.to_string())
                .with_detail(json!({
                    "api_id": api_id,
                    "name": restored.name,
                    "version_no": restored.latest_version_no,
                    "restored_from_audit_id": source_row.id,
                    "restored_from_action": source_row.action
                }))
                .with_snapshots(None, Some(example_audit_snapshot(&restored)))
                .with_snapshot_encryption(&ctx.state.config.master_key)
                .with_request_id(Some(ctx.request_id.clone()))
                .with_client_ip(ctx.client_ip.clone()),
        )
        .await?;

        return Ok((restored.id, Some(new_audit_id), false));
    }

    // Update / rollback / restore existing example
    let current = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE id = $1 AND api_id = $2
        FOR UPDATE
        "#,
    )
    .bind(example_id)
    .bind(api_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| {
        ServerError::not_found(
            format!("响应模板 {example_id} 已不存在，无法还原"),
            format!("Response template {example_id} no longer exists"),
        )
    })?;

    let current_ex_snap = ExampleSnapshot::from(&current);
    let mut merged_val =
        serde_json::to_value(&current_ex_snap).map_err(|_| ServerError::internal_error())?;
    if let Value::Object(ref mut merged_map) = merged_val {
        for (k, v) in snap_obj {
            merged_map.insert(k.clone(), v.clone());
        }
    }
    let ex_snap: ExampleSnapshot = serde_json::from_value(merged_val).map_err(|_| {
        ServerError::bad_request(
            "响应模板快照字段不完整或格式无效，无法还原",
            "Response template snapshot is incomplete or malformed and cannot be restored",
        )
    })?;
    validate_example_snapshot_fields(&ex_snap)?;

    let current_val =
        serde_json::to_value(&current_ex_snap).map_err(|_| ServerError::internal_error())?;
    let target_val = serde_json::to_value(&ex_snap).map_err(|_| ServerError::internal_error())?;
    if current_val == target_val {
        return Ok((current.id, None, true));
    }

    let before_snapshot = example_audit_snapshot(&current);

    if ex_snap.is_default {
        sqlx::query(
            "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW() WHERE api_id = $1 AND id <> $2 AND is_default = TRUE",
        )
        .bind(api_id)
        .bind(example_id)
        .execute(&mut **tx)
        .await?;
    }

    let new_version = next_version_number(current.latest_version_no)?;

    let update_res = sqlx::query_as::<_, ExampleRecord>(
        r#"
        UPDATE simmock_api_examples
        SET name = $1,
            match_headers = $2,
            match_query = $3,
            match_body = $4,
            match_mode = $5,
            match_path_params = $6,
            pre_steps = $7,
            status_code = $8,
            response_headers = $9,
            response_body = $10,
            response_format = $11,
            asset_refs = $12,
            response_delay = $13,
            delay_strategy = $14,
            delay_min = $15,
            delay_max = $16,
            asset_delivery = $17,
            is_recorded = $18,
            is_default = $19,
            sort_order = $20,
            sse_events = $21,
            ws_rules = $22,
            latest_version_no = $23,
            updated_at = NOW()
        WHERE id = $24 AND api_id = $25
        RETURNING
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        "#,
    )
    .bind(&ex_snap.name)
    .bind(&ex_snap.match_headers)
    .bind(&ex_snap.match_query)
    .bind(&ex_snap.match_body)
    .bind(&ex_snap.match_mode)
    .bind(&ex_snap.match_path_params)
    .bind(&ex_snap.pre_steps)
    .bind(ex_snap.status_code)
    .bind(&ex_snap.response_headers)
    .bind(&ex_snap.response_body)
    .bind(&ex_snap.response_format)
    .bind(&ex_snap.asset_refs)
    .bind(ex_snap.response_delay)
    .bind(&ex_snap.delay_strategy)
    .bind(ex_snap.delay_min)
    .bind(ex_snap.delay_max)
    .bind(&ex_snap.asset_delivery)
    .bind(ex_snap.is_recorded)
    .bind(ex_snap.is_default)
    .bind(ex_snap.sort_order)
    .bind(&ex_snap.sse_events)
    .bind(&ex_snap.ws_rules)
    .bind(new_version)
    .bind(example_id)
    .bind(api_id)
    .fetch_one(&mut **tx)
    .await;

    let updated = match update_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "还原后的响应模板名称与同接口下现有模板冲突",
                    "Restored response template name conflicts with an existing template on this API",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let ver_snapshot = serde_json::to_value(ExampleSnapshot::from(&updated))
        .map_err(|_| ServerError::internal_error())?;
    sqlx::query(
        r#"
        INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
        VALUES ($1, $2, $3, 'rollback', $4)
        "#,
    )
    .bind(updated.id)
    .bind(new_version)
    .bind(&ver_snapshot)
    .bind(principal.as_user().map(|u| u.user_id))
    .execute(&mut **tx)
    .await?;

    trim_example_versions(tx, updated.id).await?;

    let new_audit_id = record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "example.restore", "example")
            .with_project_id(Some(project_id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "api_id": api_id,
                "name": updated.name,
                "version_no": new_version,
                "restored_from_audit_id": source_row.id,
                "restored_from_action": source_row.action
            }))
            .with_snapshots(Some(before_snapshot), Some(example_audit_snapshot(&updated)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok((updated.id, Some(new_audit_id), false))
}

#[allow(clippy::too_many_arguments)]
async fn restore_directory_in_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    source_row: &AuditLogRestoreRow,
    verb: &str,
    project_id: Uuid,
    snap_obj: &serde_json::Map<String, Value>,
    warnings: &mut Vec<RestoreWarning>,
) -> Result<(Uuid, Option<Uuid>, bool), ServerError> {
    let dir_id = snap_req_uuid(snap_obj, "id", source_row.target_id.as_deref())?;
    let name = validate_directory_name(snap_req_str(snap_obj, "name")?)?;
    let path = normalize_directory_path(snap_req_str(snap_obj, "path")?)?;
    let opt_sort_order = snap_opt_i32_strict(snap_obj, "sort_order")?;
    let has_parent_key = snap_obj.contains_key("parent_id");
    let parsed_parent_id = snap_opt_uuid(snap_obj, "parent_id")?;

    lock_project_for_audit_restore(tx, project_id).await?;
    acquire_directory_tree_lock(tx, project_id).await?;

    let current: Option<DirectoryRecord> = if verb == "delete" {
        None
    } else {
        Some(
            sqlx::query_as::<_, DirectoryRecord>(
                r#"
                SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
                FROM simmock_directories
                WHERE id = $1 AND project_id = $2
                FOR UPDATE
                "#,
            )
            .bind(dir_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                ServerError::not_found(
                    format!("目录 {dir_id} 已不存在，无法还原"),
                    format!("Directory {dir_id} no longer exists"),
                )
            })?,
        )
    };

    let sort_order = opt_sort_order.unwrap_or_else(|| current.as_ref().map_or(0, |c| c.sort_order));
    let mut parent_id = if has_parent_key {
        parsed_parent_id
    } else {
        current.as_ref().and_then(|c| c.parent_id)
    };

    if let Some(pid) = parent_id {
        if pid == dir_id {
            return Err(ServerError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "server.directory_cycle",
                "目录不能将自身设为父目录",
                "Directory cannot be set as its own parent",
            ));
        }
        let parent_exists: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2",
        )
        .bind(pid)
        .bind(project_id)
        .fetch_optional(&mut **tx)
        .await?;
        if parent_exists.is_none() {
            parent_id = None;
            warnings.push(RestoreWarning {
                code: "directory_parent_missing",
                message: "原父目录已不存在，该目录已还原至项目根目录".to_string(),
                message_en: "Original parent directory no longer exists; directory was restored to the project root".to_string(),
            });
        } else if verb != "delete" {
            let forms_cycle: bool = sqlx::query_scalar(
                r#"
                WITH RECURSIVE ancestors AS (
                    SELECT id, parent_id, 0 AS depth
                    FROM simmock_directories
                    WHERE id = $1 AND project_id = $2
                    UNION ALL
                    SELECT d.id, d.parent_id, a.depth + 1
                    FROM simmock_directories d
                    JOIN ancestors a ON d.id = a.parent_id
                    WHERE d.project_id = $2 AND a.depth < 1024
                )
                SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = $3)
                "#,
            )
            .bind(pid)
            .bind(project_id)
            .bind(dir_id)
            .fetch_one(&mut **tx)
            .await?;

            if forms_cycle {
                return Err(ServerError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "server.directory_cycle",
                    "不能将子孙目录设为父目录（存在循环引用）",
                    "Cannot assign a descendant directory as parent (cycle detected)",
                ));
            }
        }
    }

    let canonical_hash = compute_directory_hash(parent_id, &path, &name, sort_order)?;

    if verb == "delete" {
        let insert_res = sqlx::query_as::<_, DirectoryRecord>(
            r#"
            INSERT INTO simmock_directories (
                id, project_id, parent_id, path, name, sort_order, canonical_hash
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
            "#,
        )
        .bind(dir_id)
        .bind(project_id)
        .bind(parent_id)
        .bind(&path)
        .bind(&name)
        .bind(sort_order)
        .bind(&canonical_hash)
        .fetch_one(&mut **tx)
        .await;

        let restored = match insert_res {
            Ok(rec) => rec,
            Err(err) => {
                if unique_violation_constraint(&err).is_some() {
                    return Err(ServerError::conflict(
                        "该目录已存在，或同项目下已存在相同路径的目录",
                        "This directory already exists, or another directory with this path already exists in the project",
                    ));
                }
                if is_foreign_key_violation(&err) {
                    return Err(ServerError::not_found(
                        "所属项目或父目录不存在",
                        "Parent project or directory not found",
                    ));
                }
                return Err(ServerError::from(err));
            }
        };

        let new_audit_id = record_audit_log(
            &mut **tx,
            AuditLogEntry::from_principal(principal, "directory.restore", "directory")
                .with_project_id(Some(project_id))
                .with_target_id(restored.id.to_string())
                .with_detail(json!({
                    "path": restored.path,
                    "name": restored.name,
                    "parent_id": restored.parent_id,
                    "restored_from_audit_id": source_row.id,
                    "restored_from_action": source_row.action
                }))
                .with_snapshots(None, Some(directory_audit_snapshot(&restored)))
                .with_snapshot_encryption(&ctx.state.config.master_key)
                .with_request_id(Some(ctx.request_id.clone()))
                .with_client_ip(ctx.client_ip.clone()),
        )
        .await?;

        return Ok((restored.id, Some(new_audit_id), false));
    }

    let current = current.expect("checked above for non-delete");
    if canonical_hash == current.canonical_hash {
        return Ok((current.id, None, true));
    }

    let before_snapshot = directory_audit_snapshot(&current);

    let update_res = sqlx::query_as::<_, DirectoryRecord>(
        r#"
        UPDATE simmock_directories
        SET parent_id = $1,
            path = $2,
            name = $3,
            sort_order = $4,
            canonical_hash = $5,
            updated_at = NOW()
        WHERE id = $6 AND project_id = $7
        RETURNING id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
        "#,
    )
    .bind(parent_id)
    .bind(&path)
    .bind(&name)
    .bind(sort_order)
    .bind(&canonical_hash)
    .bind(dir_id)
    .bind(project_id)
    .fetch_one(&mut **tx)
    .await;

    let updated = match update_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "还原后的目录路径与同项目下现有目录冲突",
                    "Restored directory path conflicts with an existing directory in this project",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let new_audit_id = record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "directory.restore", "directory")
            .with_project_id(Some(project_id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "path": updated.path,
                "name": updated.name,
                "parent_id": updated.parent_id,
                "restored_from_audit_id": source_row.id,
                "restored_from_action": source_row.action
            }))
            .with_snapshots(
                Some(before_snapshot),
                Some(directory_audit_snapshot(&updated)),
            )
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok((updated.id, Some(new_audit_id), false))
}

#[allow(clippy::too_many_arguments)]
async fn restore_environment_in_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    source_row: &AuditLogRestoreRow,
    verb: &str,
    project_id: Uuid,
    snap_obj: &serde_json::Map<String, Value>,
    warnings: &mut Vec<RestoreWarning>,
) -> Result<(Uuid, Option<Uuid>, bool), ServerError> {
    let env_id = snap_req_uuid(snap_obj, "id", source_row.target_id.as_deref())?;
    let slug = validate_env_slug(snap_req_str(snap_obj, "slug")?)?;
    let name = validate_env_name(snap_req_str(snap_obj, "name")?)?;
    let opt_scope = snap_opt_str_strict(snap_obj, "scope")?;
    let opt_is_default = snap_opt_bool_strict(snap_obj, "is_default")?;
    let opt_variables = snap_opt_array_strict(snap_obj, "variables")?;
    let opt_secret_keys = snap_opt_array_strict(snap_obj, "secret_keys")?;

    // Lock parent project row first (same order as `environments.rs`).
    lock_project_for_audit_restore(tx, project_id).await?;

    let current: Option<EnvironmentRow> = if verb == "delete" {
        None
    } else {
        Some(
            sqlx::query_as::<_, EnvironmentRow>(
                r#"
                SELECT
                    id, project_id, slug, name, scope, is_default,
                    variables_json, secrets_ciphertext, canonical_hash,
                    created_at, updated_at
                FROM simmock_environments
                WHERE id = $1 AND project_id = $2
                FOR UPDATE
                "#,
            )
            .bind(env_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                ServerError::not_found(
                    format!("环境 {env_id} 已不存在，无法还原"),
                    format!("Environment {env_id} no longer exists"),
                )
            })?,
        )
    };

    let scope_str = opt_scope.unwrap_or_else(|| current.as_ref().map_or("server", |c| c.scope.as_str()));
    let scope_enum = validate_env_scope(scope_str)?;
    let scope = env_scope_str(scope_enum);
    let is_default = opt_is_default.unwrap_or_else(|| current.as_ref().is_some_and(|c| c.is_default));

    let parsed_vars: Vec<EnvVariableSpec> = match opt_variables {
        Some(v) => parse_variables_json(&v),
        None if !snap_obj.contains_key("variables") => current
            .as_ref()
            .map(|c| parse_variables_json(&c.variables_json))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let variables = validate_and_sanitize_env_variables(parsed_vars)?;

    let declared_secret_keys: BTreeSet<String> = variables
        .iter()
        .filter(|v| v.is_secret)
        .map(|v| v.key.clone())
        .collect();

    let snapshot_secret_keys: Vec<String> = opt_secret_keys
        .as_ref()
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && declared_secret_keys.contains(s))
                .collect()
        })
        .unwrap_or_default();

    let variables_json =
        serde_json::to_value(&variables).map_err(|_| ServerError::internal_error())?;
    let canonical_hash = compute_env_hash(&slug, &name, scope_enum, is_default, variables)?;

    if verb == "delete" {
        if is_default {
            sqlx::query(
                "UPDATE simmock_environments SET is_default = FALSE, updated_at = NOW() WHERE project_id = $1 AND scope = $2 AND is_default = TRUE",
            )
            .bind(project_id)
            .bind(scope)
            .execute(&mut **tx)
            .await?;
        }

        let insert_res = sqlx::query_as::<_, EnvironmentRow>(
            r#"
            INSERT INTO simmock_environments (
                id, project_id, slug, name, scope, is_default,
                variables_json, secrets_ciphertext, canonical_hash
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, $8)
            RETURNING
                id, project_id, slug, name, scope, is_default,
                variables_json, secrets_ciphertext, canonical_hash,
                created_at, updated_at
            "#,
        )
        .bind(env_id)
        .bind(project_id)
        .bind(&slug)
        .bind(&name)
        .bind(scope)
        .bind(is_default)
        .bind(&variables_json)
        .bind(&canonical_hash)
        .fetch_one(&mut **tx)
        .await;

        let restored_row = match insert_res {
            Ok(r) => r,
            Err(err) => {
                if unique_violation_constraint(&err).is_some() {
                    return Err(ServerError::conflict(
                        "该环境已存在，或同项目下已存在相同 slug 的环境",
                        "This environment already exists, or another environment with this `slug` already exists in the project",
                    ));
                }
                return Err(ServerError::from(err));
            }
        };

        let after_dto = row_to_dto(&ctx.state.config.master_key, restored_row)?;
        if !snapshot_secret_keys.is_empty() {
            let joined = snapshot_secret_keys.join(", ");
            warnings.push(RestoreWarning {
                code: "environment_secrets_missing",
                message: format!(
                    "环境结构与非敏感变量已还原；原有敏感变量（{joined}）的密钥值未存入审计快照，请在环境配置中重新填写"
                ),
                message_en: format!(
                    "Environment structure and non-secret variables restored; secret values for ({joined}) are not stored in audit snapshots — please re-enter them in environment settings"
                ),
            });
        }

        let new_audit_id = record_audit_log(
            &mut **tx,
            AuditLogEntry::from_principal(principal, "environment.restore", "environment")
                .with_project_id(Some(project_id))
                .with_target_id(after_dto.id.to_string())
                .with_detail(json!({
                    "slug": after_dto.slug,
                    "name": after_dto.name,
                    "scope": after_dto.scope,
                    "is_default": after_dto.is_default,
                    "has_secret": after_dto.has_secret,
                    "restored_from_audit_id": source_row.id,
                    "restored_from_action": source_row.action
                }))
                .with_snapshots(None, Some(environment_audit_snapshot(&after_dto)))
                .with_snapshot_encryption(&ctx.state.config.master_key)
                .with_request_id(Some(ctx.request_id.clone()))
                .with_client_ip(ctx.client_ip.clone()),
        )
        .await?;

        return Ok((after_dto.id, Some(new_audit_id), false));
    }

    let current = current.expect("checked above for non-delete");
    if canonical_hash == current.canonical_hash {
        return Ok((current.id, None, true));
    }

    let before_dto = row_to_dto(&ctx.state.config.master_key, current.clone())?;
    let before_snapshot = environment_audit_snapshot(&before_dto);

    // Preserve currently stored ciphertext values for still-declared secret keys.
    let mut secret_map = decrypt_env_secrets_map(
        &ctx.state.config.master_key,
        project_id,
        env_id,
        current.secrets_ciphertext.as_deref(),
    )?;
    secret_map.retain(|k, _| declared_secret_keys.contains(k));

    let missing_secret_keys: Vec<String> = snapshot_secret_keys
        .into_iter()
        .filter(|k| !secret_map.contains_key(k))
        .collect();

    let secrets_ciphertext = encrypt_env_secrets_map(
        &ctx.state.config.master_key,
        project_id,
        env_id,
        &secret_map,
    )?;

    if is_default {
        sqlx::query(
            "UPDATE simmock_environments SET is_default = FALSE, updated_at = NOW() WHERE project_id = $1 AND scope = $2 AND is_default = TRUE AND id <> $3",
        )
        .bind(project_id)
        .bind(scope)
        .bind(env_id)
        .execute(&mut **tx)
        .await?;
    }

    let update_res = sqlx::query_as::<_, EnvironmentRow>(
        r#"
        UPDATE simmock_environments
        SET slug = $1,
            name = $2,
            scope = $3,
            is_default = $4,
            variables_json = $5,
            secrets_ciphertext = $6,
            canonical_hash = $7,
            updated_at = NOW()
        WHERE id = $8 AND project_id = $9
        RETURNING
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash,
            created_at, updated_at
        "#,
    )
    .bind(&slug)
    .bind(&name)
    .bind(scope)
    .bind(is_default)
    .bind(&variables_json)
    .bind(&secrets_ciphertext)
    .bind(&canonical_hash)
    .bind(env_id)
    .bind(project_id)
    .fetch_one(&mut **tx)
    .await;

    let updated_row = match update_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "还原后的环境 slug 与同项目下现有环境冲突",
                    "Restored environment `slug` conflicts with an existing environment in this project",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let after_dto = row_to_dto(&ctx.state.config.master_key, updated_row)?;

    if !missing_secret_keys.is_empty() {
        let joined = missing_secret_keys.join(", ");
        warnings.push(RestoreWarning {
            code: "environment_secrets_missing",
            message: format!(
                "非敏感变量与环境结构已还原；以下敏感变量的密钥值未保存在审计快照中且当前缺失，请在环境配置中重新填写：{joined}"
            ),
            message_en: format!(
                "Non-secret variables and environment structure restored; secret values for ({joined}) are not stored in audit snapshots and are currently unset — please re-enter them in environment settings"
            ),
        });
    }

    let new_audit_id = record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "environment.restore", "environment")
            .with_project_id(Some(project_id))
            .with_target_id(after_dto.id.to_string())
            .with_detail(json!({
                "slug": after_dto.slug,
                "name": after_dto.name,
                "scope": after_dto.scope,
                "is_default": after_dto.is_default,
                "has_secret": after_dto.has_secret,
                "restored_from_audit_id": source_row.id,
                "restored_from_action": source_row.action
            }))
            .with_snapshots(
                Some(before_snapshot),
                Some(environment_audit_snapshot(&after_dto)),
            )
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok((after_dto.id, Some(new_audit_id), false))
}

#[allow(clippy::too_many_arguments)]
async fn restore_project_in_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    actor_user_id: Uuid,
    source_row: &AuditLogRestoreRow,
    verb: &str,
    snap_obj: &serde_json::Map<String, Value>,
    can_toggle_privileged: bool,
    warnings: &mut Vec<RestoreWarning>,
) -> Result<(Uuid, Option<Uuid>, bool), ServerError> {
    let project_id = snap_req_uuid(snap_obj, "id", source_row.target_id.as_deref())?;
    let name = snap_req_str(snap_obj, "name")?.trim().to_string();
    validate_max_chars(&name, 120, "项目名称", "Project name")?;

    let opt_description = snap_opt_str_strict(snap_obj, "description")?;
    let opt_faker_locale = snap_opt_str_strict(snap_obj, "faker_locale")?;
    let opt_base_path = snap_opt_str_strict(snap_obj, "base_path")?;
    let opt_default_port = snap_opt_i32_strict(snap_obj, "default_port")?;
    let opt_is_public = snap_opt_bool_strict(snap_obj, "is_public")?;
    let opt_is_disabled = snap_opt_bool_strict(snap_obj, "is_disabled")?;
    let opt_record_misses = snap_opt_bool_strict(snap_obj, "record_misses")?;
    let opt_log_retention: Option<i32> = match snap_obj.get("log_retention_days") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let days = v
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|&n| n > 0)
                .ok_or_else(|| {
                    ServerError::bad_request(
                        "快照中 log_retention_days 必须为正整数",
                        "Snapshot `log_retention_days` must be a positive integer",
                    )
                })?;
            Some(days)
        }
    };
    let opt_global_headers = snap_opt_object_strict(snap_obj, "global_headers")?;
    let opt_upstream_proxy = snap_opt_object_strict(snap_obj, "upstream_proxy")?;
    let opt_cors_origins = match snap_obj.get("cors_origins") {
        None | Some(Value::Null) => None,
        Some(v @ Value::Array(_)) | Some(v @ Value::String(_)) => Some(v.clone()),
        Some(_) => {
            return Err(ServerError::bad_request(
                "审计快照字段 `cors_origins` 格式无效",
                "Audit snapshot field `cors_origins` has invalid format",
            ));
        }
    };

    let current: Option<ProjectRecord> = if verb == "delete" {
        None
    } else {
        Some(
            sqlx::query_as::<_, ProjectRecord>(
                r#"
                SELECT
                    id, code, name, description, faker_locale, base_path, default_port,
                    global_headers, cors_origins, upstream_proxy, default_datasource_id,
                    owner_id, is_public, is_disabled, record_misses, log_retention_days,
                    created_at, updated_at
                FROM simmock_projects
                WHERE id = $1
                FOR UPDATE
                "#,
            )
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                ServerError::not_found(
                    format!("项目 {project_id} 已不存在，无法还原"),
                    format!("Project {project_id} no longer exists"),
                )
            })?,
        )
    };

    let description = match opt_description {
        Some(v) => v.to_string(),
        None if snap_obj.contains_key("description") => String::new(),
        None => current
            .as_ref()
            .map_or_else(String::new, |c| c.description.clone()),
    };
    let faker_locale = match opt_faker_locale.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => v.to_string(),
        None if snap_obj.contains_key("faker_locale") => "zh_CN".to_string(),
        None => current
            .as_ref()
            .map_or_else(|| "zh_CN".to_string(), |c| c.faker_locale.clone()),
    };
    validate_max_chars(&faker_locale, 16, "Faker 语言区域", "faker_locale")?;
    let base_path = match opt_base_path {
        Some(v) => v.trim().to_string(),
        None if snap_obj.contains_key("base_path") => String::new(),
        None => current
            .as_ref()
            .map_or_else(String::new, |c| c.base_path.clone()),
    };
    validate_max_chars(&base_path, 255, "基础路径", "base_path")?;
    let default_port = opt_default_port
        .unwrap_or_else(|| current.as_ref().map_or(8080, |c| c.default_port));
    if !(1..=65535).contains(&default_port) {
        return Err(ServerError::bad_request(
            "快照中 default_port 必须在 1 到 65535 之间",
            "Snapshot `default_port` must be between 1 and 65535",
        ));
    }
    let is_public = opt_is_public.unwrap_or_else(|| current.as_ref().is_some_and(|c| c.is_public));
    let is_disabled =
        opt_is_disabled.unwrap_or_else(|| current.as_ref().is_some_and(|c| c.is_disabled));
    let record_misses =
        opt_record_misses.unwrap_or_else(|| current.as_ref().is_some_and(|c| c.record_misses));
    let log_retention_days = if snap_obj.contains_key("log_retention_days") {
        opt_log_retention
    } else {
        current.as_ref().and_then(|c| c.log_retention_days)
    };
    let global_headers = opt_global_headers.unwrap_or_else(|| {
        if !snap_obj.contains_key("global_headers") {
            current
                .as_ref()
                .map_or_else(|| json!({}), |c| c.global_headers.clone())
        } else {
            json!({})
        }
    });
    let cors_origins = if snap_obj.contains_key("cors_origins") {
        opt_cors_origins
    } else {
        current.as_ref().and_then(|c| c.cors_origins.clone())
    };
    let upstream_proxy = if snap_obj.contains_key("upstream_proxy") {
        opt_upstream_proxy
    } else {
        current.as_ref().and_then(|c| c.upstream_proxy.clone())
    };

    if verb == "delete" {
        let code = snap_req_str(snap_obj, "code")?.trim().to_string();
        validate_project_code(&code)?;
        let desired_owner = snap_opt_uuid(snap_obj, "owner_id")?.unwrap_or(actor_user_id);
        let owner_exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM simmock_users WHERE id = $1")
                .bind(desired_owner)
                .fetch_optional(&mut **tx)
                .await?;
        let resolved_owner = if owner_exists.is_some() {
            desired_owner
        } else {
            warnings.push(RestoreWarning {
                code: "project_owner_reassigned",
                message: "原项目负责人账号已不存在，项目负责人已自动指派为当前操作管理员".to_string(),
                message_en: "Original project owner no longer exists; ownership was assigned to the acting administrator".to_string(),
            });
            actor_user_id
        };

        let insert_res = sqlx::query_as::<_, ProjectRecord>(
            r#"
            INSERT INTO simmock_projects (
                id, code, name, description, faker_locale, base_path, default_port,
                global_headers, cors_origins, upstream_proxy, default_datasource_id,
                owner_id, is_public, is_disabled, record_misses, log_retention_days
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, NULL, $11, $12, $13, $14, $15)
            RETURNING
                id, code, name, description, faker_locale, base_path, default_port,
                global_headers, cors_origins, upstream_proxy, default_datasource_id,
                owner_id, is_public, is_disabled, record_misses, log_retention_days,
                created_at, updated_at
            "#,
        )
        .bind(project_id)
        .bind(&code)
        .bind(&name)
        .bind(&description)
        .bind(&faker_locale)
        .bind(&base_path)
        .bind(default_port)
        .bind(&global_headers)
        .bind(&cors_origins)
        .bind(&upstream_proxy)
        .bind(resolved_owner)
        .bind(is_public)
        .bind(is_disabled)
        .bind(record_misses)
        .bind(log_retention_days)
        .fetch_one(&mut **tx)
        .await;

        let restored = match insert_res {
            Ok(p) => p,
            Err(err) => {
                if unique_violation_constraint(&err).is_some() {
                    return Err(ServerError::conflict(
                        "该项目已存在，或相同项目标识 code 已被占用",
                        "This project already exists, or another project already uses the same `code`",
                    ));
                }
                return Err(ServerError::from(err));
            }
        };

        sqlx::query(
            "INSERT INTO simmock_project_members (project_id, user_id, role) VALUES ($1, $2, 'owner') ON CONFLICT (project_id, user_id) DO NOTHING",
        )
        .bind(restored.id)
        .bind(resolved_owner)
        .execute(&mut **tx)
        .await?;

        warnings.push(RestoreWarning {
            code: "project_cascade_children_not_restored",
            message: "项目基础配置已恢复；原随项目级联删除的目录、接口、响应模板与环境未自动重建，请按对应审计记录或备份恢复".to_string(),
            message_en: "Project settings restored; directories, APIs, templates, and environments removed by cascade were not recreated automatically — restore them from their audit entries or a backup".to_string(),
        });

        let new_audit_id = record_audit_log(
            &mut **tx,
            AuditLogEntry::from_principal(principal, "project.restore", "project")
                .with_project_id(Some(restored.id))
                .with_target_id(restored.id.to_string())
                .with_detail(json!({
                    "code": restored.code,
                    "name": restored.name,
                    "is_public": restored.is_public,
                    "restored_from_audit_id": source_row.id,
                    "restored_from_action": source_row.action
                }))
                .with_snapshots(None, Some(project_audit_snapshot(&restored)))
                .with_snapshot_encryption(&ctx.state.config.master_key)
                .with_request_id(Some(ctx.request_id.clone()))
                .with_client_ip(ctx.client_ip.clone()),
        )
        .await?;

        return Ok((restored.id, Some(new_audit_id), false));
    }

    let current = current.expect("checked above for non-delete");
    if !can_toggle_privileged
        && (is_public != current.is_public || is_disabled != current.is_disabled)
    {
        return Err(ServerError::forbidden(
            "仅项目负责人（Owner）或超级管理员可还原项目的公开可见性或禁用状态",
            "Only the project owner or a super administrator can restore `is_public` or `is_disabled`",
        ));
    }

    if current.name == name
        && current.description == description
        && current.faker_locale == faker_locale
        && current.base_path == base_path
        && current.default_port == default_port
        && current.is_public == is_public
        && current.is_disabled == is_disabled
        && current.record_misses == record_misses
        && current.log_retention_days == log_retention_days
        && current.global_headers == global_headers
        && current.cors_origins == cors_origins
        && current.upstream_proxy == upstream_proxy
    {
        return Ok((current.id, None, true));
    }

    let before_snapshot = project_audit_snapshot(&current);

    let updated = sqlx::query_as::<_, ProjectRecord>(
        r#"
        UPDATE simmock_projects
        SET name = $1,
            description = $2,
            faker_locale = $3,
            base_path = $4,
            default_port = $5,
            is_public = $6,
            is_disabled = $7,
            record_misses = $8,
            log_retention_days = $9,
            global_headers = $10,
            cors_origins = $11,
            upstream_proxy = $12,
            updated_at = NOW()
        WHERE id = $13
        RETURNING
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        "#,
    )
    .bind(&name)
    .bind(&description)
    .bind(&faker_locale)
    .bind(&base_path)
    .bind(default_port)
    .bind(is_public)
    .bind(is_disabled)
    .bind(record_misses)
    .bind(log_retention_days)
    .bind(&global_headers)
    .bind(&cors_origins)
    .bind(&upstream_proxy)
    .bind(project_id)
    .fetch_one(&mut **tx)
    .await?;

    let new_audit_id = record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "project.restore", "project")
            .with_project_id(Some(updated.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "code": updated.code,
                "name": updated.name,
                "is_public": updated.is_public,
                "is_disabled": updated.is_disabled,
                "default_port": updated.default_port,
                "restored_from_audit_id": source_row.id,
                "restored_from_action": source_row.action
            }))
            .with_snapshots(
                Some(before_snapshot),
                Some(project_audit_snapshot(&updated)),
            )
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok((updated.id, Some(new_audit_id), false))
}
