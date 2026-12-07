use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::apis::validate_protocol;
use crate::routers::{escape_like_pattern, parse_uuid_param, RequestContext};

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
            Some(parse_uuid_param(&raw, "接口 ID", "api_id")?)
        }
        _ => None,
    };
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
    let q_filter = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like_pattern(&s)));

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_request_logs WHERE project_id = ");
    count_qb.push_bind(project.id);
    if let Some(ref proto) = protocol_filter {
        count_qb.push(" AND protocol = ");
        count_qb.push_bind(proto);
    }
    if let Some(aid) = api_id_filter {
        count_qb.push(" AND api_id = ");
        count_qb.push_bind(aid);
    }
    if let Some(st) = status_filter {
        count_qb.push(" AND response_status = ");
        count_qb.push_bind(st);
    }
    if let Some(ref pattern) = q_filter {
        count_qb.push(" AND (request_path ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\' OR api_name ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\' OR example_name ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\')");
    }

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, project_id, api_id, example_id, protocol, api_name, example_name,
            request_method, request_path, response_status, latency_ms, delay_ms,
            total_ms, client_ip, matched_rule, created_at
        FROM simmock_request_logs
        WHERE project_id = 
        "#,
    );
    list_qb.push_bind(project.id);
    if let Some(ref proto) = protocol_filter {
        list_qb.push(" AND protocol = ");
        list_qb.push_bind(proto);
    }
    if let Some(aid) = api_id_filter {
        list_qb.push(" AND api_id = ");
        list_qb.push_bind(aid);
    }
    if let Some(st) = status_filter {
        list_qb.push(" AND response_status = ");
        list_qb.push_bind(st);
    }
    if let Some(ref pattern) = q_filter {
        list_qb.push(" AND (request_path ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\' OR api_name ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\' OR example_name ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\')");
    }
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

    let mut tx = ctx.state.pool.begin().await?;

    let result = sqlx::query("DELETE FROM simmock_request_logs WHERE project_id = $1")
        .bind(project.id)
        .execute(&mut *tx)
        .await?;
    let deleted_count = result.rows_affected();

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
