use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Response, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, Full, StreamBody};
use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use serde_json::{json, Value};
use simmock_matcher::{lookup_case_insensitive, match_grpc, GrpcRequest, GrpcStubRule, StubCandidate};
use simmock_protocol::{ExampleStub, GrpcCallType};
use simmock_runner::{decode_grpc_frames, encode_grpc_frame, grpc_status_code};
use simmock_template::{BilingualError, OutboundPolicy};
use uuid::Uuid;

use crate::bank::{scrub_json_string_values_preserving_keys, scrub_text_with_secret_values};
use crate::state::AppState;

use super::logs::{diagnostics_json, persist_gateway_log, GatewayLogEntry};
use super::{
    AiGatewayAttribution, attach_request_id_box, build_template_context, compute_delay_ms_capped, elapsed_ms_i32,
    execute_gateway_steps, execute_post_steps_isolated, get_or_compile_proto_registry,
    gateway_error_status,
    grpc_api_normalized_path, clone_project_vars, merge_headers, non_empty_owned,
    render_json_value_async, render_response_headers_async, resolve_request_env_vars,
    scrub_bilingual_error,
    scrub_headers_map, BoxBody, GatewayApiEntry, GatewayExampleEntry, GatewayProjectData,
    TemplateRequestContext,
};

const GRPC_MESSAGE_ENCODE_SET: &AsciiSet = &CONTROLS.add(b'%').add(b'\r').add(b'\n');

