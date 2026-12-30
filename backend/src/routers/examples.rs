use std::collections::BTreeMap;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::header::{CONTENT_TYPE, ETAG, IF_MATCH};
use http::{HeaderMap, HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_matcher::{match_stub_detailed, MatchMode, MatchRequest, StubCandidate};
use sqlx::{Executor, FromRow, Postgres};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    deserialize_double_option, is_foreign_key_violation, parse_uuid_param,
    unique_violation_constraint, validate_max_chars, RequestContext,
};

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ExampleRecord {
    pub id: Uuid,
    pub api_id: Uuid,
    pub name: String,
    pub match_headers: Value,
    pub match_query: Value,
    pub match_body: Value,
    pub match_mode: String,
    pub match_path_params: Value,
    pub pre_steps: Value,
    pub status_code: i32,
    pub response_headers: Value,
    pub response_body: String,
    pub response_format: String,
    pub asset_refs: Value,
    pub response_delay: i32,
    pub delay_strategy: String,
    pub delay_min: Option<i32>,
    pub delay_max: Option<i32>,
    pub asset_delivery: Option<String>,
    pub is_recorded: bool,
    pub is_default: bool,
    pub sort_order: i32,
    pub sse_events: Option<Value>,
    pub ws_rules: Option<Value>,
    pub latest_version_no: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ExampleVersionRecord {
    pub id: Uuid,
    pub example_id: Uuid,
    pub version_no: i32,
    pub snapshot: Value,
    pub source: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ExampleSnapshot {
    pub(crate) name: String,
    #[serde(default = "default_json_object")]
    pub(crate) match_headers: Value,
    #[serde(default = "default_json_object")]
    pub(crate) match_query: Value,
    #[serde(default = "default_json_object")]
    pub(crate) match_body: Value,
    #[serde(default = "default_match_mode")]
    pub(crate) match_mode: String,
    #[serde(default = "default_json_object")]
    pub(crate) match_path_params: Value,
    #[serde(default = "default_json_array")]
    pub(crate) pre_steps: Value,
    #[serde(default = "default_status_code")]
    pub(crate) status_code: i32,
    #[serde(default = "default_json_object")]
    pub(crate) response_headers: Value,
    #[serde(default)]
    pub(crate) response_body: String,
    #[serde(default = "default_response_format")]
    pub(crate) response_format: String,
    #[serde(default = "default_json_array")]
    pub(crate) asset_refs: Value,
    #[serde(default)]
    pub(crate) response_delay: i32,
    #[serde(default = "default_delay_strategy")]
    pub(crate) delay_strategy: String,
    #[serde(default)]
    pub(crate) delay_min: Option<i32>,
    #[serde(default)]
    pub(crate) delay_max: Option<i32>,
    #[serde(default)]
    pub(crate) asset_delivery: Option<String>,
    #[serde(default)]
    pub(crate) is_recorded: bool,
    #[serde(default)]
    pub(crate) is_default: bool,
    #[serde(default)]
    pub(crate) sort_order: i32,
    #[serde(default)]
    pub(crate) sse_events: Option<Value>,
    #[serde(default)]
    pub(crate) ws_rules: Option<Value>,
}

fn default_json_object() -> Value {
    json!({})
}

fn default_json_array() -> Value {
    json!([])
}

fn default_match_mode() -> String {
    "all".to_string()
}

fn default_status_code() -> i32 {
    200
}

fn default_response_format() -> String {
    "json".to_string()
}

fn default_delay_strategy() -> String {
    "none".to_string()
}

impl From<&ExampleRecord> for ExampleSnapshot {
    fn from(rec: &ExampleRecord) -> Self {
        Self {
            name: rec.name.clone(),
            match_headers: rec.match_headers.clone(),
            match_query: rec.match_query.clone(),
            match_body: rec.match_body.clone(),
            match_mode: rec.match_mode.clone(),
            match_path_params: rec.match_path_params.clone(),
            pre_steps: rec.pre_steps.clone(),
            status_code: rec.status_code,
            response_headers: rec.response_headers.clone(),
            response_body: rec.response_body.clone(),
            response_format: rec.response_format.clone(),
            asset_refs: rec.asset_refs.clone(),
            response_delay: rec.response_delay,
            delay_strategy: rec.delay_strategy.clone(),
            delay_min: rec.delay_min,
            delay_max: rec.delay_max,
            asset_delivery: rec.asset_delivery.clone(),
            is_recorded: rec.is_recorded,
            is_default: rec.is_default,
            sort_order: rec.sort_order,
            sse_events: rec.sse_events.clone(),
            ws_rules: rec.ws_rules.clone(),
        }
    }
}

pub(crate) fn example_audit_snapshot(rec: &ExampleRecord) -> Value {
    let mut val = serde_json::to_value(ExampleSnapshot::from(rec)).unwrap_or_else(|_| json!({}));
    if let Value::Object(ref mut map) = val {
        map.insert("id".to_string(), json!(rec.id));
        map.insert("api_id".to_string(), json!(rec.api_id));
    }
    val
}

#[derive(Debug, Deserialize)]
struct CreateExampleRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    match_headers: Option<Value>,
    #[serde(default)]
    match_query: Option<Value>,
    #[serde(default)]
    match_body: Option<Value>,
    #[serde(default)]
    match_mode: Option<String>,
    #[serde(default)]
    match_path_params: Option<Value>,
    #[serde(default)]
    pre_steps: Option<Value>,
    #[serde(default)]
    status_code: Option<i32>,
    #[serde(default)]
    response_headers: Option<Value>,
    #[serde(default)]
    response_body: Option<String>,
    #[serde(default)]
    response_format: Option<String>,
    #[serde(default)]
    asset_refs: Option<Value>,
    #[serde(default)]
    response_delay: Option<i32>,
    #[serde(default)]
    delay_strategy: Option<String>,
    #[serde(default)]
    delay_min: Option<i32>,
    #[serde(default)]
    delay_max: Option<i32>,
    #[serde(default)]
    asset_delivery: Option<String>,
    #[serde(default)]
    is_recorded: Option<bool>,
    #[serde(default)]
    is_default: Option<bool>,
    #[serde(default)]
    sort_order: Option<i32>,
    #[serde(default)]
    sse_events: Option<Value>,
    #[serde(default)]
    ws_rules: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct PatchExampleRequest {
    #[serde(default)]
    expected_version_no: Option<i32>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    match_headers: Option<Value>,
    #[serde(default)]
    match_query: Option<Value>,
    #[serde(default)]
    match_body: Option<Value>,
    #[serde(default)]
    match_mode: Option<String>,
    #[serde(default)]
    match_path_params: Option<Value>,
    #[serde(default)]
    pre_steps: Option<Value>,
    #[serde(default)]
    status_code: Option<i32>,
    #[serde(default)]
    response_headers: Option<Value>,
    #[serde(default)]
    response_body: Option<String>,
    #[serde(default)]
    response_format: Option<String>,
    #[serde(default)]
    asset_refs: Option<Value>,
    #[serde(default)]
    response_delay: Option<i32>,
    #[serde(default)]
    delay_strategy: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    delay_min: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    delay_max: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    asset_delivery: Option<Option<String>>,
    #[serde(default)]
    is_recorded: Option<bool>,
    #[serde(default)]
    is_default: Option<bool>,
    #[serde(default)]
    sort_order: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    sse_events: Option<Option<Value>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    ws_rules: Option<Option<Value>>,
}

#[derive(Debug, Deserialize)]
struct RollbackExampleRequest {
    #[serde(default)]
    expected_version_no: Option<i32>,
}

/// Ensures `api_id` belongs to `project_id`, returning `404` otherwise.
pub async fn ensure_api_in_project<'e, E>(
    executor: E,
    project_id: Uuid,
    api_id: Uuid,
) -> Result<(), ServerError>
where
    E: Executor<'e, Database = Postgres>,
{
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2")
            .bind(api_id)
            .bind(project_id)
            .fetch_optional(executor)
            .await?;
    if found.is_none() {
        return Err(ServerError::not_found("接口不存在", "API not found"));
    }
    Ok(())
}

/// Locks the parent API row (`simmock_apis` -> `simmock_api_examples` lock order)
/// to serialize `is_default` transitions and prevent concurrent parent deletion TOCTOU.
pub(crate) async fn lock_api_in_project<'e, E>(
    executor: E,
    project_id: Uuid,
    api_id: Uuid,
) -> Result<(), ServerError>
where
    E: Executor<'e, Database = Postgres>,
{
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2 FOR UPDATE",
    )
    .bind(api_id)
    .bind(project_id)
    .fetch_optional(executor)
    .await?;
    if found.is_none() {
        return Err(ServerError::not_found("接口不存在", "API not found"));
    }
    Ok(())
}

