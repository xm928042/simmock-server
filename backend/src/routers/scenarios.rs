use std::collections::BTreeMap;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_matcher::MatchType;
use simmock_protocol::{
    ApiSpec, BankSpec, ProjectMeta, ProtocolKind, ScenarioSpec, ScenarioStepSpec,
    SimMockProjectEnvelope, PROJECT_FORMAT,
};
use simmock_runner::detect_main_bank_ops;
use sqlx::{Executor, FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRecord, ProjectRole};
use crate::bank::validate_bank_key;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    escape_like_pattern, parse_uuid_param, unique_violation_constraint, validate_max_chars,
    RequestContext,
};

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ScenarioRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub scenario_key: String,
    pub name: String,
    pub description: String,
    pub variables: Value,
    pub setup_steps: Value,
    pub main_steps: Value,
    pub teardown_steps: Value,
    pub canonical_hash: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateScenarioRequest {
    scenario_key: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    variables: Option<Value>,
    #[serde(default)]
    setup_steps: Option<Value>,
    #[serde(default)]
    main_steps: Option<Value>,
    #[serde(default)]
    teardown_steps: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct PatchScenarioRequest {
    #[serde(default)]
    scenario_key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    variables: Option<Value>,
    #[serde(default)]
    setup_steps: Option<Value>,
    #[serde(default)]
    main_steps: Option<Value>,
    #[serde(default)]
    teardown_steps: Option<Value>,
}

#[derive(Debug, FromRow)]
struct MinimalApiStepsRow {
    protocol: String,
    method: String,
    path: String,
    name: String,
    pre_steps: Value,
    post_steps: Value,
}

fn validate_scenario_name(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "场景名称不能为空",
            "Scenario name must not be empty",
        ));
    }
    validate_max_chars(trimmed, 120, "场景名称", "Scenario name")?;
    Ok(trimmed.to_string())
}

fn parse_variables_map(val: &Value) -> Result<BTreeMap<String, Value>, ServerError> {
    let obj = val.as_object().ok_or_else(|| {
        ServerError::validation_failed(
            "场景变量 variables 必须为 JSON 对象",
            "Scenario `variables` must be a JSON object",
        )
    })?;
    Ok(obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}

fn parse_steps_vec(
    val: &Value,
    field_zh: &str,
    field_en: &str,
) -> Result<Vec<ScenarioStepSpec>, ServerError> {
    if !val.is_array() {
        return Err(ServerError::validation_failed(
            format!("{field_zh} 必须为 JSON 数组"),
            format!("`{field_en}` must be a JSON array"),
        ));
    }
    serde_json::from_value::<Vec<ScenarioStepSpec>>(val.clone()).map_err(|_| {
        ServerError::validation_failed(
            format!("{field_zh} 包含无效的步骤结构"),
            format!("`{field_en}` contains invalid ScenarioStepSpec entries"),
        )
    })
}

fn build_scenario_spec(
    scenario_key: &str,
    name: &str,
    description: &str,
    variables: &Value,
    setup_steps: &Value,
    main_steps: &Value,
    teardown_steps: &Value,
) -> Result<ScenarioSpec, ServerError> {
    Ok(ScenarioSpec {
        id: scenario_key.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        variables: parse_variables_map(variables)?,
        setup_steps: parse_steps_vec(setup_steps, "前置步骤 setup_steps", "setup_steps")?,
        main_steps: parse_steps_vec(main_steps, "主步骤 main_steps", "main_steps")?,
        teardown_steps: parse_steps_vec(teardown_steps, "清理步骤 teardown_steps", "teardown_steps")?,
    })
}

fn compute_scenario_hash(spec: &ScenarioSpec) -> Result<String, ServerError> {
    simmock_protocol::scenario_canonical_sha256(spec).map_err(|_| ServerError::internal_error())
}

fn parse_protocol_kind(raw: &str) -> ProtocolKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "graphql" => ProtocolKind::Graphql,
        "sse" => ProtocolKind::Sse,
        "websocket" => ProtocolKind::Websocket,
        "grpc" => ProtocolKind::Grpc,
        _ => ProtocolKind::Http,
    }
}

