use serde_json::{json, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::ai::compiler::CompiledStepMeta;
use crate::ai::workflow::{effective_project_id, WorkflowStepRow};
use crate::auth::ProjectRecord;
use crate::routers::apis::ApiRecord;
use crate::routers::directories::DirectoryRecord;
use crate::routers::examples::ExampleRecord;

fn form_field(
    name: &str,
    label_key: &str,
    control: &str,
    required: bool,
    options: Value,
    readonly: bool,
    value: Value,
) -> Value {
    json!({
        "name": name,
        "label_key": label_key,
        "control": control,
        "required": required,
        "options": options,
        "secret": false,
        "readonly": readonly,
        "value": value
    })
}

fn text_field(name: &str, label_key: &str, required: bool, readonly: bool, value: Value) -> Value {
    form_field(name, label_key, "text", required, json!([]), readonly, value)
}

fn textarea_field(name: &str, label_key: &str, value: Value, readonly: bool) -> Value {
    form_field(name, label_key, "textarea", false, json!([]), readonly, value)
}

fn number_field(name: &str, label_key: &str, value: Value, readonly: bool) -> Value {
    form_field(name, label_key, "number", false, json!([]), readonly, value)
}

fn switch_field(name: &str, label_key: &str, value: Value, readonly: bool) -> Value {
    form_field(name, label_key, "switch", false, json!([]), readonly, value)
}

fn select_field(
    name: &str,
    label_key: &str,
    required: bool,
    options: Vec<Value>,
    value: Value,
    readonly: bool,
) -> Value {
    form_field(name, label_key, "select", required, Value::Array(options), readonly, value)
}

fn code_field(name: &str, label_key: &str, value: Value, readonly: bool) -> Value {
    form_field(
        name,
        label_key,
        if readonly { "readonly_code" } else { "code" },
        false,
        json!([]),
        readonly,
        value,
    )
}

fn key_value(name: &str, label_key: &str, value: Value) -> Value {
    json!({ "name": name, "label_key": label_key, "value": value })
}

fn target_item(
    name: &str,
    label_key: &str,
    value: Option<String>,
    display_value: Option<String>,
) -> Value {
    let mut item = json!({
        "name": name,
        "label_key": label_key,
        "value": value
    });
    if let Some(display) = display_value {
        if let Value::Object(ref mut map) = item {
            map.insert("display_value".to_string(), Value::String(display));
        }
    }
    item
}

fn json_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn input_or(input: &Value, key: &str, fallback: Value) -> Value {
    input
        .get(key)
        .cloned()
        .filter(|v| !v.is_null())
        .unwrap_or(fallback)
}

fn summarize_sse_events(value: &Value) -> Option<String> {
    let arr = value.as_array()?;
    let total_delay: i64 = arr
        .iter()
        .filter_map(|item| item.get("delay_ms").and_then(Value::as_i64))
        .sum();
    Some(format!(
        "SSE 事件流：{} 帧（累计延迟 {}ms）",
        arr.len(),
        total_delay
    ))
}

fn summarize_ws_rules(value: &Value) -> Option<String> {
    let obj = value.as_object()?;
    let connect = obj
        .get("on_connect")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let messages = obj
        .get("on_message")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let interval_text = match obj.get("interval_push").filter(|v| !v.is_null()) {
        Some(interval) if interval.get("enabled").and_then(Value::as_bool) == Some(true) => {
            let ms = interval
                .get("interval_ms")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            format!(" / 周期推送 每 {ms}ms")
        }
        Some(_) => " / 周期推送关闭".to_string(),
        None => String::new(),
    };
    Some(format!(
        "WS 规则：建连 {connect} 帧 / 消息规则 {messages} 条{interval_text}"
    ))
}

fn summarize_grpc_spec(value: &Value) -> Option<String> {
    let obj = value.as_object()?;
    let service = obj.get("service").and_then(Value::as_str).unwrap_or("");
    let method = obj.get("method_name").and_then(Value::as_str).unwrap_or("");
    let call_type = obj.get("call_type").and_then(Value::as_str).unwrap_or("");
    if service.is_empty() && method.is_empty() {
        return None;
    }
    let asset = obj
        .get("proto_asset_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|key| format!("，契约：{key}"))
        .unwrap_or_default();
    Some(format!(
        "gRPC 调用：{service}/{method}（{call_type}）{asset}"
    ))
}

fn summarize_match_body(value: &Value) -> Option<String> {
    let obj = value.as_object()?;
    if obj.is_empty() {
        None
    } else {
        Some(format!("匹配条件：{} 条", obj.len()))
    }
}

fn summarize_pre_steps(value: &Value) -> Option<String> {
    let arr = value.as_array()?;
    if arr.is_empty() {
        None
    } else {
        Some(format!("前置步骤：{} 步", arr.len()))
    }
}

async fn lookup_project_display(pool: &PgPool, project_id: Option<Uuid>) -> Option<String> {
    let pid = project_id?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT code, name FROM simmock_projects WHERE id = $1")
            .bind(pid)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    row.map(|(code, name)| format!("{name}（{code}）"))
}

async fn lookup_api_display(
    pool: &PgPool,
    project_id: Option<Uuid>,
    api_id: Option<Uuid>,
) -> Option<String> {
    let api_id = api_id?;
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT name, method, path FROM simmock_apis
         WHERE id = $1 AND ($2::uuid IS NULL OR project_id = $2)",
    )
    .bind(api_id)
    .bind(project_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    row.map(|(name, method, path)| {
        if name.trim().is_empty() {
            format!("{method} {path}")
        } else {
            name
        }
    })
}

async fn lookup_datasource_options(
    pool: &PgPool,
    project_id: Option<Uuid>,
) -> (Vec<Value>, std::collections::HashMap<String, String>) {
    let Some(pid) = project_id else {
        return (Vec::new(), std::collections::HashMap::new());
    };
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, name, db_type FROM simmock_data_sources
         WHERE project_id = $1 AND is_enabled = TRUE
         ORDER BY name ASC, id ASC",
    )
    .bind(pid)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut options = Vec::with_capacity(rows.len());
    let mut labels = std::collections::HashMap::new();
    for (id, name, db_type) in rows {
        let label = format!("{name}（{db_type}）");
        options.push(json!({ "value": id.to_string(), "label": label }));
        labels.insert(id.to_string(), label);
    }
    (options, labels)
}

fn project_target(pid: Option<Uuid>, display: Option<String>) -> Value {
    target_item(
        "project_id",
        "aiAssistant.form.project.id",
        pid.map(|id| id.to_string()),
        display,
    )
}

fn api_fields(
    tool_name: &str,
    input: &Value,
    current: Option<&ApiRecord>,
) -> Vec<Value> {
    let protocol = input
        .get("protocol")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|api| api.protocol.clone()))
        .unwrap_or_else(|| "http".to_string());
    let method = input
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|api| api.method.clone()))
        .unwrap_or_else(|| "GET".to_string());
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|api| api.path.clone()))
        .unwrap_or_default();
    let name = input
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|api| api.name.clone()))
        .unwrap_or_default();
    let description = input
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|api| api.description.clone()))
        .unwrap_or_default();
    let match_type = input
        .get("match_type")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|api| api.match_type.clone()))
        .unwrap_or_else(|| "exact".to_string());
    let priority = input
        .get("priority")
        .cloned()
        .or_else(|| current.map(|api| json!(api.priority)))
        .unwrap_or_else(|| json!(0));
    let directory_value = input
        .get("directory_id")
        .cloned()
        .filter(|v| !v.is_null())
        .or_else(|| current.and_then(|api| api.directory_id).map(|id| json!(id.to_string())))
        .unwrap_or(Value::Null);
    let pre_steps = input
        .get("pre_steps")
        .cloned()
        .or_else(|| current.map(|api| api.pre_steps.clone()))
        .unwrap_or_else(|| json!([]));
    let post_steps = input
        .get("post_steps")
        .cloned()
        .or_else(|| current.map(|api| api.post_steps.clone()))
        .unwrap_or_else(|| json!([]));
    let assertions = input
        .get("assertions")
        .cloned()
        .or_else(|| current.map(|api| api.assertions.clone()))
        .unwrap_or_else(|| json!([]));
    let grpc_spec = input
        .get("grpc_spec")
        .cloned()
        .filter(|v| !v.is_null())
        .or_else(|| current.and_then(|api| api.grpc_spec.clone()))
        .unwrap_or(Value::Null);
    let canonical_hash = input
        .get("canonical_hash")
        .cloned()
        .or_else(|| current.map(|api| json!(api.canonical_hash)))
        .unwrap_or(Value::Null);
    let _ = tool_name;
    let protocol_options = vec![
        json!("http"),
        json!("graphql"),
        json!("sse"),
        json!("websocket"),
        json!("grpc"),
    ];
    let method_options = vec![
        json!("GET"),
        json!("POST"),
        json!("PUT"),
        json!("PATCH"),
        json!("DELETE"),
        json!("HEAD"),
        json!("OPTIONS"),
    ];
    let match_options = vec![
        json!("exact"),
        json!("template"),
        json!("contains"),
        json!("regex"),
    ];
    let mut fields = vec![
        select_field(
            "protocol",
            "aiAssistant.form.api.protocol",
            true,
            protocol_options,
            json!(protocol),
            false,
        ),
        select_field(
            "method",
            "aiAssistant.form.api.method",
            true,
            method_options,
            json!(method),
            false,
        ),
        text_field("path", "aiAssistant.form.api.path", true, false, json!(path)),
        text_field("name", "aiAssistant.form.api.name", true, false, json!(name)),
        textarea_field(
            "description",
            "aiAssistant.form.api.description",
            json!(description),
            false,
        ),
        select_field(
            "match_type",
            "aiAssistant.form.api.matchType",
            false,
            match_options,
            json!(match_type),
            false,
        ),
        number_field("priority", "aiAssistant.form.api.priority", priority, false),
        text_field(
            "directory_id",
            "aiAssistant.form.api.directoryId",
            false,
            false,
            directory_value,
        ),
    ];
    if protocol.eq_ignore_ascii_case("grpc") {
        let grpc_value = if grpc_spec.is_null() {
            Value::String("{}".to_string())
        } else {
            Value::String(json_pretty(&grpc_spec))
        };
        fields.push(code_field(
            "grpc_spec",
            "aiAssistant.form.api.grpcSpec",
            grpc_value,
            false,
        ));
    }
    fields.push(code_field(
        "pre_steps",
        "aiAssistant.form.api.preSteps",
        Value::String(json_pretty(&pre_steps)),
        false,
    ));
    fields.push(code_field(
        "post_steps",
        "aiAssistant.form.api.postSteps",
        Value::String(json_pretty(&post_steps)),
        false,
    ));
    fields.push(code_field(
        "assertions",
        "aiAssistant.form.api.assertions",
        Value::String(json_pretty(&assertions)),
        false,
    ));
    if !canonical_hash.is_null() {
        fields.push(text_field(
            "canonical_hash",
            "aiAssistant.form.api.canonicalHash",
            false,
            true,
            canonical_hash,
        ));
    }
    fields
}