pub(crate) fn next_version_number(current: i32) -> Result<i32, ServerError> {
    current.checked_add(1).ok_or_else(|| {
        ServerError::conflict(
            "示例版本号已达上限，无法继续递增",
            "Example version number reached maximum supported limit",
        )
    })
}

fn attach_etag(resp: &mut Response<Full<Bytes>>, version_no: i32) {
    if let Ok(val) = HeaderValue::from_str(&format!("\"{version_no}\"")) {
        resp.headers_mut().insert(ETAG, val);
    }
}

fn parse_if_match_header(headers: &HeaderMap) -> Result<Option<i32>, ServerError> {
    let mut values = headers.get_all(IF_MATCH).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ServerError::bad_request(
            "请求包含重复的 If-Match 请求头",
            "Multiple If-Match headers are not supported",
        ));
    }
    let raw = first.to_str().map_err(|_| {
        ServerError::bad_request(
            "If-Match 请求头包含无效字符",
            "If-Match header contains invalid characters",
        )
    })?;
    let trimmed = raw.trim();
    let without_weak = trimmed
        .strip_prefix("W/")
        .or_else(|| trimmed.strip_prefix("w/"))
        .unwrap_or(trimmed)
        .trim();

    let inner = if without_weak.starts_with('"') || without_weak.ends_with('"') {
        if without_weak.len() >= 2
            && without_weak.starts_with('"')
            && without_weak.ends_with('"')
        {
            &without_weak[1..without_weak.len() - 1]
        } else {
            return Err(ServerError::bad_request(
                "If-Match 版本号格式无效（必须为整数 ETag）",
                "Malformed If-Match header (must be an integer ETag)",
            ));
        }
    } else {
        without_weak
    };

    let version: i32 = inner.trim().parse().map_err(|_| {
        ServerError::bad_request(
            "If-Match 版本号格式无效（必须为非负整数）",
            "Malformed If-Match header (must be a non-negative integer)",
        )
    })?;
    if version < 0 {
        return Err(ServerError::bad_request(
            "If-Match 版本号不能为负数",
            "If-Match version must be non-negative",
        ));
    }
    Ok(Some(version))
}

fn check_optimistic_lock(
    if_match_version: Option<i32>,
    body_expected_version: Option<i32>,
    current_version: i32,
) -> Result<(), ServerError> {
    if let Some(expected) = if_match_version {
        if expected != current_version {
            return Err(ServerError::new(
                StatusCode::CONFLICT,
                "server.version_conflict",
                format!("示例版本冲突：期望版本 {expected}，当前最新版本为 {current_version}"),
                format!(
                    "Example version conflict: expected version {expected}, current version is {current_version}"
                ),
            ));
        }
    }
    if let Some(expected) = body_expected_version {
        if expected != current_version {
            return Err(ServerError::new(
                StatusCode::CONFLICT,
                "server.version_conflict",
                format!("示例版本冲突：期望版本 {expected}，当前最新版本为 {current_version}"),
                format!(
                    "Example version conflict: expected version {expected}, current version is {current_version}"
                ),
            ));
        }
    }
    Ok(())
}

