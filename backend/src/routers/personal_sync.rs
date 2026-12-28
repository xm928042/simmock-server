use std::collections::{BTreeMap, BTreeSet, HashMap};

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use simmock_protocol::{
    compute_personal_sync_plan, environment_canonical_sha256, sanitize_personal_space_for_sync,
    saved_request_canonical_sha256, validate_bank_set_slug, validate_personal_space_secrets,
    validate_project_json_secrets, BankOperationSpec, BankOperationType, BankSpec,
    BankVariableSetSpec, BankVariableSpec, DataSourceSpec, EnvironmentScope, EnvironmentSpec,
    PersonalSpaceEnvelope, ProtocolKind, SavedRequestSpec, SyncConflictStatus, SyncEntityKind,
    SyncPlan,
};
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::AuthPrincipal;
use crate::bank::{
    db_type_str, parse_capture_rules, validate_and_normalize_connection_target, validate_bank_key,
    validate_db_type, validate_env_scope, validate_http_config, validate_port_opt,
};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::environments::{
    parse_variables_json, validate_and_sanitize_env_variables, validate_env_name, validate_env_slug,
};
use crate::routers::{
    is_foreign_key_violation, unique_violation_constraint, validate_max_chars, RequestContext,
};

const FORBIDDEN_ENV_KEYS: &[&str] = &[
    "secret_values",
    "secrets_ciphertext",
    "password",
    "passwd",
    "secret",
    "token",
];

const FORBIDDEN_ENV_VAR_KEYS: &[&str] = &[
    "value",
    "secret",
    "password",
    "passwd",
    "secrets_ciphertext",
    "plaintext",
];

const FORBIDDEN_BANK_VAR_KEYS: &[&str] = &[
    "secret",
    "password",
    "passwd",
    "secrets_ciphertext",
    "plaintext",
    "token",
];

const FORBIDDEN_AUTH_EXTRA_KEYS: &[&str] = &["secret", "secrets_ciphertext", "plaintext"];

const REQUEST_SENSITIVE_KEY_NAMES: [&str; 8] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "x-simmock-token",
    "x-auth-token",
    "x-access-token",
];

const REQUEST_SENSITIVE_KEY_SUBSTRINGS: [&str; 8] = [
    "secret",
    "token",
    "password",
    "passwd",
    "credential",
    "api-key",
    "api_key",
    "apikey",
];