fn example_fields(input: &Value, current: Option<&ExampleRecord>) -> Vec<Value> {
    let name = input
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|ex| ex.name.clone()))
        .unwrap_or_default();
    let status_code = input
        .get("status_code")
        .cloned()
        .or_else(|| current.map(|ex| json!(ex.status_code)))
        .unwrap_or_else(|| json!(200));
    let response_format = input
        .get("response_format")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|ex| ex.response_format.clone()))
        .unwrap_or_else(|| "json".to_string());
    let response_body = input
        .get("response_body")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|ex| ex.response_body.clone()))
        .unwrap_or_default();
    let match_headers = input
        .get("match_headers")
        .cloned()
        .or_else(|| current.map(|ex| ex.match_headers.clone()))
        .unwrap_or_else(|| json!({}));
    let match_query = input
        .get("match_query")
        .cloned()
        .or_else(|| current.map(|ex| ex.match_query.clone()))
        .unwrap_or_else(|| json!({}));
    let match_body = input
        .get("match_body")
        .cloned()
        .or_else(|| current.map(|ex| ex.match_body.clone()))
        .unwrap_or_else(|| json!({}));
    let match_mode = input
        .get("match_mode")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|ex| ex.match_mode.clone()))
        .unwrap_or_else(|| "all".to_string());
    let match_path_params = input
        .get("match_path_params")
        .cloned()
        .or_else(|| current.map(|ex| ex.match_path_params.clone()))
        .unwrap_or_else(|| json!({}));
    let pre_steps = input
        .get("pre_steps")
        .cloned()
        .or_else(|| current.map(|ex| ex.pre_steps.clone()))
        .unwrap_or_else(|| json!([]));
    let response_headers = input
        .get("response_headers")
        .cloned()
        .or_else(|| current.map(|ex| ex.response_headers.clone()))
        .unwrap_or_else(|| json!({}));
    let asset_refs = input
        .get("asset_refs")
        .cloned()
        .or_else(|| current.map(|ex| ex.asset_refs.clone()))
        .unwrap_or_else(|| json!([]));
    let response_delay = input
        .get("response_delay")
        .cloned()
        .or_else(|| current.map(|ex| json!(ex.response_delay)))
        .unwrap_or_else(|| json!(0));
    let delay_strategy = input
        .get("delay_strategy")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| current.map(|ex| ex.delay_strategy.clone()))
        .unwrap_or_else(|| "none".to_string());
    let delay_min = input
        .get("delay_min")
        .cloned()
        .or_else(|| current.and_then(|ex| ex.delay_min).map(Value::from))
        .unwrap_or(Value::Null);
    let delay_max = input
        .get("delay_max")
        .cloned()
        .or_else(|| current.and_then(|ex| ex.delay_max).map(Value::from))
        .unwrap_or(Value::Null);
    let asset_delivery = input
        .get("asset_delivery")
        .cloned()
        .or_else(|| current.and_then(|ex| ex.asset_delivery.clone()).map(Value::String))
        .unwrap_or(Value::Null);
    let is_recorded = input
        .get("is_recorded")
        .cloned()
        .or_else(|| current.map(|ex| json!(ex.is_recorded)))
        .unwrap_or(json!(false));
    let is_default = input
        .get("is_default")
        .cloned()
        .or_else(|| current.map(|ex| json!(ex.is_default)))
        .unwrap_or(json!(true));
    let sort_order = input
        .get("sort_order")
        .cloned()
        .or_else(|| current.map(|ex| json!(ex.sort_order)))
        .unwrap_or_else(|| json!(0));
    let sse_events = input
        .get("sse_events")
        .cloned()
        .or_else(|| current.and_then(|ex| ex.sse_events.clone()))
        .unwrap_or(Value::Null);
    let ws_rules = input
        .get("ws_rules")
        .cloned()
        .or_else(|| current.and_then(|ex| ex.ws_rules.clone()))
        .unwrap_or(Value::Null);
    let sse_value = if sse_events.is_null() {
        Value::String("[]".to_string())
    } else {
        Value::String(json_pretty(&sse_events))
    };
    let ws_value = if ws_rules.is_null() {
        Value::String("{}".to_string())
    } else {
        Value::String(json_pretty(&ws_rules))
    };
    vec![
        text_field("name", "aiAssistant.form.example.name", true, false, json!(name)),
        number_field(
            "status_code",
            "aiAssistant.form.example.statusCode",
            status_code,
            false,
        ),
        text_field(
            "response_format",
            "aiAssistant.form.example.format",
            false,
            false,
            json!(response_format),
        ),
        code_field(
            "response_body",
            "aiAssistant.form.example.body",
            json!(response_body),
            false,
        ),
        code_field(
            "match_headers",
            "aiAssistant.form.example.matchHeaders",
            Value::String(json_pretty(&match_headers)),
            false,
        ),
        code_field(
            "match_query",
            "aiAssistant.form.example.matchQuery",
            Value::String(json_pretty(&match_query)),
            false,
        ),
        code_field(
            "match_body",
            "aiAssistant.form.example.matchBody",
            Value::String(json_pretty(&match_body)),
            false,
        ),
        select_field(
            "match_mode",
            "aiAssistant.form.example.matchMode",
            false,
            vec![json!("all"), json!("any")],
            json!(match_mode),
            false,
        ),
        code_field(
            "match_path_params",
            "aiAssistant.form.example.matchPathParams",
            Value::String(json_pretty(&match_path_params)),
            false,
        ),
        code_field(
            "pre_steps",
            "aiAssistant.form.example.preSteps",
            Value::String(json_pretty(&pre_steps)),
            false,
        ),
        code_field(
            "response_headers",
            "aiAssistant.form.example.responseHeaders",
            Value::String(json_pretty(&response_headers)),
            false,
        ),
        code_field(
            "asset_refs",
            "aiAssistant.form.example.assetRefs",
            Value::String(json_pretty(&asset_refs)),
            false,
        ),
        number_field(
            "response_delay",
            "aiAssistant.form.example.responseDelay",
            response_delay,
            false,
        ),
        text_field(
            "delay_strategy",
            "aiAssistant.form.example.delayStrategy",
            false,
            false,
            json!(delay_strategy),
        ),
        number_field("delay_min", "aiAssistant.form.example.delayMin", delay_min, false),
        number_field("delay_max", "aiAssistant.form.example.delayMax", delay_max, false),
        select_field(
            "asset_delivery",
            "aiAssistant.form.example.assetDelivery",
            false,
            vec![json!("inline"), json!("attachment")],
            asset_delivery,
            false,
        ),
        switch_field(
            "is_recorded",
            "aiAssistant.form.example.isRecorded",
            is_recorded,
            false,
        ),
        switch_field(
            "is_default",
            "aiAssistant.form.example.isDefault",
            is_default,
            false,
        ),
        number_field("sort_order", "aiAssistant.form.example.sortOrder", sort_order, false),
        code_field("sse_events", "aiAssistant.form.example.sseEvents", sse_value, false),
        code_field("ws_rules", "aiAssistant.form.example.wsRules", ws_value, false),
    ]
}

