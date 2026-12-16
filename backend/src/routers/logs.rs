use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_matcher::{templatize, TemplatizeOptions};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::apis::validate_protocol;
use crate::routers::examples::ExampleRecord;
use crate::routers::{
    escape_like_pattern, extract_uuid_prefix_filter, parse_uuid_or_prefix_param, parse_uuid_param,
    push_uuid_filter, RequestContext, UuidFilter,
};

#[derive(Debug, Clone, Serialize, FromRow)]
struct RequestLogSummary {
    id: Uuid,
    project_id: Option<Uuid>,
    api_id: Option<Uuid>,
    example_id: Option<Uuid>,
    protocol: String,
    api_name: Option<String>,
    example_name: Option<String>,
    request_method: Option<String>,
    request_path: Option<String>,
    response_status: Option<i32>,
    latency_ms: Option<i32>,
    delay_ms: Option<i32>,
    total_ms: Option<i32>,
    client_ip: Option<String>,
    matched_rule: Option<String>,
    ai_step_id: Option<Uuid>,
    ai_actor: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct RequestLogDetail {
    id: Uuid,
    project_id: Option<Uuid>,
    api_id: Option<Uuid>,
    example_id: Option<Uuid>,
    protocol: String,
    api_name: Option<String>,
    example_name: Option<String>,
    request_method: Option<String>,
    request_path: Option<String>,
    request_headers: Option<Value>,
    request_query: Option<Value>,
    request_body: Option<String>,
    response_status: Option<i32>,
    response_headers: Option<Value>,
    response_body: Option<String>,
    response_body_raw: Option<String>,
    match_diagnostics: Option<Value>,
    ai_step_id: Option<Uuid>,
    ai_actor: Option<String>,
    latency_ms: Option<i32>,
    delay_ms: Option<i32>,
    total_ms: Option<i32>,
    client_ip: Option<String>,
    matched_rule: Option<String>,
    steps_detail: Option<Value>,
    created_at: DateTime<Utc>,
}

/// `GET /api/projects/{project_ref}/logs` — paginated query of partitioned request logs (`Viewer+`).
pub async fn list_logs(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let (page, page_size, offset) = ctx.pagination()?;

    let protocol_filter = match ctx.query_param("protocol") {
        Some(raw) if !raw.trim().is_empty() => Some(validate_protocol(&raw)?),
        _ => None,
    };
    let api_id_filter = match ctx.query_param("api_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_or_prefix_param(&raw, "接口 ID", "api_id")?)
        }
        _ => None,
    };
    let example_id_filter = match ctx.query_param("example_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_or_prefix_param(&raw, "模板 ID", "example_id")?)
        }
        _ => None,
    };
    let method_filter = ctx
        .query_param("method")
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty());
    let path_filter = ctx
        .query_param("path")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like_pattern(&s)));
    let api_name_filter = ctx
        .query_param("api_name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like_pattern(&s)));
    let matched_only = matches!(
        ctx.query_param("matched_only")
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("true" | "1")
    );
    let unmatched_only = matches!(
        ctx.query_param("unmatched_only")
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("true" | "1")
    );
    let status_filter = match ctx.query_param("status") {
        Some(raw) if !raw.trim().is_empty() => {
            let code: i32 = raw.trim().parse().map_err(|_| {
                ServerError::validation_failed(
                    "状态码过滤参数 status 必须为整数",
                    "Query parameter `status` must be an integer",
                )
            })?;
            Some(code)
        }
        _ => None,
    };
    let q_raw = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let q_id_filter = q_raw
        .as_deref()
        .and_then(extract_uuid_prefix_filter);
    let q_filter = q_raw.map(|s| format!("%{}%", escape_like_pattern(&s)));

    let push_log_filters = |qb: &mut QueryBuilder<'_, Postgres>,
                            proto: &Option<String>,
                            aid: &Option<UuidFilter>,
                            eid: &Option<UuidFilter>,
                            method: &Option<String>,
                            path_pat: &Option<String>,
                            api_name_pat: &Option<String>,
                            matched: bool,
                            unmatched: bool,
                            status: Option<i32>,
                            q_pat: &Option<String>,
                            q_uid: &Option<UuidFilter>| {
        if let Some(ref proto) = proto {
            qb.push(" AND protocol = ");
            qb.push_bind(proto.clone());
        }
        if let Some(ref aid) = aid {
            qb.push(" AND");
            push_uuid_filter(qb, "api_id", aid);
        }
        if let Some(ref eid) = eid {
            qb.push(" AND");
            push_uuid_filter(qb, "example_id", eid);
        }
        if let Some(ref m) = method {
            qb.push(" AND UPPER(COALESCE(request_method, '')) = ");
            qb.push_bind(m.clone());
        }
        if let Some(ref p) = path_pat {
            qb.push(" AND request_path ILIKE ");
            qb.push_bind(p.clone());
            qb.push(" ESCAPE '\\'");
        }
        if let Some(ref an) = api_name_pat {
            qb.push(" AND api_name ILIKE ");
            qb.push_bind(an.clone());
            qb.push(" ESCAPE '\\'");
        }
        if matched {
            qb.push(" AND api_id IS NOT NULL");
        } else if unmatched {
            qb.push(" AND api_id IS NULL");
        }
        if let Some(st) = status {
            qb.push(" AND response_status = ");
            qb.push_bind(st);
        }
        if let Some(ref pattern) = q_pat {
            qb.push(" AND (request_path ILIKE ");
            qb.push_bind(pattern.clone());
            qb.push(" ESCAPE '\\' OR api_name ILIKE ");
            qb.push_bind(pattern.clone());
            qb.push(" ESCAPE '\\' OR example_name ILIKE ");
            qb.push_bind(pattern.clone());
            qb.push(" ESCAPE '\\'");
            if let Some(ref uf) = q_uid {
                qb.push(" OR");
                push_uuid_filter(qb, "id", uf);
                qb.push(" OR");
                push_uuid_filter(qb, "api_id", uf);
                qb.push(" OR");
                push_uuid_filter(qb, "example_id", uf);
            }
            qb.push(")");
        }
    };

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_request_logs WHERE project_id = ");
    count_qb.push_bind(project.id);
    push_log_filters(
        &mut count_qb,
        &protocol_filter,
        &api_id_filter,
        &example_id_filter,
        &method_filter,
        &path_filter,
        &api_name_filter,
        matched_only,
        unmatched_only,
        status_filter,
        &q_filter,
        &q_id_filter,
    );

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, project_id, api_id, example_id, protocol, api_name, example_name,
            request_method, request_path, response_status, latency_ms, delay_ms,
            total_ms, client_ip, matched_rule, ai_step_id, ai_actor, created_at
        FROM simmock_request_logs
        WHERE project_id = 
        "#,
    );
    list_qb.push_bind(project.id);
    push_log_filters(
        &mut list_qb,
        &protocol_filter,
        &api_id_filter,
        &example_id_filter,
        &method_filter,
        &path_filter,
        &api_name_filter,
        matched_only,
        unmatched_only,
        status_filter,
        &q_filter,
        &q_id_filter,
    );
    list_qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let items = list_qb
        .build_query_as::<RequestLogSummary>()
        .fetch_all(&ctx.state.pool)
        .await?;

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

