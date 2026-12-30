use std::sync::Arc;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use simmock_matcher::{compile_linear_regex, eval_jsonpath, JsonPathResult};
use simmock_protocol::{BankOperationSpec, BankOperationType};
use sha2::{Digest as _, Sha256};
use sqlx::{Executor, FromRow, PgPool, Postgres};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::bank::{
    authorize_datasource_execution, authorize_datasource_execution_conn, bank_variable_aad,
    datasource_aad, db_type_str, encrypt_bank_secret,
    ensure_project_global_set, execute_http_bank_call, map_core_error, parse_capture_rules,
    scrub_json_with_secret_values, scrub_text_with_secret_values,
    validate_and_normalize_connection_target, validate_bank_key, validate_custom_bank_set_slug,
    validate_db_type, validate_env_scope, validate_http_config, validate_lookup_bank_set_slug,
    validate_port_opt, DataSourceRow, SERVER_MANAGED_SENTINEL,
};
use crate::error::ServerError;
use crate::http_app::{json_response, json_response_with_total};
use crate::routers::{
    deserialize_double_option, is_foreign_key_violation, parse_uuid_param,
    unique_violation_constraint, validate_max_chars, RequestContext,
};

#[derive(Debug, Clone, FromRow)]
struct DataSourceListRow {
    id: Uuid,
    project_id: Uuid,
    key: String,
    name: String,
    scope: String,
    managed_by_server: bool,
    db_type: String,
    host: String,
    port: Option<i32>,
    database_name: String,
    username: String,
    secrets_ciphertext: Option<String>,
    description: String,
    preset_id: Option<Uuid>,
    is_enabled: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    preset_secrets_ciphertext: Option<String>,
}

