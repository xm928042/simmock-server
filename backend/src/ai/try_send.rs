use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use simmock_matcher::{
    evaluate_ws_message, GrpcRequest, MatchRequest, WsFrameMessage, WsMessageRule, WsRulesConfig,
};
use simmock_protocol::{GrpcCallType, ProtocolKind, WsFrameType};
use simmock_runner::SseEventParser;
use simmock_template::{BilingualError, TemplateEngine};
use uuid::Uuid;

use crate::ai::workflow::effective_project_id;
use crate::auth::{
    authorize_project_access, resolve_project, AuthPrincipal, ProjectRecord, ProjectRole,
};
use crate::bank::scrub_text_with_secret_values;
use crate::error::ServerError;
use crate::gateway::logs::{diagnostics_json, persist_gateway_log, GatewayLogEntry};
use crate::gateway::{
    self, AiGatewayAttribution, BoxBody, GatewayApiEntry, GatewayProjectData,
    TemplateRequestContext,
};
use crate::state::AppState;

const MAX_TRY_RESPONSE_BYTES: usize = 256 * 1024;
const SSE_MAX_FRAMES: usize = 50;
const SSE_TIMEOUT: Duration = Duration::from_secs(10);
const WS_MAX_FRAMES: usize = 20;
const WS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
struct WsInboundMessage {
    frame_type: String,
    payload: String,
}

fn validation_error(message_zh: impl Into<String>, message_en: impl Into<String>) -> ServerError {
    ServerError::validation_failed(message_zh, message_en)
}

fn parse_api_id(input: &Value) -> Result<Uuid, ServerError> {
    let raw = input
        .get("api_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            validation_error(
                "try_send 步骤缺少有效的 api_id",
                "try_send step requires a valid `api_id`",
            )
        })?;
    Uuid::parse_str(raw).map_err(|_| {
        validation_error(
            "try_send 步骤的 api_id 必须为有效 UUID",
            "try_send step `api_id` must be a valid UUID",
        )
    })
}

fn parse_string_map(input: &Value, field: &str) -> Result<BTreeMap<String, String>, ServerError> {
    match input.get(field) {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(map)) => {
            let mut out = BTreeMap::new();
            for (key, value) in map {
                let rendered = match value {
                    Value::String(text) => text.clone(),
                    Value::Number(number) => number.to_string(),
                    Value::Bool(flag) => flag.to_string(),
                    Value::Null => String::new(),
                    _ => {
                        return Err(validation_error(
                            format!("try_send 的 {field}.{key} 必须为标量值"),
                            format!("try_send `{field}.{key}` must be a scalar value"),
                        ));
                    }
                };
                out.insert(key.clone(), rendered);
            }
            Ok(out)
        }
        Some(_) => Err(validation_error(
            format!("try_send 的 {field} 必须为 JSON 对象"),
            format!("try_send `{field}` must be a JSON object"),
        )),
    }
}

fn body_bytes_from_input(input: &Value) -> Result<Vec<u8>, ServerError> {
    match input.get("body") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(text.as_bytes().to_vec()),
        Some(value) => serde_json::to_vec(value).map_err(|_| ServerError::internal_error()),
    }
}

fn body_json_from_input(input: &Value) -> Value {
    match input.get("body") {
        None | Some(Value::Null) => json!({}),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                json!({})
            } else {
                serde_json::from_str(trimmed).unwrap_or_else(|_| Value::String(text.clone()))
            }
        }
        Some(value) => value.clone(),
    }
}

fn ensure_header(headers: &mut BTreeMap<String, String>, name: &str, value: &str) {
    headers.retain(|key, _| !key.eq_ignore_ascii_case(name));
    headers.insert(name.to_ascii_lowercase(), value.to_string());
}

const SIMMOCK_USER_AGENT: &str = "SimMock";

fn ensure_default_header(headers: &mut BTreeMap<String, String>, name: &str, value: &str) {
    if !headers.keys().any(|key| key.eq_ignore_ascii_case(name)) {
        headers.insert(name.to_ascii_lowercase(), value.to_string());
    }
}

/// Removes Postman-specific headers (e.g. `postman-token`) and normalizes PostmanRuntime UA to `SimMock`.
fn sanitize_try_headers(headers: &mut BTreeMap<String, String>) {
    headers.retain(|key, _| !key.to_ascii_lowercase().contains("postman"));
    for (key, value) in headers.iter_mut() {
        if key.eq_ignore_ascii_case("user-agent") && value.to_ascii_lowercase().contains("postman")
        {
            *value = SIMMOCK_USER_AGENT.to_string();
        }
    }
}