const AUTH_SCHEME_PREFIXES: [&str; 5] = ["bearer", "basic", "token", "apikey", "digest"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConflictStrategy {
    Fail,
    PreferLocal,
    PreferRemote,
}

impl ConflictStrategy {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Fail => "fail",
            Self::PreferLocal => "prefer_local",
            Self::PreferRemote => "prefer_remote",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolutionChoice {
    Local,
    Remote,
}

struct ParsedPersonalPushRequest {
    space_val: Value,
    base_hashes: Option<BTreeMap<String, String>>,
    conflict_strategy: ConflictStrategy,
    resolutions: BTreeMap<String, ResolutionChoice>,
    expected_revision: Option<String>,
}

#[derive(Debug, FromRow)]
struct PersonalRequestRow {
    payload_json: Value,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct PersonalEnvRow {
    id: Uuid,
    slug: String,
    name: String,
    scope: String,
    is_default: bool,
    variables_json: Value,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct PersonalDataSourceRow {
    id: Uuid,
    key: String,
    name: String,
    scope: String,
    managed_by_server: bool,
    db_type: String,
    host: String,
    port: Option<i32>,
    database_name: String,
    username: String,
    secret_ref: Option<String>,
    is_enabled: bool,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct PersonalBankSetRow {
    id: Uuid,
    slug: String,
    name: String,
    description: String,
    is_builtin: bool,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct PersonalBankVarRow {
    id: Uuid,
    set_id: Uuid,
    key: String,
    name: String,
    value: Option<String>,
    is_secret: bool,
    source: String,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct PersonalBankOpRow {
    set_id: Uuid,
    key: String,
    name: String,
    op_type: String,
    personal_datasource_id: Option<Uuid>,
    sql_text: Option<String>,
    redis_command: Option<String>,
    redis_args: Option<Value>,
    http_config: Option<Value>,
    capture_rules: Value,
    timeout_ms: i32,
    max_rows: i32,
    is_write: bool,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct ExistingPersonalBankVarRow {
    id: Uuid,
    key: String,
    name: String,
    value: Option<String>,
    is_secret: bool,
    source: String,
}

#[derive(Debug, FromRow)]
struct ExistingPersonalBankOpRow {
    id: Uuid,
    key: String,
    name: String,
    op_type: String,
    personal_datasource_id: Option<Uuid>,
    sql_text: Option<String>,
    redis_command: Option<String>,
    redis_args: Option<Value>,
    http_config: Option<Value>,
    capture_rules: Value,
    timeout_ms: i32,
    max_rows: i32,
    is_write: bool,
}

enum PersonalSyncTxError {
    Server(ServerError),
    Sqlx(sqlx::Error),
}

impl From<ServerError> for PersonalSyncTxError {
    fn from(err: ServerError) -> Self {
        Self::Server(err)
    }
}

impl From<sqlx::Error> for PersonalSyncTxError {
    fn from(err: sqlx::Error) -> Self {
        Self::Sqlx(err)
    }
}

fn map_personal_sync_tx_error(err: PersonalSyncTxError) -> ServerError {
    match err {
        PersonalSyncTxError::Server(se) => se,
        PersonalSyncTxError::Sqlx(db_err) => {
            if unique_violation_constraint(&db_err).is_some() {
                ServerError::conflict(
                    "个人空间同步写入发生唯一约束冲突，请检查重复键值后重试",
                    "Personal space sync encountered a unique constraint conflict",
                )
            } else if is_foreign_key_violation(&db_err) {
                ServerError::validation_failed(
                    "个人空间同步引用的数据源或变量集不存在",
                    "Personal space sync referenced a missing datasource or variable set",
                )
            } else {
                ServerError::from(db_err)
            }
        }
    }
}

enum PersonalSyncPushOutcome {
    Conflict(Box<SyncPlan>),
    Applied {
        space: PersonalSpaceEnvelope,
        base_hashes: BTreeMap<String, String>,
        revision: String,
    },
}

fn env_scope_str(scope: EnvironmentScope) -> &'static str {
    match scope {
        EnvironmentScope::Local => "local",
        EnvironmentScope::Server => "server",
    }
}

fn protocol_str(protocol: ProtocolKind) -> &'static str {
    match protocol {
        ProtocolKind::Http => "http",
        ProtocolKind::Graphql => "graphql",
        ProtocolKind::Sse => "sse",
        ProtocolKind::Websocket => "websocket",
        ProtocolKind::Grpc => "grpc",
    }
}

/// Maps [`SyncEntityKind`] to the SQL `simmock_personal_sync_revisions.entity_kind` value.
///
/// `SyncEntityKind::BankDatasource` serializes as `"bank_datasource"` in JSON wire types,
/// while PostgreSQL revisions explicitly store `"bank_ds"`.
fn personal_sync_entity_kind_str(kind: SyncEntityKind) -> Option<&'static str> {
    match kind {
        SyncEntityKind::Request => Some("request"),
        SyncEntityKind::Environment => Some("environment"),
        SyncEntityKind::BankDatasource => Some("bank_ds"),
        SyncEntityKind::BankSet => Some("bank_set"),
        SyncEntityKind::Directory
        | SyncEntityKind::Api
        | SyncEntityKind::Scenario
        | SyncEntityKind::LoadPlan
        | SyncEntityKind::Asset => None,
    }
}

fn is_personal_entity_key(key: &str) -> bool {
    let prefixes = ["request:", "env:", "bank_ds:", "bank_set:"];
    prefixes
        .iter()
        .any(|prefix| key.strip_prefix(prefix).is_some_and(|rest| !rest.trim().is_empty()))
}

fn map_protocol_err(err: simmock_template::BilingualError) -> ServerError {
    if err.code == "protocol.secret_plaintext_forbidden" {
        ServerError::new(
            StatusCode::BAD_REQUEST,
            "server.secret_plaintext_forbidden",
            err.zh,
            err.en,
        )
    } else if err.code == "protocol.env_scope_collision" {
        ServerError::conflict(err.zh, err.en)
    } else {
        ServerError::validation_failed(err.zh, err.en)
    }
}

fn advisory_lock_key_for_user(user_id: Uuid) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(b"simmock:personal_sync_lock:");
    hasher.update(user_id.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    i64::from_be_bytes(bytes)
}

fn builtin_set_immutable_error() -> ServerError {
    ServerError::new(
        StatusCode::CONFLICT,
        "bank.builtin_set_immutable",
        "内置 global 变量集不允许删除、重命名或修改 slug",
        "Built-in `global` variable set cannot be deleted, renamed, or have its slug changed",
    )
}

fn forbidden_plaintext_err(label_zh: &str, label_en: &str) -> ServerError {
    ServerError::new(
        StatusCode::BAD_REQUEST,
        "server.secret_plaintext_forbidden",
        format!("{label_zh}，个人空间严禁上传或保存明文密钥"),
        format!("{label_en}; personal space must not store or upload plaintext secrets"),
    )
}

fn is_sensitive_request_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    REQUEST_SENSITIVE_KEY_NAMES.contains(&lower.as_str())
        || REQUEST_SENSITIVE_KEY_SUBSTRINGS
            .iter()
            .any(|needle| lower.contains(needle))
}

fn is_template_ident(ident: &str) -> bool {
    let bytes = ident.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn is_safe_var_ref_expr(raw: &str) -> bool {
    let trimmed = raw.trim();
    let mut parts = trimmed.split('.');
    let Some(root) = parts.next() else {
        return false;
    };
    let Some(first) = parts.next() else {
        return false;
    };
    let second = parts.next();
    if parts.next().is_some() {
        return false;
    }
    match (root, second) {
        ("env", None) | ("vars", None) | ("secrets", None) => is_template_ident(first),
        ("vars", Some(key)) | ("secrets", Some(key)) => {
            is_template_ident(first) && is_template_ident(key)
        }
        _ => false,
    }
}

fn strip_template_placeholders(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        if i + 1 < len && bytes[i] == b'$' && bytes[i + 1] == b'{' {
            let mut j = i + 2;
            while j < len && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'.')) {
                j += 1;
            }
            if j < len && bytes[j] == b'}' && is_safe_var_ref_expr(&input[i + 2..j]) {
                i = j + 1;
                continue;
            }
            // Advance straight to the stop index without backtracking so repeated `${` stays O(n).
            out.push_str(&input[i..j]);
            i = j;
            continue;
        }

        if i + 1 < len && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let mut j = i + 2;
            while j < len
                && (bytes[j].is_ascii_alphanumeric()
                    || matches!(bytes[j], b'_' | b'.')
                    || bytes[j].is_ascii_whitespace())
            {
                j += 1;
            }
            if j + 1 < len
                && bytes[j] == b'}'
                && bytes[j + 1] == b'}'
                && is_safe_var_ref_expr(&input[i + 2..j])
            {
                i = j + 2;
                continue;
            }
            // Advance straight to the stop index without backtracking so repeated `{{` stays O(n).
            out.push_str(&input[i..j]);
            i = j;
            continue;
        }

        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn strip_auth_scheme_prefixes(input: &str) -> String {
    let mut current = input.trim_start();
    loop {
        let lower = current.to_ascii_lowercase();
        let mut matched_len = None;
        for scheme in AUTH_SCHEME_PREFIXES {
            if let Some(after) = lower.strip_prefix(scheme) {
                if after.is_empty() || after.starts_with(char::is_whitespace) {
                    matched_len = Some(scheme.len());
                    break;
                }
            }
        }
        let Some(len) = matched_len else {
            break;
        };
        current = current[len..].trim_start();
    }
    current.trim().to_string()
}

fn contains_raw_prefixed_token(input: &str, prefix: &str) -> bool {
    let bytes = input.as_bytes();
    let plen = prefix.len();
    let mut i = 0;
    while i + plen < bytes.len() {
        if input[i..].starts_with(prefix) {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let mut end = i + plen;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || matches!(bytes[end], b'.' | b'_' | b'-'))
                {
                    end += 1;
                }
                if end - (i + plen) >= 4 {
                    return true;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap_or_default();
        i += ch.len_utf8();
    }
    false
}

fn contains_raw_smp_token(input: &str) -> bool {
    contains_raw_prefixed_token(input, "smp_") || contains_raw_prefixed_token(input, "smu_")
}

fn contains_smp_token_in_json(value: &Value) -> bool {
    match value {
        Value::String(s) => contains_raw_smp_token(s),
        Value::Array(items) => items.iter().any(contains_smp_token_in_json),
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| contains_raw_smp_token(k) || contains_smp_token_in_json(v)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn has_pem_private_key(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    upper.contains("-----BEGIN") && upper.contains("PRIVATE KEY-----")
}

fn contains_pem_private_key_in_json(value: &Value) -> bool {
    match value {
        Value::String(s) => has_pem_private_key(s),
        Value::Array(items) => items.iter().any(contains_pem_private_key_in_json),
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| has_pem_private_key(k) || contains_pem_private_key_in_json(v)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn has_non_templated_bearer_literal(text: &str) -> bool {
    let stripped = strip_template_placeholders(text);
    let lower = stripped.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0usize;
    while i + 7 <= bytes.len() {
        if lower[i..].starts_with("bearer") {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let after = &lower[i + 6..];
            if prev_ok && after.starts_with(char::is_whitespace) {
                let tail = after.trim_start();
                let token = tail
                    .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}'))
                    .next()
                    .unwrap_or("");
                if !token.is_empty() {
                    return true;
                }
            }
        }
        let ch = lower[i..].chars().next().unwrap_or_default();
        i += ch.len_utf8();
    }
    false
}

fn contains_bearer_literal_in_json(value: &Value) -> bool {
    match value {
        Value::String(s) => has_non_templated_bearer_literal(s),
        Value::Array(items) => items.iter().any(contains_bearer_literal_in_json),
        Value::Object(map) => map.values().any(contains_bearer_literal_in_json),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn validate_sensitive_kv_entry(
    req_id: &str,
    section_zh: &str,
    section_en: &str,
    key: &str,
    val: &Value,
) -> Result<(), ServerError> {
    if is_sensitive_request_key(key) {
        match val {
            Value::Null => {}
            Value::String(s) => {
                let stripped = strip_template_placeholders(s);
                let literal = strip_auth_scheme_prefixes(&stripped);
                if !literal.is_empty() {
                    return Err(forbidden_plaintext_err(
                        &format!(
                            "个人请求 `{req_id}` 的敏感{section_zh} `{}` 包含明文凭据，请改用 `${{env.*}}`、`${{vars.*}}` 或 `{{{{ vars.* }}}}` 变量占位符",
                            key.trim()
                        ),
                        &format!(
                            "Sensitive {section_en} `{}` in personal request `{req_id}` contains a plaintext secret; use `${{env.*}}`, `${{vars.*}}`, or `{{{{ vars.* }}}}` placeholders instead",
                            key.trim()
                        ),
                    ));
                }
            }
            _ => {
                return Err(forbidden_plaintext_err(
                    &format!(
                        "个人请求 `{req_id}` 的敏感{section_zh} `{}` 包含非占位符明文凭据",
                        key.trim()
                    ),
                    &format!(
                        "Sensitive {section_en} `{}` in personal request `{req_id}` contains a non-placeholder plaintext secret",
                        key.trim()
                    ),
                ));
            }
        }
    }

    if let Some(s) = val.as_str() {
        if has_pem_private_key(s) {
            return Err(forbidden_plaintext_err(
                &format!("个人请求 `{req_id}` 的{section_zh}包含 PEM 私钥明文"),
                &format!(
                    "Plaintext PEM private key detected in {section_en} of personal request `{req_id}`"
                ),
            ));
        }
        if has_non_templated_bearer_literal(s) {
            return Err(forbidden_plaintext_err(
                &format!(
                    "个人请求 `{req_id}` 的{section_zh}包含明文 `Bearer` 令牌，请改用 `${{env.*}}` 或 `${{vars.*}}` 变量占位符"
                ),
                &format!(
                    "Plaintext `Bearer` token detected in {section_en} of personal request `{req_id}`; use `${{env.*}}` or `${{vars.*}}` placeholders instead"
                ),
            ));
        }
    }

    Ok(())
}

fn validate_sensitive_kv_json(
    req_id: &str,
    section_zh: &str,
    section_en: &str,
    value: &Value,
) -> Result<(), ServerError> {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                validate_sensitive_kv_entry(req_id, section_zh, section_en, k, v)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let key = obj.get("key").and_then(Value::as_str).unwrap_or("");
                if let Some(val) = obj.get("value") {
                    validate_sensitive_kv_entry(req_id, section_zh, section_en, key, val)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_personal_json_secrets(raw: &Value) -> Result<(), ServerError> {
    validate_project_json_secrets(raw).map_err(map_protocol_err)?;

    if contains_smp_token_in_json(raw) {
        return Err(forbidden_plaintext_err(
            "个人空间同步数据中检测到明文 `smp_` 或 `smu_` 令牌，请改用 `${env.*}` 或 `${vars.*}` 占位符",
            "Plaintext `smp_` or `smu_` token detected in personal space payload; use `${env.*}` or `${vars.*}` placeholders instead",
        ));
    }

    // Run global PEM scan before per-key validation so a PEM key placed inside a header key cannot echo.
    if contains_pem_private_key_in_json(raw) {
        return Err(forbidden_plaintext_err(
            "个人空间同步数据中检测到 PEM 私钥明文",
            "Plaintext PEM private key detected in personal space payload",
        ));
    }

    if let Some(envs) = raw.get("environments").and_then(Value::as_array) {
        for (idx, item) in envs.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let slug = obj
                .get("slug")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("environments[{idx}]"));
            for key in obj.keys() {
                if FORBIDDEN_ENV_KEYS.contains(&key.to_ascii_lowercase().as_str()) {
                    return Err(forbidden_plaintext_err(
                        &format!("个人环境 `{slug}` 包含禁止字段 `{key}`"),
                        &format!("Personal environment `{slug}` contains forbidden field `{key}`"),
                    ));
                }
            }
            if let Some(vars) = obj.get("variables").and_then(Value::as_array) {
                for var in vars {
                    let Some(var_obj) = var.as_object() else {
                        continue;
                    };
                    for key in var_obj.keys() {
                        if FORBIDDEN_ENV_VAR_KEYS.contains(&key.to_ascii_lowercase().as_str()) {
                            return Err(forbidden_plaintext_err(
                                &format!("个人环境 `{slug}` 变量包含禁止字段 `{key}`"),
                                &format!(
                                    "Personal environment `{slug}` variable contains forbidden field `{key}`"
                                ),
                            ));
                        }
                    }
                    if let Some(default_val) = var_obj.get("default_value") {
                        if contains_pem_private_key_in_json(default_val) {
                            return Err(forbidden_plaintext_err(
                                &format!("个人环境 `{slug}` 变量包含 PEM 私钥明文"),
                                &format!(
                                    "Plaintext PEM private key detected in personal environment `{slug}` variable"
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    if let Some(sets) = raw
        .get("bank")
        .and_then(|b| b.get("sets"))
        .and_then(Value::as_array)
    {
        for (idx, set_val) in sets.iter().enumerate() {
            let Some(set_obj) = set_val.as_object() else {
                continue;
            };
            let slug = set_obj
                .get("slug")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("bank.sets[{idx}]"));
            if let Some(vars) = set_obj.get("variables").and_then(Value::as_array) {
                for var in vars {
                    let Some(var_obj) = var.as_object() else {
                        continue;
                    };
                    for key in var_obj.keys() {
                        if FORBIDDEN_BANK_VAR_KEYS.contains(&key.to_ascii_lowercase().as_str()) {
                            return Err(forbidden_plaintext_err(
                                &format!("个人变量集 `{slug}` 变量包含禁止字段 `{key}`"),
                                &format!(
                                    "Personal bank set `{slug}` variable contains forbidden field `{key}`"
                                ),
                            ));
                        }
                    }
                    if let Some(val) = var_obj.get("value") {
                        if contains_pem_private_key_in_json(val) {
                            return Err(forbidden_plaintext_err(
                                &format!("个人变量集 `{slug}` 变量包含 PEM 私钥明文"),
                                &format!(
                                    "Plaintext PEM private key detected in personal bank set `{slug}` variable"
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    if let Some(reqs) = raw.get("requests").and_then(Value::as_array) {
        for (idx, req_val) in reqs.iter().enumerate() {
            let req_id = req_val
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("requests[{idx}]"));

            if let Some(auth_obj) = req_val.get("auth").and_then(Value::as_object) {
                for key in auth_obj.keys() {
                    if FORBIDDEN_AUTH_EXTRA_KEYS.contains(&key.to_ascii_lowercase().as_str()) {
                        return Err(forbidden_plaintext_err(
                            &format!("个人请求 `{req_id}` 鉴权配置包含禁止字段 `{key}`"),
                            &format!(
                                "Personal request `{req_id}` auth contains forbidden field `{key}`"
                            ),
                        ));
                    }
                }
            }

            for (field, section_zh, section_en) in [
                ("headers", "请求头", "header"),
                ("grpc_metadata", "gRPC 元数据", "gRPC metadata"),
                ("query", "Query 参数", "query parameter"),
                ("params", "Query 参数", "query parameter"),
            ] {
                if let Some(kv_val) = req_val.get(field) {
                    validate_sensitive_kv_json(&req_id, section_zh, section_en, kv_val)?;
                }
            }

            for (field, field_zh, field_en) in [
                ("url", "URL", "URL"),
                ("body", "请求体", "body"),
                ("body_text", "请求体", "body"),
                ("graphql_variables", "GraphQL 变量", "GraphQL variables"),
                ("grpc_message_json", "gRPC 消息体", "gRPC message"),
                ("ws_send_text", "WebSocket 消息", "WebSocket payload"),
            ] {
                if let Some(text) = req_val.get(field).and_then(Value::as_str) {
                    if has_pem_private_key(text) {
                        return Err(forbidden_plaintext_err(
                            &format!("个人请求 `{req_id}` 的{field_zh}包含 PEM 私钥明文"),
                            &format!(
                                "Plaintext PEM private key detected in {field_en} of personal request `{req_id}`"
                            ),
                        ));
                    }
                    if has_non_templated_bearer_literal(text) {
                        return Err(forbidden_plaintext_err(
                            &format!(
                                "个人请求 `{req_id}` 的{field_zh}包含明文 `Bearer` 令牌，请改用 `${{env.*}}` 或 `${{vars.*}}` 变量占位符"
                            ),
                            &format!(
                                "Plaintext `Bearer` token detected in {field_en} of personal request `{req_id}`; use `${{env.*}}` or `${{vars.*}}` placeholders instead"
                            ),
                        ));
                    }
                }
            }

            for (field, field_zh, field_en) in [
                ("pre_steps", "前置步骤", "pre_steps"),
                ("post_steps", "后置步骤", "post_steps"),
            ] {
                if let Some(steps_val) = req_val.get(field) {
                    if contains_bearer_literal_in_json(steps_val) {
                        return Err(forbidden_plaintext_err(
                            &format!(
                                "个人请求 `{req_id}` 的{field_zh}包含明文 `Bearer` 令牌，请改用 `${{env.*}}` 或 `${{vars.*}}` 变量占位符"
                            ),
                            &format!(
                                "Plaintext `Bearer` token detected in {field_en} of personal request `{req_id}`; use `${{env.*}}` or `${{vars.*}}` placeholders instead"
                            ),
                        ));
                    }
                }
            }
        }
    }

    Ok(())
}

fn parse_personal_push_body(raw: Value) -> Result<ParsedPersonalPushRequest, ServerError> {
    let Some(obj) = raw.as_object() else {
        return Err(ServerError::bad_request(
            "个人空间同步请求体必须为 JSON 对象",
            "Personal space sync push request body must be a JSON object",
        ));
    };

    let Some(space_val) = obj.get("space").filter(|v| v.is_object()).cloned() else {
        return Err(ServerError::bad_request(
            "个人空间同步请求体缺少有效的 `space` 对象",
            "Personal space sync push request body is missing a valid `space` object",
        ));
    };

    let base_hashes = match obj.get("base_hashes") {
        None | Some(Value::Null) => match obj.get("plan") {
            None | Some(Value::Null) => None,
            Some(plan_val) => {
                let plan = serde_json::from_value::<SyncPlan>(plan_val.clone()).map_err(|_| {
                    ServerError::validation_failed(
                        "plan 必须为合法的 SyncPlan 对象",
                        "`plan` must be a valid SyncPlan object",
                    )
                })?;
                let mut derived = BTreeMap::new();
                for item in plan.items {
                    if let Some(base_hash) = item.base_hash.filter(|h| !h.is_empty()) {
                        derived.insert(item.entity_key, base_hash);
                    }
                }
                Some(derived)
            }
        },
        Some(val) => Some(
            serde_json::from_value::<BTreeMap<String, String>>(val.clone()).map_err(|_| {
                ServerError::validation_failed(
                    "base_hashes 必须为字符串键值映射",
                    "`base_hashes` must be a string-to-string map",
                )
            })?,
        ),
    };

    let conflict_strategy = match obj.get("conflict_strategy") {
        None | Some(Value::Null) => ConflictStrategy::Fail,
        Some(val) => {
            let s = val.as_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "conflict_strategy 必须为字符串",
                    "`conflict_strategy` must be a string",
                )
            })?;
            match s.trim().to_ascii_lowercase().as_str() {
                "fail" => ConflictStrategy::Fail,
                "local" | "force_local" | "prefer_local" => ConflictStrategy::PreferLocal,
                "remote" | "prefer_remote" => ConflictStrategy::PreferRemote,
                _ => {
                    return Err(ServerError::validation_failed(
                        "conflict_strategy 仅支持 fail、local、force_local、prefer_local、remote 或 prefer_remote",
                        "`conflict_strategy` must be one of fail, local, force_local, prefer_local, remote, or prefer_remote",
                    ));
                }
            }
        }
    };

    let mut resolutions = BTreeMap::new();
    match obj.get("resolutions") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (entity_key, raw_choice) in map {
                let key = entity_key.trim();
                if !is_personal_entity_key(key) {
                    return Err(ServerError::validation_failed(
                        format!("resolutions 包含无效的个人空间实体键 `{key}`"),
                        format!(
                            "`resolutions` contains invalid personal-space entity key `{key}`"
                        ),
                    ));
                }
                let choice_str = raw_choice.as_str().ok_or_else(|| {
                    ServerError::validation_failed(
                        format!("resolutions.`{key}` 必须为字符串"),
                        format!("`resolutions.{key}` must be a string"),
                    )
                })?;
                let choice = match choice_str.trim().to_ascii_lowercase().as_str() {
                    "local" | "prefer_local" => ResolutionChoice::Local,
                    "remote" | "prefer_remote" => ResolutionChoice::Remote,
                    _ => {
                        return Err(ServerError::validation_failed(
                            format!(
                                "resolutions.`{key}` 仅支持 local、prefer_local、remote 或 prefer_remote"
                            ),
                            format!(
                                "`resolutions.{key}` must be one of local, prefer_local, remote, or prefer_remote"
                            ),
                        ));
                    }
                };
                resolutions.insert(key.to_string(), choice);
            }
        }
        Some(_) => {
            return Err(ServerError::validation_failed(
                "resolutions 必须为 JSON 对象",
                "`resolutions` must be a JSON object",
            ));
        }
    }

    let expected_revision = match obj.get("expected_revision") {
        None | Some(Value::Null) => None,
        Some(val) => {
            let s = val.as_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "expected_revision 必须为字符串",
                    "`expected_revision` must be a string",
                )
            })?;
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
    };

    Ok(ParsedPersonalPushRequest {
        space_val,
        base_hashes,
        conflict_strategy,
        resolutions,
        expected_revision,
    })
}

fn normalize_personal_space(space: &mut PersonalSpaceEnvelope) {
    sanitize_personal_space_for_sync(space);

    for req in &mut space.requests {
        req.id = req.id.trim().to_string();
        req.folder_path = req.folder_path.trim().to_string();
        req.method = req.method.trim().to_ascii_uppercase();
        req.url = req.url.trim().to_string();
        req.name = req.name.trim().to_string();
    }

    for env in &mut space.environments {
        env.slug = env.slug.trim().to_string();
        env.name = env.name.trim().to_string();
        for var in &mut env.variables {
            var.key = var.key.trim().to_string();
        }
    }

    for ds in &mut space.bank.datasources {
        ds.key = ds.key.trim().to_string();
        ds.name = ds.name.trim().to_string();
        ds.host = ds.host.trim().to_string();
        ds.database_name = ds.database_name.trim().to_string();
        ds.username = ds.username.trim().to_string();
        if let Some(ref mut sr) = ds.secret_ref {
            *sr = sr.trim().to_string();
        }
    }

    for set in &mut space.bank.sets {
        set.slug = set.slug.trim().to_string();
        set.name = set.name.trim().to_string();
        for bv in &mut set.variables {
            bv.key = bv.key.trim().to_string();
            bv.name = bv.name.trim().to_string();
            bv.source = bv.source.trim().to_string();
        }
        for op in &mut set.operations {
            op.key = op.key.trim().to_string();
            op.name = op.name.trim().to_string();
            op.datasource_key = op.datasource_key.trim().to_string();
            if let Some(ref mut cmd) = op.redis_command {
                *cmd = cmd.trim().to_string();
            }
            for rule in &mut op.capture_rules {
                if let Some(ref mut slug) = rule.target_set_slug {
                    *slug = slug.trim().to_string();
                }
            }
        }
    }
}

fn validate_personal_space(
    space: &PersonalSpaceEnvelope,
    require_ds_refs_present: bool,
) -> Result<(), ServerError> {
    let mut seen_req_ids = BTreeSet::new();
    for req in &space.requests {
        if req.id.is_empty() || req.id.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ServerError::validation_failed(
                "个人请求 id 不能为空且不能包含空白或控制字符",
                "Personal request `id` must be non-empty without whitespace or control chars",
            ));
        }
        validate_max_chars(&req.id, 255, "个人请求 id", "Personal request `id`")?;
        if !seen_req_ids.insert(req.id.clone()) {
            return Err(ServerError::validation_failed(
                format!("个人请求 id 重复 `{}`", req.id),
                format!("Duplicate personal request id `{}`", req.id),
            ));
        }
        validate_max_chars(
            &req.folder_path,
            512,
            "个人请求目录 folder_path",
            "Personal request `folder_path`",
        )?;
        if req.folder_path.contains('\0') || req.folder_path.contains('\\') {
            return Err(ServerError::validation_failed(
                "个人请求 folder_path 包含非法字符",
                "Personal request `folder_path` contains invalid characters",
            ));
        }
        if req.method.is_empty() || req.method.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ServerError::validation_failed(
                "个人请求方法 method 无效",
                "Invalid personal request `method`",
            ));
        }
        validate_max_chars(&req.method, 16, "个人请求方法 method", "Personal request `method`")?;
        if req.url.is_empty() || req.url.chars().any(char::is_control) {
            return Err(ServerError::validation_failed(
                "个人请求 url 不能为空且不能包含控制字符",
                "Personal request `url` must be non-empty without control characters",
            ));
        }
        if req.name.is_empty() || req.name.chars().any(char::is_control) {
            return Err(ServerError::validation_failed(
                "个人请求名称不能为空且不能包含控制字符",
                "Personal request `name` must be non-empty without control characters",
            ));
        }
        validate_max_chars(&req.name, 255, "个人请求名称", "Personal request `name`")?;
    }

    let mut seen_env_slugs = BTreeSet::new();
    let mut default_env_by_scope: BTreeSet<&'static str> = BTreeSet::new();
    for env in &space.environments {
        let slug = validate_env_slug(&env.slug)?;
        if !seen_env_slugs.insert(slug.clone()) {
            return Err(ServerError::validation_failed(
                format!("个人环境中存在重复的 slug `{slug}`"),
                format!("Duplicate personal environment slug `{slug}`"),
            ));
        }
        validate_env_name(&env.name)?;
        let _ = validate_and_sanitize_env_variables(env.variables.clone())?;
        let scope_key = env_scope_str(env.scope);
        if env.is_default && !default_env_by_scope.insert(scope_key) {
            return Err(ServerError::validation_failed(
                format!("同一作用域 `{scope_key}` 不允许存在多个默认个人环境"),
                format!("Multiple default personal environments declared in scope `{scope_key}`"),
            ));
        }
    }

    let mut seen_ds_keys = BTreeSet::new();
    for ds in &space.bank.datasources {
        let key = validate_bank_key(&ds.key, "数据源 key", "Datasource `key`")?;
        if !seen_ds_keys.insert(key.clone()) {
            return Err(ServerError::validation_failed(
                format!("重复的个人数据源 key `{key}`"),
                format!("Duplicate personal datasource key `{key}`"),
            ));
        }
        let name = ds.name.trim();
        if name.is_empty() {
            return Err(ServerError::validation_failed(
                "数据源名称不能为空",
                "Datasource name must not be empty",
            ));
        }
        validate_max_chars(name, 120, "数据源名称", "Datasource name")?;
        if let Some(ref sr) = ds.secret_ref {
            validate_max_chars(sr, 512, "数据源 secret_ref", "Datasource `secret_ref`")?;
        }
        if ds.managed_by_server {
            return Err(ServerError::validation_failed(
                format!("个人数据源 `{key}` 不允许设置 managed_by_server=true"),
                format!("Personal datasource `{key}` must not set `managed_by_server=true`"),
            ));
        }
        validate_port_opt(ds.port.map(i32::from), ds.db_type)?;
        validate_and_normalize_connection_target(ds.db_type, &ds.host, &ds.database_name)?;
        validate_max_chars(ds.username.trim(), 120, "数据源用户名", "Datasource `username`")?;
    }

    let mut seen_set_slugs = BTreeSet::new();
    for set in &space.bank.sets {
        validate_bank_set_slug(&set.slug).map_err(map_protocol_err)?;
        if !seen_set_slugs.insert(set.slug.clone()) {
            return Err(ServerError::validation_failed(
                format!("重复的个人变量集 slug `{}`", set.slug),
                format!("Duplicate personal bank variable set slug `{}`", set.slug),
            ));
        }
        if (set.slug == "global") != set.is_builtin {
            return Err(ServerError::validation_failed(
                format!("个人变量集 `{}` 的 is_builtin 标志无效", set.slug),
                format!(
                    "Personal bank variable set `{}` violates the built-in `global` invariant",
                    set.slug
                ),
            ));
        }
        let set_name = set.name.trim();
        if set_name.is_empty() {
            return Err(ServerError::validation_failed(
                format!("个人变量集 `{}` 名称不能为空", set.slug),
                format!("Personal bank variable set `{}` name must not be empty", set.slug),
            ));
        }
        validate_max_chars(set_name, 120, "变量集名称", "Bank variable set name")?;
        validate_max_chars(
            &set.description,
            500,
            "变量集描述",
            "Bank variable set description",
        )?;

        let mut seen_var_keys = BTreeSet::new();
        let mut seen_var_names = BTreeSet::new();
        for var in &set.variables {
            let key = validate_bank_key(&var.key, "变量 key", "Bank variable `key`")?;
            if !seen_var_keys.insert(key.clone()) {
                return Err(ServerError::validation_failed(
                    format!("变量集 `{}` 中存在重复变量 key `{key}`", set.slug),
                    format!("Duplicate bank variable key `{key}` in set `{}`", set.slug),
                ));
            }
            let name = var.name.trim();
            if name.is_empty() {
                return Err(ServerError::validation_failed(
                    "数据银行变量名称不能为空",
                    "Bank variable name must not be empty",
                ));
            }
            validate_max_chars(name, 120, "数据银行变量名称", "Bank variable name")?;
            if !seen_var_names.insert(name.to_string()) {
                return Err(ServerError::validation_failed(
                    format!("变量集 `{}` 中存在重复变量 `{name}`", set.slug),
                    format!("Duplicate bank variable `{name}` in set `{}`", set.slug),
                ));
            }
        }

        let mut seen_op_keys = BTreeSet::new();
        for op in &set.operations {
            let key = validate_bank_key(&op.key, "操作 key", "Bank operation `key`")?;
            if !seen_op_keys.insert(key.clone()) {
                return Err(ServerError::validation_failed(
                    format!("变量集 `{}` 中存在重复操作 key `{key}`", set.slug),
                    format!("Duplicate bank operation key `{key}` in set `{}`", set.slug),
                ));
            }
            let name = op.name.trim();
            if name.is_empty() {
                return Err(ServerError::validation_failed(
                    "数据银行操作名称不能为空",
                    "Bank operation name must not be empty",
                ));
            }
            validate_max_chars(name, 120, "数据银行操作名称", "Bank operation name")?;
            if let Some(ref cmd) = op.redis_command {
                validate_max_chars(
                    cmd.trim(),
                    64,
                    "Redis 命令 redis_command",
                    "Bank operation `redis_command`",
                )?;
            }
            match op.op_type {
                BankOperationType::HttpCall => {
                    if !op.datasource_key.trim().is_empty() {
                        return Err(ServerError::validation_failed(
                            format!("http_call 操作 `{key}` 不允许绑定 datasource_key"),
                            format!(
                                "`http_call` operation `{key}` must not bind `datasource_key`"
                            ),
                        ));
                    }
                    let http_cfg = op.http_config.as_ref().ok_or_else(|| {
                        ServerError::validation_failed(
                            format!("http_call 操作 `{key}` 缺少 http_config"),
                            format!("`http_call` operation `{key}` is missing `http_config`"),
                        )
                    })?;
                    let http_cfg_val =
                        serde_json::to_value(http_cfg).map_err(|_| ServerError::internal_error())?;
                    validate_http_config(&http_cfg_val)?;
                }
                BankOperationType::DbQuery | BankOperationType::RedisCmd => {
                    let ds_key = op.datasource_key.trim();
                    if ds_key.is_empty() {
                        return Err(ServerError::validation_failed(
                            format!("个人空间操作 `{key}` 必须指定本人拥有的 datasource_key"),
                            format!(
                                "Personal-space operation `{key}` must specify an owned `datasource_key`"
                            ),
                        ));
                    }
                    if require_ds_refs_present && !seen_ds_keys.contains(ds_key) {
                        return Err(ServerError::validation_failed(
                            format!("引用的个人数据源 `{ds_key}` 不存在或不属于当前用户"),
                            format!(
                                "Referenced personal datasource `{ds_key}` does not exist or is not owned by the caller"
                            ),
                        ));
                    }
                }
            }
            let rules_val =
                serde_json::to_value(&op.capture_rules).map_err(|_| ServerError::internal_error())?;
            let _ = parse_capture_rules(&rules_val)?;
        }
    }

    Ok(())
}

async fn ensure_personal_global_set(
    conn: &mut PgConnection,
    owner_user_id: Uuid,
) -> Result<Uuid, ServerError> {
    sqlx::query(
        r#"
        INSERT INTO simmock_bank_variable_sets (
            project_id, owner_user_id, slug, name, description, is_builtin, sort_order
        )
        VALUES (NULL, $1, 'global', 'Global', 'Built-in global variable set', TRUE, 0)
        ON CONFLICT (owner_user_id, slug) WHERE owner_user_id IS NOT NULL DO NOTHING
        "#,
    )
    .bind(owner_user_id)
    .execute(&mut *conn)
    .await?;

    let set_id: Uuid = sqlx::query_scalar(
        r#"
        SELECT id
        FROM simmock_bank_variable_sets
        WHERE owner_user_id = $1 AND project_id IS NULL AND slug = 'global'
        "#,
    )
    .bind(owner_user_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(set_id)
}

fn derive_request_path(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    let candidate = if let Ok(parsed) = url::Url::parse(trimmed) {
        let p = parsed.path();
        if p.is_empty() {
            "/".to_string()
        } else {
            p.to_string()
        }
    } else {
        trimmed
            .split(['?', '#'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("/")
            .to_string()
    };
    candidate.chars().take(512).collect()
}

fn compute_base_hashes(
    space: &PersonalSpaceEnvelope,
) -> Result<BTreeMap<String, String>, ServerError> {
    let plan =
        compute_personal_sync_plan(&BTreeMap::new(), space, space).map_err(map_protocol_err)?;
    let mut hashes = BTreeMap::new();
    for item in plan.items {
        if let Some(h) = item.local_hash {
            hashes.insert(item.entity_key, h);
        }
    }
    Ok(hashes)
}

fn compute_personal_revision(base_hashes: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"simmock:personal_rev:");
    for (k, v) in base_hashes {
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

async fn load_personal_space_from_db(
    conn: &mut PgConnection,
    owner_user_id: Uuid,
) -> Result<PersonalSpaceEnvelope, ServerError> {
    let _global_id = ensure_personal_global_set(conn, owner_user_id).await?;
    let mut latest_ts: Option<DateTime<Utc>> = None;
    let mut track_ts = |ts: DateTime<Utc>| {
        if latest_ts.is_none_or(|cur| ts > cur) {
            latest_ts = Some(ts);
        }
    };

    let req_rows = sqlx::query_as::<_, PersonalRequestRow>(
        r#"
        SELECT payload_json, updated_at
        FROM simmock_personal_requests
        WHERE owner_user_id = $1
        ORDER BY directory_path ASC, request_key ASC
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut requests = Vec::with_capacity(req_rows.len());
    for row in req_rows {
        track_ts(row.updated_at);
        let mut req: SavedRequestSpec = serde_json::from_value(row.payload_json).map_err(|_| {
            ServerError::internal_error()
        })?;
        req.binary_file_path = None;
        requests.push(req);
    }

    let env_rows = sqlx::query_as::<_, PersonalEnvRow>(
        r#"
        SELECT id, slug, name, scope, is_default, variables_json, updated_at
        FROM simmock_personal_environments
        WHERE owner_user_id = $1
        ORDER BY scope ASC, is_default DESC, slug ASC
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut environments = Vec::with_capacity(env_rows.len());
    for row in env_rows {
        let _ = row.id;
        track_ts(row.updated_at);
        let scope = validate_env_scope(&row.scope)?;
        let variables = parse_variables_json(&row.variables_json);
        environments.push(EnvironmentSpec {
            slug: row.slug,
            name: row.name,
            scope,
            is_default: row.is_default,
            variables,
        });
    }

    let ds_rows = sqlx::query_as::<_, PersonalDataSourceRow>(
        r#"
        SELECT
            id, key, name, scope, managed_by_server, db_type, host, port,
            database_name, username, secret_ref, is_enabled, updated_at
        FROM simmock_personal_data_sources
        WHERE owner_user_id = $1
        ORDER BY created_at ASC, key ASC
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut datasources = Vec::with_capacity(ds_rows.len());
    let mut ds_id_to_key = HashMap::with_capacity(ds_rows.len());
    for row in ds_rows {
        track_ts(row.updated_at);
        ds_id_to_key.insert(row.id, row.key.clone());
        datasources.push(DataSourceSpec {
            key: row.key,
            name: row.name,
            scope: validate_env_scope(&row.scope)?,
            managed_by_server: row.managed_by_server,
            db_type: validate_db_type(&row.db_type)?,
            host: row.host,
            port: row.port.and_then(|p| u16::try_from(p).ok()),
            database_name: row.database_name,
            username: row.username,
            secret_ref: row.secret_ref,
            is_enabled: row.is_enabled,
        });
    }

    let set_rows = sqlx::query_as::<_, PersonalBankSetRow>(
        r#"
        SELECT id, slug, name, description, is_builtin, updated_at
        FROM simmock_bank_variable_sets
        WHERE owner_user_id = $1 AND project_id IS NULL
        ORDER BY is_builtin DESC, sort_order ASC, slug ASC
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut *conn)
    .await?;

    let var_rows = sqlx::query_as::<_, PersonalBankVarRow>(
        r#"
        SELECT v.id, v.set_id, v.key, v.name, v.value, v.is_secret, v.source, v.updated_at
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE s.owner_user_id = $1 AND s.project_id IS NULL AND v.project_id IS NULL
        ORDER BY v.created_at ASC, v.key ASC, v.name ASC
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut vars_by_set: HashMap<Uuid, Vec<BankVariableSpec>> = HashMap::new();
    for row in var_rows {
        let _ = row.id;
        track_ts(row.updated_at);
        vars_by_set
            .entry(row.set_id)
            .or_default()
            .push(BankVariableSpec {
                key: row.key,
                name: row.name,
                value: if row.is_secret { None } else { row.value },
                is_secret: row.is_secret,
                source: row.source,
            });
    }

    let op_rows = sqlx::query_as::<_, PersonalBankOpRow>(
        r#"
        SELECT
            o.set_id, o.key, o.name, o.op_type, o.personal_datasource_id,
            o.sql_text, o.redis_command, o.redis_args, o.http_config,
            o.capture_rules, o.timeout_ms, o.max_rows, o.is_write, o.updated_at
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE s.owner_user_id = $1 AND s.project_id IS NULL AND o.project_id IS NULL
          AND o.op_type IN ('db_query', 'redis_cmd', 'http_call')
        ORDER BY o.created_at ASC, o.key ASC
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut ops_by_set: HashMap<Uuid, Vec<BankOperationSpec>> = HashMap::new();
    for row in op_rows {
        track_ts(row.updated_at);
        let op_type = match row.op_type.as_str() {
            "redis_cmd" => BankOperationType::RedisCmd,
            "http_call" => BankOperationType::HttpCall,
            _ => BankOperationType::DbQuery,
        };
        let datasource_key = if op_type == BankOperationType::HttpCall {
            String::new()
        } else {
            row.personal_datasource_id
                .and_then(|id| ds_id_to_key.get(&id))
                .cloned()
                .unwrap_or_default()
        };
        ops_by_set
            .entry(row.set_id)
            .or_default()
            .push(BankOperationSpec {
                key: row.key,
                name: row.name,
                op_type,
                datasource_key,
                sql_text: row.sql_text,
                redis_command: row.redis_command,
                redis_args: row.redis_args.and_then(|v| serde_json::from_value(v).ok()),
                http_config: row.http_config.and_then(|v| serde_json::from_value(v).ok()),
                timeout_ms: u64::try_from(row.timeout_ms.max(0)).unwrap_or(5000),
                max_rows: u32::try_from(row.max_rows.max(1)).ok(),
                is_write: row.is_write,
                capture_rules: serde_json::from_value(row.capture_rules).unwrap_or_default(),
            });
    }

    let mut sets = Vec::with_capacity(set_rows.len());
    for row in set_rows {
        track_ts(row.updated_at);
        sets.push(BankVariableSetSpec {
            slug: row.slug,
            name: row.name,
            description: row.description,
            is_builtin: row.is_builtin,
            variables: vars_by_set.remove(&row.id).unwrap_or_default(),
            operations: ops_by_set.remove(&row.id).unwrap_or_default(),
        });
    }

    let mut space = PersonalSpaceEnvelope {
        requests,
        environments,
        bank: BankSpec { datasources, sets },
        updated_at: latest_ts.unwrap_or_else(Utc::now).to_rfc3339(),
    };
    sanitize_personal_space_for_sync(&mut space);
    validate_personal_space_secrets(&space).map_err(map_protocol_err)?;
    Ok(space)
}

fn conflict_response(plan: &SyncPlan, request_id: &str) -> Response<Full<Bytes>> {
    let (message_zh, message_en) = if plan.conflict_count > 0 && plan.pull_count > 0 {
        (
            format!(
                "检测到 {} 项个人空间三路同步冲突及 {} 项未拉取远端变更，请先拉取合并或显式提供 resolutions/conflict_strategy",
                plan.conflict_count, plan.pull_count
            ),
            format!(
                "Detected {} personal-space three-way sync conflicts and {} unpulled remote changes; pull and merge or specify resolutions/conflict_strategy",
                plan.conflict_count, plan.pull_count
            ),
        )
    } else if plan.conflict_count > 0 {
        (
            format!(
                "检测到 {} 项个人空间三路同步冲突，请提供 resolutions 或 conflict_strategy",
                plan.conflict_count
            ),
            format!(
                "Detected {} personal-space three-way sync conflicts; specify resolutions or conflict_strategy",
                plan.conflict_count
            ),
        )
    } else {
        (
            format!(
                "检测到 {} 项未拉取的远端个人空间变更，请先拉取合并或显式提供 resolutions/conflict_strategy",
                plan.pull_count
            ),
            format!(
                "Detected {} unpulled remote personal-space changes; pull to merge or specify resolutions/conflict_strategy",
                plan.pull_count
            ),
        )
    };
    json_response(
        StatusCode::CONFLICT,
        &json!({
            "error": {
                "code": "server.sync_conflict",
                "message_zh": message_zh,
                "message_en": message_en,
                "request_id": request_id
            },
            "conflict_count": plan.conflict_count,
            "pull_count": plan.pull_count,
            "plan": plan
        }),
    )
}

fn merge_personal_spaces(
    plan: &SyncPlan,
    incoming: &PersonalSpaceEnvelope,
    remote: &PersonalSpaceEnvelope,
    strategy: ConflictStrategy,
    resolutions: &BTreeMap<String, ResolutionChoice>,
) -> Option<PersonalSpaceEnvelope> {
    let mut choices: BTreeMap<String, ResolutionChoice> = BTreeMap::new();
    for item in &plan.items {
        let choice = match item.status {
            SyncConflictStatus::Unchanged | SyncConflictStatus::Converged => ResolutionChoice::Remote,
            SyncConflictStatus::LocalModified => resolutions
                .get(&item.entity_key)
                .copied()
                .unwrap_or(ResolutionChoice::Local),
            SyncConflictStatus::RemoteModified | SyncConflictStatus::Conflict => {
                if let Some(explicit) = resolutions.get(&item.entity_key).copied() {
                    explicit
                } else {
                    match strategy {
                        ConflictStrategy::Fail => return None,
                        ConflictStrategy::PreferLocal => ResolutionChoice::Local,
                        ConflictStrategy::PreferRemote => ResolutionChoice::Remote,
                    }
                }
            }
        };
        choices.insert(item.entity_key.clone(), choice);
    }

    let in_reqs: HashMap<&str, &SavedRequestSpec> = incoming
        .requests
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect();
    let rem_reqs: HashMap<&str, &SavedRequestSpec> = remote
        .requests
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect();
    let in_envs: HashMap<&str, &EnvironmentSpec> = incoming
        .environments
        .iter()
        .map(|e| (e.slug.as_str(), e))
        .collect();
    let rem_envs: HashMap<&str, &EnvironmentSpec> = remote
        .environments
        .iter()
        .map(|e| (e.slug.as_str(), e))
        .collect();
    let in_ds: HashMap<&str, &DataSourceSpec> = incoming
        .bank
        .datasources
        .iter()
        .map(|d| (d.key.as_str(), d))
        .collect();
    let rem_ds: HashMap<&str, &DataSourceSpec> = remote
        .bank
        .datasources
        .iter()
        .map(|d| (d.key.as_str(), d))
        .collect();
    let in_sets: HashMap<&str, &BankVariableSetSpec> = incoming
        .bank
        .sets
        .iter()
        .map(|s| (s.slug.as_str(), s))
        .collect();
    let rem_sets: HashMap<&str, &BankVariableSetSpec> = remote
        .bank
        .sets
        .iter()
        .map(|s| (s.slug.as_str(), s))
        .collect();

    let mut requests = Vec::new();
    let mut environments = Vec::new();
    let mut datasources = Vec::new();
    let mut sets = Vec::new();

    for item in &plan.items {
        let choice = choices
            .get(&item.entity_key)
            .copied()
            .unwrap_or(ResolutionChoice::Remote);
        match item.kind {
            SyncEntityKind::Request => {
                if let Some(id) = item.entity_key.strip_prefix("request:") {
                    let chosen = match choice {
                        ResolutionChoice::Local => in_reqs.get(id).copied(),
                        ResolutionChoice::Remote => rem_reqs.get(id).copied(),
                    };
                    if let Some(r) = chosen {
                        requests.push(r.clone());
                    }
                }
            }
            SyncEntityKind::Environment => {
                if let Some(slug) = item.entity_key.strip_prefix("env:") {
                    let chosen = match choice {
                        ResolutionChoice::Local => in_envs.get(slug).copied(),
                        ResolutionChoice::Remote => rem_envs.get(slug).copied(),
                    };
                    if let Some(e) = chosen {
                        environments.push(e.clone());
                    }
                }
            }
            SyncEntityKind::BankDatasource => {
                if let Some(key) = item.entity_key.strip_prefix("bank_ds:") {
                    let chosen = match choice {
                        ResolutionChoice::Local => in_ds.get(key).copied(),
                        ResolutionChoice::Remote => rem_ds.get(key).copied(),
                    };
                    if let Some(d) = chosen {
                        datasources.push(d.clone());
                    }
                }
            }
            SyncEntityKind::BankSet => {
                if let Some(slug) = item.entity_key.strip_prefix("bank_set:") {
                    let chosen = match choice {
                        ResolutionChoice::Local => in_sets
                            .get(slug)
                            .copied()
                            .or_else(|| if slug == "global" { rem_sets.get("global").copied() } else { None }),
                        ResolutionChoice::Remote => rem_sets.get(slug).copied(),
                    };
                    if let Some(s) = chosen {
                        sets.push(s.clone());
                    }
                }
            }
            SyncEntityKind::Directory
            | SyncEntityKind::Api
            | SyncEntityKind::Scenario
            | SyncEntityKind::LoadPlan
            | SyncEntityKind::Asset => {}
        }
    }

    if !sets.iter().any(|s| s.slug == "global") {
        if let Some(global) = rem_sets.get("global") {
            sets.insert(0, (*global).clone());
        }
    }

    Some(PersonalSpaceEnvelope {
        requests,
        environments,
        bank: BankSpec { datasources, sets },
        updated_at: String::new(),
    })
}

async fn resolve_owned_personal_datasource_id(
    conn: &mut PgConnection,
    owner_user_id: Uuid,
    ds_key: &str,
) -> Result<Uuid, ServerError> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_personal_data_sources WHERE owner_user_id = $1 AND key = $2",
    )
    .bind(owner_user_id)
    .bind(ds_key)
    .fetch_optional(&mut *conn)
    .await?;

    found.ok_or_else(|| {
        ServerError::validation_failed(
            format!("引用的个人数据源 `{ds_key}` 不存在或不属于当前用户"),
            format!(
                "Referenced personal datasource `{ds_key}` does not exist or is not owned by the caller"
            ),
        )
    })
}

async fn persist_personal_space_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner_user_id: Uuid,
    merged: &PersonalSpaceEnvelope,
) -> Result<(), PersonalSyncTxError> {
    // 1. Upsert personal datasources (delete omitted ones only AFTER ops are updated/deleted).
    let existing_ds: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, key FROM simmock_personal_data_sources WHERE owner_user_id = $1 FOR UPDATE",
    )
    .bind(owner_user_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing_ds_by_key: HashMap<String, Uuid> = existing_ds
        .into_iter()
        .map(|(id, key)| (key, id))
        .collect();
    let mut kept_ds_keys = BTreeSet::new();

    for ds in &merged.bank.datasources {
        if ds.managed_by_server {
            return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                format!("个人数据源 `{}` 不允许设置 managed_by_server=true", ds.key),
                format!(
                    "Personal datasource `{}` must not set `managed_by_server=true`",
                    ds.key
                ),
            )));
        }
        let port_opt = validate_port_opt(ds.port.map(i32::from), ds.db_type)?;
        let (host, database_name) =
            validate_and_normalize_connection_target(ds.db_type, &ds.host, &ds.database_name)?;
        let scope_s = env_scope_str(ds.scope);
        let db_type_s = db_type_str(ds.db_type);
        let username = ds.username.trim();
        let secret_ref = ds.secret_ref.as_deref().map(str::trim).filter(|s| !s.is_empty());

        if let Some(existing_id) = existing_ds_by_key.remove(&ds.key) {
            sqlx::query(
                r#"
                UPDATE simmock_personal_data_sources
                SET name = $1,
                    scope = $2,
                    managed_by_server = FALSE,
                    db_type = $3,
                    host = $4,
                    port = $5,
                    database_name = $6,
                    username = $7,
                    secret_ref = $8,
                    is_enabled = $9,
                    updated_at = NOW()
                WHERE id = $10 AND owner_user_id = $11
                "#,
            )
            .bind(ds.name.trim())
            .bind(scope_s)
            .bind(db_type_s)
            .bind(&host)
            .bind(port_opt)
            .bind(&database_name)
            .bind(username)
            .bind(secret_ref)
            .bind(ds.is_enabled)
            .bind(existing_id)
            .bind(owner_user_id)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO simmock_personal_data_sources (
                    owner_user_id, key, name, scope, managed_by_server,
                    db_type, host, port, database_name, username,
                    secret_ref, description, is_enabled
                )
                VALUES ($1, $2, $3, $4, FALSE, $5, $6, $7, $8, $9, $10, '', $11)
                "#,
            )
            .bind(owner_user_id)
            .bind(&ds.key)
            .bind(ds.name.trim())
            .bind(scope_s)
            .bind(db_type_s)
            .bind(&host)
            .bind(port_opt)
            .bind(&database_name)
            .bind(username)
            .bind(secret_ref)
            .bind(ds.is_enabled)
            .execute(&mut **tx)
            .await?;
        }
        kept_ds_keys.insert(ds.key.clone());
    }

    // 2. Ensure built-in `global` set; upsert incoming variable sets.
    let _global_set_id = ensure_personal_global_set(tx, owner_user_id).await?;
    let existing_sets = sqlx::query_as::<_, PersonalBankSetRow>(
        r#"
        SELECT id, slug, name, description, is_builtin, updated_at
        FROM simmock_bank_variable_sets
        WHERE owner_user_id = $1 AND project_id IS NULL
        FOR UPDATE
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing_sets_by_slug: HashMap<String, PersonalBankSetRow> = existing_sets
        .into_iter()
        .map(|s| (s.slug.clone(), s))
        .collect();

    let mut incoming_set_ids: Vec<(Uuid, &BankVariableSetSpec)> =
        Vec::with_capacity(merged.bank.sets.len());
    let mut mutated_set_ids: BTreeSet<Uuid> = BTreeSet::new();
    for (idx, set_spec) in merged.bank.sets.iter().enumerate() {
        let sort_order = i32::try_from(idx).unwrap_or(0);
        let set_id = if let Some(existing_set) = existing_sets_by_slug.remove(&set_spec.slug) {
            if existing_set.is_builtin {
                if set_spec.name.trim() != existing_set.name {
                    return Err(PersonalSyncTxError::Server(builtin_set_immutable_error()));
                }
                if set_spec.description.trim() != existing_set.description {
                    sqlx::query(
                        r#"
                        UPDATE simmock_bank_variable_sets
                        SET description = $1,
                            updated_at = NOW()
                        WHERE id = $2 AND owner_user_id = $3 AND project_id IS NULL
                        "#,
                    )
                    .bind(set_spec.description.trim())
                    .bind(existing_set.id)
                    .bind(owner_user_id)
                    .execute(&mut **tx)
                    .await?;
                }
            } else {
                sqlx::query(
                    r#"
                    UPDATE simmock_bank_variable_sets
                    SET name = $1,
                        description = $2,
                        sort_order = $3,
                        updated_at = NOW()
                    WHERE id = $4 AND owner_user_id = $5 AND project_id IS NULL
                    "#,
                )
                .bind(set_spec.name.trim())
                .bind(set_spec.description.trim())
                .bind(sort_order)
                .bind(existing_set.id)
                .bind(owner_user_id)
                .execute(&mut **tx)
                .await?;
            }
            existing_set.id
        } else {
            let new_set_id = Uuid::new_v4();
            sqlx::query(
                r#"
                INSERT INTO simmock_bank_variable_sets (
                    id, project_id, owner_user_id, slug, name, description, is_builtin, sort_order
                )
                VALUES ($1, NULL, $2, $3, $4, $5, FALSE, $6)
                "#,
            )
            .bind(new_set_id)
            .bind(owner_user_id)
            .bind(&set_spec.slug)
            .bind(set_spec.name.trim())
            .bind(set_spec.description.trim())
            .bind(sort_order)
            .execute(&mut **tx)
            .await?;
            new_set_id
        };
        incoming_set_ids.push((set_id, set_spec));
    }

    // 3. Sync personal bank variables (NEVER store plaintext secrets or ciphertext).
    for (set_id, set_spec) in &incoming_set_ids {
        let existing_vars = sqlx::query_as::<_, ExistingPersonalBankVarRow>(
            r#"
            SELECT id, key, name, value, is_secret, source
            FROM simmock_bank_variables
            WHERE set_id = $1 AND project_id IS NULL
            FOR UPDATE
            "#,
        )
        .bind(*set_id)
        .fetch_all(&mut **tx)
        .await?;
        let mut existing_by_name: HashMap<String, ExistingPersonalBankVarRow> = existing_vars
            .into_iter()
            .map(|row| (row.name.clone(), row))
            .collect();
        let incoming_names: BTreeSet<&str> =
            set_spec.variables.iter().map(|v| v.name.trim()).collect();

        for (existing_name, existing_row) in &existing_by_name {
            if !incoming_names.contains(existing_name.as_str()) {
                sqlx::query(
                    "DELETE FROM simmock_bank_variables WHERE id = $1 AND set_id = $2 AND project_id IS NULL",
                )
                .bind(existing_row.id)
                .bind(*set_id)
                .execute(&mut **tx)
                .await?;
                mutated_set_ids.insert(*set_id);
            }
        }

        for var in &set_spec.variables {
            let name = var.name.trim();
            let source = if var.source.trim().is_empty() {
                "manual".to_string()
            } else {
                var.source.trim().chars().take(24).collect()
            };
            let value = if var.is_secret { None } else { var.value.clone() };
            if let Some(existing_row) = existing_by_name.remove(name) {
                let changed = existing_row.key != var.key
                    || existing_row.value != value
                    || existing_row.is_secret != var.is_secret
                    || existing_row.source != source;
                if changed {
                    sqlx::query(
                        r#"
                        UPDATE simmock_bank_variables
                        SET key = $1,
                            value = $2,
                            secrets_ciphertext = NULL,
                            is_secret = $3,
                            source = $4,
                            updated_at = NOW()
                        WHERE id = $5 AND set_id = $6 AND project_id IS NULL
                        "#,
                    )
                    .bind(&var.key)
                    .bind(&value)
                    .bind(var.is_secret)
                    .bind(&source)
                    .bind(existing_row.id)
                    .bind(*set_id)
                    .execute(&mut **tx)
                    .await?;
                    mutated_set_ids.insert(*set_id);
                }
            } else {
                sqlx::query(
                    r#"
                    INSERT INTO simmock_bank_variables (
                        project_id, set_id, key, name,
                        value, secrets_ciphertext, is_secret, source, description
                    )
                    VALUES (NULL, $1, $2, $3, $4, NULL, $5, $6, '')
                    "#,
                )
                .bind(*set_id)
                .bind(&var.key)
                .bind(name)
                .bind(&value)
                .bind(var.is_secret)
                .bind(&source)
                .execute(&mut **tx)
                .await?;
                mutated_set_ids.insert(*set_id);
            }
        }
    }

    // 4. Sync personal bank operations, strictly binding personal_datasource_id owned by `owner_user_id`.
    for (set_id, set_spec) in &incoming_set_ids {
        let existing_ops = sqlx::query_as::<_, ExistingPersonalBankOpRow>(
            r#"
            SELECT
                id, key, name, op_type, personal_datasource_id, sql_text,
                redis_command, redis_args, http_config, capture_rules,
                timeout_ms, max_rows, is_write
            FROM simmock_bank_operations
            WHERE set_id = $1 AND project_id IS NULL
            FOR UPDATE
            "#,
        )
        .bind(*set_id)
        .fetch_all(&mut **tx)
        .await?;
        let mut existing_by_key: HashMap<String, ExistingPersonalBankOpRow> = existing_ops
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        let incoming_keys: BTreeSet<&str> =
            set_spec.operations.iter().map(|o| o.key.trim()).collect();

        for (op_key, existing_op) in &existing_by_key {
            if !incoming_keys.contains(op_key.as_str()) {
                sqlx::query(
                    "DELETE FROM simmock_bank_operations WHERE id = $1 AND set_id = $2 AND project_id IS NULL",
                )
                .bind(existing_op.id)
                .bind(*set_id)
                .execute(&mut **tx)
                .await?;
                mutated_set_ids.insert(*set_id);
            }
        }

        for op in &set_spec.operations {
            let (op_type_s, personal_ds_id, sql_text, redis_command, redis_args_json, http_config_json) =
                match op.op_type {
                    BankOperationType::HttpCall => {
                        let http_cfg = op.http_config.as_ref().ok_or_else(|| {
                            PersonalSyncTxError::Server(ServerError::validation_failed(
                                format!("http_call 操作 `{}` 缺少 http_config", op.key),
                                format!(
                                    "`http_call` operation `{}` is missing `http_config`",
                                    op.key
                                ),
                            ))
                        })?;
                        let cfg_json = serde_json::to_value(http_cfg)
                            .map_err(|_| ServerError::internal_error())?;
                        validate_http_config(&cfg_json)?;
                        ("http_call", None, None, None, None, Some(cfg_json))
                    }
                    BankOperationType::DbQuery | BankOperationType::RedisCmd => {
                        let ds_id = resolve_owned_personal_datasource_id(
                            tx,
                            owner_user_id,
                            op.datasource_key.trim(),
                        )
                        .await?;
                        let redis_args_json = op
                            .redis_args
                            .as_ref()
                            .map(serde_json::to_value)
                            .transpose()
                            .map_err(|_| ServerError::internal_error())?;
                        let op_t = if op.op_type == BankOperationType::DbQuery {
                            "db_query"
                        } else {
                            "redis_cmd"
                        };
                        (
                            op_t,
                            Some(ds_id),
                            op.sql_text.clone(),
                            op.redis_command.clone(),
                            redis_args_json,
                            None,
                        )
                    }
                };
            let capture_rules_json =
                serde_json::to_value(&op.capture_rules).map_err(|_| ServerError::internal_error())?;
            let timeout_ms = if op.timeout_ms == 0 {
                5000
            } else {
                i32::try_from(op.timeout_ms.min(i32::MAX as u64)).unwrap_or(5000)
            };
            let max_rows = i32::try_from(op.max_rows.unwrap_or(100).max(1).min(i32::MAX as u32))
                .unwrap_or(100);

            if let Some(existing_op) = existing_by_key.remove(&op.key) {
                let changed = existing_op.name != op.name.trim()
                    || existing_op.op_type != op_type_s
                    || existing_op.personal_datasource_id != personal_ds_id
                    || existing_op.sql_text != sql_text
                    || existing_op.redis_command != redis_command
                    || existing_op.redis_args != redis_args_json
                    || existing_op.http_config != http_config_json
                    || existing_op.capture_rules != capture_rules_json
                    || existing_op.timeout_ms != timeout_ms
                    || existing_op.max_rows != max_rows
                    || existing_op.is_write != op.is_write;
                if changed {
                    sqlx::query(
                        r#"
                        UPDATE simmock_bank_operations
                        SET name = $1,
                            op_type = $2,
                            datasource_id = NULL,
                            personal_datasource_id = $3,
                            sql_text = $4,
                            redis_command = $5,
                            redis_args = $6,
                            http_config = $7,
                            capture_rules = $8,
                            timeout_ms = $9,
                            max_rows = $10,
                            is_write = $11,
                            updated_at = NOW()
                        WHERE id = $12 AND set_id = $13 AND project_id IS NULL
                        "#,
                    )
                    .bind(op.name.trim())
                    .bind(op_type_s)
                    .bind(personal_ds_id)
                    .bind(&sql_text)
                    .bind(&redis_command)
                    .bind(&redis_args_json)
                    .bind(&http_config_json)
                    .bind(&capture_rules_json)
                    .bind(timeout_ms)
                    .bind(max_rows)
                    .bind(op.is_write)
                    .bind(existing_op.id)
                    .bind(*set_id)
                    .execute(&mut **tx)
                    .await?;
                    mutated_set_ids.insert(*set_id);
                }
            } else {
                sqlx::query(
                    r#"
                    INSERT INTO simmock_bank_operations (
                        project_id, set_id, key, name, op_type, datasource_id,
                        personal_datasource_id, sql_text, redis_command, redis_args,
                        http_config, capture_rules, timeout_ms, max_rows, is_write, description
                    )
                    VALUES (NULL, $1, $2, $3, $4, NULL, $5, $6, $7, $8, $9, $10, $11, $12, $13, '')
                    "#,
                )
                .bind(*set_id)
                .bind(&op.key)
                .bind(op.name.trim())
                .bind(op_type_s)
                .bind(personal_ds_id)
                .bind(&sql_text)
                .bind(&redis_command)
                .bind(&redis_args_json)
                .bind(&http_config_json)
                .bind(&capture_rules_json)
                .bind(timeout_ms)
                .bind(max_rows)
                .bind(op.is_write)
                .execute(&mut **tx)
                .await?;
                mutated_set_ids.insert(*set_id);
            }
        }
    }

    for mutated_set_id in mutated_set_ids {
        sqlx::query(
            r#"
            UPDATE simmock_bank_variable_sets
            SET updated_at = NOW()
            WHERE id = $1 AND owner_user_id = $2 AND project_id IS NULL
            "#,
        )
        .bind(mutated_set_id)
        .bind(owner_user_id)
        .execute(&mut **tx)
        .await?;
    }

    // 5. Delete omitted non-builtin sets (NEVER delete built-in `global`).
    for (_, omitted_set) in existing_sets_by_slug {
        if omitted_set.is_builtin || omitted_set.slug == "global" {
            continue;
        }
        sqlx::query(
            r#"
            DELETE FROM simmock_bank_variable_sets
            WHERE id = $1 AND owner_user_id = $2 AND project_id IS NULL AND is_builtin = FALSE
            "#,
        )
        .bind(omitted_set.id)
        .bind(owner_user_id)
        .execute(&mut **tx)
        .await?;
    }

    // 6. Delete omitted personal datasources (ops have already been deleted/repointed).
    for (omitted_key, omitted_id) in existing_ds_by_key {
        if !kept_ds_keys.contains(&omitted_key) {
            sqlx::query(
                "DELETE FROM simmock_personal_data_sources WHERE id = $1 AND owner_user_id = $2",
            )
            .bind(omitted_id)
            .bind(owner_user_id)
            .execute(&mut **tx)
            .await?;
        }
    }

    // 7. Sync personal requests (always sanitized so `binary_file_path` is never persisted).
    let existing_reqs: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, request_key FROM simmock_personal_requests WHERE owner_user_id = $1 FOR UPDATE",
    )
    .bind(owner_user_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing_reqs_by_key: HashMap<String, Uuid> =
        existing_reqs.into_iter().map(|(id, k)| (k, id)).collect();
    let incoming_req_keys: BTreeSet<&str> =
        merged.requests.iter().map(|r| r.id.as_str()).collect();
    for (req_key, req_id) in &existing_reqs_by_key {
        if !incoming_req_keys.contains(req_key.as_str()) {
            sqlx::query(
                "DELETE FROM simmock_personal_requests WHERE id = $1 AND owner_user_id = $2",
            )
            .bind(*req_id)
            .bind(owner_user_id)
            .execute(&mut **tx)
            .await?;
        }
    }
    for req in &merged.requests {
        let mut sanitized_req = req.clone();
        sanitized_req.binary_file_path = None;
        let canonical_hash =
            saved_request_canonical_sha256(&sanitized_req).map_err(map_protocol_err)?;
        let payload_json =
            serde_json::to_value(&sanitized_req).map_err(|_| ServerError::internal_error())?;
        let derived_path = derive_request_path(&sanitized_req.url);
        let protocol_s = protocol_str(sanitized_req.protocol);

        if let Some(existing_id) = existing_reqs_by_key.remove(&sanitized_req.id) {
            sqlx::query(
                r#"
                UPDATE simmock_personal_requests
                SET directory_path = $1,
                    protocol = $2,
                    method = $3,
                    path = $4,
                    payload_json = $5,
                    canonical_hash = $6,
                    updated_at = NOW()
                WHERE id = $7 AND owner_user_id = $8
                "#,
            )
            .bind(&sanitized_req.folder_path)
            .bind(protocol_s)
            .bind(&sanitized_req.method)
            .bind(&derived_path)
            .bind(&payload_json)
            .bind(&canonical_hash)
            .bind(existing_id)
            .bind(owner_user_id)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO simmock_personal_requests (
                    owner_user_id, request_key, directory_path, protocol,
                    method, path, payload_json, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                "#,
            )
            .bind(owner_user_id)
            .bind(&sanitized_req.id)
            .bind(&sanitized_req.folder_path)
            .bind(protocol_s)
            .bind(&sanitized_req.method)
            .bind(&derived_path)
            .bind(&payload_json)
            .bind(&canonical_hash)
            .execute(&mut **tx)
            .await?;
        }
    }

    // 8. Sync personal environments (preserving `scope` and placeholder-only secret variables).
    let existing_envs: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, slug FROM simmock_personal_environments WHERE owner_user_id = $1 FOR UPDATE",
    )
    .bind(owner_user_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing_envs_by_slug: HashMap<String, Uuid> =
        existing_envs.into_iter().map(|(id, s)| (s, id)).collect();
    let incoming_env_slugs: BTreeSet<&str> = merged
        .environments
        .iter()
        .map(|e| e.slug.as_str())
        .collect();
    for (env_slug, env_id) in &existing_envs_by_slug {
        if !incoming_env_slugs.contains(env_slug.as_str()) {
            sqlx::query(
                "DELETE FROM simmock_personal_environments WHERE id = $1 AND owner_user_id = $2",
            )
            .bind(*env_id)
            .bind(owner_user_id)
            .execute(&mut **tx)
            .await?;
        }
    }
    for env in &merged.environments {
        let sanitized_vars = validate_and_sanitize_env_variables(env.variables.clone())?;
        let sanitized_env = EnvironmentSpec {
            slug: env.slug.clone(),
            name: env.name.clone(),
            scope: env.scope,
            is_default: env.is_default,
            variables: sanitized_vars.clone(),
        };
        let canonical_hash =
            environment_canonical_sha256(&sanitized_env).map_err(map_protocol_err)?;
        let variables_json =
            serde_json::to_value(&sanitized_vars).map_err(|_| ServerError::internal_error())?;
        let scope_s = env_scope_str(env.scope);

        if let Some(existing_id) = existing_envs_by_slug.remove(&env.slug) {
            sqlx::query(
                r#"
                UPDATE simmock_personal_environments
                SET name = $1,
                    scope = $2,
                    is_default = $3,
                    variables_json = $4,
                    canonical_hash = $5,
                    updated_at = NOW()
                WHERE id = $6 AND owner_user_id = $7
                "#,
            )
            .bind(&env.name)
            .bind(scope_s)
            .bind(env.is_default)
            .bind(&variables_json)
            .bind(&canonical_hash)
            .bind(existing_id)
            .bind(owner_user_id)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO simmock_personal_environments (
                    owner_user_id, slug, name, scope, is_default, variables_json, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                "#,
            )
            .bind(owner_user_id)
            .bind(&env.slug)
            .bind(&env.name)
            .bind(scope_s)
            .bind(env.is_default)
            .bind(&variables_json)
            .bind(&canonical_hash)
            .execute(&mut **tx)
            .await?;
        }
    }

    Ok(())
}

async fn personal_sync_push_tx(
    tx: &mut Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    owner_user_id: Uuid,
    incoming: &PersonalSpaceEnvelope,
    parsed: &ParsedPersonalPushRequest,
) -> Result<PersonalSyncPushOutcome, PersonalSyncTxError> {
    // Serialize concurrent pushes per user via transaction-scoped PostgreSQL advisory lock.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(advisory_lock_key_for_user(owner_user_id))
        .execute(&mut **tx)
        .await?;

    let current_remote = load_personal_space_from_db(tx, owner_user_id).await?;
    let current_hashes = compute_base_hashes(&current_remote)?;
    let current_revision = compute_personal_revision(&current_hashes);

    if let Some(ref expected_rev) = parsed.expected_revision {
        if expected_rev != &current_revision {
            return Err(PersonalSyncTxError::Server(ServerError::new(
                StatusCode::CONFLICT,
                "sync.revision_mismatch",
                format!(
                    "个人空间修订版本不匹配：期望 `{expected_rev}`，当前为 `{current_revision}`，请先拉取最新快照"
                ),
                format!(
                    "Personal space revision mismatch: expected `{expected_rev}`, current `{current_revision}`; pull latest snapshot first"
                ),
            )));
        }
    }

    // Preserve built-in `global` when omitted by the client so omission never deletes or falsely conflicts.
    let mut incoming_for_plan = incoming.clone();
    if !incoming_for_plan.bank.sets.iter().any(|s| s.slug == "global") {
        if let Some(remote_global) = current_remote
            .bank
            .sets
            .iter()
            .find(|s| s.slug == "global")
        {
            incoming_for_plan.bank.sets.insert(0, remote_global.clone());
        }
    }

    let base_hashes = parsed.base_hashes.clone().unwrap_or_default();
    let plan = compute_personal_sync_plan(&base_hashes, &incoming_for_plan, &current_remote)
        .map_err(map_protocol_err)?;

    let Some(mut merged) = merge_personal_spaces(
        &plan,
        &incoming_for_plan,
        &current_remote,
        parsed.conflict_strategy,
        &parsed.resolutions,
    ) else {
        return Ok(PersonalSyncPushOutcome::Conflict(Box::new(plan)));
    };

    sanitize_personal_space_for_sync(&mut merged);
    validate_personal_space_secrets(&merged).map_err(map_protocol_err)?;
    validate_personal_space(&merged, true)?;

    persist_personal_space_tx(tx, owner_user_id, &merged).await?;

    let final_space = load_personal_space_from_db(tx, owner_user_id).await?;
    let full_plan = compute_personal_sync_plan(&BTreeMap::new(), &final_space, &final_space)
        .map_err(map_protocol_err)?;

    let mut current_revision_keys = BTreeSet::new();
    let mut new_base_hashes = BTreeMap::new();
    for item in &full_plan.items {
        let Some(ref hash) = item.local_hash else {
            continue;
        };
        let Some(kind_str) = personal_sync_entity_kind_str(item.kind) else {
            continue;
        };
        new_base_hashes.insert(item.entity_key.clone(), hash.clone());
        current_revision_keys.insert((kind_str.to_string(), item.entity_key.clone()));

        sqlx::query(
            r#"
            INSERT INTO simmock_personal_sync_revisions (
                owner_user_id, entity_kind, entity_key, canonical_hash, revision_no
            )
            VALUES ($1, $2, $3, $4, 1)
            ON CONFLICT (owner_user_id, entity_kind, entity_key) DO UPDATE
                SET revision_no = CASE
                        WHEN simmock_personal_sync_revisions.canonical_hash <> EXCLUDED.canonical_hash
                        THEN simmock_personal_sync_revisions.revision_no + 1
                        ELSE simmock_personal_sync_revisions.revision_no
                    END,
                    canonical_hash = EXCLUDED.canonical_hash,
                    updated_at = NOW()
            "#,
        )
        .bind(owner_user_id)
        .bind(kind_str)
        .bind(&item.entity_key)
        .bind(hash)
        .execute(&mut **tx)
        .await?;
    }

    let existing_revisions: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, entity_kind, entity_key FROM simmock_personal_sync_revisions WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .fetch_all(&mut **tx)
    .await?;
    for (rev_id, rev_kind, rev_key) in existing_revisions {
        if !current_revision_keys.contains(&(rev_kind, rev_key)) {
            sqlx::query(
                "DELETE FROM simmock_personal_sync_revisions WHERE id = $1 AND owner_user_id = $2",
            )
            .bind(rev_id)
            .bind(owner_user_id)
            .execute(&mut **tx)
            .await?;
        }
    }

    let new_revision = compute_personal_revision(&new_base_hashes);

    record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "personal_sync.push", "personal_space")
            .with_project_id(None)
            .with_target_id(owner_user_id.to_string())
            .with_detail(json!({
                "conflict_strategy": parsed.conflict_strategy.as_str(),
                "resolution_count": parsed.resolutions.len(),
                "entity_count": new_base_hashes.len(),
                "request_count": final_space.requests.len(),
                "environment_count": final_space.environments.len(),
                "datasource_count": final_space.bank.datasources.len(),
                "bank_set_count": final_space.bank.sets.len()
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(PersonalSyncPushOutcome::Applied {
        space: final_space,
        base_hashes: new_base_hashes,
        revision: new_revision,
    })
}

/// `GET /api/personal/sync` — loads the authenticated user's isolated personal space (`UserJwt` or `smu_`).
pub async fn personal_sync_pull(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_auth()?;
    let owner_user_id = user.user_id;

    let mut tx = ctx.state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(advisory_lock_key_for_user(owner_user_id))
        .execute(&mut *tx)
        .await?;
    let space = load_personal_space_from_db(&mut tx, owner_user_id).await?;
    tx.commit().await?;

    let base_hashes = compute_base_hashes(&space)?;
    let revision = compute_personal_revision(&base_hashes);

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "space": space,
            "base_hashes": base_hashes,
            "revision": revision
        }),
    ))
}

/// `POST /api/personal/sync/push` — applies three-way validated personal space sync (`UserJwt` or `smu_`).
pub async fn personal_sync_push(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_auth()?;
    let owner_user_id = user.user_id;

    let raw_body: Value = ctx.parse_json()?;
    let parsed = parse_personal_push_body(raw_body)?;

    // Reject plaintext credential fields before typed deserialization so Serde cannot drop them silently.
    validate_personal_json_secrets(&parsed.space_val)?;
    let mut incoming: PersonalSpaceEnvelope =
        serde_json::from_value(parsed.space_val.clone()).map_err(|_| {
            ServerError::validation_failed(
                "个人空间契约反序列化失败，请检查字段类型与格式",
                "Failed to deserialize PersonalSpaceEnvelope payload",
            )
        })?;

    normalize_personal_space(&mut incoming);
    validate_personal_space_secrets(&incoming).map_err(map_protocol_err)?;
    validate_personal_space(&incoming, false)?;

    let mut tx = ctx.state.pool.begin().await?;
    let outcome = personal_sync_push_tx(&mut tx, ctx, &principal, owner_user_id, &incoming, &parsed)
        .await
        .map_err(map_personal_sync_tx_error)?;

    match outcome {
        PersonalSyncPushOutcome::Conflict(plan) => Ok(conflict_response(&plan, &ctx.request_id)),
        PersonalSyncPushOutcome::Applied {
            space,
            base_hashes,
            revision,
        } => {
            tx.commit()
                .await
                .map_err(|err| map_personal_sync_tx_error(PersonalSyncTxError::Sqlx(err)))?;
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": true,
                    "synced": true,
                    "space": space,
                    "base_hashes": base_hashes,
                    "revision": revision
                }),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{is_safe_var_ref_expr, strip_template_placeholders};

    #[test]
    fn strip_template_placeholders_only_strips_safe_var_refs() {
        assert!(is_safe_var_ref_expr("env.API_TOKEN"));
        assert!(is_safe_var_ref_expr("vars.tok"));
        assert!(is_safe_var_ref_expr("vars.auth.key"));
        assert!(is_safe_var_ref_expr("secrets.api_key"));
        assert!(is_safe_var_ref_expr("secrets.prod.key"));
        assert!(is_safe_var_ref_expr("  vars.auth.key  "));

        for unsafe_expr in [
            "'sk_live_REAL_SECRET'",
            "sk_live_REAL_SECRET",
            "env.API_KEY:sk_live_fallback",
            "env.a.b",
            "vars.a.b.c",
            "foo.bar",
            "env.1bad",
            "vars.",
            "env.API_KEY + 'x'",
        ] {
            assert!(
                !is_safe_var_ref_expr(unsafe_expr),
                "expected unsafe expr to be rejected: {unsafe_expr}"
            );
        }

        assert_eq!(strip_template_placeholders("Bearer ${env.API_TOKEN}"), "Bearer ");
        assert_eq!(strip_template_placeholders("${vars.auth.key}"), "");
        assert_eq!(strip_template_placeholders("{{ vars.auth.key }}"), "");
        assert_eq!(strip_template_placeholders("Bearer ${secrets.prod.token}"), "Bearer ");
        assert_eq!(strip_template_placeholders("${${vars.x}"), "${");
        assert_eq!(
            strip_template_placeholders("Bearer {{ 'sk_live_REAL_SECRET' }}"),
            "Bearer {{ 'sk_live_REAL_SECRET' }}"
        );
        assert_eq!(
            strip_template_placeholders("Bearer ${sk_live_REAL_SECRET}"),
            "Bearer ${sk_live_REAL_SECRET}"
        );
        assert_eq!(
            strip_template_placeholders("${env.API_KEY:sk_live_fallback}"),
            "${env.API_KEY:sk_live_fallback}"
        );
        assert_eq!(
            strip_template_placeholders("{{ env.API_KEY:sk_live_fallback }}"),
            "{{ env.API_KEY:sk_live_fallback }}"
        );
    }

    #[test]
    fn strip_template_placeholders_is_linear_on_unclosed_prefixes() {
        let dollar_payload = format!("{}{}", "${".repeat(500_000), "}");
        let start = Instant::now();
        let out = strip_template_placeholders(&dollar_payload);
        let elapsed = start.elapsed();
        assert_eq!(out, dollar_payload);
        assert!(
            elapsed < Duration::from_millis(500),
            "unclosed `${{` scan took too long: {elapsed:?}"
        );

        let brace_payload = format!("{}{}", "{{".repeat(500_000), "}}");
        let start = Instant::now();
        let out = strip_template_placeholders(&brace_payload);
        let elapsed = start.elapsed();
        assert_eq!(out, brace_payload);
        assert!(
            elapsed < Duration::from_millis(500),
            "unclosed `{{{{` scan took too long: {elapsed:?}"
        );
    }
}
