use std::collections::{BTreeMap, BTreeSet, HashMap};

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use simmock_protocol::{
    bank_datasource_canonical_sha256, bank_set_canonical_sha256, builtin_global_set_spec,
    compute_personal_sync_plan, environment_canonical_sha256, sanitize_personal_space_for_sync,
    saved_request_canonical_sha256, validate_bank_set_slug, validate_personal_space_json_secrets,
    validate_personal_space_secrets, BankOperationSpec, BankOperationType, BankSpec,
    BankVariableSetSpec, BankVariableSpec, DataSourceSpec, EnvironmentScope, EnvironmentSpec,
    PersonalChange, PersonalSpaceEnvelope, ProtocolKind, SavedRequestSpec, SyncAction,
    SyncConflictStatus, SyncEntityKind, SyncItemDiff, SyncPlan,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConflictStrategy {
    Fail,
    PreferLocal,
    ForceLocal,
    PreferRemote,
}

impl ConflictStrategy {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Fail => "fail",
            Self::PreferLocal => "prefer_local",
            Self::ForceLocal => "force_local",
            Self::PreferRemote => "prefer_remote",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolutionChoice {
    Local,
    Remote,
}

const TOMBSTONE_HASH: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

enum ParsedPersonalPushBody {
    Full(ParsedPersonalPushRequest),
    Incremental(ParsedPersonalIncrementalRequest),
}

struct ParsedPersonalIncrementalRequest {
    base_revision: Option<i64>,
    base_hashes: Option<BTreeMap<String, String>>,
    upserts: Vec<PersonalChange>,
    deletes: Vec<String>,
    conflict_strategy: ConflictStrategy,
    force_full_replace: bool,
    confirm_replace: bool,
    confirm_deletes: bool,
}

struct ParsedPersonalPushRequest {
    space_val: Value,
    base_hashes: Option<BTreeMap<String, String>>,
    conflict_strategy: ConflictStrategy,
    resolutions: BTreeMap<String, ResolutionChoice>,
    expected_revision: Option<String>,
    confirm_replace: bool,
    confirm_deletes: bool,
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
    description: String,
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
    description: String,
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
    ConfirmDeletes {
        pending_delete_keys: Vec<String>,
        plan: Box<SyncPlan>,
    },
    Applied {
        space: PersonalSpaceEnvelope,
        base_hashes: BTreeMap<String, String>,
        revision: i64,
        deleted_entity_keys: Vec<String>,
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

fn validate_personal_json_secrets(raw: &Value) -> Result<(), ServerError> {
    validate_personal_space_json_secrets(raw).map_err(map_protocol_err)
}

fn parse_optional_bool(obj: &serde_json::Map<String, Value>, field: &str) -> Result<bool, ServerError> {
    match obj.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(ServerError::validation_failed(
            format!("{field} 必须为布尔值"),
            format!("`{field}` must be a boolean"),
        )),
    }
}

fn parse_optional_i64(
    obj: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<i64>, ServerError> {
    match obj.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_i64().map(Some).ok_or_else(|| {
            ServerError::validation_failed(
                format!("{field} 必须为整数"),
                format!("`{field}` must be an integer"),
            )
        }),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed.parse::<i64>().map(Some).map_err(|_| {
                ServerError::validation_failed(
                    format!("{field} 必须为整数"),
                    format!("`{field}` must be an integer"),
                )
            })
        }
        Some(_) => Err(ServerError::validation_failed(
            format!("{field} 必须为整数"),
            format!("`{field}` must be an integer"),
        )),
    }
}

fn parse_conflict_strategy_field(
    obj: &serde_json::Map<String, Value>,
) -> Result<ConflictStrategy, ServerError> {
    match obj.get("conflict_strategy") {
        None | Some(Value::Null) => Ok(ConflictStrategy::Fail),
        Some(val) => {
            let s = val.as_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "conflict_strategy 必须为字符串",
                    "`conflict_strategy` must be a string",
                )
            })?;
            match s.trim().to_ascii_lowercase().as_str() {
                "fail" => Ok(ConflictStrategy::Fail),
                "local" | "prefer_local" => Ok(ConflictStrategy::PreferLocal),
                "force_local" => Ok(ConflictStrategy::ForceLocal),
                "remote" | "prefer_remote" => Ok(ConflictStrategy::PreferRemote),
                _ => Err(ServerError::validation_failed(
                    "conflict_strategy 仅支持 fail、local、force_local、prefer_local、remote 或 prefer_remote",
                    "`conflict_strategy` must be one of fail, local, force_local, prefer_local, remote, or prefer_remote",
                )),
            }
        }
    }
}

fn parse_base_hashes_field(
    obj: &serde_json::Map<String, Value>,
) -> Result<Option<BTreeMap<String, String>>, ServerError> {
    match obj.get("base_hashes") {
        None | Some(Value::Null) => match obj.get("plan") {
            None | Some(Value::Null) => Ok(None),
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
                Ok(Some(derived))
            }
        },
        Some(val) => serde_json::from_value::<BTreeMap<String, String>>(val.clone())
            .map(Some)
            .map_err(|_| {
                ServerError::validation_failed(
                    "base_hashes 必须为字符串键值映射",
                    "`base_hashes` must be a string-to-string map",
                )
            }),
    }
}