#[allow(clippy::too_many_arguments)]
pub async fn handle_grpc_request(
    state: AppState,
    data: Arc<GatewayProjectData>,
    method: String,
    raw_path: String,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    body_bytes: Bytes,
    client_ip: Option<String>,
    request_id: String,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> Response<BoxBody> {
    let raw_frames = match decode_grpc_frames(&body_bytes) {
        Ok(frames) => frames,
        Err(err) => {
            return finish_grpc_error(
                &state,
                &data,
                method,
                raw_path,
                headers,
                query,
                None,
                None,
                13,
                &err.en,
                String::new(),
                client_ip,
                &request_id,
                started_at,
                ai_attribution,
            )
            .await;
        }
    };

    let normalized_req_path = raw_path.trim().trim_start_matches('/');
    let matched_api = data.grpc_apis.iter().find_map(|&idx| {
        let entry = &data.apis[idx];
        if grpc_api_normalized_path(&entry.spec) == normalized_req_path {
            Some(entry)
        } else {
            None
        }
    });

    let Some(api_entry) = matched_api else {
        return finish_grpc_error(
            &state,
            &data,
            method,
            raw_path,
            headers,
            query,
            None,
            None,
            5,
            "gRPC method not found",
            String::new(),
            client_ip,
            &request_id,
            started_at,
            ai_attribution,
        )
        .await;
    };

    let registry = match get_or_compile_proto_registry(&state, &data).await {
        Ok(Some(reg)) => reg,
        Ok(None) => {
            return finish_grpc_error(
                &state,
                &data,
                method,
                raw_path,
                headers,
                query,
                Some(api_entry),
                None,
                13,
                "no compiled .proto descriptor registry configured for project",
                String::new(),
                client_ip,
                &request_id,
                started_at,
                ai_attribution,
            )
            .await;
        }
        Err(err) => {
            return finish_grpc_error(
                &state,
                &data,
                method,
                raw_path,
                headers,
                query,
                Some(api_entry),
                None,
                13,
                &err.en,
                String::new(),
                client_ip,
                &request_id,
                started_at,
                ai_attribution,
            )
            .await;
        }
    };

    let method_desc = match registry.resolve_method(&raw_path, None) {
        Ok(desc) => desc,
        Err(err) => {
            return finish_grpc_error(
                &state,
                &data,
                method,
                raw_path,
                headers,
                query,
                Some(api_entry),
                None,
                5,
                &err.en,
                String::new(),
                client_ip,
                &request_id,
                started_at,
                ai_attribution,
            )
            .await;
        }
    };

    let input_desc = method_desc.input();
    let output_desc = method_desc.output();
    let mut decoded_frames = Vec::with_capacity(raw_frames.len());
    for frame in &raw_frames {
        match registry.decode_protobuf_to_json(&input_desc, frame) {
            Ok(val) => decoded_frames.push(val),
            Err(err) => {
                return finish_grpc_error(
                    &state,
                    &data,
                    method,
                    raw_path,
                    headers,
                    query,
                    Some(api_entry),
                    None,
                    13,
                    &err.en,
                    String::new(),
                    client_ip,
                    &request_id,
                    started_at,
                    ai_attribution,
                )
                .await;
            }
        }
    }

    let request_body_json = match decoded_frames.len() {
        0 => Some(json!({})),
        1 => Some(decoded_frames[0].clone()),
        _ => Some(Value::Array(decoded_frames.clone())),
    };
    let request_preview = request_body_json
        .as_ref()
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_default();

    let call_type = api_entry.spec.grpc.as_ref().map_or_else(
        || match (
            method_desc.is_client_streaming(),
            method_desc.is_server_streaming(),
        ) {
            (false, false) => GrpcCallType::Unary,
            (false, true) => GrpcCallType::ServerStreaming,
            (true, false) => GrpcCallType::ClientStreaming,
            (true, true) => GrpcCallType::BidiStreaming,
        },
        |g| g.call_type,
    );

    let grpc_req = GrpcRequest {
        path: raw_path.clone(),
        metadata: headers.clone(),
        body_json: request_body_json.clone(),
    };

    let Some(ex_entry) = select_grpc_stub(api_entry, &grpc_req, call_type) else {
        return finish_grpc_error(
            &state,
            &data,
            method,
            raw_path,
            headers,
            query,
            Some(api_entry),
            None,
            5,
            "no matching gRPC stub example",
            request_preview,
            client_ip,
            &request_id,
            started_at,
            ai_attribution,
        )
        .await;
    };

    let stub = &ex_entry.stub;
    let faker_locale = non_empty_owned(&data.project.faker_locale);
    let mut vars = clone_project_vars(&data);

    let pre_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: raw_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        metadata: headers.clone(),
        body_json: request_body_json.clone(),
        client_ip: client_ip.clone(),
        env: resolve_request_env_vars(&data, &headers).clone(),
        vars: vars.clone(),
        ..TemplateRequestContext::default()
    });
    let mut steps_detail = if !api_entry.spec.pre_steps.is_empty() || !stub.pre_steps.is_empty() {
        match execute_gateway_steps(
            &state,
            data.project.id,
            &api_entry.spec.pre_steps,
            &stub.pre_steps,
            &mut vars,
            &pre_ctx,
            faker_locale.as_deref(),
            Some(&headers),
        )
        .await
        {
            Ok(trace) => Some(Value::Array(trace)),
            Err(err) => {
                let safe_err = scrub_bilingual_error(err, &data.secret_values);
                let grpc_err_code = match gateway_error_status(&safe_err) {
                    403 => 7,  // PERMISSION_DENIED
                    502 => 14, // UNAVAILABLE
                    _ => 13,   // INTERNAL
                };
                return finish_grpc_error(
                    &state,
                    &data,
                    method,
                    raw_path,
                    headers,
                    query,
                    Some(api_entry),
                    Some(ex_entry),
                    grpc_err_code,
                    &safe_err.en,
                    request_preview,
                    client_ip,
                    &request_id,
                    started_at,
                    ai_attribution,
                )
                .await;
            }
        }
    } else {
        None
    };

    let delay_ms = compute_delay_ms_capped(stub);
    if delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }

    let raw_merged_headers = merge_headers(&data.global_headers, &stub.response_headers);
    let mut extra_headers = render_response_headers_async(
        raw_merged_headers,
        build_grpc_template_ctx(
            &method,
            &raw_path,
            &headers,
            client_ip.as_deref(),
            &decoded_frames,
            request_body_json.as_ref(),
            resolve_request_env_vars(&data, &headers),
            &vars,
        ),
        faker_locale.clone(),
        Arc::clone(&state.outbound_policy),
        Arc::clone(&state.template_render_semaphore),
    )
    .await;
    scrub_headers_map(&mut extra_headers, &data.secret_values);

    let grpc_status = lookup_case_insensitive(&extra_headers, "grpc-status")
        .or_else(|| lookup_case_insensitive(&stub.response_headers, "grpc-status"))
        .map_or(0, grpc_status_code);
    let grpc_message = lookup_case_insensitive(&extra_headers, "grpc-message")
        .or_else(|| lookup_case_insensitive(&stub.response_headers, "grpc-message"))
        .map(|msg| scrub_text_with_secret_values(msg, &data.secret_values));

    extra_headers.retain(|k, _| {
        !k.eq_ignore_ascii_case("grpc-status")
            && !k.eq_ignore_ascii_case("grpc-message")
            && !k.eq_ignore_ascii_case("content-type")
            && !k.eq_ignore_ascii_case("content-length")
    });
    extra_headers.insert("content-type".to_owned(), "application/grpc".to_owned());

    let mut encoded_frames: Vec<Bytes> = Vec::new();
    let mut rendered_messages_for_preview: Vec<Value> = Vec::new();

    if !(grpc_status != 0 && stub.response_body.trim().is_empty()) {
        let rendered_values = match render_grpc_response_messages(
            stub,
            call_type,
            &method,
            &raw_path,
            &headers,
            client_ip.as_deref(),
            &decoded_frames,
            request_body_json.as_ref(),
            resolve_request_env_vars(&data, &headers),
            &vars,
            faker_locale.clone(),
            Arc::clone(&state.outbound_policy),
            Arc::clone(&state.template_render_semaphore),
        )
        .await
        {
            Ok(values) => values,
            Err(err) => {
                let safe_err = scrub_bilingual_error(err, &data.secret_values);
                let grpc_err_code = match gateway_error_status(&safe_err) {
                    403 => 7,  // PERMISSION_DENIED
                    502 => 14, // UNAVAILABLE
                    _ => 13,   // INTERNAL
                };
                return finish_grpc_error(
                    &state,
                    &data,
                    method,
                    raw_path,
                    headers,
                    query,
                    Some(api_entry),
                    Some(ex_entry),
                    grpc_err_code,
                    &safe_err.en,
                    request_preview,
                    client_ip,
                    &request_id,
                    started_at,
                    ai_attribution,
                )
                .await;
            }
        };

        for mut val in rendered_values {
            scrub_json_string_values_preserving_keys(&mut val, &data.secret_values);
            match registry.encode_json_to_protobuf(&output_desc, &val) {
                Ok(proto_bytes) => {
                    encoded_frames.push(Bytes::from(encode_grpc_frame(&proto_bytes)));
                    rendered_messages_for_preview.push(val);
                }
                Err(err) => {
                    return finish_grpc_error(
                        &state,
                        &data,
                        method,
                        raw_path,
                        headers,
                        query,
                        Some(api_entry),
                        Some(ex_entry),
                        13,
                        &err.en,
                        request_preview,
                        client_ip,
                        &request_id,
                        started_at,
                        ai_attribution,
                    )
                    .await;
                }
            }
        }
    }

    let response_preview =
        serde_json::to_string(&rendered_messages_for_preview).unwrap_or_default();
    if !api_entry.spec.post_steps.is_empty() {
        execute_post_steps_isolated(
            &state,
            data.project.id,
            &api_entry.spec.post_steps,
            &vars,
            &pre_ctx,
            faker_locale.as_deref(),
            Some(&headers),
            &mut steps_detail,
        )
        .await;
    }
    let total_ms = elapsed_ms_i32(started_at);
    let delay_i32 = i32::try_from(delay_ms).unwrap_or(i32::MAX);

    persist_gateway_log(
        &state,
        GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
            project_id: Some(data.project.id),
            api_id: Some(api_entry.id),
            example_id: Some(ex_entry.id),
            protocol: "grpc".to_string(),
            api_name: Some(api_entry.spec.name.clone()),
            example_name: Some(stub.name.clone()),
            request_method: Some(method),
            request_path: Some(raw_path),
            request_headers: headers,
            request_query: query,
            request_body: Some(request_preview),
            response_status: Some(200),
            response_headers: extra_headers.clone(),
            response_body: Some(response_preview),
            response_body_raw: Some(stub.response_body.clone()),
            match_diagnostics: Some(diagnostics_json(
                "stub",
                Some(&format!("grpc-status:{grpc_status}")),
            )),
            latency_ms: Some(total_ms.saturating_sub(delay_i32)),
            delay_ms: Some(delay_i32),
            total_ms: Some(total_ms),
            client_ip,
            matched_rule: Some("stub".to_string()),
            steps_detail,
        }
            .with_ai_attribution(ai_attribution),
        &data.secret_values,
    )
    .await;

    let mut resp = build_grpc_http2_response(
        encoded_frames,
        &extra_headers,
        grpc_status,
        grpc_message.as_deref(),
    );
    attach_request_id_box(&mut resp, &request_id);
    resp
}