/// Redacted Data Bank datasource DTO (never leaks credentials or internal preset topology).
#[derive(Debug, Clone, Serialize)]
pub struct DataSourceDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub key: String,
    pub name: String,
    pub scope: String,
    pub managed_by_server: bool,
    pub db_type: String,
    pub host: String,
    pub port: Option<i32>,
    pub database_name: String,
    pub username: String,
    pub has_secret: bool,
    pub description: String,
    pub preset_id: Option<Uuid>,
    pub is_enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<DataSourceListRow> for DataSourceDto {
    fn from(row: DataSourceListRow) -> Self {
        let is_preset = row.managed_by_server || row.preset_id.is_some();
        if is_preset {
            let has_secret = row
                .preset_secrets_ciphertext
                .as_deref()
                .is_some_and(|s| !s.is_empty());
            Self {
                id: row.id,
                project_id: row.project_id,
                key: row.key,
                name: row.name,
                scope: row.scope,
                managed_by_server: row.managed_by_server,
                db_type: row.db_type,
                host: SERVER_MANAGED_SENTINEL.to_string(),
                port: None,
                database_name: SERVER_MANAGED_SENTINEL.to_string(),
                username: String::new(),
                has_secret,
                description: row.description,
                preset_id: row.preset_id,
                is_enabled: row.is_enabled,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
        } else {
            let has_secret = row
                .secrets_ciphertext
                .as_deref()
                .is_some_and(|s| !s.is_empty());
            Self {
                id: row.id,
                project_id: row.project_id,
                key: row.key,
                name: row.name,
                scope: row.scope,
                managed_by_server: false,
                db_type: row.db_type,
                host: row.host,
                port: row.port,
                database_name: row.database_name,
                username: row.username,
                has_secret,
                description: row.description,
                preset_id: None,
                is_enabled: row.is_enabled,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct CreateDataSourceRequest {
    key: String,
    name: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    managed_by_server: Option<bool>,
    #[serde(default)]
    preset_id: Option<Uuid>,
    db_type: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<i32>,
    #[serde(default)]
    database_name: Option<String>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default, alias = "secret")]
    password: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    is_enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PatchDataSourceRequest {
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    managed_by_server: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    preset_id: Option<Option<Uuid>>,
    #[serde(default)]
    db_type: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    port: Option<Option<i32>>,
    #[serde(default)]
    database_name: Option<String>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default, alias = "secret", deserialize_with = "deserialize_double_option")]
    password: Option<Option<String>>,
    #[serde(default)]
    clear_secret: Option<bool>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    is_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct DatasourceUserGrantItem {
    id: Uuid,
    preset_id: Uuid,
    project_id: Uuid,
    user_id: Uuid,
    username: String,
    display_name: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct AddUserGrantRequest {
    #[serde(default)]
    user_id: Option<Uuid>,
    #[serde(default)]
    username: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct BankVariableSetDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub is_builtin: bool,
    pub sort_order: i32,
    pub variable_count: i64,
    pub operation_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateBankSetRequest {
    slug: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct PatchBankSetRequest {
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    sort_order: Option<i32>,
}

#[derive(Debug, Clone, FromRow)]
struct BankVariableRow {
    id: Uuid,
    project_id: Uuid,
    set_id: Uuid,
    set_slug: String,
    key: String,
    name: String,
    value: Option<String>,
    secrets_ciphertext: Option<String>,
    is_secret: bool,
    source: String,
    description: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// Redacted Data Bank variable DTO (secret variables always emit `value: None`).
#[derive(Debug, Clone, Serialize)]
pub struct BankVariableDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub set_id: Uuid,
    pub set_slug: String,
    pub key: String,
    pub name: String,
    pub value: Option<String>,
    pub is_secret: bool,
    pub has_secret: bool,
    pub source: String,
    pub description: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<BankVariableRow> for BankVariableDto {
    fn from(row: BankVariableRow) -> Self {
        if row.is_secret {
            let has_secret = row
                .secrets_ciphertext
                .as_deref()
                .is_some_and(|s| !s.is_empty());
            Self {
                id: row.id,
                project_id: row.project_id,
                set_id: row.set_id,
                set_slug: row.set_slug,
                key: row.key,
                name: row.name,
                value: None,
                is_secret: true,
                has_secret,
                source: row.source,
                description: row.description,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
        } else {
            Self {
                id: row.id,
                project_id: row.project_id,
                set_id: row.set_id,
                set_slug: row.set_slug,
                key: row.key,
                name: row.name,
                value: row.value,
                is_secret: false,
                has_secret: false,
                source: row.source,
                description: row.description,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct CreateBankVariableRequest {
    #[serde(default)]
    key: Option<String>,
    name: String,
    #[serde(default)]
    set_id: Option<Uuid>,
    #[serde(default)]
    set_slug: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    api_id: Option<Uuid>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    is_secret: Option<bool>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

const MAX_BATCH_BANK_VARS: usize = 100;
const MAX_BANK_VAR_VALUE_BYTES: usize = 65_535;

#[derive(Debug, Deserialize)]
struct BatchCreateBankVariablesRequest {
    #[serde(default)]
    set_id: Option<Uuid>,
    #[serde(default)]
    set_slug: Option<String>,
    items: Vec<CreateBankVariableRequest>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct BatchBankVarIssue {
    index: usize,
    name: String,
    field: &'static str,
    code: &'static str,
    message_zh: String,
    message_en: String,
}

#[derive(Debug)]
struct PreparedBatchBankVar {
    index: usize,
    key: String,
    name: String,
    set_id: Option<Uuid>,
    set_slug: Option<String>,
    raw_value: Option<String>,
    is_secret: bool,
    source: String,
    description: String,
}

fn reject_legacy_var_scope(
    scope: Option<&str>,
    api_id: Option<Uuid>,
) -> Result<(), ServerError> {
    if api_id.is_some() {
        return Err(ServerError::validation_failed(
            "变量不再支持绑定 api_id，请改用变量集 set_id / set_slug",
            "Bank variables no longer support `api_id`; use variable set `set_id` / `set_slug`",
        ));
    }
    if let Some(raw) = scope.map(str::trim).filter(|s| !s.is_empty()) {
        if !raw.eq_ignore_ascii_case("global") {
            return Err(ServerError::validation_failed(
                format!("变量作用域 scope `{raw}` 已废弃，请改用变量集 set_id / set_slug"),
                format!("Legacy variable scope `{raw}` is no longer supported; use `set_id` / `set_slug`"),
            ));
        }
    }
    Ok(())
}

fn prepare_batch_bank_variables(
    default_set_id: Option<Uuid>,
    default_set_slug: Option<String>,
    items: Vec<CreateBankVariableRequest>,
) -> Result<Vec<PreparedBatchBankVar>, (StatusCode, Value)> {
    if items.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            json!({
                "error": {
                    "code": "validation.failed",
                    "message": "批量新增变量列表不能为空",
                    "message_en": "Batch bank variable list must not be empty"
                },
                "errors": []
            }),
        ));
    }
    if items.len() > MAX_BATCH_BANK_VARS {
        return Err((
            StatusCode::BAD_REQUEST,
            json!({
                "error": {
                    "code": "validation.failed",
                    "message": format!("单次批量新增最多支持 {MAX_BATCH_BANK_VARS} 条变量"),
                    "message_en": format!("Batch create supports at most {MAX_BATCH_BANK_VARS} variables per request")
                },
                "errors": []
            }),
        ));
    }

    let mut prepared = Vec::with_capacity(items.len());
    let mut issues: Vec<BatchBankVarIssue> = Vec::new();
    let mut seen: std::collections::HashSet<(Option<Uuid>, Option<String>, String)> =
        std::collections::HashSet::new();

    for (index, item) in items.into_iter().enumerate() {
        let trimmed_name = item.name.trim().to_string();
        let name = match validate_nonempty_name(
            &trimmed_name,
            120,
            "变量名称 name",
            "Bank variable `name`",
        ) {
            Ok(n) => n,
            Err(err) => {
                issues.push(BatchBankVarIssue {
                    index,
                    name: trimmed_name,
                    field: "name",
                    code: "validation.failed",
                    message_zh: err.message_zh,
                    message_en: err.message_en,
                });
                continue;
            }
        };

        let key = match item.key {
            Some(ref raw) => validate_bank_key(raw, "变量 key", "Bank variable `key`"),
            None => validate_bank_key(&name, "变量 key", "Bank variable `key`"),
        };
        let key = match key {
            Ok(k) => k,
            Err(err) => {
                issues.push(BatchBankVarIssue {
                    index,
                    name,
                    field: "name",
                    code: "validation.failed",
                    message_zh: err.message_zh,
                    message_en: err.message_en,
                });
                continue;
            }
        };

        if let Err(err) = reject_legacy_var_scope(item.scope.as_deref(), item.api_id) {
            issues.push(BatchBankVarIssue {
                index,
                name,
                field: if item.api_id.is_some() { "api_id" } else { "scope" },
                code: "validation.failed",
                message_zh: err.message_zh,
                message_en: err.message_en,
            });
            continue;
        }

        let item_set_id = item.set_id.or(default_set_id);
        let item_set_slug = match item
            .set_slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| default_set_slug.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        {
            Some(raw) => match validate_lookup_bank_set_slug(raw) {
                Ok(s) => Some(s),
                Err(err) => {
                    issues.push(BatchBankVarIssue {
                        index,
                        name,
                        field: "set_slug",
                        code: "validation.failed",
                        message_zh: err.message_zh,
                        message_en: err.message_en,
                    });
                    continue;
                }
            },
            None => None,
        };

        if let Some(ref val) = item.value {
            let byte_len = val.len();
            if byte_len > MAX_BANK_VAR_VALUE_BYTES {
                let char_len = val.chars().count();
                issues.push(BatchBankVarIssue {
                    index,
                    name: name.clone(),
                    field: "value",
                    code: "validation.failed",
                    message_zh: format!(
                        "变量「{name}」的值超长：值有 {char_len} 个字符、{byte_len} 字节，超过单值上限 {MAX_BANK_VAR_VALUE_BYTES} 字节"
                    ),
                    message_en: format!(
                        "Value for variable `{name}` exceeds {MAX_BANK_VAR_VALUE_BYTES} UTF-8 bytes ({char_len} chars, {byte_len} bytes)"
                    ),
                });
                continue;
            }
        }

        let source = item
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("manual")
            .to_string();
        if let Err(err) =
            validate_max_chars(&source, 24, "变量来源 source", "Bank variable `source`")
        {
            issues.push(BatchBankVarIssue {
                index,
                name,
                field: "source",
                code: "validation.failed",
                message_zh: err.message_zh,
                message_en: err.message_en,
            });
            continue;
        }

        let description = item.description.unwrap_or_default().trim().to_string();
        if let Err(err) = validate_max_chars(
            &description,
            500,
            "变量描述 description",
            "Bank variable `description`",
        ) {
            issues.push(BatchBankVarIssue {
                index,
                name,
                field: "description",
                code: "validation.failed",
                message_zh: err.message_zh,
                message_en: err.message_en,
            });
            continue;
        }

        let dedup_key = (
            item_set_id,
            item_set_slug.clone().or_else(|| if item_set_id.is_none() { Some("global".to_string()) } else { None }),
            name.clone(),
        );
        if !seen.insert(dedup_key) {
            issues.push(BatchBankVarIssue {
                index,
                name: name.clone(),
                field: "name",
                code: "conflict",
                message_zh: format!("批次内存在重复变量名「{name}」"),
                message_en: format!("Duplicate variable name `{name}` within this batch"),
            });
            continue;
        }

        prepared.push(PreparedBatchBankVar {
            index,
            key,
            name,
            set_id: item_set_id,
            set_slug: item_set_slug,
            raw_value: item.value,
            is_secret: item.is_secret.unwrap_or(false),
            source,
            description,
        });
    }

    if !issues.is_empty() {
        let has_conflict = issues.iter().any(|i| i.code == "conflict");
        let status = if has_conflict && issues.iter().all(|i| i.code == "conflict") {
            StatusCode::CONFLICT
        } else {
            StatusCode::BAD_REQUEST
        };
        return Err((
            status,
            json!({
                "error": {
                    "code": if status == StatusCode::CONFLICT { "conflict" } else { "validation.failed" },
                    "message": format!("有 {} 行变量校验未通过，请修正后重试", issues.len()),
                    "message_en": format!("{} variable row(s) failed validation; please fix and retry", issues.len())
                },
                "errors": issues
            }),
        ));
    }

    Ok(prepared)
}

#[derive(Debug, Deserialize)]
struct PatchBankVariableRequest {
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    set_id: Option<Uuid>,
    #[serde(default)]
    set_slug: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    api_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    value: Option<Option<String>>,
    #[serde(default)]
    is_secret: Option<bool>,
    #[serde(default)]
    clear_secret: Option<bool>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct BankOperationDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub set_id: Uuid,
    pub set_slug: String,
    pub key: String,
    pub name: String,
    pub op_type: String,
    pub datasource_id: Option<Uuid>,
    pub sql_text: Option<String>,
    pub redis_command: Option<String>,
    pub redis_args: Option<Value>,
    pub http_config: Option<Value>,
    pub capture_rules: Value,
    pub timeout_ms: i32,
    pub max_rows: i32,
    pub is_write: bool,
    pub description: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateBankOperationRequest {
    #[serde(default)]
    set_id: Option<Uuid>,
    #[serde(default)]
    set_slug: Option<String>,
    key: String,
    name: String,
    op_type: String,
    #[serde(default)]
    datasource_id: Option<Uuid>,
    #[serde(default)]
    datasource_key: Option<String>,
    #[serde(default)]
    sql_text: Option<String>,
    #[serde(default)]
    redis_command: Option<String>,
    #[serde(default)]
    redis_args: Option<Vec<String>>,
    #[serde(default)]
    http_config: Option<Value>,
    #[serde(default)]
    capture_rules: Option<Value>,
    #[serde(default)]
    timeout_ms: Option<i32>,
    #[serde(default)]
    max_rows: Option<i32>,
    #[serde(default)]
    is_write: Option<bool>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PatchBankOperationRequest {
    #[serde(default)]
    set_id: Option<Uuid>,
    #[serde(default)]
    set_slug: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    op_type: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    datasource_id: Option<Option<Uuid>>,
    #[serde(default)]
    datasource_key: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    sql_text: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    redis_command: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    redis_args: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    http_config: Option<Option<Value>>,
    #[serde(default)]
    capture_rules: Option<Value>,
    #[serde(default)]
    timeout_ms: Option<i32>,
    #[serde(default)]
    max_rows: Option<i32>,
    #[serde(default)]
    is_write: Option<bool>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ExecuteBankOperationRequest {
    #[serde(default)]
    variables: Option<Map<String, Value>>,
    #[serde(default)]
    params: Option<Vec<Value>>,
    /// Persist captured variables back into their target variable sets (explicitly true on writeback).
    #[serde(default)]
    write_project_vars: bool,
    /// Only write this single captured variable name when provided.
    #[serde(default)]
    target_var: Option<String>,
    /// Optional target variable set slug override (defaults to rule's `target_set_slug` or operation's set).
    #[serde(default)]
    target_set_slug: Option<String>,
    /// Single-use confirmation token returned by the first write-preview hop.
    #[serde(default)]
    confirm_token: Option<String>,
}

/// 单个写回值的落库上限（按 UTF-8 字节；与前端/旧 Python 后端同口径）。
const MAX_CAPTURE_VALUE_BYTES: usize = 65_535;
/// 自动写回变量的来源值（前端 varSource 受控枚举的中文原值）。
const AUTO_WRITE_SOURCE: &str = "自动写入";

#[derive(Debug, Clone)]
struct RawCaptureRule {
    var: String,
    path: String,
    regex: Option<String>,
    /// Target variable set slug (`None` defaults to owning operation's set slug).
    target_set_slug: Option<String>,
}

/// Parses capture rules JSON for writeback evaluation (supports JSONPath, regex-only, and `target_set_slug`).
fn parse_raw_capture_rules(raw: &Value) -> Vec<RawCaptureRule> {
    let Some(arr) = raw.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let var = obj
            .get("var")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if var.is_empty() {
            continue;
        }
        let path = obj
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let regex = obj
            .get("regex")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if path.is_empty() && regex.is_none() {
            continue;
        }
        let target_set_slug = obj
            .get("target_set_slug")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push(RawCaptureRule {
            var: var.to_string(),
            path,
            regex,
            target_set_slug,
        });
    }
    out
}

fn value_to_regex_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn regex_match_value(re: &regex::Regex, text: &str) -> Option<Value> {
    re.captures(text).and_then(|caps| {
        caps.get(1)
            .or_else(|| caps.get(0))
            .map(|m| Value::String(m.as_str().to_string()))
    })
}

/// 路径 + 正则模式：对 JSONPath 的每个命中值做一次 search（一个值内多处只取第一个）；
/// 只在路径本身返回数组时聚合出多值。
fn regex_extract_values(re: &regex::Regex, value: &Value) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::Array(items) => {
            let vals: Vec<Value> = items
                .iter()
                .filter_map(|item| regex_match_value(re, &value_to_regex_text(item)))
                .collect();
            match vals.len() {
                0 => None,
                1 => vals.into_iter().next(),
                _ => Some(Value::Array(vals)),
            }
        }
        other => regex_match_value(re, &value_to_regex_text(other)),
    }
}

fn evaluate_capture_rule(
    rule: &RawCaptureRule,
    result_json: &Value,
) -> Result<Option<Value>, ServerError> {
    let re = match rule.regex.as_deref() {
        Some(pattern) => Some(compile_linear_regex(pattern).map_err(|err| map_core_error(err, None))?),
        None => None,
    };
    if !rule.path.is_empty() {
        let value = match eval_jsonpath(result_json, &rule.path).map_err(|err| map_core_error(err, None))? {
            JsonPathResult::Present(v) => v.into_owned(),
            JsonPathResult::Absent => return Ok(None),
        };
        if let Some(re) = re.as_ref() {
            return Ok(regex_extract_values(re, &value));
        }
        return Ok(Some(value));
    }
    // 只填正则：跑在整段结果文本上，取全部匹配（0/1/多 → 不写/单值/数组），并限制最大匹配数与体积。
    let Some(re) = re else {
        return Ok(None);
    };
    const MAX_REGEX_CAPTURE_MATCHES: usize = 256;
    let text = serde_json::to_string(result_json).unwrap_or_default();
    let mut vals: Vec<Value> = Vec::new();
    let mut approx_bytes: usize = 0;
    for caps in re.captures_iter(&text) {
        if vals.len() >= MAX_REGEX_CAPTURE_MATCHES {
            break;
        }
        let Some(m) = caps.get(1).or_else(|| caps.get(0)) else {
            continue;
        };
        let s = m.as_str();
        approx_bytes = approx_bytes.saturating_add(s.len()).saturating_add(4);
        vals.push(Value::String(s.to_string()));
        if approx_bytes > MAX_CAPTURE_VALUE_BYTES + 1024 {
            break;
        }
    }
    Ok(match vals.len() {
        0 => None,
        1 => vals.into_iter().next(),
        _ => Some(Value::Array(vals)),
    })
}

fn serialize_capture_value(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "true".to_string() } else { "false".to_string() }),
        other => Some(other.to_string()),
    }
}

fn auto_write_var_key(name: &str) -> String {
    let mut key: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if key.is_empty() {
        key = "var".to_string();
    }
    if key != name {
        let mut hasher = Sha256::new();
        hasher.update(name.as_bytes());
        let digest = hex::encode(hasher.finalize());
        let suffix = &digest[..8];
        if key.len() > 119 {
            key.truncate(119);
        }
        key.push('_');
        key.push_str(suffix);
    } else if key.len() > 128 {
        key.truncate(128);
    }
    key
}

/// Persists selected captured variables into their target variable sets (skipping secret and oversized values).
async fn write_captured_vars_to_bank(
    pool: &PgPool,
    project_id: Uuid,
    writes: &[(String, String, String)],
) -> Result<(Map<String, Value>, Vec<Value>), ServerError> {
    let mut written = Map::new();
    let mut skipped: Vec<Value> = Vec::new();
    if writes.is_empty() {
        return Ok((written, skipped));
    }
    let mut tx = pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project_id).await?;
    let mut set_cache: std::collections::HashMap<String, Uuid> = std::collections::HashMap::new();
    for (name, value, target_set_slug) in writes {
        let bytes = value.len();
        if bytes > MAX_CAPTURE_VALUE_BYTES {
            skipped.push(json!({
                "name": name,
                "set_slug": target_set_slug,
                "reason": format!("变量「{name}」因值过大未写回：值 {bytes} 字节，超过单值上限 {MAX_CAPTURE_VALUE_BYTES} 字节")
            }));
            continue;
        }
        let set_id = if let Some(cached) = set_cache.get(target_set_slug) {
            *cached
        } else {
            let sid: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_bank_variable_sets WHERE project_id = $1 AND owner_user_id IS NULL AND slug = $2 FOR SHARE",
            )
            .bind(project_id)
            .bind(target_set_slug)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(sid) = sid else {
                skipped.push(json!({
                    "name": name,
                    "set_slug": target_set_slug,
                    "reason": format!("目标变量集「{target_set_slug}」不存在，未写回")
                }));
                continue;
            };
            set_cache.insert(target_set_slug.clone(), sid);
            sid
        };
        let existing: Option<(Uuid, bool)> = sqlx::query_as(
            "SELECT id, is_secret FROM simmock_bank_variables WHERE set_id = $1 AND name = $2 LIMIT 1",
        )
        .bind(set_id)
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?;
        match existing {
            Some((_, true)) => {
                skipped.push(json!({
                    "name": name,
                    "set_slug": target_set_slug,
                    "reason": format!("变量「{name}」是密钥变量，未覆盖同名的密钥值")
                }));
                continue;
            }
            Some((id, false)) => {
                sqlx::query(
                    "UPDATE simmock_bank_variables SET value = $1, source = $2, updated_at = NOW() WHERE id = $3 AND project_id = $4",
                )
                .bind(value)
                .bind(AUTO_WRITE_SOURCE)
                .bind(id)
                .bind(project_id)
                .execute(&mut *tx)
                .await?;
            }
            None => {
                let var_id = Uuid::new_v4();
                sqlx::query(
                    "INSERT INTO simmock_bank_variables (id, project_id, set_id, key, name, value, secrets_ciphertext, is_secret, source, description) VALUES ($1, $2, $3, $4, $5, $6, NULL, FALSE, $7, '')",
                )
                .bind(var_id)
                .bind(project_id)
                .bind(set_id)
                .bind(auto_write_var_key(name))
                .bind(name)
                .bind(value)
                .bind(AUTO_WRITE_SOURCE)
                .execute(&mut *tx)
                .await?;
            }
        }
        written.insert(name.clone(), Value::String(value.clone()));
    }
    tx.commit().await?;
    Ok((written, skipped))
}

fn preset_datasource_readonly_error() -> ServerError {
    ServerError::new(
        StatusCode::FORBIDDEN,
        "server.preset_datasource_readonly",
        "系统预设数据源禁止在项目内修改或删除",
        "Server-managed preset datasources cannot be modified or deleted inside projects",
    )
}

fn validate_nonempty_name(raw: &str, max: usize, zh: &str, en: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            format!("{zh}不能为空"),
            format!("{en} must not be empty"),
        ));
    }
    validate_max_chars(trimmed, max, zh, en)?;
    Ok(trimmed.to_string())
}

fn env_scope_str(scope: simmock_protocol::EnvironmentScope) -> &'static str {
    match scope {
        simmock_protocol::EnvironmentScope::Local => "local",
        simmock_protocol::EnvironmentScope::Server => "server",
    }
}

async fn load_datasource_list_row(
    pool: &PgPool,
    project_id: Uuid,
    ds_id: Uuid,
) -> Result<DataSourceListRow, ServerError> {
    sqlx::query_as::<_, DataSourceListRow>(
        r#"
        SELECT
            d.id, d.project_id, d.key, d.name, d.scope, d.managed_by_server,
            d.db_type, d.host, d.port, d.database_name, d.username,
            d.secrets_ciphertext, d.description, d.preset_id, d.is_enabled,
            d.created_at, d.updated_at,
            p.secrets_ciphertext AS preset_secrets_ciphertext
        FROM simmock_data_sources d
        LEFT JOIN simmock_datasource_presets p ON p.id = d.preset_id
        WHERE d.id = $1 AND d.project_id = $2
        "#,
    )
    .bind(ds_id)
    .bind(project_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ServerError::not_found("数据源不存在", "Datasource not found"))
}

// ============================================================================
// Project Data Sources
// ============================================================================

/// `GET /api/projects/{project_ref}/datasources` — `Viewer+`.
pub async fn list_datasources(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let (limit, offset) = ctx.limit_offset(1000, 1000)?;
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_data_sources WHERE project_id = $1",
    )
    .bind(project.id)
    .fetch_one(&ctx.state.pool)
    .await?;

    let rows = sqlx::query_as::<_, DataSourceListRow>(
        r#"
        SELECT
            d.id, d.project_id, d.key, d.name, d.scope, d.managed_by_server,
            d.db_type, d.host, d.port, d.database_name, d.username,
            d.secrets_ciphertext, d.description, d.preset_id, d.is_enabled,
            d.created_at, d.updated_at,
            p.secrets_ciphertext AS preset_secrets_ciphertext
        FROM simmock_data_sources d
        LEFT JOIN simmock_datasource_presets p ON p.id = d.preset_id
        WHERE d.project_id = $1
        ORDER BY d.managed_by_server DESC, d.created_at ASC, d.key ASC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(project.id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&ctx.state.pool)
    .await?;

    let items: Vec<DataSourceDto> = rows.into_iter().map(DataSourceDto::from).collect();
    Ok(json_response_with_total(
        StatusCode::OK,
        &json!({ "items": items }),
        total,
    ))
}

/// `POST /api/projects/{project_ref}/datasources` — `Member+`.
pub async fn create_datasource(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateDataSourceRequest = ctx.parse_json()?;
    if body.managed_by_server == Some(true) || body.preset_id.is_some() {
        return Err(ServerError::forbidden(
            "禁止在项目内直接创建系统托管数据源",
            "Cannot manually create a server-managed datasource inside a project",
        ));
    }

    let key = validate_bank_key(&body.key, "数据源 key", "Datasource `key`")?;
    let name = validate_nonempty_name(&body.name, 120, "数据源名称", "Datasource `name`")?;
    let scope = validate_env_scope(body.scope.as_deref().unwrap_or("server"))?;
    let db_type = validate_db_type(&body.db_type)?;
    let port = validate_port_opt(body.port, db_type)?;

    let raw_host = body.host.as_deref().unwrap_or("");
    let raw_db = body.database_name.as_deref().unwrap_or("");
    let (host, database_name) =
        validate_and_normalize_connection_target(db_type, raw_host, raw_db)?;

    let username = body.username.unwrap_or_default().trim().to_string();
    validate_max_chars(&username, 120, "用户名 username", "Datasource `username`")?;

    let description = body.description.unwrap_or_default().trim().to_string();
    validate_max_chars(
        &description,
        500,
        "数据源描述 description",
        "Datasource `description`",
    )?;
    let is_enabled = body.is_enabled.unwrap_or(true);

    let ds_id = Uuid::new_v4();
    let secrets_ciphertext = match body.password {
        Some(ref pw) if !pw.is_empty() => Some(encrypt_bank_secret(
            &ctx.state.config.master_key,
            &datasource_aad(project.id, ds_id),
            pw,
        )?),
        _ => None,
    };

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    let insert_res = sqlx::query(
        r#"
        INSERT INTO simmock_data_sources (
            id, project_id, key, name, scope, managed_by_server,
            db_type, host, port, database_name, username,
            secrets_ciphertext, description, preset_id, is_enabled
        )
        VALUES ($1, $2, $3, $4, $5, FALSE, $6, $7, $8, $9, $10, $11, $12, NULL, $13)
        "#,
    )
    .bind(ds_id)
    .bind(project.id)
    .bind(&key)
    .bind(&name)
    .bind(env_scope_str(scope))
    .bind(db_type_str(db_type))
    .bind(&host)
    .bind(port)
    .bind(&database_name)
    .bind(&username)
    .bind(&secrets_ciphertext)
    .bind(&description)
    .bind(is_enabled)
    .execute(&mut *tx)
    .await;

    if let Err(err) = insert_res {
        if unique_violation_constraint(&err).is_some() {
            return Err(ServerError::conflict(
                "项目内已存在相同 key 的数据源",
                "Datasource key already exists in this project",
            ));
        }
        if is_foreign_key_violation(&err) {
            return Err(ServerError::not_found("项目不存在", "Project not found"));
        }
        return Err(ServerError::from(err));
    }

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "data_source.create", "data_source")
            .with_project_id(Some(project.id))
            .with_target_id(ds_id.to_string())
            .with_detail(json!({
                "key": key,
                "name": name,
                "scope": env_scope_str(scope),
                "db_type": db_type_str(db_type),
                "is_enabled": is_enabled
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let row = load_datasource_list_row(&ctx.state.pool, project.id, ds_id).await?;
    let dto = DataSourceDto::from(row);
    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "datasource": dto }),
    ))
}