fn parse_personal_push_body(raw: Value) -> Result<ParsedPersonalPushBody, ServerError> {
    let Some(obj) = raw.as_object() else {
        return Err(ServerError::bad_request(
            "个人空间同步请求体必须为 JSON 对象",
            "Personal space sync push request body must be a JSON object",
        ));
    };

    let has_incremental = obj.contains_key("upserts") || obj.contains_key("deletes");
    let has_space = obj.get("space").is_some_and(Value::is_object);
    if has_incremental && !has_space {
        let upserts = match obj.get("upserts") {
            None | Some(Value::Null) => Vec::new(),
            Some(v) => serde_json::from_value::<Vec<PersonalChange>>(v.clone()).map_err(|_| {
                ServerError::validation_failed(
                    "upserts 必须为 { entity_key, payload } 对象数组",
                    "`upserts` must be an array of `{ entity_key, payload }` objects",
                )
            })?,
        };
        let deletes = match obj.get("deletes") {
            None | Some(Value::Null) => Vec::new(),
            Some(v) => serde_json::from_value::<Vec<String>>(v.clone()).map_err(|_| {
                ServerError::validation_failed(
                    "deletes 必须为字符串数组",
                    "`deletes` must be an array of strings",
                )
            })?,
        };
        let base_revision = parse_optional_i64(obj, "base_revision")?;
        let base_hashes = parse_base_hashes_field(obj)?;
        let conflict_strategy = parse_conflict_strategy_field(obj)?;
        let force_full_replace = parse_optional_bool(obj, "force_full_replace")?;
        let confirm_replace = parse_optional_bool(obj, "confirm_replace")?;
        let confirm_deletes = parse_optional_bool(obj, "confirm_deletes")?;

        return Ok(ParsedPersonalPushBody::Incremental(
            ParsedPersonalIncrementalRequest {
                base_revision,
                base_hashes,
                upserts,
                deletes,
                conflict_strategy,
                force_full_replace,
                confirm_replace,
                confirm_deletes,
            },
        ));
    }

    let Some(space_val) = obj.get("space").filter(|v| v.is_object()).cloned() else {
        return Err(ServerError::bad_request(
            "个人空间同步请求体缺少有效的 `space` 对象或增量 `upserts`/`deletes` 字段",
            "Personal space sync push request body is missing a valid `space` object or incremental `upserts`/`deletes` fields",
        ));
    };

    let base_hashes = parse_base_hashes_field(obj)?;
    let conflict_strategy = parse_conflict_strategy_field(obj)?;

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
        Some(Value::Number(n)) => n.as_i64().map(|v| v.to_string()),
        Some(val) => {
            let s = val.as_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "expected_revision 必须为整数或字符串",
                    "`expected_revision` must be an integer or string",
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

    let confirm_replace = parse_optional_bool(obj, "confirm_replace")?;
    let confirm_deletes = parse_optional_bool(obj, "confirm_deletes")?;

    Ok(ParsedPersonalPushBody::Full(ParsedPersonalPushRequest {
        space_val,
        base_hashes,
        conflict_strategy,
        resolutions,
        expected_revision,
        confirm_replace,
        confirm_deletes,
    }))
}

fn normalize_personal_space(space: &mut PersonalSpaceEnvelope) {
    sanitize_personal_space_for_sync(space);
    // Personal `scope='local'` environments stay strictly local and are never persisted or synced.
    space
        .environments
        .retain(|env| env.scope == EnvironmentScope::Server);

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
    let global_tpl = builtin_global_set_spec();
    sqlx::query(
        r#"
        INSERT INTO simmock_bank_variable_sets (
            project_id, owner_user_id, slug, name, description, is_builtin, sort_order
        )
        VALUES (NULL, $1, $2, $3, $4, TRUE, 0)
        ON CONFLICT (owner_user_id, slug) WHERE owner_user_id IS NOT NULL DO NOTHING
        "#,
    )
    .bind(owner_user_id)
    .bind(&global_tpl.slug)
    .bind(&global_tpl.name)
    .bind(&global_tpl.description)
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

async fn current_personal_revision_seq(
    conn: &mut PgConnection,
    owner_user_id: Uuid,
) -> Result<i64, ServerError> {
    let seq: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(seq) FROM simmock_personal_sync_revisions WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(seq.unwrap_or(0))
}

async fn load_deleted_entity_keys(
    conn: &mut PgConnection,
    owner_user_id: Uuid,
) -> Result<Vec<String>, ServerError> {
    let keys: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT entity_key
        FROM simmock_personal_sync_revisions
        WHERE owner_user_id = $1
          AND deleted_at IS NOT NULL
          AND deleted_at >= NOW() - INTERVAL '30 days'
        ORDER BY seq ASC NULLS LAST, entity_key ASC
        "#,
    )
    .bind(owner_user_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(keys)
}

#[derive(Debug, FromRow)]
struct PersonalRevisionState {
    canonical_hash: String,
    deleted_at: Option<DateTime<Utc>>,
    seq: Option<i64>,
}

async fn load_revision_state(
    conn: &mut PgConnection,
    owner_user_id: Uuid,
    kind_str: &str,
    entity_key: &str,
) -> Result<Option<PersonalRevisionState>, ServerError> {
    let row = sqlx::query_as::<_, PersonalRevisionState>(
        r#"
        SELECT canonical_hash, deleted_at, seq
        FROM simmock_personal_sync_revisions
        WHERE owner_user_id = $1 AND entity_kind = $2 AND entity_key = $3
        "#,
    )
    .bind(owner_user_id)
    .bind(kind_str)
    .bind(entity_key)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row)
}

async fn upsert_personal_revision_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner_user_id: Uuid,
    kind_str: &str,
    entity_key: &str,
    hash: &str,
) -> Result<(), sqlx::Error> {
    let existing = sqlx::query_as::<_, (Uuid, String, Option<DateTime<Utc>>)>(
        r#"
        SELECT id, canonical_hash, deleted_at
        FROM simmock_personal_sync_revisions
        WHERE owner_user_id = $1 AND entity_kind = $2 AND entity_key = $3
        FOR UPDATE
        "#,
    )
    .bind(owner_user_id)
    .bind(kind_str)
    .bind(entity_key)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some((rev_id, old_hash, old_deleted_at)) = existing {
        if old_deleted_at.is_none() && old_hash == hash {
            return Ok(());
        }
        let next_seq: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM simmock_personal_sync_revisions WHERE owner_user_id = $1",
        )
        .bind(owner_user_id)
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query(
            r#"
            UPDATE simmock_personal_sync_revisions
            SET canonical_hash = $1,
                revision_no = revision_no + 1,
                deleted_at = NULL,
                seq = $2,
                updated_at = NOW()
            WHERE id = $3 AND owner_user_id = $4
            "#,
        )
        .bind(hash)
        .bind(next_seq)
        .bind(rev_id)
        .bind(owner_user_id)
        .execute(&mut **tx)
        .await?;
    } else {
        let next_seq: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM simmock_personal_sync_revisions WHERE owner_user_id = $1",
        )
        .bind(owner_user_id)
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query(
            r#"
            INSERT INTO simmock_personal_sync_revisions (
                owner_user_id, entity_kind, entity_key, canonical_hash, revision_no, deleted_at, seq
            )
            VALUES ($1, $2, $3, $4, 1, NULL, $5)
            "#,
        )
        .bind(owner_user_id)
        .bind(kind_str)
        .bind(entity_key)
        .bind(hash)
        .bind(next_seq)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn tombstone_personal_revision_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner_user_id: Uuid,
    kind_str: &str,
    entity_key: &str,
) -> Result<(), sqlx::Error> {
    let next_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM simmock_personal_sync_revisions WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .fetch_one(&mut **tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO simmock_personal_sync_revisions (
            owner_user_id, entity_kind, entity_key, canonical_hash, revision_no, deleted_at, seq, updated_at
        )
        VALUES ($1, $2, $3, $4, 1, NOW(), $5, NOW())
        ON CONFLICT (owner_user_id, entity_kind, entity_key) DO UPDATE
            SET canonical_hash = EXCLUDED.canonical_hash,
                revision_no = simmock_personal_sync_revisions.revision_no + 1,
                deleted_at = NOW(),
                seq = EXCLUDED.seq,
                updated_at = NOW()
        "#,
    )
    .bind(owner_user_id)
    .bind(kind_str)
    .bind(entity_key)
    .bind(TOMBSTONE_HASH)
    .bind(next_seq)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn cleanup_expired_sync_artifacts_tx(
    tx: &mut Transaction<'_, Postgres>,
    owner_user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM simmock_desktop_auth_codes WHERE expires_at < NOW() - INTERVAL '1 day'",
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"
        DELETE FROM simmock_personal_sync_revisions
        WHERE owner_user_id = $1
          AND deleted_at IS NOT NULL
          AND deleted_at < NOW() - INTERVAL '30 days'
        "#,
    )
    .bind(owner_user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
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

async fn load_personal_space_from_db(
    conn: &mut PgConnection,
    owner_user_id: Uuid,
) -> Result<PersonalSpaceEnvelope, ServerError> {
    // Strictly read-only snapshot: never INSERT built-in `global` during GET pull.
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
        WHERE owner_user_id = $1 AND scope = 'server'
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
        SELECT v.id, v.set_id, v.key, v.name, v.value, v.is_secret, v.source, v.description, v.updated_at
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
                description: (!row.description.is_empty()).then_some(row.description),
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

    let mut sets = Vec::with_capacity(set_rows.len().max(1));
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
    if !sets.iter().any(|s| s.slug == "global") {
        sets.insert(0, builtin_global_set_spec());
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

fn is_personal_space_non_empty(space: &PersonalSpaceEnvelope) -> bool {
    !space.requests.is_empty()
        || !space.environments.is_empty()
        || !space.bank.datasources.is_empty()
        || space.bank.sets.iter().any(|s| {
            !s.is_builtin
                || s.slug != "global"
                || !s.variables.is_empty()
                || !s.operations.is_empty()
        })
}

fn personal_space_entity_keys(space: &PersonalSpaceEnvelope) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for req in &space.requests {
        keys.insert(format!("request:{}", req.id));
    }
    for env in &space.environments {
        keys.insert(format!("env:{}", env.slug));
    }
    for ds in &space.bank.datasources {
        keys.insert(format!("bank_ds:{}", ds.key));
    }
    for set in &space.bank.sets {
        keys.insert(format!("bank_set:{}", set.slug));
    }
    keys
}

fn confirm_deletes_response(
    pending_delete_keys: &[String],
    plan: &SyncPlan,
    request_id: &str,
) -> Response<Full<Bytes>> {
    json_response(
        StatusCode::CONFLICT,
        &json!({
            "error": {
                "code": "server.sync_confirm_deletes_required",
                "message_zh": format!(
                    "本次同步将删除 {} 个云端个人空间实体，请先核对待删清单并显式传 confirm_deletes: true",
                    pending_delete_keys.len()
                ),
                "message_en": format!(
                    "This sync would delete {} remote personal-space entities; review `pending_delete_keys` and pass `confirm_deletes: true`",
                    pending_delete_keys.len()
                ),
                "request_id": request_id
            },
            "pending_delete_keys": pending_delete_keys,
            "plan": plan
        }),
    )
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
            SyncConflictStatus::RemoteModified => {
                if let Some(explicit) = resolutions.get(&item.entity_key).copied() {
                    explicit
                } else {
                    match strategy {
                        ConflictStrategy::Fail => return None,
                        ConflictStrategy::PreferLocal | ConflictStrategy::PreferRemote => {
                            ResolutionChoice::Remote
                        }
                        ConflictStrategy::ForceLocal => ResolutionChoice::Local,
                    }
                }
            }
            SyncConflictStatus::Conflict => {
                if let Some(explicit) = resolutions.get(&item.entity_key).copied() {
                    explicit
                } else {
                    match strategy {
                        ConflictStrategy::Fail => return None,
                        ConflictStrategy::PreferLocal | ConflictStrategy::ForceLocal => {
                            ResolutionChoice::Local
                        }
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
                let global_tpl = builtin_global_set_spec();
                if set_spec.name.trim() != global_tpl.name {
                    return Err(PersonalSyncTxError::Server(builtin_set_immutable_error()));
                }
                if existing_set.name != global_tpl.name
                    || existing_set.description != global_tpl.description
                {
                    sqlx::query(
                        r#"
                        UPDATE simmock_bank_variable_sets
                        SET name = $1,
                            description = $2,
                            sort_order = 0,
                            updated_at = NOW()
                        WHERE id = $3 AND owner_user_id = $4 AND project_id IS NULL
                        "#,
                    )
                    .bind(&global_tpl.name)
                    .bind(&global_tpl.description)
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
            SELECT id, key, name, value, is_secret, source, description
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
            let description = var
                .description
                .as_deref()
                .unwrap_or("")
                .trim()
                .chars()
                .take(500)
                .collect::<String>();
            if let Some(existing_row) = existing_by_name.remove(name) {
                let changed = existing_row.key != var.key
                    || existing_row.value != value
                    || existing_row.is_secret != var.is_secret
                    || existing_row.source != source
                    || existing_row.description != description;
                if changed {
                    sqlx::query(
                        r#"
                        UPDATE simmock_bank_variables
                        SET key = $1,
                            value = $2,
                            secrets_ciphertext = NULL,
                            is_secret = $3,
                            source = $4,
                            description = $5,
                            updated_at = NOW()
                        WHERE id = $6 AND set_id = $7 AND project_id IS NULL
                        "#,
                    )
                    .bind(&var.key)
                    .bind(&value)
                    .bind(var.is_secret)
                    .bind(&source)
                    .bind(&description)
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
                    VALUES (NULL, $1, $2, $3, $4, NULL, $5, $6, $7)
                    "#,
                )
                .bind(*set_id)
                .bind(&var.key)
                .bind(name)
                .bind(&value)
                .bind(var.is_secret)
                .bind(&source)
                .bind(&description)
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
    let current_revision_seq = current_personal_revision_seq(tx, owner_user_id).await?;
    let current_revision_str = current_revision_seq.to_string();

    if let Some(ref expected_rev) = parsed.expected_revision {
        if expected_rev != &current_revision_str {
            return Err(PersonalSyncTxError::Server(ServerError::new(
                StatusCode::CONFLICT,
                "sync.revision_mismatch",
                format!(
                    "个人空间修订版本不匹配：期望 `{expected_rev}`，当前为 `{current_revision_str}`，请先拉取最新快照"
                ),
                format!(
                    "Personal space revision mismatch: expected `{expected_rev}`, current `{current_revision_str}`; pull latest snapshot first"
                ),
            )));
        }
    }

    if parsed.conflict_strategy == ConflictStrategy::ForceLocal && !parsed.confirm_replace {
        return Err(PersonalSyncTxError::Server(ServerError::new(
            StatusCode::CONFLICT,
            "server.sync_confirm_replace_required",
            "使用 force_local 全量覆盖个人空间前必须显式传 confirm_replace: true",
            "Explicit `confirm_replace: true` is required before overwriting personal space with `force_local`",
        )));
    }

    if parsed.base_hashes.is_none() && is_personal_space_non_empty(&current_remote) {
        return Err(PersonalSyncTxError::Server(ServerError::new(
            StatusCode::CONFLICT,
            "server.sync_base_required",
            "检测到云端已有个人空间数据，请先拉取合并到本地后再推送",
            "Remote personal space is not empty; pull and merge before pushing",
        )));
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

    let merged_keys = personal_space_entity_keys(&merged);
    let deleted_keys: Vec<String> = current_hashes
        .keys()
        .filter(|k| !merged_keys.contains(*k))
        .cloned()
        .collect();
    if !deleted_keys.is_empty() && !parsed.confirm_deletes {
        let global_is_non_empty = current_remote.bank.sets.iter().any(|s| {
            s.slug == "global" && (!s.variables.is_empty() || !s.operations.is_empty())
        });
        let remote_total = current_hashes
            .keys()
            .filter(|k| k.as_str() != "bank_set:global" || global_is_non_empty)
            .count();
        let exempt_small_delete = parsed.base_hashes.as_ref().is_some_and(|bh| {
            !bh.is_empty()
                && deleted_keys.len() < 5
                && deleted_keys.len().saturating_mul(2) <= remote_total
                && deleted_keys
                    .iter()
                    .all(|k| current_hashes.get(k).is_some_and(|rh| bh.get(k) == Some(rh)))
        });
        if !exempt_small_delete {
            return Ok(PersonalSyncPushOutcome::ConfirmDeletes {
                pending_delete_keys: deleted_keys,
                plan: Box::new(plan),
            });
        }
    }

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

        upsert_personal_revision_tx(tx, owner_user_id, kind_str, &item.entity_key, hash).await?;
    }

    let existing_revisions: Vec<(String, String)> = sqlx::query_as(
        "SELECT entity_kind, entity_key FROM simmock_personal_sync_revisions WHERE owner_user_id = $1 AND deleted_at IS NULL",
    )
    .bind(owner_user_id)
    .fetch_all(&mut **tx)
    .await?;
    for (rev_kind, rev_key) in existing_revisions {
        if !current_revision_keys.contains(&(rev_kind.clone(), rev_key.clone())) {
            tombstone_personal_revision_tx(tx, owner_user_id, &rev_kind, &rev_key).await?;
        }
    }

    cleanup_expired_sync_artifacts_tx(tx, owner_user_id).await?;
    let new_revision = current_personal_revision_seq(tx, owner_user_id).await?;
    let deleted_entity_keys = load_deleted_entity_keys(tx, owner_user_id).await?;

    let mut audit_detail = json!({
        "mode": "full",
        "conflict_strategy": parsed.conflict_strategy.as_str(),
        "resolution_count": parsed.resolutions.len(),
        "entity_count": new_base_hashes.len(),
        "request_count": final_space.requests.len(),
        "environment_count": final_space.environments.len(),
        "datasource_count": final_space.bank.datasources.len(),
        "bank_set_count": final_space.bank.sets.len()
    });
    if !deleted_keys.is_empty() {
        audit_detail["deleted_keys"] = json!(deleted_keys);
        audit_detail["pre_delete_entity_count"] = json!(current_hashes.len());
    }

    record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "personal_sync.push", "personal_space")
            .with_project_id(None)
            .with_target_id(owner_user_id.to_string())
            .with_detail(audit_detail)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(PersonalSyncPushOutcome::Applied {
        space: final_space,
        base_hashes: new_base_hashes,
        revision: new_revision,
        deleted_entity_keys,
    })
}

fn parse_entity_key(entity_key: &str) -> Result<(SyncEntityKind, &'static str, &str), ServerError> {
    if let Some(id) = entity_key.strip_prefix("request:") {
        if !id.trim().is_empty() {
            return Ok((SyncEntityKind::Request, "request", id));
        }
    } else if let Some(slug) = entity_key.strip_prefix("env:") {
        if !slug.trim().is_empty() {
            return Ok((SyncEntityKind::Environment, "environment", slug));
        }
    } else if let Some(key) = entity_key.strip_prefix("bank_ds:") {
        if !key.trim().is_empty() {
            return Ok((SyncEntityKind::BankDatasource, "bank_ds", key));
        }
    } else if let Some(slug) = entity_key.strip_prefix("bank_set:") {
        if !slug.trim().is_empty() {
            return Ok((SyncEntityKind::BankSet, "bank_set", slug));
        }
    }
    Err(ServerError::validation_failed(
        format!("无效的个人空间实体键 `{entity_key}`"),
        format!("Invalid personal-space entity key `{entity_key}`"),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IncrementalDecision {
    Apply,
    Skip,
    Conflict,
}

fn decide_incremental_upsert(
    existing_rev: Option<&PersonalRevisionState>,
    entity_key: &str,
    incoming_hash: &str,
    base_hashes: Option<&BTreeMap<String, String>>,
    base_revision: Option<i64>,
    strategy: ConflictStrategy,
) -> IncrementalDecision {
    let Some(rev) = existing_rev else {
        return IncrementalDecision::Apply;
    };

    let client_base_hash = base_hashes.and_then(|m| m.get(entity_key).map(String::as_str));
    if rev.deleted_at.is_some() {
        // Tombstone anti-resurrection check: client must acknowledge the tombstone hash or seq.
        let acked_tombstone = client_base_hash == Some(TOMBSTONE_HASH)
            || base_revision.is_some_and(|br| rev.seq.is_some_and(|s| br >= s));
        if acked_tombstone {
            return IncrementalDecision::Apply;
        }
        return match strategy {
            ConflictStrategy::Fail => IncrementalDecision::Conflict,
            ConflictStrategy::PreferLocal | ConflictStrategy::ForceLocal => {
                IncrementalDecision::Apply
            }
            ConflictStrategy::PreferRemote => IncrementalDecision::Skip,
        };
    }

    if rev.canonical_hash == incoming_hash {
        return IncrementalDecision::Skip;
    }

    let matches_current = client_base_hash == Some(rev.canonical_hash.as_str())
        || (client_base_hash.is_none()
            && base_revision.is_some_and(|br| rev.seq.is_some_and(|s| br >= s)));
    if matches_current {
        return IncrementalDecision::Apply;
    }

    match strategy {
        ConflictStrategy::Fail => IncrementalDecision::Conflict,
        ConflictStrategy::PreferLocal | ConflictStrategy::ForceLocal => IncrementalDecision::Apply,
        ConflictStrategy::PreferRemote => IncrementalDecision::Skip,
    }
}

enum ParsedIncrementalEntity {
    Datasource(DataSourceSpec),
    BankSet(BankVariableSetSpec),
    Request(Box<SavedRequestSpec>),
    Environment(EnvironmentSpec),
}

impl ParsedIncrementalEntity {
    fn kind(&self) -> SyncEntityKind {
        match self {
            Self::Datasource(_) => SyncEntityKind::BankDatasource,
            Self::BankSet(_) => SyncEntityKind::BankSet,
            Self::Request(_) => SyncEntityKind::Request,
            Self::Environment(_) => SyncEntityKind::Environment,
        }
    }

    fn kind_str(&self) -> &'static str {
        match self {
            Self::Datasource(_) => "bank_ds",
            Self::BankSet(_) => "bank_set",
            Self::Request(_) => "request",
            Self::Environment(_) => "environment",
        }
    }

    fn order_rank(&self) -> u8 {
        match self {
            Self::Datasource(_) => 0,
            Self::BankSet(_) => 1,
            Self::Request(_) => 2,
            Self::Environment(_) => 3,
        }
    }

    fn canonical_hash(&self) -> Result<String, ServerError> {
        match self {
            Self::Datasource(ds) => bank_datasource_canonical_sha256(ds).map_err(map_protocol_err),
            Self::BankSet(set) => bank_set_canonical_sha256(set).map_err(map_protocol_err),
            Self::Request(req) => saved_request_canonical_sha256(req).map_err(map_protocol_err),
            Self::Environment(env) => environment_canonical_sha256(env).map_err(map_protocol_err),
        }
    }
}

async fn personal_sync_incremental_push_tx(
    tx: &mut Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    owner_user_id: Uuid,
    parsed: &ParsedPersonalIncrementalRequest,
) -> Result<PersonalSyncPushOutcome, PersonalSyncTxError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(advisory_lock_key_for_user(owner_user_id))
        .execute(&mut **tx)
        .await?;

    let current_remote = load_personal_space_from_db(tx, owner_user_id).await?;
    let base_hashes_empty = parsed.base_hashes.as_ref().is_none_or(BTreeMap::is_empty);

    if (parsed.force_full_replace || parsed.conflict_strategy == ConflictStrategy::ForceLocal)
        && !parsed.confirm_replace
    {
        return Err(PersonalSyncTxError::Server(ServerError::new(
            StatusCode::CONFLICT,
            "server.sync_confirm_replace_required",
            "强制覆盖个人空间前必须显式传 confirm_replace: true",
            "Explicit `confirm_replace: true` is required before force-replacing personal space",
        )));
    }

    if base_hashes_empty
        && parsed.base_revision.is_none()
        && is_personal_space_non_empty(&current_remote)
        && !(parsed.force_full_replace && parsed.confirm_replace)
    {
        return Err(PersonalSyncTxError::Server(ServerError::new(
            StatusCode::CONFLICT,
            "server.sync_base_required",
            "检测到云端已有个人空间数据，请先拉取合并到本地后再推送",
            "Remote personal space is not empty; pull and merge before pushing",
        )));
    }

    // 1. Validate & parse every upsert entry (secret scan BEFORE filtering `scope='local'` envs).
    let mut prepared_upserts: Vec<(String, ParsedIncrementalEntity, String)> = Vec::new();
    let mut seen_upsert_keys = BTreeSet::new();
    for change in &parsed.upserts {
        let entity_key = change.entity_key.trim().to_string();
        let (kind, _kind_str, suffix) = parse_entity_key(&entity_key)?;
        if !seen_upsert_keys.insert(entity_key.clone()) {
            return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                format!("upserts 包含重复实体键 `{entity_key}`"),
                format!("`upserts` contains duplicate entity key `{entity_key}`"),
            )));
        }
        validate_personal_json_secrets(&change.payload)?;

        let entity = match kind {
            SyncEntityKind::Request => {
                let mut req: SavedRequestSpec = serde_json::from_value(change.payload.clone())
                    .map_err(|_| {
                        ServerError::validation_failed(
                            format!("请求实体 `{entity_key}` 反序列化失败"),
                            format!("Failed to deserialize request entity `{entity_key}`"),
                        )
                    })?;
                req.id = req.id.trim().to_string();
                req.folder_path = req.folder_path.trim().to_string();
                req.method = req.method.trim().to_ascii_uppercase();
                req.url = req.url.trim().to_string();
                req.name = req.name.trim().to_string();
                req.binary_file_path = None;
                if req.id != suffix {
                    return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                        format!("entity_key `{entity_key}` 与 payload.id `{}` 不一致", req.id),
                        format!("`entity_key` `{entity_key}` does not match `payload.id` `{}`", req.id),
                    )));
                }
                let dummy = PersonalSpaceEnvelope {
                    requests: vec![req.clone()],
                    environments: Vec::new(),
                    bank: BankSpec::default(),
                    updated_at: String::new(),
                };
                validate_personal_space_secrets(&dummy).map_err(map_protocol_err)?;
                validate_personal_space(&dummy, false)?;
                ParsedIncrementalEntity::Request(Box::new(req))
            }
            SyncEntityKind::Environment => {
                let mut env: EnvironmentSpec = serde_json::from_value(change.payload.clone())
                    .map_err(|_| {
                        ServerError::validation_failed(
                            format!("环境实体 `{entity_key}` 反序列化失败"),
                            format!("Failed to deserialize environment entity `{entity_key}`"),
                        )
                    })?;
                env.slug = env.slug.trim().to_string();
                env.name = env.name.trim().to_string();
                for var in &mut env.variables {
                    var.key = var.key.trim().to_string();
                }
                if env.slug != suffix {
                    return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                        format!("entity_key `{entity_key}` 与 payload.slug `{}` 不一致", env.slug),
                        format!("`entity_key` `{entity_key}` does not match `payload.slug` `{}`", env.slug),
                    )));
                }
                let dummy = PersonalSpaceEnvelope {
                    requests: Vec::new(),
                    environments: vec![env.clone()],
                    bank: BankSpec::default(),
                    updated_at: String::new(),
                };
                validate_personal_space_secrets(&dummy).map_err(map_protocol_err)?;
                // Strictly drop `scope='local'` personal environments (never stored on Server).
                if env.scope == EnvironmentScope::Local {
                    continue;
                }
                env.variables = validate_and_sanitize_env_variables(env.variables)?;
                validate_personal_space(&dummy, false)?;
                ParsedIncrementalEntity::Environment(env)
            }
            SyncEntityKind::BankDatasource => {
                let mut ds: DataSourceSpec = serde_json::from_value(change.payload.clone())
                    .map_err(|_| {
                        ServerError::validation_failed(
                            format!("数据源实体 `{entity_key}` 反序列化失败"),
                            format!("Failed to deserialize datasource entity `{entity_key}`"),
                        )
                    })?;
                ds.key = ds.key.trim().to_string();
                ds.name = ds.name.trim().to_string();
                ds.host = ds.host.trim().to_string();
                ds.database_name = ds.database_name.trim().to_string();
                ds.username = ds.username.trim().to_string();
                if let Some(ref mut sr) = ds.secret_ref {
                    *sr = sr.trim().to_string();
                }
                if ds.key != suffix {
                    return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                        format!("entity_key `{entity_key}` 与 payload.key `{}` 不一致", ds.key),
                        format!("`entity_key` `{entity_key}` does not match `payload.key` `{}`", ds.key),
                    )));
                }
                let dummy = PersonalSpaceEnvelope {
                    requests: Vec::new(),
                    environments: Vec::new(),
                    bank: BankSpec {
                        datasources: vec![ds.clone()],
                        sets: Vec::new(),
                    },
                    updated_at: String::new(),
                };
                validate_personal_space_secrets(&dummy).map_err(map_protocol_err)?;
                validate_personal_space(&dummy, false)?;
                ParsedIncrementalEntity::Datasource(ds)
            }
            SyncEntityKind::BankSet => {
                let mut set: BankVariableSetSpec = serde_json::from_value(change.payload.clone())
                    .map_err(|_| {
                        ServerError::validation_failed(
                            format!("变量集实体 `{entity_key}` 反序列化失败"),
                            format!("Failed to deserialize bank set entity `{entity_key}`"),
                        )
                    })?;
                set.slug = set.slug.trim().to_string();
                set.name = set.name.trim().to_string();
                for bv in &mut set.variables {
                    bv.key = bv.key.trim().to_string();
                    bv.name = bv.name.trim().to_string();
                    bv.source = bv.source.trim().to_string();
                    if bv.is_secret {
                        bv.value = None;
                    }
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
                if set.slug != suffix {
                    return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                        format!("entity_key `{entity_key}` 与 payload.slug `{}` 不一致", set.slug),
                        format!("`entity_key` `{entity_key}` does not match `payload.slug` `{}`", set.slug),
                    )));
                }
                if set.slug == "global" {
                    let global_tpl = builtin_global_set_spec();
                    if !set.is_builtin {
                        return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                            "内置 global 变量集的 is_builtin 必须为 true",
                            "Built-in `global` variable set must keep `is_builtin=true`",
                        )));
                    }
                    if set.name != global_tpl.name {
                        return Err(PersonalSyncTxError::Server(builtin_set_immutable_error()));
                    }
                    set.description = global_tpl.description;
                }
                let dummy = PersonalSpaceEnvelope {
                    requests: Vec::new(),
                    environments: Vec::new(),
                    bank: BankSpec {
                        datasources: Vec::new(),
                        sets: vec![set.clone()],
                    },
                    updated_at: String::new(),
                };
                validate_personal_space_secrets(&dummy).map_err(map_protocol_err)?;
                validate_personal_space(&dummy, false)?;
                ParsedIncrementalEntity::BankSet(set)
            }
            _ => {
                return Err(PersonalSyncTxError::Server(ServerError::validation_failed(
                    format!("个人空间不支持的实体键 `{entity_key}`"),
                    format!("Unsupported personal-space entity key `{entity_key}`"),
                )));
            }
        };

        let hash = entity.canonical_hash()?;
        prepared_upserts.push((entity_key, entity, hash));
    }

    // Order by dependency: bank_ds -> bank_set -> request -> env.
    prepared_upserts.sort_by_key(|(k, e, _)| (e.order_rank(), k.clone()));

    // 2. Validate explicit deletes.
    let mut delete_targets: Vec<(String, SyncEntityKind, &'static str, String)> = Vec::new();
    let mut seen_delete_keys = BTreeSet::new();
    for raw_key in &parsed.deletes {
        let key = raw_key.trim().to_string();
        if !seen_delete_keys.insert(key.clone()) {
            continue;
        }
        let (kind, kind_str, suffix) = parse_entity_key(&key)?;
        if kind == SyncEntityKind::BankSet && suffix == "global" {
            return Err(PersonalSyncTxError::Server(builtin_set_immutable_error()));
        }
        let suffix_owned = suffix.to_string();
        delete_targets.push((key, kind, kind_str, suffix_owned));
    }

    // 3. Conflict detection pass (atomic: fail before applying any writes).
    let mut conflict_items = Vec::new();
    let mut apply_upserts = Vec::new();
    for (entity_key, entity, hash) in prepared_upserts {
        let existing_rev =
            load_revision_state(tx, owner_user_id, entity.kind_str(), &entity_key).await?;
        let decision = decide_incremental_upsert(
            existing_rev.as_ref(),
            &entity_key,
            &hash,
            parsed.base_hashes.as_ref(),
            parsed.base_revision,
            parsed.conflict_strategy,
        );
        match decision {
            IncrementalDecision::Apply => apply_upserts.push((entity_key, entity, hash)),
            IncrementalDecision::Skip => {}
            IncrementalDecision::Conflict => {
                conflict_items.push(SyncItemDiff {
                    kind: entity.kind(),
                    entity_key: entity_key.clone(),
                    status: SyncConflictStatus::Conflict,
                    action: SyncAction::ResolveConflict,
                    base_hash: parsed
                        .base_hashes
                        .as_ref()
                        .and_then(|m| m.get(&entity_key).cloned()),
                    local_hash: Some(hash),
                    remote_hash: existing_rev.map(|r| r.canonical_hash),
                    readonly_server_managed: false,
                });
            }
        }
    }

    if !conflict_items.is_empty() {
        let count = conflict_items.len();
        let plan = SyncPlan {
            items: conflict_items,
            unchanged_count: 0,
            push_count: 0,
            pull_count: 0,
            converged_count: 0,
            conflict_count: count,
            skipped_local_envs: Vec::new(),
        };
        return Ok(PersonalSyncPushOutcome::Conflict(Box::new(plan)));
    }

    // 4. Apply upserts without touching any omitted remote entity.
    let mut mutated_keys: Vec<String> = Vec::new();
    for (entity_key, entity, hash) in apply_upserts {
        let kind_str = entity.kind_str();
        match entity {
            ParsedIncrementalEntity::Datasource(ds) => {
                let port_opt = validate_port_opt(ds.port.map(i32::from), ds.db_type)?;
                let (host, database_name) =
                    validate_and_normalize_connection_target(ds.db_type, &ds.host, &ds.database_name)?;
                let scope_s = env_scope_str(ds.scope);
                let db_type_s = db_type_str(ds.db_type);
                let secret_ref = ds
                    .secret_ref
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                sqlx::query(
                    r#"
                    INSERT INTO simmock_personal_data_sources (
                        owner_user_id, key, name, scope, managed_by_server,
                        db_type, host, port, database_name, username,
                        secret_ref, description, is_enabled
                    )
                    VALUES ($1, $2, $3, $4, FALSE, $5, $6, $7, $8, $9, $10, '', $11)
                    ON CONFLICT (owner_user_id, key) DO UPDATE
                        SET name = EXCLUDED.name,
                            scope = EXCLUDED.scope,
                            managed_by_server = FALSE,
                            db_type = EXCLUDED.db_type,
                            host = EXCLUDED.host,
                            port = EXCLUDED.port,
                            database_name = EXCLUDED.database_name,
                            username = EXCLUDED.username,
                            secret_ref = EXCLUDED.secret_ref,
                            is_enabled = EXCLUDED.is_enabled,
                            updated_at = NOW()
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
                .bind(ds.username.trim())
                .bind(secret_ref)
                .bind(ds.is_enabled)
                .execute(&mut **tx)
                .await?;
            }
            ParsedIncrementalEntity::BankSet(set_spec) => {
                let set_id = if set_spec.slug == "global" {
                    let id = ensure_personal_global_set(tx, owner_user_id).await?;
                    let global_tpl = builtin_global_set_spec();
                    sqlx::query(
                        r#"
                        UPDATE simmock_bank_variable_sets
                        SET name = $1, description = $2, sort_order = 0, updated_at = NOW()
                        WHERE id = $3 AND owner_user_id = $4 AND project_id IS NULL
                        "#,
                    )
                    .bind(&global_tpl.name)
                    .bind(&global_tpl.description)
                    .bind(id)
                    .bind(owner_user_id)
                    .execute(&mut **tx)
                    .await?;
                    id
                } else {
                    sqlx::query_scalar::<_, Uuid>(
                        r#"
                        INSERT INTO simmock_bank_variable_sets (
                            project_id, owner_user_id, slug, name, description, is_builtin, sort_order
                        )
                        VALUES (NULL, $1, $2, $3, $4, FALSE, 1)
                        ON CONFLICT (owner_user_id, slug) WHERE owner_user_id IS NOT NULL DO UPDATE
                            SET name = EXCLUDED.name,
                                description = EXCLUDED.description,
                                updated_at = NOW()
                        RETURNING id
                        "#,
                    )
                    .bind(owner_user_id)
                    .bind(&set_spec.slug)
                    .bind(set_spec.name.trim())
                    .bind(set_spec.description.trim())
                    .fetch_one(&mut **tx)
                    .await?
                };

                // Replace variables inside this explicitly upserted set.
                sqlx::query(
                    "DELETE FROM simmock_bank_variables WHERE set_id = $1 AND project_id IS NULL",
                )
                .bind(set_id)
                .execute(&mut **tx)
                .await?;
                for var in &set_spec.variables {
                    let source = if var.source.trim().is_empty() {
                        "manual".to_string()
                    } else {
                        var.source.trim().chars().take(24).collect()
                    };
                    let val = if var.is_secret { None } else { var.value.clone() };
                    let desc = var
                        .description
                        .as_deref()
                        .unwrap_or("")
                        .trim()
                        .chars()
                        .take(500)
                        .collect::<String>();
                    sqlx::query(
                        r#"
                        INSERT INTO simmock_bank_variables (
                            project_id, set_id, key, name,
                            value, secrets_ciphertext, is_secret, source, description
                        )
                        VALUES (NULL, $1, $2, $3, $4, NULL, $5, $6, $7)
                        "#,
                    )
                    .bind(set_id)
                    .bind(&var.key)
                    .bind(var.name.trim())
                    .bind(&val)
                    .bind(var.is_secret)
                    .bind(&source)
                    .bind(&desc)
                    .execute(&mut **tx)
                    .await?;
                }

                // Replace operations inside this explicitly upserted set.
                sqlx::query(
                    "DELETE FROM simmock_bank_operations WHERE set_id = $1 AND project_id IS NULL",
                )
                .bind(set_id)
                .execute(&mut **tx)
                .await?;
                for op in &set_spec.operations {
                    let (op_type_s, personal_ds_id, sql_text, redis_command, redis_args_json, http_config_json) =
                        match op.op_type {
                            BankOperationType::HttpCall => {
                                let http_cfg = op.http_config.as_ref().ok_or_else(|| {
                                    PersonalSyncTxError::Server(ServerError::validation_failed(
                                        format!("http_call 操作 `{}` 缺少 http_config", op.key),
                                        format!("`http_call` operation `{}` is missing `http_config`", op.key),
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
                    let capture_rules_json = serde_json::to_value(&op.capture_rules)
                        .map_err(|_| ServerError::internal_error())?;
                    let timeout_ms = if op.timeout_ms == 0 {
                        5000
                    } else {
                        i32::try_from(op.timeout_ms.min(i32::MAX as u64)).unwrap_or(5000)
                    };
                    let max_rows = i32::try_from(op.max_rows.unwrap_or(100).max(1).min(i32::MAX as u32))
                        .unwrap_or(100);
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
                    .bind(set_id)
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
                }
            }
            ParsedIncrementalEntity::Request(req_box) => {
                let mut req = *req_box;
                req.binary_file_path = None;
                let payload_json =
                    serde_json::to_value(&req).map_err(|_| ServerError::internal_error())?;
                let derived_path = derive_request_path(&req.url);
                let protocol_s = protocol_str(req.protocol);
                sqlx::query(
                    r#"
                    INSERT INTO simmock_personal_requests (
                        owner_user_id, request_key, directory_path, protocol,
                        method, path, payload_json, canonical_hash
                    )
                    VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                    ON CONFLICT (owner_user_id, request_key) DO UPDATE
                        SET directory_path = EXCLUDED.directory_path,
                            protocol = EXCLUDED.protocol,
                            method = EXCLUDED.method,
                            path = EXCLUDED.path,
                            payload_json = EXCLUDED.payload_json,
                            canonical_hash = EXCLUDED.canonical_hash,
                            updated_at = NOW()
                    "#,
                )
                .bind(owner_user_id)
                .bind(&req.id)
                .bind(&req.folder_path)
                .bind(protocol_s)
                .bind(&req.method)
                .bind(&derived_path)
                .bind(&payload_json)
                .bind(&hash)
                .execute(&mut **tx)
                .await?;
            }
            ParsedIncrementalEntity::Environment(env) => {
                let variables_json = serde_json::to_value(&env.variables)
                    .map_err(|_| ServerError::internal_error())?;
                let scope_s = env_scope_str(env.scope);
                sqlx::query(
                    r#"
                    INSERT INTO simmock_personal_environments (
                        owner_user_id, slug, name, scope, is_default, variables_json, canonical_hash
                    )
                    VALUES ($1, $2, $3, $4, $5, $6, $7)
                    ON CONFLICT (owner_user_id, slug) DO UPDATE
                        SET name = EXCLUDED.name,
                            scope = EXCLUDED.scope,
                            is_default = EXCLUDED.is_default,
                            variables_json = EXCLUDED.variables_json,
                            canonical_hash = EXCLUDED.canonical_hash,
                            updated_at = NOW()
                    "#,
                )
                .bind(owner_user_id)
                .bind(&env.slug)
                .bind(&env.name)
                .bind(scope_s)
                .bind(env.is_default)
                .bind(&variables_json)
                .bind(&hash)
                .execute(&mut **tx)
                .await?;
            }
        }
        upsert_personal_revision_tx(tx, owner_user_id, kind_str, &entity_key, &hash).await?;
        mutated_keys.push(entity_key);
    }

    // 5. Apply explicit deletes and write tombstones.
    let mut deleted_keys = Vec::new();
    for (entity_key, kind, kind_str, suffix) in delete_targets {
        match kind {
            SyncEntityKind::Request => {
                sqlx::query(
                    "DELETE FROM simmock_personal_requests WHERE owner_user_id = $1 AND request_key = $2",
                )
                .bind(owner_user_id)
                .bind(&suffix)
                .execute(&mut **tx)
                .await?;
            }
            SyncEntityKind::Environment => {
                sqlx::query(
                    "DELETE FROM simmock_personal_environments WHERE owner_user_id = $1 AND slug = $2",
                )
                .bind(owner_user_id)
                .bind(&suffix)
                .execute(&mut **tx)
                .await?;
            }
            SyncEntityKind::BankDatasource => {
                sqlx::query(
                    "DELETE FROM simmock_personal_data_sources WHERE owner_user_id = $1 AND key = $2",
                )
                .bind(owner_user_id)
                .bind(&suffix)
                .execute(&mut **tx)
                .await?;
            }
            SyncEntityKind::BankSet => {
                sqlx::query(
                    "DELETE FROM simmock_bank_variable_sets WHERE owner_user_id = $1 AND project_id IS NULL AND slug = $2 AND is_builtin = FALSE",
                )
                .bind(owner_user_id)
                .bind(&suffix)
                .execute(&mut **tx)
                .await?;
            }
            _ => continue,
        }
        tombstone_personal_revision_tx(tx, owner_user_id, kind_str, &entity_key).await?;
        deleted_keys.push(entity_key);
    }

    cleanup_expired_sync_artifacts_tx(tx, owner_user_id).await?;

    let final_space = load_personal_space_from_db(tx, owner_user_id).await?;
    let new_base_hashes = compute_base_hashes(&final_space)?;
    let new_revision = current_personal_revision_seq(tx, owner_user_id).await?;
    let deleted_entity_keys = load_deleted_entity_keys(tx, owner_user_id).await?;

    record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "personal_sync.push", "personal_space")
            .with_project_id(None)
            .with_target_id(owner_user_id.to_string())
            .with_detail(json!({
                "mode": "incremental",
                "conflict_strategy": parsed.conflict_strategy.as_str(),
                "upserted_keys": mutated_keys,
                "deleted_keys": deleted_keys,
                "confirm_deletes": parsed.confirm_deletes,
                "revision": new_revision
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(PersonalSyncPushOutcome::Applied {
        space: final_space,
        base_hashes: new_base_hashes,
        revision: new_revision,
        deleted_entity_keys,
    })
}

/// `GET /api/personal/sync` — read-only snapshot of the authenticated user's personal space (`UserJwt` or `smu_`).
pub async fn personal_sync_pull(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_auth()?;
    let owner_user_id = user.user_id;

    let mut conn = ctx.state.pool.acquire().await?;
    let space = load_personal_space_from_db(&mut conn, owner_user_id).await?;
    let revision = current_personal_revision_seq(&mut conn, owner_user_id).await?;
    let deleted_entity_keys = load_deleted_entity_keys(&mut conn, owner_user_id).await?;
    drop(conn);

    let base_hashes = compute_base_hashes(&space)?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "space": space,
            "base_hashes": base_hashes,
            "revision": revision,
            "deleted_entity_keys": deleted_entity_keys
        }),
    ))
}

/// `GET /api/personal/sync/summary` — lightweight read-only personal space sync summary (`UserJwt` or `smu_`).
pub async fn personal_sync_summary(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_auth()?;
    let owner_user_id = user.user_id;

    let revision = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT MAX(seq) FROM simmock_personal_sync_revisions WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .fetch_one(&ctx.state.pool)
    .await?
    .unwrap_or(0);
    let request_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_personal_requests WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .fetch_one(&ctx.state.pool)
    .await?;
    let env_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_personal_environments WHERE owner_user_id = $1 AND scope = 'server'",
    )
    .bind(owner_user_id)
    .fetch_one(&ctx.state.pool)
    .await?;
    let ds_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_personal_data_sources WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .fetch_one(&ctx.state.pool)
    .await?;
    let set_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_bank_variable_sets WHERE owner_user_id = $1 AND project_id IS NULL",
    )
    .bind(owner_user_id)
    .fetch_one(&ctx.state.pool)
    .await?;
    let deleted_count: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM simmock_personal_sync_revisions
        WHERE owner_user_id = $1
          AND deleted_at IS NOT NULL
          AND deleted_at >= NOW() - INTERVAL '30 days'
        "#,
    )
    .bind(owner_user_id)
    .fetch_one(&ctx.state.pool)
    .await?;
    let updated_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT MAX(updated_at) FROM simmock_personal_sync_revisions WHERE owner_user_id = $1",
    )
    .bind(owner_user_id)
    .fetch_one(&ctx.state.pool)
    .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "revision": revision,
            "entity_count": request_count + env_count + ds_count + set_count,
            "counts": {
                "requests": request_count,
                "environments": env_count,
                "datasources": ds_count,
                "bank_sets": set_count
            },
            "deleted_count": deleted_count,
            "updated_at": updated_at.map(|t| t.to_rfc3339())
        }),
    ))
}