fn validate_example_name(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "示例名称不能为空",
            "Example name must not be empty",
        ));
    }
    validate_max_chars(trimmed, 120, "示例名称", "Example name")?;
    Ok(trimmed.to_string())
}

fn validate_json_object(val: &Value, field_zh: &str, field_en: &str) -> Result<(), ServerError> {
    if !val.is_object() {
        return Err(ServerError::validation_failed(
            format!("{field_zh} 必须为 JSON 对象"),
            format!("`{field_en}` must be a JSON object"),
        ));
    }
    Ok(())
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

fn validate_match_mode(raw: &str) -> Result<String, ServerError> {
    let norm = raw.trim().to_ascii_lowercase();
    if matches!(norm.as_str(), "all" | "any") {
        Ok(norm)
    } else {
        Err(ServerError::validation_failed(
            "match_mode 仅支持 all 或 any",
            "`match_mode` must be `all` or `any`",
        ))
    }
}

fn validate_status_code(code: i32) -> Result<i32, ServerError> {
    if !(100..=599).contains(&code) {
        return Err(ServerError::validation_failed(
            "HTTP 状态码 status_code 必须在 100 到 599 之间",
            "`status_code` must be between 100 and 599",
        ));
    }
    Ok(code)
}

fn validate_delays(
    response_delay: i32,
    delay_min: Option<i32>,
    delay_max: Option<i32>,
) -> Result<(), ServerError> {
    if response_delay < 0 {
        return Err(ServerError::validation_failed(
            "response_delay 不能为负数",
            "`response_delay` must be non-negative",
        ));
    }
    if let Some(min_v) = delay_min {
        if min_v < 0 {
            return Err(ServerError::validation_failed(
                "delay_min 不能为负数",
                "`delay_min` must be non-negative",
            ));
        }
    }
    if let Some(max_v) = delay_max {
        if max_v < 0 {
            return Err(ServerError::validation_failed(
                "delay_max 不能为负数",
                "`delay_max` must be non-negative",
            ));
        }
    }
    if let (Some(min_v), Some(max_v)) = (delay_min, delay_max) {
        if min_v > max_v {
            return Err(ServerError::validation_failed(
                "delay_min 不能大于 delay_max",
                "`delay_min` must be less than or equal to `delay_max`",
            ));
        }
    }
    Ok(())
}

fn validate_asset_delivery(raw: Option<&str>) -> Result<Option<String>, ServerError> {
    match raw {
        None => Ok(None),
        Some(val) => {
            let norm = val.trim().to_ascii_lowercase();
            if matches!(norm.as_str(), "inline" | "attachment") {
                Ok(Some(norm))
            } else {
                Err(ServerError::validation_failed(
                    "asset_delivery 仅支持 inline、attachment 或 null",
                    "`asset_delivery` must be `inline`, `attachment`, or null",
                ))
            }
        }
    }
}

fn validate_sse_and_ws(
    sse_events: Option<&Value>,
    ws_rules: Option<&Value>,
) -> Result<(), ServerError> {
    if let Some(v) = sse_events {
        if !v.is_null() && !v.is_array() {
            return Err(ServerError::validation_failed(
                "sse_events 必须为 JSON 数组或 null",
                "`sse_events` must be a JSON array or null",
            ));
        }
    }
    if let Some(v) = ws_rules {
        if !v.is_null() && !v.is_object() {
            return Err(ServerError::validation_failed(
                "ws_rules 必须为 JSON 对象或 null",
                "`ws_rules` must be a JSON object or null",
            ));
        }
    }
    Ok(())
}

pub(crate) async fn trim_example_versions(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    example_id: Uuid,
) -> Result<(), ServerError> {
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
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// `GET /api/projects/{project_ref}/apis/{api_id}/examples` — lists examples ordered by `sort_order, created_at`.
pub async fn list_examples(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    ensure_api_in_project(&ctx.state.pool, project.id, api_id).await?;

    let items = sqlx::query_as::<_, ExampleRecord>(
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
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/projects/{project_ref}/apis/{api_id}/examples` — creates an example with version 1 snapshot and `ETag: "1"`.
pub async fn create_example(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateExampleRequest = ctx.parse_json()?;
    let name = validate_example_name(body.name.as_deref().unwrap_or("默认响应"))?;

    let match_headers = body.match_headers.unwrap_or_else(default_json_object);
    validate_json_object(&match_headers, "match_headers", "match_headers")?;
    let match_query = body.match_query.unwrap_or_else(default_json_object);
    validate_json_object(&match_query, "match_query", "match_query")?;
    let match_body = body.match_body.unwrap_or_else(default_json_object);
    validate_json_object(&match_body, "match_body", "match_body")?;
    let match_path_params = body.match_path_params.unwrap_or_else(default_json_object);
    validate_json_object(&match_path_params, "match_path_params", "match_path_params")?;
    let response_headers = body.response_headers.unwrap_or_else(default_json_object);
    validate_json_object(&response_headers, "response_headers", "response_headers")?;

    let pre_steps_raw = body.pre_steps.unwrap_or_else(default_json_array);
    let pre_steps = crate::bank::normalize_step_list(&ctx.state.pool, project.id, &pre_steps_raw).await?;
    let asset_refs = body.asset_refs.unwrap_or_else(default_json_array);
    validate_json_array(&asset_refs, "asset_refs", "asset_refs")?;

    let match_mode = validate_match_mode(body.match_mode.as_deref().unwrap_or("all"))?;
    let status_code = validate_status_code(body.status_code.unwrap_or(200))?;
    let response_body = body.response_body.unwrap_or_default();
    let response_format = body
        .response_format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("json")
        .to_string();
    validate_max_chars(&response_format, 16, "响应格式 response_format", "response_format")?;

    let response_delay = body.response_delay.unwrap_or(0);
    let delay_strategy = body
        .delay_strategy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("none")
        .to_string();
    validate_max_chars(&delay_strategy, 20, "延迟策略 delay_strategy", "delay_strategy")?;
    validate_delays(response_delay, body.delay_min, body.delay_max)?;

    let asset_delivery = validate_asset_delivery(body.asset_delivery.as_deref())?;
    let is_recorded = body.is_recorded.unwrap_or(false);
    let is_default = body.is_default.unwrap_or(false);
    let sort_order = body.sort_order.unwrap_or(0);

    validate_sse_and_ws(body.sse_events.as_ref(), body.ws_rules.as_ref())?;
    let sse_events = body.sse_events.filter(|v| !v.is_null());
    let ws_rules = body.ws_rules.filter(|v| !v.is_null());

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    lock_api_in_project(&mut *tx, project.id, api_id).await?;

    if is_default {
        sqlx::query(
            "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW() WHERE api_id = $1 AND is_default = TRUE",
        )
        .bind(api_id)
        .execute(&mut *tx)
        .await?;
    }

    let insert_res = sqlx::query_as::<_, ExampleRecord>(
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
            $12, $13, $14, $15, $16,
            $17, $18, $19, $20, $21,
            $22, $23, 1
        )
        RETURNING
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        "#,
    )
    .bind(api_id)
    .bind(&name)
    .bind(&match_headers)
    .bind(&match_query)
    .bind(&match_body)
    .bind(&match_mode)
    .bind(&match_path_params)
    .bind(&pre_steps)
    .bind(status_code)
    .bind(&response_headers)
    .bind(&response_body)
    .bind(&response_format)
    .bind(&asset_refs)
    .bind(response_delay)
    .bind(&delay_strategy)
    .bind(body.delay_min)
    .bind(body.delay_max)
    .bind(&asset_delivery)
    .bind(is_recorded)
    .bind(is_default)
    .bind(sort_order)
    .bind(&sse_events)
    .bind(&ws_rules)
    .fetch_one(&mut *tx)
    .await;

    let example = match insert_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).as_deref()
                == Some("uq_simmock_api_examples_api_name")
            {
                return Err(ServerError::conflict(
                    "同一接口下已存在相同名称的示例",
                    "An example with this name already exists on this API",
                ));
            }
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "示例数据冲突，请重试",
                    "Example data conflict, please retry",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found("接口不存在", "API not found"));
            }
            return Err(ServerError::from(err));
        }
    };

    let snapshot = serde_json::to_value(ExampleSnapshot::from(&example))
        .map_err(|_| ServerError::internal_error())?;

    sqlx::query(
        r#"
        INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
        VALUES ($1, 1, $2, 'manual', $3)
        "#,
    )
    .bind(example.id)
    .bind(&snapshot)
    .bind(principal.as_user().map(|u| u.user_id))
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "example.create", "example")
            .with_project_id(Some(project.id))
            .with_target_id(example.id.to_string())
            .with_detail(json!({
                "api_id": api_id,
                "name": example.name,
                "version_no": example.latest_version_no
            }))
            .with_snapshot_after(Some(example_audit_snapshot(&example)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let mut resp = json_response(StatusCode::CREATED, &json!({ "example": example }));
    attach_etag(&mut resp, example.latest_version_no);
    Ok(resp)
}

/// `GET /api/projects/{project_ref}/apis/{api_id}/examples/{example_id}` — returns example with `ETag`.
pub async fn get_example(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
    example_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let example_id = parse_uuid_param(example_id_raw, "示例 ID", "example ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    ensure_api_in_project(&ctx.state.pool, project.id, api_id).await?;

    let example = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE id = $1 AND api_id = $2
        "#,
    )
    .bind(example_id)
    .bind(api_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("示例不存在", "Example not found"))?;

    let mut resp = json_response(StatusCode::OK, &json!({ "example": example }));
    attach_etag(&mut resp, example.latest_version_no);
    Ok(resp)
}

/// `PATCH /api/projects/{project_ref}/apis/{api_id}/examples/{example_id}` — optimistic-locked update + version snapshot + 50-version rolling trim.
pub async fn patch_example(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
    example_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let example_id = parse_uuid_param(example_id_raw, "示例 ID", "example ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let if_match_version = parse_if_match_header(&ctx.headers)?;
    let body: PatchExampleRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    lock_api_in_project(&mut *tx, project.id, api_id).await?;

    let current = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE id = $1 AND api_id = $2
        FOR UPDATE
        "#,
    )
    .bind(example_id)
    .bind(api_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("示例不存在", "Example not found"))?;

    check_optimistic_lock(
        if_match_version,
        body.expected_version_no,
        current.latest_version_no,
    )?;

    let before_snapshot = example_audit_snapshot(&current);

    let next_name = match body.name.as_deref() {
        Some(raw) => validate_example_name(raw)?,
        None => current.name.clone(),
    };
    let next_match_headers = match body.match_headers {
        Some(v) => {
            validate_json_object(&v, "match_headers", "match_headers")?;
            v
        }
        None => current.match_headers.clone(),
    };
    let next_match_query = match body.match_query {
        Some(v) => {
            validate_json_object(&v, "match_query", "match_query")?;
            v
        }
        None => current.match_query.clone(),
    };
    let next_match_body = match body.match_body {
        Some(v) => {
            validate_json_object(&v, "match_body", "match_body")?;
            v
        }
        None => current.match_body.clone(),
    };
    let next_match_mode = match body.match_mode.as_deref() {
        Some(raw) => validate_match_mode(raw)?,
        None => current.match_mode.clone(),
    };
    let next_match_path_params = match body.match_path_params {
        Some(v) => {
            validate_json_object(&v, "match_path_params", "match_path_params")?;
            v
        }
        None => current.match_path_params.clone(),
    };
    let next_pre_steps = match body.pre_steps {
        Some(v) => crate::bank::normalize_step_list(&ctx.state.pool, project.id, &v).await?,
        None => current.pre_steps.clone(),
    };
    let next_status_code = match body.status_code {
        Some(c) => validate_status_code(c)?,
        None => current.status_code,
    };
    let next_response_headers = match body.response_headers {
        Some(v) => {
            validate_json_object(&v, "response_headers", "response_headers")?;
            v
        }
        None => current.response_headers.clone(),
    };
    let next_response_body = body.response_body.unwrap_or_else(|| current.response_body.clone());
    let next_response_format = match body.response_format {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "response_format 不能为空",
                    "`response_format` must not be empty",
                ));
            }
            validate_max_chars(&trimmed, 16, "响应格式 response_format", "response_format")?;
            trimmed
        }
        None => current.response_format.clone(),
    };
    let next_asset_refs = match body.asset_refs {
        Some(v) => {
            validate_json_array(&v, "asset_refs", "asset_refs")?;
            v
        }
        None => current.asset_refs.clone(),
    };
    let next_response_delay = body.response_delay.unwrap_or(current.response_delay);
    let next_delay_strategy = match body.delay_strategy {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "delay_strategy 不能为空",
                    "`delay_strategy` must not be empty",
                ));
            }
            validate_max_chars(&trimmed, 20, "延迟策略 delay_strategy", "delay_strategy")?;
            trimmed
        }
        None => current.delay_strategy.clone(),
    };
    let next_delay_min = match body.delay_min {
        Some(v) => v,
        None => current.delay_min,
    };
    let next_delay_max = match body.delay_max {
        Some(v) => v,
        None => current.delay_max,
    };
    validate_delays(next_response_delay, next_delay_min, next_delay_max)?;

    let next_asset_delivery = match body.asset_delivery {
        Some(opt) => validate_asset_delivery(opt.as_deref())?,
        None => current.asset_delivery.clone(),
    };
    let next_is_recorded = body.is_recorded.unwrap_or(current.is_recorded);
    let next_is_default = body.is_default.unwrap_or(current.is_default);
    let next_sort_order = body.sort_order.unwrap_or(current.sort_order);

    let next_sse_events = match body.sse_events {
        Some(opt) => opt.filter(|v| !v.is_null()),
        None => current.sse_events.clone(),
    };
    let next_ws_rules = match body.ws_rules {
        Some(opt) => opt.filter(|v| !v.is_null()),
        None => current.ws_rules.clone(),
    };
    validate_sse_and_ws(next_sse_events.as_ref(), next_ws_rules.as_ref())?;

    if body.is_default == Some(true) {
        sqlx::query(
            "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW() WHERE api_id = $1 AND id <> $2 AND is_default = TRUE",
        )
        .bind(api_id)
        .bind(example_id)
        .execute(&mut *tx)
        .await?;
    }

    let new_version = next_version_number(current.latest_version_no)?;

    let update_res = sqlx::query_as::<_, ExampleRecord>(
        r#"
        UPDATE simmock_api_examples
        SET name = $1,
            match_headers = $2,
            match_query = $3,
            match_body = $4,
            match_mode = $5,
            match_path_params = $6,
            pre_steps = $7,
            status_code = $8,
            response_headers = $9,
            response_body = $10,
            response_format = $11,
            asset_refs = $12,
            response_delay = $13,
            delay_strategy = $14,
            delay_min = $15,
            delay_max = $16,
            asset_delivery = $17,
            is_recorded = $18,
            is_default = $19,
            sort_order = $20,
            sse_events = $21,
            ws_rules = $22,
            latest_version_no = $23,
            updated_at = NOW()
        WHERE id = $24 AND api_id = $25
        RETURNING
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        "#,
    )
    .bind(&next_name)
    .bind(&next_match_headers)
    .bind(&next_match_query)
    .bind(&next_match_body)
    .bind(&next_match_mode)
    .bind(&next_match_path_params)
    .bind(&next_pre_steps)
    .bind(next_status_code)
    .bind(&next_response_headers)
    .bind(&next_response_body)
    .bind(&next_response_format)
    .bind(&next_asset_refs)
    .bind(next_response_delay)
    .bind(&next_delay_strategy)
    .bind(next_delay_min)
    .bind(next_delay_max)
    .bind(&next_asset_delivery)
    .bind(next_is_recorded)
    .bind(next_is_default)
    .bind(next_sort_order)
    .bind(&next_sse_events)
    .bind(&next_ws_rules)
    .bind(new_version)
    .bind(example_id)
    .bind(api_id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).as_deref()
                == Some("uq_simmock_api_examples_api_name")
            {
                return Err(ServerError::conflict(
                    "同一接口下已存在相同名称的示例",
                    "An example with this name already exists on this API",
                ));
            }
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "示例数据冲突，请重试",
                    "Example data conflict, please retry",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "接口或示例不存在",
                    "API or example not found",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let snapshot = serde_json::to_value(ExampleSnapshot::from(&updated))
        .map_err(|_| ServerError::internal_error())?;

    sqlx::query(
        r#"
        INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
        VALUES ($1, $2, $3, 'manual', $4)
        "#,
    )
    .bind(updated.id)
    .bind(new_version)
    .bind(&snapshot)
    .bind(principal.as_user().map(|u| u.user_id))
    .execute(&mut *tx)
    .await?;

    trim_example_versions(&mut tx, updated.id).await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "example.update", "example")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "api_id": api_id,
                "name": updated.name,
                "version_no": new_version
            }))
            .with_snapshots(Some(before_snapshot), Some(example_audit_snapshot(&updated)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let mut resp = json_response(StatusCode::OK, &json!({ "example": updated }));
    attach_etag(&mut resp, updated.latest_version_no);
    Ok(resp)
}

/// `DELETE /api/projects/{project_ref}/apis/{api_id}/examples/{example_id}` — deletes an example.
pub async fn delete_example(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
    example_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let example_id = parse_uuid_param(example_id_raw, "示例 ID", "example ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    lock_api_in_project(&mut *tx, project.id, api_id).await?;

    let before_example = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE id = $1 AND api_id = $2
        FOR UPDATE
        "#,
    )
    .bind(example_id)
    .bind(api_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("示例不存在", "Example not found"))?;

    let comment_image_oids =
        crate::storage::collect_comment_image_objects_for_examples(&mut tx, &[example_id]).await?;

    sqlx::query("DELETE FROM simmock_api_examples WHERE id = $1 AND api_id = $2")
        .bind(example_id)
        .bind(api_id)
        .execute(&mut *tx)
        .await?;

    let pending_storage_cleanups =
        crate::storage::reclaim_storage_objects_in_tx(&mut tx, &comment_image_oids).await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "example.delete", "example")
            .with_project_id(Some(project.id))
            .with_target_id(before_example.id.to_string())
            .with_detail(json!({
                "api_id": api_id,
                "name": before_example.name
            }))
            .with_snapshot_before(Some(example_audit_snapshot(&before_example)))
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
        &json!({ "deleted": true, "id": before_example.id }),
    ))
}

/// `GET /api/projects/{project_ref}/apis/{api_id}/examples/{example_id}/versions` — lists saved snapshots descending.
pub async fn list_example_versions(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
    example_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let example_id = parse_uuid_param(example_id_raw, "示例 ID", "example ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    ensure_api_in_project(&ctx.state.pool, project.id, api_id).await?;

    let example_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_api_examples WHERE id = $1 AND api_id = $2")
            .bind(example_id)
            .bind(api_id)
            .fetch_optional(&ctx.state.pool)
            .await?;
    if example_exists.is_none() {
        return Err(ServerError::not_found("示例不存在", "Example not found"));
    }

    let items = sqlx::query_as::<_, ExampleVersionRecord>(
        r#"
        SELECT id, example_id, version_no, snapshot, source, created_by, created_at
        FROM simmock_example_versions
        WHERE example_id = $1
        ORDER BY version_no DESC
        "#,
    )
    .bind(example_id)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/projects/{project_ref}/apis/{api_id}/examples/{example_id}/versions/{version_no}/rollback`
/// restores a saved snapshot into a new incremented version (`source = 'rollback'`).
pub async fn rollback_example_version(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
    example_id_raw: &str,
    version_no_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let example_id = parse_uuid_param(example_id_raw, "示例 ID", "example ID")?;
    let target_version_no: i32 = version_no_raw.trim().parse().map_err(|_| {
        ServerError::validation_failed(
            "版本号格式无效（必须为整数）",
            "Invalid version number (must be an integer)",
        )
    })?;
    if target_version_no < 0 {
        return Err(ServerError::validation_failed(
            "版本号不能为负数",
            "Version number must be non-negative",
        ));
    }

    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let if_match_version = parse_if_match_header(&ctx.headers)?;
    let body_expected_version = if ctx.body.is_empty() {
        None
    } else {
        let req: RollbackExampleRequest = ctx.parse_json()?;
        req.expected_version_no
    };

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    lock_api_in_project(&mut *tx, project.id, api_id).await?;

    let current = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        FROM simmock_api_examples
        WHERE id = $1 AND api_id = $2
        FOR UPDATE
        "#,
    )
    .bind(example_id)
    .bind(api_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("示例不存在", "Example not found"))?;

    check_optimistic_lock(
        if_match_version,
        body_expected_version,
        current.latest_version_no,
    )?;

    let raw_snapshot: Value = sqlx::query_scalar(
        "SELECT snapshot FROM simmock_example_versions WHERE example_id = $1 AND version_no = $2",
    )
    .bind(example_id)
    .bind(target_version_no)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ServerError::not_found("指定的示例历史版本不存在", "Target example version not found")
    })?;

    let snapshot: ExampleSnapshot =
        serde_json::from_value(raw_snapshot.clone()).map_err(|_| ServerError::internal_error())?;

    if snapshot.is_default {
        sqlx::query(
            "UPDATE simmock_api_examples SET is_default = FALSE, updated_at = NOW() WHERE api_id = $1 AND id <> $2 AND is_default = TRUE",
        )
        .bind(api_id)
        .bind(example_id)
        .execute(&mut *tx)
        .await?;
    }

    let new_version = next_version_number(current.latest_version_no)?;

    let update_res = sqlx::query_as::<_, ExampleRecord>(
        r#"
        UPDATE simmock_api_examples
        SET name = $1,
            match_headers = $2,
            match_query = $3,
            match_body = $4,
            match_mode = $5,
            match_path_params = $6,
            pre_steps = $7,
            status_code = $8,
            response_headers = $9,
            response_body = $10,
            response_format = $11,
            asset_refs = $12,
            response_delay = $13,
            delay_strategy = $14,
            delay_min = $15,
            delay_max = $16,
            asset_delivery = $17,
            is_recorded = $18,
            is_default = $19,
            sort_order = $20,
            sse_events = $21,
            ws_rules = $22,
            latest_version_no = $23,
            updated_at = NOW()
        WHERE id = $24 AND api_id = $25
        RETURNING
            id, api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, delay_min,
            delay_max, asset_delivery, is_recorded, is_default, sort_order,
            sse_events, ws_rules, latest_version_no, created_at, updated_at
        "#,
    )
    .bind(&snapshot.name)
    .bind(&snapshot.match_headers)
    .bind(&snapshot.match_query)
    .bind(&snapshot.match_body)
    .bind(&snapshot.match_mode)
    .bind(&snapshot.match_path_params)
    .bind(&snapshot.pre_steps)
    .bind(snapshot.status_code)
    .bind(&snapshot.response_headers)
    .bind(&snapshot.response_body)
    .bind(&snapshot.response_format)
    .bind(&snapshot.asset_refs)
    .bind(snapshot.response_delay)
    .bind(&snapshot.delay_strategy)
    .bind(snapshot.delay_min)
    .bind(snapshot.delay_max)
    .bind(&snapshot.asset_delivery)
    .bind(snapshot.is_recorded)
    .bind(snapshot.is_default)
    .bind(snapshot.sort_order)
    .bind(&snapshot.sse_events)
    .bind(&snapshot.ws_rules)
    .bind(new_version)
    .bind(example_id)
    .bind(api_id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).as_deref()
                == Some("uq_simmock_api_examples_api_name")
            {
                return Err(ServerError::conflict(
                    "回滚后的示例名称与同接口下现有示例冲突",
                    "Rollback target example name conflicts with an existing example on this API",
                ));
            }
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "示例回滚数据冲突，请重试",
                    "Example rollback data conflict, please retry",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "接口或示例不存在",
                    "API or example not found",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let new_snapshot = serde_json::to_value(ExampleSnapshot::from(&updated))
        .map_err(|_| ServerError::internal_error())?;

    sqlx::query(
        r#"
        INSERT INTO simmock_example_versions (example_id, version_no, snapshot, source, created_by)
        VALUES ($1, $2, $3, 'rollback', $4)
        "#,
    )
    .bind(updated.id)
    .bind(new_version)
    .bind(&new_snapshot)
    .bind(principal.as_user().map(|u| u.user_id))
    .execute(&mut *tx)
    .await?;

    trim_example_versions(&mut tx, updated.id).await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "example.rollback", "example")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "api_id": api_id,
                "name": updated.name,
                "rolled_back_to": target_version_no,
                "new_version_no": new_version
            }))
            .with_snapshots(
                Some(example_audit_snapshot(&current)),
                Some(example_audit_snapshot(&updated)),
            )
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    let mut resp = json_response(StatusCode::OK, &json!({ "example": updated }));
    attach_etag(&mut resp, updated.latest_version_no);
    Ok(resp)
}