/// `GET /api/projects/{project_ref}/logs/{log_id}` — fetches full log details (`Viewer+`).
pub async fn get_log(
    ctx: &RequestContext,
    project_ref: &str,
    log_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let log_id = parse_uuid_param(log_id_raw, "日志 ID", "log ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let log = sqlx::query_as::<_, RequestLogDetail>(
        r#"
        SELECT
            id, project_id, api_id, example_id, protocol, api_name, example_name,
            request_method, request_path, request_headers, request_query, request_body,
            response_status, response_headers, response_body, response_body_raw,
            match_diagnostics, ai_step_id, ai_actor, latency_ms, delay_ms, total_ms,
            client_ip, matched_rule, steps_detail, created_at
        FROM simmock_request_logs
        WHERE project_id = $1 AND id = $2
        "#,
    )
    .bind(project.id)
    .bind(log_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("请求日志不存在", "Request log not found"))?;

    Ok(json_response(StatusCode::OK, &json!({ "log": log })))
}

/// `DELETE /api/projects/{project_ref}/logs` — clears all request logs for the project (`Admin+` JWT only; `smp_` tokens rejected).
pub async fn clear_logs(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    const CLEAR_BATCH_SIZE: i64 = 5_000;
    let mut deleted_count: u64 = 0;

    loop {
        let result = sqlx::query(
            r#"
            DELETE FROM simmock_request_logs
            WHERE (id, created_at) IN (
                SELECT id, created_at
                FROM simmock_request_logs
                WHERE project_id = $1
                LIMIT $2
            )
            "#,
        )
        .bind(project.id)
        .bind(CLEAR_BATCH_SIZE)
        .execute(&ctx.state.pool)
        .await?;

        let affected = result.rows_affected();
        deleted_count = deleted_count.saturating_add(affected);
        if affected < u64::try_from(CLEAR_BATCH_SIZE).unwrap_or(u64::MAX) {
            break;
        }
    }

    let mut tx = ctx.state.pool.begin().await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "request_logs.clear", "request_log")
            .with_project_id(Some(project.id))
            .with_target_id(project.id.to_string())
            .with_detail(json!({
                "deleted_count": deleted_count
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "deleted_count": deleted_count }),
    ))
}

