//! Server-side MCP domain handlers.

pub mod api;
pub mod bank;
pub mod change;
pub mod change_ops;
pub mod docs;
pub mod exec;
pub mod logs;
pub mod meta;
pub mod project;
pub mod team;
pub mod template;

use serde_json::Value;
use simmock_protocol::mcp::{redact_mcp_value, McpErrorPayload, RedactOptions};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{
    authorize_project_access, resolve_project, AuthPrincipal, ProjectRecord, ProjectRole,
    TokenScope,
};
use crate::error::ServerError;
use crate::state::AppState;

/// Extracts a required non-empty string field from JSON arguments.
pub(crate) fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, Box<McpErrorPayload>> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Box::new(McpErrorPayload::invalid_request(format!(
                "Missing required string argument '{key}'"
            )))
        })
}

/// Parses a required UUID string field.
pub(crate) fn req_uuid(args: &Value, key: &str) -> Result<Uuid, Box<McpErrorPayload>> {
    let raw = req_str(args, key)?;
    Uuid::parse_str(raw).map_err(|_| {
        Box::new(McpErrorPayload::invalid_request(format!(
            "Argument '{key}' must be a valid UUID"
        )))
    })
}

/// Resolves `project_ref` (or `project_id`) and enforces `ProjectRole::Viewer` access.
///
/// For `smp_` project tokens, cross-project access maps to `mcp.forbidden_scope` so callers
/// receive a clear scope denial and `audit_hook` persists a `denied_scope` row.
pub(crate) async fn resolve_viewer_project(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<ProjectRecord, Box<McpErrorPayload>> {
    let raw_ref = args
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

    if let AuthPrincipal::ProjectToken(tok) = principal {
        // Resolve ONLY the bound project so `smp_` callers cannot enumerate private project codes/UUIDs.
        #[derive(FromRow)]
        struct BoundRefRow {
            id: Uuid,
            code: String,
        }
        let bound = sqlx::query_as::<_, BoundRefRow>(
            "SELECT id, code FROM simmock_projects WHERE id = $1 LIMIT 1",
        )
        .bind(tok.project_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

        let matches_bound = bound.as_ref().is_some_and(|b| {
            raw_ref.eq_ignore_ascii_case(&b.code)
                || Uuid::parse_str(raw_ref).is_ok_and(|u| u == b.id)
        });
        if !matches_bound {
            return Err(Box::new(McpErrorPayload::forbidden_scope(
                "项目服务令牌 (smp_) 仅限访问绑定的单个项目",
                "Project service token (smp_) is restricted to its bound project",
            )));
        }

        let project = resolve_project(&state.pool, &tok.project_id.to_string())
            .await
            .map_err(map_server_err)?;
        authorize_project_access(&state.pool, principal, &project, ProjectRole::Viewer)
            .await
            .map_err(map_server_err)?;
        return Ok(project);
    }

    let project = resolve_project(&state.pool, raw_ref)
        .await
        .map_err(map_server_err)?;

    authorize_project_access(&state.pool, principal, &project, ProjectRole::Viewer)
        .await
        .map_err(map_server_err)?;
    Ok(project)
}

/// Resolves `project_ref` and enforces explicit write access WITHOUT super-admin override.
///
/// - `smp_` tokens MUST have `TokenScope::Write` and match their single bound project (no oracle).
/// - `smu_` / `UserJwt` callers MUST hold an explicit `simmock_project_members` row with role
///   `member`, `admin`, or `owner` on a non-disabled project.
pub(crate) async fn resolve_writable_project_no_superadmin(
    state: &AppState,
    principal: &AuthPrincipal,
    args: &Value,
) -> Result<ProjectRecord, Box<McpErrorPayload>> {
    let raw_ref = args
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

    match principal {
        AuthPrincipal::ProjectToken(tok) => {
            if tok.scope != TokenScope::Write {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "只读项目令牌 (smp_ read) 无权执行写入或调试操作",
                    "Read-only project token (smp_ read) cannot perform write or execution operations",
                )));
            }
            #[derive(FromRow)]
            struct BoundRefRow {
                id: Uuid,
                code: String,
                is_disabled: bool,
            }
            let bound = sqlx::query_as::<_, BoundRefRow>(
                "SELECT id, code, is_disabled FROM simmock_projects WHERE id = $1 LIMIT 1",
            )
            .bind(tok.project_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

            let matches_bound = bound.as_ref().is_some_and(|b| {
                raw_ref.eq_ignore_ascii_case(&b.code)
                    || Uuid::parse_str(raw_ref).is_ok_and(|u| u == b.id)
            });
            if !matches_bound {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "项目服务令牌 (smp_) 仅限访问绑定的单个项目",
                    "Project service token (smp_) is restricted to its bound project",
                )));
            }
            if bound.as_ref().is_some_and(|b| b.is_disabled) {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "目标项目已被禁用",
                    "Target project is disabled",
                )));
            }
            resolve_project(&state.pool, &tok.project_id.to_string())
                .await
                .map_err(map_server_err)
        }
        AuthPrincipal::UserJwt(user) | AuthPrincipal::UserToken { user, .. } => {
            let project = resolve_project(&state.pool, raw_ref)
                .await
                .map_err(map_server_err)?;
            if project.is_disabled {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "目标项目已被禁用，MCP 写入操作不支持超级管理员绕过",
                    "Target project is disabled; MCP writes do not allow super-admin override",
                )));
            }
            let role: Option<String> = sqlx::query_scalar(
                "SELECT role FROM simmock_project_members WHERE project_id = $1 AND user_id = $2 LIMIT 1",
            )
            .bind(project.id)
            .bind(user.user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|_| Box::new(McpErrorPayload::internal_error()))?;

            let allowed = matches!(role.as_deref(), Some("member" | "admin" | "owner"));
            if !allowed {
                return Err(Box::new(McpErrorPayload::forbidden_scope(
                    "MCP 写入需要显式项目成员权限 (member/admin/owner)，不支持超级管理员越权",
                    "MCP write requires explicit project membership (member/admin/owner); super-admin override is disabled",
                )));
            }
            Ok(project)
        }
    }
}

