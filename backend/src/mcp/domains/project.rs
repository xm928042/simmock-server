//! `project` domain handlers (`project_list`, `project_overview`, `project_search`, `project_assets_list`).

use serde_json::{json, Value};
use simmock_protocol::mcp::McpErrorPayload;
use sqlx::FromRow;
use uuid::Uuid;

use crate::ai::probe;
use crate::auth::AuthPrincipal;
use crate::mcp::domains::{map_server_err, resolve_viewer_project};
use crate::routers::escape_like_pattern;
use crate::state::AppState;

/// Handles `project_list` (handles both user tokens and single-project `smp_` tokens).
pub async fn handle_project_list(
    state: &AppState,
    principal: &AuthPrincipal,
) -> Result<Value, Box<McpErrorPayload>> {
    if let AuthPrincipal::ProjectToken(tok) = principal {
        #[derive(FromRow)]
        struct BoundProjectRow {
            id: Uuid,
            code: String,
            name: String,
            description: String,
            faker_locale: String,
            base_path: String,
            is_disabled: bool,
        }
        let row = sqlx::query_as::<_, BoundProjectRow>(
            "SELECT id, code, name, description, faker_locale, base_path, is_disabled
             FROM simmock_projects WHERE id = $1 LIMIT 1",
        )
        .bind(tok.project_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;
        let Some(p) = row.filter(|p| !p.is_disabled) else {
            return Ok(json!({ "items": [], "count": 0 }));
        };
        return Ok(json!({
            "items": [{
                "id": p.id,
                "code": p.code,
                "name": p.name,
                "description": p.description,
                "faker_locale": p.faker_locale,
                "base_path": p.base_path,
                "token_bound": true
            }],
            "count": 1
        }));
    }

    probe::list_accessible_projects(&state.pool, principal)
        .await
        .map_err(map_server_err)
}

/// Handles `project_overview`.
pub async fn handle_project_overview(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    probe::get_project_overview(&state.pool, principal, project.id)
        .await
        .map_err(map_server_err)
}

/// Handles `project_search` (scoped strictly to the authorized project).
pub async fn handle_project_search(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    let q = args
        .get("query")
        .or_else(|| args.get("q"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if q.is_empty() {
        return Ok(json!({ "apis": [], "count": 0 }));
    }
    let pattern = format!("%{}%", escape_like_pattern(q));
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(20)
        .clamp(1, 50);

    #[derive(FromRow)]
    struct ApiSearchRow {
        id: Uuid,
        protocol: String,
        method: String,
        path: String,
        name: String,
    }
    let rows = sqlx::query_as::<_, ApiSearchRow>(
        "SELECT id, protocol, method, path, name
         FROM simmock_apis
         WHERE project_id = $1 AND (name ILIKE $2 ESCAPE '\\' OR path ILIKE $2 ESCAPE '\\' OR method ILIKE $2 ESCAPE '\\')
         ORDER BY updated_at DESC
         LIMIT $3",
    )
    .bind(project.id)
    .bind(&pattern)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "protocol": r.protocol,
                "method": r.method,
                "path": r.path,
                "name": r.name
            })
        })
        .collect();
    let count = items.len();
    Ok(json!({ "apis": items, "count": count }))
}

/// Handles `project_assets_list` (metadata only; never returns binary blobs).
pub async fn handle_project_assets_list(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<Value, Box<McpErrorPayload>> {
    let project = resolve_viewer_project(state, principal, args).await?;
    probe::list_project_assets(&state.pool, principal, project.id)
        .await
        .map_err(map_server_err)
}