fn json_object_to_btreemap(val: &Value) -> BTreeMap<String, Value> {
    val.as_object()
        .map(|obj| obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

fn json_to_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(Value::Object(obj)) = val {
        for (k, v) in obj {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            out.insert(k.clone(), s);
        }
    }
    out
}

/// `GET /api/projects/{project_ref}/apis/{api_id}/example-hits` — aggregates hit counts per example (`Viewer+`).
pub async fn get_example_hits(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    ensure_api_in_project(&ctx.state.pool, project.id, api_id).await?;

    let days: i32 = match ctx.query_param("days") {
        Some(raw) if !raw.trim().is_empty() => raw
            .trim()
            .parse::<i32>()
            .map_err(|_| {
                ServerError::validation_failed(
                    "参数 days 必须为整数",
                    "Query parameter `days` must be an integer",
                )
            })?
            .clamp(1, 90),
        _ => 7,
    };

    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        r#"
        SELECT example_id, COUNT(*)::bigint AS cnt
        FROM simmock_request_logs
        WHERE project_id = $1
          AND api_id = $2
          AND example_id IS NOT NULL
          AND created_at >= NOW() - make_interval(days => $3)
        GROUP BY example_id
        "#,
    )
    .bind(project.id)
    .bind(api_id)
    .bind(days)
    .fetch_all(&ctx.state.pool)
    .await?;

    let mut hits = serde_json::Map::new();
    for (ex_id, cnt) in rows {
        hits.insert(ex_id.to_string(), json!(cnt));
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({ "hits": Value::Object(hits) }),
    ))
}