#[allow(clippy::too_many_arguments)]
fn build_grpc_template_ctx(
    method: &str,
    path: &str,
    metadata: &BTreeMap<String, String>,
    client_ip: Option<&str>,
    decoded_frames: &[Value],
    request_body_json: Option<&Value>,
    env_vars: &serde_json::Map<String, Value>,
    vars: &BTreeMap<String, Value>,
) -> Value {
    let mut ctx = build_template_context(&TemplateRequestContext {
        method: method.to_owned(),
        path: path.to_owned(),
        headers: metadata.clone(),
        metadata: metadata.clone(),
        body_json: request_body_json.cloned(),
        client_ip: client_ip.map(str::to_owned),
        env: env_vars.clone(),
        vars: vars.clone(),
        ..TemplateRequestContext::default()
    });
    if let Value::Object(map) = &mut ctx {
        if let Some(Value::Object(req_obj)) = map.get_mut("request") {
            req_obj.insert("messages".to_owned(), Value::Array(decoded_frames.to_vec()));
        }
        if let Some(Value::Object(req_obj)) = map.get_mut("req") {
            req_obj.insert("messages".to_owned(), Value::Array(decoded_frames.to_vec()));
        }
    }
    ctx
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn render_grpc_response_messages(
    stub: &ExampleStub,
    call_type: GrpcCallType,
    method: &str,
    path: &str,
    metadata: &BTreeMap<String, String>,
    client_ip: Option<&str>,
    decoded_frames: &[Value],
    request_body_json: Option<&Value>,
    env_vars: &serde_json::Map<String, Value>,
    vars: &BTreeMap<String, Value>,
    faker_locale: Option<String>,
    outbound_policy: Arc<dyn OutboundPolicy>,
    render_semaphore: Arc<tokio::sync::Semaphore>,
) -> Result<Vec<Value>, BilingualError> {
    let raw_tpl = stub.response_body.trim();
    if raw_tpl.is_empty() {
        return Ok(vec![json!({})]);
    }

    let parsed_is_array = matches!(serde_json::from_str::<Value>(raw_tpl), Ok(Value::Array(_)));
    if call_type == GrpcCallType::BidiStreaming && decoded_frames.len() > 1 && !parsed_is_array {
        let mut results = Vec::with_capacity(decoded_frames.len());
        for (idx, frame_val) in decoded_frames.iter().enumerate() {
            let mut ctx = build_template_context(&TemplateRequestContext {
                method: method.to_owned(),
                path: path.to_owned(),
                headers: metadata.clone(),
                metadata: metadata.clone(),
                body_json: Some(frame_val.clone()),
                client_ip: client_ip.map(str::to_owned),
                env: env_vars.clone(),
                vars: vars.clone(),
                ..TemplateRequestContext::default()
            });
            if let Value::Object(map) = &mut ctx {
                if let Some(Value::Object(req_obj)) = map.get_mut("request") {
                    req_obj.insert(
                        "messages".to_owned(),
                        Value::Array(decoded_frames.to_vec()),
                    );
                    req_obj.insert("frame_index".to_owned(), json!(idx));
                }
                if let Some(Value::Object(req_obj)) = map.get_mut("req") {
                    req_obj.insert(
                        "messages".to_owned(),
                        Value::Array(decoded_frames.to_vec()),
                    );
                    req_obj.insert("frame_index".to_owned(), json!(idx));
                }
            }
            let rendered = render_json_value_async(
                raw_tpl.to_owned(),
                ctx,
                faker_locale.clone(),
                Arc::clone(&outbound_policy),
                Arc::clone(&render_semaphore),
            )
            .await?;
            results.push(rendered);
        }
        return Ok(results);
    }

    let mut ctx = build_template_context(&TemplateRequestContext {
        method: method.to_owned(),
        path: path.to_owned(),
        headers: metadata.clone(),
        metadata: metadata.clone(),
        body_json: request_body_json.cloned(),
        client_ip: client_ip.map(str::to_owned),
        env: env_vars.clone(),
        vars: vars.clone(),
        ..TemplateRequestContext::default()
    });
    if let Value::Object(map) = &mut ctx {
        if let Some(Value::Object(req_obj)) = map.get_mut("request") {
            req_obj.insert(
                "messages".to_owned(),
                Value::Array(decoded_frames.to_vec()),
            );
        }
        if let Some(Value::Object(req_obj)) = map.get_mut("req") {
            req_obj.insert(
                "messages".to_owned(),
                Value::Array(decoded_frames.to_vec()),
            );
        }
    }

    let rendered = render_json_value_async(
        raw_tpl.to_owned(),
        ctx,
        faker_locale,
        outbound_policy,
        render_semaphore,
    )
    .await?;

    match call_type {
        GrpcCallType::ServerStreaming | GrpcCallType::BidiStreaming => match rendered {
            Value::Array(items) => Ok(items),
            single => Ok(vec![single]),
        },
        GrpcCallType::Unary | GrpcCallType::ClientStreaming => Ok(vec![rendered]),
    }
}

pub(crate) fn select_grpc_stub<'a>(
    api: &'a GatewayApiEntry,
    grpc_req: &GrpcRequest,
    call_type: GrpcCallType,
) -> Option<&'a GatewayExampleEntry> {
    if api.examples.is_empty() {
        return None;
    }

    let call_type_str = match call_type {
        GrpcCallType::Unary => "unary",
        GrpcCallType::ServerStreaming => "server_streaming",
        GrpcCallType::ClientStreaming => "client_streaming",
        GrpcCallType::BidiStreaming => "bidi_streaming",
    };

    let mut hits: Vec<(&GatewayExampleEntry, u32)> = Vec::new();
    for entry in &api.examples {
        let ex = &entry.stub;
        let metadata_predicates = StubCandidate::from_maps(
            &ex.name,
            ex.match_mode,
            ex.is_default,
            ex.sort_order,
            (!ex.match_headers.is_empty()).then_some(&ex.match_headers),
            None,
            None,
            None,
        )
        .predicates
        .into_iter()
        .map(|mut rule| {
            if let Some(rest) = rule.target.strip_prefix("header:") {
                rule.target = format!("metadata:{rest}");
            }
            rule
        })
        .collect();

        let body_predicates = StubCandidate::from_maps(
            &ex.name,
            ex.match_mode,
            ex.is_default,
            ex.sort_order,
            None,
            None,
            None,
            (!ex.match_body.is_empty()).then_some(&ex.match_body),
        )
        .predicates;

        let rule = GrpcStubRule {
            path: grpc_api_normalized_path(&api.spec),
            call_type: call_type_str.to_owned(),
            grpc_status: lookup_case_insensitive(&ex.response_headers, "grpc-status")
                .unwrap_or("OK")
                .to_owned(),
            metadata_predicates,
            body_predicates,
            match_mode: ex.match_mode,
        };

        let res = match_grpc(grpc_req, &rule);
        if res.matched {
            let score = if ex.is_default {
                0
            } else {
                res.diagnostics.score
            };
            hits.push((entry, score));
        }
    }

    hits.sort_by(|(a, a_score), (b, b_score)| {
        a.stub
            .is_default
            .cmp(&b.stub.is_default)
            .then_with(|| b_score.cmp(a_score))
            .then_with(|| a.stub.sort_order.cmp(&b.stub.sort_order))
            .then_with(|| a.stub.name.cmp(&b.stub.name))
    });

    hits.into_iter().next().map(|(entry, _)| entry)
}

