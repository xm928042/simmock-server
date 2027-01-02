//! Server-only `team` MCP domain (`audit_logs_query`, `comments_list`, `comment_create`).
//!
//! Security invariants:
//! - `audit_logs_query` is strictly READ-ONLY, rejects `smp_` project tokens before any project
//!   lookup (zero project oracle), requires `ProjectRole::Admin` (`Admin`/`Owner`), NEVER selects
//!   or emits `snapshot_before_raw` / `snapshot_after_raw`, scrubs JSON payloads recursively, and
//!   fences output in `untrusted_content: true`.
//! - ZERO audit delete or restore tools are ever exposed over MCP.
//! - `comments_list` requires `ProjectRole::Viewer`, scrubs comment bodies, and fences output in
//!   `untrusted_content: true`.
//! - `comment_create` requires explicit `Member+` membership (or `smp_ write` bound to that
//!   project) with zero super-admin override, blocks plaintext secrets, validates cross-project
//!   `api_id`/`example_id` ownership, and persists the audit entry inside the same DB transaction.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use simmock_protocol::mcp::{
    redact_mcp_text, scan_forbidden_secrets, wrap_untrusted_content, McpCallMeta, McpErrorPayload,
    RedactOptions,
};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, AuthPrincipal, ProjectRole};
use crate::mcp::audit_hook::channel_str;
use crate::mcp::domains::{
    map_server_err, redact_mcp_payload, req_str, resolve_viewer_project,
    resolve_writable_project_no_superadmin,
};
use crate::state::AppState;

const MAX_COMMENT_CHARS: usize = 4_000;

fn opt_non_empty_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, Box<McpErrorPayload>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed))
            }
        }
        Some(_) => Err(Box::new(McpErrorPayload::invalid_request(format!(
            "Argument '{key}' must be a string"
        )))),
    }
}

fn opt_uuid(args: &Value, key: &str) -> Result<Option<Uuid>, Box<McpErrorPayload>> {
    let Some(raw) = opt_non_empty_str(args, key)? else {
        return Ok(None);
    };
    Uuid::parse_str(raw).map(Some).map_err(|_| {
        Box::new(McpErrorPayload::invalid_request(format!(
            "Argument '{key}' must be a valid UUID"
        )))
    })
}

fn opt_rfc3339(args: &Value, key: &str) -> Result<Option<DateTime<Utc>>, Box<McpErrorPayload>> {
    let Some(raw) = opt_non_empty_str(args, key)? else {
        return Ok(None);
    };
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| Some(dt.with_timezone(&Utc)))
        .map_err(|_| {
            Box::new(McpErrorPayload::invalid_request(format!(
                "Argument '{key}' must be a valid RFC3339 timestamp"
            )))
        })
}

fn parse_pagination(args: &Value) -> (i64, i64) {
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(50)
        .clamp(1, 100);
    let offset = args
        .get("offset")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, 10_000);
    (limit, offset)
}

struct AuditFilters<'a> {
    project_id: Uuid,
    channel: Option<&'a str>,
    tool_name: Option<&'a str>,
    outcome: Option<&'a str>,
    action: Option<&'a str>,
    actor_id: Option<Uuid>,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
}

fn push_audit_filters<'a>(qb: &mut QueryBuilder<'a, Postgres>, f: &AuditFilters<'a>) {
    qb.push(" WHERE project_id = ");
    qb.push_bind(f.project_id);
    if let Some(ch) = f.channel {
        qb.push(" AND detail @> jsonb_build_object('channel', ");
        qb.push_bind(ch);
        qb.push("::text)");
    }
    if let Some(tn) = f.tool_name {
        qb.push(" AND detail @> jsonb_build_object('tool_name', ");
        qb.push_bind(tn);
        qb.push("::text)");
    }
    if let Some(oc) = f.outcome {
        qb.push(" AND detail @> jsonb_build_object('outcome', ");
        qb.push_bind(oc);
        qb.push("::text)");
    }
    if let Some(act) = f.action {
        qb.push(" AND action = ");
        qb.push_bind(act);
    }
    if let Some(aid) = f.actor_id {
        qb.push(" AND actor_id = ");
        qb.push_bind(aid);
    }
    if let Some(since) = f.since {
        qb.push(" AND created_at >= ");
        qb.push_bind(since);
    }
    if let Some(until) = f.until {
        qb.push(" AND created_at <= ");
        qb.push_bind(until);
    }
}

