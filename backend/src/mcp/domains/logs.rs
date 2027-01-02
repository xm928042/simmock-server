//! `logs` domain handlers (`logs_query`, `logs_inspect_request`).
//!
//! All returned log payloads are scrubbed via `redact_mcp_value` and wrapped with
//! `wrap_untrusted_content("gateway_log", ...)` to fence prompt injections.

use serde_json::{json, Value};
use simmock_protocol::mcp::{wrap_untrusted_content, McpErrorPayload, RedactOptions};
use sqlx::FromRow;
use uuid::Uuid;

use crate::ai::log_analyzer::inspect_single_request_log;
use crate::auth::AuthPrincipal;
use crate::mcp::domains::{map_server_err, redact_mcp_payload, req_uuid, resolve_viewer_project};
use crate::routers::escape_like_pattern;
use crate::state::AppState;

/// Handles `logs_query` (works for both `smu_` and single-project `smp_` tokens).
pub async fn handle_logs_query(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(20)
        .clamp(1, 50);
    let status_filter = args
        .get("status_code")
        .and_then(Value::as_i64)
        .map(|s| s as i32);
    let path_filter = args
        .get("path_contains")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like_pattern(s)));

    #[derive(FromRow)]
    struct LogRow {
        id: Uuid,
        protocol: String,
        api_name: Option<String>,
        example_name: Option<String>,
        request_method: Option<String>,
        request_path: Option<String>,
        request_headers: Option<Value>,
        response_status: Option<i32>,
        latency_ms: Option<i32>,
        matched_rule: Option<String>,
        created_at: chrono::DateTime<chrono::Utc>,
    }

    let rows = sqlx::query_as::<_, LogRow>(
        "SELECT id, protocol, api_name, example_name, request_method, request_path,
                request_headers, response_status, latency_ms, matched_rule, created_at
         FROM simmock_request_logs
         WHERE project_id = $1
           AND ($2::int IS NULL OR response_status = $2)
           AND ($3::text IS NULL OR request_path ILIKE $3 ESCAPE '\\')
         ORDER BY created_at DESC
         LIMIT $4",
    )
    .bind(project.id)
    .bind(status_filter)
    .bind(path_filter.as_deref())
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let redact_opts = RedactOptions {
        max_text_bytes: 2_048,
        include_bodies: false,
    };

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "protocol": r.protocol,
                "api_name": r.api_name,
                "example_name": r.example_name,
                "request_method": r.request_method,
                "request_path": r.request_path,
                "request_headers": r.request_headers.unwrap_or(Value::Null),
                "response_status": r.response_status,
                "latency_ms": r.latency_ms,
                "matched_rule": r.matched_rule,
                "created_at": r.created_at.to_rfc3339(),
            })
        })
        .collect();

    let redacted = redact_mcp_payload(
        &json!({ "project_id": project.id, "items": items }),
        &redact_opts,
    );
    Ok(wrap_untrusted_content("gateway_log", redacted))
}

/// Handles `logs_inspect_request` (offline replay diagnosis for one logged request).
pub async fn handle_logs_inspect_request(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let log_id = req_uuid(args, "log_id")?;

    let diag = inspect_single_request_log(&state.pool, principal, log_id, Some(project.id))
        .await
        .map_err(map_server_err)?;

    let raw = match diag {
        Some(d) => serde_json::to_value(d).map_err(|_| Box::new(McpErrorPayload::internal_error()))?,
        None => json!({ "found": false }),
    };

    let redacted = redact_mcp_payload(
        &raw,
        &RedactOptions {
            max_text_bytes: 4_096,
            include_bodies: false,
        },
    );
    Ok(wrap_untrusted_content("gateway_log", redacted))
}
