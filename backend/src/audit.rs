use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Executor, Postgres};
use uuid::Uuid;

use crate::auth::AuthPrincipal;
use crate::crypto;
use crate::error::ServerError;

/// Maximum serialized byte size allowed for a single top-level field in an audit snapshot (256 KiB).
pub const AUDIT_SNAPSHOT_FIELD_MAX_BYTES: usize = 256 * 1024;

/// AES-256-GCM key derivation domain for encrypted raw audit snapshots.
pub const AUDIT_SNAPSHOT_CRYPTO_DOMAIN: &str = "audit_snapshot";

/// Target resource types supported by the audit restore workflow.
pub const RESTORABLE_TARGET_TYPES: &[&str] =
    &["api", "example", "directory", "environment", "project"];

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
    pub snapshot_before: Option<Value>,
    pub snapshot_after: Option<Value>,
    pub snapshot_master_key: Option<String>,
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
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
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
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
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
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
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

    #[must_use]
    pub fn with_snapshot_before(mut self, snapshot_before: Option<Value>) -> Self {
        self.snapshot_before = snapshot_before;
        self
    }

    #[must_use]
    pub fn with_snapshot_after(mut self, snapshot_after: Option<Value>) -> Self {
        self.snapshot_after = snapshot_after;
        self
    }

    #[must_use]
    pub fn with_snapshots(
        mut self,
        snapshot_before: Option<Value>,
        snapshot_after: Option<Value>,
    ) -> Self {
        self.snapshot_before = snapshot_before;
        self.snapshot_after = snapshot_after;
        self
    }

    /// Enables AES-256-GCM encryption of un-scrubbed raw snapshots for faithful audit restore.
    #[must_use]
    pub fn with_snapshot_encryption(mut self, master_key: &str) -> Self {
        self.snapshot_master_key = Some(master_key.to_string());
        self
    }
}

/// Computes the deterministic AAD context bound to encrypted raw audit snapshots.
#[must_use]
pub fn audit_snapshot_aad(
    project_id: Option<Uuid>,
    target_type: &str,
    target_id: Option<&str>,
) -> String {
    format!(
        "{}:{}:{}",
        project_id.map_or_else(|| "global".to_string(), |id| id.to_string()),
        target_type,
        target_id.unwrap_or("")
    )
}

/// Returns `true` if `value` contains any secret redaction placeholder inserted by scrubbing.
#[must_use]
pub fn contains_redacted_placeholder(value: &Value) -> bool {
    match value {
        Value::String(s) => s.contains("[REDACTED]") || s.contains("[REDACTED_JWT]"),
        Value::Array(items) => items.iter().any(contains_redacted_placeholder),
        Value::Object(map) => map.values().any(contains_redacted_placeholder),
        _ => false,
    }
}

fn truncate_object_fields(map: &mut serde_json::Map<String, Value>, recurse_examples: bool) {
    let mut truncated_fields: BTreeSet<String> = BTreeSet::new();
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        if key == "__truncated_fields__" {
            continue;
        }
        if recurse_examples && key == "examples" {
            if let Some(Value::Array(items)) = map.get_mut(&key) {
                for item in items.iter_mut() {
                    if let Value::Object(item_map) = item {
                        truncate_object_fields(item_map, false);
                    }
                }
            }
            continue;
        }
        let Some(val) = map.get(&key) else {
            continue;
        };
        let byte_len = serde_json::to_vec(val).map(|b| b.len()).unwrap_or(0);
        if byte_len > AUDIT_SNAPSHOT_FIELD_MAX_BYTES {
            map.insert(
                key.clone(),
                json!({
                    "__truncated__": true,
                    "field": key,
                    "original_bytes": byte_len
                }),
            );
            truncated_fields.insert(key);
        }
    }
    if !truncated_fields.is_empty() {
        let list: Vec<Value> = truncated_fields.into_iter().map(Value::String).collect();
        map.insert("__truncated_fields__".to_string(), Value::Array(list));
    }
}

/// Extracts the normalized action verb from a namespaced action (e.g. `api.update` -> `update`).
#[must_use]
pub fn normalize_audit_action_verb(action: &str) -> &str {
    let trimmed = action.trim();
    trimmed
        .rsplit_once('.')
        .map_or(trimmed, |(_, verb)| verb)
}

