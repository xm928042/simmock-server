use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_protocol::{DatasetBindingSpec, LoadPlanSpec, LoadProfileSpec, SlaRuleSpec};
use simmock_runner::validate_sla_rules;
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::bank::validate_bank_key;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    escape_like_pattern, is_foreign_key_violation, parse_uuid_param, unique_violation_constraint,
    validate_max_chars, RequestContext,
};

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct LoadPlanRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub plan_key: String,
    pub name: String,
    pub scenario_id: Uuid,
    pub target_env_slug: String,
    pub profile: Value,
    pub datasets: Value,
    pub sla_rules: Value,
    pub push_report_to_server: bool,
    pub canonical_hash: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateLoadPlanRequest {
    plan_key: String,
    name: String,
    scenario_id: Uuid,
    target_env_slug: String,
    profile: Value,
    #[serde(default)]
    datasets: Option<Value>,
    #[serde(default)]
    sla_rules: Option<Value>,
    #[serde(default)]
    push_report_to_server: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PatchLoadPlanRequest {
    #[serde(default)]
    plan_key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    scenario_id: Option<Uuid>,
    #[serde(default)]
    target_env_slug: Option<String>,
    #[serde(default)]
    profile: Option<Value>,
    #[serde(default)]
    datasets: Option<Value>,
    #[serde(default)]
    sla_rules: Option<Value>,
    #[serde(default)]
    push_report_to_server: Option<bool>,
}

fn validate_plan_name(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "压测计划名称不能为空",
            "Load plan name must not be empty",
        ));
    }
    validate_max_chars(trimmed, 120, "压测计划名称", "Load plan name")?;
    Ok(trimmed.to_string())
}

fn validate_target_env_slug(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "目标环境标识 target_env_slug 不能为空",
            "`target_env_slug` must not be empty",
        ));
    }
    validate_max_chars(trimmed, 64, "目标环境标识 target_env_slug", "target_env_slug")?;
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ServerError::validation_failed(
            "target_env_slug 不能包含空白或控制字符",
            "`target_env_slug` must not contain whitespace or control characters",
        ));
    }
    Ok(trimmed.to_string())
}

fn parse_and_validate_profile(val: &Value) -> Result<LoadProfileSpec, ServerError> {
    if !val.is_object() {
        return Err(ServerError::validation_failed(
            "压测模型 profile 必须为 JSON 对象",
            "`profile` must be a JSON object",
        ));
    }
    let profile: LoadProfileSpec = serde_json::from_value(val.clone()).map_err(|_| {
        ServerError::validation_failed(
            "压测模型 profile 结构或字段类型无效",
            "`profile` has invalid LoadProfileSpec fields",
        )
    })?;
    if profile.max_vus == 0 {
        return Err(ServerError::validation_failed(
            "profile.max_vus 必须大于 0",
            "`profile.max_vus` must be greater than 0",
        ));
    }
    Ok(profile)
}

fn parse_and_validate_datasets(val: &Value) -> Result<Vec<DatasetBindingSpec>, ServerError> {
    if !val.is_array() {
        return Err(ServerError::validation_failed(
            "数据集绑定 datasets 必须为 JSON 数组",
            "`datasets` must be a JSON array",
        ));
    }
    serde_json::from_value::<Vec<DatasetBindingSpec>>(val.clone()).map_err(|_| {
        ServerError::validation_failed(
            "数据集绑定 datasets 包含无效字段",
            "`datasets` contains invalid DatasetBindingSpec entries",
        )
    })
}