/// Handles `audit_logs_query` (`L0Read`, `Admin`/`Owner` only, strictly read-only, zero raw ciphertext).
pub async fn handle_audit_logs_query(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    // Reject `smp_` tokens before resolving project references (zero cross-project oracle).
    if matches!(principal, AuthPrincipal::ProjectToken(_)) {
        return Err(Box::new(McpErrorPayload::forbidden_scope(
            "项目服务令牌 (smp_) 无权查询项目审计日志",
            "Project service tokens (smp_) are forbidden from querying project audit logs",
        )));
    }

    let project_ref = args
        .get("project_ref")
        .or_else(|| args.get("project_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Box::new(McpErrorPayload::invalid_request(
                "Missing required string argument 'project_ref'",
            ))
        })?;

    let project = resolve_project(&state.pool, project_ref)
        .await
        .map_err(map_server_err)?;
    authorize_project_access(&state.pool, principal, &project, ProjectRole::Admin)
        .await
        .map_err(map_server_err)?;

    let filters = AuditFilters {
        project_id: project.id,
        channel: opt_non_empty_str(args, "channel")?,
        tool_name: opt_non_empty_str(args, "tool_name")?,
        outcome: opt_non_empty_str(args, "outcome")?,
        action: opt_non_empty_str(args, "action")?,
        actor_id: opt_uuid(args, "actor_id")?,
        since: opt_rfc3339(args, "since")?,
        until: opt_rfc3339(args, "until")?,
    };
    let (limit, offset) = parse_pagination(args);

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_audit_logs");
    push_audit_filters(&mut count_qb, &filters);
    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&state.pool)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    #[derive(FromRow)]
    struct AuditQueryRow {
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
    }

    // Strict projection: NEVER select `snapshot_before_raw` or `snapshot_after_raw`.
    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT id, project_id, actor_type, actor_id, actor_label, action, target_type, target_id, detail, request_id, client_ip, created_at, snapshot_before, snapshot_after FROM simmock_audit_logs",
    );
    push_audit_filters(&mut list_qb, &filters);
    list_qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
    list_qb.push_bind(limit);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let rows = list_qb
        .build_query_as::<AuditQueryRow>()
        .fetch_all(&state.pool)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let redact_opts = RedactOptions::default();
    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "project_id": row.project_id,
                "actor_type": row.actor_type,
                "actor_id": row.actor_id,
                "actor_label": redact_mcp_text(&row.actor_label, 256).0,
                "action": row.action,
                "target_type": row.target_type,
                "target_id": row.target_id,
                "detail": redact_mcp_payload(&row.detail, &redact_opts),
                "request_id": row.request_id,
                "client_ip": row.client_ip,
                "created_at": row.created_at.to_rfc3339(),
                "snapshot_before": row.snapshot_before.map(|v| redact_mcp_payload(&v, &redact_opts)),
                "snapshot_after": row.snapshot_after.map(|v| redact_mcp_payload(&v, &redact_opts)),
            })
        })
        .collect();

    Ok(wrap_untrusted_content(
        "audit_logs",
        json!({
            "project_id": project.id,
            "total": total,
            "limit": limit,
            "offset": offset,
            "items": items,
        }),
    ))
}

/// Handles `comments_list` (`L0Read`, `Viewer+`).
pub async fn handle_comments_list(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let api_id_filter = opt_uuid(args, "api_id")?;
    let example_id_filter = opt_uuid(args, "example_id")?;
    let (limit, offset) = parse_pagination(args);

    #[derive(FromRow)]
    struct CommentRow {
        id: Uuid,
        project_id: Uuid,
        api_id: Option<Uuid>,
        example_id: Option<Uuid>,
        user_id: Option<Uuid>,
        username: Option<String>,
        display_name: Option<String>,
        body: String,
        created_at: DateTime<Utc>,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT c.id, c.project_id, c.api_id, c.example_id, c.user_id, u.username, u.display_name, c.body, c.created_at FROM simmock_comments c LEFT JOIN simmock_users u ON u.id = c.user_id WHERE c.project_id = ",
    );
    qb.push_bind(project.id);
    if let Some(aid) = api_id_filter {
        qb.push(" AND c.api_id = ");
        qb.push_bind(aid);
    }
    if let Some(eid) = example_id_filter {
        qb.push(" AND c.example_id = ");
        qb.push_bind(eid);
    }
    qb.push(" ORDER BY c.created_at ASC, c.id ASC LIMIT ");
    qb.push_bind(limit);
    qb.push(" OFFSET ");
    qb.push_bind(offset);

    let rows = qb
        .build_query_as::<CommentRow>()
        .fetch_all(&state.pool)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "project_id": row.project_id,
                "api_id": row.api_id,
                "example_id": row.example_id,
                "user_id": row.user_id,
                "username": row.username,
                "display_name": row.display_name,
                "body": redact_mcp_text(&row.body, MAX_COMMENT_CHARS * 4).0,
                "created_at": row.created_at.to_rfc3339(),
            })
        })
        .collect();

    Ok(wrap_untrusted_content(
        "comments",
        json!({
            "project_id": project.id,
            "limit": limit,
            "offset": offset,
            "items": items,
        }),
    ))
}