/// `GET /api/projects/{project_ref}/datasources/{ds_id}` — `Viewer+`.
pub async fn get_datasource(
    ctx: &RequestContext,
    project_ref: &str,
    raw_ds_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;
    let ds_id = parse_uuid_param(raw_ds_id, "数据源 ID", "ds_id")?;

    let row = load_datasource_list_row(&ctx.state.pool, project.id, ds_id).await?;
    let dto = DataSourceDto::from(row);
    Ok(json_response(StatusCode::OK, &json!({ "datasource": dto })))
}

/// `PATCH /api/projects/{project_ref}/datasources/{ds_id}` — `Member+`.
pub async fn patch_datasource(
    ctx: &RequestContext,
    project_ref: &str,
    raw_ds_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let ds_id = parse_uuid_param(raw_ds_id, "数据源 ID", "ds_id")?;

    let body: PatchDataSourceRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    let existing = sqlx::query_as::<_, DataSourceRow>(
        r#"
        SELECT
            id, project_id, key, name, scope, managed_by_server,
            db_type, host, port, database_name, username,
            secrets_ciphertext, description, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(ds_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("数据源不存在", "Datasource not found"))?;

    if existing.managed_by_server || existing.preset_id.is_some() {
        return Err(preset_datasource_readonly_error());
    }
    if body.managed_by_server == Some(true) || matches!(body.preset_id, Some(Some(_))) {
        return Err(ServerError::forbidden(
            "禁止将项目数据源修改为系统托管预设",
            "Cannot convert a project datasource to a server-managed preset",
        ));
    }

    let key = match body.key {
        Some(ref k) => validate_bank_key(k, "数据源 key", "Datasource `key`")?,
        None => existing.key.clone(),
    };
    let name = match body.name {
        Some(ref n) => validate_nonempty_name(n, 120, "数据源名称", "Datasource `name`")?,
        None => existing.name.clone(),
    };
    let scope = match body.scope {
        Some(ref s) => validate_env_scope(s)?,
        None => validate_env_scope(&existing.scope)?,
    };
    let db_type = match body.db_type {
        Some(ref dt) => validate_db_type(dt)?,
        None => validate_db_type(&existing.db_type)?,
    };
    let raw_port = match body.port {
        Some(p) => p,
        None => existing.port,
    };
    let port = validate_port_opt(raw_port, db_type)?;

    let raw_host = body.host.unwrap_or_else(|| existing.host.clone());
    let raw_db = body
        .database_name
        .unwrap_or_else(|| existing.database_name.clone());
    let (host, database_name) =
        validate_and_normalize_connection_target(db_type, &raw_host, &raw_db)?;

    let username = match body.username {
        Some(u) => {
            let trimmed = u.trim().to_string();
            validate_max_chars(&trimmed, 120, "用户名 username", "Datasource `username`")?;
            trimmed
        }
        None => existing.username.clone(),
    };
    let description = match body.description {
        Some(d) => {
            let trimmed = d.trim().to_string();
            validate_max_chars(
                &trimmed,
                500,
                "数据源描述 description",
                "Datasource `description`",
            )?;
            trimmed
        }
        None => existing.description.clone(),
    };
    let is_enabled = body.is_enabled.unwrap_or(existing.is_enabled);

    let secrets_ciphertext = if body.clear_secret == Some(true) {
        None
    } else {
        match body.password {
            Some(None) => None,
            Some(Some(ref pw)) if pw.is_empty() => None,
            Some(Some(ref pw)) => Some(encrypt_bank_secret(
                &ctx.state.config.master_key,
                &datasource_aad(project.id, ds_id),
                pw,
            )?),
            None => existing.secrets_ciphertext.clone(),
        }
    };

    let update_res = sqlx::query(
        r#"
        UPDATE simmock_data_sources
        SET
            key = $1,
            name = $2,
            scope = $3,
            db_type = $4,
            host = $5,
            port = $6,
            database_name = $7,
            username = $8,
            secrets_ciphertext = $9,
            description = $10,
            is_enabled = $11,
            updated_at = NOW()
        WHERE id = $12 AND project_id = $13
        "#,
    )
    .bind(&key)
    .bind(&name)
    .bind(env_scope_str(scope))
    .bind(db_type_str(db_type))
    .bind(&host)
    .bind(port)
    .bind(&database_name)
    .bind(&username)
    .bind(&secrets_ciphertext)
    .bind(&description)
    .bind(is_enabled)
    .bind(ds_id)
    .bind(project.id)
    .execute(&mut *tx)
    .await;

    if let Err(err) = update_res {
        if unique_violation_constraint(&err).is_some() {
            return Err(ServerError::conflict(
                "项目内已存在相同 key 的数据源",
                "Datasource key already exists in this project",
            ));
        }
        return Err(ServerError::from(err));
    }

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "data_source.update", "data_source")
            .with_project_id(Some(project.id))
            .with_target_id(ds_id.to_string())
            .with_detail(json!({
                "key": key,
                "name": name,
                "scope": env_scope_str(scope),
                "db_type": db_type_str(db_type),
                "is_enabled": is_enabled
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let row = load_datasource_list_row(&ctx.state.pool, project.id, ds_id).await?;
    let dto = DataSourceDto::from(row);
    Ok(json_response(StatusCode::OK, &json!({ "datasource": dto })))
}

/// `DELETE /api/projects/{project_ref}/datasources/{ds_id}` — `Member+`.
pub async fn delete_datasource(
    ctx: &RequestContext,
    project_ref: &str,
    raw_ds_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let ds_id = parse_uuid_param(raw_ds_id, "数据源 ID", "ds_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    // Acquire `simmock_projects` FOR UPDATE before `simmock_data_sources` FOR UPDATE to match
    // `delete_project` (`simmock_projects` -> ON DELETE CASCADE `simmock_data_sources`).
    let project_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1 FOR UPDATE")
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
    if project_exists.is_none() {
        return Err(ServerError::not_found("项目不存在", "Project not found"));
    }

    let existing = sqlx::query_as::<_, DataSourceRow>(
        r#"
        SELECT
            id, project_id, key, name, scope, managed_by_server,
            db_type, host, port, database_name, username,
            secrets_ciphertext, description, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(ds_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("数据源不存在", "Datasource not found"))?;

    if existing.managed_by_server || existing.preset_id.is_some() {
        return Err(preset_datasource_readonly_error());
    }

    sqlx::query(
        r#"
        UPDATE simmock_projects
        SET default_datasource_id = NULL, updated_at = NOW()
        WHERE id = $1 AND default_datasource_id = $2
        "#,
    )
    .bind(project.id)
    .bind(ds_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM simmock_data_sources WHERE id = $1 AND project_id = $2")
        .bind(ds_id)
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "data_source.delete", "data_source")
            .with_project_id(Some(project.id))
            .with_target_id(ds_id.to_string())
            .with_detail(json!({
                "deleted_datasource_id": ds_id,
                "key": existing.key,
                "name": existing.name
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_datasource_id": ds_id
        }),
    ))
}

/// `POST /api/projects/{project_ref}/datasources/{ds_id}/test` — `Member+`.
pub async fn test_datasource(
    ctx: &RequestContext,
    project_ref: &str,
    raw_ds_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let ds_id = parse_uuid_param(raw_ds_id, "数据源 ID", "ds_id")?;

    let ds_row = sqlx::query_as::<_, DataSourceRow>(
        r#"
        SELECT
            id, project_id, key, name, scope, managed_by_server,
            db_type, host, port, database_name, username,
            secrets_ciphertext, description, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(ds_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("数据源不存在", "Datasource not found"))?;

    let auth_ds =
        authorize_datasource_execution(&ctx.state.pool, &principal, &project, &ds_row).await?;

    let report = ctx
        .state
        .bank_manager
        .test_connection(&auth_ds.spec)
        .await
        .map_err(|err| map_core_error(err, auth_ds.preset_redactions.as_ref()))?;

    let payload = serde_json::to_value(&report).map_err(|_| ServerError::internal_error())?;
    Ok(json_response(StatusCode::OK, &payload))
}

// ============================================================================
// Preset User Grants (`Admin+` JWT only)
// ============================================================================

async fn require_preset_datasource_for_user_grants<'e, E>(
    executor: E,
    project_id: Uuid,
    ds_id: Uuid,
    lock_for_share: bool,
) -> Result<Uuid, ServerError>
where
    E: Executor<'e, Database = Postgres>,
{
    let sql = if lock_for_share {
        r#"
        SELECT
            id, project_id, key, name, scope, managed_by_server,
            db_type, host, port, database_name, username,
            secrets_ciphertext, description, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE id = $1 AND project_id = $2
        FOR SHARE
        "#
    } else {
        r#"
        SELECT
            id, project_id, key, name, scope, managed_by_server,
            db_type, host, port, database_name, username,
            secrets_ciphertext, description, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE id = $1 AND project_id = $2
        "#
    };
    let ds = sqlx::query_as::<_, DataSourceRow>(sql)
        .bind(ds_id)
        .bind(project_id)
        .fetch_optional(executor)
        .await?
        .ok_or_else(|| ServerError::not_found("数据源不存在", "Datasource not found"))?;

    if !ds.managed_by_server {
        return Err(ServerError::validation_failed(
            "仅系统预设数据源支持个人使用授权管理",
            "Only server-managed preset datasources support user grants",
        ));
    }

    ds.preset_id.ok_or_else(|| {
        ServerError::validation_failed(
            "仅系统预设数据源支持个人使用授权管理",
            "Only server-managed preset datasources support user grants",
        )
    })
}

/// `GET /api/projects/{project_ref}/datasources/{ds_id}/user-grants` — `Admin+` JWT only.
pub async fn list_user_grants(
    ctx: &RequestContext,
    project_ref: &str,
    raw_ds_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user()?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;
    let ds_id = parse_uuid_param(raw_ds_id, "数据源 ID", "ds_id")?;

    let preset_id =
        require_preset_datasource_for_user_grants(&ctx.state.pool, project.id, ds_id, false)
            .await?;

    let items = sqlx::query_as::<_, DatasourceUserGrantItem>(
        r#"
        SELECT
            ug.id,
            ug.preset_id,
            ug.project_id,
            ug.user_id,
            u.username,
            u.display_name,
            ug.created_at
        FROM simmock_datasource_user_grants ug
        JOIN simmock_users u ON u.id = ug.user_id
        WHERE ug.preset_id = $1 AND ug.project_id = $2
        ORDER BY ug.created_at ASC, u.username ASC
        "#,
    )
    .bind(preset_id)
    .bind(project.id)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

#[derive(Debug, FromRow)]
struct ActiveMemberTarget {
    user_id: Uuid,
    username: String,
    is_disabled: bool,
}

/// `POST /api/projects/{project_ref}/datasources/{ds_id}/user-grants` — `Admin+` JWT only.
pub async fn add_user_grant(
    ctx: &RequestContext,
    project_ref: &str,
    raw_ds_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user()?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;
    let ds_id = parse_uuid_param(raw_ds_id, "数据源 ID", "ds_id")?;

    let body: AddUserGrantRequest = ctx.parse_json()?;
    let username_clean = body
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    // Peek `preset_id` unlocked first so we can strictly follow global lock order:
    // `simmock_datasource_preset_grants` -> `simmock_data_sources` (matching `presets.rs`).
    let peeked_preset_id =
        require_preset_datasource_for_user_grants(&mut *tx, project.id, ds_id, false).await?;

    let project_grant_exists: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id
        FROM simmock_datasource_preset_grants
        WHERE preset_id = $1 AND project_id = $2
        FOR SHARE
        "#,
    )
    .bind(peeked_preset_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;
    if project_grant_exists.is_none() {
        return Err(ServerError::not_found(
            "该项目未获得此系统预设数据源的授权",
            "Preset grant not found for this project",
        ));
    }

    let preset_id =
        require_preset_datasource_for_user_grants(&mut *tx, project.id, ds_id, true).await?;
    if preset_id != peeked_preset_id {
        return Err(ServerError::conflict(
            "系统预设数据源授权发生并发变更，请重试",
            "Server datasource preset grant changed concurrently; please retry",
        ));
    }

    let member = match (body.user_id, username_clean) {
        (Some(uid), maybe_uname) => {
            let found = sqlx::query_as::<_, ActiveMemberTarget>(
                r#"
                SELECT m.user_id, u.username, u.is_disabled
                FROM simmock_project_members m
                JOIN simmock_users u ON u.id = m.user_id
                WHERE m.project_id = $1 AND m.user_id = $2
                FOR SHARE
                "#,
            )
            .bind(project.id)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                ServerError::not_found(
                    "目标用户不是该项目成员",
                    "Target user is not a member of this project",
                )
            })?;
            if let Some(uname) = maybe_uname {
                if !found.username.eq_ignore_ascii_case(uname) {
                    return Err(ServerError::validation_failed(
                        "提供的 user_id 与 username 不匹配",
                        "Provided `user_id` and `username` refer to different users",
                    ));
                }
            }
            found
        }
        (None, Some(uname)) => sqlx::query_as::<_, ActiveMemberTarget>(
            r#"
            SELECT m.user_id, u.username, u.is_disabled
            FROM simmock_project_members m
            JOIN simmock_users u ON u.id = m.user_id
            WHERE m.project_id = $1 AND LOWER(u.username) = LOWER($2)
            FOR SHARE
            "#,
        )
        .bind(project.id)
        .bind(uname)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            ServerError::not_found(
                "目标用户不是该项目成员",
                "Target user is not a member of this project",
            )
        })?,
        (None, None) => {
            return Err(ServerError::validation_failed(
                "必须提供 user_id 或 username",
                "Either `user_id` or `username` must be provided",
            ));
        }
    };

    if member.is_disabled {
        return Err(ServerError::validation_failed(
            "目标用户已被禁用，无法授予预设数据源权限",
            "Target user is disabled and cannot be granted preset access",
        ));
    }

    let inserted_id: Option<Uuid> = match sqlx::query_scalar(
        r#"
        INSERT INTO simmock_datasource_user_grants (preset_id, project_id, user_id)
        VALUES ($1, $2, $3)
        ON CONFLICT (preset_id, project_id, user_id) DO NOTHING
        RETURNING id
        "#,
    )
    .bind(preset_id)
    .bind(project.id)
    .bind(member.user_id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(err) if is_foreign_key_violation(&err) => {
            return Err(ServerError::not_found(
                "预设数据源、项目或目标用户不存在",
                "Preset, project, or target user not found",
            ));
        }
        Err(err) => return Err(ServerError::from(err)),
    };

    let item = sqlx::query_as::<_, DatasourceUserGrantItem>(
        r#"
        SELECT
            ug.id,
            ug.preset_id,
            ug.project_id,
            ug.user_id,
            u.username,
            u.display_name,
            ug.created_at
        FROM simmock_datasource_user_grants ug
        JOIN simmock_users u ON u.id = ug.user_id
        WHERE ug.preset_id = $1 AND ug.project_id = $2 AND ug.user_id = $3
        "#,
    )
    .bind(preset_id)
    .bind(project.id)
    .bind(member.user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ServerError::not_found(
            "授权记录或用户已变更，请重试",
            "User grant or target user was concurrently removed",
        )
    })?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "datasource_user_grant.add", "datasource_user_grant")
            .with_project_id(Some(project.id))
            .with_target_id(item.id.to_string())
            .with_detail(json!({
                "datasource_id": ds_id,
                "preset_id": preset_id,
                "user_id": member.user_id,
                "username": member.username
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let status = if inserted_id.is_some() {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(json_response(status, &json!({ "user_grant": item })))
}

/// `DELETE /api/projects/{project_ref}/datasources/{ds_id}/user-grants/{user_id}` — `Admin+` JWT only.
pub async fn delete_user_grant(
    ctx: &RequestContext,
    project_ref: &str,
    raw_ds_id: &str,
    raw_user_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user()?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;
    let ds_id = parse_uuid_param(raw_ds_id, "数据源 ID", "ds_id")?;
    let target_user_id = parse_uuid_param(raw_user_id, "用户 ID", "user_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    let preset_id =
        require_preset_datasource_for_user_grants(&mut *tx, project.id, ds_id, true).await?;
    let deleted_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        DELETE FROM simmock_datasource_user_grants
        WHERE preset_id = $1 AND project_id = $2 AND user_id = $3
        RETURNING id
        "#,
    )
    .bind(preset_id)
    .bind(project.id)
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(grant_id) = deleted_id else {
        return Err(ServerError::not_found(
            "未找到该用户的预设数据源授权记录",
            "Datasource user grant not found",
        ));
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(
            &principal,
            "datasource_user_grant.remove",
            "datasource_user_grant",
        )
        .with_project_id(Some(project.id))
        .with_target_id(grant_id.to_string())
        .with_detail(json!({
            "datasource_id": ds_id,
            "preset_id": preset_id,
            "user_id": target_user_id
        }))
        .with_request_id(Some(ctx.request_id.clone()))
        .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_grant_id": grant_id
        }),
    ))
}