async fn load_minimal_project_for_bank_scan<'e, E>(
    executor: E,
    project: &ProjectRecord,
) -> Result<SimMockProjectEnvelope, ServerError>
where
    E: Executor<'e, Database = Postgres>,
{
    let rows = sqlx::query_as::<_, MinimalApiStepsRow>(
        r#"
        SELECT protocol, method, path, name, pre_steps, post_steps
        FROM simmock_apis
        WHERE project_id = $1
        "#,
    )
    .bind(project.id)
    .fetch_all(executor)
    .await?;

    let apis = rows
        .into_iter()
        .map(|row| ApiSpec {
            protocol: parse_protocol_kind(&row.protocol),
            directory_path: String::new(),
            method: row.method,
            path: row.path,
            match_type: MatchType::Exact,
            priority: 0,
            name: row.name,
            description: String::new(),
            sort_order: 0,
            pre_steps: serde_json::from_value(row.pre_steps).unwrap_or_default(),
            post_steps: serde_json::from_value(row.post_steps).unwrap_or_default(),
            grpc: None,
            assertions: Vec::new(),
            examples: Vec::new(),
        })
        .collect();

    Ok(SimMockProjectEnvelope {
        format: PROJECT_FORMAT.to_string(),
        exported_at: String::new(),
        project: ProjectMeta {
            code: project.code.clone(),
            name: project.name.clone(),
            description: project.description.clone(),
            faker_locale: project.faker_locale.clone(),
            base_path: project.base_path.clone(),
            default_port: u16::try_from(project.default_port).unwrap_or(8080),
            global_headers: BTreeMap::new(),
            upstream_proxy: None,
        },
        directories: Vec::new(),
        environments: Vec::new(),
        apis,
        bank: BankSpec::default(),
        scenarios: Vec::new(),
        load_plans: Vec::new(),
        assets_manifest: Vec::new(),
    })
}

async fn compute_main_bank_ops_warning<'e, E>(
    executor: E,
    project: &ProjectRecord,
    spec: &ScenarioSpec,
) -> Result<Vec<String>, ServerError>
where
    E: Executor<'e, Database = Postgres>,
{
    let minimal = load_minimal_project_for_bank_scan(executor, project).await?;
    Ok(detect_main_bank_ops(spec, &minimal))
}

/// `GET /api/projects/{project_ref}/scenarios` — paginated list with optional `?q=` filter (`Viewer+`).
pub async fn list_scenarios(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let (page, page_size, offset) = ctx.pagination()?;
    let q_filter = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like_pattern(&s)));

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_scenarios WHERE project_id = ");
    count_qb.push_bind(project.id);
    if let Some(ref pattern) = q_filter {
        count_qb.push(" AND (scenario_key ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\' OR name ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\')");
    }

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, project_id, scenario_key, name, description,
            variables, setup_steps, main_steps, teardown_steps,
            canonical_hash, created_at, updated_at
        FROM simmock_scenarios
        WHERE project_id = 
        "#,
    );
    list_qb.push_bind(project.id);
    if let Some(ref pattern) = q_filter {
        list_qb.push(" AND (scenario_key ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\' OR name ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\')");
    }
    list_qb.push(" ORDER BY created_at DESC, id ASC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let items = list_qb
        .build_query_as::<ScenarioRecord>()
        .fetch_all(&ctx.state.pool)
        .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "items": items,
            "total": total,
            "page": page,
            "page_size": page_size
        }),
    ))
}

/// `POST /api/projects/{project_ref}/scenarios` — creates a three-phase scenario (`Member+`).
pub async fn create_scenario(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateScenarioRequest = ctx.parse_json()?;
    let scenario_key = validate_bank_key(&body.scenario_key, "场景标识 scenario_key", "scenario_key")?;
    let name = validate_scenario_name(&body.name)?;
    let description = body.description.unwrap_or_default();
    let variables = body.variables.unwrap_or_else(|| json!({}));
    let setup_steps = body.setup_steps.unwrap_or_else(|| json!([]));
    let main_steps = body.main_steps.unwrap_or_else(|| json!([]));
    let teardown_steps = body.teardown_steps.unwrap_or_else(|| json!([]));

    let spec = build_scenario_spec(
        &scenario_key,
        &name,
        &description,
        &variables,
        &setup_steps,
        &main_steps,
        &teardown_steps,
    )?;
    let canonical_hash = compute_scenario_hash(&spec)?;
    let warnings = compute_main_bank_ops_warning(&ctx.state.pool, &project, &spec).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let insert_res = sqlx::query_as::<_, ScenarioRecord>(
        r#"
        INSERT INTO simmock_scenarios (
            project_id, scenario_key, name, description,
            variables, setup_steps, main_steps, teardown_steps, canonical_hash
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING
            id, project_id, scenario_key, name, description,
            variables, setup_steps, main_steps, teardown_steps,
            canonical_hash, created_at, updated_at
        "#,
    )
    .bind(project.id)
    .bind(&scenario_key)
    .bind(&name)
    .bind(&description)
    .bind(&variables)
    .bind(&setup_steps)
    .bind(&main_steps)
    .bind(&teardown_steps)
    .bind(&canonical_hash)
    .fetch_one(&mut *tx)
    .await;

    let scenario = match insert_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下 scenario_key 已存在",
                    "A scenario with this `scenario_key` already exists in this project",
                ));
            }
            if crate::routers::is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "目标项目不存在或已被删除",
                    "Target project does not exist or was deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "scenario.create", "scenario")
            .with_project_id(Some(project.id))
            .with_target_id(scenario.id.to_string())
            .with_detail(json!({
                "scenario_key": scenario.scenario_key,
                "name": scenario.name,
                "main_bank_ops_warning": warnings
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "scenario": scenario,
            "main_bank_ops_warning": warnings
        }),
    ))
}

