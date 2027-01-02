//! `bank` domain handler (`bank_inspect`, strictly zero passwords/secrets).

use serde_json::{json, Value};
use simmock_protocol::mcp::{redact_mcp_value, McpErrorPayload, RedactOptions};

use crate::ai::probe;
use crate::auth::AuthPrincipal;
use crate::mcp::domains::{map_server_err, resolve_viewer_project};
use crate::state::AppState;

/// Handles `bank_inspect` (datasources metadata without credentials + bank operations).
pub async fn handle_bank_inspect(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let datasources = probe::list_project_datasources(&state.pool, principal, project.id)
        .await
        .map_err(map_server_err)?;
    let operations = probe::list_bank_operations(&state.pool, principal, project.id)
        .await
        .map_err(map_server_err)?;

    let scrubbed_ops = redact_mcp_value(
        &operations,
        &RedactOptions {
            max_text_bytes: 8_192,
            include_bodies: false,
        },
    );

    Ok(json!({
        "project_id": project.id,
        "datasources": datasources,
        "operations": scrubbed_ops,
    }))
}