/// Deletes expired request logs for a single project in bounded batches of `batch_size`.
pub async fn cleanup_expired_logs_for_project(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    retention_days: i32,
    batch_size: i64,
) -> Result<u64, ServerError> {
    if retention_days <= 0 {
        return Ok(0);
    }
    let batch = batch_size.clamp(100, 50_000);
    let mut total_deleted: u64 = 0;

    loop {
        let res = sqlx::query(
            r#"
            DELETE FROM simmock_request_logs
            WHERE (id, created_at) IN (
                SELECT id, created_at
                FROM simmock_request_logs
                WHERE project_id = $1
                  AND created_at < NOW() - make_interval(days => $2)
                ORDER BY created_at ASC
                LIMIT $3
            )
            "#,
        )
        .bind(project_id)
        .bind(retention_days)
        .bind(batch)
        .execute(pool)
        .await?;

        let affected = res.rows_affected();
        total_deleted = total_deleted.saturating_add(affected);
        if affected < u64::try_from(batch).unwrap_or(u64::MAX) {
            break;
        }
    }

    Ok(total_deleted)
}

/// Runs batched expired log cleanup across all projects with positive `log_retention_days`.
pub async fn cleanup_all_expired_logs(
    pool: &sqlx::PgPool,
    batch_size: i64,
) -> Result<u64, ServerError> {
    let projects: Vec<(Uuid, i32)> = sqlx::query_as(
        "SELECT id, log_retention_days FROM simmock_projects WHERE log_retention_days IS NOT NULL AND log_retention_days > 0",
    )
    .fetch_all(pool)
    .await?;

    let mut total = 0u64;
    for (project_id, retention_days) in projects {
        let deleted =
            cleanup_expired_logs_for_project(pool, project_id, retention_days, batch_size).await?;
        total = total.saturating_add(deleted);
    }
    Ok(total)
}

/// `POST /api/projects/{project_ref}/logs/cleanup` — manually deletes expired request logs per `log_retention_days` (`Admin+`).
pub async fn cleanup_project_logs(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let Some(retention_days) = project.log_retention_days.filter(|d| *d > 0) else {
        return Err(ServerError::validation_failed(
            "该项目未配置正整数日志保留天数（log_retention_days）",
            "Project does not have a positive `log_retention_days` configured",
        ));
    };

    let batch_size = ctx.state.settings_snapshot().log_cleanup_batch;
    let deleted_count = cleanup_expired_logs_for_project(
        &ctx.state.pool,
        project.id,
        retention_days,
        batch_size,
    )
    .await?;

    record_audit_log(
        &ctx.state.pool,
        AuditLogEntry::from_principal(&principal, "request_logs.cleanup", "request_log")
            .with_project_id(Some(project.id))
            .with_target_id(project.id.to_string())
            .with_detail(json!({
                "retention_days": retention_days,
                "deleted_count": deleted_count
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "deleted_count": deleted_count,
            "retention_days": retention_days
        }),
    ))
}