fn parse_and_validate_sla_rules(val: &Value) -> Result<Vec<SlaRuleSpec>, ServerError> {
    if !val.is_array() {
        return Err(ServerError::validation_failed(
            "SLA 规则 sla_rules 必须为 JSON 数组",
            "`sla_rules` must be a JSON array",
        ));
    }
    let rules = serde_json::from_value::<Vec<SlaRuleSpec>>(val.clone()).map_err(|_| {
        ServerError::validation_failed(
            "SLA 规则 sla_rules 包含无效字段",
            "`sla_rules` contains invalid SlaRuleSpec entries",
        )
    })?;
    validate_sla_rules(&rules)
        .map_err(|err| ServerError::validation_failed(err.zh, err.en))?;
    Ok(rules)
}

fn compute_load_plan_hash(spec: &LoadPlanSpec) -> Result<String, ServerError> {
    simmock_protocol::load_plan_canonical_sha256(spec).map_err(|_| ServerError::internal_error())
}

/// `GET /api/projects/{project_ref}/load-plans` — paginated list with `?q=` and `?scenario_id=` (`Viewer+`).
pub async fn list_load_plans(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let (page, page_size, offset) = ctx.pagination()?;
    let scenario_filter = match ctx.query_param("scenario_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "场景 ID", "scenario_id")?)
        }
        _ => None,
    };
    let q_filter = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like_pattern(&s)));

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_load_plans WHERE project_id = ");
    count_qb.push_bind(project.id);
    if let Some(sid) = scenario_filter {
        count_qb.push(" AND scenario_id = ");
        count_qb.push_bind(sid);
    }
    if let Some(ref pattern) = q_filter {
        count_qb.push(" AND (plan_key ILIKE ");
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
            id, project_id, plan_key, name, scenario_id, target_env_slug,
            profile, datasets, sla_rules, push_report_to_server,
            canonical_hash, created_at, updated_at
        FROM simmock_load_plans
        WHERE project_id = 
        "#,
    );
    list_qb.push_bind(project.id);
    if let Some(sid) = scenario_filter {
        list_qb.push(" AND scenario_id = ");
        list_qb.push_bind(sid);
    }
    if let Some(ref pattern) = q_filter {
        list_qb.push(" AND (plan_key ILIKE ");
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
        .build_query_as::<LoadPlanRecord>()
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

/// `POST /api/projects/{project_ref}/load-plans` — creates a load plan (`Member+`).
pub async fn create_load_plan(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateLoadPlanRequest = ctx.parse_json()?;
    let plan_key = validate_bank_key(&body.plan_key, "压测计划标识 plan_key", "plan_key")?;
    let name = validate_plan_name(&body.name)?;
    let target_env_slug = validate_target_env_slug(&body.target_env_slug)?;

    let datasets = body.datasets.unwrap_or_else(|| json!([]));
    let sla_rules = body.sla_rules.unwrap_or_else(|| json!([]));
    let push_report_to_server = body.push_report_to_server.unwrap_or(false);

    let profile_spec = parse_and_validate_profile(&body.profile)?;
    let datasets_spec = parse_and_validate_datasets(&datasets)?;
    let sla_rules_spec = parse_and_validate_sla_rules(&sla_rules)?;

    let mut tx = ctx.state.pool.begin().await?;

    let scenario_key: Option<String> = sqlx::query_scalar(
        "SELECT scenario_key FROM simmock_scenarios WHERE id = $1 AND project_id = $2 FOR SHARE",
    )
    .bind(body.scenario_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(scenario_key) = scenario_key else {
        return Err(ServerError::not_found(
            "关联的场景不存在或不属于当前项目",
            "Referenced scenario not found in this project",
        ));
    };

    let canonical_hash = compute_load_plan_hash(&LoadPlanSpec {
        id: plan_key.clone(),
        name: name.clone(),
        scenario_id: scenario_key,
        target_env_slug: target_env_slug.clone(),
        profile: profile_spec,
        datasets: datasets_spec,
        sla_rules: sla_rules_spec,
        push_report_to_server,
    })?;

    let insert_res = sqlx::query_as::<_, LoadPlanRecord>(
        r#"
        INSERT INTO simmock_load_plans (
            project_id, plan_key, name, scenario_id, target_env_slug,
            profile, datasets, sla_rules, push_report_to_server, canonical_hash
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        RETURNING
            id, project_id, plan_key, name, scenario_id, target_env_slug,
            profile, datasets, sla_rules, push_report_to_server,
            canonical_hash, created_at, updated_at
        "#,
    )
    .bind(project.id)
    .bind(&plan_key)
    .bind(&name)
    .bind(body.scenario_id)
    .bind(&target_env_slug)
    .bind(&body.profile)
    .bind(&datasets)
    .bind(&sla_rules)
    .bind(push_report_to_server)
    .bind(&canonical_hash)
    .fetch_one(&mut *tx)
    .await;

    let plan = match insert_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下 plan_key 已存在",
                    "A load plan with this `plan_key` already exists in this project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "关联的场景不存在或已被并发删除",
                    "Referenced scenario not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "load_plan.create", "load_plan")
            .with_project_id(Some(project.id))
            .with_target_id(plan.id.to_string())
            .with_detail(json!({
                "plan_key": plan.plan_key,
                "name": plan.name,
                "scenario_id": plan.scenario_id
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "load_plan": plan }),
    ))
}

/// `GET /api/projects/{project_ref}/load-plans/{plan_id}` — fetches a load plan (`Viewer+`).
pub async fn get_load_plan(
    ctx: &RequestContext,
    project_ref: &str,
    plan_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let plan_id = parse_uuid_param(plan_id_raw, "压测计划 ID", "load plan ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let plan = sqlx::query_as::<_, LoadPlanRecord>(
        r#"
        SELECT
            id, project_id, plan_key, name, scenario_id, target_env_slug,
            profile, datasets, sla_rules, push_report_to_server,
            canonical_hash, created_at, updated_at
        FROM simmock_load_plans
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(plan_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("压测计划不存在", "Load plan not found"))?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "load_plan": plan }),
    ))
}