// ============================================================================
// Bank Variables
// ============================================================================

fn builtin_set_immutable_error() -> ServerError {
    ServerError::new(
        StatusCode::CONFLICT,
        "bank.builtin_set_immutable",
        "内置 global 变量集不允许删除、重命名或修改 slug",
        "Built-in `global` variable set cannot be deleted, renamed, or have its slug changed",
    )
}

async fn resolve_project_bank_set(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    project_id: Uuid,
    set_id: Option<Uuid>,
    set_slug: Option<&str>,
) -> Result<(Uuid, String), ServerError> {
    let clean_slug = match set_slug.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(validate_lookup_bank_set_slug(raw)?),
        None => None,
    };

    match (set_id, clean_slug) {
        (Some(sid), Some(slug)) => {
            let row: Option<(Uuid, String)> = sqlx::query_as(
                "SELECT id, slug FROM simmock_bank_variable_sets WHERE id = $1 AND project_id = $2 AND owner_user_id IS NULL FOR SHARE",
            )
            .bind(sid)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            let Some((id, actual_slug)) = row else {
                return Err(ServerError::not_found(
                    "指定的变量集不存在或不属于当前项目",
                    "Referenced `set_id` does not exist in this project",
                ));
            };
            if actual_slug != slug {
                return Err(ServerError::validation_failed(
                    "指定的 set_id 与 set_slug 不匹配",
                    "`set_id` and `set_slug` refer to different variable sets",
                ));
            }
            Ok((id, actual_slug))
        }
        (Some(sid), None) => {
            let row: Option<(Uuid, String)> = sqlx::query_as(
                "SELECT id, slug FROM simmock_bank_variable_sets WHERE id = $1 AND project_id = $2 AND owner_user_id IS NULL FOR SHARE",
            )
            .bind(sid)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            row.ok_or_else(|| {
                ServerError::not_found(
                    "指定的变量集不存在或不属于当前项目",
                    "Referenced `set_id` does not exist in this project",
                )
            })
        }
        (None, Some(slug)) => {
            if slug == "global" {
                let id = ensure_project_global_set(tx, project_id).await?;
                return Ok((id, "global".to_string()));
            }
            let row: Option<(Uuid, String)> = sqlx::query_as(
                "SELECT id, slug FROM simmock_bank_variable_sets WHERE project_id = $1 AND owner_user_id IS NULL AND slug = $2 FOR SHARE",
            )
            .bind(project_id)
            .bind(&slug)
            .fetch_optional(&mut **tx)
            .await?;
            row.ok_or_else(|| {
                ServerError::not_found(
                    format!("变量集 `{slug}` 不存在或不属于当前项目"),
                    format!("Variable set `{slug}` does not exist in this project"),
                )
            })
        }
        (None, None) => {
            let id = ensure_project_global_set(tx, project_id).await?;
            Ok((id, "global".to_string()))
        }
    }
}

/// `GET /api/projects/{project_ref}/bank/sets` — `Viewer+`.
pub async fn list_bank_sets(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let (limit, offset) = ctx.limit_offset(1000, 1000)?;
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_bank_variable_sets WHERE project_id = $1 AND owner_user_id IS NULL",
    )
    .bind(project.id)
    .fetch_one(&ctx.state.pool)
    .await?;

    let items = sqlx::query_as::<_, BankVariableSetDto>(
        r#"
        SELECT
            s.id, s.project_id, s.slug, s.name, s.description, s.is_builtin, s.sort_order,
            (SELECT COUNT(*) FROM simmock_bank_variables v WHERE v.set_id = s.id) AS variable_count,
            (SELECT COUNT(*) FROM simmock_bank_operations o WHERE o.set_id = s.id) AS operation_count,
            s.created_at, s.updated_at
        FROM simmock_bank_variable_sets s
        WHERE s.project_id = $1 AND s.owner_user_id IS NULL
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(project.id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response_with_total(
        StatusCode::OK,
        &json!({ "items": items }),
        total,
    ))
}

/// `POST /api/projects/{project_ref}/bank/sets` — `Member+`.
pub async fn create_bank_set(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateBankSetRequest = ctx.parse_json()?;
    let slug = validate_custom_bank_set_slug(&body.slug)?;
    let name = validate_nonempty_name(&body.name, 120, "变量集名称 name", "Bank set `name`")?;
    let description = body.description.unwrap_or_default().trim().to_string();
    validate_max_chars(&description, 500, "变量集描述 description", "Bank set `description`")?;
    let sort_order = body.sort_order.unwrap_or(0);

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    let insert_res = sqlx::query_as::<_, BankVariableSetDto>(
        r#"
        INSERT INTO simmock_bank_variable_sets (
            project_id, owner_user_id, slug, name, description, is_builtin, sort_order
        )
        VALUES ($1, NULL, $2, $3, $4, FALSE, $5)
        RETURNING
            id, project_id, slug, name, description, is_builtin, sort_order,
            0::BIGINT AS variable_count, 0::BIGINT AS operation_count,
            created_at, updated_at
        "#,
    )
    .bind(project.id)
    .bind(&slug)
    .bind(&name)
    .bind(&description)
    .bind(sort_order)
    .fetch_one(&mut *tx)
    .await;

    let created = match insert_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    format!("项目内已存在 slug 为 `{slug}` 的变量集"),
                    format!("Bank variable set with slug `{slug}` already exists in this project"),
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_set.create", "bank_set")
            .with_project_id(Some(project.id))
            .with_target_id(created.id.to_string())
            .with_detail(json!({ "slug": created.slug, "name": created.name }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(StatusCode::CREATED, &json!({ "set": created })))
}

/// `PATCH /api/projects/{project_ref}/bank/sets/{set_id}` — `Member+`.
pub async fn patch_bank_set(
    ctx: &RequestContext,
    project_ref: &str,
    raw_set_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let set_id = parse_uuid_param(raw_set_id, "变量集 ID", "set_id")?;

    let body: PatchBankSetRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    #[derive(FromRow)]
    struct SetLockRow {
        slug: String,
        name: String,
        description: String,
        is_builtin: bool,
        sort_order: i32,
    }
    let existing = sqlx::query_as::<_, SetLockRow>(
        r#"
        SELECT slug, name, description, is_builtin, sort_order
        FROM simmock_bank_variable_sets
        WHERE id = $1 AND project_id = $2 AND owner_user_id IS NULL
        FOR UPDATE
        "#,
    )
    .bind(set_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("变量集不存在", "Bank variable set not found"))?;

    if existing.is_builtin {
        if let Some(ref raw_slug) = body.slug {
            if raw_slug.trim() != existing.slug {
                return Err(builtin_set_immutable_error());
            }
        }
    }

    let next_slug = if existing.is_builtin {
        existing.slug.clone()
    } else if let Some(ref raw_slug) = body.slug {
        validate_custom_bank_set_slug(raw_slug)?
    } else {
        existing.slug.clone()
    };
    let next_name = if let Some(ref raw_name) = body.name {
        validate_nonempty_name(raw_name, 120, "变量集名称 name", "Bank set `name`")?
    } else {
        existing.name.clone()
    };
    let next_desc = match body.description {
        Some(d) => {
            let trimmed = d.trim().to_string();
            validate_max_chars(&trimmed, 500, "变量集描述 description", "Bank set `description`")?;
            trimmed
        }
        None => existing.description.clone(),
    };
    let next_sort = body.sort_order.unwrap_or(existing.sort_order);

    let update_res = sqlx::query_as::<_, BankVariableSetDto>(
        r#"
        UPDATE simmock_bank_variable_sets s
        SET slug = $1,
            name = $2,
            description = $3,
            sort_order = $4,
            updated_at = NOW()
        WHERE s.id = $5 AND s.project_id = $6 AND s.owner_user_id IS NULL
        RETURNING
            s.id, s.project_id, s.slug, s.name, s.description, s.is_builtin, s.sort_order,
            (SELECT COUNT(*) FROM simmock_bank_variables v WHERE v.set_id = s.id) AS variable_count,
            (SELECT COUNT(*) FROM simmock_bank_operations o WHERE o.set_id = s.id) AS operation_count,
            s.created_at, s.updated_at
        "#,
    )
    .bind(&next_slug)
    .bind(&next_name)
    .bind(&next_desc)
    .bind(next_sort)
    .bind(set_id)
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    format!("项目内已存在 slug 为 `{next_slug}` 的变量集"),
                    format!("Bank variable set with slug `{next_slug}` already exists in this project"),
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_set.update", "bank_set")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({ "slug": updated.slug, "name": updated.name }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(StatusCode::OK, &json!({ "set": updated })))
}

/// `DELETE /api/projects/{project_ref}/bank/sets/{set_id}` — `Member+`.
pub async fn delete_bank_set(
    ctx: &RequestContext,
    project_ref: &str,
    raw_set_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let set_id = parse_uuid_param(raw_set_id, "变量集 ID", "set_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    let existing: Option<(String, bool)> = sqlx::query_as(
        "SELECT slug, is_builtin FROM simmock_bank_variable_sets WHERE id = $1 AND project_id = $2 AND owner_user_id IS NULL FOR UPDATE",
    )
    .bind(set_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((slug, is_builtin)) = existing else {
        return Err(ServerError::not_found("变量集不存在", "Bank variable set not found"));
    };
    if is_builtin || slug == "global" {
        return Err(builtin_set_immutable_error());
    }

    sqlx::query("DELETE FROM simmock_bank_variable_sets WHERE id = $1 AND project_id = $2 AND owner_user_id IS NULL")
        .bind(set_id)
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_set.delete", "bank_set")
            .with_project_id(Some(project.id))
            .with_target_id(set_id.to_string())
            .with_detail(json!({ "deleted_set_id": set_id, "slug": slug }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "ok": true, "deleted_set_id": set_id }),
    ))
}

/// `GET /api/projects/{project_ref}/bank-variables` — `Viewer+`.
pub async fn list_bank_variables(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    if let Some(raw_scope) = ctx.query_param("scope") {
        reject_legacy_var_scope(Some(&raw_scope), None)?;
    }

    let set_id_filter = match ctx.query_param("set_id") {
        Some(raw) if !raw.trim().is_empty() => Some(parse_uuid_param(raw.trim(), "变量集 ID", "set_id")?),
        _ => None,
    };
    let set_slug_filter = match ctx.query_param("set_slug") {
        Some(raw) if !raw.trim().is_empty() => Some(validate_lookup_bank_set_slug(&raw)?),
        _ => None,
    };

    let (limit, offset) = ctx.limit_offset(1000, 1000)?;
    let total: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE v.project_id = $1
          AND s.owner_user_id IS NULL
          AND ($2::uuid IS NULL OR v.set_id = $2)
          AND ($3::text IS NULL OR s.slug = $3)
        "#,
    )
    .bind(project.id)
    .bind(set_id_filter)
    .bind(&set_slug_filter)
    .fetch_one(&ctx.state.pool)
    .await?;

    let rows = sqlx::query_as::<_, BankVariableRow>(
        r#"
        SELECT
            v.id, v.project_id, v.set_id, s.slug AS set_slug, v.key, v.name,
            v.value, v.secrets_ciphertext, v.is_secret, v.source, v.description,
            v.created_at, v.updated_at
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE v.project_id = $1
          AND s.owner_user_id IS NULL
          AND ($2::uuid IS NULL OR v.set_id = $2)
          AND ($3::text IS NULL OR s.slug = $3)
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC, v.created_at ASC, v.name ASC
        LIMIT $4 OFFSET $5
        "#,
    )
    .bind(project.id)
    .bind(set_id_filter)
    .bind(set_slug_filter)
    .bind(limit)
    .bind(offset)
    .fetch_all(&ctx.state.pool)
    .await?;

    let items: Vec<BankVariableDto> = rows.into_iter().map(BankVariableDto::from).collect();
    Ok(json_response_with_total(
        StatusCode::OK,
        &json!({ "items": items }),
        total,
    ))
}