fn normalized_api_path(api_path: &str, input: &Value) -> String {
    let raw = input
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| api_path.trim());
    if raw.is_empty() {
        "/".to_string()
    } else if raw.starts_with('/') {
        raw.to_string()
    } else {
        format!("/{raw}")
    }
}

fn build_mock_uri(
    project_code: &str,
    base_path: &str,
    api_path: &str,
    query: &BTreeMap<String, String>,
) -> String {
    let mut path = api_path.to_string();
    if !base_path.is_empty()
        && path != base_path
        && !path.starts_with(&format!("{base_path}/"))
    {
        path = format!("{}{}", base_path.trim_end_matches('/'), path);
    }
    let mut uri = format!("/mock/{project_code}{path}");
    if !query.is_empty() {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in query {
            serializer.append_pair(key, value);
        }
        uri.push('?');
        uri.push_str(&serializer.finish());
    }
    uri
}

fn build_request_parts(
    method: &str,
    uri: &str,
    headers: &BTreeMap<String, String>,
) -> Result<http::request::Parts, ServerError> {
    let method = Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes()).map_err(|_| {
        validation_error(
            format!("try_send 请求方法 `{method}` 无效"),
            format!("Invalid try_send request method `{method}`"),
        )
    })?;
    let mut builder = http::Request::builder().method(method).uri(uri);
    for (key, value) in headers {
        let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| {
            validation_error(
                format!("try_send 请求头名称 `{key}` 无效"),
                format!("Invalid try_send request header name `{key}`"),
            )
        })?;
        let value = HeaderValue::from_str(value).map_err(|_| {
            validation_error(
                format!("try_send 请求头 `{key}` 的值无效"),
                format!("Invalid try_send request header value for `{key}`"),
            )
        })?;
        builder = builder.header(name, value);
    }
    let request = builder.body(()).map_err(|_| {
        validation_error(
            "try_send 请求 URI 或请求头无效",
            "Invalid try_send request URI or headers",
        )
    })?;
    Ok(request.into_parts().0)
}

fn response_headers_to_map(headers: &http::HeaderMap) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (name, value) in headers {
        if let Ok(text) = value.to_str() {
            out.insert(name.as_str().to_ascii_lowercase(), text.to_string());
        }
    }
    out
}

