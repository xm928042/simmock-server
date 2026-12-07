use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Executor, Postgres};
use uuid::Uuid;

use crate::auth::AuthPrincipal;
use crate::crypto;
use crate::error::ServerError;

/// Valid actor kinds permitted by `simmock_audit_logs.actor_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditActorType {
    User,
    ProjectToken,
    System,
    Anonymous,
}

impl AuditActorType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::ProjectToken => "project_token",
            Self::System => "system",
            Self::Anonymous => "anonymous",
        }
    }
}

/// Structured audit event ready to be sanitized and inserted into `simmock_audit_logs`.
#[derive(Debug, Clone)]
pub struct AuditLogEntry {
    pub project_id: Option<Uuid>,
    pub actor_type: AuditActorType,
    pub actor_id: Option<Uuid>,
    pub actor_label: String,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub detail: Value,
    pub request_id: Option<String>,
    pub client_ip: Option<String>,
}

impl AuditLogEntry {
    /// Builds an audit entry attributed to an authenticated [`AuthPrincipal`].
    #[must_use]
    pub fn from_principal(
        principal: &AuthPrincipal,
        action: impl Into<String>,
        target_type: impl Into<String>,
    ) -> Self {
        let actor_type = match principal {
            AuthPrincipal::User(_) => AuditActorType::User,
            AuthPrincipal::ProjectToken(_) => AuditActorType::ProjectToken,
        };
        Self {
            project_id: None,
            actor_type,
            actor_id: Some(principal.actor_id()),
            actor_label: principal.actor_label(),
            action: action.into(),
            target_type: target_type.into(),
            target_id: None,
            detail: Value::Object(serde_json::Map::new()),
            request_id: None,
            client_ip: None,
        }
    }

    /// Builds a system-initiated audit entry.
    #[must_use]
    pub fn system(action: impl Into<String>, target_type: impl Into<String>) -> Self {
        Self {
            project_id: None,
            actor_type: AuditActorType::System,
            actor_id: None,
            actor_label: "system".to_string(),
            action: action.into(),
            target_type: target_type.into(),
            target_id: None,
            detail: Value::Object(serde_json::Map::new()),
            request_id: None,
            client_ip: None,
        }
    }

    /// Builds an unauthenticated / anonymous audit entry (e.g. setup or failed login).
    #[must_use]
    pub fn anonymous(action: impl Into<String>, target_type: impl Into<String>) -> Self {
        Self {
            project_id: None,
            actor_type: AuditActorType::Anonymous,
            actor_id: None,
            actor_label: "anonymous".to_string(),
            action: action.into(),
            target_type: target_type.into(),
            target_id: None,
            detail: Value::Object(serde_json::Map::new()),
            request_id: None,
            client_ip: None,
        }
    }

    #[must_use]
    pub fn with_project_id(mut self, project_id: Option<Uuid>) -> Self {
        self.project_id = project_id;
        self
    }

    #[must_use]
    pub fn with_target_id(mut self, target_id: impl Into<String>) -> Self {
        self.target_id = Some(target_id.into());
        self
    }

    #[must_use]
    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = detail;
        self
    }

    #[must_use]
    pub fn with_request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id;
        self
    }

    #[must_use]
    pub fn with_client_ip(mut self, client_ip: Option<String>) -> Self {
        self.client_ip = client_ip;
        self
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    input.chars().take(max_chars).collect()
}

/// Scrubs any secret literals from `entry` and writes it to `simmock_audit_logs` via `executor`.
pub async fn record_audit_log<'e, E>(
    executor: E,
    entry: AuditLogEntry,
) -> Result<Uuid, ServerError>
where
    E: Executor<'e, Database = Postgres>,
{
    let scrubbed_label = truncate_chars(&crypto::scrub_secrets(&entry.actor_label), 120);
    let action = truncate_chars(&entry.action, 64);
    let target_type = truncate_chars(&entry.target_type, 48);
    let target_id = entry
        .target_id
        .map(|s| truncate_chars(&crypto::scrub_secrets(&s), 128));
    let sanitized_detail = crypto::scrub_json_secrets(&entry.detail);
    let request_id = entry.request_id.map(|s| truncate_chars(&s, 64));
    let client_ip = entry.client_ip.map(|s| truncate_chars(&s, 64));

    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_audit_logs (
            project_id,
            actor_type,
            actor_id,
            actor_label,
            action,
            target_type,
            target_id,
            detail,
            request_id,
            client_ip
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        RETURNING id
        "#,
    )
    .bind(entry.project_id)
    .bind(entry.actor_type.as_str())
    .bind(entry.actor_id)
    .bind(scrubbed_label)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(sanitized_detail)
    .bind(request_id)
    .bind(client_ip)
    .fetch_one(executor)
    .await?;

    Ok(id)
}