/// `POST /api/projects/{project_ref}/bank-variables` — `Member+`.
pub async fn create_bank_variable(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateBankVariableRequest = ctx.parse_json()?;
    reject_legacy_var_scope(body.scope.as_deref(), body.api_id)?;
    let name = validate_nonempty_name(&body.name, 120, "变量名称 name", "Bank variable `name`")?;
    let key = match body.key {
        Some(ref raw) => validate_bank_key(raw, "变量 key", "Bank variable `key`")?,
        None => validate_bank_key(&name, "变量 key", "Bank variable `key`")?,
    };
    let is_secret = body.is_secret.unwrap_or(false);
    let source = body
        .source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("manual")
        .to_string();
    validate_max_chars(&source, 24, "变量来源 source", "Bank variable `source`")?;

    let description = body.description.unwrap_or_default().trim().to_string();
    validate_max_chars(
        &description,
        500,
        "变量描述 description",
        "Bank variable `description`",
    )?;

    if let Some(ref v) = body.value {
        if v.len() > MAX_BANK_VAR_VALUE_BYTES {
            return Err(ServerError::validation_failed(
                format!(
                    "变量值超长：{} 字节，超过单值上限 {} 字节",
                    v.len(),
                    MAX_BANK_VAR_VALUE_BYTES
                ),
                format!(
                    "Bank variable value exceeds {} UTF-8 bytes ({} bytes)",
                    MAX_BANK_VAR_VALUE_BYTES,
                    v.len()
                ),
            ));
        }
    }

    let var_id = Uuid::new_v4();
    let (db_value, secrets_ciphertext) = if is_secret {
        let ct = match body.value {
            Some(ref secret_val) if !secret_val.is_empty() => Some(encrypt_bank_secret(
                &ctx.state.config.master_key,
                &bank_variable_aad(project.id, var_id),
                secret_val,
            )?),
            _ => None,
        };
        (None, ct)
    } else {
        (body.value, None)
    };

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    let (set_id, set_slug) =
        resolve_project_bank_set(&mut tx, project.id, body.set_id, body.set_slug.as_deref()).await?;

    let insert_res = sqlx::query_as::<_, BankVariableRow>(
        r#"
        INSERT INTO simmock_bank_variables (
            id, project_id, set_id, key, name,
            value, secrets_ciphertext, is_secret, source, description
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        RETURNING
            id, project_id, set_id, $11::text AS set_slug, key, name,
            value, secrets_ciphertext, is_secret, source, description,
            created_at, updated_at
        "#,
    )
    .bind(var_id)
    .bind(project.id)
    .bind(set_id)
    .bind(&key)
    .bind(&name)
    .bind(&db_value)
    .bind(&secrets_ciphertext)
    .bind(is_secret)
    .bind(&source)
    .bind(&description)
    .bind(&set_slug)
    .fetch_one(&mut *tx)
    .await;

    let row = match insert_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同变量集下已存在相同名称的数据银行变量",
                    "Bank variable with the same name already exists in this variable set",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "关联的项目或变量集不存在",
                    "Referenced project or variable set not found",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_variable.create", "bank_variable")
            .with_project_id(Some(project.id))
            .with_target_id(row.id.to_string())
            .with_detail(json!({
                "key": row.key,
                "name": row.name,
                "set_slug": row.set_slug,
                "is_secret": row.is_secret
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let dto = BankVariableDto::from(row);
    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "variable": dto }),
    ))
}

/// `POST /api/projects/{project_ref}/bank-variables/batch` — atomically creates up to 100 variables (`Member+`).
pub async fn batch_create_bank_variables(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: BatchCreateBankVariablesRequest = ctx.parse_json()?;
    let prepared = match prepare_batch_bank_variables(body.set_id, body.set_slug, body.items) {
        Ok(rows) => rows,
        Err((status, payload)) => return Ok(json_response(status, &payload)),
    };

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    let mut resolved_items = Vec::with_capacity(prepared.len());
    let mut seen_slots: std::collections::HashSet<(Uuid, String)> = std::collections::HashSet::new();
    let mut conflict_issues: Vec<BatchBankVarIssue> = Vec::new();
    for item in prepared {
        let (set_id, set_slug) =
            resolve_project_bank_set(&mut tx, project.id, item.set_id, item.set_slug.as_deref())
                .await?;
        if !seen_slots.insert((set_id, item.name.clone())) {
            conflict_issues.push(BatchBankVarIssue {
                index: item.index,
                name: item.name.clone(),
                field: "name",
                code: "conflict",
                message_zh: format!("批次内存在重复变量名「{}」", item.name),
                message_en: format!("Duplicate variable name `{}` within this batch", item.name),
            });
            continue;
        }
        let exists: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM simmock_bank_variables WHERE set_id = $1 AND name = $2 LIMIT 1",
        )
        .bind(set_id)
        .bind(&item.name)
        .fetch_optional(&mut *tx)
        .await?;
        if exists.is_some() {
            conflict_issues.push(BatchBankVarIssue {
                index: item.index,
                name: item.name.clone(),
                field: "name",
                code: "conflict",
                message_zh: format!("变量集「{set_slug}」下已存在同名变量「{}」", item.name),
                message_en: format!("Variable `{}` already exists in set `{set_slug}`", item.name),
            });
            continue;
        }
        resolved_items.push((item, set_id, set_slug));
    }

    if !conflict_issues.is_empty() {
        return Ok(json_response(
            StatusCode::CONFLICT,
            &json!({
                "error": {
                    "code": "conflict",
                    "message": format!("有 {} 行变量与已有记录重名，整批已取消保存", conflict_issues.len()),
                    "message_en": format!("{} variable row(s) conflict with existing records; batch was rolled back", conflict_issues.len())
                },
                "errors": conflict_issues
            }),
        ));
    }

    let mut created = Vec::with_capacity(resolved_items.len());
    for (item, set_id, set_slug) in resolved_items {
        let var_id = Uuid::new_v4();
        let (db_value, secrets_ciphertext) = if item.is_secret {
            let ct = match item.raw_value {
                Some(ref secret_val) if !secret_val.is_empty() => Some(encrypt_bank_secret(
                    &ctx.state.config.master_key,
                    &bank_variable_aad(project.id, var_id),
                    secret_val,
                )?),
                _ => None,
            };
            (None, ct)
        } else {
            (item.raw_value, None)
        };

        let row = sqlx::query_as::<_, BankVariableRow>(
            r#"
            INSERT INTO simmock_bank_variables (
                id, project_id, set_id, key, name,
                value, secrets_ciphertext, is_secret, source, description
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING
                id, project_id, set_id, $11::text AS set_slug, key, name,
                value, secrets_ciphertext, is_secret, source, description,
                created_at, updated_at
            "#,
        )
        .bind(var_id)
        .bind(project.id)
        .bind(set_id)
        .bind(&item.key)
        .bind(&item.name)
        .bind(&db_value)
        .bind(&secrets_ciphertext)
        .bind(item.is_secret)
        .bind(&item.source)
        .bind(&item.description)
        .bind(&set_slug)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| {
            if unique_violation_constraint(&err).is_some() {
                ServerError::conflict(
                    "同变量集下已存在相同名称的数据银行变量",
                    "Bank variable with the same name already exists in this variable set",
                )
            } else {
                ServerError::from(err)
            }
        })?;
        created.push(BankVariableDto::from(row));
    }

    let names: Vec<&str> = created.iter().map(|v| v.name.as_str()).collect();
    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_variable.batch_create", "bank_variable")
            .with_project_id(Some(project.id))
            .with_detail(json!({
                "count": created.len(),
                "names": names
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "variables": created,
            "count": created.len()
        }),
    ))
}

/// `PATCH /api/projects/{project_ref}/bank-variables/{var_id}` — `Member+`.
pub async fn patch_bank_variable(
    ctx: &RequestContext,
    project_ref: &str,
    raw_var_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let var_id = parse_uuid_param(raw_var_id, "变量 ID", "var_id")?;

    let body: PatchBankVariableRequest = ctx.parse_json()?;
    reject_legacy_var_scope(body.scope.as_deref(), body.api_id.flatten())?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    let peek_set_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT set_id FROM simmock_bank_variables WHERE id = $1 AND project_id = $2",
    )
    .bind(var_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current_set_id) = peek_set_id else {
        return Err(ServerError::not_found(
            "数据银行变量不存在",
            "Bank variable not found",
        ));
    };

    let (target_set_id, target_set_slug) = if body.set_id.is_some() || body.set_slug.is_some() {
        resolve_project_bank_set(&mut tx, project.id, body.set_id, body.set_slug.as_deref()).await?
    } else {
        resolve_project_bank_set(&mut tx, project.id, Some(current_set_id), None).await?
    };

    let existing = sqlx::query_as::<_, BankVariableRow>(
        r#"
        SELECT
            v.id, v.project_id, v.set_id, s.slug AS set_slug, v.key, v.name,
            v.value, v.secrets_ciphertext, v.is_secret, v.source, v.description,
            v.created_at, v.updated_at
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE v.id = $1 AND v.project_id = $2
        FOR UPDATE OF v
        "#,
    )
    .bind(var_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("数据银行变量不存在", "Bank variable not found"))?;

    let key = match body.key {
        Some(ref k) => validate_bank_key(k, "变量 key", "Bank variable `key`")?,
        None => existing.key.clone(),
    };
    let name = match body.name {
        Some(ref n) => validate_nonempty_name(n, 120, "变量名称 name", "Bank variable `name`")?,
        None => existing.name.clone(),
    };
    let source = match body.source {
        Some(s) => {
            let trimmed = s.trim().to_string();
            if trimmed.is_empty() {
                "manual".to_string()
            } else {
                validate_max_chars(&trimmed, 24, "变量来源 source", "Bank variable `source`")?;
                trimmed
            }
        }
        None => existing.source.clone(),
    };
    let description = match body.description {
        Some(d) => {
            let trimmed = d.trim().to_string();
            validate_max_chars(
                &trimmed,
                500,
                "变量描述 description",
                "Bank variable `description`",
            )?;
            trimmed
        }
        None => existing.description.clone(),
    };

    if let Some(Some(ref v)) = body.value {
        if v.len() > MAX_BANK_VAR_VALUE_BYTES {
            return Err(ServerError::validation_failed(
                format!(
                    "变量值超长：{} 字节，超过单值上限 {} 字节",
                    v.len(),
                    MAX_BANK_VAR_VALUE_BYTES
                ),
                format!(
                    "Bank variable value exceeds {} UTF-8 bytes ({} bytes)",
                    MAX_BANK_VAR_VALUE_BYTES,
                    v.len()
                ),
            ));
        }
    }

    let target_is_secret = body.is_secret.unwrap_or(existing.is_secret);
    let (db_value, secrets_ciphertext): (Option<String>, Option<String>) = if target_is_secret {
        let ct = if body.clear_secret == Some(true) {
            None
        } else {
            match body.value {
                Some(Some(ref v)) if !v.is_empty() => Some(encrypt_bank_secret(
                    &ctx.state.config.master_key,
                    &bank_variable_aad(project.id, var_id),
                    v,
                )?),
                // Empty string, explicit null, or omitted value preserves existing secret ciphertext;
                // only explicit `clear_secret: true` clears it.
                _ => {
                    if existing.is_secret {
                        existing.secrets_ciphertext.clone()
                    } else if let Some(ref plain) = existing.value.filter(|s| !s.is_empty()) {
                        Some(encrypt_bank_secret(
                            &ctx.state.config.master_key,
                            &bank_variable_aad(project.id, var_id),
                            plain,
                        )?)
                    } else {
                        None
                    }
                }
            }
        };
        (None, ct)
    } else {
        let val = match body.value {
            Some(v) => v,
            None if existing.is_secret => None,
            None => existing.value.clone(),
        };
        (val, None)
    };

    let update_res = sqlx::query_as::<_, BankVariableRow>(
        r#"
        UPDATE simmock_bank_variables
        SET
            set_id = $1,
            key = $2,
            name = $3,
            value = $4,
            secrets_ciphertext = $5,
            is_secret = $6,
            source = $7,
            description = $8,
            updated_at = NOW()
        WHERE id = $9 AND project_id = $10
        RETURNING
            id, project_id, set_id, $11::text AS set_slug, key, name,
            value, secrets_ciphertext, is_secret, source, description,
            created_at, updated_at
        "#,
    )
    .bind(target_set_id)
    .bind(&key)
    .bind(&name)
    .bind(&db_value)
    .bind(&secrets_ciphertext)
    .bind(target_is_secret)
    .bind(&source)
    .bind(&description)
    .bind(var_id)
    .bind(project.id)
    .bind(&target_set_slug)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同变量集下已存在相同名称的数据银行变量",
                    "Bank variable with the same name already exists in this variable set",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "关联的项目或变量集不存在",
                    "Referenced project or variable set not found",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_variable.update", "bank_variable")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "key": updated.key,
                "name": updated.name,
                "set_slug": updated.set_slug,
                "is_secret": updated.is_secret
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let dto = BankVariableDto::from(updated);
    Ok(json_response(StatusCode::OK, &json!({ "variable": dto })))
}

/// `DELETE /api/projects/{project_ref}/bank-variables/{var_id}` — `Member+`.
pub async fn delete_bank_variable(
    ctx: &RequestContext,
    project_ref: &str,
    raw_var_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let var_id = parse_uuid_param(raw_var_id, "变量 ID", "var_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    let deleted_name: Option<String> = sqlx::query_scalar(
        r#"
        DELETE FROM simmock_bank_variables
        WHERE id = $1 AND project_id = $2
        RETURNING name
        "#,
    )
    .bind(var_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(var_name) = deleted_name else {
        return Err(ServerError::not_found(
            "数据银行变量不存在",
            "Bank variable not found",
        ));
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_variable.delete", "bank_variable")
            .with_project_id(Some(project.id))
            .with_target_id(var_id.to_string())
            .with_detail(json!({
                "deleted_variable_id": var_id,
                "name": var_name
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_variable_id": var_id
        }),
    ))
}

// ============================================================================
// Bank Operations & Live Execution
// ============================================================================

fn validate_op_type(raw: &str) -> Result<&'static str, ServerError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "db_query" => Ok("db_query"),
        "redis_cmd" => Ok("redis_cmd"),
        "http_call" => Ok("http_call"),
        _ => Err(ServerError::validation_failed(
            "不支持的操作类型（仅支持 db_query、redis_cmd、http_call）",
            "Unsupported op_type (must be one of db_query, redis_cmd, http_call)",
        )),
    }
}

struct ValidatedOperationFields {
    op_type: &'static str,
    datasource_id: Option<Uuid>,
    sql_text: Option<String>,
    redis_command: Option<String>,
    redis_args: Option<Value>,
    http_config: Option<Value>,
    capture_rules: Value,
    timeout_ms: i32,
    max_rows: i32,
}

struct OperationFieldsInput {
    op_type: &'static str,
    datasource_id: Option<Uuid>,
    sql_text: Option<String>,
    redis_command: Option<String>,
    redis_args: Option<Value>,
    http_config: Option<Value>,
    capture_rules: Value,
    timeout_ms: i32,
    max_rows: i32,
}

