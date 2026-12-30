use std::collections::{BTreeMap, BTreeSet, HashMap};

use bytes::Bytes;
use chrono::Utc;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use simmock_matcher::{MatchMode, MatchType};
use simmock_protocol::{
    canonical_sha256, compute_project_sync_plan, validate_bank_set_slug,
    validate_project_json_secrets, validate_project_secrets, ApiSpec, AssetKind,
    AssetManifestEntry, BankOperationSpec, BankOperationType, BankSpec, BankVariableSetSpec,
    BankVariableSpec, DataSourceSpec, EnvironmentScope, EnvironmentSpec, ExampleStub,
    GrpcMethodSpec, ProjectMeta, ProtocolKind, SimMockProjectEnvelope, SyncEntityKind, SyncPlan,
    UpstreamProxySpec, PROJECT_FORMAT,
};
use sqlx::{Executor, FromRow, Postgres};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRecord, ProjectRole};
use crate::bank::{
    bank_variable_aad, db_type_str, decrypt_bank_secret, encrypt_bank_secret,
    ensure_project_global_set, parse_capture_rules, validate_and_normalize_connection_target,
    validate_bank_key, validate_db_type, validate_env_scope, validate_http_config,
    validate_port_opt, SERVER_MANAGED_SENTINEL,
};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::apis::ApiRecord;
use crate::routers::assets::validate_sha256_hex;
use crate::routers::environments::{
    decrypt_env_secrets_map, encrypt_env_secrets_map, parse_variables_json,
    validate_and_sanitize_env_variables, validate_env_name, validate_env_slug,
};
use crate::routers::examples::ExampleRecord;
use crate::routers::{
    is_foreign_key_violation, unique_violation_constraint, validate_max_chars, RequestContext,
};

#[derive(Debug, FromRow)]
struct SyncDirRow {
    id: Uuid,
    path: String,
}

#[derive(Debug, FromRow)]
struct SyncEnvRow {
    id: Uuid,
    slug: String,
    name: String,
    scope: String,
    is_default: bool,
    variables_json: Value,
    secrets_ciphertext: Option<String>,
}

#[derive(Debug, FromRow)]
struct SyncDataSourceRow {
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
    secrets_ciphertext: Option<String>,
    preset_id: Option<Uuid>,
    is_enabled: bool,
}

#[derive(Debug, FromRow)]
struct SyncBankSetRow {
    id: Uuid,
    slug: String,
    name: String,
    description: String,
    is_builtin: bool,
}

#[derive(Debug, FromRow)]
struct SyncBankVarRow {
    id: Uuid,
    key: String,
    name: String,
    set_id: Uuid,
    value: Option<String>,
    secrets_ciphertext: Option<String>,
    is_secret: bool,
    source: String,
    description: String,
}

#[derive(Debug, FromRow)]
struct SyncBankOpRow {
    set_id: Uuid,
    key: String,
    name: String,
    op_type: String,
    datasource_id: Option<Uuid>,
    sql_text: Option<String>,
    redis_command: Option<String>,
    redis_args: Option<Value>,
    http_config: Option<Value>,
    capture_rules: Value,
    timeout_ms: i32,
    max_rows: i32,
    is_write: bool,
}

#[derive(Debug, FromRow)]
struct SyncAssetRow {
    id: Uuid,
    asset_key: String,
    kind: String,
    name: String,
    relative_path: String,
    #[sqlx(default)]
    filename: String,
    mime_type: String,
    sha256: String,
    size_bytes: i64,
    object_id: Option<Uuid>,
}

#[derive(Debug, FromRow)]
struct SyncApiExistingRow {
    id: Uuid,
    protocol: String,
    method: String,
    path: String,
}

#[derive(Debug, FromRow)]
struct SyncExampleExistingRow {
    id: Uuid,
    name: String,
    latest_version_no: i32,
    asset_refs: Value,
}

#[derive(Serialize)]
struct DirectoryCanonicalPayload<'a> {
    parent_id: Option<Uuid>,
    path: &'a str,
    name: &'a str,
    sort_order: i32,
}

#[derive(Serialize)]
struct ApiRecordCanonicalPayload<'a> {
    directory_id: Option<Uuid>,
    protocol: &'a str,
    method: &'a str,
    path: &'a str,
    match_type: &'a str,
    priority: i32,
    sort_order: i32,
    name: &'a str,
    description: &'a str,
    pre_steps: &'a Value,
    post_steps: &'a Value,
    grpc_spec: &'a Option<Value>,
    assertions: &'a Value,
}

#[derive(Serialize)]
struct AssetCanonicalPayload<'a> {
    asset_key: &'a str,
    kind: &'a str,
    name: &'a str,
    relative_path: &'a str,
    mime_type: &'a str,
    filename: &'a str,
    sha256: &'a str,
    size_bytes: i64,
    url: Option<&'a str>,
    delivery: &'a str,
    metadata_json: &'a Value,
}

#[derive(Debug, Serialize)]
struct ExampleSnapshotPayload {
    name: String,
    match_headers: Value,
    match_query: Value,
    match_body: Value,
    match_mode: String,
    match_path_params: Value,
    pre_steps: Value,
    status_code: i32,
    response_headers: Value,
    response_body: String,
    response_format: String,
    asset_refs: Value,
    response_delay: i32,
    delay_strategy: String,
    delay_min: Option<i32>,
    delay_max: Option<i32>,
    asset_delivery: Option<String>,
    is_recorded: bool,
    is_default: bool,
    sort_order: i32,
    sse_events: Option<Value>,
    ws_rules: Option<Value>,
}

fn parse_optional_bool_query(ctx: &RequestContext, key: &str) -> Result<Option<bool>, ServerError> {
    let Some(raw) = ctx.query_param(key) else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.eq_ignore_ascii_case("true") || trimmed == "1" {
        Ok(Some(true))
    } else if trimmed.eq_ignore_ascii_case("false") || trimmed == "0" {
        Ok(Some(false))
    } else {
        Err(ServerError::validation_failed(
            format!("查询参数 `{key}` 必须为布尔值（true/false）"),
            format!("Query parameter `{key}` must be a boolean (true/false)"),
        ))
    }
}

fn parse_optional_env_scope_query(
    ctx: &RequestContext,
) -> Result<Option<EnvironmentScope>, ServerError> {
    match ctx.query_param("env_scope") {
        Some(raw) if !raw.trim().is_empty() => Ok(Some(validate_env_scope(&raw)?)),
        _ => Ok(None),
    }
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

fn match_type_str(mt: MatchType) -> &'static str {
    match mt {
        MatchType::Exact => "exact",
        MatchType::Template => "template",
        MatchType::Contains => "contains",
        MatchType::Regex => "regex",
    }
}

fn asset_kind_str(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Proto => "proto",
        AssetKind::DatasetCsv => "dataset_csv",
        AssetKind::MockAttachment => "mock_attachment",
    }
}

/// Maps [`SyncEntityKind`] to the SQL `simmock_sync_revisions.entity_kind` and key prefix.
///
/// Note: `SyncEntityKind::BankDatasource` serializes as `"bank_datasource"` in JSON wire types,
/// while PostgreSQL revisions and `entity_key` prefixes explicitly use `"bank_ds"`.
fn sync_entity_kind_str(kind: SyncEntityKind) -> Option<&'static str> {
    match kind {
        SyncEntityKind::Directory => Some("directory"),
        SyncEntityKind::Api => Some("api"),
        SyncEntityKind::Environment => Some("environment"),
        SyncEntityKind::BankDatasource => Some("bank_ds"),
        SyncEntityKind::BankSet => Some("bank_set"),
        SyncEntityKind::Scenario | SyncEntityKind::LoadPlan | SyncEntityKind::Request => None,
        SyncEntityKind::Asset => Some("asset"),
    }
}

fn json_object_to_string_map(val: &Value) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Null => continue,
                other => other.to_string(),
            };
            map.insert(k.clone(), s);
        }
    }
    map
}

fn json_object_to_value_map(val: &Value) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            map.insert(k.clone(), v.clone());
        }
    }
    map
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

fn normalize_directory_path_for_sync(raw: &str) -> Result<String, ServerError> {
    if raw.contains('\0') || raw.contains('\\') {
        return Err(ServerError::validation_failed(
            "目录路径包含非法字符（不允许 \\ 或空字符）",
            "Directory path contains invalid characters",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "目录路径不能为空",
            "Directory path must not be empty",
        ));
    }
    let mut segs = Vec::new();
    for seg in trimmed.split('/') {
        let s = seg.trim();
        if s.is_empty() {
            continue;
        }
        if s == "." || s == ".." {
            return Err(ServerError::validation_failed(
                "目录路径不允许包含 `.` 或 `..`",
                "Directory path must not contain `.` or `..`",
            ));
        }
        segs.push(s);
    }
    let out = if segs.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", segs.join("/"))
    };
    validate_max_chars(&out, 512, "目录路径", "Directory path")?;
    Ok(out)
}

fn extract_upstream_proxy_spec(project: &ProjectRecord) -> Option<UpstreamProxySpec> {
    let raw = project.upstream_proxy.as_ref()?;
    let obj = raw.as_object()?;
    let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let target_env_slug = obj
        .get("target_env_slug")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let record_on_miss = obj
        .get("record_on_miss")
        .or_else(|| obj.get("record_misses"))
        .and_then(Value::as_bool)
        .unwrap_or(project.record_misses);
    Some(UpstreamProxySpec {
        enabled,
        target_env_slug,
        record_on_miss,
    })
}

