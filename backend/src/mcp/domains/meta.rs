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
    let domains_spec = canonical_mcp_domains();
    let visible: Vec<_> = filter_tools_for_profile(&domains_spec, McpHostKind::Server, profile, false)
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
            McpWritePolicy::Disabled,
        ),
        AuthPrincipal::UserToken { .. } => ("user:smu", McpWritePolicy::Disabled),
        AuthPrincipal::ProjectToken(tok) => match tok.scope {
            TokenScope::Read => ("project:smp:read", McpWritePolicy::Disabled),
            TokenScope::Write => ("project:smp:write", McpWritePolicy::Disabled),
        },
    };

    let manifest = CapabilityManifest {
        host_kind: McpHostKind::Server,
        protocol_version: if protocol_version.is_empty() {
            DEFAULT_MCP_PROTOCOL_VERSION.to_owned()
        } else {
            protocol_version.to_owned()
        },
        supported_domains,
        supported_operations: Vec::new(), // Populated in Wave 3A when change_* is mounted
        write_policy,
        auth_scope: auth_scope.to_owned(),
        active_context: Some(json!({
            "mcp_enabled": state.config.mcp_enabled,
            "default_profile": state.config.mcp_default_profile,
            "allow_destructive_writes": state.config.mcp_allow_destructive_writes,
            "web_ai_assistant_mode": state.config.web_ai_assistant_mode.as_str(),
            "phase_note": "Read-only, diagnostics, and knowledge resources active; write engine arrives in next phase."
        })),
        max_body_bytes: crate::http_app::MAX_JSON_BODY_BYTES,
        warnings: Vec::new(),
    };

    serde_json::to_value(manifest).map_err(|_| Box::new(McpErrorPayload::internal_error()))
}