async fn validate_operation_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    project_id: Uuid,
    input: OperationFieldsInput,
) -> Result<ValidatedOperationFields, ServerError> {
    let OperationFieldsInput {
        op_type,
        datasource_id,
        sql_text,
        redis_command,
        redis_args,
        http_config,
        capture_rules,
        timeout_ms,
        max_rows,
    } = input;
    const MAX_OPERATION_TIMEOUT_MS: i32 = 120_000;
    if timeout_ms <= 0 || timeout_ms > MAX_OPERATION_TIMEOUT_MS {
        return Err(ServerError::validation_failed(
            "超时时间 timeout_ms 必须在 1 到 120000 毫秒之间",
            "`timeout_ms` must be between 1 and 120000 ms",
        ));
    }
    if max_rows <= 0 {
        return Err(ServerError::validation_failed(
            "最大返回行数 max_rows 必须大于 0",
            "`max_rows` must be greater than 0",
        ));
    }
    let _ = parse_capture_rules(&capture_rules)?;

    match op_type {
        "db_query" => {
            let Some(ds_id) = datasource_id else {
                return Err(ServerError::validation_failed(
                    "db_query 操作必须指定 datasource_id",
                    "`db_query` operation requires `datasource_id`",
                ));
            };
            let ds_exists: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_data_sources WHERE id = $1 AND project_id = $2 FOR SHARE",
            )
            .bind(ds_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            if ds_exists.is_none() {
                return Err(ServerError::not_found(
                    "指定的数据源不存在或不属于当前项目",
                    "Referenced `datasource_id` does not exist in this project",
                ));
            }
            let sql_clean = sql_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ServerError::validation_failed(
                        "db_query 操作必须提供非空 sql_text",
                        "`db_query` operation requires non-empty `sql_text`",
                    )
                })?
                .to_string();

            Ok(ValidatedOperationFields {
                op_type,
                datasource_id: Some(ds_id),
                sql_text: Some(sql_clean),
                redis_command: None,
                redis_args: None,
                http_config: None,
                capture_rules,
                timeout_ms,
                max_rows,
            })
        }
        "redis_cmd" => {
            let Some(ds_id) = datasource_id else {
                return Err(ServerError::validation_failed(
                    "redis_cmd 操作必须指定 datasource_id",
                    "`redis_cmd` operation requires `datasource_id`",
                ));
            };
            let ds_exists: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_data_sources WHERE id = $1 AND project_id = $2 FOR SHARE",
            )
            .bind(ds_id)
            .bind(project_id)
            .fetch_optional(&mut **tx)
            .await?;
            if ds_exists.is_none() {
                return Err(ServerError::not_found(
                    "指定的数据源不存在或不属于当前项目",
                    "Referenced `datasource_id` does not exist in this project",
                ));
            }
            let cmd_clean = redis_command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ServerError::validation_failed(
                        "redis_cmd 操作必须提供非空 redis_command",
                        "`redis_cmd` operation requires non-empty `redis_command`",
                    )
                })?
                .to_string();

            let normalized_args = match redis_args {
                Some(Value::Array(arr)) => {
                    for item in &arr {
                        if !item.is_string() {
                            return Err(ServerError::validation_failed(
                                "redis_args 中的每一项必须为字符串",
                                "Every item in `redis_args` must be a string",
                            ));
                        }
                    }
                    Some(Value::Array(arr))
                }
                Some(Value::Null) | None => Some(Value::Array(Vec::new())),
                Some(_) => {
                    return Err(ServerError::validation_failed(
                        "redis_args 必须为字符串数组",
                        "`redis_args` must be an array of strings",
                    ));
                }
            };

            Ok(ValidatedOperationFields {
                op_type,
                datasource_id: Some(ds_id),
                sql_text: None,
                redis_command: Some(cmd_clean),
                redis_args: normalized_args,
                http_config: None,
                capture_rules,
                timeout_ms,
                max_rows,
            })
        }
        "http_call" => {
            let cfg = http_config.ok_or_else(|| {
                ServerError::validation_failed(
                    "http_call 操作必须提供 http_config 对象",
                    "`http_call` operation requires `http_config`",
                )
            })?;
            validate_http_config(&cfg)?;

            Ok(ValidatedOperationFields {
                op_type,
                datasource_id: None,
                sql_text: None,
                redis_command: None,
                redis_args: None,
                http_config: Some(cfg),
                capture_rules,
                timeout_ms,
                max_rows,
            })
        }
        _ => unreachable!(),
    }
}

/// `GET /api/projects/{project_ref}/bank-operations` — `Viewer+`.
pub async fn list_bank_operations(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let set_id_filter = match ctx.query_param("set_id") {
        Some(raw) if !raw.trim().is_empty() => Some(parse_uuid_param(raw.trim(), "变量集 ID", "set_id")?),
        _ => None,
    };
    let set_slug_filter = match ctx.query_param("set_slug") {
        Some(raw) if !raw.trim().is_empty() => Some(validate_lookup_bank_set_slug(&raw)?),
        _ => None,
    };

    let (limit, offset) = ctx.limit_offset(1000, 1000)?;
    let total: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.project_id = $1
          AND s.owner_user_id IS NULL
          AND ($2::uuid IS NULL OR o.set_id = $2)
          AND ($3::text IS NULL OR s.slug = $3)
        "#,
    )
    .bind(project.id)
    .bind(set_id_filter)
    .bind(&set_slug_filter)
    .fetch_one(&ctx.state.pool)
    .await?;

    let items = sqlx::query_as::<_, BankOperationDto>(
        r#"
        SELECT
            o.id, o.project_id, o.set_id, s.slug AS set_slug, o.key, o.name, o.op_type, o.datasource_id,
            o.sql_text, o.redis_command, o.redis_args, o.http_config, o.capture_rules,
            o.timeout_ms, o.max_rows, o.is_write, o.description, o.created_at, o.updated_at
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.project_id = $1
          AND s.owner_user_id IS NULL
          AND ($2::uuid IS NULL OR o.set_id = $2)
          AND ($3::text IS NULL OR s.slug = $3)
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC, o.created_at ASC, o.key ASC
        LIMIT $4 OFFSET $5
        "#,
    )
    .bind(project.id)
    .bind(set_id_filter)
    .bind(set_slug_filter)
    .bind(limit)
    .bind(offset)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response_with_total(
        StatusCode::OK,
        &json!({ "items": items }),
        total,
    ))
}

/// `POST /api/projects/{project_ref}/bank-operations` — `Member+`.
pub async fn create_bank_operation(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateBankOperationRequest = ctx.parse_json()?;
    let key = validate_bank_key(&body.key, "操作 key", "Bank operation `key`")?;
    let name = validate_nonempty_name(&body.name, 120, "操作名称 name", "Bank operation `name`")?;
    let op_type = validate_op_type(&body.op_type)?;
    let timeout_ms = body.timeout_ms.unwrap_or(5_000);
    let max_rows = body.max_rows.unwrap_or(100);
    let is_write = body.is_write.unwrap_or(false);
    let description = body.description.unwrap_or_default().trim().to_string();
    validate_max_chars(
        &description,
        500,
        "操作描述 description",
        "Bank operation `description`",
    )?;
    let capture_rules = body.capture_rules.unwrap_or_else(|| json!([]));
    let redis_args_val = body.redis_args.map(|args| json!(args));

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    let (set_id, set_slug) =
        resolve_project_bank_set(&mut tx, project.id, body.set_id, body.set_slug.as_deref()).await?;
    let resolved_ds_id = resolve_operation_datasource_id(
        &mut tx,
        project.id,
        body.datasource_id,
        body.datasource_key.as_deref(),
    )
    .await?;
    let validated = validate_operation_fields(
        &mut tx,
        project.id,
        OperationFieldsInput {
            op_type,
            datasource_id: resolved_ds_id,
            sql_text: body.sql_text,
            redis_command: body.redis_command,
            redis_args: redis_args_val,
            http_config: body.http_config,
            capture_rules,
            timeout_ms,
            max_rows,
        },
    )
    .await?;

    if let Some(ds_id) = validated.datasource_id {
        ensure_caller_can_bind_datasource(&mut tx, &principal, &project, ds_id, is_write).await?;
    }

    let insert_res = sqlx::query_as::<_, BankOperationDto>(
        r#"
        INSERT INTO simmock_bank_operations (
            project_id, set_id, key, name, op_type, datasource_id,
            sql_text, redis_command, redis_args, http_config, capture_rules,
            timeout_ms, max_rows, is_write, description
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
        RETURNING
            id, project_id, set_id, $16::text AS set_slug, key, name, op_type, datasource_id,
            sql_text, redis_command, redis_args, http_config, capture_rules,
            timeout_ms, max_rows, is_write, description, created_at, updated_at
        "#,
    )
    .bind(project.id)
    .bind(set_id)
    .bind(&key)
    .bind(&name)
    .bind(validated.op_type)
    .bind(validated.datasource_id)
    .bind(&validated.sql_text)
    .bind(&validated.redis_command)
    .bind(&validated.redis_args)
    .bind(&validated.http_config)
    .bind(&validated.capture_rules)
    .bind(validated.timeout_ms)
    .bind(validated.max_rows)
    .bind(is_write)
    .bind(&description)
    .bind(&set_slug)
    .fetch_one(&mut *tx)
    .await;

    let created = match insert_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "该变量集合内已存在相同 key 的操作",
                    "Bank operation key already exists in this variable set",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "关联的 datasource_id 或变量集不存在",
                    "Referenced `datasource_id` or variable set not found",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_operation.create", "bank_operation")
            .with_project_id(Some(project.id))
            .with_target_id(created.id.to_string())
            .with_detail(json!({
                "key": created.key,
                "name": created.name,
                "set_slug": created.set_slug,
                "op_type": created.op_type,
                "is_write": created.is_write
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "operation": created }),
    ))
}

/// `GET /api/projects/{project_ref}/bank-operations/{op_id}` — `Viewer+`.
pub async fn get_bank_operation(
    ctx: &RequestContext,
    project_ref: &str,
    raw_op_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;
    let op_id = parse_uuid_param(raw_op_id, "操作 ID", "op_id")?;

    let op = sqlx::query_as::<_, BankOperationDto>(
        r#"
        SELECT
            o.id, o.project_id, o.set_id, s.slug AS set_slug, o.key, o.name, o.op_type, o.datasource_id,
            o.sql_text, o.redis_command, o.redis_args, o.http_config, o.capture_rules,
            o.timeout_ms, o.max_rows, o.is_write, o.description, o.created_at, o.updated_at
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.id = $1 AND o.project_id = $2 AND s.owner_user_id IS NULL
        "#,
    )
    .bind(op_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("数据银行操作不存在", "Bank operation not found"))?;

    Ok(json_response(StatusCode::OK, &json!({ "operation": op })))
}

/// `PATCH /api/projects/{project_ref}/bank-operations/{op_id}` — `Member+`.
pub async fn patch_bank_operation(
    ctx: &RequestContext,
    project_ref: &str,
    raw_op_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let op_id = parse_uuid_param(raw_op_id, "操作 ID", "op_id")?;

    let body: PatchBankOperationRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    // Peek `set_id` & `datasource_id` unlocked so parent locks are acquired BEFORE
    // `simmock_bank_operations FOR UPDATE`.
    let peek_op: Option<(Uuid, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT set_id, op_type, datasource_id FROM simmock_bank_operations WHERE id = $1 AND project_id = $2",
    )
    .bind(op_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((peek_set_id, peek_op_type, peek_ds_id)) = peek_op else {
        return Err(ServerError::not_found(
            "数据银行操作不存在",
            "Bank operation not found",
        ));
    };
    let (target_set_id, target_set_slug) = if body.set_id.is_some() || body.set_slug.is_some() {
        resolve_project_bank_set(&mut tx, project.id, body.set_id, body.set_slug.as_deref()).await?
    } else {
        resolve_project_bank_set(&mut tx, project.id, Some(peek_set_id), None).await?
    };
    let pre_op_type = match body.op_type {
        Some(ref ot) => validate_op_type(ot)?,
        None => validate_op_type(&peek_op_type)?,
    };
    let pre_ds_id = if let Some(ds_opt) = body.datasource_id {
        ds_opt
    } else if body.datasource_key.is_some() {
        resolve_operation_datasource_id(
            &mut tx,
            project.id,
            None,
            body.datasource_key.as_deref(),
        )
        .await?
    } else {
        peek_ds_id
    };
    if matches!(pre_op_type, "db_query" | "redis_cmd") {
        if let Some(ds_id) = pre_ds_id {
            let ds_exists: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_data_sources WHERE id = $1 AND project_id = $2 FOR SHARE",
            )
            .bind(ds_id)
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
            if ds_exists.is_none() {
                return Err(ServerError::not_found(
                    "指定的数据源不存在或不属于当前项目",
                    "Referenced `datasource_id` does not exist in this project",
                ));
            }
        }
    }

    let existing = sqlx::query_as::<_, BankOperationDto>(
        r#"
        SELECT
            o.id, o.project_id, o.set_id, s.slug AS set_slug, o.key, o.name, o.op_type, o.datasource_id,
            o.sql_text, o.redis_command, o.redis_args, o.http_config, o.capture_rules,
            o.timeout_ms, o.max_rows, o.is_write, o.description, o.created_at, o.updated_at
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.id = $1 AND o.project_id = $2 AND s.owner_user_id IS NULL
        FOR UPDATE OF o
        "#,
    )
    .bind(op_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("数据银行操作不存在", "Bank operation not found"))?;

    let key = match body.key {
        Some(ref k) => validate_bank_key(k, "操作 key", "Bank operation `key`")?,
        None => existing.key.clone(),
    };
    let name = match body.name {
        Some(ref n) => validate_nonempty_name(n, 120, "操作名称 name", "Bank operation `name`")?,
        None => existing.name.clone(),
    };
    let op_type = match body.op_type {
        Some(ref ot) => validate_op_type(ot)?,
        None => validate_op_type(&existing.op_type)?,
    };
    let datasource_id = if let Some(ds_opt) = body.datasource_id {
        ds_opt
    } else if body.datasource_key.is_some() {
        pre_ds_id
    } else {
        existing.datasource_id
    };
    if op_type != pre_op_type || datasource_id != pre_ds_id {
        return Err(ServerError::conflict(
            "操作绑定数据源发生并发变更，请重试",
            "Bank operation datasource binding changed concurrently; please retry",
        ));
    }
    let sql_text = match body.sql_text {
        Some(v) => v,
        None => existing.sql_text,
    };
    let redis_command = match body.redis_command {
        Some(v) => v,
        None => existing.redis_command,
    };
    let redis_args = match body.redis_args {
        Some(Some(args)) => Some(json!(args)),
        Some(None) => None,
        None => existing.redis_args,
    };
    let http_config = match body.http_config {
        Some(v) => v,
        None => existing.http_config,
    };
    let capture_rules = body.capture_rules.unwrap_or(existing.capture_rules);
    let timeout_ms = body.timeout_ms.unwrap_or(existing.timeout_ms);
    let max_rows = body.max_rows.unwrap_or(existing.max_rows);
    let is_write = body.is_write.unwrap_or(existing.is_write);
    let description = match body.description {
        Some(d) => {
            let trimmed = d.trim().to_string();
            validate_max_chars(
                &trimmed,
                500,
                "操作描述 description",
                "Bank operation `description`",
            )?;
            trimmed
        }
        None => existing.description,
    };

    let validated = validate_operation_fields(
        &mut tx,
        project.id,
        OperationFieldsInput {
            op_type,
            datasource_id,
            sql_text,
            redis_command,
            redis_args,
            http_config,
            capture_rules,
            timeout_ms,
            max_rows,
        },
    )
    .await?;

    if let Some(ds_id) = validated.datasource_id {
        ensure_caller_can_bind_datasource(&mut tx, &principal, &project, ds_id, is_write).await?;
    }

    let update_res = sqlx::query_as::<_, BankOperationDto>(
        r#"
        UPDATE simmock_bank_operations
        SET
            set_id = $1,
            key = $2,
            name = $3,
            op_type = $4,
            datasource_id = $5,
            sql_text = $6,
            redis_command = $7,
            redis_args = $8,
            http_config = $9,
            capture_rules = $10,
            timeout_ms = $11,
            max_rows = $12,
            is_write = $13,
            description = $14,
            updated_at = NOW()
        WHERE id = $15 AND project_id = $16
        RETURNING
            id, project_id, set_id, $17::text AS set_slug, key, name, op_type, datasource_id,
            sql_text, redis_command, redis_args, http_config, capture_rules,
            timeout_ms, max_rows, is_write, description, created_at, updated_at
        "#,
    )
    .bind(target_set_id)
    .bind(&key)
    .bind(&name)
    .bind(validated.op_type)
    .bind(validated.datasource_id)
    .bind(&validated.sql_text)
    .bind(&validated.redis_command)
    .bind(&validated.redis_args)
    .bind(&validated.http_config)
    .bind(&validated.capture_rules)
    .bind(validated.timeout_ms)
    .bind(validated.max_rows)
    .bind(is_write)
    .bind(&description)
    .bind(op_id)
    .bind(project.id)
    .bind(&target_set_slug)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "该变量集合内已存在相同 key 的操作",
                    "Bank operation key already exists in this variable set",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "关联的 datasource_id 或变量集不存在",
                    "Referenced `datasource_id` or variable set not found",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_operation.update", "bank_operation")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "key": updated.key,
                "name": updated.name,
                "set_slug": updated.set_slug,
                "op_type": updated.op_type,
                "is_write": updated.is_write
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "operation": updated }),
    ))
}

