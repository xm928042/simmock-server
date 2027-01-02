//! In-process unified MCP capability engine shared by `/mcp` HTTP and built-in Web AI assistant.

use std::time::Instant;

use serde_json::{json, Value};
use simmock_protocol::mcp::{
    canonical_mcp_domains, filter_tools_for_profile, CallToolResult, GetPromptResult,
    McpCallMeta, McpChannel, McpDomainProfile, McpErrorPayload, McpHostKind, McpPromptDefinition,
    McpResourceDefinition, McpToolDefinition, McpToolOutput, McpToolRisk, ReadResourceResult,
};
use uuid::Uuid;

use crate::auth::AuthPrincipal;
use crate::mcp::audit_hook::{record_mcp_audit, McpAuditEvent};
use crate::mcp::domains;
use crate::mcp::{prompts, resources};
use crate::state::AppState;

/// Unified Server-side MCP capability engine (zero HTTP self-loopback).
pub struct McpCapabilityEngine;

/// Tools implemented and active in the current server build (20 RO / 26 RW).
const ACTIVE_SERVER_TOOLS: &[&str] = &[
    "simmock_capabilities",
    "project_list",
    "project_overview",
    "project_search",
    "project_assets_list",
    "api_get",
    "api_versions_list",
    "api_import_preview",
    "api_export",
    "template_validate",
    "template_preview",
    "template_explain_match",
    "template_templatize",
    "template_schema_diff",
    "bank_inspect",
    "bank_execute",
    "debug_send",
    "change_plan",
    "change_apply",
    "change_undo",
    "logs_query",
    "logs_inspect_request",
    "manual_search",
    "audit_logs_query",
    "comments_list",
    "comment_create",
];

/// Returns whether a canonical MCP tool name is active in the current server build.
#[must_use]
pub(crate) fn is_active_server_tool(name: &str) -> bool {
    ACTIVE_SERVER_TOOLS.contains(&name)
}

impl McpCapabilityEngine {
    /// Lists MCP wire tool definitions permitted for `profile` and `channel`.
    #[must_use]
    pub fn list_tools(
        profile: &McpDomainProfile,
        _channel: McpChannel,
        write_enabled: bool,
    ) -> Vec<McpToolDefinition> {
        let domains = canonical_mcp_domains();
        filter_tools_for_profile(&domains, McpHostKind::Server, profile, write_enabled)
            .into_iter()
            .filter(|d| is_active_server_tool(&d.name))
            .map(|d| d.to_wire_definition())
            .collect()
    }