/// `POST /api/personal/sync/push` — applies incremental or legacy three-way full personal space sync (`UserJwt` or `smu_`).
pub async fn personal_sync_push(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_auth()?;
    let owner_user_id = user.user_id;

    let raw_body: Value = ctx.parse_json()?;
    let parsed_body = parse_personal_push_body(raw_body)?;

    let mut tx = ctx.state.pool.begin().await?;
    let outcome = match parsed_body {
        ParsedPersonalPushBody::Incremental(parsed) => {
            personal_sync_incremental_push_tx(&mut tx, ctx, &principal, owner_user_id, &parsed)
                .await
                .map_err(map_personal_sync_tx_error)?
        }
        ParsedPersonalPushBody::Full(parsed) => {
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

            personal_sync_push_tx(&mut tx, ctx, &principal, owner_user_id, &incoming, &parsed)
                .await
                .map_err(map_personal_sync_tx_error)?
        }
    };

    match outcome {
        PersonalSyncPushOutcome::Conflict(plan) => Ok(conflict_response(&plan, &ctx.request_id)),
        PersonalSyncPushOutcome::ConfirmDeletes {
            pending_delete_keys,
            plan,
        } => Ok(confirm_deletes_response(
            &pending_delete_keys,
            &plan,
            &ctx.request_id,
        )),
        PersonalSyncPushOutcome::Applied {
            space,
            base_hashes,
            revision,
            deleted_entity_keys,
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
                    "revision": revision,
                    "deleted_entity_keys": deleted_entity_keys
                }),
            ))
        }
    }
}