#[allow(clippy::too_many_arguments)]
async fn finish_grpc_error(
    state: &AppState,
    data: &GatewayProjectData,
    method: String,
    path: String,
    request_headers: BTreeMap<String, String>,
    request_query: BTreeMap<String, String>,
    api_entry: Option<&GatewayApiEntry>,
    ex_entry: Option<&GatewayExampleEntry>,
    grpc_status: u32,
    grpc_message: &str,
    request_preview: String,
    client_ip: Option<String>,
    request_id: &str,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> Response<BoxBody> {
    let mut resp_headers = BTreeMap::new();
    resp_headers.insert("content-type".to_owned(), "application/grpc".to_owned());
    let scrubbed_msg = scrub_text_with_secret_values(grpc_message, &data.secret_values);
    let clean_msg = sanitize_ascii(&scrubbed_msg);
    let total_ms = elapsed_ms_i32(started_at);

    let api_id: Option<Uuid> = api_entry.map(|a| a.id);
    let api_name = api_entry.map(|a| a.spec.name.clone());
    let example_id = ex_entry.map(|e| e.id);
    let example_name = ex_entry.map(|e| e.stub.name.clone());

    persist_gateway_log(
        state,
        GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
            project_id: Some(data.project.id),
            api_id,
            example_id,
            protocol: "grpc".to_string(),
            api_name,
            example_name,
            request_method: Some(method),
            request_path: Some(path),
            request_headers,
            request_query,
            request_body: Some(request_preview),
            response_status: Some(200),
            response_headers: resp_headers.clone(),
            response_body: Some(clean_msg.clone()),
            response_body_raw: None,
            match_diagnostics: Some(diagnostics_json(
                "grpc_error",
                Some(&format!("grpc-status:{grpc_status}")),
            )),
            latency_ms: Some(total_ms),
            delay_ms: Some(0),
            total_ms: Some(total_ms),
            client_ip,
            matched_rule: Some("miss".to_string()),
            steps_detail: None,
        }
            .with_ai_attribution(ai_attribution),
        &data.secret_values,
    )
    .await;

    let mut resp = build_grpc_http2_response(Vec::new(), &resp_headers, grpc_status, Some(&clean_msg));
    attach_request_id_box(&mut resp, request_id);
    resp
}