#[derive(Debug, Default, Deserialize)]
struct MatchTestBody {
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    headers: Option<Value>,
    #[serde(default)]
    query: Option<Value>,
    #[serde(default)]
    path_params: Option<Value>,
    #[serde(default)]
    body: Option<Value>,
}

/// `POST /api/projects/{project_ref}/apis/{api_id}/examples/{example_id}/match-test` — tests stub matching (`Viewer+`).
pub async fn match_test(
    ctx: &RequestContext,
    project_ref: &str,
    api_id_raw: &str,
    example_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let api_id = parse_uuid_param(api_id_raw, "接口 ID", "API ID")?;
    let example_id = parse_uuid_param(example_id_raw, "示例 ID", "example ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    ensure_api_in_project(&ctx.state.pool, project.id, api_id).await?;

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
    .bind(api_id)
    .fetch_all(&ctx.state.pool)
    .await?;

    let target = examples
        .iter()
        .find(|ex| ex.id == example_id)
        .ok_or_else(|| ServerError::not_found("示例不存在", "Example not found"))?;

    let body: MatchTestBody = if ctx.body.is_empty() {
        MatchTestBody::default()
    } else {
        ctx.parse_json()?
    };

    let headers_map = json_to_string_map(body.headers.as_ref());
    let match_req = match body.body {
        Some(Value::String(ref s)) => {
            let parsed = simmock_template::parse_request_body(&headers_map, s.as_bytes());
            MatchRequest {
                method: body.method.unwrap_or_else(|| "GET".to_string()),
                path: body.path.unwrap_or_else(|| "/".to_string()),
                headers: headers_map,
                query: json_to_string_map(body.query.as_ref()),
                path_params: json_to_string_map(body.path_params.as_ref()),
                ..MatchRequest::default()
            }
            .with_parsed_body(&parsed)
        }
        other => MatchRequest {
            method: body.method.unwrap_or_else(|| "GET".to_string()),
            path: body.path.unwrap_or_else(|| "/".to_string()),
            headers: headers_map,
            query: json_to_string_map(body.query.as_ref()),
            path_params: json_to_string_map(body.path_params.as_ref()),
            body: other,
            ..MatchRequest::default()
        },
    };

    let build_candidate = |ex: &ExampleRecord| {
        let mode = if ex.match_mode.eq_ignore_ascii_case("any") {
            MatchMode::Any
        } else {
            MatchMode::All
        };
        let mh = json_object_to_btreemap(&ex.match_headers);
        let mq = json_object_to_btreemap(&ex.match_query);
        let mpp = json_object_to_btreemap(&ex.match_path_params);
        let mb = json_object_to_btreemap(&ex.match_body);
        StubCandidate::from_maps(
            ex.name.clone(),
            mode,
            ex.is_default,
            ex.sort_order,
            (!mh.is_empty()).then_some(&mh),
            (!mq.is_empty()).then_some(&mq),
            (!mpp.is_empty()).then_some(&mpp),
            (!mb.is_empty()).then_some(&mb),
        )
        .with_example_id(ex.id.to_string())
    };

    let single_res = match_stub_detailed(&[build_candidate(target)], &match_req);
    let all_candidates: Vec<StubCandidate> = examples.iter().map(build_candidate).collect();
    let winner_res = match_stub_detailed(&all_candidates, &match_req);
    let winner_id = winner_res
        .stub_example_id
        .as_deref()
        .and_then(|s| Uuid::parse_str(s).ok());
    let winner_name = winner_id
        .and_then(|wid| examples.iter().find(|ex| ex.id == wid))
        .map(|ex| ex.name.clone());

    let would_be_selected = winner_id == Some(example_id);
    let candidates_json: Vec<Value> = examples
        .iter()
        .map(|ex| {
            let single = match_stub_detailed(&[build_candidate(ex)], &match_req);
            json!({
                "example_id": ex.id,
                "example_name": ex.name,
                "is_default": ex.is_default,
                "score": single.matched.then_some(vec![single.diagnostics.score]),
                "selected": winner_id == Some(ex.id)
            })
        })
        .collect();

    let reason = if single_res.matched {
        if would_be_selected {
            "Matched and selected".to_string()
        } else {
            format!(
                "Matched, but overridden by {}",
                winner_name.as_deref().unwrap_or("higher priority example")
            )
        }
    } else {
        single_res
            .diagnostics
            .reasons
            .first()
            .cloned()
            .unwrap_or_else(|| "Conditions did not match".to_string())
    };

    let diag_payload = if single_res.matched {
        Value::Null
    } else {
        json!({
            "source": "stub_miss",
            "reason": if single_res.failed_examples.is_empty() { "no_response_templates" } else { "conditions_failed" },
            "body_format": match_req.body_format,
            "examples": single_res.failed_examples,
            "truncated": single_res.truncated
        })
    };

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "matched": single_res.matched,
            "matches": single_res.matched,
            "would_be_selected": would_be_selected,
            "selected_example_id": winner_id,
            "selected_example_name": winner_name,
            "reason": reason,
            "reasons": single_res.diagnostics.reasons,
            "candidates": candidates_json,
            "candidates_truncated": false,
            "conditions": [],
            "match_diagnostics": diag_payload
        }),
    ))
}