/// Scrubs SimMock-specific `x-mock-token` headers and key-redacts JSON-encoded body strings
/// before delegating to `simmock_protocol::mcp::redact_mcp_value`.
pub fn redact_mcp_payload(value: &Value, opts: &RedactOptions) -> Value {
    let scrubbed = scrub_extra_sensitive(value, opts.include_bodies, 0);
    redact_mcp_value(&scrubbed, opts)
}

fn scrub_extra_sensitive(value: &Value, include_bodies: bool, depth: usize) -> Value {
    if depth >= 32 {
        return Value::String("[MAX_DEPTH_SCRUBBED]".to_owned());
    }
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if k.eq_ignore_ascii_case("x-mock-token") {
                    out.insert(k.clone(), Value::String("[REDACTED]".to_owned()));
                    continue;
                }
                if include_bodies
                    && matches!(k.as_str(), "response_body" | "request_body")
                {
                    if let Some(raw_str) = v.as_str() {
                        if let Ok(parsed) = serde_json::from_str::<Value>(raw_str) {
                            let inner_opts = RedactOptions {
                                max_text_bytes: 16_384,
                                include_bodies: true,
                            };
                            let inner = scrub_extra_sensitive(&parsed, true, depth + 1);
                            let redacted_inner = redact_mcp_value(&inner, &inner_opts);
                            let reencoded = serde_json::to_string(&redacted_inner)
                                .unwrap_or_else(|_| "[REDACTED]".to_owned());
                            out.insert(k.clone(), Value::String(reencoded));
                            continue;
                        }
                    }
                }
                out.insert(k.clone(), scrub_extra_sensitive(v, include_bodies, depth + 1));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| scrub_extra_sensitive(item, include_bodies, depth + 1))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Converts a [`ServerError`] into a structured [`McpErrorPayload`] without leaking internals.
pub(crate) fn map_server_err(err: ServerError) -> Box<McpErrorPayload> {
    let code = match err.status {
        http::StatusCode::UNAUTHORIZED => "mcp.unauthorized",
        http::StatusCode::FORBIDDEN => "mcp.forbidden_scope",
        http::StatusCode::NOT_FOUND => "mcp.not_found",
        http::StatusCode::CONFLICT => "mcp.conflict_digest",
        _ => err.code,
    };
    Box::new(McpErrorPayload::new(code, err.message_zh, err.message_en, false))
}