#[must_use]
pub fn grpc_error_response(grpc_status: u32, grpc_message: &str, request_id: &str) -> Response<BoxBody> {
    let mut headers = BTreeMap::new();
    headers.insert("content-type".to_owned(), "application/grpc".to_owned());
    let clean_msg = sanitize_ascii(grpc_message);
    let mut resp = build_grpc_http2_response(Vec::new(), &headers, grpc_status, Some(&clean_msg));
    attach_request_id_box(&mut resp, request_id);
    resp
}

fn build_grpc_http2_response(
    frames: Vec<Bytes>,
    headers: &BTreeMap<String, String>,
    grpc_status: u32,
    grpc_message: Option<&str>,
) -> Response<BoxBody> {
    let mut items: Vec<Result<Frame<Bytes>, Infallible>> =
        frames.into_iter().map(|b| Ok(Frame::data(b))).collect();

    let mut trailers = HeaderMap::new();
    if let Ok(status_val) = HeaderValue::from_str(&grpc_status.to_string()) {
        trailers.insert(HeaderName::from_static("grpc-status"), status_val);
    }
    if let Some(msg) = grpc_message.filter(|m| !m.is_empty()) {
        let encoded = utf8_percent_encode(msg, GRPC_MESSAGE_ENCODE_SET).to_string();
        if let Ok(msg_val) = HeaderValue::from_str(&encoded) {
            trailers.insert(HeaderName::from_static("grpc-message"), msg_val);
        }
    }
    items.push(Ok(Frame::trailers(trailers)));

    let body = BodyExt::boxed(StreamBody::new(futures_util::stream::iter(items)));
    let mut builder = Response::builder().status(StatusCode::OK);
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }
    builder
        .body(body)
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
}

