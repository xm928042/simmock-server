use std::collections::{BTreeMap, BTreeSet, HashMap};

use bytes::Bytes;
use chrono::Utc;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde_json::{json, Map, Value};
use simmock_matcher::{MatchMode, MatchType};
use simmock_protocol::{
    canonical_sha256, compute_project_sync_plan, load_plan_canonical_sha256,
    scenario_canonical_sha256, validate_project_json_secrets, validate_project_secrets, ApiSpec,
    AssetKind, AssetManifestEntry, BankOperationSpec, BankOperationType, BankSpec,
    BankVariableScope, BankVariableSpec, DataSourceSpec, EnvironmentScope, EnvironmentSpec,
    ExampleStub, GrpcMethodSpec, LoadPlanSpec, ProjectMeta, ProtocolKind, ScenarioSpec,
    SimMockProjectEnvelope, SyncEntityKind, SyncPlan, UpstreamProxySpec, PROJECT_FORMAT,
};
use simmock_runner::validate_sla_rules;
use sqlx::{Executor, FromRow, Postgres};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRecord, ProjectRole};
use crate::bank::{
    bank_variable_aad, db_type_str, decrypt_bank_secret, encrypt_bank_secret,
    validate_and_normalize_connection_target, validate_bank_key, validate_db_type,
    validate_env_scope, validate_port_opt, SERVER_MANAGED_SENTINEL,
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
struct SyncBankVarRow {
    id: Uuid,
    key: String,
    name: String,
    scope: String,
    api_id: Option<Uuid>,
    scenario_id: Option<Uuid>,
    value: Option<String>,
    secrets_ciphertext: Option<String>,
    is_secret: bool,
    source: String,
}

#[derive(Debug, FromRow)]
struct SyncBankOpRow {
    key: String,
    name: String,
    op_type: String,
    datasource_id: Option<Uuid>,
    sql_text: Option<String>,
    redis_command: Option<String>,
    redis_args: Option<Value>,
    capture_rules: Value,
    timeout_ms: i32,
    max_rows: i32,
    is_write: bool,
}

#[derive(Debug, FromRow)]
struct SyncScenarioRow {
    id: Uuid,
    scenario_key: String,
    name: String,
    description: String,
    variables: Value,
    setup_steps: Value,
    main_steps: Value,
    teardown_steps: Value,
}

#[derive(Debug, FromRow)]
struct SyncLoadPlanRow {
    plan_key: String,
    name: String,
    scenario_id: Uuid,
    target_env_slug: String,
    profile: Value,
    datasets: Value,
    sla_rules: Value,
    push_report_to_server: bool,
}

#[derive(Debug, FromRow)]
struct SyncAssetRow {
    id: Uuid,
    asset_key: String,
    kind: String,
    name: String,
    relative_path: String,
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

fn sync_entity_kind_str(kind: SyncEntityKind) -> &'static str {
    match kind {
        SyncEntityKind::Directory => "directory",
        SyncEntityKind::Api => "api",
        SyncEntityKind::Environment => "environment",
        SyncEntityKind::Bank => "bank",
        SyncEntityKind::Scenario => "scenario",
        SyncEntityKind::LoadPlan => "load_plan",
        SyncEntityKind::Asset => "asset",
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
            pre_steps: serde_json::from_value(ex.pre_steps).unwrap_or_default(),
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
    let mut api_id_to_sync_key = HashMap::with_capacity(api_rows.len());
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
        let sync_key = format!("{}:{}:{}", protocol_str(protocol), row.method, row.path);
        api_id_to_sync_key.insert(row.id, sync_key);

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
            pre_steps: serde_json::from_value(row.pre_steps).unwrap_or_default(),
            post_steps: serde_json::from_value(row.post_steps).unwrap_or_default(),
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

    let scenario_rows = sqlx::query_as::<_, SyncScenarioRow>(
        r#"
        SELECT
            id, scenario_key, name, description,
            variables, setup_steps, main_steps, teardown_steps
        FROM simmock_scenarios
        WHERE project_id = $1
        ORDER BY created_at ASC, scenario_key ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut scenarios = Vec::with_capacity(scenario_rows.len());
    let mut scenario_id_to_key = HashMap::with_capacity(scenario_rows.len());
    for row in scenario_rows {
        scenario_id_to_key.insert(row.id, row.scenario_key.clone());
        scenarios.push(ScenarioSpec {
            id: row.scenario_key,
            name: row.name,
            description: row.description,
            variables: json_object_to_value_map(&row.variables),
            setup_steps: serde_json::from_value(row.setup_steps).unwrap_or_default(),
            main_steps: serde_json::from_value(row.main_steps).unwrap_or_default(),
            teardown_steps: serde_json::from_value(row.teardown_steps).unwrap_or_default(),
        });
    }

    let bank_var_rows = sqlx::query_as::<_, SyncBankVarRow>(
        r#"
        SELECT id, key, name, scope, api_id, scenario_id, value, secrets_ciphertext, is_secret, source
        FROM simmock_bank_variables
        WHERE project_id = $1
        ORDER BY created_at ASC, key ASC, name ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut bank_variables = Vec::with_capacity(bank_var_rows.len());
    for row in bank_var_rows {
        let (scope, api_key) = match row.scope.as_str() {
            "api" => (
                BankVariableScope::Api,
                row.api_id.and_then(|id| api_id_to_sync_key.get(&id).cloned()),
            ),
            "scenario" => (
                BankVariableScope::Scenario,
                row.scenario_id
                    .and_then(|id| scenario_id_to_key.get(&id).cloned()),
            ),
            _ => (BankVariableScope::Global, None),
        };
        let value = if row.is_secret { None } else { row.value };
        bank_variables.push(BankVariableSpec {
            key: row.key,
            name: row.name,
            scope,
            api_key,
            value,
            is_secret: row.is_secret,
            source: row.source,
        });
    }

    let bank_op_rows = sqlx::query_as::<_, SyncBankOpRow>(
        r#"
        SELECT
            key, name, op_type, datasource_id, sql_text, redis_command,
            redis_args, capture_rules, timeout_ms, max_rows, is_write
        FROM simmock_bank_operations
        WHERE project_id = $1 AND op_type IN ('db_query', 'redis_cmd')
        ORDER BY created_at ASC, key ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut bank_operations = Vec::with_capacity(bank_op_rows.len());
    for row in bank_op_rows {
        let op_type = match row.op_type.as_str() {
            "redis_cmd" => BankOperationType::RedisCmd,
            _ => BankOperationType::DbQuery,
        };
        let datasource_key = row
            .datasource_id
            .and_then(|id| ds_id_to_key.get(&id))
            .cloned()
            .unwrap_or_default();
        bank_operations.push(BankOperationSpec {
            key: row.key,
            name: row.name,
            op_type,
            datasource_key,
            sql_text: row.sql_text,
            redis_command: row.redis_command,
            redis_args: row.redis_args.and_then(|v| serde_json::from_value(v).ok()),
            timeout_ms: u64::try_from(row.timeout_ms.max(0)).unwrap_or(5000),
            max_rows: u32::try_from(row.max_rows.max(1)).ok(),
            is_write: row.is_write,
            capture_rules: serde_json::from_value(row.capture_rules).unwrap_or_default(),
        });
    }

    let plan_rows = sqlx::query_as::<_, SyncLoadPlanRow>(
        r#"
        SELECT
            plan_key, name, scenario_id, target_env_slug,
            profile, datasets, sla_rules, push_report_to_server
        FROM simmock_load_plans
        WHERE project_id = $1
        ORDER BY created_at ASC, plan_key ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;

    let mut load_plans = Vec::with_capacity(plan_rows.len());
    for row in plan_rows {
        let Some(scenario_key) = scenario_id_to_key.get(&row.scenario_id).cloned() else {
            continue;
        };
        let Ok(profile) = serde_json::from_value(row.profile) else {
            continue;
        };
        load_plans.push(LoadPlanSpec {
            id: row.plan_key,
            name: row.name,
            scenario_id: scenario_key,
            target_env_slug: row.target_env_slug,
            profile,
            datasets: serde_json::from_value(row.datasets).unwrap_or_default(),
            sla_rules: serde_json::from_value(row.sla_rules).unwrap_or_default(),
            push_report_to_server: row.push_report_to_server,
        });
    }

    let asset_rows = sqlx::query_as::<_, SyncAssetRow>(
        r#"
        SELECT id, asset_key, kind, name, relative_path, mime_type, sha256, size_bytes, object_id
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
        assets_manifest.push(AssetManifestEntry {
            asset_key: row.asset_key,
            kind,
            relative_path: row.relative_path,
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
            variables: bank_variables,
            operations: bank_operations,
        },
        scenarios,
        load_plans,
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

    let mut conn = ctx.state.pool.acquire().await?;
    let envelope = load_project_envelope_from_db(&mut conn, &project, include_local_envs).await?;
    let base_hashes = compute_base_hashes(&envelope, include_local_envs)?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "project": envelope,
            "base_hashes": base_hashes
        }),
    ))
}

struct ParsedPushRequest {
    project_val: Value,
    base_hashes: Option<BTreeMap<String, String>>,
    include_local_envs: Option<bool>,
    conflict_strategy: Option<String>,
}

fn parse_sync_push_body(raw: Value) -> Result<ParsedPushRequest, ServerError> {
    if raw.get("format").and_then(Value::as_str) == Some(PROJECT_FORMAT) {
        return Ok(ParsedPushRequest {
            project_val: raw,
            base_hashes: None,
            include_local_envs: None,
            conflict_strategy: None,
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

    Ok(ParsedPushRequest {
        project_val,
        base_hashes,
        include_local_envs,
        conflict_strategy,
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

    for bv in &mut incoming.bank.variables {
        bv.key = bv.key.trim().to_string();
        bv.name = bv.name.trim().to_string();
        if let Some(ref mut ak) = bv.api_key {
            *ak = ak.trim().to_string();
        }
        bv.source = bv.source.trim().to_string();
    }

    for op in &mut incoming.bank.operations {
        op.key = op.key.trim().to_string();
        op.name = op.name.trim().to_string();
        op.datasource_key = op.datasource_key.trim().to_string();
        if let Some(ref mut cmd) = op.redis_command {
            *cmd = cmd.trim().to_string();
        }
    }

    for sc in &mut incoming.scenarios {
        sc.id = sc.id.trim().to_string();
        sc.name = sc.name.trim().to_string();
    }

    for lp in &mut incoming.load_plans {
        lp.id = lp.id.trim().to_string();
        lp.name = lp.name.trim().to_string();
        lp.scenario_id = lp.scenario_id.trim().to_string();
        lp.target_env_slug = lp.target_env_slug.trim().to_string();
    }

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
        for ex in &api.examples {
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

    let mut seen_var_keys = BTreeSet::new();
    let mut seen_var_slots = BTreeSet::new();
    for var in &incoming.bank.variables {
        let key = validate_bank_key(&var.key, "变量 key", "Bank variable `key`")?;
        if !seen_var_keys.insert(key.clone()) {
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
        let scope_tag = match var.scope {
            BankVariableScope::Global => "global",
            BankVariableScope::Api => "api",
            BankVariableScope::Scenario => "scenario",
        };
        let target_ref = var.api_key.as_deref().map(str::trim).unwrap_or("");
        if !seen_var_slots.insert((scope_tag, target_ref.to_string(), name.to_string())) {
            return Err(ServerError::validation_failed(
                format!("同一作用域下存在重复的数据银行变量 `{name}`"),
                format!("Duplicate bank variable `(scope, api_key, name)` for `{name}` in `{scope_tag}`"),
            ));
        }
    }

    let mut seen_op_keys = BTreeSet::new();
    for op in &incoming.bank.operations {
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
    }

    let mut seen_scenario_ids = BTreeSet::new();
    for sc in &incoming.scenarios {
        let key = validate_bank_key(&sc.id, "场景 key", "Scenario `id`")?;
        if !seen_scenario_ids.insert(key.clone()) {
            return Err(ServerError::validation_failed(
                format!("重复的场景标识 `{key}`"),
                format!("Duplicate scenario id `{key}`"),
            ));
        }
        let name = sc.name.trim();
        if name.is_empty() {
            return Err(ServerError::validation_failed(
                "场景名称不能为空",
                "Scenario name must not be empty",
            ));
        }
        validate_max_chars(name, 120, "场景名称", "Scenario name")?;
    }

    let mut seen_plan_ids = BTreeSet::new();
    for lp in &incoming.load_plans {
        let key = validate_bank_key(&lp.id, "压测计划 key", "Load plan `id`")?;
        if !seen_plan_ids.insert(key.clone()) {
            return Err(ServerError::validation_failed(
                format!("重复的压测计划标识 `{key}`"),
                format!("Duplicate load plan id `{key}`"),
            ));
        }
        let name = lp.name.trim();
        if name.is_empty() {
            return Err(ServerError::validation_failed(
                "压测计划名称不能为空",
                "Load plan name must not be empty",
            ));
        }
        validate_max_chars(name, 120, "压测计划名称", "Load plan name")?;
        validate_max_chars(&lp.target_env_slug, 64, "target_env_slug", "target_env_slug")?;
        if lp.profile.max_vus == 0 {
            return Err(ServerError::validation_failed(
                "profile.max_vus 必须大于 0",
                "`profile.max_vus` must be greater than 0",
            ));
        }
        validate_sla_rules(&lp.sla_rules)
            .map_err(|err| ServerError::validation_failed(err.zh, err.en))?;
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
        validate_max_chars(&asset.relative_path, 512, "relative_path", "relative_path")?;
        if asset.relative_path.contains('\0') || asset.relative_path.contains('\\') {
            return Err(ServerError::validation_failed(
                "relative_path 包含非法字符",
                "`relative_path` contains invalid characters",
            ));
        }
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
    Applied {
        project_code: String,
        base_hashes: BTreeMap<String, String>,
        missing_asset_blobs: Vec<String>,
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
    validate_project_secrets(&incoming_project).map_err(map_protocol_err)?;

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

    normalize_incoming_envelope(&mut incoming_project)?;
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
        SyncPushTxOutcome::Applied {
            project_code,
            base_hashes,
            missing_asset_blobs,
        } => {
            tx.commit()
                .await
                .map_err(|err| map_sync_tx_error(SyncTxError::Sqlx(err)))?;
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "ok": true,
                    "synced": true,
                    "project_code": project_code,
                    "base_hashes": base_hashes,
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

    // Check scope collisions even when client omits `base_hashes`.
    let scope_check_plan = compute_project_sync_plan(
        &BTreeMap::new(),
        incoming_project,
        &current_server_full,
        effective_include_local_envs,
    )
    .map_err(map_protocol_err)?;
    let _ = scope_check_plan;

    if let Some(ref client_base) = parsed.base_hashes {
        if !force_local {
            let plan = compute_project_sync_plan(
                client_base,
                incoming_project,
                &current_server_full,
                effective_include_local_envs,
            )
            .map_err(map_protocol_err)?;
            if plan.conflict_count > 0 || plan.pull_count > 0 {
                return Ok(SyncPushTxOutcome::Conflict(Box::new(plan)));
            }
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
            sqlx::query("DELETE FROM simmock_environments WHERE id = $1")
                .bind(existing.id)
                .execute(&mut **tx)
                .await?;
        }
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
        let pre_steps_json =
            serde_json::to_value(&api.pre_steps).map_err(|_| ServerError::internal_error())?;
        let post_steps_json =
            serde_json::to_value(&api.post_steps).map_err(|_| ServerError::internal_error())?;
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
            "SELECT id, name, latest_version_no FROM simmock_api_examples WHERE api_id = $1 FOR UPDATE",
        )
        .bind(api_id)
        .fetch_all(&mut **tx)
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
            let ex_pre_steps =
                serde_json::to_value(&ex.pre_steps).map_err(|_| ServerError::internal_error())?;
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
                asset_refs: json!([]),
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

            if let Some(existing_ex) = existing_ex_by_name.remove(&ex_name) {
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

        for (_, stale_ex) in existing_ex_by_name {
            sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1")
                .bind(stale_ex.id)
                .execute(&mut **tx)
                .await?;
        }
    }

    for (_, stale_api_id) in existing_apis_by_route {
        sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
            .bind(stale_api_id)
            .execute(&mut **tx)
            .await?;
    }

    // 6. Sync scenarios.
    let existing_scenarios: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, scenario_key FROM simmock_scenarios WHERE project_id = $1 FOR UPDATE",
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing_scenarios_by_key: HashMap<String, Uuid> =
        existing_scenarios.into_iter().map(|(id, k)| (k, id)).collect();
    let mut scenario_key_to_id: HashMap<String, Uuid> = HashMap::new();

    for sc in &incoming_project.scenarios {
        let scenario_key = validate_bank_key(&sc.id, "场景 key", "Scenario `id`")?;
        let variables_json =
            serde_json::to_value(&sc.variables).map_err(|_| ServerError::internal_error())?;
        let setup_json =
            serde_json::to_value(&sc.setup_steps).map_err(|_| ServerError::internal_error())?;
        let main_json =
            serde_json::to_value(&sc.main_steps).map_err(|_| ServerError::internal_error())?;
        let teardown_json =
            serde_json::to_value(&sc.teardown_steps).map_err(|_| ServerError::internal_error())?;
        let canonical_hash =
            scenario_canonical_sha256(sc).map_err(|_| ServerError::internal_error())?;

        let sc_id = if let Some(existing_id) = existing_scenarios_by_key.remove(&scenario_key) {
            sqlx::query(
                r#"
                UPDATE simmock_scenarios
                SET name = $1,
                    description = $2,
                    variables = $3,
                    setup_steps = $4,
                    main_steps = $5,
                    teardown_steps = $6,
                    canonical_hash = $7,
                    updated_at = NOW()
                WHERE id = $8
                "#,
            )
            .bind(sc.name.trim())
            .bind(&sc.description)
            .bind(&variables_json)
            .bind(&setup_json)
            .bind(&main_json)
            .bind(&teardown_json)
            .bind(&canonical_hash)
            .bind(existing_id)
            .execute(&mut **tx)
            .await?;
            existing_id
        } else {
            sqlx::query_scalar::<_, Uuid>(
                r#"
                INSERT INTO simmock_scenarios (
                    project_id, scenario_key, name, description,
                    variables, setup_steps, main_steps, teardown_steps, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                RETURNING id
                "#,
            )
            .bind(project.id)
            .bind(&scenario_key)
            .bind(sc.name.trim())
            .bind(&sc.description)
            .bind(&variables_json)
            .bind(&setup_json)
            .bind(&main_json)
            .bind(&teardown_json)
            .bind(&canonical_hash)
            .fetch_one(&mut **tx)
            .await?
        };
        scenario_key_to_id.insert(scenario_key, sc_id);
    }

    for (_, stale_sc_id) in existing_scenarios_by_key {
        sqlx::query("DELETE FROM simmock_scenarios WHERE id = $1")
            .bind(stale_sc_id)
            .execute(&mut **tx)
            .await?;
    }

    // 7. Sync bank variables (preserving existing `secrets_ciphertext` for secret variables).
    let existing_bank_vars = sqlx::query_as::<_, SyncBankVarRow>(
        r#"
        SELECT id, key, name, scope, api_id, scenario_id, value, secrets_ciphertext, is_secret, source
        FROM simmock_bank_variables
        WHERE project_id = $1
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;

    let mut existing_bv_by_slot: HashMap<(String, Option<Uuid>, Option<Uuid>, String), SyncBankVarRow> =
        HashMap::new();
    let mut existing_bv_by_key: HashMap<String, SyncBankVarRow> = HashMap::new();
    for bv in existing_bank_vars {
        let slot = (bv.scope.clone(), bv.api_id, bv.scenario_id, bv.name.clone());
        existing_bv_by_key.insert(bv.key.clone(), SyncBankVarRow {
            id: bv.id,
            key: bv.key.clone(),
            name: bv.name.clone(),
            scope: bv.scope.clone(),
            api_id: bv.api_id,
            scenario_id: bv.scenario_id,
            value: bv.value.clone(),
            secrets_ciphertext: bv.secrets_ciphertext.clone(),
            is_secret: bv.is_secret,
            source: bv.source.clone(),
        });
        existing_bv_by_slot.insert(slot, bv);
    }

    struct ResolvedBankVar<'a> {
        spec: &'a BankVariableSpec,
        key: String,
        name: String,
        scope_str: &'static str,
        api_id: Option<Uuid>,
        scenario_id: Option<Uuid>,
        target_row_id: Uuid,
        is_existing_slot: bool,
        preserved_ct: Option<String>,
    }

    let mut resolved_vars = Vec::with_capacity(incoming_project.bank.variables.len());
    let mut kept_bv_ids = BTreeSet::new();
    for bv in &incoming_project.bank.variables {
        let key = validate_bank_key(&bv.key, "变量 key", "Bank variable `key`")?;
        let name = bv.name.trim().to_string();
        let (scope_str, api_id, scenario_id) = match bv.scope {
            BankVariableScope::Global => ("global", None, None),
            BankVariableScope::Api => {
                let target_key = bv.api_key.as_deref().map(str::trim).unwrap_or("");
                let aid = api_key_to_id.get(target_key).copied().ok_or_else(|| {
                    ServerError::validation_failed(
                        format!("数据银行变量 `{key}` 引用的 API `{target_key}` 不存在"),
                        format!("Bank variable `{key}` references unknown API `{target_key}`"),
                    )
                })?;
                ("api", Some(aid), None)
            }
            BankVariableScope::Scenario => {
                let target_key = bv.api_key.as_deref().map(str::trim).unwrap_or("");
                let sid = scenario_key_to_id.get(target_key).copied().ok_or_else(|| {
                    ServerError::validation_failed(
                        format!("数据银行变量 `{key}` 引用的场景 `{target_key}` 不存在"),
                        format!("Bank variable `{key}` references unknown scenario `{target_key}`"),
                    )
                })?;
                ("scenario", None, Some(sid))
            }
        };

        let slot = (scope_str.to_string(), api_id, scenario_id, name.clone());
        let existing_slot_row = existing_bv_by_slot.get(&slot);
        let matched = existing_slot_row.or_else(|| existing_bv_by_key.get(&key));
        let (target_row_id, is_existing_slot) = match existing_slot_row {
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
            scope_str,
            api_id,
            scenario_id,
            target_row_id,
            is_existing_slot,
            preserved_ct,
        });
    }

    for existing in existing_bv_by_slot.values() {
        if !kept_bv_ids.contains(&existing.id) {
            sqlx::query("DELETE FROM simmock_bank_variables WHERE id = $1")
                .bind(existing.id)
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
                WHERE id = $6
                "#,
            )
            .bind(&rv.key)
            .bind(&value)
            .bind(&rv.preserved_ct)
            .bind(rv.spec.is_secret)
            .bind(&source)
            .bind(rv.target_row_id)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO simmock_bank_variables (
                    id, project_id, key, name, scope, api_id, scenario_id,
                    value, secrets_ciphertext, is_secret, source, description
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, '')
                "#,
            )
            .bind(rv.target_row_id)
            .bind(project.id)
            .bind(&rv.key)
            .bind(&rv.name)
            .bind(rv.scope_str)
            .bind(rv.api_id)
            .bind(rv.scenario_id)
            .bind(&value)
            .bind(&rv.preserved_ct)
            .bind(rv.spec.is_secret)
            .bind(&source)
            .execute(&mut **tx)
            .await?;
        }
    }

    // 8. Sync bank operations (`db_query` / `redis_cmd`).
    let existing_op_rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, key FROM simmock_bank_operations WHERE project_id = $1 AND op_type IN ('db_query', 'redis_cmd') FOR UPDATE",
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing_ops_by_key: HashMap<String, Uuid> =
        existing_op_rows.into_iter().map(|(id, k)| (k, id)).collect();

    for op in &incoming_project.bank.operations {
        let key = validate_bank_key(&op.key, "操作 key", "Bank operation `key`")?;
        let op_type_str = match op.op_type {
            BankOperationType::DbQuery => "db_query",
            BankOperationType::RedisCmd => "redis_cmd",
        };
        let datasource_id = if op.datasource_key.trim().is_empty() {
            None
        } else {
            ds_key_to_id.get(op.datasource_key.trim()).copied()
        };
        let redis_args_json = op
            .redis_args
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ServerError::internal_error())?;
        let capture_rules_json =
            serde_json::to_value(&op.capture_rules).map_err(|_| ServerError::internal_error())?;
        let timeout_ms = if op.timeout_ms == 0 {
            5000
        } else {
            i32::try_from(op.timeout_ms.min(i32::MAX as u64)).unwrap_or(5000)
        };
        let max_rows = i32::try_from(op.max_rows.unwrap_or(100).max(1).min(i32::MAX as u32))
            .unwrap_or(100);

        if let Some(existing_id) = existing_ops_by_key.remove(&key) {
            sqlx::query(
                r#"
                UPDATE simmock_bank_operations
                SET name = $1,
                    op_type = $2,
                    datasource_id = $3,
                    sql_text = $4,
                    redis_command = $5,
                    redis_args = $6,
                    capture_rules = $7,
                    timeout_ms = $8,
                    max_rows = $9,
                    is_write = $10,
                    updated_at = NOW()
                WHERE id = $11
                "#,
            )
            .bind(op.name.trim())
            .bind(op_type_str)
            .bind(datasource_id)
            .bind(&op.sql_text)
            .bind(&op.redis_command)
            .bind(&redis_args_json)
            .bind(&capture_rules_json)
            .bind(timeout_ms)
            .bind(max_rows)
            .bind(op.is_write)
            .bind(existing_id)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO simmock_bank_operations (
                    project_id, key, name, op_type, datasource_id, sql_text,
                    redis_command, redis_args, http_config, capture_rules,
                    timeout_ms, max_rows, is_write, description
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NULL, $9, $10, $11, $12, '')
                "#,
            )
            .bind(project.id)
            .bind(&key)
            .bind(op.name.trim())
            .bind(op_type_str)
            .bind(datasource_id)
            .bind(&op.sql_text)
            .bind(&op.redis_command)
            .bind(&redis_args_json)
            .bind(&capture_rules_json)
            .bind(timeout_ms)
            .bind(max_rows)
            .bind(op.is_write)
            .execute(&mut **tx)
            .await?;
        }
    }

    for (_, stale_op_id) in existing_ops_by_key {
        sqlx::query("DELETE FROM simmock_bank_operations WHERE id = $1")
            .bind(stale_op_id)
            .execute(&mut **tx)
            .await?;
    }

    // 9. Sync load plans.
    let existing_plan_rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, plan_key FROM simmock_load_plans WHERE project_id = $1 FOR UPDATE",
    )
    .bind(project.id)
    .fetch_all(&mut **tx)
    .await?;
    let mut existing_plans_by_key: HashMap<String, Uuid> =
        existing_plan_rows.into_iter().map(|(id, k)| (k, id)).collect();

    for lp in &incoming_project.load_plans {
        let plan_key = validate_bank_key(&lp.id, "压测计划 key", "Load plan `id`")?;
        let scenario_id = scenario_key_to_id
            .get(lp.scenario_id.trim())
            .copied()
            .ok_or_else(|| {
                ServerError::validation_failed(
                    format!("压测计划 `{plan_key}` 引用的场景 `{}` 不存在", lp.scenario_id),
                    format!(
                        "Load plan `{plan_key}` references unknown scenario `{}`",
                        lp.scenario_id
                    ),
                )
            })?;
        let profile_json =
            serde_json::to_value(&lp.profile).map_err(|_| ServerError::internal_error())?;
        let datasets_json =
            serde_json::to_value(&lp.datasets).map_err(|_| ServerError::internal_error())?;
        let sla_json =
            serde_json::to_value(&lp.sla_rules).map_err(|_| ServerError::internal_error())?;
        let canonical_hash =
            load_plan_canonical_sha256(lp).map_err(|_| ServerError::internal_error())?;

        if let Some(existing_id) = existing_plans_by_key.remove(&plan_key) {
            sqlx::query(
                r#"
                UPDATE simmock_load_plans
                SET name = $1,
                    scenario_id = $2,
                    target_env_slug = $3,
                    profile = $4,
                    datasets = $5,
                    sla_rules = $6,
                    push_report_to_server = $7,
                    canonical_hash = $8,
                    updated_at = NOW()
                WHERE id = $9
                "#,
            )
            .bind(lp.name.trim())
            .bind(scenario_id)
            .bind(lp.target_env_slug.trim())
            .bind(&profile_json)
            .bind(&datasets_json)
            .bind(&sla_json)
            .bind(lp.push_report_to_server)
            .bind(&canonical_hash)
            .bind(existing_id)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO simmock_load_plans (
                    project_id, plan_key, name, scenario_id, target_env_slug,
                    profile, datasets, sla_rules, push_report_to_server, canonical_hash
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                "#,
            )
            .bind(project.id)
            .bind(&plan_key)
            .bind(lp.name.trim())
            .bind(scenario_id)
            .bind(lp.target_env_slug.trim())
            .bind(&profile_json)
            .bind(&datasets_json)
            .bind(&sla_json)
            .bind(lp.push_report_to_server)
            .bind(&canonical_hash)
            .execute(&mut **tx)
            .await?;
        }
    }

    for (_, stale_plan_id) in existing_plans_by_key {
        sqlx::query("DELETE FROM simmock_load_plans WHERE id = $1")
            .bind(stale_plan_id)
            .execute(&mut **tx)
            .await?;
    }

    // 10. Sync assets manifest & collect missing blob SHA-256 digests (project-scoped CAS PoP).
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
            WHERE a.project_id = $1 AND a.sha256 = $2 AND s.source = 'db' AND s.content_bytes IS NOT NULL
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
        sqlx::query("DELETE FROM simmock_assets WHERE id = $1")
            .bind(stale_asset.id)
            .execute(&mut **tx)
            .await?;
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
        let kind_str = sync_entity_kind_str(item.kind);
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
                "missing_asset_blobs": missing_asset_blobs.len()
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    Ok(SyncPushTxOutcome::Applied {
        project_code: updated_project.code,
        base_hashes: new_base_hashes,
        missing_asset_blobs,
    })
}
