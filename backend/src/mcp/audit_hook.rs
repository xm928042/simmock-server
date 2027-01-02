//! Structured MCP runtime audit hook reusing `simmock_audit_logs` (`detail JSONB` + GIN index).

use std::time::Duration;

use serde_json::{json, Value};
use simmock_protocol::mcp::{redact_mcp_value, McpCallMeta, McpChannel, McpToolRisk, RedactOptions};
use sqlx::PgPool;
use tracing::{info, warn};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditActorType, AuditLogEntry};
use crate::auth::AuthPrincipal;
use crate::settings_registry::{LoginRateLimitRule, LoginRateLimiter};

/// Bounded rate limiter preventing denial-audit bursts from exhausting PostgreSQL disk.
const DENIAL_AUDIT_RULE: LoginRateLimitRule = LoginRateLimitRule {
    window: Duration::from_secs(60),
    max_attempts: 30,
};

fn token_kind_str(principal: Option<&AuthPrincipal>) -> &'static str {
    match principal {
        Some(AuthPrincipal::UserJwt(_)) => "jwt",
        Some(AuthPrincipal::UserToken { .. }) => "smu",
        Some(AuthPrincipal::ProjectToken(_)) => "smp",
        None => "anonymous",
    }
}

fn risk_tier_str(risk: McpToolRisk) -> &'static str {
    match risk {
        McpToolRisk::L0Read => "l0_read",
        McpToolRisk::L1Compute => "l1_compute",
        McpToolRisk::L2Write => "l2_write",
        McpToolRisk::L3Exec => "l3_exec",
    }
}

pub(crate) fn channel_str(channel: McpChannel) -> &'static str {
    match channel {
        McpChannel::McpHttp => "mcp_http",
        McpChannel::WebAssistant => "web_assistant",
    }
}

/// Parameters describing one completed or denied MCP invocation for audit logging.
pub struct McpAuditEvent<'a> {
    pub action: &'a str,
    pub tool_name: &'a str,
    pub risk: McpToolRisk,
    pub outcome: &'a str,
    pub project_id: Option<Uuid>,
    pub target_type: &'a str,
    pub target_id: Option<&'a str>,
    pub duration_ms: u64,
    pub args_summary: Value,
    pub meta: &'a McpCallMeta,
    pub client_ip: Option<&'a str>,
    pub force_persist: bool,
}

/// Emits structured tracing and persists mandatory (or opt-in read) events into `simmock_audit_logs`.
pub async fn record_mcp_audit(
    pool: &PgPool,
    denial_limiter: &LoginRateLimiter,
    principal: Option<&AuthPrincipal>,
    audit_read_calls: bool,
    event: McpAuditEvent<'_>,
) {
    let scrubbed_args = redact_mcp_value(
        &event.args_summary,
        &RedactOptions {
            max_text_bytes: 1_024,
            include_bodies: false,
        },
    );

    let is_security_denial = matches!(
        event.outcome,
        "denied_auth"
            | "denied_rbac"
            | "denied_scope"
            | "conflict_digest"
            | "token_replay"
            | "secret_forbidden"
            | "ssrf_blocked"
    );

    let should_persist = event.force_persist
        || is_security_denial
        || matches!(event.risk, McpToolRisk::L2Write | McpToolRisk::L3Exec)
        || audit_read_calls;

    info!(
        channel = channel_str(event.meta.channel),
        request_id = %event.meta.request_id,
        session_id = event.meta.session_id.as_deref().unwrap_or(""),
        tool = event.tool_name,
        risk = risk_tier_str(event.risk),
        outcome = event.outcome,
        duration_ms = event.duration_ms,
        token_kind = token_kind_str(principal),
        "mcp_call_completed"
    );

    if !should_persist {
        return;
    }

    if is_security_denial {
        let bucket_key = format!(
            "{}:{}",
            principal
                .map(|p| p.actor_id().to_string())
                .or_else(|| event.client_ip.map(str::to_owned))
                .unwrap_or_else(|| "unknown".to_owned()),
            event.outcome
        );
        if denial_limiter
            .check_and_record(&bucket_key, DENIAL_AUDIT_RULE)
            .is_err()
        {
            return;
        }
    }

    let detail = json!({
        "channel": channel_str(event.meta.channel),
        "mcp_session_id": event.meta.session_id,
        "mcp_client": {
            "name": event.meta.client_name,
            "version": event.meta.client_version,
        },
        "mcp_protocol_version": event.meta.protocol_version,
        "tool_name": event.tool_name,
        "risk_tier": risk_tier_str(event.risk),
        "token_kind": token_kind_str(principal),
        "outcome": event.outcome,
        "duration_ms": event.duration_ms,
        "args_summary": scrubbed_args,
    });

    let mut entry = match principal {
        Some(p) => AuditLogEntry::from_principal(p, event.action, event.target_type),
        None => AuditLogEntry {
            project_id: None,
            actor_type: AuditActorType::Anonymous,
            actor_id: None,
            actor_label: event.client_ip.unwrap_or("anonymous").to_owned(),
            action: event.action.to_owned(),
            target_type: event.target_type.to_owned(),
            target_id: None,
            detail: Value::Object(serde_json::Map::new()),
            request_id: None,
            client_ip: None,
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
        },
    };
    entry = entry
        .with_project_id(event.project_id)
        .with_detail(detail)
        .with_request_id(Some(event.meta.request_id.clone()))
        .with_client_ip(event.client_ip.map(str::to_owned));
    if let Some(tid) = event.target_id {
        entry = entry.with_target_id(tid);
    }

    if let Err(err) = record_audit_log(pool, entry).await {
        warn!(error = %err.message_en, tool = event.tool_name, "failed to persist mcp audit log");
    }
}
