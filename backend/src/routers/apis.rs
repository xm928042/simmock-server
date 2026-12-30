use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::examples::ExampleRecord;
use crate::routers::{
    deserialize_double_option, escape_like_pattern, extract_uuid_prefix_filter,
    is_foreign_key_violation, parse_uuid_param, push_uuid_filter, unique_violation_constraint,
    validate_max_chars, RequestContext,
};

const VALID_PROTOCOLS: &[&str] = &["http", "graphql", "sse", "websocket", "grpc"];
const VALID_MATCH_TYPES: &[&str] = &["exact", "template", "contains", "regex"];

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ApiRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub directory_id: Option<Uuid>,
    pub protocol: String,
    pub method: String,
    pub path: String,
    pub match_type: String,
    pub priority: i32,
    pub sort_order: i32,
    pub name: String,
    pub description: String,
    pub pre_steps: Value,
    pub post_steps: Value,
    pub grpc_spec: Option<Value>,
    pub assertions: Value,
    pub canonical_hash: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateApiRequest {
    #[serde(default)]
    directory_id: Option<Uuid>,
    #[serde(default)]
    protocol: Option<String>,
    method: String,
    path: String,
    #[serde(default)]
    match_type: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    sort_order: Option<i32>,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    pre_steps: Option<Value>,
    #[serde(default)]
    post_steps: Option<Value>,
    #[serde(default)]
    grpc_spec: Option<Value>,
    #[serde(default)]
    assertions: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct PatchApiRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    directory_id: Option<Option<Uuid>>,
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    match_type: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    sort_order: Option<i32>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    pre_steps: Option<Value>,
    #[serde(default)]
    post_steps: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    grpc_spec: Option<Option<Value>>,
    #[serde(default)]
    assertions: Option<Value>,
}

#[derive(Serialize)]
struct ApiCanonicalPayload<'a> {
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

pub fn validate_protocol(raw: &str) -> Result<String, ServerError> {
    let norm = raw.trim().to_ascii_lowercase();
    if VALID_PROTOCOLS.contains(&norm.as_str()) {
        Ok(norm)
    } else {
        Err(ServerError::validation_failed(
            "不支持的协议类型（仅支持 http、graphql、sse、websocket、grpc）",
            "Unsupported protocol (must be one of http, graphql, sse, websocket, grpc)",
        ))
    }
}

pub(crate) fn validate_match_type(raw: &str) -> Result<String, ServerError> {
    let norm = raw.trim().to_ascii_lowercase();
    if VALID_MATCH_TYPES.contains(&norm.as_str()) {
        Ok(norm)
    } else {
        Err(ServerError::validation_failed(
            "不支持的路径匹配模式（仅支持 exact、template、contains、regex）",
            "Unsupported match_type (must be one of exact, template, contains, regex)",
        ))
    }
}

pub(crate) fn validate_method(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim().to_ascii_uppercase();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "接口方法 method 不能为空",
            "API `method` must not be empty",
        ));
    }
    validate_max_chars(&trimmed, 16, "接口方法 method", "API `method`")?;
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ServerError::validation_failed(
            "接口方法 method 不能包含空白或控制字符",
            "API `method` must not contain whitespace or control characters",
        ));
    }
    Ok(trimmed)
}

/// Normalizes an API path by ensuring a leading `/` for non-gRPC `exact` and `template` routes.
#[must_use]
pub fn normalize_api_path(raw: &str, protocol: &str, match_type: &str) -> String {
    let trimmed = raw.trim();
    if protocol != "grpc"
        && matches!(match_type, "exact" | "template")
        && !trimmed.is_empty()
        && !trimmed.starts_with('/')
    {
        format!("/{trimmed}")
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn validate_api_path(raw: &str, protocol: &str, match_type: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "接口路径 path 不能为空",
            "API `path` must not be empty",
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ServerError::validation_failed(
            "接口路径包含非法控制字符",
            "API `path` contains invalid control characters",
        ));
    }
    let normalized = normalize_api_path(trimmed, protocol, match_type);
    validate_max_chars(&normalized, 512, "接口路径 path", "API `path`")?;
    Ok(normalized)
}