#[derive(Debug, FromRow)]
struct ExampleImageAssetRow {
    kind: String,
    url: Option<String>,
    mime_type: String,
    object_id: Option<Uuid>,
}

/// `GET /api/projects/{project_ref}/examples/{example_id}/image` — resolves an `asset:<ref>` or `data:image/...;base64,...` example body (`Viewer+`).
pub async fn get_example_image(
    ctx: &RequestContext,
    project_ref: &str,
    example_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let example_id = parse_uuid_param(example_id_raw, "响应模板 ID", "example ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let response_body: String = sqlx::query_scalar(
        r#"
        SELECT e.response_body
        FROM simmock_api_examples e
        INNER JOIN simmock_apis a ON e.api_id = a.id
        WHERE a.project_id = $1 AND e.id = $2
        "#,
    )
    .bind(project.id)
    .bind(example_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("响应模板不存在", "Example not found"))?;

    let body_trimmed = response_body.trim();
    if body_trimmed
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("asset:"))
    {
        let ref_key = body_trimmed[6..].trim();
        if ref_key.is_empty() {
            return Err(ServerError::not_found(
                "引用的资源不存在",
                "Referenced asset not found",
            ));
        }

        let asset = sqlx::query_as::<_, ExampleImageAssetRow>(
            r#"
            SELECT kind, url, mime_type, object_id
            FROM simmock_assets
            WHERE project_id = $1 AND (id::text = $2 OR asset_key = $2)
            LIMIT 1
            "#,
        )
        .bind(project.id)
        .bind(ref_key)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("引用的资源不存在", "Referenced asset not found"))?;

        if asset.kind == "url" {
            return Ok(json_response(
                StatusCode::OK,
                &json!({
                    "kind": "url",
                    "url": asset.url.unwrap_or_default()
                }),
            ));
        }

        let Some(object_id) = asset.object_id else {
            return Err(ServerError::not_found(
                "该资源没有可预览的二进制内容",
                "Asset has no stored binary content to preview",
            ));
        };

        let bytes = crate::storage::load_object_bytes_by_id(&ctx.state, object_id)
            .await?
            .ok_or_else(|| {
                ServerError::not_found("底层存储对象内容不存在", "Stored object content not found")
            })?;

        let mut resp = Response::new(Full::new(Bytes::from(bytes)));
        *resp.status_mut() = StatusCode::OK;
        let content_type_val = HeaderValue::from_str(&asset.mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
        resp.headers_mut().insert(CONTENT_TYPE, content_type_val);
        resp.headers_mut().insert(
            HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        );
        return Ok(resp);
    }

    if body_trimmed.starts_with("data:") {
        if let Some((meta, b64)) = body_trimmed.split_once(";base64,") {
            let mime = meta.trim_start_matches("data:").trim();
            if mime.starts_with("image/") && mime != "image/svg+xml" {
                let decoded = BASE64_STANDARD
                    .decode(b64.trim())
                    .map_err(|_| {
                        ServerError::validation_failed(
                            "图片 Base64 数据无效",
                            "Invalid base64 image data",
                        )
                    })?;
                let mut resp = Response::new(Full::new(Bytes::from(decoded)));
                *resp.status_mut() = StatusCode::OK;
                let content_type_val = HeaderValue::from_str(mime)
                    .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
                resp.headers_mut().insert(CONTENT_TYPE, content_type_val);
                resp.headers_mut().insert(
                    HeaderName::from_static("x-content-type-options"),
                    HeaderValue::from_static("nosniff"),
                );
                return Ok(resp);
            }
        }
    }

    Err(ServerError::not_found(
        "该响应模板不含可预览图片",
        "Example does not contain a previewable image",
    ))
}