/// `DELETE /api/projects/{project_ref}/bank-operations/{op_id}` — `Member+`.
pub async fn delete_bank_operation(
    ctx: &RequestContext,
    project_ref: &str,
    raw_op_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let op_id = parse_uuid_param(raw_op_id, "操作 ID", "op_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    let deleted_key: Option<String> = sqlx::query_scalar(
        r#"
        DELETE FROM simmock_bank_operations
        WHERE id = $1 AND project_id = $2
        RETURNING key
        "#,
    )
    .bind(op_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(op_key) = deleted_key else {
        return Err(ServerError::not_found(
            "数据银行操作不存在",
            "Bank operation not found",
        ));
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "bank_operation.delete", "bank_operation")
            .with_project_id(Some(project.id))
            .with_target_id(op_id.to_string())
            .with_detail(json!({
                "deleted_operation_id": op_id,
                "key": op_key
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_operation_id": op_id
        }),
    ))
}

async fn ensure_caller_can_bind_datasource(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    principal: &crate::auth::AuthPrincipal,
    project: &crate::auth::ProjectRecord,
    ds_id: Uuid,
    is_write: bool,
) -> Result<(), ServerError> {
    let ds_row = sqlx::query_as::<_, DataSourceRow>(
        r#"
        SELECT
            id, project_id, key, name, scope, managed_by_server,
            db_type, host, port, database_name, username,
            secrets_ciphertext, description, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(ds_id)
    .bind(project.id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| {
        ServerError::not_found(
            "指定的数据源不存在或不属于当前项目",
            "Referenced `datasource_id` does not exist in this project",
        )
    })?;

    if ds_row.managed_by_server || ds_row.preset_id.is_some() {
        if is_write {
            return Err(ServerError::forbidden(
                "系统预设数据源仅支持只读操作，禁止配置或执行写入操作",
                "Server-managed preset datasources are strictly read-only; write operations are forbidden",
            ));
        }
        let _ = authorize_datasource_execution_conn(tx, principal, project, &ds_row).await?;
    }
    Ok(())
}

fn scrub_secret_list_from_error(mut err: ServerError, secrets: &[String]) -> ServerError {
    err.message_zh = scrub_text_with_secret_values(&err.message_zh, secrets);
    err.message_en = scrub_text_with_secret_values(&err.message_en, secrets);
    err
}

struct BankOpExecInput<'a> {
    op_key: &'a str,
    op_name: &'a str,
    op_type: &'a str,
    datasource_id: Option<Uuid>,
    sql_text: Option<&'a str>,
    redis_command: Option<&'a str>,
    redis_args: Option<&'a Value>,
    http_config: Option<&'a Value>,
    capture_rules_json: &'a Value,
    timeout_ms: i32,
    max_rows: i32,
    is_write: bool,
    variables: Option<&'a Map<String, Value>>,
    params: Option<&'a [Value]>,
}

async fn resolve_operation_datasource_id(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    project_id: Uuid,
    datasource_id: Option<Uuid>,
    datasource_key: Option<&str>,
) -> Result<Option<Uuid>, ServerError> {
    if let Some(id) = datasource_id {
        return Ok(Some(id));
    }
    let Some(key) = datasource_key.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_data_sources WHERE project_id = $1 AND key = $2 LIMIT 1",
    )
    .bind(project_id)
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?;
    let id = found.ok_or_else(|| {
        ServerError::not_found(
            format!("未找到 key 为 `{key}` 的数据源"),
            format!("Datasource with key `{key}` not found in this project"),
        )
    })?;
    Ok(Some(id))
}

fn is_non_idempotent_http_config(http_config: Option<&Value>) -> bool {
    http_config
        .and_then(|c| c.get("method"))
        .and_then(Value::as_str)
        .is_some_and(|m| {
            !matches!(
                m.trim().to_ascii_uppercase().as_str(),
                "GET" | "HEAD" | "OPTIONS"
            )
        })
}

