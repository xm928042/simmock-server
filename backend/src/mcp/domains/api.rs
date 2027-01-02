//! `api` domain handlers (`api_get`, `api_versions_list`, `api_import_preview`, `api_export`).

use serde_json::{json, Value};
use simmock_protocol::importers::{export_api_to_curl, import_auto};
use simmock_protocol::mcp::{McpErrorPayload, RedactOptions};
use simmock_protocol::ImportOptions;
use sqlx::FromRow;
use uuid::Uuid;

use crate::ai::probe;
use crate::auth::AuthPrincipal;
use crate::mcp::domains::{map_server_err, redact_mcp_payload, req_str, req_uuid, resolve_viewer_project};
use crate::state::AppState;

/// Handles `api_get`.
pub async fn handle_api_get(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let api_id = req_uuid(args, "api_id")?;
    let raw = probe::get_api_detail(&state.pool, principal, project.id, api_id)
        .await
        .map_err(map_server_err)?;
    Ok(redact_mcp_payload(
        &raw,
        &RedactOptions {
            max_text_bytes: 16_384,
            include_bodies: true,
        },
    ))
}

/// Handles `api_versions_list` (example snapshot history for rollback support).
pub async fn handle_api_versions_list(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let example_id = req_uuid(args, "example_id")?;

    let owns_example: Option<Uuid> = sqlx::query_scalar(
        "SELECT e.id FROM simmock_api_examples e
         JOIN simmock_apis a ON a.id = e.api_id
         WHERE e.id = $1 AND a.project_id = $2
         LIMIT 1",
    )
    .bind(example_id)
    .bind(project.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
    if owns_example.is_none() {
        return Err(Box::new(McpErrorPayload::new(
            "mcp.not_found",
            "示例不存在或不属于当前项目",
            "Example not found in the specified project",
            false,
        )));
    }

    #[derive(FromRow)]
    struct VersionRow {
        id: Uuid,
        version_no: i32,
        source: String,
        created_at: chrono::DateTime<chrono::Utc>,
    }
    let rows = sqlx::query_as::<_, VersionRow>(
        "SELECT id, version_no, source, created_at
         FROM simmock_example_versions
         WHERE example_id = $1
         ORDER BY version_no DESC
         LIMIT 50",
    )
    .bind(example_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "version_no": r.version_no,
                "source": r.source,
                "created_at": r.created_at.to_rfc3339(),
            })
        })
        .collect();
    Ok(json!({ "example_id": example_id, "items": items }))
}

/// Handles `api_import_preview` (pure in-memory parse; never writes DB).
pub fn handle_api_import_preview(args: &Value) -> Result<Value, Box<McpErrorPayload>> {
    let content = req_str(args, "content")?;
    let opts = ImportOptions::default();
    let report = import_auto(content, &opts).map_err(|err| {
        Box::new(McpErrorPayload::new(
            err.code,
            err.zh,
            err.en,
            false,
        ))
    })?;
    let apis_preview: Vec<Value> = report
        .project
        .apis
        .iter()
        .take(50)
        .map(|a| {
            json!({
                "key": format!("{}:{}", a.method, a.path),
                "name": a.name,
                "protocol": a.protocol,
                "method": a.method,
                "path": a.path,
                "examples_count": a.examples.len(),
            })
        })
        .collect();
    Ok(json!({
        "detected_format": report.format,
        "api_count": report.project.apis.len(),
        "apis_preview": apis_preview,
        "warnings": report.diagnostics.len(),
        "skipped_scripts": report.skipped_scripts.len(),
    }))
}

/// Handles `api_export` (redacted export of one API as cURL or JSON detail).
pub async fn handle_api_export(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let api_id = req_uuid(args, "api_id")?;
    let format = args
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("json")
        .trim()
        .to_ascii_lowercase();

    let detail = probe::get_api_detail(&state.pool, principal, project.id, api_id)
        .await
        .map_err(map_server_err)?;
    let redacted = redact_mcp_payload(
        &detail,
        &RedactOptions {
            max_text_bytes: 16_384,
            include_bodies: true,
        },
    );

    if format == "curl" {
        let method = redacted["api"]["method"].as_str().unwrap_or("GET");
        let path = redacted["api"]["path"].as_str().unwrap_or("/");
        let base_url = format!("https://<server-host>/mock/{}", project.code);
        let api_spec = simmock_protocol::ApiSpec {
            name: redacted["api"]["name"].as_str().unwrap_or("api").to_owned(),
            protocol: simmock_protocol::ProtocolKind::Http,
            directory_path: String::new(),
            method: method.to_owned(),
            path: path.to_owned(),
            match_type: simmock_matcher::MatchType::Exact,
            priority: 0,
            sort_order: 0,
            description: String::new(),
            pre_steps: Vec::new(),
            post_steps: Vec::new(),
            examples: Vec::new(),
            grpc: None,
            assertions: Vec::new(),
        };
        let curl = export_api_to_curl(&api_spec, &base_url);
        return Ok(json!({ "format": "curl", "content": curl }));
    }

    Ok(json!({ "format": "json", "content": redacted }))
}