/// `GET /api/projects/{project_ref}/scenarios/{scenario_id}` — fetches a scenario and `main_bank_ops_warning` (`Viewer+`).
pub async fn get_scenario(
    ctx: &RequestContext,
    project_ref: &str,
    scenario_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let scenario_id = parse_uuid_param(scenario_id_raw, "场景 ID", "scenario ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let scenario = sqlx::query_as::<_, ScenarioRecord>(
        r#"
        SELECT
            id, project_id, scenario_key, name, description,
            variables, setup_steps, main_steps, teardown_steps,
            canonical_hash, created_at, updated_at
        FROM simmock_scenarios
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(scenario_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("场景不存在", "Scenario not found"))?;

    let spec = build_scenario_spec(
        &scenario.scenario_key,
        &scenario.name,
        &scenario.description,
        &scenario.variables,
        &scenario.setup_steps,
        &scenario.main_steps,
        &scenario.teardown_steps,
    )?;
    let warnings = compute_main_bank_ops_warning(&ctx.state.pool, &project, &spec).await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "scenario": scenario,
            "main_bank_ops_warning": warnings
        }),
    ))
}

/// `PATCH /api/projects/{project_ref}/scenarios/{scenario_id}` — updates a scenario (`Member+`).
pub async fn patch_scenario(
    ctx: &RequestContext,
    project_ref: &str,
    scenario_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let scenario_id = parse_uuid_param(scenario_id_raw, "场景 ID", "scenario ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: PatchScenarioRequest = ctx.parse_json()?;
    let next_key_opt = match body.scenario_key {
        Some(ref raw) => Some(validate_bank_key(raw, "场景标识 scenario_key", "scenario_key")?),
        None => None,
    };
    let next_name_opt = match body.name {
        Some(ref raw) => Some(validate_scenario_name(raw)?),
        None => None,
    };

    let mut tx = ctx.state.pool.begin().await?;
    let current = sqlx::query_as::<_, ScenarioRecord>(
        r#"
        SELECT
            id, project_id, scenario_key, name, description,
            variables, setup_steps, main_steps, teardown_steps,
            canonical_hash, created_at, updated_at
        FROM simmock_scenarios
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(scenario_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("场景不存在", "Scenario not found"))?;

    let scenario_key = next_key_opt.unwrap_or(current.scenario_key);
    let name = next_name_opt.unwrap_or(current.name);
    let description = body.description.unwrap_or(current.description);
    let variables = body.variables.unwrap_or(current.variables);
    let setup_steps = body.setup_steps.unwrap_or(current.setup_steps);
    let main_steps = body.main_steps.unwrap_or(current.main_steps);
    let teardown_steps = body.teardown_steps.unwrap_or(current.teardown_steps);

    let spec = build_scenario_spec(
        &scenario_key,
        &name,
        &description,
        &variables,
        &setup_steps,
        &main_steps,
        &teardown_steps,
    )?;
    let canonical_hash = compute_scenario_hash(&spec)?;

    let update_res = sqlx::query_as::<_, ScenarioRecord>(
        r#"
        UPDATE simmock_scenarios
        SET
            scenario_key = $1,
            name = $2,
            description = $3,
            variables = $4,
            setup_steps = $5,
            main_steps = $6,
            teardown_steps = $7,
            canonical_hash = $8,
            updated_at = NOW()
        WHERE id = $9 AND project_id = $10
        RETURNING
            id, project_id, scenario_key, name, description,
            variables, setup_steps, main_steps, teardown_steps,
            canonical_hash, created_at, updated_at
        "#,
    )
    .bind(&scenario_key)
    .bind(&name)
    .bind(&description)
    .bind(&variables)
    .bind(&setup_steps)
    .bind(&main_steps)
    .bind(&teardown_steps)
    .bind(&canonical_hash)
    .bind(scenario_id)
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下 scenario_key 已存在",
                    "A scenario with this `scenario_key` already exists in this project",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let warnings = compute_main_bank_ops_warning(&mut *tx, &project, &spec).await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "scenario.update", "scenario")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "scenario_key": updated.scenario_key,
                "name": updated.name,
                "main_bank_ops_warning": warnings
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "scenario": updated,
            "main_bank_ops_warning": warnings
        }),
    ))
}

/// `DELETE /api/projects/{project_ref}/scenarios/{scenario_id}` — deletes a scenario (`Member+`).
pub async fn delete_scenario(
    ctx: &RequestContext,
    project_ref: &str,
    scenario_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let scenario_id = parse_uuid_param(scenario_id_raw, "场景 ID", "scenario ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let deleted_key: Option<String> = sqlx::query_scalar(
        "DELETE FROM simmock_scenarios WHERE id = $1 AND project_id = $2 RETURNING scenario_key",
    )
    .bind(scenario_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(scenario_key) = deleted_key else {
        return Err(ServerError::not_found("场景不存在", "Scenario not found"));
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "scenario.delete", "scenario")
            .with_project_id(Some(project.id))
            .with_target_id(scenario_id.to_string())
            .with_detail(json!({
                "scenario_key": scenario_key
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_scenario_id": scenario_id
        }),
    ))
}