/// Handles `comment_create` (`L2Write`, explicit `Member+` without super-admin override, transactional audit).
pub async fn handle_comment_create(
    state: &AppState,
    principal: &AuthPrincipal,
    meta: &McpCallMeta,
    client_ip: Option<&str>,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_writable_project_no_superadmin(state, principal, args).await?;
    let trimmed_body = req_str(args, "body")?;
    if trimmed_body.chars().count() > MAX_COMMENT_CHARS {
        return Err(Box::new(McpErrorPayload::invalid_request(format!(
            "Comment body must not exceed {MAX_COMMENT_CHARS} characters"
        ))));
    }
    if !scan_forbidden_secrets(&json!({ "body": trimmed_body })).is_empty() {
        return Err(Box::new(McpErrorPayload::new(
            "mcp.secret_forbidden",
            "评论内容检测到明文密钥，禁止通过 MCP 写入",
            "Comment body contains forbidden plaintext secrets",
            false,
        )));
    }

    let api_id = opt_uuid(args, "api_id")?;
    let example_id = opt_uuid(args, "example_id")?;

    if let Some(aid) = api_id {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2")
                .bind(aid)
                .bind(project.id)
                .fetch_optional(&state.pool)
                .await
                .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
        if found.is_none() {
            return Err(Box::new(McpErrorPayload::new(
                "mcp.not_found",
                "目标接口不存在或不属于当前项目",
                "Target API not found in this project",
                false,
            )));
        }
    }
    if let Some(eid) = example_id {
        let parent_api: Option<Uuid> = sqlx::query_scalar(
            "SELECT e.api_id FROM simmock_api_examples e INNER JOIN simmock_apis a ON a.id = e.api_id WHERE e.id = $1 AND a.project_id = $2",
        )
        .bind(eid)
        .bind(project.id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
        let Some(owner_api_id) = parent_api else {
            return Err(Box::new(McpErrorPayload::new(
                "mcp.not_found",
                "目标示例不存在或不属于当前项目",
                "Target example not found in this project",
                false,
            )));
        };
        if api_id.is_some_and(|aid| aid != owner_api_id) {
            return Err(Box::new(McpErrorPayload::invalid_request(
                "Argument 'example_id' does not belong to the specified 'api_id'",
            )));
        }
    }

    let user_id = principal.as_user().map(|u| u.user_id);
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    #[derive(FromRow)]
    struct InsertedComment {
        id: Uuid,
        project_id: Uuid,
        api_id: Option<Uuid>,
        example_id: Option<Uuid>,
        created_at: DateTime<Utc>,
    }

    let inserted = sqlx::query_as::<_, InsertedComment>(
        "INSERT INTO simmock_comments (project_id, api_id, example_id, user_id, body)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id, project_id, api_id, example_id, created_at",
    )
    .bind(project.id)
    .bind(api_id)
    .bind(example_id)
    .bind(user_id)
    .bind(trimmed_body)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let audit_entry = AuditLogEntry::from_principal(principal, "mcp.comment_create", "comment")
        .with_project_id(Some(project.id))
        .with_target_id(inserted.id.to_string())
        .with_detail(json!({
            "channel": channel_str(meta.channel),
            "tool_name": "comment_create",
            "outcome": "ok",
            "api_id": inserted.api_id,
            "example_id": inserted.example_id,
        }))
        .with_request_id(Some(meta.request_id.clone()))
        .with_client_ip(client_ip.map(str::to_owned));

    record_audit_log(&mut *tx, audit_entry)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    tx.commit()
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    Ok(json!({
        "id": inserted.id,
        "project_id": inserted.project_id,
        "api_id": inserted.api_id,
        "example_id": inserted.example_id,
        "created_at": inserted.created_at.to_rfc3339(),
    }))
}