/// Scrubs secret literals and truncates any field exceeding [`AUDIT_SNAPSHOT_FIELD_MAX_BYTES`]
/// (recursing per-example inside `examples` for `api.delete` snapshots).
#[must_use]
pub fn prepare_audit_snapshot(value: Value) -> Value {
    let mut sanitized = crypto::scrub_json_secrets(&value);
    if let Value::Object(ref mut map) = sanitized {
        truncate_object_fields(map, true);
    }
    sanitized
}

/// Applies [`AUDIT_SNAPSHOT_FIELD_MAX_BYTES`] truncation without scrubbing secrets,
/// for encrypted `snapshot_*_raw` persistence.
#[must_use]
pub fn prepare_raw_audit_snapshot(mut value: Value) -> Value {
    if let Value::Object(ref mut map) = value {
        truncate_object_fields(map, true);
    }
    value
}

fn collect_truncated_markers(value: &Value, current_key: Option<&str>, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if map.get("__truncated__").and_then(Value::as_bool) == Some(true) {
                if let Some(field) = map.get("field").and_then(Value::as_str) {
                    out.insert(field.to_string());
                } else if let Some(k) = current_key {
                    out.insert(k.to_string());
                }
                return;
            }
            if let Some(arr) = map.get("__truncated_fields__").and_then(Value::as_array) {
                for item in arr {
                    if let Some(name) = item.as_str() {
                        if !name.trim().is_empty() {
                            out.insert(name.trim().to_string());
                        }
                    }
                }
            }
            for (k, v) in map {
                if k == "__truncated_fields__" {
                    continue;
                }
                collect_truncated_markers(v, Some(k.as_str()), out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_truncated_markers(item, current_key, out);
            }
        }
        _ => {}
    }
}

/// Returns sorted, deduplicated field names that were truncated inside `snapshot`.
#[must_use]
pub fn detect_truncated_fields(snapshot: &Value) -> Vec<String> {
    let mut fields = BTreeSet::new();
    collect_truncated_markers(snapshot, None, &mut fields);
    fields.into_iter().collect()
}

/// Evaluates whether an audit log entry is eligible for one-click restore.
#[must_use]
pub fn is_audit_entry_restorable(
    action: &str,
    target_type: &str,
    snapshot_before: Option<&Value>,
    _snapshot_after: Option<&Value>,
    has_snapshot_before_raw: bool,
) -> bool {
    if !RESTORABLE_TARGET_TYPES.contains(&target_type) {
        return false;
    }
    let verb = normalize_audit_action_verb(action);
    if !matches!(verb, "update" | "delete" | "rollback" | "restore") {
        return false;
    }
    let Some(snap_val) = snapshot_before else {
        return false;
    };
    let Some(snap_obj) = snap_val.as_object() else {
        return false;
    };
    if snap_obj.contains_key("undone_action_id") {
        return false;
    }
    if snap_obj
        .get("__restore_blocked__")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return false;
    }
    if !detect_truncated_fields(snap_val).is_empty() {
        return false;
    }
    if !has_snapshot_before_raw && contains_redacted_placeholder(snap_val) {
        return false;
    }
    true
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    input.chars().take(max_chars).collect()
}

fn encrypt_raw_snapshot(
    master_key: &str,
    aad: &str,
    snapshot: Option<&Value>,
) -> Result<Option<String>, ServerError> {
    let Some(raw_val) = snapshot else {
        return Ok(None);
    };
    let prepared = prepare_raw_audit_snapshot(raw_val.clone());
    let serialized = serde_json::to_string(&prepared).map_err(|_| ServerError::internal_error())?;
    crypto::encrypt_with_aad(master_key, AUDIT_SNAPSHOT_CRYPTO_DOMAIN, aad, &serialized).map(Some)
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

    let (raw_before_enc, raw_after_enc) = if let Some(master_key) = entry.snapshot_master_key.as_deref() {
        let aad = audit_snapshot_aad(entry.project_id, &target_type, target_id.as_deref());
        (
            encrypt_raw_snapshot(master_key, &aad, entry.snapshot_before.as_ref())?,
            encrypt_raw_snapshot(master_key, &aad, entry.snapshot_after.as_ref())?,
        )
    } else {
        (None, None)
    };

    let sanitized_before = entry.snapshot_before.map(prepare_audit_snapshot);
    let sanitized_after = entry.snapshot_after.map(prepare_audit_snapshot);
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
            client_ip,
            snapshot_before,
            snapshot_after,
            snapshot_before_raw,
            snapshot_after_raw
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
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
    .bind(sanitized_before)
    .bind(sanitized_after)
    .bind(raw_before_enc)
    .bind(raw_after_enc)
    .fetch_one(executor)
    .await?;

    Ok(id)
}