/// `GET /api/projects/{project_ref}/logs/stats` — aggregates request metrics (`Viewer+`).
pub async fn get_log_stats(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let now = Utc::now();
    let until = match ctx.query_param("until") {
        Some(raw) if !raw.trim().is_empty() => DateTime::parse_from_rfc3339(raw.trim())
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|_| {
                ServerError::validation_failed(
                    "参数 until 必须为有效 RFC3339 时间",
                    "Query parameter `until` must be a valid RFC3339 timestamp",
                )
            })?,
        _ => now,
    };
    let since = match ctx.query_param("since") {
        Some(raw) if !raw.trim().is_empty() => DateTime::parse_from_rfc3339(raw.trim())
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|_| {
                ServerError::validation_failed(
                    "参数 since 必须为有效 RFC3339 时间",
                    "Query parameter `since` must be a valid RFC3339 timestamp",
                )
            })?,
        _ => until - Duration::hours(24),
    };
    let bucket = match ctx.query_param("bucket").as_deref().map(str::trim) {
        Some("day") => "day",
        Some("hour") | Some("") | None => "hour",
        Some(_) => {
            return Err(ServerError::validation_failed(
                "参数 bucket 仅支持 hour 或 day",
                "Query parameter `bucket` must be `hour` or `day`",
            ));
        }
    };

    #[derive(FromRow)]
    struct SummaryRow {
        total: i64,
        matched: i64,
        unmatched: i64,
        errors: i64,
        avg_ms: Option<f64>,
        p50_ms: Option<f64>,
        p95_ms: Option<f64>,
        p99_ms: Option<f64>,
    }

    let summary_row = sqlx::query_as::<_, SummaryRow>(
        r#"
        SELECT
            COUNT(*)::bigint AS total,
            COUNT(*) FILTER (WHERE example_id IS NOT NULL)::bigint AS matched,
            COUNT(*) FILTER (WHERE example_id IS NULL)::bigint AS unmatched,
            COUNT(*) FILTER (WHERE COALESCE(response_status, 200) >= 500)::bigint AS errors,
            AVG(total_ms)::float8 AS avg_ms,
            PERCENTILE_CONT(0.50) WITHIN GROUP (ORDER BY total_ms)::float8 AS p50_ms,
            PERCENTILE_CONT(0.95) WITHIN GROUP (ORDER BY total_ms)::float8 AS p95_ms,
            PERCENTILE_CONT(0.99) WITHIN GROUP (ORDER BY total_ms)::float8 AS p99_ms
        FROM simmock_request_logs
        WHERE project_id = $1 AND created_at >= $2 AND created_at <= $3
        "#,
    )
    .bind(project.id)
    .bind(since)
    .bind(until)
    .fetch_one(&ctx.state.pool)
    .await?;

    let span_secs = (until - since).num_seconds().max(1) as f64;
    let total_f = summary_row.total as f64;
    let hit_rate = if summary_row.total > 0 {
        summary_row.matched as f64 / total_f
    } else {
        0.0
    };
    let error_rate = if summary_row.total > 0 {
        summary_row.errors as f64 / total_f
    } else {
        0.0
    };
    let qps = total_f / span_secs;

    #[derive(Serialize, FromRow)]
    struct TimelineRow {
        bucket: DateTime<Utc>,
        total: i64,
        matched: i64,
        errors: i64,
        unmatched: i64,
        avg_ms: Option<f64>,
    }

    let timeline_rows = sqlx::query_as::<_, TimelineRow>(
        r#"
        SELECT
            date_trunc($1, created_at) AS bucket,
            COUNT(*)::bigint AS total,
            COUNT(*) FILTER (WHERE example_id IS NOT NULL)::bigint AS matched,
            COUNT(*) FILTER (WHERE COALESCE(response_status, 200) >= 500)::bigint AS errors,
            COUNT(*) FILTER (WHERE example_id IS NULL)::bigint AS unmatched,
            AVG(total_ms)::float8 AS avg_ms
        FROM simmock_request_logs
        WHERE project_id = $2 AND created_at >= $3 AND created_at <= $4
        GROUP BY 1
        ORDER BY 1 ASC
        "#,
    )
    .bind(bucket)
    .bind(project.id)
    .bind(since)
    .bind(until)
    .fetch_all(&ctx.state.pool)
    .await?;

    let status_rows: Vec<(i32, i64)> = sqlx::query_as(
        r#"
        SELECT COALESCE(response_status, 0) AS status, COUNT(*)::bigint AS cnt
        FROM simmock_request_logs
        WHERE project_id = $1 AND created_at >= $2 AND created_at <= $3
        GROUP BY 1
        ORDER BY cnt DESC, status ASC
        LIMIT 20
        "#,
    )
    .bind(project.id)
    .bind(since)
    .bind(until)
    .fetch_all(&ctx.state.pool)
    .await?;

    let unmatched_rows: Vec<(String, i64)> = sqlx::query_as(
        r#"
        SELECT COALESCE(request_path, '') AS path, COUNT(*)::bigint AS cnt
        FROM simmock_request_logs
        WHERE project_id = $1 AND created_at >= $2 AND created_at <= $3 AND example_id IS NULL
        GROUP BY 1
        ORDER BY cnt DESC
        LIMIT 10
        "#,
    )
    .bind(project.id)
    .bind(since)
    .bind(until)
    .fetch_all(&ctx.state.pool)
    .await?;

    #[derive(Serialize, FromRow)]
    struct TopApiRow {
        api_id: Uuid,
        api_name: Option<String>,
        method: Option<String>,
        path: Option<String>,
        count: i64,
        avg_ms: Option<f64>,
        max_ms: Option<i32>,
    }

    let top_apis = sqlx::query_as::<_, TopApiRow>(
        r#"
        SELECT
            api_id,
            MAX(api_name) AS api_name,
            MAX(request_method) AS method,
            MAX(request_path) AS path,
            COUNT(*)::bigint AS count,
            AVG(total_ms)::float8 AS avg_ms,
            MAX(total_ms) AS max_ms
        FROM simmock_request_logs
        WHERE project_id = $1 AND created_at >= $2 AND created_at <= $3 AND api_id IS NOT NULL
        GROUP BY api_id
        ORDER BY avg_ms DESC NULLS LAST, count DESC
        LIMIT 10
        "#,
    )
    .bind(project.id)
    .bind(since)
    .bind(until)
    .fetch_all(&ctx.state.pool)
    .await?;

    #[derive(Serialize, FromRow)]
    struct NeverHitRow {
        id: Uuid,
        name: String,
        api_id: Uuid,
        api_name: Option<String>,
        method: Option<String>,
        path: Option<String>,
    }

    let never_hit_stubs = sqlx::query_as::<_, NeverHitRow>(
        r#"
        SELECT
            e.id,
            e.name,
            a.id AS api_id,
            a.name AS api_name,
            a.method,
            a.path
        FROM simmock_api_examples e
        INNER JOIN simmock_apis a ON a.id = e.api_id
        WHERE a.project_id = $1
          AND NOT EXISTS (
              SELECT 1 FROM simmock_request_logs l
              WHERE l.project_id = $1
                AND l.example_id = e.id
                AND l.created_at >= $2
                AND l.created_at <= $3
          )
        ORDER BY e.created_at DESC
        LIMIT 20
        "#,
    )
    .bind(project.id)
    .bind(since)
    .bind(until)
    .fetch_all(&ctx.state.pool)
    .await?;

    let status_codes: Vec<Value> = status_rows
        .iter()
        .map(|(status, count)| json!({ "status": status, "count": count }))
        .collect();
    let status_buckets: Vec<Value> = status_rows
        .iter()
        .map(|(status, count)| json!({ "bucket": status.to_string(), "count": count }))
        .collect();
    let top_unmatched: Vec<Value> = unmatched_rows
        .into_iter()
        .map(|(path, count)| json!({ "path": path, "count": count }))
        .collect();
    let series: Vec<Value> = timeline_rows
        .iter()
        .map(|r| {
            json!({
                "ts": r.bucket,
                "total": r.total,
                "matched": r.matched,
                "unmatched": r.unmatched,
                "errors": r.errors,
                "avg_ms": r.avg_ms
            })
        })
        .collect();

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "since": since,
            "until": until,
            "bucket": bucket,
            "total": summary_row.total,
            "matched": summary_row.matched,
            "unmatched": summary_row.unmatched,
            "hit_rate": hit_rate,
            "summary": {
                "total": summary_row.total,
                "matched": summary_row.matched,
                "unmatched": summary_row.unmatched,
                "errors": summary_row.errors,
                "hit_rate": hit_rate,
                "error_rate": error_rate,
                "qps": qps,
                "avg_ms": summary_row.avg_ms,
                "p50_ms": summary_row.p50_ms,
                "p95_ms": summary_row.p95_ms,
                "p99_ms": summary_row.p99_ms
            },
            "timeline": timeline_rows,
            "series": series,
            "status_codes": status_codes,
            "status_buckets": status_buckets,
            "top_unmatched": top_unmatched,
            "top_slow": top_apis,
            "top_apis": top_apis,
            "never_hit_stubs": never_hit_stubs
        }),
    ))
}