    /// Generates OpenAI-compatible function schemas for the built-in Web AI assistant probe phase
    /// directly from the shared MCP domain registry (plus Web-only `get_session_created_resources`).
    #[must_use]
    pub fn web_assistant_probe_tool_schemas() -> Vec<Value> {
        let project_id_schema = json!({
            "type": "string",
            "description": "Project UUID or code visible to the current user."
        });

        // Anchor to canonical MCP registry names so drift is caught automatically by unit tests.
        let canonical = Self::list_tools(&McpDomainProfile::Readonly, McpChannel::WebAssistant, false);
        let has_canonical = |name: &str| canonical.iter().any(|t| t.name == name);

        let mut schemas = Vec::new();
        if has_canonical("project_list") {
            schemas.push(json!({
                "type": "function",
                "function": {
                    "name": "list_accessible_projects",
                    "description": "列出当前用户有权访问的项目（只读，不含任何密钥）。",
                    "parameters": { "type": "object", "properties": {}, "required": [] }
                }
            }));
        }
        if has_canonical("project_overview") {
            schemas.push(json!({
                "type": "function",
                "function": {
                    "name": "get_project_overview",
                    "description": "查看项目概览：目录、5 协议接口摘要、变量列表与数据源名称（只读，绝不返回密钥或连接串）。",
                    "parameters": {
                        "type": "object",
                        "properties": { "project_id": project_id_schema },
                        "required": ["project_id"]
                    }
                }
            }));
        }
        if has_canonical("api_get") {
            schemas.push(json!({
                "type": "function",
                "function": {
                    "name": "get_api_detail",
                    "description": "查看单个接口的完整定义、grpc_spec、前后置步骤与示例列表（只读）。",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "project_id": project_id_schema.clone(),
                            "api_id": { "type": "string", "description": "API UUID." }
                        },
                        "required": ["project_id", "api_id"]
                    }
                }
            }));
        }
        if has_canonical("bank_inspect") {
            schemas.push(json!({
                "type": "function",
                "function": {
                    "name": "list_project_datasources",
                    "description": "列出项目数据源（仅返回 id、name、db_type，严禁返回密码或连接串）。",
                    "parameters": {
                        "type": "object",
                        "properties": { "project_id": project_id_schema.clone() },
                        "required": ["project_id"]
                    }
                }
            }));
        }
        if has_canonical("project_assets_list") {
            schemas.push(json!({
                "type": "function",
                "function": {
                    "name": "list_project_assets",
                    "description": "列出项目资源库文件（id、name、mime、filename、is_proto）。",
                    "parameters": {
                        "type": "object",
                        "properties": { "project_id": project_id_schema.clone() },
                        "required": ["project_id"]
                    }
                }
            }));
        }
        if has_canonical("bank_inspect") {
            schemas.push(json!({
                "type": "function",
                "function": {
                    "name": "list_bank_operations",
                    "description": "列出项目数据银行操作定义（只读）。",
                    "parameters": {
                        "type": "object",
                        "properties": { "project_id": project_id_schema.clone() },
                        "required": ["project_id"]
                    }
                }
            }));
        }
        // WebAssistant-only helper (never exposed on external /mcp)
        schemas.push(json!({
            "type": "function",
            "function": {
                "name": "get_session_created_resources",
                "description": "查看同一会话此前已完成步骤创建且仍然存活的项目、目录、接口、示例与数据银行操作。",
                "parameters": { "type": "object", "properties": {}, "required": [] }
            }
        }));
        if has_canonical("logs_inspect_request") {
            schemas.push(json!({
                "type": "function",
                "function": {
                    "name": "get_request_log_detail",
                    "description": "按日志 UUID 读取单条脱敏调用日志摘要、识别请求体格式/键名、match_diagnostics 与关联接口规则复演（只读，RBAC 校验，绝不返回敏感头值或期望值）。",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "log_id": { "type": "string", "description": "Request log UUID." },
                            "project_id": { "type": "string", "description": "Optional project UUID to scope lookup." }
                        },
                        "required": ["log_id"]
                    }
                }
            }));
        }
        schemas
    }

    /// Dispatches one tool call with profile gating, unified error payloads, and runtime auditing.
    pub async fn call_tool(
        state: &AppState,
        principal: &AuthPrincipal,
        meta: &McpCallMeta,
        profile: &McpDomainProfile,
        client_ip: Option<&str>,
        tool_name: &str,
        arguments: &Value,
    ) -> CallToolResult {
        let started = Instant::now();
        let write_enabled = matches!(
            principal,
            AuthPrincipal::UserJwt(_) | AuthPrincipal::UserToken { .. }
        ) || matches!(
            principal,
            AuthPrincipal::ProjectToken(tok) if tok.scope == crate::auth::TokenScope::Write
        );
        let allowed = Self::list_tools(profile, meta.channel, write_enabled);
        let is_allowed = allowed.iter().any(|t| t.name == tool_name);

        let risk = canonical_mcp_domains()
            .into_iter()
            .flat_map(|d| d.tools)
            .find(|t| t.name == tool_name)
            .map_or(McpToolRisk::L0Read, |t| t.risk);

        if !is_allowed {
            let err = McpErrorPayload::tool_not_available(tool_name);
            record_mcp_audit(
                &state.pool,
                &state.mcp_rate_limiter,
                Some(principal),
                false,
                McpAuditEvent {
                    action: "mcp.security_denied",
                    tool_name,
                    risk,
                    outcome: "denied_scope",
                    project_id: None,
                    target_type: "mcp_tool",
                    target_id: Some(tool_name),
                    duration_ms: started.elapsed().as_millis() as u64,
                    args_summary: json!({ "reason": "tool_not_available" }),
                    meta,
                    client_ip,
                    force_persist: false,
                },
            )
            .await;
            return err.into_call_tool_result();
        }

        let scoped_project_id: Option<Uuid> = arguments
            .get("project_ref")
            .or_else(|| arguments.get("project_id"))
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s.trim()).ok());

        let result: Result<Value, Box<McpErrorPayload>> = match tool_name {
            "simmock_capabilities" => {
                domains::meta::handle_capabilities(state, principal, &meta.protocol_version, profile)
            }
            "project_list" => domains::project::handle_project_list(state, principal).await,
            "project_overview" => {
                domains::project::handle_project_overview(state, principal, arguments).await
            }
            "project_search" => {
                domains::project::handle_project_search(state, principal, arguments).await
            }
            "project_assets_list" => {
                domains::project::handle_project_assets_list(state, principal, arguments).await
            }
            "api_get" => domains::api::handle_api_get(state, principal, arguments).await,
            "api_versions_list" => {
                domains::api::handle_api_versions_list(state, principal, arguments).await
            }
            "api_import_preview" => domains::api::handle_api_import_preview(arguments),
            "api_export" => domains::api::handle_api_export(state, principal, arguments).await,
            "template_validate" => domains::template::handle_template_validate(arguments),
            "template_preview" => domains::template::handle_template_preview(arguments),
            "template_explain_match" => domains::template::handle_template_explain_match(arguments),
            "template_templatize" => domains::template::handle_template_templatize(arguments),
            "template_schema_diff" => domains::template::handle_template_schema_diff(arguments),
            "bank_inspect" => domains::bank::handle_bank_inspect(state, principal, arguments).await,
            "bank_execute" => domains::exec::handle_bank_execute(state, principal, arguments).await,
            "debug_send" => domains::exec::handle_debug_send(state, principal, arguments).await,
            "change_plan" => {
                domains::change::handle_change_plan(state, principal, meta, arguments).await
            }
            "change_apply" => {
                domains::change::handle_change_apply(state, principal, meta, client_ip, arguments)
                    .await
            }
            "change_undo" => {
                domains::change::handle_change_undo(state, principal, meta, client_ip, arguments)
                    .await
            }
            "logs_query" => domains::logs::handle_logs_query(state, principal, arguments).await,
            "logs_inspect_request" => {
                domains::logs::handle_logs_inspect_request(state, principal, arguments).await
            }
            "manual_search" => domains::docs::handle_manual_search(arguments),
            "audit_logs_query" => {
                domains::team::handle_audit_logs_query(state, principal, arguments).await
            }
            "comments_list" => {
                domains::team::handle_comments_list(state, principal, arguments).await
            }
            "comment_create" => {
                domains::team::handle_comment_create(state, principal, meta, client_ip, arguments)
                    .await
            }
            _ => Err(Box::new(McpErrorPayload::tool_not_available(tool_name))),
        };

        let duration_ms = started.elapsed().as_millis() as u64;
        let audit_read_calls = false; // Configurable via system settings in Wave 3A

        match result {
            Ok(data) => {
                // `change_apply` / `change_undo` / `comment_create` already persist audit logs in their DB tx.
                if !matches!(tool_name, "change_apply" | "change_undo" | "comment_create") {
                    record_mcp_audit(
                        &state.pool,
                        &state.mcp_rate_limiter,
                        Some(principal),
                        audit_read_calls,
                        McpAuditEvent {
                            action: "mcp.tool_call",
                            tool_name,
                            risk,
                            outcome: "ok",
                            project_id: scoped_project_id,
                            target_type: "mcp_tool",
                            target_id: Some(tool_name),
                            duration_ms,
                            args_summary: arguments.clone(),
                            meta,
                            client_ip,
                            force_persist: false,
                        },
                    )
                    .await;
                }
                McpToolOutput::ok(data)
                    .with_request_id(Some(meta.request_id.clone()))
                    .into_call_tool_result()
            }
            Err(err) => {
                let outcome = match err.code.as_str() {
                    "mcp.unauthorized" => "denied_auth",
                    "mcp.forbidden_scope" => "denied_scope",
                    "mcp.conflict_digest" => "conflict_digest",
                    "mcp.confirm_token_invalid" => "token_replay",
                    "mcp.secret_forbidden" => "secret_forbidden",
                    "mcp.outbound_blocked" => "ssrf_blocked",
                    _ => "validation_failed",
                };
                record_mcp_audit(
                    &state.pool,
                    &state.mcp_rate_limiter,
                    Some(principal),
                    audit_read_calls,
                    McpAuditEvent {
                        action: if outcome.starts_with("denied_") {
                            "mcp.security_denied"
                        } else {
                            "mcp.tool_call"
                        },
                        tool_name,
                        risk,
                        outcome,
                        project_id: scoped_project_id,
                        target_type: "mcp_tool",
                        target_id: Some(tool_name),
                        duration_ms,
                        args_summary: arguments.clone(),
                        meta,
                        client_ip,
                        force_persist: false,
                    },
                )
                .await;
                err.into_call_tool_result()
            }
        }
    }

    /// Lists read-only MCP Resources.
    #[must_use]
    pub fn list_resources() -> Vec<McpResourceDefinition> {
        resources::list_resources()
    }

    /// Reads one MCP Resource URI.
    pub fn read_resource(uri: &str) -> Result<ReadResourceResult, Box<McpErrorPayload>> {
        resources::read_resource(uri)
    }

    /// Lists MCP Playbook Prompts.
    #[must_use]
    pub fn list_prompts() -> Vec<McpPromptDefinition> {
        prompts::list_prompts()
    }

    /// Renders one MCP Prompt by name.
    pub fn get_prompt(name: &str, args: &Value) -> Result<GetPromptResult, Box<McpErrorPayload>> {
        prompts::get_prompt(name, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    #[test]
    fn web_assistant_probe_schemas_stay_aligned_with_mcp_engine() {
        let schemas = McpCapabilityEngine::web_assistant_probe_tool_schemas();
        assert_eq!(schemas.len(), 8);
        let names: Vec<&str> = schemas
            .iter()
            .filter_map(|v| v["function"]["name"].as_str())
            .collect();
        assert!(names.contains(&"get_session_created_resources"));
        assert!(names.contains(&"list_accessible_projects"));

        // External /mcp must NEVER expose Web-only get_session_created_resources
        let external_ro =
            McpCapabilityEngine::list_tools(&McpDomainProfile::Full, McpChannel::McpHttp, false);
        assert!(external_ro.iter().all(|t| t.name != "get_session_created_resources"));
        assert_eq!(external_ro.len(), 20); // 18 read/compute + audit_logs_query + comments_list
        let external_rw =
            McpCapabilityEngine::list_tools(&McpDomainProfile::Full, McpChannel::McpHttp, true);
        assert_eq!(external_rw.len(), 26); // 20 RO + change_{plan,apply,undo} + debug_send + bank_execute + comment_create
    }

    #[test]
    fn every_server_router_module_is_mapped_or_explicitly_exempted() {
        let routers_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/routers");
        let mut router_files = BTreeSet::new();
        for entry in std::fs::read_dir(&routers_dir).expect("read src/routers") {
            let entry = entry.expect("dir entry");
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".rs") && name != "mod.rs" {
                router_files.insert(name.trim_end_matches(".rs").to_owned());
            }
        }

        let mapped_or_exempt: BTreeSet<&str> = [
            // Mapped to MCP domains (Wave 2A/3A/4C)
            "apis", "assets", "audit", "bank", "comments", "directories", "environments",
            "examples", "logs", "port", "projects", "search", "template",
            // Intentionally excluded by policy / internal platform plumbing
            "ai_actions", "ai_assistant", "ai_configs", "ai_workflows", "auth", "health",
            "members", "personal_sync", "presets", "settings", "sync", "tokens", "users",
        ]
        .into_iter()
        .collect();

        for file in &router_files {
            assert!(
                mapped_or_exempt.contains(file.as_str()),
                "Unclassified router module '{file}.rs' — classify its MCP support or exemption in PRD §5.4 and this list"
            );
        }
    }
}