async fn collect_body_limited(mut body: BoxBody, limit: usize) -> String {
    let mut out = Vec::new();
    while let Some(Ok(frame)) = body.frame().await {
        let Some(chunk) = frame.data_ref() else {
            continue;
        };
        let remaining = limit.saturating_sub(out.len());
        if chunk.len() > remaining {
            out.extend_from_slice(&chunk[..remaining]);
            break;
        }
        out.extend_from_slice(chunk);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn elapsed_ms_i64(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

fn default_method(api: &GatewayApiEntry, fallback: &str) -> String {
    let trimmed = api.spec.method.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

async fn resolve_authorized_project(
    state: &AppState,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    input: &Value,
    api_id: Uuid,
) -> Result<ProjectRecord, ServerError> {
    let effective_pid = effective_project_id(project_id, input);
    let pid = match effective_pid {
        Some(pid) => pid,
        None => sqlx::query_scalar::<_, Uuid>(
            "SELECT project_id FROM simmock_apis WHERE id = $1",
        )
        .bind(api_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("目标接口不存在", "Target API not found"))?,
    };
    let project = resolve_project(&state.pool, &pid.to_string()).await?;
    authorize_project_access(&state.pool, principal, &project, ProjectRole::Viewer).await?;
    Ok(project)
}

async fn load_api_entry(
    state: &AppState,
    project: &ProjectRecord,
    api_id: Uuid,
) -> Result<(Arc<GatewayProjectData>, GatewayApiEntry), ServerError> {
    let entry = gateway::load_cached_gateway_project(state, &project.code)
        .await?
        .ok_or_else(|| {
            ServerError::not_found("Mock 项目不存在或已禁用", "Mock project not found or disabled")
        })?;
    let data = Arc::clone(&entry.data);
    let api_entry = data
        .apis
        .iter()
        .find(|api| api.id == api_id)
        .cloned()
        .ok_or_else(|| {
            ServerError::not_found(
                "目标接口不存在或不属于该项目",
                "Target API does not exist in this project",
            )
        })?;
    Ok((data, api_entry))
}

/// Executes an approved `try_send` workflow step in-process against local gateway logic.
///
/// `ai_step_id` / `ai_actor` attribution is attached to every produced request log and is never
/// read from untrusted external headers.
pub async fn execute_try_send_step(
    state: &AppState,
    principal: &AuthPrincipal,
    project_id: Option<Uuid>,
    step_id: Uuid,
    input: &Value,
) -> Result<Value, ServerError> {
    let api_id = parse_api_id(input)?;
    let project = resolve_authorized_project(state, principal, project_id, input, api_id).await?;
    let (data, api_entry) = load_api_entry(state, &project, api_id).await?;
    let attribution = AiGatewayAttribution {
        step_id,
        actor: principal.actor_label(),
    };
    let mut headers = parse_string_map(input, "headers")?;
    sanitize_try_headers(&mut headers);
    let query = parse_string_map(input, "query")?;

    match api_entry.spec.protocol {
        ProtocolKind::Http | ProtocolKind::Graphql => {
            Box::pin(execute_http_like(
                state,
                &project,
                &data,
                &api_entry,
                input,
                headers,
                query,
                attribution,
            ))
            .await
        }
        ProtocolKind::Sse => {
            Box::pin(execute_sse(
                state,
                &project,
                &data,
                &api_entry,
                input,
                headers,
                query,
                attribution,
            ))
            .await
        }
        ProtocolKind::Websocket => {
            Box::pin(execute_websocket(
                state,
                &data,
                &api_entry,
                input,
                headers,
                query,
                attribution,
            ))
            .await
        }
        ProtocolKind::Grpc => {
            Box::pin(execute_grpc(
                state,
                &data,
                &api_entry,
                api_id,
                input,
                headers,
                query,
                attribution,
            ))
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_http_like(
    state: &AppState,
    project: &ProjectRecord,
    data: &GatewayProjectData,
    api_entry: &GatewayApiEntry,
    input: &Value,
    mut headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    attribution: AiGatewayAttribution,
) -> Result<Value, ServerError> {
    let is_graphql = api_entry.spec.protocol == ProtocolKind::Graphql;
    let fallback_method = if is_graphql { "POST" } else { "GET" };
    let method = default_method(api_entry, fallback_method);
    if is_graphql {
        ensure_default_header(&mut headers, "content-type", "application/json");
    }
    ensure_default_header(&mut headers, "user-agent", SIMMOCK_USER_AGENT);
    let api_path = normalized_api_path(&api_entry.spec.path, input);
    let uri = build_mock_uri(
        &project.code,
        &data.normalized_base_path,
        &api_path,
        &query,
    );
    let parts = build_request_parts(&method, &uri, &headers)?;
    let body = body_bytes_from_input(input)?;
    let request_id = format!("ai_try_{}", Uuid::new_v4().simple());
    let started = Instant::now();
    let response = Box::pin(gateway::handle_gateway_request_with_attribution(
        state.clone(),
        None,
        parts,
        Bytes::from(body),
        None,
        request_id,
        Some(attribution),
    ))
    .await;
    let status_code = response.status().as_u16();
    let response_headers = response_headers_to_map(response.headers());
    let response_body = collect_body_limited(response.into_body(), MAX_TRY_RESPONSE_BYTES).await;
    let protocol = if is_graphql { "graphql" } else { "http" };
    Ok(json!({
        "protocol": protocol,
        "status_code": status_code,
        "headers": response_headers,
        "body": response_body,
        "latency_ms": elapsed_ms_i64(started),
        "api_id": api_entry.id,
    }))
}

fn sse_event_to_json(event: simmock_runner::SseReceivedEvent) -> Value {
    json!({
        "event": event.event.unwrap_or_else(|| "message".to_string()),
        "id": event.id,
        "data": event.data,
    })
}

#[allow(clippy::too_many_arguments)]
async fn execute_sse(
    state: &AppState,
    project: &ProjectRecord,
    data: &GatewayProjectData,
    api_entry: &GatewayApiEntry,
    input: &Value,
    mut headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    attribution: AiGatewayAttribution,
) -> Result<Value, ServerError> {
    let method = default_method(api_entry, "GET");
    ensure_header(&mut headers, "accept", "text/event-stream");
    ensure_default_header(&mut headers, "user-agent", SIMMOCK_USER_AGENT);
    let api_path = normalized_api_path(&api_entry.spec.path, input);
    let uri = build_mock_uri(
        &project.code,
        &data.normalized_base_path,
        &api_path,
        &query,
    );
    let parts = build_request_parts(&method, &uri, &headers)?;
    let body = body_bytes_from_input(input)?;
    let request_id = format!("ai_try_{}", Uuid::new_v4().simple());
    let response = Box::pin(gateway::handle_gateway_request_with_attribution(
        state.clone(),
        None,
        parts,
        Bytes::from(body),
        None,
        request_id,
        Some(attribution),
    ))
    .await;
    let status_code = response.status().as_u16();
    let mut body = response.into_body();
    let mut parser = SseEventParser::new();
    let mut frames: Vec<Value> = Vec::new();
    let mut truncated = false;
    let deadline = tokio::time::Instant::now() + SSE_TIMEOUT;
    let mut done = false;

    while !done {
        if frames.len() >= SSE_MAX_FRAMES {
            truncated = true;
            break;
        }
        match tokio::time::timeout_at(deadline, body.frame()).await {
            Err(_) => {
                truncated = true;
                break;
            }
            Ok(None) => {
                for event in parser.finish() {
                    if frames.len() >= SSE_MAX_FRAMES {
                        truncated = true;
                        break;
                    }
                    frames.push(sse_event_to_json(event));
                }
                break;
            }
            Ok(Some(Ok(frame))) => {
                if let Some(chunk) = frame.data_ref() {
                    for event in parser.feed(chunk) {
                        if frames.len() >= SSE_MAX_FRAMES {
                            truncated = true;
                            done = true;
                            break;
                        }
                        frames.push(sse_event_to_json(event));
                    }
                }
            }
            Ok(Some(Err(_))) => break,
        }
    }

    let frame_count = frames.len();
    Ok(json!({
        "protocol": "sse",
        "status_code": status_code,
        "frames": frames,
        "frame_count": frame_count,
        "truncated": truncated,
        "api_id": api_entry.id,
    }))
}

fn ws_frame_type_label(frame_type: WsFrameType) -> String {
    match frame_type {
        WsFrameType::Text => "text".to_string(),
        WsFrameType::Binary => "binary".to_string(),
    }
}

fn parse_ws_messages(input: &Value) -> Result<Vec<WsInboundMessage>, ServerError> {
    let Some(raw) = input.get("ws_messages") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = raw.as_array() else {
        return Err(validation_error(
            "try_send 的 ws_messages 必须为数组",
            "try_send `ws_messages` must be an array",
        ));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::String(text) => out.push(WsInboundMessage {
                frame_type: "text".to_string(),
                payload: text.clone(),
            }),
            Value::Object(map) => {
                let payload = map
                    .get("payload")
                    .or_else(|| map.get("text"))
                    .or_else(|| map.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| Value::Object(map.clone()).to_string());
                let frame_type = map
                    .get("frame_type")
                    .and_then(Value::as_str)
                    .map(|raw| raw.trim().to_ascii_lowercase())
                    .filter(|raw| raw == "text" || raw == "binary")
                    .unwrap_or_else(|| "text".to_string());
                out.push(WsInboundMessage {
                    frame_type,
                    payload,
                });
            }
            _ => {
                return Err(validation_error(
                    "try_send 的 ws_messages 每项必须为字符串或对象",
                    "Each try_send `ws_messages` entry must be a string or object",
                ));
            }
        }
    }
    Ok(out)
}

async fn render_template_text(
    state: &AppState,
    template: &str,
    ctx: &Value,
    locale: Option<&str>,
    secret_values: &[String],
    err_locale: simmock_template::ErrorLocale,
) -> String {
    if !template.contains("${") {
        return scrub_text_with_secret_values(template, secret_values);
    }
    let policy = Arc::clone(&state.outbound_policy);
    let semaphore = Arc::clone(&state.template_render_semaphore);
    let locale_owned = locale.map(str::to_string);
    let template_owned = template.to_string();
    let ctx_owned = ctx.clone();
    let rendered = tokio::time::timeout(Duration::from_secs(5), async move {
        let Ok(_permit) = semaphore.acquire_owned().await else {
            return Err(BilingualError::new(
                "gateway.template_busy",
                "模板渲染并发槽位已满，请稍后重试",
                "Template rendering concurrency limit reached; retry later",
            ));
        };
        tokio::task::spawn_blocking(move || {
            let mut engine: TemplateEngine =
                gateway::build_template_engine(locale_owned.as_deref(), policy);
            engine.render_text(&template_owned, &ctx_owned)
        })
        .await
        .map_err(|err| {
            BilingualError::new(
                "gateway.template_failed",
                format!("模板渲染任务异常: {err}"),
                format!("Template rendering task failed: {err}"),
            )
        })?
    })
    .await;
    match rendered {
        Ok(Ok(text)) => scrub_text_with_secret_values(&text, secret_values),
        Ok(Err(err)) => {
            let safe = gateway::scrub_bilingual_error(err, secret_values);
            gateway::gateway_error_json(gateway::gateway_error_status(&safe), &safe, err_locale)
        }
        Err(_) => {
            let err = BilingualError::new(
                "gateway.template_timeout",
                "模板渲染超时",
                "Template rendering timed out",
            );
            gateway::gateway_error_json(504, &err, err_locale)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_websocket(
    state: &AppState,
    data: &GatewayProjectData,
    api_entry: &GatewayApiEntry,
    input: &Value,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    attribution: AiGatewayAttribution,
) -> Result<Value, ServerError> {
    let started = Instant::now();
    let method = default_method(api_entry, "GET");
    let raw_path = normalized_api_path(&api_entry.spec.path, input);
    let effective_candidate = gateway::strip_base_path(&data.normalized_base_path, &raw_path)
        .unwrap_or_else(|| raw_path.clone());
    let Some((effective_path, route_match)) =
        gateway::match_protocol_table(&data.ws_table, &method, Some(&effective_candidate))
    else {
        return Err(ServerError::not_found(
            "未匹配到对应的 WebSocket Mock 路由",
            "No matching WebSocket mock route found",
        ));
    };
    let vars = gateway::clone_project_vars(data);
    let match_req = MatchRequest {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: route_match.path_params.clone(),
        vars: vars.clone(),
        ..MatchRequest::default()
    };
    let example_entry = gateway::select_stub_example(api_entry, &match_req).ok_or_else(|| {
        ServerError::not_found(
            "未匹配到对应的 WebSocket 响应示例桩",
            "No matching WebSocket stub example found",
        )
    })?;
    let stub = &example_entry.stub;
    let template_ctx = gateway::build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: route_match.path_params.clone(),
        metadata: headers.clone(),
        env: data.env_vars.clone(),
        vars,
        ..TemplateRequestContext::default()
    });
    let ws_rules = stub
        .ws_rules
        .clone()
        .unwrap_or_else(|| simmock_protocol::WsRulesSpec {
            on_connect: Vec::new(),
            on_message: Vec::new(),
            interval_push: None,
        });
    let inbound_messages = parse_ws_messages(input)?;
    let faker_locale = gateway::non_empty_owned(&data.project.faker_locale);
    let mut frames: Vec<Value> = Vec::new();
    let mut truncated = false;
    let deadline = tokio::time::Instant::now() + WS_TIMEOUT;

    for frame in &ws_rules.on_connect {
        if frames.len() >= WS_MAX_FRAMES || tokio::time::Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let err_locale = simmock_template::resolve_error_locale_from_headers(&headers);
        let rendered = render_template_text(
            state,
            &frame.payload,
            &template_ctx,
            faker_locale.as_deref(),
            &data.secret_values,
            err_locale,
        )
        .await;
        frames.push(json!({
            "frame_type": ws_frame_type_label(frame.frame_type),
            "payload": rendered,
            "origin": "on_connect"
        }));
    }

    let mut stop_messages = false;
    for (message_index, inbound) in inbound_messages.iter().enumerate() {
        if stop_messages {
            break;
        }
        if frames.len() >= WS_MAX_FRAMES || tokio::time::Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let parsed_json = serde_json::from_str::<Value>(&inbound.payload).ok();
        let mut message_ctx = template_ctx.clone();
        if let Value::Object(map) = &mut message_ctx {
            map.insert(
                "message".to_string(),
                json!({
                    "frame_type": inbound.frame_type,
                    "payload": inbound.payload,
                    "text": inbound.payload,
                    "json": parsed_json
                }),
            );
        }
        let inbound_frame = WsFrameMessage {
            frame_type: inbound.frame_type.clone(),
            payload: inbound.payload.clone(),
        };
        for rule in &ws_rules.on_message {
            if stop_messages {
                break;
            }
            let replies: Vec<WsFrameMessage> = rule
                .replies
                .iter()
                .map(|reply| WsFrameMessage {
                    frame_type: ws_frame_type_label(reply.frame_type),
                    payload: reply.payload.clone(),
                })
                .collect();
            let eval_config = WsRulesConfig {
                on_connect: Vec::new(),
                on_message: vec![WsMessageRule {
                    match_operator: rule.match_operator,
                    match_value: rule.match_value.clone(),
                    replies,
                }],
            };
            let evaluated = evaluate_ws_message(&eval_config, Some(&inbound_frame));
            if !evaluated.matched {
                continue;
            }
            let delay_ms = rule.reply_delay_ms.min(gateway::MAX_GATEWAY_DELAY_MS);
            if delay_ms > 0 {
                let wake_at = tokio::time::Instant::now() + Duration::from_millis(delay_ms);
                if wake_at >= deadline {
                    truncated = true;
                    stop_messages = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            for reply in evaluated.replies {
                if frames.len() >= WS_MAX_FRAMES || tokio::time::Instant::now() >= deadline {
                    truncated = true;
                    stop_messages = true;
                    break;
                }
                let err_locale = simmock_template::resolve_error_locale_from_headers(&headers);
                let rendered = render_template_text(
                    state,
                    &reply.payload,
                    &message_ctx,
                    faker_locale.as_deref(),
                    &data.secret_values,
                    err_locale,
                )
                .await;
                frames.push(json!({
                    "frame_type": reply.frame_type,
                    "payload": rendered,
                    "origin": "on_message",
                    "reply_to": message_index
                }));
            }
        }
    }

    let elapsed = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let inbound_preview: Vec<Value> = inbound_messages
        .iter()
        .map(|message| {
            json!({
                "frame_type": message.frame_type,
                "payload": message.payload
            })
        })
        .collect();
    let request_body = if inbound_preview.is_empty() {
        None
    } else {
        serde_json::to_string(&inbound_preview).ok()
    };
    let response_body = serde_json::to_string(&frames).ok();
    let frame_count = frames.len();
    let matched_example = stub.name.clone();
    let log_entry = GatewayLogEntry {
        project_id: Some(data.project.id),
        api_id: Some(api_entry.id),
        example_id: Some(example_entry.id),
        protocol: "websocket".to_string(),
        api_name: Some(api_entry.spec.name.clone()),
        example_name: Some(matched_example.clone()),
        request_method: Some(method),
        request_path: Some(effective_path),
        request_headers: headers,
        request_query: query,
        request_body,
        response_status: Some(101),
        response_headers: BTreeMap::new(),
        response_body,
        response_body_raw: None,
        match_diagnostics: Some(diagnostics_json("stub", Some("ai_try_send"))),
        latency_ms: Some(i32::try_from(elapsed).unwrap_or(i32::MAX)),
        delay_ms: Some(0),
        total_ms: Some(i32::try_from(elapsed).unwrap_or(i32::MAX)),
        client_ip: None,
        matched_rule: Some("stub".to_string()),
        steps_detail: None,
        ai_step_id: None,
        ai_actor: None,
    }
    .with_ai_attribution(Some(&attribution));
    persist_gateway_log(state, log_entry, &data.secret_values).await;

    Ok(json!({
        "protocol": "websocket",
        "matched_example": matched_example,
        "frames": frames,
        "frame_count": frame_count,
        "truncated": truncated,
        "api_id": api_entry.id,
    }))
}

fn proto_source_present(data: &GatewayProjectData, candidate: &str) -> bool {
    let candidate = candidate.trim().trim_start_matches('/');
    if candidate.is_empty() {
        return false;
    }
    data.proto_sources.keys().any(|key| {
        let trimmed = key.trim().trim_start_matches('/');
        trimmed == candidate
            || trimmed.rsplit('/').next() == Some(candidate)
            || candidate.rsplit('/').next() == trimmed.rsplit('/').next()
    })
}

fn is_sensitive_header_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "authorization"
        || lower == "proxy-authorization"
        || lower == "cookie"
        || lower == "x-mock-token"
        || lower == "host"
        || lower == "x-simmock-project"
        || lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("api-key")
}

fn shell_single_quote(value: &str) -> String {
    let quote = char::from(0x27_u8);
    let escaped = value.replace(quote, &format!("{quote}\\{quote}{quote}"));
    format!("{quote}{escaped}{quote}")
}

#[allow(clippy::too_many_arguments)]
fn build_grpcurl_command(
    project_code: &str,
    default_port: i32,
    proto_name: &str,
    full_method: &str,
    headers: &BTreeMap<String, String>,
    input: &Value,
    body_json: &Value,
    secret_values: &[String],
) -> String {
    let mut parts: Vec<String> = vec!["grpcurl".to_string(), "-plaintext".to_string()];
    let proto_name = proto_name.trim();
    if !proto_name.is_empty() {
        parts.push(format!("-proto {}", shell_single_quote(proto_name)));
    }
    parts.push(format!(
        "-H {}",
        shell_single_quote(&format!("x-simmock-project: {}", project_code.trim()))
    ));
    for (key, value) in headers {
        if is_sensitive_header_name(key) {
            continue;
        }
        let scrubbed = scrub_text_with_secret_values(value, secret_values);
        parts.push(format!(
            "-H {}",
            shell_single_quote(&format!("{key}: {scrubbed}"))
        ));
    }
    let body_text = match input.get("body") {
        Some(Value::String(text)) if !text.trim().is_empty() => text.trim().to_string(),
        Some(Value::Null) | None => {
            serde_json::to_string(body_json).unwrap_or_else(|_| "{}".to_string())
        }
        Some(value) => serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string()),
    };
    parts.push(format!("-d {}", shell_single_quote(&body_text)));
    let port = if default_port > 0 {
        default_port
    } else {
        8000
    };
    parts.push(shell_single_quote(&format!("127.0.0.1:{port}")));
    parts.push(shell_single_quote(full_method.trim_start_matches('/')));
    scrub_text_with_secret_values(&parts.join(" "), secret_values)
}

#[allow(clippy::too_many_arguments)]
async fn execute_grpc(
    state: &AppState,
    data: &GatewayProjectData,
    api_entry: &GatewayApiEntry,
    api_id: Uuid,
    input: &Value,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    attribution: AiGatewayAttribution,
) -> Result<Value, ServerError> {
    let method = default_method(api_entry, "POST");
    let normalized_path = gateway::grpc_api_normalized_path(&api_entry.spec);
    let request_body_json = body_json_from_input(input);
    let grpc_spec = api_entry.spec.grpc.as_ref();
    let call_type = grpc_spec.map_or(GrpcCallType::Unary, |spec| spec.call_type);
    let grpc_path = if normalized_path.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", normalized_path.trim_start_matches('/'))
    };
    let grpc_req = GrpcRequest {
        path: grpc_path.clone(),
        metadata: headers.clone(),
        body_json: Some(request_body_json.clone()),
    };
    let matched_entry = gateway::grpc::select_grpc_stub(api_entry, &grpc_req, call_type);
    let matched_example = matched_entry.map(|entry| entry.stub.name.clone());
    let status_code = matched_entry.map_or(404_i32, |entry| i32::from(entry.stub.status_code));

    let mut proto_ready = false;
    let mut proto_name = grpc_spec
        .map(|spec| spec.proto_asset_key.trim().to_string())
        .unwrap_or_default();
    let mut full_method = grpc_spec
        .filter(|spec| {
            !spec.service.trim().is_empty() && !spec.method_name.trim().is_empty()
        })
        .map(|spec| format!("{}/{}", spec.service.trim(), spec.method_name.trim()))
        .unwrap_or_else(|| normalized_path.trim_start_matches('/').to_string());
    if full_method.is_empty() {
        full_method = "pkg.Service/Method".to_string();
    }
    if let Some(spec) = grpc_spec {
        let spec_valid = !spec.proto_asset_key.trim().is_empty()
            && !spec.service.trim().is_empty()
            && !spec.method_name.trim().is_empty();
        if spec_valid {
            let key = spec.proto_asset_key.trim();
            let asset_row: Option<(String, String)> = sqlx::query_as(
                "SELECT asset_key, filename FROM simmock_assets
                 WHERE project_id = $1 AND kind = 'proto'
                   AND (asset_key = $2 OR filename = $2 OR name = $2)
                 ORDER BY created_at ASC LIMIT 1",
            )
            .bind(data.project.id)
            .bind(key)
            .fetch_optional(&state.pool)
            .await?;
            let mut asset_present = proto_source_present(data, key);
            if let Some((asset_key, filename)) = asset_row {
                if !filename.trim().is_empty() {
                    proto_name = filename.clone();
                }
                asset_present = asset_present
                    || proto_source_present(data, &asset_key)
                    || proto_source_present(data, &filename);
            }
            let registry_ready = match gateway::get_or_compile_proto_registry(state, data).await {
                Ok(Some(registry)) => registry.resolve_method(&full_method, None).is_ok(),
                _ => false,
            };
            proto_ready = asset_present && registry_ready;
        }
    }

    let mut response_preview = String::new();
    if let Some(entry) = matched_entry {
        let vars = gateway::clone_project_vars(data);
        let faker_locale = gateway::non_empty_owned(&data.project.faker_locale);
        let rendered_values = gateway::grpc::render_grpc_response_messages(
            &entry.stub,
            call_type,
            &method,
            &grpc_path,
            &headers,
            None,
            &[],
            Some(&request_body_json),
            &data.env_vars,
            &vars,
            faker_locale,
            Arc::clone(&state.outbound_policy),
            Arc::clone(&state.template_render_semaphore),
        )
        .await
        .map_err(|err| validation_error(err.zh, err.en))?;
        response_preview = if rendered_values.len() == 1 {
            serde_json::to_string(&rendered_values[0])
        } else {
            serde_json::to_string(&rendered_values)
        }
        .unwrap_or_default();
    }

    let grpcurl_command = build_grpcurl_command(
        &data.project.code,
        data.project.default_port,
        &proto_name,
        &full_method,
        &headers,
        input,
        &request_body_json,
        &data.secret_values,
    );

    let started = Instant::now();
    let mut response_headers = matched_entry
        .map(|entry| entry.stub.response_headers.clone())
        .unwrap_or_default();
    response_headers.insert("content-type".to_string(), "application/grpc".to_string());
    let elapsed = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let log_entry = GatewayLogEntry {
        project_id: Some(data.project.id),
        api_id: Some(api_entry.id),
        example_id: matched_entry.map(|entry| entry.id),
        protocol: "grpc".to_string(),
        api_name: Some(api_entry.spec.name.clone()),
        example_name: matched_example.clone(),
        request_method: Some(method.clone()),
        request_path: Some(grpc_path),
        request_headers: headers,
        request_query: query,
        request_body: Some(
            serde_json::to_string(&request_body_json).unwrap_or_else(|_| "{}".to_string()),
        ),
        response_status: Some(status_code),
        response_headers,
        response_body: Some(response_preview.clone()),
        response_body_raw: matched_entry.map(|entry| entry.stub.response_body.clone()),
        match_diagnostics: Some(diagnostics_json(
            "ai_try_send_dry_run",
            Some(&format!("proto_ready:{proto_ready}")),
        )),
        latency_ms: Some(i32::try_from(elapsed).unwrap_or(i32::MAX)),
        delay_ms: Some(0),
        total_ms: Some(i32::try_from(elapsed).unwrap_or(i32::MAX)),
        client_ip: None,
        matched_rule: Some("ai_try_send".to_string()),
        steps_detail: None,
        ai_step_id: None,
        ai_actor: None,
    }
    .with_ai_attribution(Some(&attribution));
    persist_gateway_log(state, log_entry, &data.secret_values).await;

    Ok(json!({
        "protocol": "grpc",
        "proto_ready": proto_ready,
        "grpcurl_command": grpcurl_command,
        "matched_example": matched_example,
        "status_code": status_code,
        "response_preview": response_preview,
        "api_id": api_id,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_try_headers_removes_postman_keys_and_normalizes_ua() {
        let mut headers = BTreeMap::from([
            ("postman-token".to_string(), "[REDACTED]".to_string()),
            ("Postman-Token".to_string(), "abc".to_string()),
            ("x-postman-interceptor-id".to_string(), "1".to_string()),
            ("user-agent".to_string(), "PostmanRuntime/7.53.0".to_string()),
            ("x-trace".to_string(), "trace-1".to_string()),
        ]);

        sanitize_try_headers(&mut headers);

        assert!(!headers.contains_key("postman-token"));
        assert!(!headers.contains_key("Postman-Token"));
        assert!(!headers.contains_key("x-postman-interceptor-id"));
        assert_eq!(headers.get("user-agent").map(String::as_str), Some("SimMock"));
        assert_eq!(headers.get("x-trace").map(String::as_str), Some("trace-1"));
    }

    #[test]
    fn sanitize_try_headers_preserves_custom_user_agent_and_sets_default() {
        let mut headers = BTreeMap::from([("User-Agent".to_string(), "MyApp/1.0".to_string())]);
        sanitize_try_headers(&mut headers);
        ensure_default_header(&mut headers, "user-agent", SIMMOCK_USER_AGENT);
        assert_eq!(headers.get("User-Agent").map(String::as_str), Some("MyApp/1.0"));
        assert!(!headers.contains_key("user-agent"));

        let mut empty = BTreeMap::new();
        sanitize_try_headers(&mut empty);
        ensure_default_header(&mut empty, "user-agent", SIMMOCK_USER_AGENT);
        assert_eq!(empty.get("user-agent").map(String::as_str), Some("SimMock"));
    }
}