/// Builds the single-source-of-truth V2 step form projection for the approval card.
pub async fn build_step_form(
    pool: &PgPool,
    project_id: Option<Uuid>,
    step: &WorkflowStepRow,
    plan_step_meta: Option<&CompiledStepMeta>,
) -> Value {
    build_step_form_with_locale(pool, project_id, step, plan_step_meta, None).await
}

/// Builds the step form projection with an optional UI/session locale hint for defaults.
pub async fn build_step_form_with_locale(
    pool: &PgPool,
    project_id: Option<Uuid>,
    step: &WorkflowStepRow,
    plan_step_meta: Option<&CompiledStepMeta>,
    ui_locale: Option<&str>,
) -> Value {
    let _ = plan_step_meta;
    let input = &step.input_json;
    let pid = effective_project_id(project_id, input);
    let project_display = lookup_project_display(pool, pid).await;
    let mut targets: Vec<Value> = Vec::new();
    if let Some(ref display) = project_display {
        targets.push(project_target(pid, Some(display.clone())));
    } else if pid.is_some() {
        targets.push(project_target(pid, None));
    }
    let mut fields: Vec<Value> = Vec::new();
    let mut key_values: Vec<Value> = Vec::new();

    match step.tool_name.as_str() {
        "create_project" | "update_project" => {
            let current = if step.tool_name == "update_project" {
                match pid {
                    Some(id) => sqlx::query_as::<_, ProjectRecord>(
                        r#"
                        SELECT id, code, name, description, faker_locale, base_path, default_port,
                               global_headers, cors_origins, upstream_proxy, default_datasource_id,
                               owner_id, is_public, is_disabled, record_misses, log_retention_days,
                               created_at, updated_at
                        FROM simmock_projects WHERE id = $1
                        "#,
                    )
                    .bind(id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten(),
                    None => None,
                }
            } else {
                None
            };
            let code = input
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|p| p.code.clone()))
                .unwrap_or_default();
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|p| p.name.clone()))
                .unwrap_or_default();
            let description = input
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|p| p.description.clone()))
                .unwrap_or_default();
            let faker_locale = input
                .get("faker_locale")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|p| p.faker_locale.clone()))
                .unwrap_or_else(|| {
                    crate::ai::workflow::default_faker_locale_for_ui(ui_locale).to_string()
                });
            let base_path = input
                .get("base_path")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|p| p.base_path.clone()))
                .unwrap_or_default();
            let default_port = input
                .get("default_port")
                .cloned()
                .or_else(|| current.as_ref().map(|p| json!(p.default_port)))
                .unwrap_or_else(|| json!(8080));
            let is_public = input
                .get("is_public")
                .cloned()
                .or_else(|| current.as_ref().map(|p| json!(p.is_public)))
                .unwrap_or(json!(false));
            let record_misses = input
                .get("record_misses")
                .cloned()
                .or_else(|| current.as_ref().map(|p| json!(p.record_misses)))
                .unwrap_or(json!(false));
            fields.push(text_field(
                "code",
                "aiAssistant.form.project.code",
                true,
                step.tool_name == "update_project",
                json!(code),
            ));
            fields.push(text_field(
                "name",
                "aiAssistant.form.project.name",
                true,
                false,
                json!(name),
            ));
            fields.push(textarea_field(
                "description",
                "aiAssistant.form.project.description",
                json!(description),
                false,
            ));
            fields.push(text_field(
                "faker_locale",
                "aiAssistant.form.project.fakerLocale",
                false,
                false,
                json!(faker_locale),
            ));
            fields.push(text_field(
                "base_path",
                "aiAssistant.form.project.basePath",
                false,
                false,
                json!(base_path),
            ));
            fields.push(number_field(
                "default_port",
                "aiAssistant.form.project.defaultPort",
                default_port,
                false,
            ));
            fields.push(switch_field(
                "is_public",
                "aiAssistant.form.project.visibility",
                is_public,
                false,
            ));
            fields.push(switch_field(
                "record_misses",
                "aiAssistant.form.project.recordMisses",
                record_misses,
                false,
            ));
            if !code.is_empty() {
                key_values.push(key_value(
                    "code",
                    "aiAssistant.form.project.code",
                    json!(code),
                ));
            }
            if !name.is_empty() {
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.project.name",
                    json!(name),
                ));
            }
        }
        "delete_project" => {
            let current = match pid {
                Some(id) => sqlx::query_as::<_, ProjectRecord>(
                    r#"
                    SELECT id, code, name, description, faker_locale, base_path, default_port,
                           global_headers, cors_origins, upstream_proxy, default_datasource_id,
                           owner_id, is_public, is_disabled, record_misses, log_retention_days,
                           created_at, updated_at
                    FROM simmock_projects WHERE id = $1
                    "#,
                )
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
                None => None,
            };
            if let Some(project) = current {
                key_values.push(key_value(
                    "code",
                    "aiAssistant.form.project.code",
                    json!(project.code),
                ));
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.project.name",
                    json!(project.name),
                ));
            }
        }
        "create_directory" | "update_directory" | "delete_directory" => {
            let directory_id = input
                .get("directory_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .or_else(|| input.get("id").and_then(Value::as_str).and_then(|s| Uuid::parse_str(s).ok()));
            let current = if matches!(step.tool_name.as_str(), "update_directory" | "delete_directory") {
                match directory_id {
                    Some(id) => sqlx::query_as::<_, DirectoryRecord>(
                        "SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
                         FROM simmock_directories
                         WHERE id = $1 AND ($2::uuid IS NULL OR project_id = $2)",
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten(),
                    None => None,
                }
            } else {
                None
            };
            if let Some(did) = directory_id.or_else(|| current.as_ref().map(|d| d.id)) {
                targets.push(target_item(
                    "directory_id",
                    "aiAssistant.form.api.directoryId",
                    Some(did.to_string()),
                    current.as_ref().map(|d| d.name.clone()),
                ));
            }
            if step.tool_name != "delete_directory" {
                let name = input
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| current.as_ref().map(|d| d.name.clone()))
                    .unwrap_or_default();
                let path = input
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| current.as_ref().map(|d| d.path.clone()))
                    .unwrap_or_default();
                let sort_order = input
                    .get("sort_order")
                    .cloned()
                    .or_else(|| current.as_ref().map(|d| json!(d.sort_order)))
                    .unwrap_or_else(|| json!(0));
                fields.push(text_field(
                    "name",
                    "aiAssistant.form.directory.name",
                    step.tool_name == "create_directory",
                    false,
                    json!(name),
                ));
                fields.push(text_field(
                    "path",
                    "aiAssistant.form.directory.path",
                    step.tool_name == "create_directory",
                    false,
                    json!(path),
                ));
                fields.push(number_field(
                    "sort_order",
                    "aiAssistant.form.directory.sortOrder",
                    sort_order,
                    false,
                ));
                if !path.is_empty() {
                    key_values.push(key_value(
                        "path",
                        "aiAssistant.form.directory.path",
                        json!(path),
                    ));
                }
                if !name.is_empty() {
                    key_values.push(key_value(
                        "name",
                        "aiAssistant.form.directory.name",
                        json!(name),
                    ));
                }
            } else if let Some(directory) = current {
                key_values.push(key_value(
                    "path",
                    "aiAssistant.form.directory.path",
                    json!(directory.path),
                ));
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.directory.name",
                    json!(directory.name),
                ));
            }
        }
        "create_api" | "update_api" | "delete_api" => {
            let api_id = input
                .get("api_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            let current = if matches!(step.tool_name.as_str(), "update_api" | "delete_api") {
                match api_id {
                    Some(id) => sqlx::query_as::<_, ApiRecord>(
                        r#"
                        SELECT id, project_id, directory_id, protocol, method, path, match_type,
                               priority, sort_order, name, description, pre_steps, post_steps,
                               grpc_spec, assertions, canonical_hash, created_at, updated_at
                        FROM simmock_apis
                        WHERE id = $1 AND ($2::uuid IS NULL OR project_id = $2)
                        "#,
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten(),
                    None => None,
                }
            } else {
                None
            };
            if let Some(aid) = api_id.or_else(|| current.as_ref().map(|a| a.id)) {
                targets.push(target_item(
                    "api_id",
                    "aiAssistant.form.api.id",
                    Some(aid.to_string()),
                    current.as_ref().map(|a| a.name.clone()),
                ));
            }
            if step.tool_name != "delete_api" {
                fields.extend(api_fields(&step.tool_name, input, current.as_ref()));
            }
            let protocol = input
                .get("protocol")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|a| a.protocol.clone()));
            let method = input
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|a| a.method.clone()));
            let path = input
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|a| a.path.clone()));
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|a| a.name.clone()));
            if let Some(protocol) = protocol {
                key_values.push(key_value(
                    "protocol",
                    "aiAssistant.form.api.protocol",
                    json!(protocol),
                ));
            }
            if let Some(method) = method {
                key_values.push(key_value(
                    "method",
                    "aiAssistant.form.api.method",
                    json!(method),
                ));
            }
            if let Some(path) = path {
                key_values.push(key_value("path", "aiAssistant.form.api.path", json!(path)));
            }
            if let Some(name) = name {
                key_values.push(key_value("name", "aiAssistant.form.api.name", json!(name)));
            }
            let grpc_spec = input
                .get("grpc_spec")
                .filter(|v| !v.is_null())
                .cloned()
                .or_else(|| current.as_ref().and_then(|a| a.grpc_spec.clone()));
            if let Some(ref spec) = grpc_spec {
                if let Some(summary) = summarize_grpc_spec(spec) {
                    key_values.push(key_value(
                        "grpc_spec",
                        "aiAssistant.form.api.grpcSpec",
                        json!(summary),
                    ));
                }
            }
            let pre_steps = input
                .get("pre_steps")
                .cloned()
                .or_else(|| current.as_ref().map(|a| a.pre_steps.clone()));
            if let Some(ref steps) = pre_steps {
                if let Some(summary) = summarize_pre_steps(steps) {
                    key_values.push(key_value(
                        "pre_steps",
                        "aiAssistant.form.api.preSteps",
                        json!(summary),
                    ));
                }
            }
        }
        "create_example" | "update_example" | "delete_example" => {
            let example_id = input
                .get("example_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            let api_id = input
                .get("api_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok());
            let current = if matches!(step.tool_name.as_str(), "update_example" | "delete_example") {
                match example_id {
                    Some(id) => sqlx::query_as::<_, ExampleRecord>(
                        r#"
                        SELECT ex.id, ex.api_id, ex.name, ex.match_headers, ex.match_query,
                               ex.match_body, ex.match_mode, ex.match_path_params, ex.pre_steps,
                               ex.status_code, ex.response_headers, ex.response_body,
                               ex.response_format, ex.asset_refs, ex.response_delay,
                               ex.delay_strategy, ex.delay_min, ex.delay_max, ex.asset_delivery,
                               ex.is_recorded, ex.is_default, ex.sort_order, ex.sse_events,
                               ex.ws_rules, ex.latest_version_no, ex.created_at, ex.updated_at
                        FROM simmock_api_examples ex
                        INNER JOIN simmock_apis a ON a.id = ex.api_id
                        WHERE ex.id = $1 AND ($2::uuid IS NULL OR a.project_id = $2)
                        "#,
                    )
                    .bind(id)
                    .bind(pid)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten(),
                    None => None,
                }
            } else {
                None
            };
            let effective_api_id = api_id.or_else(|| current.as_ref().map(|ex| ex.api_id));
            if let Some(aid) = effective_api_id {
                let display = lookup_api_display(pool, pid, Some(aid)).await;
                targets.push(target_item(
                    "api_id",
                    "aiAssistant.form.api.id",
                    Some(aid.to_string()),
                    display,
                ));
            }
            if let Some(eid) = example_id.or_else(|| current.as_ref().map(|ex| ex.id)) {
                targets.push(target_item(
                    "example_id",
                    "aiAssistant.form.example.id",
                    Some(eid.to_string()),
                    current.as_ref().map(|ex| ex.name.clone()),
                ));
            }
            if step.tool_name != "delete_example" {
                fields.extend(example_fields(input, current.as_ref()));
            }
            let name = input
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| current.as_ref().map(|ex| ex.name.clone()));
            let status_code = input
                .get("status_code")
                .cloned()
                .or_else(|| current.as_ref().map(|ex| json!(ex.status_code)));
            if let Some(name) = name {
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.example.name",
                    json!(name),
                ));
            }
            if let Some(status) = status_code {
                key_values.push(key_value(
                    "status_code",
                    "aiAssistant.form.example.statusCode",
                    status,
                ));
            }
            let sse_events = input
                .get("sse_events")
                .filter(|v| !v.is_null())
                .or_else(|| current.as_ref().and_then(|ex| ex.sse_events.as_ref()));
            if let Some(events) = sse_events {
                if let Some(summary) = summarize_sse_events(events) {
                    key_values.push(key_value(
                        "sse_events",
                        "aiAssistant.form.example.sseEvents",
                        json!(summary),
                    ));
                }
            }
            let ws_rules = input
                .get("ws_rules")
                .filter(|v| !v.is_null())
                .or_else(|| current.as_ref().and_then(|ex| ex.ws_rules.as_ref()));
            if let Some(rules) = ws_rules {
                if let Some(summary) = summarize_ws_rules(rules) {
                    key_values.push(key_value(
                        "ws_rules",
                        "aiAssistant.form.example.wsRules",
                        json!(summary),
                    ));
                }
            }
            let match_body = input
                .get("match_body")
                .filter(|v| !v.is_null())
                .or_else(|| current.as_ref().map(|ex| &ex.match_body));
            if let Some(body) = match_body {
                if let Some(summary) = summarize_match_body(body) {
                    key_values.push(key_value(
                        "match_body",
                        "aiAssistant.form.example.matchBody",
                        json!(summary),
                    ));
                }
            }
        }
        "create_bank_operation" | "update_bank_operation" => {
            let (options, labels) = lookup_datasource_options(pool, pid).await;
            let current: Option<Value> = if step.tool_name == "update_bank_operation" {
                match (
                    pid,
                    input
                        .get("operation_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s.trim()).ok()),
                ) {
                    (Some(project_id), Some(op_id)) => sqlx::query_scalar(
                        "SELECT row_to_json(op) FROM simmock_bank_operations op
                         WHERE op.id = $1 AND op.project_id = $2",
                    )
                    .bind(op_id)
                    .bind(project_id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten(),
                    _ => None,
                }
            } else {
                None
            };
            let current_str = |field: &str| -> Option<String> {
                current
                    .as_ref()
                    .and_then(|row| row.get(field))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let current_ds = current
                .as_ref()
                .and_then(|row| row.get("datasource_id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let datasource_value = input
                .get("datasource_id")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or(current_ds)
                .map(Value::String)
                .unwrap_or(Value::Null);
            let datasource_label = datasource_value
                .as_str()
                .and_then(|id| labels.get(id).cloned());
            let name = input
                .get("name")
                .cloned()
                .filter(|v| !v.is_null())
                .or_else(|| current_str("name").map(Value::String))
                .unwrap_or_else(|| Value::String(String::new()));
            let sql_text = input
                .get("sql_text")
                .cloned()
                .filter(|v| !v.is_null())
                .or_else(|| current_str("sql_text").map(Value::String))
                .unwrap_or_else(|| Value::String(String::new()));
            let timeout_ms = input
                .get("timeout_ms")
                .cloned()
                .filter(|v| !v.is_null())
                .or_else(|| current.as_ref().and_then(|row| row.get("timeout_ms")).cloned())
                .unwrap_or(json!(5000));
            let max_rows = input
                .get("max_rows")
                .cloned()
                .filter(|v| !v.is_null())
                .or_else(|| current.as_ref().and_then(|row| row.get("max_rows")).cloned())
                .unwrap_or(json!(100));
            let description = input
                .get("description")
                .cloned()
                .filter(|v| !v.is_null())
                .or_else(|| current_str("description").map(Value::String))
                .unwrap_or_else(|| Value::String(String::new()));
            let capture_rules = input
                .get("capture_rules")
                .cloned()
                .filter(|v| !v.is_null())
                .or_else(|| current.as_ref().and_then(|row| row.get("capture_rules")).cloned())
                .unwrap_or_else(|| json!([]));
            if step.tool_name == "update_bank_operation" {
                let op_value = input
                    .get("operation_id")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or(Value::Null);
                fields.push(text_field(
                    "operation_id",
                    "aiAssistant.form.bankOp.id",
                    true,
                    true,
                    op_value,
                ));
                targets.push(target_item(
                    "operation_id",
                    "aiAssistant.form.bankOp.name",
                    input
                        .get("operation_id")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    current_str("name"),
                ));
            }
            fields.push(text_field(
                "name",
                "aiAssistant.form.bankOp.name",
                true,
                false,
                name.clone(),
            ));
            fields.push(select_field(
                "datasource_id",
                "aiAssistant.form.bankOp.datasource",
                true,
                options,
                datasource_value.clone(),
                false,
            ));
            fields.push(form_field(
                "sql_text",
                "aiAssistant.form.bankOp.sql",
                "readonly_code",
                true,
                json!([]),
                true,
                sql_text.clone(),
            ));
            fields.push(number_field(
                "timeout_ms",
                "aiAssistant.form.bankOp.timeout",
                timeout_ms,
                false,
            ));
            fields.push(number_field(
                "max_rows",
                "aiAssistant.form.bankOp.maxRows",
                max_rows,
                false,
            ));
            fields.push(textarea_field(
                "description",
                "aiAssistant.form.bankOp.description",
                description,
                false,
            ));
            fields.push(code_field(
                "capture_rules",
                "aiAssistant.form.bankOp.captureRules",
                Value::String(json_pretty(&capture_rules)),
                false,
            ));
            if !name.as_str().unwrap_or("").trim().is_empty() {
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.bankOp.name",
                    name.clone(),
                ));
            }
            if let Some(label) = datasource_label.clone() {
                key_values.push(key_value(
                    "datasource_id",
                    "aiAssistant.form.bankOp.datasource",
                    json!(label),
                ));
                targets.push(target_item(
                    "datasource_id",
                    "aiAssistant.form.bankOp.datasource",
                    datasource_value.as_str().map(str::to_string),
                    Some(label),
                ));
            }
        }
        "delete_bank_operation" => {
            let op_value = input
                .get("operation_id")
                .cloned()
                .filter(|v| !v.is_null())
                .unwrap_or(Value::Null);
            let op_id = input
                .get("operation_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s.trim()).ok());
            let current_name: Option<String> = if let (Some(project_id), Some(op_id)) = (pid, op_id) {
                sqlx::query_scalar(
                    "SELECT name FROM simmock_bank_operations WHERE id = $1 AND project_id = $2",
                )
                .bind(op_id)
                .bind(project_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            fields.push(text_field(
                "operation_id",
                "aiAssistant.form.bankOp.id",
                true,
                true,
                op_value.clone(),
            ));
            if let Some(ref name) = current_name {
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.bankOp.name",
                    json!(name),
                ));
            }
            targets.push(target_item(
                "operation_id",
                "aiAssistant.form.bankOp.id",
                op_value.as_str().map(str::to_string),
                current_name,
            ));
        }
        "upsert_project_variable" => {
            let scope = input_or(input, "scope", Value::String("global".to_string()));
            let name = input_or(input, "name", Value::String(String::new()));
            let value = input_or(input, "value", Value::String(String::new()));
            let description = input_or(input, "description", Value::String(String::new()));
            let api_value = input
                .get("api_id")
                .cloned()
                .filter(|v| !v.is_null())
                .unwrap_or(Value::Null);
            let api_display = lookup_api_display(
                pool,
                pid,
                api_value.as_str().and_then(|s| Uuid::parse_str(s).ok()),
            )
            .await;
            fields.push(select_field(
                "scope",
                "aiAssistant.form.variable.scope",
                true,
                vec![json!("global"), json!("api")],
                scope,
                false,
            ));
            fields.push(text_field(
                "name",
                "aiAssistant.form.variable.name",
                true,
                false,
                name.clone(),
            ));
            fields.push(textarea_field(
                "value",
                "aiAssistant.form.variable.value",
                value,
                false,
            ));
            fields.push(textarea_field(
                "description",
                "aiAssistant.form.variable.description",
                description,
                false,
            ));
            fields.push(text_field(
                "api_id",
                "aiAssistant.form.variable.apiId",
                false,
                false,
                api_value.clone(),
            ));
            if !name.as_str().unwrap_or("").trim().is_empty() {
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.variable.name",
                    name,
                ));
            }
            if let Some(display) = api_display {
                key_values.push(key_value(
                    "api_id",
                    "aiAssistant.form.variable.apiId",
                    json!(display),
                ));
            }
        }
        "delete_project_variable" => {
            let var_value = input
                .get("variable_id")
                .cloned()
                .filter(|v| !v.is_null())
                .unwrap_or(Value::Null);
            let var_id = input
                .get("variable_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s.trim()).ok());
            let current_name: Option<String> = if let (Some(project_id), Some(var_id)) = (pid, var_id) {
                sqlx::query_scalar(
                    "SELECT name FROM simmock_bank_variables WHERE id = $1 AND project_id = $2",
                )
                .bind(var_id)
                .bind(project_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            fields.push(text_field(
                "variable_id",
                "aiAssistant.form.variable.id",
                true,
                true,
                var_value.clone(),
            ));
            if let Some(ref name) = current_name {
                key_values.push(key_value(
                    "name",
                    "aiAssistant.form.variable.name",
                    json!(name),
                ));
            }
            targets.push(target_item(
                "variable_id",
                "aiAssistant.form.variable.id",
                var_value.as_str().map(str::to_string),
                current_name,
            ));
        }
        "register_asset_url" => {
            let asset_key = input_or(input, "asset_key", Value::String(String::new()));
            let name = input_or(input, "name", Value::String(String::new()));
            let url = input_or(input, "url", Value::String(String::new()));
            let filename = input_or(input, "filename", Value::String(String::new()));
            let delivery = input_or(input, "delivery", Value::String("attachment".to_string()));
            fields.push(text_field(
                "asset_key",
                "aiAssistant.form.asset.assetKey",
                true,
                false,
                asset_key,
            ));
            fields.push(text_field(
                "name",
                "aiAssistant.form.asset.name",
                true,
                false,
                name,
            ));
            fields.push(text_field(
                "url",
                "aiAssistant.form.asset.url",
                true,
                false,
                url,
            ));
            fields.push(text_field(
                "filename",
                "aiAssistant.form.asset.filename",
                false,
                false,
                filename,
            ));
            fields.push(select_field(
                "delivery",
                "aiAssistant.form.asset.delivery",
                false,
                vec![json!("attachment"), json!("inline")],
                delivery,
                false,
            ));
        }
        "workflow.manual_checkpoint" => {
            let title = input_or(input, "title", Value::String("人工确认".to_string()));
            let instruction = input_or(input, "instruction", Value::String(String::new()));
            let action_kind = input_or(input, "action_kind", Value::String("other".to_string()));
            let resume_goal = input_or(input, "resume_goal", Value::String(String::new()));
            let skippable = input_or(input, "skippable", json!(true));
            fields.push(text_field(
                "title",
                "aiAssistant.form.checkpoint.title",
                true,
                false,
                title,
            ));
            fields.push(textarea_field(
                "instruction",
                "aiAssistant.form.checkpoint.instruction",
                instruction,
                false,
            ));
            fields.push(select_field(
                "action_kind",
                "aiAssistant.form.checkpoint.actionKind",
                false,
                vec![
                    json!("configure_datasource"),
                    json!("upload_asset"),
                    json!("external_setup"),
                    json!("manual_verify"),
                    json!("other"),
                ],
                action_kind,
                false,
            ));
            fields.push(textarea_field(
                "resume_goal",
                "aiAssistant.form.checkpoint.resumeGoal",
                resume_goal,
                false,
            ));
            fields.push(switch_field(
                "skippable",
                "aiAssistant.form.checkpoint.skippable",
                skippable,
                false,
            ));
        }
        "try_send" => {
            let api_id = input
                .get("api_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .map(str::to_string)
                .unwrap_or_default();
            let headers = input
                .get("headers")
                .cloned()
                .filter(|value| !value.is_null())
                .unwrap_or_else(|| json!({}));
            let query = input
                .get("query")
                .cloned()
                .filter(|value| !value.is_null())
                .unwrap_or_else(|| json!({}));
            let body = input
                .get("body")
                .cloned()
                .filter(|value| !value.is_null())
                .unwrap_or_else(|| Value::String(String::new()));
            let ws_messages = input
                .get("ws_messages")
                .cloned()
                .filter(|value| !value.is_null())
                .unwrap_or_else(|| json!([]));
            let body_value = match body {
                Value::String(text) => Value::String(text),
                other => Value::String(json_pretty(&other)),
            };
            fields.push(text_field(
                "api_id",
                "aiAssistant.form.trySend.apiId",
                true,
                false,
                json!(api_id),
            ));
            fields.push(code_field(
                "headers",
                "aiAssistant.form.trySend.headers",
                Value::String(json_pretty(&headers)),
                false,
            ));
            fields.push(code_field(
                "query",
                "aiAssistant.form.trySend.query",
                Value::String(json_pretty(&query)),
                false,
            ));
            fields.push(textarea_field(
                "body",
                "aiAssistant.form.trySend.body",
                body_value,
                false,
            ));
            fields.push(code_field(
                "ws_messages",
                "aiAssistant.form.trySend.wsMessages",
                Value::String(json_pretty(&ws_messages)),
                false,
            ));
            if let Ok(api_uuid) = Uuid::parse_str(api_id.trim()) {
                if let Some(display) = lookup_api_display(pool, pid, Some(api_uuid)).await {
                    targets.push(target_item(
                        "api_id",
                        "aiAssistant.form.api.id",
                        Some(api_uuid.to_string()),
                        Some(display.clone()),
                    ));
                    key_values.push(key_value(
                        "api_id",
                        "aiAssistant.form.api.id",
                        json!(display),
                    ));
                }
            }
        }
        _ => {}
    }

    json!({
        "tool": step.tool_name,
        "fields": fields,
        "key_values": key_values,
        "targets": targets
    })
}

fn steps_reference_target(steps: &Value, target_id: &str, target_path: Option<&str>) -> bool {
    let serialized = steps.to_string();
    if serialized.contains(target_id) {
        return true;
    }
    if let Some(path) = target_path.filter(|p| !p.is_empty()) {
        if serialized.contains(&format!("\"api_key\":\"{path}\""))
            || serialized.contains(&format!("\"api_key\":\"{}\"", path.trim_start_matches('/')))
            || serialized.contains(path)
        {
            return true;
        }
    }
    steps.as_array().is_some_and(|items| {
        items.iter().any(|item| {
            let obj = match item.as_object() {
                Some(obj) => obj,
                None => return false,
            };
            let direct_match = obj
                .get("api_id")
                .and_then(Value::as_str)
                .is_some_and(|v| v == target_id)
                || obj
                    .get("example_id")
                    .and_then(Value::as_str)
                    .is_some_and(|v| v == target_id)
                || obj
                    .get("api_key")
                    .and_then(Value::as_str)
                    .is_some_and(|v| {
                        v == target_id
                            || target_path.is_some_and(|path| {
                                v == path || v.trim_start_matches('/') == path.trim_start_matches('/')
                            })
                    });
            direct_match
        })
    })
}

async fn collect_references(
    pool: &PgPool,
    project_id: Uuid,
    target_id: &str,
    target_path: Option<&str>,
    exclude_api_id: Option<Uuid>,
    target_kind: &str,
) -> Vec<Value> {
    #[derive(FromRow)]
    struct RefApiRow {
        id: Uuid,
        name: String,
        pre_steps: Value,
        post_steps: Value,
    }
    #[derive(FromRow)]
    struct RefExampleRow {
        id: Uuid,
        api_id: Uuid,
        name: String,
        pre_steps: Value,
    }
    let apis = sqlx::query_as::<_, RefApiRow>(
        "SELECT id, name, pre_steps, post_steps FROM simmock_apis
         WHERE project_id = $1 ORDER BY created_at ASC, id ASC LIMIT 200",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let examples = sqlx::query_as::<_, RefExampleRow>(
        "SELECT e.id, e.api_id, e.name, e.pre_steps
         FROM simmock_api_examples e
         INNER JOIN simmock_apis a ON a.id = e.api_id
         WHERE a.project_id = $1 ORDER BY e.created_at ASC, e.id ASC LIMIT 500",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let mut references = Vec::new();
    for api in apis {
        if exclude_api_id == Some(api.id) {
            continue;
        }
        if steps_reference_target(&api.pre_steps, target_id, target_path) {
            references.push(json!({
                "op_id": Value::Null,
                "api_id": api.id.to_string(),
                "example_id": Value::Null,
                "phase": "pre",
                "effective": true,
                "name": format!("{}（前置步骤）", api.name)
            }));
        }
        if steps_reference_target(&api.post_steps, target_id, target_path) {
            references.push(json!({
                "op_id": Value::Null,
                "api_id": api.id.to_string(),
                "example_id": Value::Null,
                "phase": "post",
                "effective": true,
                "name": format!("{}（后置步骤）", api.name)
            }));
        }
    }
    for example in examples {
        if exclude_api_id == Some(example.api_id) && target_kind == "api" {
            continue;
        }
        if steps_reference_target(&example.pre_steps, target_id, target_path) {
            references.push(json!({
                "op_id": Value::Null,
                "api_id": example.api_id.to_string(),
                "example_id": example.id.to_string(),
                "phase": "pre",
                "effective": true,
                "name": format!("{}（响应示例前置步骤）", example.name)
            }));
        }
    }
    references.truncate(100);
    references
}

/// Computes the live target/impact projection for update and delete steps; returns `None` for create tools.
pub async fn compute_step_impact(
    pool: &PgPool,
    project_id: Option<Uuid>,
    step: &WorkflowStepRow,
) -> Option<Value> {
    let input = &step.input_json;
    let pid = effective_project_id(project_id, input);
    let unavailable = json!({ "error_code": "target_not_found" });
    match step.tool_name.as_str() {
        "update_project" | "delete_project" => {
            let pid = pid?;
            let project = sqlx::query_as::<_, ProjectRecord>(
                r#"
                SELECT id, code, name, description, faker_locale, base_path, default_port,
                       global_headers, cors_origins, upstream_proxy, default_datasource_id,
                       owner_id, is_public, is_disabled, record_misses, log_retention_days,
                       created_at, updated_at
                FROM simmock_projects WHERE id = $1
                "#,
            )
            .bind(pid)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let Some(project) = project else {
                return Some(unavailable);
            };
            let mut summary = serde_json::Map::new();
            if step.tool_name == "delete_project" {
                #[derive(FromRow)]
                struct ProjectCounts {
                    directory_count: i64,
                    api_count: i64,
                    example_count: i64,
                    variable_count: i64,
                    operation_count: i64,
                    datasource_count: i64,
                    asset_count: i64,
                    member_count: i64,
                    token_count: i64,
                    ai_conversation_count: i64,
                }
                let counts = sqlx::query_as::<_, ProjectCounts>(
                    r#"
                    SELECT
                        (SELECT COUNT(*) FROM simmock_directories WHERE project_id = $1) AS directory_count,
                        (SELECT COUNT(*) FROM simmock_apis WHERE project_id = $1) AS api_count,
                        (SELECT COUNT(*) FROM simmock_api_examples e JOIN simmock_apis a ON a.id = e.api_id
                          WHERE a.project_id = $1) AS example_count,
                        (SELECT COUNT(*) FROM simmock_bank_variables WHERE project_id = $1) AS variable_count,
                        (SELECT COUNT(*) FROM simmock_bank_operations WHERE project_id = $1) AS operation_count,
                        (SELECT COUNT(*) FROM simmock_data_sources WHERE project_id = $1) AS datasource_count,
                        (SELECT COUNT(*) FROM simmock_assets WHERE project_id = $1) AS asset_count,
                        (SELECT COUNT(*) FROM simmock_project_members WHERE project_id = $1) AS member_count,
                        (SELECT COUNT(*) FROM simmock_project_tokens WHERE project_id = $1) AS token_count,
                        (SELECT COUNT(*) FROM simmock_ai_conversations WHERE project_id = $1) AS ai_conversation_count
                    "#,
                )
                .bind(pid)
                .fetch_one(pool)
                .await
                .ok()?;
                for (key, value) in [
                    ("directory_count", counts.directory_count),
                    ("api_count", counts.api_count),
                    ("example_count", counts.example_count),
                    ("variable_count", counts.variable_count),
                    ("operation_count", counts.operation_count),
                    ("datasource_count", counts.datasource_count),
                    ("asset_count", counts.asset_count),
                    ("member_count", counts.member_count),
                    ("token_count", counts.token_count),
                    ("ai_conversation_count", counts.ai_conversation_count),
                ] {
                    summary.insert(key.to_string(), json!(value));
                }
            }
            Some(json!({
                "target_type": "project",
                "target_ids": [pid.to_string()],
                "names": [project.name],
                "summary": Value::Object(summary),
                "references": []
            }))
        }
        "update_directory" | "delete_directory" => {
            let pid = pid?;
            let dir_id = input
                .get("directory_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())?;
            let directory = sqlx::query_as::<_, DirectoryRecord>(
                "SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
                 FROM simmock_directories WHERE id = $1 AND project_id = $2",
            )
            .bind(dir_id)
            .bind(pid)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let Some(directory) = directory else {
                return Some(unavailable);
            };
            let mut summary = serde_json::Map::new();
            if step.tool_name == "delete_directory" {
                let counts: Option<(i64, i64)> = sqlx::query_as(
                    r#"
                    WITH RECURSIVE subtree AS (
                        SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2
                        UNION ALL
                        SELECT d.id FROM simmock_directories d
                        JOIN subtree s ON d.parent_id = s.id
                        WHERE d.project_id = $2
                    )
                    SELECT
                        (SELECT COUNT(*) FROM subtree),
                        (SELECT COUNT(*) FROM simmock_apis
                          WHERE project_id = $2 AND directory_id IN (SELECT id FROM subtree))
                    "#,
                )
                .bind(dir_id)
                .bind(pid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
                if let Some((dirs, apis)) = counts {
                    summary.insert("directory_count".to_string(), json!(dirs));
                    summary.insert("api_count".to_string(), json!(apis));
                }
            }
            Some(json!({
                "target_type": "directory",
                "target_ids": [dir_id.to_string()],
                "names": [directory.name],
                "summary": Value::Object(summary),
                "references": []
            }))
        }
        "update_api" | "delete_api" => {
            let pid = pid?;
            let api_id = input
                .get("api_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())?;
            let api = sqlx::query_as::<_, ApiRecord>(
                r#"
                SELECT id, project_id, directory_id, protocol, method, path, match_type,
                       priority, sort_order, name, description, pre_steps, post_steps,
                       grpc_spec, assertions, canonical_hash, created_at, updated_at
                FROM simmock_apis WHERE id = $1 AND project_id = $2
                "#,
            )
            .bind(api_id)
            .bind(pid)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let Some(api) = api else {
                return Some(unavailable);
            };
            let mut summary = serde_json::Map::new();
            if step.tool_name == "delete_api" {
                let counts: Option<(i64, i64, i64)> = sqlx::query_as(
                    r#"
                    SELECT
                        (SELECT COUNT(*) FROM simmock_api_examples WHERE api_id = $1),
                        (SELECT COUNT(*) FROM simmock_example_versions v
                          JOIN simmock_api_examples e ON e.id = v.example_id
                          WHERE e.api_id = $1),
                        (SELECT COUNT(*) FROM simmock_bank_variables
                          WHERE project_id = $2 AND api_id = $1)
                    "#,
                )
                .bind(api_id)
                .bind(pid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
                if let Some((examples, versions, variables)) = counts {
                    summary.insert("example_count".to_string(), json!(examples));
                    summary.insert("example_version_count".to_string(), json!(versions));
                    summary.insert("variable_count".to_string(), json!(variables));
                }
            }
            let refs = collect_references(
                pool,
                pid,
                &api_id.to_string(),
                Some(api.path.as_str()),
                Some(api_id),
                "api",
            )
            .await;
            Some(json!({
                "target_type": "api",
                "target_ids": [api_id.to_string()],
                "names": [api.name],
                "summary": Value::Object(summary),
                "references": refs
            }))
        }
        "update_example" | "delete_example" => {
            let pid = pid?;
            let example_id = input
                .get("example_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())?;
            let example = sqlx::query_as::<_, ExampleRecord>(
                r#"
                SELECT ex.id, ex.api_id, ex.name, ex.match_headers, ex.match_query,
                       ex.match_body, ex.match_mode, ex.match_path_params, ex.pre_steps,
                       ex.status_code, ex.response_headers, ex.response_body,
                       ex.response_format, ex.asset_refs, ex.response_delay,
                       ex.delay_strategy, ex.delay_min, ex.delay_max, ex.asset_delivery,
                       ex.is_recorded, ex.is_default, ex.sort_order, ex.sse_events,
                       ex.ws_rules, ex.latest_version_no, ex.created_at, ex.updated_at
                FROM simmock_api_examples ex
                INNER JOIN simmock_apis a ON a.id = ex.api_id
                WHERE ex.id = $1 AND a.project_id = $2
                "#,
            )
            .bind(example_id)
            .bind(pid)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let Some(example) = example else {
                return Some(unavailable);
            };
            let version_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM simmock_example_versions WHERE example_id = $1",
            )
            .bind(example_id)
            .fetch_one(pool)
            .await
            .unwrap_or(0);
            let refs = collect_references(
                pool,
                pid,
                &example_id.to_string(),
                None,
                None,
                "example",
            )
            .await;
            Some(json!({
                "target_type": "example",
                "target_ids": [example_id.to_string()],
                "names": [example.name],
                "summary": { "version_count": version_count },
                "references": refs
            }))
        }
        "update_bank_operation" | "delete_bank_operation" => {
            let pid = pid?;
            let op_id = input
                .get("operation_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s.trim()).ok())?;
            let row: Option<(String, String, Option<Uuid>, i32, i32, i64)> = sqlx::query_as(
                "SELECT key, name, datasource_id, timeout_ms, max_rows,
                        jsonb_array_length(capture_rules)
                 FROM simmock_bank_operations
                 WHERE id = $1 AND project_id = $2",
            )
            .bind(op_id)
            .bind(pid)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let Some((_key, name, datasource_id, timeout_ms, max_rows, rule_count)) = row else {
                return Some(unavailable);
            };
            let mut summary = serde_json::Map::new();
            summary.insert("capture_rule_count".to_string(), json!(rule_count));
            if step.tool_name == "delete_bank_operation" {
                summary.insert("timeout_ms".to_string(), json!(timeout_ms));
                summary.insert("max_rows".to_string(), json!(max_rows));
            }
            let display = datasource_id.map(|id| id.to_string());
            Some(json!({
                "target_type": "bank_operation",
                "target_ids": [op_id.to_string()],
                "names": [name],
                "summary": Value::Object(summary),
                "datasource_id": display,
                "references": []
            }))
        }
        "upsert_project_variable" | "delete_project_variable" => {
            let pid = pid?;
            let row: Option<(Uuid, String, String)> = if step.tool_name == "delete_project_variable" {
                let var_id = input
                    .get("variable_id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s.trim()).ok())?;
                sqlx::query_as(
                    "SELECT id, key, name FROM simmock_bank_variables
                     WHERE id = $1 AND project_id = $2",
                )
                .bind(var_id)
                .bind(pid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
            } else {
                let name = input
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?;
                let scope = input
                    .get("scope")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("global")
                    .to_ascii_lowercase();
                if !matches!(scope.as_str(), "global" | "api") {
                    return None;
                }
                let api_id = match input
                    .get("api_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    None => None,
                    Some(raw) => Some(Uuid::parse_str(raw).ok()?),
                };
                sqlx::query_as(
                    "SELECT id, key, name FROM simmock_bank_variables
                     WHERE project_id = $1 AND name = $2 AND scope = $3
                       AND api_id IS NOT DISTINCT FROM $4
                     LIMIT 1",
                )
                .bind(pid)
                .bind(name)
                .bind(&scope)
                .bind(api_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
            };
            let Some((var_id, _key, name)) = row else {
                return if step.tool_name == "delete_project_variable" {
                    Some(unavailable)
                } else {
                    None
                };
            };
            Some(json!({
                "target_type": "bank_variable",
                "target_ids": [var_id.to_string()],
                "names": [name],
                "summary": {},
                "references": []
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_render_chinese_readable_protocol_metadata() {
        assert_eq!(
            summarize_sse_events(&json!([
                { "event": "message", "delay_ms": 100, "data": "{}" },
                { "event": "done", "delay_ms": 200, "data": "{}" }
            ]))
            .as_deref(),
            Some("SSE 事件流：2 帧（累计延迟 300ms）")
        );
        assert_eq!(
            summarize_ws_rules(&json!({
                "on_connect": [{ "frame_type": "text", "payload": "hi" }],
                "on_message": [
                    { "match_operator": "contains", "match_value": "ping", "replies": [] }
                ],
                "interval_push": { "enabled": true, "interval_ms": 1000, "payload": "tick" }
            }))
            .as_deref(),
            Some("WS 规则：建连 1 帧 / 消息规则 1 条 / 周期推送 每 1000ms")
        );
        assert_eq!(
            summarize_grpc_spec(&json!({
                "service": "pkg.OrderService",
                "method_name": "Create",
                "call_type": "unary",
                "proto_asset_key": "order.proto"
            }))
            .as_deref(),
            Some("gRPC 调用：pkg.OrderService/Create（unary），契约：order.proto")
        );
    }
}