fn compute_bank_write_op_hash(
    project_id: Uuid,
    user_id: Uuid,
    op: &BankOperationDto,
    body: &ExecuteBankOperationRequest,
) -> String {
    let payload = json!({
        "project_id": project_id,
        "user_id": user_id,
        "op_id": op.id,
        "op_key": op.key,
        "op_type": op.op_type,
        "sql_text": op.sql_text,
        "redis_command": op.redis_command,
        "redis_args": op.redis_args,
        "http_config": op.http_config,
        "is_write": op.is_write,
        "variables": body.variables,
        "params": body.params,
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    hex::encode(Sha256::digest(&bytes))
}

fn normalize_bank_op_payload(op_key: &str, op_type: &str, mut payload: Value) -> Value {
    let duration_ms = payload
        .get("duration_ms")
        .cloned()
        .unwrap_or_else(|| json!(0));
    let status_code = if op_type == "http_call" {
        payload.get("status_code").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let result_json = payload
        .get("result_json")
        .cloned()
        .unwrap_or(Value::Null);
    let result = if op_type == "http_call" {
        json!({
            "status_code": status_code,
            "final_url": payload.get("final_url").cloned().unwrap_or(Value::Null),
            "headers": payload.get("headers").cloned().unwrap_or_else(|| json!({})),
            "body": payload.get("body").cloned().unwrap_or(Value::Null),
        })
    } else {
        result_json.clone()
    };
    let captured_vars = payload
        .get("captured_vars")
        .cloned()
        .unwrap_or_else(|| json!({}));

    if let Some(obj) = payload.as_object_mut() {
        obj.entry("operation_key".to_string())
            .or_insert_with(|| Value::String(op_key.to_string()));
        obj.entry("op_type".to_string())
            .or_insert_with(|| Value::String(op_type.to_string()));
        obj.entry("duration_ms".to_string()).or_insert(duration_ms);
        obj.insert("status_code".to_string(), status_code);
        obj.insert("result".to_string(), result);
        obj.entry("result_json".to_string()).or_insert(result_json);
        obj.insert("capture".to_string(), captured_vars.clone());
        obj.entry("captured_vars".to_string())
            .or_insert(captured_vars);
        obj.entry("captured_mutations".to_string())
            .or_insert_with(|| json!([]));
        obj.entry("write_preview".to_string()).or_insert_with(|| {
            json!({
                "needs_confirmation": false,
                "confirm_token": null,
                "confirm_expires_at": null,
                "preview_sql": null,
                "estimated_rows": null
            })
        });
    }
    payload
}

async fn run_bank_operation_core(
    ctx: &RequestContext,
    principal: &crate::auth::AuthPrincipal,
    project: &crate::auth::ProjectRecord,
    input: BankOpExecInput<'_>,
) -> Result<(Value, Vec<String>), ServerError> {
    let resolved_ctx = crate::bank::resolve_context_secrets_for_principal(
        &ctx.state.pool,
        &ctx.state.config.master_key,
        principal,
        project,
        true,
        None,
    )
    .await?;
    let mut vars_map = resolved_ctx.vars_map;
    let env_map = resolved_ctx.env_map;
    let secret_plaintexts = resolved_ctx.secret_values;

    if let Some(override_vars) = input.variables {
        for (k, v) in override_vars {
            vars_map.insert(k.clone(), v.clone());
        }
    }

    let mut root = Map::new();
    for (k, v) in &vars_map {
        if k != "vars" && k != "env" {
            root.insert(k.clone(), v.clone());
        }
    }
    root.insert("env".to_string(), Value::Object(env_map));
    root.insert("vars".to_string(), Value::Object(vars_map));
    let raw_template_ctx = Value::Object(root);
    let template_ctx = {
        let mut expand_engine = simmock_template::TemplateEngine::new();
        expand_engine
            .expand_context_vars(&raw_template_ctx, simmock_template::VarExpandOptions::default())
            .map_err(|err| {
                let mapped = map_core_error(err, None);
                scrub_secret_list_from_error(mapped, &secret_plaintexts)
            })?
    };
    let explicit_params = input.params.map(|p| p.to_vec()).unwrap_or_default();
    let capture_rules = parse_capture_rules(input.capture_rules_json)?;

    let mut response_payload = match input.op_type {
        "db_query" | "redis_cmd" => {
            let ds_id = input.datasource_id.ok_or_else(|| {
                ServerError::validation_failed(
                    "数据银行操作未绑定数据源",
                    "Bank operation is missing a bound datasource_id",
                )
            })?;
            let ds_row = sqlx::query_as::<_, DataSourceRow>(
                r#"
                SELECT
                    id, project_id, key, name, scope, managed_by_server,
                    db_type, host, port, database_name, username,
                    secrets_ciphertext, description, preset_id, is_enabled
                FROM simmock_data_sources
                WHERE id = $1 AND project_id = $2
                "#,
            )
            .bind(ds_id)
            .bind(project.id)
            .fetch_optional(&ctx.state.pool)
            .await?
            .ok_or_else(|| {
                ServerError::not_found("绑定的数据源不存在", "Bound datasource not found")
            })?;

            if input.is_write && (ds_row.managed_by_server || ds_row.preset_id.is_some()) {
                return Err(ServerError::forbidden(
                    "系统预设数据源仅支持只读操作，禁止执行写入操作",
                    "Server-managed preset datasources are strictly read-only; write operations are forbidden",
                ));
            }

            let auth_ds =
                authorize_datasource_execution(&ctx.state.pool, principal, project, &ds_row)
                    .await?;

            let op_type = if input.op_type == "db_query" {
                BankOperationType::DbQuery
            } else {
                BankOperationType::RedisCmd
            };
            let redis_args = input.redis_args.and_then(|v| {
                v.as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
            });

            let op_spec = BankOperationSpec {
                key: input.op_key.to_string(),
                name: input.op_name.to_string(),
                op_type,
                datasource_key: auth_ds.spec.key.clone(),
                sql_text: input.sql_text.map(str::to_owned),
                redis_command: input.redis_command.map(str::to_owned),
                redis_args,
                http_config: None,
                timeout_ms: u64::try_from(input.timeout_ms).unwrap_or(5_000),
                max_rows: u32::try_from(input.max_rows).ok(),
                is_write: input.is_write,
                capture_rules,
            };

            let result = ctx
                .state
                .bank_manager
                .execute_operation(&auth_ds.spec, &op_spec, &template_ctx, &explicit_params)
                .await
                .map_err(|err| {
                    let mapped = map_core_error(err, auth_ds.preset_redactions.as_ref());
                    scrub_secret_list_from_error(mapped, &secret_plaintexts)
                })?;

            serde_json::to_value(&result).map_err(|_| ServerError::internal_error())?
        }
        "http_call" => {
            let http_cfg = input.http_config.ok_or_else(|| {
                ServerError::validation_failed(
                    "http_call 操作缺少 http_config",
                    "`http_call` operation is missing `http_config`",
                )
            })?;
            let timeout_ms = u64::try_from(input.timeout_ms).unwrap_or(5_000);
            execute_http_bank_call(
                Arc::clone(&ctx.state.outbound_policy),
                input.op_key,
                http_cfg,
                &capture_rules,
                timeout_ms,
                &template_ctx,
            )
            .await
            .map_err(|err| scrub_secret_list_from_error(err, &secret_plaintexts))?
        }
        _ => return Err(ServerError::internal_error()),
    };

    response_payload = normalize_bank_op_payload(input.op_key, input.op_type, response_payload);
    scrub_json_with_secret_values(&mut response_payload, &secret_plaintexts);
    Ok((response_payload, secret_plaintexts))
}

/// `POST /api/projects/{project_ref}/bank-operations/{op_id}/execute` — `Member+`.
pub async fn execute_bank_operation(
    ctx: &RequestContext,
    project_ref: &str,
    raw_op_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;
    let op_id = parse_uuid_param(raw_op_id, "操作 ID", "op_id")?;

    let body: ExecuteBankOperationRequest = if ctx.body.is_empty() {
        ExecuteBankOperationRequest::default()
    } else {
        ctx.parse_json()?
    };
    let override_set_slug = match body
        .target_set_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(validate_lookup_bank_set_slug(raw)?),
        None => None,
    };

    let op = sqlx::query_as::<_, BankOperationDto>(
        r#"
        SELECT
            o.id, o.project_id, o.set_id, s.slug AS set_slug, o.key, o.name, o.op_type, o.datasource_id,
            o.sql_text, o.redis_command, o.redis_args, o.http_config, o.capture_rules,
            o.timeout_ms, o.max_rows, o.is_write, o.description, o.created_at, o.updated_at
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.id = $1 AND o.project_id = $2 AND s.owner_user_id IS NULL
        "#,
    )
    .bind(op_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("数据银行操作不存在", "Bank operation not found"))?;

    // Pre-validate capture rules before executing the operation.
    let _ = parse_capture_rules(&op.capture_rules)?;

    // Two-hop write confirmation for write SQL/Redis or non-idempotent HTTP calls.
    let needs_write_confirm =
        op.is_write || (op.op_type == "http_call" && is_non_idempotent_http_config(op.http_config.as_ref()));
    if needs_write_confirm {
        let op_hash = compute_bank_write_op_hash(project.id, principal.actor_id(), &op, &body);
        match body
            .confirm_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => {
                let token = crate::ai::actions::generate_confirm_token();
                let token_digest = hex::encode(Sha256::digest(token.as_bytes()));
                let expires_at = Utc::now() + chrono::Duration::minutes(5);
                let binding = json!({
                    "kind": "bank_op_write",
                    "user_id": principal.actor_id().to_string(),
                    "project_id": project.id.to_string(),
                    "op_id": op.id.to_string(),
                    "op_hash": op_hash,
                });
                let mut tx = ctx.state.pool.begin().await?;
                sqlx::query("DELETE FROM simmock_confirm_token_bindings WHERE expires_at <= NOW()")
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    "DELETE FROM simmock_confirm_token_uses WHERE consumed_at < NOW() - INTERVAL '1 day'",
                )
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "INSERT INTO simmock_confirm_token_bindings (token_digest, versions_json, expires_at) VALUES ($1, $2, $3)",
                )
                .bind(&token_digest)
                .bind(&binding)
                .bind(expires_at)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;

                let resolved_for_scrub = crate::bank::resolve_context_secrets_for_principal(
                    &ctx.state.pool,
                    &ctx.state.config.master_key,
                    &principal,
                    &project,
                    false,
                    None,
                )
                .await?;
                let preview_sql = op.sql_text.as_deref().map(|s| {
                    scrub_text_with_secret_values(s, &resolved_for_scrub.secret_values)
                });
                let expires_rfc3339 = expires_at.to_rfc3339();
                return Ok(json_response(
                    StatusCode::OK,
                    &json!({
                        "preview_only": true,
                        "needs_confirmation": true,
                        "confirm_token": token,
                        "confirm_expires_at": expires_rfc3339,
                        "operation_key": op.key,
                        "op_type": op.op_type,
                        "duration_ms": 0,
                        "status_code": null,
                        "result": null,
                        "result_json": null,
                        "capture": {},
                        "captured_vars": {},
                        "captured_mutations": [],
                        "write_preview": {
                            "needs_confirmation": true,
                            "confirm_token": token,
                            "confirm_expires_at": expires_rfc3339,
                            "preview_sql": preview_sql,
                            "estimated_rows": null
                        }
                    }),
                ));
            }
            Some(raw_token) => {
                let token_digest = hex::encode(Sha256::digest(raw_token.as_bytes()));
                let mut tx = ctx.state.pool.begin().await?;
                let binding_row: Option<(Value, DateTime<Utc>)> = sqlx::query_as(
                    "SELECT versions_json, expires_at FROM simmock_confirm_token_bindings WHERE token_digest = $1 FOR UPDATE",
                )
                .bind(&token_digest)
                .fetch_optional(&mut *tx)
                .await?;
                let Some((versions_json, expires_at)) = binding_row else {
                    return Err(ServerError::new(
                        StatusCode::CONFLICT,
                        "server.confirm_token_invalid",
                        "确认票据无效或已过期",
                        "Invalid or unknown confirmation token",
                    ));
                };
                if expires_at <= Utc::now() {
                    return Err(ServerError::new(
                        StatusCode::CONFLICT,
                        "server.confirm_token_expired",
                        "确认票据已过期，请重新预览",
                        "Confirmation token expired; re-preview before confirming",
                    ));
                }
                let matches = versions_json.get("kind").and_then(Value::as_str)
                    == Some("bank_op_write")
                    && versions_json.get("user_id").and_then(Value::as_str)
                        == Some(principal.actor_id().to_string().as_str())
                    && versions_json.get("project_id").and_then(Value::as_str)
                        == Some(project.id.to_string().as_str())
                    && versions_json.get("op_id").and_then(Value::as_str)
                        == Some(op.id.to_string().as_str())
                    && versions_json.get("op_hash").and_then(Value::as_str)
                        == Some(op_hash.as_str());
                if !matches {
                    return Err(ServerError::new(
                        StatusCode::CONFLICT,
                        "server.confirm_token_mismatch",
                        "确认票据与当前操作参数或用户不匹配",
                        "Confirmation token does not match this operation or caller",
                    ));
                }
                let claimed = sqlx::query(
                    "INSERT INTO simmock_confirm_token_uses (token) VALUES ($1) ON CONFLICT (token) DO NOTHING",
                )
                .bind(&token_digest)
                .execute(&mut *tx)
                .await?;
                if claimed.rows_affected() != 1 {
                    return Err(ServerError::new(
                        StatusCode::CONFLICT,
                        "server.confirm_token_already_used",
                        "确认票据已被消费，禁止重放执行",
                        "Confirmation token has already been consumed; replay denied",
                    ));
                }
                tx.commit().await?;
            }
        }
    }

    let (mut response_payload, _secret_plaintexts) = run_bank_operation_core(
        ctx,
        &principal,
        &project,
        BankOpExecInput {
            op_key: &op.key,
            op_name: &op.name,
            op_type: &op.op_type,
            datasource_id: op.datasource_id,
            sql_text: op.sql_text.as_deref(),
            redis_command: op.redis_command.as_deref(),
            redis_args: op.redis_args.as_ref(),
            http_config: op.http_config.as_ref(),
            capture_rules_json: &op.capture_rules,
            timeout_ms: op.timeout_ms,
            max_rows: op.max_rows,
            is_write: op.is_write,
            variables: body.variables.as_ref(),
            params: body.params.as_deref(),
        },
    )
    .await?;

    let mut written_keys: Vec<String> = Vec::new();
    let write_requested = body.write_project_vars || body.target_var.is_some();
    if write_requested {
        let result_json = response_payload
            .get("result_json")
            .cloned()
            .unwrap_or(Value::Null);
        let target_var = body
            .target_var
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let raw_rules = parse_raw_capture_rules(&op.capture_rules);
        let mut writes: Vec<(String, String, String)> = Vec::new();
        let mut pre_skipped: Vec<Value> = Vec::new();
        for rule in &raw_rules {
            if let Some(tv) = target_var {
                if rule.var != tv {
                    continue;
                }
            }
            let dest_slug = override_set_slug
                .as_deref()
                .or(rule.target_set_slug.as_deref())
                .unwrap_or(&op.set_slug)
                .to_string();
            let value = match evaluate_capture_rule(rule, &result_json) {
                Ok(Some(v)) => v,
                Ok(None) => continue,
                Err(err) => {
                    pre_skipped.push(json!({
                        "name": rule.var,
                        "set_slug": dest_slug,
                        "reason": format!("捕获规则执行失败：{}", err.message_zh),
                    }));
                    continue;
                }
            };
            let Some(serialized) = serialize_capture_value(&value) else {
                continue;
            };
            if let Some(pos) = writes
                .iter()
                .position(|(name, _, slug)| name == &rule.var && slug == &dest_slug)
            {
                writes[pos] = (rule.var.clone(), serialized, dest_slug);
            } else {
                writes.push((rule.var.clone(), serialized, dest_slug));
            }
        }
        let (written_map, mut skipped_list) =
            write_captured_vars_to_bank(&ctx.state.pool, project.id, &writes).await?;
        skipped_list.extend(pre_skipped);
        written_keys = written_map.keys().cloned().collect();
        let wrote_any = !written_map.is_empty();
        if let Some(obj) = response_payload.as_object_mut() {
            obj.insert("written_vars".to_string(), Value::Object(written_map));
            obj.insert("skipped_vars".to_string(), Value::Array(skipped_list));
        }
        if wrote_any {
            ctx.state.invalidate_gateway_cache(project.id).await;
        }
    }

    record_audit_log(
        &ctx.state.pool,
        AuditLogEntry::from_principal(&principal, "bank_operation.execute", "bank_operation")
            .with_project_id(Some(project.id))
            .with_target_id(op.id.to_string())
            .with_detail(json!({
                "key": op.key,
                "set_slug": op.set_slug,
                "op_type": op.op_type,
                "datasource_id": op.datasource_id,
                "is_write": op.is_write,
                "written_vars": written_keys
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(json_response(StatusCode::OK, &response_payload))
}

#[derive(Debug, Deserialize)]
struct TestJsonPathRequest {
    sample: Value,
    path: String,
    #[serde(default)]
    regex: Option<String>,
}

/// `POST /api/projects/{project_ref}/bank-jsonpath-test` — evaluates JSONPath + optional regex (`Viewer+`).
pub async fn test_jsonpath(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let body: TestJsonPathRequest = ctx.parse_json()?;
    let doc = match body.sample {
        Value::String(ref raw) => serde_json::from_str::<Value>(raw).unwrap_or(Value::String(raw.clone())),
        other => other,
    };

    let result = eval_jsonpath(&doc, &body.path).map_err(|err| map_core_error(err, None))?;
    let mut values: Vec<Value> = match result {
        JsonPathResult::Absent => Vec::new(),
        JsonPathResult::Present(cow) => match cow.into_owned() {
            Value::Array(items) => items,
            single => vec![single],
        },
    };

    if let Some(ref pattern) = body.regex {
        let trimmed = pattern.trim();
        if !trimmed.is_empty() {
            let re = compile_linear_regex(trimmed).map_err(|err| map_core_error(err, None))?;
            values = values
                .into_iter()
                .filter_map(|val| {
                    let s = match &val {
                        Value::String(s) => s.clone(),
                        Value::Null => return None,
                        other => other.to_string(),
                    };
                    re.captures(&s).map(|caps| {
                        let matched = caps
                            .get(1)
                            .or_else(|| caps.get(0))
                            .map(|m| m.as_str().to_string())
                            .unwrap_or_default();
                        Value::String(matched)
                    })
                })
                .collect();
        }
    }

    Ok(json_response(StatusCode::OK, &json!({ "values": values })))
}

#[derive(Debug, Deserialize)]
struct PreviewBankOperationRequest {
    op_type: String,
    #[serde(default)]
    datasource_id: Option<Uuid>,
    #[serde(default)]
    datasource_key: Option<String>,
    #[serde(default)]
    sql_text: Option<String>,
    #[serde(default)]
    redis_command: Option<String>,
    #[serde(default)]
    redis_args: Option<Value>,
    #[serde(default)]
    http_config: Option<Value>,
    #[serde(default)]
    http_method: Option<String>,
    #[serde(default)]
    http_url: Option<String>,
    #[serde(default)]
    http_headers: Option<Value>,
    #[serde(default)]
    http_body: Option<Value>,
    #[serde(default)]
    capture_rules: Option<Value>,
    #[serde(default)]
    timeout_ms: Option<i32>,
    #[serde(default)]
    max_rows: Option<i32>,
    #[serde(default)]
    is_write: bool,
    #[serde(default)]
    op_name: Option<String>,
    #[serde(default)]
    variables: Option<Map<String, Value>>,
    #[serde(default)]
    params: Option<Vec<Value>>,
}

/// `POST /api/projects/{project_ref}/bank-operations/preview` — executes an unsaved read-only draft (`Member+`).
pub async fn preview_bank_operation(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: PreviewBankOperationRequest = ctx.parse_json()?;
    if body.is_write {
        return Err(ServerError::forbidden(
            "预览接口仅允许只读操作，请先保存后再执行写入",
            "Preview endpoint only permits read-only operations; save the operation before executing writes",
        ));
    }

    let raw_op_type = if body.op_type.trim().eq_ignore_ascii_case("http_request") {
        "http_call"
    } else {
        body.op_type.as_str()
    };
    let op_type = validate_op_type(raw_op_type)?;
    let timeout_ms = body.timeout_ms.unwrap_or(5_000);
    if timeout_ms <= 0 || timeout_ms > 120_000 {
        return Err(ServerError::validation_failed(
            "超时时间 timeout_ms 必须在 1 到 120000 毫秒之间",
            "`timeout_ms` must be between 1 and 120000 ms",
        ));
    }
    let max_rows = body.max_rows.unwrap_or(100).max(1);
    let capture_rules_json = body.capture_rules.unwrap_or_else(|| json!([]));

    let resolved_ds_id = if body.datasource_id.is_some() {
        body.datasource_id
    } else if body.datasource_key.is_some() {
        let mut tx = ctx.state.pool.begin().await?;
        let id = resolve_operation_datasource_id(
            &mut tx,
            project.id,
            None,
            body.datasource_key.as_deref(),
        )
        .await?;
        tx.commit().await?;
        id
    } else {
        None
    };

    let synthesized_http_config = if body.http_config.is_some() {
        body.http_config
    } else if op_type == "http_call" {
        let mut cfg = Map::new();
        cfg.insert(
            "method".to_string(),
            Value::String(
                body.http_method
                    .unwrap_or_else(|| "GET".to_string())
                    .trim()
                    .to_ascii_uppercase(),
            ),
        );
        cfg.insert(
            "url".to_string(),
            Value::String(body.http_url.unwrap_or_default()),
        );
        if let Some(h) = body.http_headers {
            cfg.insert("headers".to_string(), h);
        }
        if let Some(b) = body.http_body {
            cfg.insert("body".to_string(), b);
        }
        Some(Value::Object(cfg))
    } else {
        None
    };

    if let Some(ref cfg) = synthesized_http_config {
        validate_http_config(cfg)?;
        if op_type == "http_call" {
            let method = cfg
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .trim()
                .to_ascii_uppercase();
            if !matches!(method.as_str(), "GET" | "HEAD") {
                return Err(ServerError::validation_failed(
                    format!("预览接口的 HTTP 调用仅允许 GET 或 HEAD 方法（当前为 `{method}`）"),
                    format!("Preview endpoint only permits GET or HEAD HTTP methods (got `{method}`)"),
                ));
            }
        }
    }

    let op_name = body
        .op_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("preview_draft");

    let (payload, _secret_plaintexts) = run_bank_operation_core(
        ctx,
        &principal,
        &project,
        BankOpExecInput {
            op_key: "preview_draft",
            op_name,
            op_type,
            datasource_id: resolved_ds_id,
            sql_text: body.sql_text.as_deref(),
            redis_command: body.redis_command.as_deref(),
            redis_args: body.redis_args.as_ref(),
            http_config: synthesized_http_config.as_ref(),
            capture_rules_json: &capture_rules_json,
            timeout_ms,
            max_rows,
            is_write: false,
            variables: body.variables.as_ref(),
            params: body.params.as_deref(),
        },
    )
    .await?;

    record_audit_log(
        &ctx.state.pool,
        AuditLogEntry::from_principal(&principal, "bank_operation.preview", "bank_operation")
            .with_project_id(Some(project.id))
            .with_detail(json!({
                "op_key": "preview_draft",
                "op_name": op_name,
                "op_type": op_type,
                "datasource_id": body.datasource_id
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(json_response(StatusCode::OK, &payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_req(name: &str, value: Option<&str>) -> CreateBankVariableRequest {
        CreateBankVariableRequest {
            key: None,
            name: name.to_string(),
            set_id: None,
            set_slug: None,
            scope: Some("global".to_string()),
            api_id: None,
            value: value.map(str::to_string),
            is_secret: Some(false),
            source: Some("manual".to_string()),
            description: Some(String::new()),
        }
    }

    #[test]
    fn prepare_batch_bank_variables_rejects_empty_and_over_limit() {
        let (status, _) = prepare_batch_bank_variables(None, None, vec![]).expect_err("empty must fail");
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let too_many: Vec<_> = (0..=MAX_BATCH_BANK_VARS)
            .map(|i| mk_req(&format!("v_{i}"), Some("ok")))
            .collect();
        let (status, _) = prepare_batch_bank_variables(None, None, too_many).expect_err("over limit must fail");
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn prepare_batch_bank_variables_detects_duplicates_and_oversized_values() {
        let (status, payload) = prepare_batch_bank_variables(
            None,
            None,
            vec![mk_req("alpha", Some("1")), mk_req("alpha", Some("2"))],
        )
        .expect_err("duplicate in batch must fail");
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(payload["errors"][0]["index"], 1);
        assert_eq!(payload["errors"][0]["code"], "conflict");

        let oversized = "中".repeat(22_000); // 66,000 UTF-8 bytes > 65,535
        let (status2, payload2) =
            prepare_batch_bank_variables(None, None, vec![mk_req("big_val", Some(&oversized))])
                .expect_err("oversized utf-8 value must fail");
        assert_eq!(status2, StatusCode::BAD_REQUEST);
        assert_eq!(payload2["errors"][0]["field"], "value");
    }

    #[test]
    fn prepare_batch_bank_variables_accepts_valid_rows_with_templates() {
        let rows = prepare_batch_bank_variables(
            None,
            None,
            vec![
                mk_req("host", Some("https://api.example.com")),
                mk_req("trace_id", Some("${faker.uuid()}")),
            ],
        )
        .expect("valid batch passes");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].key, "trace_id");
    }
}