fn sanitize_ascii(input: &str) -> String {
    input
        .chars()
        .map(|c| if c.is_ascii() { c } else { '?' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use simmock_template::ServerStrictPolicy;

    #[tokio::test]
    async fn bidi_streaming_multiframe_renders_env_and_vars() {
        let stub = ExampleStub {
            name: "bidi-env".to_owned(),
            match_headers: BTreeMap::new(),
            match_query: BTreeMap::new(),
            match_body: BTreeMap::new(),
            match_mode: simmock_matcher::MatchMode::All,
            match_path_params: BTreeMap::new(),
            pre_steps: Vec::new(),
            status_code: 200,
            response_headers: BTreeMap::new(),
            response_body: r#"{"base":"${env.BASE_URL}","tok":"${vars.test.token}","name":"${request.body.name}","idx":"${request.frame_index}"}"#.to_owned(),
            response_format: "json".to_owned(),
            response_delay: 0,
            delay_strategy: "fixed".to_owned(),
            delay_min: 0,
            delay_max: 0,
            asset_delivery: "inline".to_owned(),
            is_recorded: false,
            sort_order: 0,
            is_default: true,
            sse_events: None,
            ws_rules: None,
        };
        let decoded_frames = vec![json!({ "name": "alice" }), json!({ "name": "bob" })];
        let mut env_vars = serde_json::Map::new();
        env_vars.insert("BASE_URL".to_owned(), json!("https://api.example.com"));
        let mut vars = BTreeMap::new();
        vars.insert("test".to_owned(), json!({ "token": "TEST_TOK_111" }));

        let rendered = render_grpc_response_messages(
            &stub,
            GrpcCallType::BidiStreaming,
            "POST",
            "/demo.Greeter/Chat",
            &BTreeMap::new(),
            None,
            &decoded_frames,
            None,
            &env_vars,
            &vars,
            None,
            Arc::new(ServerStrictPolicy::new()),
            Arc::new(tokio::sync::Semaphore::new(4)),
        )
        .await
        .expect("bidi multiframe render must succeed");

        assert_eq!(
            rendered,
            vec![
                json!({
                    "base": "https://api.example.com",
                    "tok": "TEST_TOK_111",
                    "name": "alice",
                    "idx": 0
                }),
                json!({
                    "base": "https://api.example.com",
                    "tok": "TEST_TOK_111",
                    "name": "bob",
                    "idx": 1
                }),
            ]
        );
    }
}