pub(crate) fn validate_api_name(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "接口名称不能为空",
            "API name must not be empty",
        ));
    }
    validate_max_chars(trimmed, 120, "接口名称", "API name")?;
    Ok(trimmed.to_string())
}

fn validate_json_array(val: &Value, field_zh: &str, field_en: &str) -> Result<(), ServerError> {
    if !val.is_array() {
        return Err(ServerError::validation_failed(
            format!("{field_zh} 必须为 JSON 数组"),
            format!("`{field_en}` must be a JSON array"),
        ));
    }
    Ok(())
}

fn validate_optional_json_object(
    val: Option<&Value>,
    field_zh: &str,
    field_en: &str,
) -> Result<(), ServerError> {
    if let Some(v) = val {
        if !v.is_null() && !v.is_object() {
            return Err(ServerError::validation_failed(
                format!("{field_zh} 必须为 JSON 对象或 null"),
                format!("`{field_en}` must be a JSON object or null"),
            ));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_api_hash(
    directory_id: Option<Uuid>,
    protocol: &str,
    method: &str,
    path: &str,
    match_type: &str,
    priority: i32,
    sort_order: i32,
    name: &str,
    description: &str,
    pre_steps: &Value,
    post_steps: &Value,
    grpc_spec: &Option<Value>,
    assertions: &Value,
) -> Result<String, ServerError> {
    let payload = ApiCanonicalPayload {
        directory_id,
        protocol,
        method,
        path,
        match_type,
        priority,
        sort_order,
        name,
        description,
        pre_steps,
        post_steps,
        grpc_spec,
        assertions,
    };
    simmock_protocol::canonical_sha256(&payload).map_err(|_| ServerError::internal_error())
}

pub(crate) fn api_audit_snapshot(rec: &ApiRecord) -> Value {
    json!({
        "id": rec.id,
        "project_id": rec.project_id,
        "directory_id": rec.directory_id,
        "protocol": rec.protocol,
        "method": rec.method,
        "path": rec.path,
        "match_type": rec.match_type,
        "priority": rec.priority,
        "sort_order": rec.sort_order,
        "name": rec.name,
        "description": rec.description,
        "pre_steps": rec.pre_steps,
        "post_steps": rec.post_steps,
        "grpc_spec": rec.grpc_spec,
        "assertions": rec.assertions
    })
}

/// `GET /api/projects/{project_ref}/apis` — paginated list with optional `protocol`, `directory_id`, `q` filters.
pub async fn list_apis(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let (page, page_size, offset) = ctx.pagination()?;

    let protocol_filter = match ctx.query_param("protocol") {
        Some(raw) if !raw.trim().is_empty() => Some(validate_protocol(&raw)?),
        _ => None,
    };
    let directory_filter = match ctx.query_param("directory_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "目录 ID", "directory_id")?)
        }
        _ => None,
    };
    let q_raw = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let q_id_filter = q_raw.as_deref().and_then(extract_uuid_prefix_filter);
    let q_filter = q_raw.map(|s| format!("%{}%", escape_like_pattern(&s)));

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_apis WHERE project_id = ");
    count_qb.push_bind(project.id);
    if let Some(ref proto) = protocol_filter {
        count_qb.push(" AND protocol = ");
        count_qb.push_bind(proto);
    }
    if let Some(dir_id) = directory_filter {
        count_qb.push(" AND directory_id = ");
        count_qb.push_bind(dir_id);
    }
    if let Some(ref pattern) = q_filter {
        count_qb.push(" AND (path ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\' OR name ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\'");
        if let Some(ref uf) = q_id_filter {
            count_qb.push(" OR");
            push_uuid_filter(&mut count_qb, "id", uf);
        }
        count_qb.push(")");
    }

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        FROM simmock_apis
        WHERE project_id = 
        "#,
    );
    list_qb.push_bind(project.id);
    if let Some(ref proto) = protocol_filter {
        list_qb.push(" AND protocol = ");
        list_qb.push_bind(proto);
    }
    if let Some(dir_id) = directory_filter {
        list_qb.push(" AND directory_id = ");
        list_qb.push_bind(dir_id);
    }
    if let Some(ref pattern) = q_filter {
        list_qb.push(" AND (path ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\' OR name ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\'");
        if let Some(ref uf) = q_id_filter {
            list_qb.push(" OR");
            push_uuid_filter(&mut list_qb, "id", uf);
        }
        list_qb.push(")");
    }
    list_qb.push(" ORDER BY sort_order ASC, priority DESC, created_at DESC, id ASC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let items = list_qb
        .build_query_as::<ApiRecord>()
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

/// `POST /api/projects/{project_ref}/apis` — creates a multi-protocol API endpoint (`Member+` or `smp_` write).
pub async fn create_api(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateApiRequest = ctx.parse_json()?;
    let protocol = match body.protocol.as_deref() {
        Some(raw) => validate_protocol(raw)?,
        None => "http".to_string(),
    };
    let method = validate_method(&body.method)?;
    let match_type = match body.match_type.as_deref() {
        Some(raw) => validate_match_type(raw)?,
        None => "exact".to_string(),
    };
    let path = validate_api_path(&body.path, &protocol, &match_type)?;
    let priority = body.priority.unwrap_or(0);
    let sort_order = body.sort_order.unwrap_or(0);
    let name = validate_api_name(&body.name)?;
    let description = body.description.unwrap_or_default();

    let pre_steps_raw = body.pre_steps.unwrap_or_else(|| json!([]));
    let pre_steps = crate::bank::normalize_step_list(&ctx.state.pool, project.id, &pre_steps_raw).await?;
    let post_steps_raw = body.post_steps.unwrap_or_else(|| json!([]));
    let post_steps = crate::bank::normalize_step_list(&ctx.state.pool, project.id, &post_steps_raw).await?;
    let assertions = body.assertions.unwrap_or_else(|| json!([]));
    validate_json_array(&assertions, "断言配置 assertions", "assertions")?;

    validate_optional_json_object(body.grpc_spec.as_ref(), "grpc_spec", "grpc_spec")?;
    let grpc_spec = body.grpc_spec.filter(|v| !v.is_null());

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    if let Some(dir_id) = body.directory_id {
        let dir_exists: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2 FOR SHARE",
        )
        .bind(dir_id)
        .bind(project.id)
        .fetch_optional(&mut *tx)
        .await?;
        if dir_exists.is_none() {
            return Err(ServerError::not_found(
                "指定目录不存在或不属于当前项目",
                "Directory not found in this project",
            ));
        }
    }

    let canonical_hash = compute_api_hash(
        body.directory_id,
        &protocol,
        &method,
        &path,
        &match_type,
        priority,
        sort_order,
        &name,
        &description,
        &pre_steps,
        &post_steps,
        &grpc_spec,
        &assertions,
    )?;

    let insert_res = sqlx::query_as::<_, ApiRecord>(
        r#"
        INSERT INTO simmock_apis (
            project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
        RETURNING
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        "#,
    )
    .bind(project.id)
    .bind(body.directory_id)
    .bind(&protocol)
    .bind(&method)
    .bind(&path)
    .bind(&match_type)
    .bind(priority)
    .bind(sort_order)
    .bind(&name)
    .bind(&description)
    .bind(&pre_steps)
    .bind(&post_steps)
    .bind(&grpc_spec)
    .bind(&assertions)
    .bind(&canonical_hash)
    .fetch_one(&mut *tx)
    .await;

    let api = match insert_res {
        Ok(record) => record,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下相同协议、方法与路径的接口已存在",
                    "An API with the same protocol, method, and path already exists in this project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "指定目录不存在或已被并发删除",
                    "Directory not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "api.create", "api")
            .with_project_id(Some(project.id))
            .with_target_id(api.id.to_string())
            .with_detail(json!({
                "protocol": api.protocol,
                "method": api.method,
                "path": api.path,
                "name": api.name
            }))
            .with_snapshot_after(Some(api_audit_snapshot(&api)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(StatusCode::CREATED, &json!({ "api": api })))
}

/// `GET /api/projects/{project_ref}/apis/{api_id}` — fetches an API endpoint and its ordered examples.
pub async fn get_api(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let api = sqlx::query_as::<_, ApiRecord>(
        r#"
        SELECT
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        FROM simmock_apis
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(api_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("接口不存在", "API not found"))?;

    let examples = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE api_id = $1
        ORDER BY sort_order ASC, created_at ASC
        "#,
    )
    .bind(api.id)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "api": api,
            "examples": examples
        }),
    ))
}

/// `PATCH /api/projects/{project_ref}/apis/{api_id}` — updates an API endpoint and recomputes `canonical_hash`.
pub async fn patch_api(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: PatchApiRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    // Acquire directory share lock BEFORE locking `simmock_apis` FOR UPDATE so lock order
    // matches `delete_directory` (`simmock_directories` -> ON DELETE SET NULL `simmock_apis`).
    let locked_directory_id = match body.directory_id {
        Some(Some(did)) => {
            let dir_exists: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2 FOR SHARE",
            )
            .bind(did)
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
            if dir_exists.is_none() {
                return Err(ServerError::not_found(
                    "指定目录不存在或不属于当前项目",
                    "Directory not found in this project",
                ));
            }
            Some(Some(did))
        }
        other => other,
    };

    let current = sqlx::query_as::<_, ApiRecord>(
        r#"
        SELECT
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        FROM simmock_apis
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(api_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("接口不存在", "API not found"))?;

    let before_snapshot = api_audit_snapshot(&current);

    let next_directory_id = match locked_directory_id {
        Some(Some(did)) => Some(did),
        Some(None) => None,
        None => current.directory_id,
    };

    let next_protocol = match body.protocol.as_deref() {
        Some(raw) => validate_protocol(raw)?,
        None => current.protocol.clone(),
    };
    let next_method = match body.method.as_deref() {
        Some(raw) => validate_method(raw)?,
        None => current.method.clone(),
    };
    let next_match_type = match body.match_type.as_deref() {
        Some(raw) => validate_match_type(raw)?,
        None => current.match_type.clone(),
    };
    let next_path = match body.path.as_deref() {
        Some(raw) => validate_api_path(raw, &next_protocol, &next_match_type)?,
        None => validate_api_path(&current.path, &next_protocol, &next_match_type)?,
    };
    let next_priority = body.priority.unwrap_or(current.priority);
    let next_sort_order = body.sort_order.unwrap_or(current.sort_order);
    let next_name = match body.name.as_deref() {
        Some(raw) => validate_api_name(raw)?,
        None => current.name.clone(),
    };
    let next_description = body.description.unwrap_or(current.description);

    let next_pre_steps = match body.pre_steps {
        Some(v) => crate::bank::normalize_step_list(&ctx.state.pool, project.id, &v).await?,
        None => current.pre_steps,
    };
    let next_post_steps = match body.post_steps {
        Some(v) => crate::bank::normalize_step_list(&ctx.state.pool, project.id, &v).await?,
        None => current.post_steps,
    };
    let next_assertions = match body.assertions {
        Some(v) => {
            validate_json_array(&v, "断言配置 assertions", "assertions")?;
            v
        }
        None => current.assertions,
    };
    let next_grpc_spec = match body.grpc_spec {
        Some(Some(v)) => {
            validate_optional_json_object(Some(&v), "grpc_spec", "grpc_spec")?;
            if v.is_null() {
                None
            } else {
                Some(v)
            }
        }
        Some(None) => None,
        None => current.grpc_spec,
    };

    let next_hash = compute_api_hash(
        next_directory_id,
        &next_protocol,
        &next_method,
        &next_path,
        &next_match_type,
        next_priority,
        next_sort_order,
        &next_name,
        &next_description,
        &next_pre_steps,
        &next_post_steps,
        &next_grpc_spec,
        &next_assertions,
    )?;

    let update_res = sqlx::query_as::<_, ApiRecord>(
        r#"
        UPDATE simmock_apis
        SET directory_id = $1,
            protocol = $2,
            method = $3,
            path = $4,
            match_type = $5,
            priority = $6,
            sort_order = $7,
            name = $8,
            description = $9,
            pre_steps = $10,
            post_steps = $11,
            grpc_spec = $12,
            assertions = $13,
            canonical_hash = $14,
            updated_at = NOW()
        WHERE id = $15 AND project_id = $16
        RETURNING
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        "#,
    )
    .bind(next_directory_id)
    .bind(&next_protocol)
    .bind(&next_method)
    .bind(&next_path)
    .bind(&next_match_type)
    .bind(next_priority)
    .bind(next_sort_order)
    .bind(&next_name)
    .bind(&next_description)
    .bind(&next_pre_steps)
    .bind(&next_post_steps)
    .bind(&next_grpc_spec)
    .bind(&next_assertions)
    .bind(&next_hash)
    .bind(api_id)
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(record) => record,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下相同协议、方法与路径的接口已存在",
                    "An API with the same protocol, method, and path already exists in this project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "指定目录不存在或已被并发删除",
                    "Directory not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "api.update", "api")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "protocol": updated.protocol,
                "method": updated.method,
                "path": updated.path,
                "name": updated.name
            }))
            .with_snapshots(Some(before_snapshot), Some(api_audit_snapshot(&updated)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(StatusCode::OK, &json!({ "api": updated })))
}