#[derive(Debug, Default, Deserialize)]
struct LogToExampleBody {
    #[serde(default)]
    confirm_raw: bool,
}

/// `POST /api/projects/{project_ref}/logs/{log_id}/to-example` — records a log entry into an API example (`Member+`).
pub async fn log_to_example(
    ctx: &RequestContext,
    project_ref: &str,
    log_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let log_id = parse_uuid_param(log_id_raw, "日志 ID", "log ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: LogToExampleBody = if ctx.body.is_empty() {
        LogToExampleBody::default()
    } else {
        ctx.parse_json()?
    };

    let log = sqlx::query_as::<_, RequestLogDetail>(
        r#"
        SELECT
            id, project_id, api_id, example_id, protocol, api_name, example_name,
            request_method, request_path, request_headers, request_query, request_body,
            response_status, response_headers, response_body, response_body_raw,
            match_diagnostics, ai_step_id, ai_actor, latency_ms, delay_ms, total_ms,
            client_ip, matched_rule, steps_detail, created_at
        FROM simmock_request_logs
        WHERE project_id = $1 AND id = $2
        "#,
    )
    .bind(project.id)
    .bind(log_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("请求日志不存在", "Request log not found"))?;

    if !body.confirm_raw
        && log.response_body_raw.is_some()
        && log.response_body_raw.as_deref() != log.response_body.as_deref()
    {
        return Err(ServerError::new(
            StatusCode::CONFLICT,
            "server.log_raw_confirm_required",
            "该日志包含脱敏前原始响应，请确认是否使用原文创建示例",
            "This log contains an unredacted raw response; confirm before recording raw body",
        ));
    }

    let raw_body = if body.confirm_raw {
        log.response_body_raw
            .as_deref()
            .or(log.response_body.as_deref())
            .unwrap_or_default()
            .to_string()
    } else {
        log.response_body.as_deref().unwrap_or_default().to_string()
    };

    let final_body = if body.confirm_raw {
        raw_body
    } else if let Ok(parsed_json) = serde_json::from_str::<Value>(&raw_body) {
        let templatized = templatize(&parsed_json, &TemplatizeOptions::default());
        serde_json::to_string_pretty(&templatized).unwrap_or(raw_body)
    } else {
        raw_body
    };

    let mut tx = ctx.state.pool.begin().await?;
    let method = log
        .request_method
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("GET")
        .to_ascii_uppercase();
    let path = log
        .request_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("/")
        .to_string();
    let protocol = if log.protocol.trim().is_empty() {
        "http".to_string()
    } else {
        log.protocol.trim().to_ascii_lowercase()
    };

    let existing_api_id: Option<Uuid> = if let Some(aid) = log.api_id {
        sqlx::query_scalar("SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2 FOR UPDATE")
            .bind(aid)
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        sqlx::query_scalar(
            "SELECT id FROM simmock_apis WHERE project_id = $1 AND protocol = $2 AND method = $3 AND path = $4 FOR UPDATE",
        )
        .bind(project.id)
        .bind(&protocol)
        .bind(&method)
        .bind(&path)
        .fetch_optional(&mut *tx)
        .await?
    };

    let api_id = if let Some(aid) = existing_api_id {
        aid
    } else {
        let api_name = log
            .api_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{method} {path}"));
        let api_hash = simmock_protocol::canonical_sha256(&json!({
            "directory_id": null,
            "protocol": &protocol,
            "method": &method,
            "path": &path,
            "match_type": "exact",
            "priority": 0,
            "sort_order": 0,
            "name": &api_name,
            "description": "",
            "pre_steps": [],
            "post_steps": [],
            "grpc_spec": null,
            "assertions": []
        }))
        .map_err(|_| ServerError::internal_error())?;

        sqlx::query_scalar(
            r#"
            INSERT INTO simmock_apis (
                project_id, directory_id, protocol, method, path, match_type,
                priority, sort_order, name, description, pre_steps, post_steps,
                grpc_spec, assertions, canonical_hash
            )
            VALUES ($1, NULL, $2, $3, $4, 'exact', 0, 0, $5, '', '[]'::jsonb, '[]'::jsonb, NULL, '[]'::jsonb, $6)
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(&protocol)
        .bind(&method)
        .bind(&path)
        .bind(&api_name)
        .bind(&api_hash)
        .fetch_one(&mut *tx)
        .await?
    };

    let status_code = log.response_status.unwrap_or(200).clamp(100, 599);
    let response_headers = log
        .response_headers
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let short_suffix = &log.id.simple().to_string()[..6];
    let ex_name = format!("录制响应-{short_suffix}");
    let response_format = if serde_json::from_str::<Value>(&final_body).is_ok() {
        "json"
    } else {
        "text"
    };

    let example = sqlx::query_as::<_, ExampleRecord>(
        r#"
        INSERT INTO simmock_api_examples (
            api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no
        )
        VALUES (
            $1, $2, '{}'::jsonb, '{}'::jsonb, '{}'::jsonb, 'all',
            '{}'::jsonb, '[]'::jsonb, $3, $4, $5,
            $6, '[]'::jsonb, 0, 'none', NULL,
            NULL, NULL, TRUE, FALSE, 0,
            NULL, NULL, 1
        )
        RETURNING
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        "#,
    )
    .bind(api_id)
    .bind(&ex_name)
    .bind(status_code)
    .bind(&response_headers)
    .bind(&final_body)
    .bind(response_format)
    .fetch_one(&mut *tx)
    .await?;

    let snapshot = json!({
        "name": example.name,
        "match_headers": example.match_headers,
        "match_query": example.match_query,
        "match_body": example.match_body,
        "match_mode": example.match_mode,
        "match_path_params": example.match_path_params,
        "pre_steps": example.pre_steps,
        "status_code": example.status_code,
        "response_headers": example.response_headers,
        "response_body": example.response_body,
        "response_format": example.response_format,
        "asset_refs": example.asset_refs,
        "response_delay": example.response_delay,
        "delay_strategy": example.delay_strategy,
        "delay_min": example.delay_min,
        "delay_max": example.delay_max,
        "asset_delivery": example.asset_delivery,
        "is_recorded": example.is_recorded,
        "is_default": example.is_default,
        "sort_order": example.sort_order,
        "sse_events": example.sse_events,
        "ws_rules": example.ws_rules,
    });

    sqlx::query(
        r#"
        INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
        VALUES ($1, 1, $2, 'recorded', $3)
        "#,
    )
    .bind(example.id)
    .bind(&snapshot)
    .bind(principal.as_user().map(|u| u.user_id))
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "request_log.to_example", "example")
            .with_project_id(Some(project.id))
            .with_target_id(example.id.to_string())
            .with_detail(json!({ "log_id": log.id, "api_id": api_id }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "api_id": api_id,
            "example": example
        }),
    ))
}