/// `PATCH /api/projects/{project_ref}/load-plans/{plan_id}` — updates a load plan (`Member+`).
pub async fn patch_load_plan(
    ctx: &RequestContext,
    project_ref: &str,
    plan_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let plan_id = parse_uuid_param(plan_id_raw, "压测计划 ID", "load plan ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: PatchLoadPlanRequest = ctx.parse_json()?;
    let next_plan_key = match body.plan_key {
        Some(ref raw) => Some(validate_bank_key(raw, "压测计划标识 plan_key", "plan_key")?),
        None => None,
    };
    let next_name = match body.name {
        Some(ref raw) => Some(validate_plan_name(raw)?),
        None => None,
    };
    let next_env_slug = match body.target_env_slug {
        Some(ref raw) => Some(validate_target_env_slug(raw)?),
        None => None,
    };

    let mut tx = ctx.state.pool.begin().await?;

    // Unidirectional lock order: `simmock_scenarios` (FOR SHARE) -> `simmock_load_plans` (FOR UPDATE)
    // to prevent AB-BA deadlocks with `delete_scenario`.
    let prelocked_scenario_key = if let Some(target_scenario_id) = body.scenario_id {
        let key: Option<String> = sqlx::query_scalar(
            "SELECT scenario_key FROM simmock_scenarios WHERE id = $1 AND project_id = $2 FOR SHARE",
        )
        .bind(target_scenario_id)
        .bind(project.id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(key) = key else {
            return Err(ServerError::not_found(
                "关联的场景不存在或不属于当前项目",
                "Referenced scenario not found in this project",
            ));
        };
        Some(key)
    } else {
        None
    };

    let current = sqlx::query_as::<_, LoadPlanRecord>(
        r#"
        SELECT
            id, project_id, plan_key, name, scenario_id, target_env_slug,
            profile, datasets, sla_rules, push_report_to_server,
            canonical_hash, created_at, updated_at
        FROM simmock_load_plans
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(plan_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("压测计划不存在", "Load plan not found"))?;

    let plan_key = next_plan_key.unwrap_or(current.plan_key);
    let name = next_name.unwrap_or(current.name);
    let scenario_id = body.scenario_id.unwrap_or(current.scenario_id);
    let target_env_slug = next_env_slug.unwrap_or(current.target_env_slug);
    let profile = body.profile.unwrap_or(current.profile);
    let datasets = body.datasets.unwrap_or(current.datasets);
    let sla_rules = body.sla_rules.unwrap_or(current.sla_rules);
    let push_report_to_server = body
        .push_report_to_server
        .unwrap_or(current.push_report_to_server);

    let profile_spec = parse_and_validate_profile(&profile)?;
    let datasets_spec = parse_and_validate_datasets(&datasets)?;
    let sla_rules_spec = parse_and_validate_sla_rules(&sla_rules)?;

    let scenario_key = match prelocked_scenario_key {
        Some(key) => key,
        None => sqlx::query_scalar::<_, String>(
            "SELECT scenario_key FROM simmock_scenarios WHERE id = $1 AND project_id = $2",
        )
        .bind(scenario_id)
        .bind(project.id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            ServerError::not_found(
                "关联的场景不存在或不属于当前项目",
                "Referenced scenario not found in this project",
            )
        })?,
    };

    let canonical_hash = compute_load_plan_hash(&LoadPlanSpec {
        id: plan_key.clone(),
        name: name.clone(),
        scenario_id: scenario_key,
        target_env_slug: target_env_slug.clone(),
        profile: profile_spec,
        datasets: datasets_spec,
        sla_rules: sla_rules_spec,
        push_report_to_server,
    })?;

    let update_res = sqlx::query_as::<_, LoadPlanRecord>(
        r#"
        UPDATE simmock_load_plans
        SET
            plan_key = $1,
            name = $2,
            scenario_id = $3,
            target_env_slug = $4,
            profile = $5,
            datasets = $6,
            sla_rules = $7,
            push_report_to_server = $8,
            canonical_hash = $9,
            updated_at = NOW()
        WHERE id = $10 AND project_id = $11
        RETURNING
            id, project_id, plan_key, name, scenario_id, target_env_slug,
            profile, datasets, sla_rules, push_report_to_server,
            canonical_hash, created_at, updated_at
        "#,
    )
    .bind(&plan_key)
    .bind(&name)
    .bind(scenario_id)
    .bind(&target_env_slug)
    .bind(&profile)
    .bind(&datasets)
    .bind(&sla_rules)
    .bind(push_report_to_server)
    .bind(&canonical_hash)
    .bind(plan_id)
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下 plan_key 已存在",
                    "A load plan with this `plan_key` already exists in this project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "关联的场景不存在或已被并发删除",
                    "Referenced scenario not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "load_plan.update", "load_plan")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "plan_key": updated.plan_key,
                "name": updated.name,
                "scenario_id": updated.scenario_id
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "load_plan": updated }),
    ))
}

/// `DELETE /api/projects/{project_ref}/load-plans/{plan_id}` — deletes a load plan (`Member+`).
pub async fn delete_load_plan(
    ctx: &RequestContext,
    project_ref: &str,
    plan_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let plan_id = parse_uuid_param(plan_id_raw, "压测计划 ID", "load plan ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let deleted_key: Option<String> = sqlx::query_scalar(
        "DELETE FROM simmock_load_plans WHERE id = $1 AND project_id = $2 RETURNING plan_key",
    )
    .bind(plan_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(plan_key) = deleted_key else {
        return Err(ServerError::not_found("压测计划不存在", "Load plan not found"));
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "load_plan.delete", "load_plan")
            .with_project_id(Some(project.id))
            .with_target_id(plan_id.to_string())
            .with_detail(json!({
                "plan_key": plan_key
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
            "deleted_load_plan_id": plan_id
        }),
    ))
}