/// `DELETE /api/projects/{project_ref}/apis/{api_id}` — deletes an API endpoint.
pub async fn delete_api(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;

    let before_api = sqlx::query_as::<_, ApiRecord>(
        r#"
        SELECT
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        FROM simmock_apis
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(api_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("接口不存在", "API not found"))?;

    let before_examples = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE api_id = $1
        ORDER BY sort_order ASC, created_at ASC
        "#,
    )
    .bind(api_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut before_snapshot = api_audit_snapshot(&before_api);
    if !before_examples.is_empty() {
        if let Value::Object(ref mut map) = before_snapshot {
            map.insert(
                "examples".to_string(),
                Value::Array(
                    before_examples
                        .iter()
                        .map(crate::routers::examples::example_audit_snapshot)
                        .collect(),
                ),
            );
        }
    }

    let comment_image_oids =
        crate::storage::collect_comment_image_objects_for_apis(&mut tx, &[api_id]).await?;

    sqlx::query("DELETE FROM simmock_apis WHERE id = $1 AND project_id = $2")
        .bind(api_id)
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    let pending_storage_cleanups =
        crate::storage::reclaim_storage_objects_in_tx(&mut tx, &comment_image_oids).await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "api.delete", "api")
            .with_project_id(Some(project.id))
            .with_target_id(before_api.id.to_string())
            .with_detail(json!({
                "protocol": before_api.protocol,
                "method": before_api.method,
                "path": before_api.path,
                "name": before_api.name
            }))
            .with_snapshot_before(Some(before_snapshot))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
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
        &json!({ "deleted": true, "id": before_api.id }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_validate_exact_and_template_paths() {
        assert_eq!(
            validate_api_path("a", "http", "exact").unwrap(),
            "/a"
        );
        assert_eq!(
            validate_api_path("/a", "http", "exact").unwrap(),
            "/a"
        );
        assert_eq!(
            validate_api_path("/", "http", "exact").unwrap(),
            "/"
        );
        assert_eq!(
            validate_api_path("  foo/bar  ", "http", "exact").unwrap(),
            "/foo/bar"
        );
        assert_eq!(
            validate_api_path("users/{id}", "http", "template").unwrap(),
            "/users/{id}"
        );
        assert_eq!(
            validate_api_path("/users/{id}", "http", "template").unwrap(),
            "/users/{id}"
        );
    }

    #[test]
    fn preserve_contains_regex_and_grpc_paths() {
        assert_eq!(
            validate_api_path("users", "http", "contains").unwrap(),
            "users"
        );
        assert_eq!(
            validate_api_path("^/orders/[0-9]+$", "http", "regex").unwrap(),
            "^/orders/[0-9]+$"
        );
        assert_eq!(
            validate_api_path("pkg.Svc/Method", "grpc", "exact").unwrap(),
            "pkg.Svc/Method"
        );
    }

    #[test]
    fn reject_invalid_api_paths() {
        assert!(validate_api_path("   ", "http", "exact").is_err());
        assert!(validate_api_path("/a\nb", "http", "exact").is_err());
        let too_long = "a".repeat(512);
        assert!(validate_api_path(&too_long, "http", "exact").is_err());
    }
}