async fn load_project_envelope_from_db(
    conn: &mut sqlx::PgConnection,
    project: &ProjectRecord,
    include_local_envs: bool,
) -> Result<SimMockProjectEnvelope, ServerError> {
    let dir_rows = sqlx::query_as::<_, SyncDirRow>(
        r#"
        SELECT id, path
        FROM simmock_directories
        WHERE project_id = $1
        ORDER BY sort_order ASC, path ASC, created_at ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut directories = Vec::with_capacity(dir_rows.len());
    let mut dir_id_to_path = HashMap::with_capacity(dir_rows.len());
    for row in dir_rows {
        directories.push(row.path.clone());
        dir_id_to_path.insert(row.id, row.path);
    }

    let env_rows = sqlx::query_as::<_, SyncEnvRow>(
        r#"
        SELECT id, slug, name, scope, is_default, variables_json, secrets_ciphertext
        FROM simmock_environments
        WHERE project_id = $1
        ORDER BY scope ASC, is_default DESC, created_at ASC, slug ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut environments = Vec::new();
    for row in env_rows {
        let scope = validate_env_scope(&row.scope)?;
        if !include_local_envs && scope == EnvironmentScope::Local {
            continue;
        }
        let variables = parse_variables_json(&row.variables_json);
        environments.push(EnvironmentSpec {
            slug: row.slug,
            name: row.name,
            scope,
            is_default: row.is_default,
            variables,
        });
    }

    let api_rows = sqlx::query_as::<_, ApiRecord>(
        r#"
        SELECT
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        FROM simmock_apis
        WHERE project_id = $1
        ORDER BY sort_order ASC, priority DESC, created_at ASC, id ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let example_rows = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            e.id, e.api_id, e.name, e.match_headers, e.match_query, e.match_body, e.match_mode,
            e.match_path_params, e.pre_steps, e.status_code, e.response_headers, e.response_body,
            e.response_format, e.asset_refs, e.response_delay, e.delay_strategy, e.delay_min,
            e.delay_max, e.asset_delivery, e.is_recorded, e.is_default, e.sort_order,
            e.sse_events, e.ws_rules, e.latest_version_no, e.created_at, e.updated_at
        FROM simmock_api_examples e
        INNER JOIN simmock_apis a ON a.id = e.api_id
        WHERE a.project_id = $1
        ORDER BY e.sort_order ASC, e.created_at ASC, e.id ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let bank_op_id_rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        r#"
        SELECT o.id, o.key, s.slug
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.project_id = $1 AND s.owner_user_id IS NULL
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;
    let ops_by_id: HashMap<Uuid, (String, String)> = bank_op_id_rows
        .into_iter()
        .map(|(id, k, slug)| (id, (k, slug)))
        .collect();

    let mut examples_by_api: HashMap<Uuid, Vec<ExampleStub>> = HashMap::new();
    for ex in example_rows {
        let match_mode = if ex.match_mode.eq_ignore_ascii_case("any") {
            MatchMode::Any
        } else {
            MatchMode::All
        };
        let stub = ExampleStub {
            name: ex.name,
            match_headers: json_object_to_value_map(&ex.match_headers),
            match_query: json_object_to_value_map(&ex.match_query),
            match_body: json_object_to_value_map(&ex.match_body),
            match_mode,
            match_path_params: json_object_to_value_map(&ex.match_path_params),
            pre_steps: crate::bank::normalize_step_list_with_ops(&ex.pre_steps, &ops_by_id)
                .unwrap_or_else(|err| {
                    tracing::warn!(
                        project_id = %project.id,
                        example_id = %ex.id,
                        code = %err.code,
                        "Skipping invalid example pre_steps during project sync export"
                    );
                    Vec::new()
                }),
            status_code: u16::try_from(ex.status_code).unwrap_or(200),
            response_headers: json_object_to_string_map(&ex.response_headers),
            response_body: ex.response_body,
            response_format: ex.response_format,
            response_delay: u64::try_from(ex.response_delay.max(0)).unwrap_or(0),
            delay_strategy: ex.delay_strategy,
            delay_min: u64::try_from(ex.delay_min.unwrap_or(0).max(0)).unwrap_or(0),
            delay_max: u64::try_from(ex.delay_max.unwrap_or(0).max(0)).unwrap_or(0),
            asset_delivery: ex.asset_delivery.unwrap_or_else(|| "inline".to_string()),
            is_recorded: ex.is_recorded,
            sort_order: ex.sort_order,
            is_default: ex.is_default,
            sse_events: ex.sse_events.and_then(|v| serde_json::from_value(v).ok()),
            ws_rules: ex.ws_rules.and_then(|v| serde_json::from_value(v).ok()),
        };
        examples_by_api.entry(ex.api_id).or_default().push(stub);
    }

    let mut apis = Vec::with_capacity(api_rows.len());
    for row in api_rows {
        let protocol = match row.protocol.trim().to_ascii_lowercase().as_str() {
            "graphql" => ProtocolKind::Graphql,
            "sse" => ProtocolKind::Sse,
            "websocket" => ProtocolKind::Websocket,
            "grpc" => ProtocolKind::Grpc,
            _ => ProtocolKind::Http,
        };
        let match_type = match row.match_type.trim().to_ascii_lowercase().as_str() {
            "template" => MatchType::Template,
            "contains" => MatchType::Contains,
            "regex" => MatchType::Regex,
            _ => MatchType::Exact,
        };
        let directory_path = row
            .directory_id
            .and_then(|did| dir_id_to_path.get(&did))
            .cloned()
            .unwrap_or_default();
        let grpc: Option<GrpcMethodSpec> =
            row.grpc_spec.and_then(|v| serde_json::from_value(v).ok());
        let examples = examples_by_api.remove(&row.id).unwrap_or_default();

        apis.push(ApiSpec {
            protocol,
            directory_path,
            method: row.method,
            path: row.path,
            match_type,
            priority: row.priority,
            name: row.name,
            description: row.description,
            sort_order: row.sort_order,
            pre_steps: crate::bank::normalize_step_list_with_ops(&row.pre_steps, &ops_by_id)
                .unwrap_or_else(|err| {
                    tracing::warn!(
                        project_id = %project.id,
                        api_id = %row.id,
                        code = %err.code,
                        "Skipping invalid API pre_steps during project sync export"
                    );
                    Vec::new()
                }),
            post_steps: crate::bank::normalize_step_list_with_ops(&row.post_steps, &ops_by_id)
                .unwrap_or_else(|err| {
                    tracing::warn!(
                        project_id = %project.id,
                        api_id = %row.id,
                        code = %err.code,
                        "Skipping invalid API post_steps during project sync export"
                    );
                    Vec::new()
                }),
            grpc,
            assertions: serde_json::from_value(row.assertions).unwrap_or_default(),
            examples,
        });
    }

    let ds_rows = sqlx::query_as::<_, SyncDataSourceRow>(
        r#"
        SELECT
            id, key, name, scope, managed_by_server, db_type, host, port,
            database_name, username, secrets_ciphertext, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE project_id = $1
        ORDER BY created_at ASC, key ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut datasources = Vec::with_capacity(ds_rows.len());
    let mut ds_id_to_key = HashMap::with_capacity(ds_rows.len());
    for row in ds_rows {
        ds_id_to_key.insert(row.id, row.key.clone());
        let db_type = validate_db_type(&row.db_type)?;
        let is_preset = row.managed_by_server || row.preset_id.is_some();
        if is_preset {
            let preset_ref_id = row.preset_id.unwrap_or(row.id);
            datasources.push(DataSourceSpec {
                key: row.key,
                name: row.name,
                scope: EnvironmentScope::Server,
                managed_by_server: true,
                db_type,
                host: SERVER_MANAGED_SENTINEL.to_string(),
                port: None,
                database_name: SERVER_MANAGED_SENTINEL.to_string(),
                username: String::new(),
                secret_ref: Some(format!("server-preset://{preset_ref_id}")),
                is_enabled: row.is_enabled,
            });
        } else {
            let scope = validate_env_scope(&row.scope)?;
            let has_secret = row
                .secrets_ciphertext
                .as_deref()
                .is_some_and(|s| !s.is_empty());
            datasources.push(DataSourceSpec {
                key: row.key,
                name: row.name,
                scope,
                managed_by_server: false,
                db_type,
                host: row.host,
                port: row.port.and_then(|p| u16::try_from(p).ok()),
                database_name: row.database_name,
                username: row.username,
                secret_ref: has_secret
                    .then(|| format!("vault://server-ds/{}/{}", project.id, row.id)),
                is_enabled: row.is_enabled,
            });
        }
    }

    // Load all project variable sets with their owning variables and operations (including `http_call`).
    let bank_set_rows = sqlx::query_as::<_, SyncBankSetRow>(
        r#"
        SELECT id, slug, name, description, is_builtin
        FROM simmock_bank_variable_sets
        WHERE project_id = $1 AND owner_user_id IS NULL
        ORDER BY is_builtin DESC, sort_order ASC, slug ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let bank_var_rows = sqlx::query_as::<_, SyncBankVarRow>(
        r#"
        SELECT id, key, name, set_id, value, secrets_ciphertext, is_secret, source, description
        FROM simmock_bank_variables
        WHERE project_id = $1
        ORDER BY created_at ASC, key ASC, name ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut vars_by_set: HashMap<Uuid, Vec<BankVariableSpec>> = HashMap::new();
    for row in bank_var_rows {
        let value = if row.is_secret { None } else { row.value };
        vars_by_set
            .entry(row.set_id)
            .or_default()
            .push(BankVariableSpec {
                key: row.key,
                name: row.name,
                value,
                is_secret: row.is_secret,
                source: row.source,
                description: (!row.description.is_empty()).then_some(row.description),
            });
    }

    let bank_op_rows = sqlx::query_as::<_, SyncBankOpRow>(
        r#"
        SELECT
            set_id, key, name, op_type, datasource_id, sql_text, redis_command,
            redis_args, http_config, capture_rules, timeout_ms, max_rows, is_write
        FROM simmock_bank_operations
        WHERE project_id = $1 AND op_type IN ('db_query', 'redis_cmd', 'http_call')
        ORDER BY created_at ASC, key ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut ops_by_set: HashMap<Uuid, Vec<BankOperationSpec>> = HashMap::new();
    for row in bank_op_rows {
        let op_type = match row.op_type.as_str() {
            "redis_cmd" => BankOperationType::RedisCmd,
            "http_call" => BankOperationType::HttpCall,
            _ => BankOperationType::DbQuery,
        };
        let datasource_key = if op_type == BankOperationType::HttpCall {
            String::new()
        } else {
            row.datasource_id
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
                http_config: row
                    .http_config
                    .and_then(crate::bank::deserialize_bank_http_config),
                timeout_ms: u64::try_from(row.timeout_ms.max(0)).unwrap_or(5000),
                max_rows: u32::try_from(row.max_rows.max(1)).ok(),
                is_write: row.is_write,
                capture_rules: crate::bank::deserialize_capture_rules_preserving_regex(
                    &row.capture_rules,
                ),
            });
    }

    let mut bank_sets = Vec::with_capacity(bank_set_rows.len().max(1));
    for srow in bank_set_rows {
        let variables = vars_by_set.remove(&srow.id).unwrap_or_default();
        let operations = ops_by_set.remove(&srow.id).unwrap_or_default();
        bank_sets.push(BankVariableSetSpec {
            slug: srow.slug,
            name: srow.name,
            description: srow.description,
            is_builtin: srow.is_builtin,
            variables,
            operations,
        });
    }
    if bank_sets.is_empty() {
        bank_sets.push(BankVariableSetSpec {
            slug: "global".to_string(),
            name: "Global".to_string(),
            description: "Built-in global variable set".to_string(),
            is_builtin: true,
            variables: Vec::new(),
            operations: Vec::new(),
        });
    }

    let asset_rows = sqlx::query_as::<_, SyncAssetRow>(
        r#"
        SELECT id, asset_key, kind, name, relative_path, filename, mime_type, sha256, size_bytes, object_id
        FROM simmock_assets
        WHERE project_id = $1 AND kind IN ('proto', 'dataset_csv', 'mock_attachment')
        ORDER BY created_at ASC, asset_key ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut assets_manifest = Vec::with_capacity(asset_rows.len());
    for row in asset_rows {
        let kind = match row.kind.as_str() {
            "proto" => AssetKind::Proto,
            "dataset_csv" => AssetKind::DatasetCsv,
            _ => AssetKind::MockAttachment,
        };
        let relative_path =
            effective_sync_asset_relative_path(kind, &row.relative_path, &row.filename, &row.asset_key);
        assets_manifest.push(AssetManifestEntry {
            asset_key: row.asset_key,
            kind,
            relative_path,
            sha256: row.sha256,
            size_bytes: u64::try_from(row.size_bytes.max(0)).unwrap_or(0),
            mime_type: row.mime_type,
        });
    }

    let envelope = SimMockProjectEnvelope {
        format: PROJECT_FORMAT.to_string(),
        exported_at: Utc::now().to_rfc3339(),
        project: ProjectMeta {
            code: project.code.clone(),
            name: project.name.clone(),
            description: project.description.clone(),
            faker_locale: project.faker_locale.clone(),
            base_path: project.base_path.clone(),
            default_port: u16::try_from(project.default_port).unwrap_or(8080),
            global_headers: json_object_to_string_map(&project.global_headers),
            upstream_proxy: extract_upstream_proxy_spec(project),
        },
        directories,
        environments,
        apis,
        bank: BankSpec {
            datasources,
            sets: bank_sets,
        },
        scenarios: Vec::new(),
        load_plans: Vec::new(),
        assets_manifest,
    };

    validate_project_secrets(&envelope).map_err(map_protocol_err)?;
    Ok(envelope)
}

fn compute_base_hashes(
    envelope: &SimMockProjectEnvelope,
    include_local_envs: bool,
) -> Result<BTreeMap<String, String>, ServerError> {
    let plan = compute_project_sync_plan(&BTreeMap::new(), envelope, envelope, include_local_envs)
        .map_err(map_protocol_err)?;
    let mut hashes = BTreeMap::new();
    for item in plan.items {
        if let Some(h) = item.local_hash {
            hashes.insert(item.entity_key, h);
        }
    }
    Ok(hashes)
}

fn compute_project_revision(base_hashes: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (k, v) in base_hashes {
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

/// `GET /api/projects/{project_ref}/sync/pull` — exports project envelope and entity `base_hashes` (`Viewer+`).
pub async fn sync_pull(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let env_scope = parse_optional_env_scope_query(ctx)?;
    let include_local_opt = parse_optional_bool_query(ctx, "include_local_envs")?;
    if env_scope == Some(EnvironmentScope::Local) && include_local_opt == Some(false) {
        return Err(ServerError::validation_failed(
            "参数冲突：env_scope=local 与 include_local_envs=false 不能同时使用",
            "Conflicting parameters: `env_scope=local` cannot be combined with `include_local_envs=false`",
        ));
    }
    let include_local_envs = match env_scope {
        Some(EnvironmentScope::Server) => false,
        Some(EnvironmentScope::Local) | None => include_local_opt.unwrap_or(true),
    };

    let mut tx = ctx.state.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let envelope = load_project_envelope_from_db(&mut tx, &project, include_local_envs).await?;
    tx.commit().await?;
    let base_hashes = compute_base_hashes(&envelope, include_local_envs)?;
    let project_revision = compute_project_revision(&base_hashes);

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "project": envelope,
            "base_hashes": base_hashes,
            "project_revision": project_revision
        }),
    ))
}

struct ParsedPushRequest {
    project_val: Value,
    base_hashes: Option<BTreeMap<String, String>>,
    include_local_envs: Option<bool>,
    conflict_strategy: Option<String>,
    expected_revision: Option<String>,
    confirm_secret_drop: bool,
}

fn parse_sync_push_body(raw: Value) -> Result<ParsedPushRequest, ServerError> {
    if raw.get("format").and_then(Value::as_str) == Some(PROJECT_FORMAT) {
        return Ok(ParsedPushRequest {
            project_val: raw,
            base_hashes: None,
            include_local_envs: None,
            conflict_strategy: None,
            expected_revision: None,
            confirm_secret_drop: false,
        });
    }

    let Some(obj) = raw.as_object() else {
        return Err(ServerError::bad_request(
            "同步推送请求体必须为 JSON 对象",
            "Sync push request body must be a JSON object",
        ));
    };

    let Some(project_val) = obj.get("project").filter(|v| v.is_object()).cloned() else {
        return Err(ServerError::bad_request(
            "同步推送请求体缺少有效的 `project` 字段",
            "Sync push request body is missing a valid `project` object",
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

    let include_local_envs = match obj.get("include_local_envs") {
        None | Some(Value::Null) => None,
        Some(val) => Some(val.as_bool().ok_or_else(|| {
            ServerError::validation_failed(
                "include_local_envs 必须为布尔值",
                "`include_local_envs` must be a boolean",
            )
        })?),
    };

    let conflict_strategy = match obj.get("conflict_strategy") {
        None | Some(Value::Null) => None,
        Some(val) => {
            let s = val.as_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "conflict_strategy 必须为字符串",
                    "`conflict_strategy` must be a string",
                )
            })?;
            let norm = s.trim().to_ascii_lowercase();
            if !matches!(norm.as_str(), "fail" | "local" | "force_local") {
                return Err(ServerError::validation_failed(
                    "conflict_strategy 仅支持 fail、local 或 force_local",
                    "`conflict_strategy` must be one of fail, local, or force_local",
                ));
            }
            Some(norm)
        }
    };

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

    let confirm_secret_drop = match obj.get("confirm_secret_drop") {
        None | Some(Value::Null) => false,
        Some(val) => val.as_bool().ok_or_else(|| {
            ServerError::validation_failed(
                "confirm_secret_drop 必须为布尔值",
                "`confirm_secret_drop` must be a boolean",
            )
        })?,
    };

    Ok(ParsedPushRequest {
        project_val,
        base_hashes,
        include_local_envs,
        conflict_strategy,
        expected_revision,
        confirm_secret_drop,
    })
}

fn normalize_incoming_envelope(incoming: &mut SimMockProjectEnvelope) -> Result<(), ServerError> {
    incoming.project.name = incoming.project.name.trim().to_string();
    incoming.project.faker_locale = incoming.project.faker_locale.trim().to_string();
    incoming.project.base_path = incoming.project.base_path.trim().to_string();

    for dir in &mut incoming.directories {
        *dir = normalize_directory_path_for_sync(dir)?;
    }

    for env in &mut incoming.environments {
        env.slug = env.slug.trim().to_string();
        env.name = env.name.trim().to_string();
        for var in &mut env.variables {
            var.key = var.key.trim().to_string();
        }
    }

    for api in &mut incoming.apis {
        if !api.directory_path.trim().is_empty() {
            api.directory_path = normalize_directory_path_for_sync(&api.directory_path)?;
        } else {
            api.directory_path.clear();
        }
        api.method = api.method.trim().to_ascii_uppercase();
        api.path = api.path.trim().to_string();
        api.name = api.name.trim().to_string();
        for ex in &mut api.examples {
            ex.name = ex.name.trim().to_string();
        }
    }

    for ds in &mut incoming.bank.datasources {
        ds.key = ds.key.trim().to_string();
        ds.name = ds.name.trim().to_string();
        ds.host = ds.host.trim().to_string();
        ds.database_name = ds.database_name.trim().to_string();
        ds.username = ds.username.trim().to_string();
    }

    for set in &mut incoming.bank.sets {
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

    // Server has decommissioned scenarios and load plans.
    incoming.scenarios.clear();
    incoming.load_plans.clear();

    for asset in &mut incoming.assets_manifest {
        asset.asset_key = asset.asset_key.trim().to_string();
        asset.relative_path = asset.relative_path.trim().to_string();
        asset.sha256 = asset.sha256.trim().to_string();
        asset.mime_type = asset.mime_type.trim().to_string();
    }

    Ok(())
}

fn validate_incoming_envelope(incoming: &SimMockProjectEnvelope) -> Result<(), ServerError> {
    let proj_name = incoming.project.name.trim();
    if proj_name.is_empty() {
        return Err(ServerError::validation_failed(
            "项目名称不能为空",
            "Project name must not be empty",
        ));
    }
    validate_max_chars(proj_name, 120, "项目名称", "Project name")?;
    validate_max_chars(&incoming.project.faker_locale, 16, "faker_locale", "faker_locale")?;
    validate_max_chars(&incoming.project.base_path, 255, "base_path", "base_path")?;
    if incoming.project.default_port == 0 {
        return Err(ServerError::validation_failed(
            "默认端口 default_port 必须在 1 到 65535 之间",
            "Project `default_port` must be between 1 and 65535",
        ));
    }

    let mut seen_dirs = BTreeSet::new();
    for dir in &incoming.directories {
        let norm = normalize_directory_path_for_sync(dir)?;
        if !seen_dirs.insert(norm.clone()) {
            return Err(ServerError::validation_failed(
                format!("目录路径重复 `{norm}`"),
                format!("Duplicate directory path `{norm}`"),
            ));
        }
    }

    let mut seen_env_slugs = BTreeSet::new();
    let mut default_env_by_scope: BTreeSet<&'static str> = BTreeSet::new();
    for env in &incoming.environments {
        let slug = validate_env_slug(&env.slug)?;
        if !seen_env_slugs.insert(slug.clone()) {
            return Err(ServerError::validation_failed(
                format!("环境中存在重复的 slug `{slug}`"),
                format!("Duplicate environment slug `{slug}`"),
            ));
        }
        validate_env_name(&env.name)?;
        let _ = validate_and_sanitize_env_variables(env.variables.clone())?;
        let scope_key = env_scope_str(env.scope);
        if env.is_default && !default_env_by_scope.insert(scope_key) {
            return Err(ServerError::validation_failed(
                format!("同一作用域 `{scope_key}` 不允许存在多个默认环境"),
                format!("Multiple default environments declared in scope `{scope_key}`"),
            ));
        }
    }

    let mut seen_api_routes = BTreeSet::new();
    for api in &incoming.apis {
        if !api.directory_path.trim().is_empty() {
            normalize_directory_path_for_sync(&api.directory_path)?;
        }
        let method = api.method.trim().to_ascii_uppercase();
        if method.is_empty() || method.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ServerError::validation_failed(
                "接口方法 method 无效",
                "Invalid API `method`",
            ));
        }
        validate_max_chars(&method, 16, "接口方法 method", "API `method`")?;

        let path = api.path.trim();
        if path.is_empty() || path.chars().any(char::is_control) {
            return Err(ServerError::validation_failed(
                "接口路径 path 无效",
                "Invalid API `path`",
            ));
        }
        validate_max_chars(path, 512, "接口路径 path", "API `path`")?;

        let api_name = api.name.trim();
        if api_name.is_empty() {
            return Err(ServerError::validation_failed(
                "接口名称不能为空",
                "API name must not be empty",
            ));
        }
        validate_max_chars(api_name, 120, "接口名称", "API name")?;

        let route_key = (protocol_str(api.protocol), method, path.to_string());
        if !seen_api_routes.insert(route_key) {
            return Err(ServerError::validation_failed(
                format!("重复的接口路由: {} {}", api.method, api.path),
                format!("Duplicate API route: {} {}", api.method, api.path),
            ));
        }

        let mut seen_ex_names = BTreeSet::new();
        let mut default_ex_count = 0usize;
        for ex in &api.examples {
            if ex.is_default {
                default_ex_count += 1;
            }
            let ex_name = ex.name.trim();
            if ex_name.is_empty() {
                return Err(ServerError::validation_failed(
                    "示例名称不能为空",
                    "Example name must not be empty",
                ));
            }
            validate_max_chars(ex_name, 120, "示例名称", "Example name")?;
            if !seen_ex_names.insert(ex_name.to_string()) {
                return Err(ServerError::validation_failed(
                    format!("接口 `{}` 下存在重复的示例名称 `{ex_name}`", api.name),
                    format!("Duplicate example name `{ex_name}` on API `{}`", api.name),
                ));
            }
            if !(100..=599).contains(&ex.status_code) {
                return Err(ServerError::validation_failed(
                    "HTTP 状态码 status_code 必须在 100 到 599 之间",
                    "`status_code` must be between 100 and 599",
                ));
            }
            if ex.delay_min > ex.delay_max && ex.delay_max > 0 {
                return Err(ServerError::validation_failed(
                    "delay_min 不能大于 delay_max",
                    "`delay_min` must be <= `delay_max`",
                ));
            }
        }
        if default_ex_count > 1 {
            return Err(ServerError::validation_failed(
                format!(
                    "接口 `{} {}` 下不允许存在多个默认示例 (is_default)",
                    api.method, api.path
                ),
                format!(
                    "Multiple default examples (`is_default=true`) declared on API `{} {}`",
                    api.method, api.path
                ),
            ));
        }
    }

    let mut seen_ds_keys = BTreeSet::new();
    for ds in &incoming.bank.datasources {
        let key = validate_bank_key(&ds.key, "数据源 key", "Datasource `key`")?;
        if !seen_ds_keys.insert(key.clone()) {
            return Err(ServerError::validation_failed(
                format!("重复的数据源 key `{key}`"),
                format!("Duplicate datasource key `{key}`"),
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
        if !ds.managed_by_server {
            validate_port_opt(ds.port.map(i32::from), ds.db_type)?;
            validate_and_normalize_connection_target(ds.db_type, &ds.host, &ds.database_name)?;
            validate_max_chars(ds.username.trim(), 120, "数据源用户名", "Datasource `username`")?;
        }
    }

    let mut seen_set_slugs = BTreeSet::new();
    let mut seen_var_keys = BTreeSet::new();
    let mut seen_var_slots = BTreeSet::new();
    let mut seen_op_keys = BTreeSet::new();
    for set in &incoming.bank.sets {
        validate_bank_set_slug(&set.slug).map_err(map_protocol_err)?;
        if !seen_set_slugs.insert(set.slug.clone()) {
            return Err(ServerError::validation_failed(
                format!("重复的变量集 slug `{}`", set.slug),
                format!("Duplicate bank variable set slug `{}`", set.slug),
            ));
        }
        if set.is_builtin && set.slug != "global" {
            return Err(ServerError::validation_failed(
                format!("非 global 变量集 `{}` 不允许标记 is_builtin=true", set.slug),
                format!("Non-global variable set `{}` cannot set `is_builtin=true`", set.slug),
            ));
        }
        let set_name = set.name.trim();
        if set_name.is_empty() {
            return Err(ServerError::validation_failed(
                format!("变量集 `{}` 名称不能为空", set.slug),
                format!("Bank variable set `{}` name must not be empty", set.slug),
            ));
        }
        validate_max_chars(set_name, 120, "变量集名称", "Bank variable set name")?;
        validate_max_chars(&set.description, 500, "变量集描述", "Bank variable set description")?;

        for var in &set.variables {
            let key = validate_bank_key(&var.key, "变量 key", "Bank variable `key`")?;
            if !seen_var_keys.insert((set.slug.clone(), key.clone())) {
                return Err(ServerError::validation_failed(
                    format!("重复的数据银行变量 key `{key}`"),
                    format!("Duplicate bank variable key `{key}`"),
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
            if !seen_var_slots.insert((set.slug.clone(), name.to_string())) {
                return Err(ServerError::validation_failed(
                    format!("同一变量集合下存在重复的数据银行变量 `{name}`"),
                    format!(
                        "Duplicate bank variable `(set_slug, name)` for `{name}` in `{}`",
                        set.slug
                    ),
                ));
            }
        }
        for op in &set.operations {
            let key = validate_bank_key(&op.key, "操作 key", "Bank operation `key`")?;
            if !seen_op_keys.insert(key.clone()) {
                return Err(ServerError::validation_failed(
                    format!("重复的数据银行操作 key `{key}`"),
                    format!("Duplicate bank operation key `{key}`"),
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
                validate_max_chars(cmd.trim(), 64, "Redis 命令 redis_command", "Bank operation `redis_command`")?;
            }
            if op.op_type == BankOperationType::HttpCall {
                if !op.datasource_key.trim().is_empty() {
                    return Err(ServerError::validation_failed(
                        format!("http_call 操作 `{key}` 不允许绑定 datasource_key"),
                        format!("`http_call` operation `{key}` must not bind `datasource_key`"),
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
            let rules_val =
                serde_json::to_value(&op.capture_rules).map_err(|_| ServerError::internal_error())?;
            let _ = parse_capture_rules(&rules_val)?;
        }
    }

    let mut seen_asset_keys = BTreeSet::new();
    for asset in &incoming.assets_manifest {
        let key = validate_bank_key(&asset.asset_key, "asset_key", "asset_key")?;
        if !seen_asset_keys.insert(key.clone()) {
            return Err(ServerError::validation_failed(
                format!("重复的资源 key `{key}`"),
                format!("Duplicate asset_key `{key}`"),
            ));
        }
        validate_sha256_hex(&asset.sha256)?;
        validate_sync_asset_relative_path(&asset.relative_path)?;
        validate_max_chars(&asset.mime_type, 120, "mime_type", "mime_type")?;
    }

    Ok(())
}

fn conflict_response(plan: &SyncPlan, request_id: &str) -> Response<Full<Bytes>> {
    let (message_zh, message_en) = if plan.conflict_count > 0 && plan.pull_count > 0 {
        (
            format!(
                "检测到 {} 项三路同步冲突及 {} 项未拉取远端变更，请先拉取合并或显式强制推送",
                plan.conflict_count, plan.pull_count
            ),
            format!(
                "Detected {} three-way sync conflicts and {} unpulled remote changes; pull and merge or force push",
                plan.conflict_count, plan.pull_count
            ),
        )
    } else if plan.conflict_count > 0 {
        (
            format!(
                "检测到 {} 项三路同步冲突，请先解决冲突或显式强制推送",
                plan.conflict_count
            ),
            format!(
                "Detected {} three-way sync conflicts; resolve conflicts or force push",
                plan.conflict_count
            ),
        )
    } else {
        (
            format!(
                "检测到 {} 项未拉取的远端变更，请先执行 sync pull 合并或显式强制推送",
                plan.pull_count
            ),
            format!(
                "Detected {} unpulled remote changes; run sync pull to merge or force push",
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

/// Validates a sync manifest asset `relative_path`: non-empty, relative, no `\`/NUL, and no
/// empty, `.` or `..` segments.
fn validate_sync_asset_relative_path(raw: &str) -> Result<(), ServerError> {
    let trimmed = raw.trim();
    validate_max_chars(trimmed, 512, "relative_path", "relative_path")?;
    let invalid = trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.contains('\\')
        || trimmed.starts_with('/')
        || trimmed.chars().any(char::is_control)
        || trimmed
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..");
    if invalid {
        return Err(ServerError::validation_failed(
            format!("资源 relative_path `{trimmed}` 非法：不能为空、以 `/` 开头或包含 `\\`、空字符、`.`/`..`/空片段"),
            "`relative_path` must be a non-empty relative path without `\\`, NUL, `.`, `..`, or empty segments",
        ));
    }
    Ok(())
}

/// Computes the effective workspace-relative path exported in `sync/pull` so legacy assets
/// created without `relative_path` never produce an empty (unmaterializable) path for clients.
fn effective_sync_asset_relative_path(
    kind: AssetKind,
    relative_path: &str,
    filename: &str,
    asset_key: &str,
) -> String {
    let trimmed = relative_path.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let prefix = match kind {
        AssetKind::Proto => "protos",
        AssetKind::DatasetCsv => "datasets",
        AssetKind::MockAttachment => "assets",
    };
    let clean = |raw: &str| -> String {
        raw.trim()
            .chars()
            .map(|c| {
                if c.is_control() || matches!(c, '/' | '\\' | '"') {
                    '_'
                } else {
                    c
                }
            })
            .take(200)
            .collect::<String>()
    };
    let mut name = clean(filename);
    if name.is_empty() || name.chars().all(|c| c == '.') {
        name = clean(asset_key);
    }
    if name.is_empty() || name.chars().all(|c| c == '.') {
        name = "asset.bin".to_string();
    }
    let candidate = format!("{prefix}/{name}");
    if candidate.eq_ignore_ascii_case("assets/assets.json") {
        format!("assets/{}-assets.json", clean(asset_key))
    } else {
        candidate
    }
}

fn derive_asset_filename(relative_path: &str, asset_key: &str) -> String {
    let raw = relative_path
        .trim()
        .rsplit('/')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .unwrap_or(asset_key.trim());
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | '"') { '_' } else { c })
        .take(255)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "asset.bin".to_string()
    } else {
        cleaned
    }
}

fn allocate_unique_asset_name(
    used_names: &mut BTreeSet<String>,
    preferred: &str,
    asset_key: &str,
    sha256: &str,
) -> String {
    let pref_trimmed: String = preferred.trim().chars().take(120).collect();
    if !pref_trimmed.is_empty() && used_names.insert(pref_trimmed.clone()) {
        return pref_trimmed;
    }
    let key_trimmed: String = asset_key.trim().chars().take(120).collect();
    if !key_trimmed.is_empty() && used_names.insert(key_trimmed.clone()) {
        return key_trimmed;
    }
    let prefix: String = asset_key.trim().chars().take(100).collect();
    let candidate = format!("{prefix}-{}", &sha256[..8.min(sha256.len())]);
    if used_names.insert(candidate.clone()) {
        return candidate;
    }
    let fallback = format!("asset-{}", Uuid::new_v4().simple());
    let truncated: String = fallback.chars().take(120).collect();
    used_names.insert(truncated.clone());
    truncated
}

async fn trim_example_versions_conn<'e, E>(
    executor: E,
    example_id: Uuid,
) -> Result<(), ServerError>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query(
        r#"
        DELETE FROM simmock_example_versions
        WHERE example_id = $1
          AND id NOT IN (
              SELECT id
              FROM simmock_example_versions
              WHERE example_id = $1
              ORDER BY version_no DESC
              LIMIT 50
          )
        "#,
    )
    .bind(example_id)
    .execute(executor)
    .await?;
    Ok(())
}

enum SyncTxError {
    Server(ServerError),
    Sqlx(sqlx::Error),
}

impl From<ServerError> for SyncTxError {
    fn from(err: ServerError) -> Self {
        Self::Server(err)
    }
}

impl From<sqlx::Error> for SyncTxError {
    fn from(err: sqlx::Error) -> Self {
        Self::Sqlx(err)
    }
}

fn map_sync_tx_error(err: SyncTxError) -> ServerError {
    match err {
        SyncTxError::Server(se) => se,
        SyncTxError::Sqlx(db_err) => {
            if unique_violation_constraint(&db_err).is_some() {
                ServerError::conflict(
                    "同步写入发生唯一约束冲突，请检查重复键值后重试",
                    "Sync write encountered a unique constraint conflict",
                )
            } else if is_foreign_key_violation(&db_err) {
                ServerError::not_found(
                    "同步引用的项目或关联资源不存在",
                    "Referenced project or entity does not exist",
                )
            } else {
                ServerError::from(db_err)
            }
        }
    }
}

enum SyncPushTxOutcome {
    Conflict(Box<SyncPlan>),
    SecretDropConfirmationRequired(Vec<String>),
    Applied {
        project_code: String,
        base_hashes: BTreeMap<String, String>,
        project_revision: String,
        missing_asset_blobs: Vec<String>,
        pending_storage_cleanups: Vec<(String, Option<String>)>,
    },
}

/// `POST /api/projects/{project_ref}/sync/push` — applies three-way validated project sync (`Member+`).
pub async fn sync_push(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let env_scope = parse_optional_env_scope_query(ctx)?;
    let raw_body: Value = ctx.parse_json()?;
    let parsed = parse_sync_push_body(raw_body)?;

    if env_scope == Some(EnvironmentScope::Local) && parsed.include_local_envs == Some(false) {
        return Err(ServerError::validation_failed(
            "参数冲突：env_scope=local 与 include_local_envs=false 不能同时使用",
            "Conflicting parameters: `env_scope=local` cannot be combined with `include_local_envs=false`",
        ));
    }

    // Reject plaintext secret fields in raw JSON immediately before typed deserialization.
    validate_project_json_secrets(&parsed.project_val).map_err(map_protocol_err)?;
    let mut incoming_project: SimMockProjectEnvelope =
        serde_json::from_value(parsed.project_val.clone()).map_err(|_| {
            ServerError::validation_failed(
                "同步项目契约反序列化失败，请检查字段类型与格式",
                "Failed to deserialize SimMockProjectEnvelope payload",
            )
        })?;

    if !incoming_project
        .project
        .code
        .trim()
        .eq_ignore_ascii_case(&project.code)
    {
        return Err(ServerError::validation_failed(
            format!(
                "推送报文项目编码 `{}` 与目标项目 `{}` 不匹配",
                incoming_project.project.code, project.code
            ),
            format!(
                "Incoming project code `{}` does not match target project `{}`",
                incoming_project.project.code, project.code
            ),
        ));
    }

    // Normalize and strip decommissioned scenario runtime fields before secret validation (P2-9).
    normalize_incoming_envelope(&mut incoming_project)?;
    validate_project_secrets(&incoming_project).map_err(map_protocol_err)?;
    validate_incoming_envelope(&incoming_project)?;

    let effective_include_local_envs = match env_scope {
        Some(EnvironmentScope::Server) => false,
        Some(EnvironmentScope::Local) | None => parsed.include_local_envs.unwrap_or(true),
    };
    let force_local = matches!(
        parsed.conflict_strategy.as_deref(),
        Some("local" | "force_local")
    );

    let mut tx = ctx.state.pool.begin().await?;
    let outcome = sync_push_tx(
        &mut tx,
        ctx,
        &principal,
        &project,
        &incoming_project,
        env_scope,
        effective_include_local_envs,
        force_local,
        &parsed,
    )
    .await
    .map_err(map_sync_tx_error)?;

    match outcome {
        SyncPushTxOutcome::Conflict(plan) => Ok(conflict_response(&plan, &ctx.request_id)),
        SyncPushTxOutcome::SecretDropConfirmationRequired(dropped_secret_keys) => Ok(json_response(
            StatusCode::CONFLICT,
            &json!({
                "error": {
                    "code": "server.sync_secret_drop_confirmation_required",
                    "message_zh": format!(
                        "此次同步将清除 {} 个已有环境 Secret 键（{}），请传 confirm_secret_drop=true 后重试",
                        dropped_secret_keys.len(),
                        dropped_secret_keys.join(", ")
                    ),
                    "message_en": format!(
                        "Sync push would drop {} existing environment secret key(s) ({}); pass `confirm_secret_drop: true` to confirm",
                        dropped_secret_keys.len(),
                        dropped_secret_keys.join(", ")
                    ),
                    "request_id": ctx.request_id
                },
                "dropped_secret_keys": dropped_secret_keys
            }),
        )),
        SyncPushTxOutcome::Applied {
            project_code,
            base_hashes,
            project_revision,
            missing_asset_blobs,
            pending_storage_cleanups,
        } => {
            tx.commit()
                .await
                .map_err(|err| map_sync_tx_error(SyncTxError::Sqlx(err)))?;
            ctx.state.invalidate_gateway_cache(project.id).await;
            for (source, storage_key) in pending_storage_cleanups {
                crate::storage::delete_physical_object_best_effort(
                    &ctx.state,
                    &source,
                    storage_key.as_deref(),
                )
                .await;
            }
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": true,
                    "synced": true,
                    "project_code": project_code,
                    "base_hashes": base_hashes,
                    "project_revision": project_revision,
                    "missing_asset_blobs": missing_asset_blobs
                }),
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn sync_push_tx(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    ctx: &RequestContext,
    principal: &crate::auth::AuthPrincipal,
    project: &ProjectRecord,
    incoming_project: &SimMockProjectEnvelope,
    env_scope: Option<EnvironmentScope>,
    effective_include_local_envs: bool,
    force_local: bool,
    parsed: &ParsedPushRequest,
) -> Result<SyncPushTxOutcome, SyncTxError> {
    let actor_user_id = principal.as_user().map(|u| u.user_id);

    let locked_project = sqlx::query_as::<_, ProjectRecord>(
        r#"
        SELECT
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        FROM simmock_projects
        WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;

    let current_server_full =
        load_project_envelope_from_db(tx, &locked_project, true).await?;

    if let Some(ref expected_rev) = parsed.expected_revision {
        let current_rev_hashes =
            compute_base_hashes(&current_server_full, effective_include_local_envs)?;
        let current_rev = compute_project_revision(&current_rev_hashes);
        if expected_rev != &current_rev {
            return Err(SyncTxError::Server(ServerError::new(
                StatusCode::CONFLICT,
                "sync.revision_mismatch",
                format!(
                    "项目修订版本不匹配：期望 `{expected_rev}`，当前为 `{current_rev}`，请先拉取最新快照"
                ),
                format!(
                    "Project revision mismatch: expected `{expected_rev}`, current `{current_rev}`; pull latest snapshot first"
                ),
            )));
        }
    }

    // Enforce three-way sync conflict detection even when `base_hashes` is omitted (P0-5),
    // using an empty baseline unless explicit `conflict_strategy = "local"|"force_local"` is set.
    if !force_local {
        let filtered_base: BTreeMap<String, String> = parsed
            .base_hashes
            .as_ref()
            .map(|client_base| {
                client_base
                    .iter()
                    .filter(|(k, _)| !k.starts_with("scenario:") && !k.starts_with("load_plan:"))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let plan = compute_project_sync_plan(
            &filtered_base,
            incoming_project,
            &current_server_full,
            effective_include_local_envs,
        )
        .map_err(map_protocol_err)?;
        if plan.conflict_count > 0 || plan.pull_count > 0 {
            return Ok(SyncPushTxOutcome::Conflict(Box::new(plan)));
        }
    }

    // 1. Update safe project metadata (preserving owner_id, is_public, is_disabled, cors_origins, default_datasource_id).
    let global_headers_json =
        serde_json::to_value(&incoming_project.project.global_headers)
            .map_err(|_| ServerError::internal_error())?;
    let (new_upstream_proxy, new_record_misses) = match incoming_project.project.upstream_proxy {
        Some(ref up) => {
            let mut obj = Map::new();
            obj.insert("enabled".to_string(), Value::Bool(up.enabled));
            obj.insert(
                "target_env_slug".to_string(),
                Value::String(up.target_env_slug.clone()),
            );
            obj.insert("record_on_miss".to_string(), Value::Bool(up.record_on_miss));
            if let Some(existing_base_url) = locked_project
                .upstream_proxy
                .as_ref()
                .and_then(|v| v.get("base_url"))
                .cloned()
            {
                obj.insert("base_url".to_string(), existing_base_url);
            }
            (Some(Value::Object(obj)), up.record_on_miss)
        }
        None => (None, locked_project.record_misses),
    };

    let updated_project = sqlx::query_as::<_, ProjectRecord>(
        r#"
        UPDATE simmock_projects
        SET name = $1,
            description = $2,
            faker_locale = $3,
            base_path = $4,
            default_port = $5,
            global_headers = $6,
            upstream_proxy = $7,
            record_misses = $8,
            updated_at = NOW()
        WHERE id = $9
        RETURNING
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        "#,
    )
    .bind(incoming_project.project.name.trim())
    .bind(&incoming_project.project.description)
    .bind(incoming_project.project.faker_locale.trim())
    .bind(incoming_project.project.base_path.trim())
    .bind(i32::from(incoming_project.project.default_port))
    .bind(&global_headers_json)
    .bind(&new_upstream_proxy)
    .bind(new_record_misses)
    .bind(project.id)
    .fetch_one(&mut **tx)
    .await?;

    // 2. Sync directories.
    let mut normalized_dirs: Vec<String> = Vec::new();
    let mut seen_dir_paths = BTreeSet::new();
    for raw_dir in &incoming_project.directories {
        let p = normalize_directory_path_for_sync(raw_dir)?;
        if seen_dir_paths.insert(p.clone()) {
            normalized_dirs.push(p);
        }
    }
    for api in &incoming_project.apis {
        if !api.directory_path.trim().is_empty() {
            let p = normalize_directory_path_for_sync(&api.directory_path)?;
            if seen_dir_paths.insert(p.clone()) {
                normalized_dirs.push(p);
            }
        }
    }

    let existing_dirs = sqlx::query_as::<_, SyncDirRow>(
        "SELECT id, path FROM simmock_directories WHERE project_id = $1",
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;
    for existing in existing_dirs {
        if !seen_dir_paths.contains(&existing.path) {
            sqlx::query("DELETE FROM simmock_directories WHERE id = $1")
                .bind(existing.id)
                .execute(&mut **tx)
                .await?;
        }
    }

    // Sort shortest paths first so parent directories are created before children.
    normalized_dirs.sort_by(|a, b| a.matches('/').count().cmp(&b.matches('/').count()).then_with(|| a.cmp(b)));
    let mut dir_path_to_id: HashMap<String, Uuid> = HashMap::new();
    for (idx, path) in normalized_dirs.iter().enumerate() {
        let parent_id = path
            .rfind('/')
            .filter(|&pos| pos > 0)
            .and_then(|pos| dir_path_to_id.get(&path[..pos]).copied());
        let name = path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("root");
        let name_trimmed: String = name.chars().take(120).collect();
        let sort_order = i32::try_from(idx).unwrap_or(0);
        let payload = DirectoryCanonicalPayload {
            parent_id,
            path,
            name: &name_trimmed,
            sort_order,
        };
        let hash = canonical_sha256(&payload).map_err(|_| ServerError::internal_error())?;

        let dir_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_directories (project_id, parent_id, path, name, sort_order, canonical_hash)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (project_id, path) DO UPDATE
                SET parent_id = EXCLUDED.parent_id,
                    name = EXCLUDED.name,
                    sort_order = EXCLUDED.sort_order,
                    canonical_hash = EXCLUDED.canonical_hash,
                    updated_at = NOW()
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(parent_id)
        .bind(path)
        .bind(&name_trimmed)
        .bind(sort_order)
        .bind(&hash)
        .fetch_one(&mut **tx)
        .await?;
        dir_path_to_id.insert(path.clone(), dir_id);
    }

    // 3. Sync dual-track environments (respecting env_scope / include_local_envs, preserving secrets_ciphertext).
    let sync_local_track = effective_include_local_envs;
    let sync_server_track = env_scope != Some(EnvironmentScope::Local);

    let existing_envs = sqlx::query_as::<_, SyncEnvRow>(
        r#"
        SELECT id, slug, name, scope, is_default, variables_json, secrets_ciphertext
        FROM simmock_environments
        WHERE project_id = $1
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;

    let mut existing_env_by_slug: HashMap<String, SyncEnvRow> = existing_envs
        .into_iter()
        .map(|e| (e.slug.clone(), e))
        .collect();

    let mut kept_env_slugs = BTreeSet::new();
    let mut dropped_secret_keys: Vec<String> = Vec::new();
    for env in &incoming_project.environments {
        let should_apply = match env.scope {
            EnvironmentScope::Local => sync_local_track,
            EnvironmentScope::Server => sync_server_track,
        };
        if !should_apply {
            continue;
        }
        let slug = validate_env_slug(&env.slug)?;
        let name = validate_env_name(&env.name)?;
        let scope_str = env_scope_str(env.scope);
        let sanitized_vars = validate_and_sanitize_env_variables(env.variables.clone())?;
        let variables_json =
            serde_json::to_value(&sanitized_vars).map_err(|_| ServerError::internal_error())?;

        let sanitized_spec = EnvironmentSpec {
            slug: slug.clone(),
            name: name.clone(),
            scope: env.scope,
            is_default: env.is_default,
            variables: sanitized_vars.clone(),
        };
        let canonical_hash = simmock_protocol::environment_canonical_sha256(&sanitized_spec)
            .map_err(|_| ServerError::internal_error())?;

        if let Some(existing) = existing_env_by_slug.remove(&slug) {
            if existing.scope != scope_str {
                return Err(SyncTxError::Server(ServerError::conflict(
                    format!(
                        "环境 `{slug}` 作用域冲突：服务端为 `{}`，推送为 `{scope_str}`",
                        existing.scope
                    ),
                    format!(
                        "Environment `{slug}` scope conflict: server has `{}`, push has `{scope_str}`",
                        existing.scope
                    ),
                )));
            }
            let retained_ct = if let Some(ct) = existing.secrets_ciphertext.as_deref().filter(|s| !s.is_empty()) {
                let mut secret_map = decrypt_env_secrets_map(
                    &ctx.state.config.master_key,
                    project.id,
                    existing.id,
                    Some(ct),
                )?;
                let declared: BTreeSet<&str> = sanitized_vars
                    .iter()
                    .filter(|v| v.is_secret)
                    .map(|v| v.key.as_str())
                    .collect();
                for k in secret_map.keys() {
                    if !declared.contains(k.as_str()) {
                        dropped_secret_keys.push(format!("{slug}.{k}"));
                    }
                }
                secret_map.retain(|k, _| declared.contains(k.as_str()));
                encrypt_env_secrets_map(
                    &ctx.state.config.master_key,
                    project.id,
                    existing.id,
                    &secret_map,
                )?
            } else {
                None
            };

            if env.is_default {
                sqlx::query(
                    "UPDATE simmock_environments SET is_default = FALSE, updated_at = NOW() WHERE project_id = $1 AND scope = $2 AND is_default = TRUE AND id <> $3",
                )
                .bind(project.id)
                .bind(scope_str)
                .bind(existing.id)
                .execute(&mut **tx)
                .await?;
            }

            sqlx::query(
                r#"
                UPDATE simmock_environments
                SET name = $1,
                    is_default = $2,
                    variables_json = $3,
                    secrets_ciphertext = $4,
                    canonical_hash = $5,
                    updated_at = NOW()
                WHERE id = $6
                "#,
            )
            .bind(&name)
            .bind(env.is_default)
            .bind(&variables_json)
            .bind(&retained_ct)
            .bind(&canonical_hash)
            .bind(existing.id)
            .execute(&mut **tx)
            .await?;
        } else {
            let env_id = Uuid::new_v4();
            if env.is_default {
                sqlx::query(
                    "UPDATE simmock_environments SET is_default = FALSE, updated_at = NOW() WHERE project_id = $1 AND scope = $2 AND is_default = TRUE",
                )
                .bind(project.id)
                .bind(scope_str)
                .execute(&mut **tx)
                .await?;
            }

            sqlx::query(
                r#"
                INSERT INTO simmock_environments (
                    id, project_id, slug, name, scope, is_default,
                    variables_json, secrets_ciphertext, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, $8)
                "#,
            )
            .bind(env_id)
            .bind(project.id)
            .bind(&slug)
            .bind(&name)
            .bind(scope_str)
            .bind(env.is_default)
            .bind(&variables_json)
            .bind(&canonical_hash)
            .execute(&mut **tx)
            .await?;
        }
        kept_env_slugs.insert(slug);
    }

    for (slug, existing) in existing_env_by_slug {
        let can_delete = match existing.scope.as_str() {
            "local" => sync_local_track,
            "server" => sync_server_track,
            _ => false,
        };
        if can_delete && !kept_env_slugs.contains(&slug) {
            if let Some(ct) = existing.secrets_ciphertext.as_deref().filter(|s| !s.is_empty()) {
                let secret_map = decrypt_env_secrets_map(
                    &ctx.state.config.master_key,
                    project.id,
                    existing.id,
                    Some(ct),
                )?;
                for k in secret_map.keys() {
                    dropped_secret_keys.push(format!("{slug}.{k}"));
                }
            }
            sqlx::query("DELETE FROM simmock_environments WHERE id = $1")
                .bind(existing.id)
                .execute(&mut **tx)
                .await?;
        }
    }

    if !dropped_secret_keys.is_empty() && !parsed.confirm_secret_drop {
        return Ok(SyncPushTxOutcome::SecretDropConfirmationRequired(
            dropped_secret_keys,
        ));
    }

    // 4. Sync bank datasources (NEVER modify or delete `managed_by_server = TRUE` / `preset_id IS NOT NULL` rows).
    let existing_ds_rows = sqlx::query_as::<_, SyncDataSourceRow>(
        r#"
        SELECT
            id, key, name, scope, managed_by_server, db_type, host, port,
            database_name, username, secrets_ciphertext, preset_id, is_enabled
        FROM simmock_data_sources
        WHERE project_id = $1
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;

    let mut ds_key_to_id: HashMap<String, Uuid> = HashMap::new();
    let mut server_managed_keys: BTreeSet<String> = BTreeSet::new();
    let mut existing_custom_ds_by_key: HashMap<String, SyncDataSourceRow> = HashMap::new();

    for row in existing_ds_rows {
        ds_key_to_id.insert(row.key.clone(), row.id);
        if row.managed_by_server || row.preset_id.is_some() {
            server_managed_keys.insert(row.key);
        } else {
            existing_custom_ds_by_key.insert(row.key.clone(), row);
        }
    }

    let mut kept_custom_ds_keys = BTreeSet::new();
    for ds in &incoming_project.bank.datasources {
        if ds.managed_by_server || server_managed_keys.contains(&ds.key) {
            // Strictly ignore incoming attempts to mutate server-managed presets.
            continue;
        }
        let ds_key = validate_bank_key(&ds.key, "数据源 key", "Datasource `key`")?;
        let ds_name = ds.name.trim();
        if ds_name.is_empty() {
            return Err(SyncTxError::Server(ServerError::validation_failed(
                "数据源名称不能为空",
                "Datasource name must not be empty",
            )));
        }
        validate_max_chars(ds_name, 120, "数据源名称", "Datasource name")?;
        let port_opt = validate_port_opt(ds.port.map(i32::from), ds.db_type)?;
        let (host, database_name) =
            validate_and_normalize_connection_target(ds.db_type, &ds.host, &ds.database_name)?;
        let username = ds.username.trim().to_string();
        validate_max_chars(&username, 120, "数据源用户名", "Datasource `username`")?;
        let scope_str = env_scope_str(ds.scope);
        let db_type_s = db_type_str(ds.db_type);

        if let Some(existing) = existing_custom_ds_by_key.remove(&ds_key) {
            sqlx::query(
                r#"
                UPDATE simmock_data_sources
                SET name = $1,
                    scope = $2,
                    db_type = $3,
                    host = $4,
                    port = $5,
                    database_name = $6,
                    username = $7,
                    is_enabled = $8,
                    updated_at = NOW()
                WHERE id = $9
                "#,
            )
            .bind(ds_name)
            .bind(scope_str)
            .bind(db_type_s)
            .bind(&host)
            .bind(port_opt)
            .bind(&database_name)
            .bind(&username)
            .bind(ds.is_enabled)
            .bind(existing.id)
            .execute(&mut **tx)
            .await?;
            ds_key_to_id.insert(ds_key.clone(), existing.id);
        } else {
            let new_id = Uuid::new_v4();
            sqlx::query(
                r#"
                INSERT INTO simmock_data_sources (
                    id, project_id, key, name, scope, managed_by_server,
                    db_type, host, port, database_name, username,
                    secrets_ciphertext, description, preset_id, is_enabled
                )
                VALUES ($1, $2, $3, $4, $5, FALSE, $6, $7, $8, $9, $10, NULL, '', NULL, $11)
                "#,
            )
            .bind(new_id)
            .bind(project.id)
            .bind(&ds_key)
            .bind(ds_name)
            .bind(scope_str)
            .bind(db_type_s)
            .bind(&host)
            .bind(port_opt)
            .bind(&database_name)
            .bind(&username)
            .bind(ds.is_enabled)
            .execute(&mut **tx)
            .await?;
            ds_key_to_id.insert(ds_key.clone(), new_id);
        }
        kept_custom_ds_keys.insert(ds_key);
    }

    let deleted_ds_ids: Vec<Uuid> = existing_custom_ds_by_key
        .iter()
        .filter(|(key, _)| !kept_custom_ds_keys.contains(*key))
        .map(|(_, existing)| existing.id)
        .collect();
    if !deleted_ds_ids.is_empty() {
        sqlx::query(
            "UPDATE simmock_projects SET default_datasource_id = NULL, updated_at = NOW() WHERE id = $1 AND default_datasource_id = ANY($2)",
        )
        .bind(project.id)
        .bind(&deleted_ds_ids)
        .execute(&mut **tx)
        .await?;
    }

    for (key, existing) in existing_custom_ds_by_key {
        if !kept_custom_ds_keys.contains(&key) {
            sqlx::query("DELETE FROM simmock_data_sources WHERE id = $1")
                .bind(existing.id)
                .execute(&mut **tx)
                .await?;
            ds_key_to_id.remove(&key);
        }
    }

    // 5. Sync APIs and Examples (with version snapshots capped at 50).
    let existing_api_rows = sqlx::query_as::<_, SyncApiExistingRow>(
        "SELECT id, protocol, method, path FROM simmock_apis WHERE project_id = $1 FOR UPDATE",
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;

    let mut existing_apis_by_route: HashMap<(String, String, String), Uuid> = existing_api_rows
        .into_iter()
        .map(|r| ((r.protocol, r.method, r.path), r.id))
        .collect();

    let mut api_key_to_id: HashMap<String, Uuid> = HashMap::new();
    let mut pending_comment_reclaim_oids: Vec<Uuid> = Vec::new();
    for api in &incoming_project.apis {
        let protocol_s = protocol_str(api.protocol).to_string();
        let method = api.method.trim().to_ascii_uppercase();
        let path = api.path.trim().to_string();
        let match_type_s = match_type_str(api.match_type);
        let directory_id = if api.directory_path.trim().is_empty() {
            None
        } else {
            let norm = normalize_directory_path_for_sync(&api.directory_path)?;
            dir_path_to_id.get(&norm).copied()
        };
        let pre_steps_raw =
            serde_json::to_value(&api.pre_steps).map_err(|_| ServerError::internal_error())?;
        let pre_steps_json =
            crate::bank::normalize_step_list(&ctx.state.pool, project.id, &pre_steps_raw).await?;
        let post_steps_raw =
            serde_json::to_value(&api.post_steps).map_err(|_| ServerError::internal_error())?;
        let post_steps_json =
            crate::bank::normalize_step_list(&ctx.state.pool, project.id, &post_steps_raw).await?;
        let grpc_spec_json = api
            .grpc
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ServerError::internal_error())?;
        let assertions_json =
            serde_json::to_value(&api.assertions).map_err(|_| ServerError::internal_error())?;

        let payload = ApiRecordCanonicalPayload {
            directory_id,
            protocol: &protocol_s,
            method: &method,
            path: &path,
            match_type: match_type_s,
            priority: api.priority,
            sort_order: api.sort_order,
            name: api.name.trim(),
            description: &api.description,
            pre_steps: &pre_steps_json,
            post_steps: &post_steps_json,
            grpc_spec: &grpc_spec_json,
            assertions: &assertions_json,
        };
        let api_hash = canonical_sha256(&payload).map_err(|_| ServerError::internal_error())?;

        let api_id = if let Some(existing_id) =
            existing_apis_by_route.remove(&(protocol_s.clone(), method.clone(), path.clone()))
        {
            sqlx::query(
                r#"
                UPDATE simmock_apis
                SET directory_id = $1,
                    match_type = $2,
                    priority = $3,
                    sort_order = $4,
                    name = $5,
                    description = $6,
                    pre_steps = $7,
                    post_steps = $8,
                    grpc_spec = $9,
                    assertions = $10,
                    canonical_hash = $11,
                    updated_at = NOW()
                WHERE id = $12
                "#,
            )
            .bind(directory_id)
            .bind(match_type_s)
            .bind(api.priority)
            .bind(api.sort_order)
            .bind(api.name.trim())
            .bind(&api.description)
            .bind(&pre_steps_json)
            .bind(&post_steps_json)
            .bind(&grpc_spec_json)
            .bind(&assertions_json)
            .bind(&api_hash)
            .bind(existing_id)
            .execute(&mut **tx)
            .await?;
            existing_id
        } else {
            sqlx::query_scalar::<_, Uuid>(
                r#"
                INSERT INTO simmock_apis (
                    project_id, directory_id, protocol, method, path, match_type,
                    priority, sort_order, name, description, pre_steps, post_steps,
                    grpc_spec, assertions, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
                RETURNING id
                "#,
            )
            .bind(project.id)
            .bind(directory_id)
            .bind(&protocol_s)
            .bind(&method)
            .bind(&path)
            .bind(match_type_s)
            .bind(api.priority)
            .bind(api.sort_order)
            .bind(api.name.trim())
            .bind(&api.description)
            .bind(&pre_steps_json)
            .bind(&post_steps_json)
            .bind(&grpc_spec_json)
            .bind(&assertions_json)
            .bind(&api_hash)
            .fetch_one(&mut **tx)
            .await?
        };

        let sync_key = format!("{protocol_s}:{method}:{path}");
        api_key_to_id.insert(sync_key, api_id);

        // Sync examples for this API.
        let existing_examples = sqlx::query_as::<_, SyncExampleExistingRow>(
            "SELECT id, name, latest_version_no, asset_refs FROM simmock_api_examples WHERE api_id = $1 FOR UPDATE",
        )
        .bind(api_id)
        .fetch_all(&mut **tx)
        .await?;
        sqlx::query(
            "UPDATE simmock_api_examples SET is_default = FALSE WHERE api_id = $1 AND is_default = TRUE",
        )
        .bind(api_id)
        .execute(&mut **tx)
        .await?;
        let mut existing_ex_by_name: HashMap<String, SyncExampleExistingRow> = existing_examples
            .into_iter()
            .map(|e| (e.name.clone(), e))
            .collect();

        for ex in &api.examples {
            let ex_name = ex.name.trim().to_string();
            let match_headers = serde_json::to_value(&ex.match_headers)
                .map_err(|_| ServerError::internal_error())?;
            let match_query =
                serde_json::to_value(&ex.match_query).map_err(|_| ServerError::internal_error())?;
            let match_body =
                serde_json::to_value(&ex.match_body).map_err(|_| ServerError::internal_error())?;
            let match_mode = match ex.match_mode {
                MatchMode::Any => "any",
                MatchMode::All => "all",
            };
            let match_path_params = serde_json::to_value(&ex.match_path_params)
                .map_err(|_| ServerError::internal_error())?;
            let ex_pre_steps_raw =
                serde_json::to_value(&ex.pre_steps).map_err(|_| ServerError::internal_error())?;
            let ex_pre_steps =
                crate::bank::normalize_step_list(&ctx.state.pool, project.id, &ex_pre_steps_raw)
                    .await?;
            let response_headers = serde_json::to_value(&ex.response_headers)
                .map_err(|_| ServerError::internal_error())?;
            let response_format = if ex.response_format.trim().is_empty() {
                "json".to_string()
            } else {
                ex.response_format.trim().chars().take(16).collect()
            };
            let delay_strategy = if ex.delay_strategy.trim().is_empty() {
                "none".to_string()
            } else {
                ex.delay_strategy.trim().chars().take(20).collect()
            };
            let response_delay = i32::try_from(ex.response_delay.min(i32::MAX as u64)).unwrap_or(0);
            let delay_min = if ex.delay_min > 0 || ex.delay_max > 0 {
                Some(i32::try_from(ex.delay_min.min(i32::MAX as u64)).unwrap_or(0))
            } else {
                None
            };
            let delay_max = if ex.delay_min > 0 || ex.delay_max > 0 {
                Some(i32::try_from(ex.delay_max.min(i32::MAX as u64)).unwrap_or(0))
            } else {
                None
            };
            let asset_delivery = match ex.asset_delivery.trim().to_ascii_lowercase().as_str() {
                "attachment" => Some("attachment".to_string()),
                "inline" => Some("inline".to_string()),
                _ => None,
            };
            let sse_events = ex
                .sse_events
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(|_| ServerError::internal_error())?;
            let ws_rules = ex
                .ws_rules
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(|_| ServerError::internal_error())?;
            let status_code = i32::from(ex.status_code);

            let existing_ex_opt = existing_ex_by_name.remove(&ex_name);
            let snapshot_asset_refs = existing_ex_opt
                .as_ref()
                .map(|row| row.asset_refs.clone())
                .unwrap_or_else(|| json!([]));

            let snapshot = serde_json::to_value(ExampleSnapshotPayload {
                name: ex_name.clone(),
                match_headers: match_headers.clone(),
                match_query: match_query.clone(),
                match_body: match_body.clone(),
                match_mode: match_mode.to_string(),
                match_path_params: match_path_params.clone(),
                pre_steps: ex_pre_steps.clone(),
                status_code,
                response_headers: response_headers.clone(),
                response_body: ex.response_body.clone(),
                response_format: response_format.clone(),
                asset_refs: snapshot_asset_refs,
                response_delay,
                delay_strategy: delay_strategy.clone(),
                delay_min,
                delay_max,
                asset_delivery: asset_delivery.clone(),
                is_recorded: ex.is_recorded,
                is_default: ex.is_default,
                sort_order: ex.sort_order,
                sse_events: sse_events.clone(),
                ws_rules: ws_rules.clone(),
            })
            .map_err(|_| ServerError::internal_error())?;

            if let Some(existing_ex) = existing_ex_opt {
                let next_ver = existing_ex.latest_version_no.saturating_add(1).max(1);
                sqlx::query(
                    r#"
                    UPDATE simmock_api_examples
                    SET match_headers = $1,
                        match_query = $2,
                        match_body = $3,
                        match_mode = $4,
                        match_path_params = $5,
                        pre_steps = $6,
                        status_code = $7,
                        response_headers = $8,
                        response_body = $9,
                        response_format = $10,
                        response_delay = $11,
                        delay_strategy = $12,
                        delay_min = $13,
                        delay_max = $14,
                        asset_delivery = $15,
                        is_recorded = $16,
                        is_default = $17,
                        sort_order = $18,
                        sse_events = $19,
                        ws_rules = $20,
                        latest_version_no = $21,
                        updated_at = NOW()
                    WHERE id = $22
                    "#,
                )
                .bind(&match_headers)
                .bind(&match_query)
                .bind(&match_body)
                .bind(match_mode)
                .bind(&match_path_params)
                .bind(&ex_pre_steps)
                .bind(status_code)
                .bind(&response_headers)
                .bind(&ex.response_body)
                .bind(&response_format)
                .bind(response_delay)
                .bind(&delay_strategy)
                .bind(delay_min)
                .bind(delay_max)
                .bind(&asset_delivery)
                .bind(ex.is_recorded)
                .bind(ex.is_default)
                .bind(ex.sort_order)
                .bind(&sse_events)
                .bind(&ws_rules)
                .bind(next_ver)
                .bind(existing_ex.id)
                .execute(&mut **tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
                    VALUES ($1, $2, $3, 'manual', $4)
                    "#,
                )
                .bind(existing_ex.id)
                .bind(next_ver)
                .bind(&snapshot)
                .bind(actor_user_id)
                .execute(&mut **tx)
                .await?;

                trim_example_versions_conn(&mut **tx, existing_ex.id).await?;
            } else {
                let example_id: Uuid = sqlx::query_scalar(
                    r#"
                    INSERT INTO simmock_api_examples (
                        api_id, name, match_headers, match_query, match_body, match_mode,
                        match_path_params, pre_steps, status_code, response_headers, response_body,
                        response_format, asset_refs, response_delay, delay_strategy, delay_min,
                        delay_max, asset_delivery, is_recorded, is_default, sort_order,
                        sse_events, ws_rules, latest_version_no
                    )
                    VALUES (
                        $1, $2, $3, $4, $5, $6,
                        $7, $8, $9, $10, $11,
                        $12, '[]'::jsonb, $13, $14, $15,
                        $16, $17, $18, $19, $20,
                        $21, $22, 1
                    )
                    RETURNING id
                    "#,
                )
                .bind(api_id)
                .bind(&ex_name)
                .bind(&match_headers)
                .bind(&match_query)
                .bind(&match_body)
                .bind(match_mode)
                .bind(&match_path_params)
                .bind(&ex_pre_steps)
                .bind(status_code)
                .bind(&response_headers)
                .bind(&ex.response_body)
                .bind(&response_format)
                .bind(response_delay)
                .bind(&delay_strategy)
                .bind(delay_min)
                .bind(delay_max)
                .bind(&asset_delivery)
                .bind(ex.is_recorded)
                .bind(ex.is_default)
                .bind(ex.sort_order)
                .bind(&sse_events)
                .bind(&ws_rules)
                .fetch_one(&mut **tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
                    VALUES ($1, 1, $2, 'manual', $3)
                    "#,
                )
                .bind(example_id)
                .bind(&snapshot)
                .bind(actor_user_id)
                .execute(&mut **tx)
                .await?;
            }
        }

        let stale_ex_ids: Vec<Uuid> = existing_ex_by_name.values().map(|e| e.id).collect();
        if !stale_ex_ids.is_empty() {
            let mut oids =
                crate::storage::collect_comment_image_objects_for_examples(tx, &stale_ex_ids)
                    .await?;
            pending_comment_reclaim_oids.append(&mut oids);
            for stale_ex_id in stale_ex_ids {
                sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                    .bind(stale_ex_id)
                    .execute(&mut **tx)
                    .await?;
            }
        }
    }

    let stale_api_ids: Vec<Uuid> = existing_apis_by_route.values().copied().collect();
    if !stale_api_ids.is_empty() {
        let mut oids =
            crate::storage::collect_comment_image_objects_for_apis(tx, &stale_api_ids).await?;
        pending_comment_reclaim_oids.append(&mut oids);
        for stale_api_id in stale_api_ids {
            sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
                .bind(stale_api_id)
                .execute(&mut **tx)
                .await?;
        }
    }

    // 6. Sync bank variable sets (`bank_set:<slug>`) strictly per `set_id` without deleting unrelated sets' variables or built-in `global`.
    let _global_set_id = ensure_project_global_set(tx, project.id).await?;

    let existing_sets = sqlx::query_as::<_, SyncBankSetRow>(
        r#"
        SELECT id, slug, name, description, is_builtin
        FROM simmock_bank_variable_sets
        WHERE project_id = $1 AND owner_user_id IS NULL
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;

    let mut existing_sets_by_slug: HashMap<String, SyncBankSetRow> = existing_sets
        .into_iter()
        .map(|row| (row.slug.clone(), row))
        .collect();

    let mut incoming_set_ids: Vec<(Uuid, &BankVariableSetSpec)> =
        Vec::with_capacity(incoming_project.bank.sets.len());
    let mut incoming_slugs: BTreeSet<String> = BTreeSet::new();
    for (idx, set_spec) in incoming_project.bank.sets.iter().enumerate() {
        let sort_order = i32::try_from(idx).unwrap_or(0);
        incoming_slugs.insert(set_spec.slug.clone());
        let set_id = if let Some(existing_set) = existing_sets_by_slug.remove(&set_spec.slug) {
            if !existing_set.is_builtin {
                sqlx::query(
                    r#"
                    UPDATE simmock_bank_variable_sets
                    SET name = $1,
                        description = $2,
                        sort_order = $3,
                        updated_at = NOW()
                    WHERE id = $4 AND project_id = $5 AND owner_user_id IS NULL
                    "#,
                )
                .bind(set_spec.name.trim())
                .bind(set_spec.description.trim())
                .bind(sort_order)
                .bind(existing_set.id)
                .bind(project.id)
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
                VALUES ($1, $2, NULL, $3, $4, $5, FALSE, $6)
                "#,
            )
            .bind(new_set_id)
            .bind(project.id)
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

    // Delete non-builtin custom sets omitted from the incoming envelope (NEVER delete `is_builtin = true` `global`!).
    for (_, omitted_set) in existing_sets_by_slug {
        if omitted_set.is_builtin || omitted_set.slug == "global" {
            continue;
        }
        sqlx::query(
            "DELETE FROM simmock_bank_variable_sets WHERE id = $1 AND project_id = $2 AND owner_user_id IS NULL AND is_builtin = FALSE",
        )
        .bind(omitted_set.id)
        .bind(project.id)
        .execute(&mut **tx)
        .await?;
    }

    struct ResolvedBankVar<'a> {
        spec: &'a BankVariableSpec,
        key: String,
        name: String,
        set_id: Uuid,
        target_row_id: Uuid,
        is_existing_slot: bool,
        preserved_ct: Option<String>,
    }

    // Sync variables strictly per `set_id` (unrelated sets, including omitted `global`, are untouched).
    for (set_id, set_spec) in &incoming_set_ids {
        let existing_set_vars = sqlx::query_as::<_, SyncBankVarRow>(
            r#"
            SELECT id, key, name, set_id, value, secrets_ciphertext, is_secret, source, description
            FROM simmock_bank_variables
            WHERE set_id = $1 AND project_id = $2
            FOR UPDATE
            "#,
        )
        .bind(*set_id)
        .bind(project.id)
        .fetch_all(&mut **tx)
        .await?;

        let mut existing_bv_by_name: HashMap<String, SyncBankVarRow> = HashMap::new();
        let mut existing_bv_by_key: HashMap<String, SyncBankVarRow> = HashMap::new();
        for bv in existing_set_vars {
            existing_bv_by_key.insert(
                bv.key.clone(),
                SyncBankVarRow {
                    id: bv.id,
                    key: bv.key.clone(),
                    name: bv.name.clone(),
                    set_id: bv.set_id,
                    value: bv.value.clone(),
                    secrets_ciphertext: bv.secrets_ciphertext.clone(),
                    is_secret: bv.is_secret,
                    source: bv.source.clone(),
                    description: bv.description.clone(),
                },
            );
            existing_bv_by_name.insert(bv.name.clone(), bv);
        }

        let mut resolved_vars = Vec::with_capacity(set_spec.variables.len());
        let mut kept_bv_ids = BTreeSet::new();
        for bv in &set_spec.variables {
            let key = validate_bank_key(&bv.key, "变量 key", "Bank variable `key`")?;
            let name = bv.name.trim().to_string();
            let existing_name_row = existing_bv_by_name.get(&name);
            let matched = existing_name_row.or_else(|| existing_bv_by_key.get(&key));
            let (target_row_id, is_existing_slot) = match existing_name_row {
                Some(row) => {
                    kept_bv_ids.insert(row.id);
                    (row.id, true)
                }
                None => (Uuid::new_v4(), false),
            };
            let preserved_ct = if bv.is_secret {
                match matched {
                    Some(m) => match m.secrets_ciphertext.as_deref().filter(|s| !s.is_empty()) {
                        Some(old_ct) if m.id != target_row_id => {
                            let pt = Zeroizing::new(decrypt_bank_secret(
                                &ctx.state.config.master_key,
                                &bank_variable_aad(project.id, m.id),
                                old_ct,
                            )?);
                            Some(encrypt_bank_secret(
                                &ctx.state.config.master_key,
                                &bank_variable_aad(project.id, target_row_id),
                                &pt,
                            )?)
                        }
                        Some(old_ct) => Some(old_ct.to_string()),
                        None => None,
                    },
                    None => None,
                }
            } else {
                None
            };
            resolved_vars.push(ResolvedBankVar {
                spec: bv,
                key,
                name,
                set_id: *set_id,
                target_row_id,
                is_existing_slot,
                preserved_ct,
            });
        }

        for existing in existing_bv_by_name.values() {
            if !kept_bv_ids.contains(&existing.id) {
                sqlx::query("DELETE FROM simmock_bank_variables WHERE id = $1 AND set_id = $2")
                    .bind(existing.id)
                    .bind(*set_id)
                    .execute(&mut **tx)
                    .await?;
            }
        }

        for rv in resolved_vars {
            let source = if rv.spec.source.trim().is_empty() {
                "manual".to_string()
            } else {
                rv.spec.source.trim().chars().take(24).collect()
            };
            let value = if rv.spec.is_secret {
                None
            } else {
                rv.spec.value.clone()
            };
            if rv.is_existing_slot {
                sqlx::query(
                    r#"
                    UPDATE simmock_bank_variables
                    SET key = $1,
                        value = $2,
                        secrets_ciphertext = $3,
                        is_secret = $4,
                        source = $5,
                        updated_at = NOW()
                    WHERE id = $6 AND set_id = $7
                    "#,
                )
                .bind(&rv.key)
                .bind(&value)
                .bind(&rv.preserved_ct)
                .bind(rv.spec.is_secret)
                .bind(&source)
                .bind(rv.target_row_id)
                .bind(rv.set_id)
                .execute(&mut **tx)
                .await?;
            } else {
                sqlx::query(
                    r#"
                    INSERT INTO simmock_bank_variables (
                        id, project_id, set_id, key, name,
                        value, secrets_ciphertext, is_secret, source, description
                    )
                    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, '')
                    "#,
                )
                .bind(rv.target_row_id)
                .bind(project.id)
                .bind(rv.set_id)
                .bind(&rv.key)
                .bind(&rv.name)
                .bind(&value)
                .bind(&rv.preserved_ct)
                .bind(rv.spec.is_secret)
                .bind(&source)
                .execute(&mut **tx)
                .await?;
            }
        }
    }

    // 7. Sync bank operations (`db_query` / `redis_cmd` / `http_call`) strictly per present `set_id`.
    // Delete stale ops across present sets first so moving an op key between sets obeys project-wide uniqueness.
    let mut existing_ops_by_set_and_key: HashMap<(Uuid, String), Uuid> = HashMap::new();
    let mut incoming_ops_keys_by_set: HashMap<Uuid, BTreeSet<String>> = HashMap::new();
    for (set_id, set_spec) in &incoming_set_ids {
        let mut keys = BTreeSet::new();
        for op in &set_spec.operations {
            keys.insert(validate_bank_key(&op.key, "操作 key", "Bank operation `key`")?);
        }
        incoming_ops_keys_by_set.insert(*set_id, keys);

        let set_ops: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id, key FROM simmock_bank_operations WHERE set_id = $1 AND project_id = $2 FOR UPDATE",
        )
        .bind(*set_id)
        .bind(project.id)
        .fetch_all(&mut **tx)
        .await?;
        for (op_id, op_key) in set_ops {
            let keep = incoming_ops_keys_by_set
                .get(set_id)
                .is_some_and(|ks| ks.contains(&op_key));
            if keep {
                existing_ops_by_set_and_key.insert((*set_id, op_key), op_id);
            } else {
                sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1 AND set_id = $2")
                    .bind(op_id)
                    .bind(*set_id)
                    .execute(&mut **tx)
                    .await?;
            }
        }
    }

    for (set_id, set_spec) in &incoming_set_ids {
        for op in &set_spec.operations {
            let key = validate_bank_key(&op.key, "操作 key", "Bank operation `key`")?;
            let (op_type_str, datasource_id, sql_text, redis_command, redis_args_json, http_config_json) =
                match op.op_type {
                    BankOperationType::HttpCall => {
                        let http_cfg = op.http_config.as_ref().ok_or_else(|| {
                            SyncTxError::Server(ServerError::validation_failed(
                                format!("http_call 操作 `{key}` 缺少 http_config"),
                                format!("`http_call` operation `{key}` is missing `http_config`"),
                            ))
                        })?;
                        let cfg_json = serde_json::to_value(http_cfg)
                            .map_err(|_| ServerError::internal_error())?;
                        validate_http_config(&cfg_json)?;
                        ("http_call", None, None, None, None, Some(cfg_json))
                    }
                    BankOperationType::DbQuery | BankOperationType::RedisCmd => {
                        let ds_key_trimmed = op.datasource_key.trim();
                        if op.is_write && server_managed_keys.contains(ds_key_trimmed) {
                            return Err(SyncTxError::Server(ServerError::forbidden(
                                format!("系统预设数据源 `{ds_key_trimmed}` 仅支持只读操作，禁止同步写入操作"),
                                format!("Server-managed preset datasource `{ds_key_trimmed}` is read-only; write operations cannot be synced"),
                            )));
                        }
                        let datasource_id = if ds_key_trimmed.is_empty() {
                            None
                        } else {
                            ds_key_to_id.get(ds_key_trimmed).copied()
                        };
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
                            datasource_id,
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

            if let Some(existing_id) = existing_ops_by_set_and_key.remove(&(*set_id, key.clone())) {
                sqlx::query(
                    r#"
                    UPDATE simmock_bank_operations
                    SET name = $1,
                        op_type = $2,
                        datasource_id = $3,
                        sql_text = $4,
                        redis_command = $5,
                        redis_args = $6,
                        http_config = $7,
                        capture_rules = $8,
                        timeout_ms = $9,
                        max_rows = $10,
                        is_write = $11,
                        updated_at = NOW()
                    WHERE id = $12 AND set_id = $13
                    "#,
                )
                .bind(op.name.trim())
                .bind(op_type_str)
                .bind(datasource_id)
                .bind(&sql_text)
                .bind(&redis_command)
                .bind(&redis_args_json)
                .bind(&http_config_json)
                .bind(&capture_rules_json)
                .bind(timeout_ms)
                .bind(max_rows)
                .bind(op.is_write)
                .bind(existing_id)
                .bind(*set_id)
                .execute(&mut **tx)
                .await?;
            } else {
                sqlx::query(
                    r#"
                    INSERT INTO simmock_bank_operations (
                        project_id, set_id, key, name, op_type, datasource_id, sql_text,
                        redis_command, redis_args, http_config, capture_rules,
                        timeout_ms, max_rows, is_write, description
                    )
                    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, '')
                    "#,
                )
                .bind(project.id)
                .bind(*set_id)
                .bind(&key)
                .bind(op.name.trim())
                .bind(op_type_str)
                .bind(datasource_id)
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
    }

    // 8. Sync assets manifest & collect missing blob SHA-256 digests (project-scoped CAS PoP).
    let existing_assets = sqlx::query_as::<_, SyncAssetRow>(
        r#"
        SELECT id, asset_key, kind, name, relative_path, mime_type, sha256, size_bytes, object_id
        FROM simmock_assets
        WHERE project_id = $1
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;

    let mut used_asset_names: BTreeSet<String> = BTreeSet::new();
    let mut url_asset_keys: BTreeSet<String> = BTreeSet::new();
    let mut existing_assets_by_key: HashMap<String, SyncAssetRow> = HashMap::new();
    for a in existing_assets {
        used_asset_names.insert(a.name.clone());
        if a.kind == "url" {
            url_asset_keys.insert(a.asset_key.clone());
        } else {
            existing_assets_by_key.insert(a.asset_key.clone(), a);
        }
    }

    let mut missing_blob_set = BTreeSet::new();
    let mut missing_asset_blobs = Vec::new();
    let mut reclaim_object_ids: BTreeSet<Uuid> = pending_comment_reclaim_oids.into_iter().collect();

    for entry in &incoming_project.assets_manifest {
        let asset_key = validate_bank_key(&entry.asset_key, "asset_key", "asset_key")?;
        if url_asset_keys.contains(&asset_key) {
            return Err(SyncTxError::Server(ServerError::conflict(
                format!("资源 key `{asset_key}` 已被当前项目的 URL 资源占用"),
                format!("Asset key `{asset_key}` is already used by a URL asset in this project"),
            )));
        }
        let kind_s = asset_kind_str(entry.kind);
        let sha256 = validate_sha256_hex(&entry.sha256)?;
        let relative_path = entry.relative_path.trim().to_string();
        let filename = derive_asset_filename(&relative_path, &asset_key);
        let mime_type = if entry.mime_type.trim().is_empty() {
            "application/octet-stream".to_string()
        } else {
            entry.mime_type.trim().to_string()
        };
        let size_bytes = i64::try_from(entry.size_bytes.min(i64::MAX as u64)).unwrap_or(0);

        // Require proof-of-possession within THIS project before linking `object_id`.
        let object_id: Option<Uuid> = sqlx::query_scalar(
            r#"
            SELECT a.object_id
            FROM simmock_assets a
            INNER JOIN simmock_storage_objects s ON s.id = a.object_id
            WHERE a.project_id = $1 AND a.sha256 = $2
              AND (s.content_bytes IS NOT NULL OR (s.source IN ('local', 's3') AND s.storage_key IS NOT NULL))
            LIMIT 1
            "#,
        )
        .bind(project.id)
        .bind(&sha256)
        .fetch_optional(&mut **tx)
        .await?;

        let existing_opt = existing_assets_by_key.remove(&asset_key);
        let effective_oid = object_id.or_else(|| {
            existing_opt.as_ref().and_then(|ex| {
                if ex.sha256 == sha256 {
                    ex.object_id
                } else {
                    None
                }
            })
        });

        if effective_oid.is_none() && missing_blob_set.insert(sha256.clone()) {
            missing_asset_blobs.push(sha256.clone());
        }

        if let Some(existing) = existing_opt {
            if existing.object_id != effective_oid {
                if let Some(old_oid) = existing.object_id {
                    reclaim_object_ids.insert(old_oid);
                }
            }
            let meta_empty = json!({});
            let canonical_hash = canonical_sha256(&AssetCanonicalPayload {
                asset_key: &asset_key,
                kind: kind_s,
                name: &existing.name,
                relative_path: &relative_path,
                mime_type: &mime_type,
                filename: &filename,
                sha256: &sha256,
                size_bytes,
                url: None,
                delivery: "attachment",
                metadata_json: &meta_empty,
            })
            .map_err(|_| ServerError::internal_error())?;

            sqlx::query(
                r#"
                UPDATE simmock_assets
                SET kind = $1,
                    relative_path = $2,
                    mime_type = $3,
                    filename = $4,
                    sha256 = $5,
                    size_bytes = $6,
                    object_id = $7,
                    canonical_hash = $8,
                    updated_at = NOW()
                WHERE id = $9
                "#,
            )
            .bind(kind_s)
            .bind(&relative_path)
            .bind(&mime_type)
            .bind(&filename)
            .bind(&sha256)
            .bind(size_bytes)
            .bind(effective_oid)
            .bind(&canonical_hash)
            .bind(existing.id)
            .execute(&mut **tx)
            .await?;
        } else {
            let name =
                allocate_unique_asset_name(&mut used_asset_names, &filename, &asset_key, &sha256);
            let meta_empty = json!({});
            let canonical_hash = canonical_sha256(&AssetCanonicalPayload {
                asset_key: &asset_key,
                kind: kind_s,
                name: &name,
                relative_path: &relative_path,
                mime_type: &mime_type,
                filename: &filename,
                sha256: &sha256,
                size_bytes,
                url: None,
                delivery: "attachment",
                metadata_json: &meta_empty,
            })
            .map_err(|_| ServerError::internal_error())?;

            sqlx::query(
                r#"
                INSERT INTO simmock_assets (
                    project_id, asset_key, kind, name, relative_path, mime_type,
                    filename, sha256, size_bytes, object_id, url, delivery,
                    metadata_json, canonical_hash, created_by
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, NULL, 'attachment', '{}'::jsonb, $11, $12)
                "#,
            )
            .bind(project.id)
            .bind(&asset_key)
            .bind(kind_s)
            .bind(&name)
            .bind(&relative_path)
            .bind(&mime_type)
            .bind(&filename)
            .bind(&sha256)
            .bind(size_bytes)
            .bind(effective_oid)
            .bind(&canonical_hash)
            .bind(actor_user_id)
            .execute(&mut **tx)
            .await?;
        }
    }

    for (_, stale_asset) in existing_assets_by_key {
        used_asset_names.remove(&stale_asset.name);
        if let Some(old_oid) = stale_asset.object_id {
            reclaim_object_ids.insert(old_oid);
        }
        sqlx::query("DELETE FROM simmock_assets WHERE id = $1")
            .bind(stale_asset.id)
            .execute(&mut **tx)
            .await?;
    }

    let snap = ctx.state.settings_snapshot();
    let quota_bytes = snap.asset_quota_mb.clamp(1, 10_240).saturating_mul(1_048_576);
    let total_asset_bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0)::BIGINT FROM simmock_assets WHERE project_id = $1",
    )
    .bind(project.id)
    .fetch_one(&mut **tx)
    .await?;
    if total_asset_bytes > quota_bytes {
        return Err(SyncTxError::Server(ServerError::validation_failed(
            format!(
                "项目资源总大小（{total_asset_bytes} B）超过系统配额上限（{} MB）",
                snap.asset_quota_mb
            ),
            format!(
                "Project asset quota exceeded ({total_asset_bytes} bytes > {} MB)",
                snap.asset_quota_mb
            ),
        )));
    }

    let mut pending_storage_cleanups = Vec::new();
    for oid in reclaim_object_ids {
        if let Some(removed) =
            crate::storage::delete_unreferenced_storage_object_in_tx(tx, oid).await?
        {
            pending_storage_cleanups.push(removed);
        }
    }

    // 11. Recompute entity revisions in `simmock_sync_revisions` and return `base_hashes`.
    let final_full_envelope =
        load_project_envelope_from_db(tx, &updated_project, true).await?;
    let full_plan = compute_project_sync_plan(
        &BTreeMap::new(),
        &final_full_envelope,
        &final_full_envelope,
        true,
    )
    .map_err(map_protocol_err)?;

    let mut current_revision_keys = BTreeSet::new();
    for item in &full_plan.items {
        let Some(ref hash) = item.local_hash else {
            continue;
        };
        let Some(kind_str) = sync_entity_kind_str(item.kind) else {
            continue;
        };
        current_revision_keys.insert((kind_str.to_string(), item.entity_key.clone()));

        sqlx::query(
            r#"
            INSERT INTO simmock_sync_revisions (
                project_id, entity_kind, entity_key, canonical_hash, revision_no, updated_by
            )
            VALUES ($1, $2, $3, $4, 1, $5)
            ON CONFLICT (project_id, entity_kind, entity_key) DO UPDATE
                SET revision_no = CASE
                        WHEN simmock_sync_revisions.canonical_hash <> EXCLUDED.canonical_hash
                        THEN simmock_sync_revisions.revision_no + 1
                        ELSE simmock_sync_revisions.revision_no
                    END,
                    canonical_hash = EXCLUDED.canonical_hash,
                    updated_by = EXCLUDED.updated_by,
                    updated_at = NOW()
            "#,
        )
        .bind(project.id)
        .bind(kind_str)
        .bind(&item.entity_key)
        .bind(hash)
        .bind(actor_user_id)
        .execute(&mut **tx)
        .await?;
    }

    let existing_revisions: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, entity_kind, entity_key FROM simmock_sync_revisions WHERE project_id = $1",
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;
    for (rev_id, rev_kind, rev_key) in existing_revisions {
        if !current_revision_keys.contains(&(rev_kind, rev_key)) {
            sqlx::query("DELETE FROM simmock_sync_revisions WHERE id = $1")
                .bind(rev_id)
                .execute(&mut **tx)
                .await?;
        }
    }

    let final_scoped_envelope = if effective_include_local_envs {
        final_full_envelope
    } else {
        load_project_envelope_from_db(tx, &updated_project, false).await?
    };
    let new_base_hashes = compute_base_hashes(&final_scoped_envelope, effective_include_local_envs)?;
    let new_project_revision = compute_project_revision(&new_base_hashes);

    record_audit_log(
        &mut **tx,
        AuditLogEntry::from_principal(principal, "project.sync_push", "project")
            .with_project_id(Some(project.id))
            .with_target_id(project.id.to_string())
            .with_detail(json!({
                "project_code": updated_project.code,
                "include_local_envs": effective_include_local_envs,
                "conflict_strategy": parsed.conflict_strategy,
                "entity_count": new_base_hashes.len(),
                "missing_asset_blobs": missing_asset_blobs.len(),
                "dropped_secret_keys": dropped_secret_keys
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(SyncPushTxOutcome::Applied {
        project_code: updated_project.code,
        base_hashes: new_base_hashes,
        project_revision: new_project_revision,
        missing_asset_blobs,
        pending_storage_cleanups,
    })
}

#[cfg(test)]
mod asset_path_tests {
    use super::*;

    #[test]
    fn effective_path_keeps_explicit_and_fills_empty_by_kind() {
        assert_eq!(
            effective_sync_asset_relative_path(AssetKind::Proto, " demo/greeter.proto ", "x.proto", "k"),
            "demo/greeter.proto"
        );
        assert_eq!(
            effective_sync_asset_relative_path(AssetKind::Proto, "", "greeter.proto", "k"),
            "protos/greeter.proto"
        );
        assert_eq!(
            effective_sync_asset_relative_path(AssetKind::DatasetCsv, "  ", "a/b.csv", "k"),
            "datasets/a_b.csv"
        );
        assert_eq!(
            effective_sync_asset_relative_path(AssetKind::MockAttachment, "", "..", "invoice"),
            "assets/invoice"
        );
        assert_eq!(
            effective_sync_asset_relative_path(AssetKind::MockAttachment, "", "assets.json", "cfg"),
            "assets/cfg-assets.json"
        );
        for kind in [AssetKind::Proto, AssetKind::DatasetCsv, AssetKind::MockAttachment] {
            let p = effective_sync_asset_relative_path(kind, "", "", "");
            assert!(validate_sync_asset_relative_path(&p).is_ok(), "{p}");
        }
    }

    #[test]
    fn validate_sync_asset_relative_path_rejects_unsafe_paths() {
        for bad in ["", "   ", "/abs.proto", "a/../b.proto", "./a.proto", "a//b", "a\\b", "a\0b"] {
            assert!(validate_sync_asset_relative_path(bad).is_err(), "{bad:?}");
        }
        for ok in ["demo/greeter.proto", "data/products.csv", "files/invoice.txt"] {
            assert!(validate_sync_asset_relative_path(ok).is_ok(), "{ok}");
        }
    }
}
