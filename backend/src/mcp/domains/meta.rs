//! `meta` domain handler (`simmock_capabilities`).

use serde_json::{json, Value};
use simmock_protocol::mcp::{
    canonical_mcp_domains, filter_tools_for_profile, CapabilityManifest, McpDomainProfile,
    McpErrorPayload, McpHostKind, McpWritePolicy, DEFAULT_MCP_PROTOCOL_VERSION,
};

use crate::auth::{AuthPrincipal, TokenScope};
use crate::state::AppState;

/// Handles `simmock_capabilities`.
pub fn handle_capabilities(
    state: &AppState,
    principal: &AuthPrincipal,
    protocol_version: &str,
    profile: &McpDomainProfile,
) -> Result<Value, Box<McpErrorPayload>> {
    let write_enabled = matches!(
        principal,
        AuthPrincipal::UserJwt(_) | AuthPrincipal::UserToken { .. }
    ) || matches!(
        principal,
        AuthPrincipal::ProjectToken(tok) if tok.scope == TokenScope::Write
    );
    let domains_spec = canonical_mcp_domains();
    let visible: Vec<_> =
        filter_tools_for_profile(&domains_spec, McpHostKind::Server, profile, write_enabled)
            .into_iter()
            .filter(|t| crate::mcp::engine::is_active_server_tool(&t.name))
            .collect();

    let mut supported_domains: Vec<String> = Vec::new();
    for t in &visible {
        if !supported_domains.contains(&t.domain) {
            supported_domains.push(t.domain.clone());
        }
    }

    let (auth_scope, write_policy) = match principal {
        AuthPrincipal::UserJwt(u) => (
            if u.is_super_admin {
                "user:jwt:super_admin"
            } else {
                "user:jwt"
            },
            McpWritePolicy::PlanConfirm,
        ),
        AuthPrincipal::UserToken { .. } => ("user:smu", McpWritePolicy::PlanConfirm),
        AuthPrincipal::ProjectToken(tok) => match tok.scope {
            TokenScope::Read => ("project:smp:read", McpWritePolicy::Disabled),
            TokenScope::Write => ("project:smp:write", McpWritePolicy::PlanConfirm),
        },
    };

    let supported_operations = if write_enabled {
        crate::mcp::domains::change::SERVER_SUPPORTED_OPERATIONS
            .iter()
            .map(|s| (*s).to_owned())
            .collect()
    } else {
        Vec::new()
    };

    let manifest = CapabilityManifest {
        host_kind: McpHostKind::Server,
        protocol_version: if protocol_version.is_empty() {
            DEFAULT_MCP_PROTOCOL_VERSION.to_owned()
        } else {
            protocol_version.to_owned()
        },
        supported_domains,
        supported_operations,
        write_policy,
        auth_scope: auth_scope.to_owned(),
        active_context: Some(json!({
            "mcp_enabled": state.config.mcp_enabled,
            "default_profile": state.config.mcp_default_profile,
            "allow_destructive_writes": state.config.mcp_allow_destructive_writes,
            "enable_bank_execute": state.config.mcp_enable_bank_execute,
            "web_ai_assistant_mode": state.config.web_ai_assistant_mode.as_str(),
        })),
        max_body_bytes: crate::http_app::MAX_JSON_BODY_BYTES,
        warnings: Vec::new(),
    };

    serde_json::to_value(manifest).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}
