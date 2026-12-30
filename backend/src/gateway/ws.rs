use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::Response;
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use simmock_matcher::{
    evaluate_ws_message, lookup_case_insensitive, match_stub, match_ws_handshake, MatchOperator,
    MatchRequest, StubCandidate, WsFrameMessage, WsHandshakeRequest, WsHandshakeRule,
    WsMessageRule, WsRulesConfig,
};
use simmock_protocol::{WsFrameSpec, WsFrameType, WsRulesSpec};
use simmock_template::{resolve_error_locale_from_headers, BilingualError, ErrorLocale, OutboundPolicy};
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use crate::bank::scrub_text_with_secret_values;
use crate::http_app::MAX_JSON_BODY_BYTES;
use crate::state::AppState;

use super::logs::{diagnostics_json, persist_gateway_log, GatewayLogEntry};
use super::{
    AiGatewayAttribution, build_full_response, build_template_context, elapsed_ms_i32,
    execute_gateway_steps, execute_post_steps_isolated, extract_string_operator_and_value,
    gateway_error_headers,
    gateway_error_json, gateway_error_status, match_protocol_table, clone_project_vars, merge_headers,
    non_empty_owned, render_response_headers_async, render_text_async, resolve_request_env_vars,
    scrub_bilingual_error,
    scrub_headers_map, BoxBody, GatewayApiEntry, GatewayExampleEntry, GatewayProjectData,
    MAX_GATEWAY_DELAY_MS, TemplateRequestContext,
};

const WS_ACCEPT_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_WS_CONCURRENT_CONNECTIONS: usize = 256;
const WS_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

static WS_CONN_SEMAPHORE: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(MAX_WS_CONCURRENT_CONNECTIONS)));

#[allow(clippy::too_many_arguments)]
pub async fn handle_ws_request(
    state: AppState,
    data: Arc<GatewayProjectData>,
    method: String,
    sub_path: String,
    stripped_path: Option<String>,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    on_upgrade: Option<OnUpgrade>,
    client_ip: Option<String>,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> Response<BoxBody> {
    let err_locale = resolve_error_locale_from_headers(&headers);
    let Some((effective_path, route_match)) =
        match_protocol_table(&data.ws_table, &method, stripped_path.as_deref())
    else {
        let err = BilingualError::new(
            "mock.ws_not_found",
            format!("未匹配到 WebSocket 路由 `{sub_path}`"),
            format!("No matching WebSocket route for `{sub_path}`"),
        );
        let resp_body = gateway_error_json(404, &err, err_locale);
        let resp_headers = gateway_error_headers(&err.code);
        persist_gateway_log(
            &state,
            GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
                project_id: Some(data.project.id),
                api_id: None,
                example_id: None,
                protocol: "websocket".to_string(),
                api_name: None,
                example_name: None,
                request_method: Some(method),
                request_path: Some(sub_path),
                request_headers: headers,
                request_query: query,
                request_body: None,
                response_status: Some(404),
                response_headers: resp_headers.clone(),
                response_body: Some(resp_body.clone()),
                response_body_raw: None,
                match_diagnostics: Some(diagnostics_json("miss", None)),
                latency_ms: Some(elapsed_ms_i32(started_at)),
                delay_ms: Some(0),
                total_ms: Some(elapsed_ms_i32(started_at)),
                client_ip,
                matched_rule: Some("miss".to_string()),
                steps_detail: None,
            }
            .with_ai_attribution(ai_attribution),
            &data.secret_values,
        )
        .await;
        return build_full_response(404, &resp_headers, Bytes::from(resp_body));
    };

    let api_entry = &data.apis[route_match.api_index];
    let mut vars = clone_project_vars(&data);

    let ws_handshake_req = WsHandshakeRequest {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
    };

    let (selected_entry, selected_subprotocol, reject_status) = select_ws_stub(
        api_entry,
        &ws_handshake_req,
        &query,
        &route_match.path_params,
        &vars,
    );

    let Some(ex_entry) = selected_entry else {
        let status = reject_status.unwrap_or(404);
        let err = BilingualError::new(
            "mock.ws_handshake_rejected",
            "WebSocket 握手校验未通过",
            "WebSocket handshake did not match any configured stub",
        );
        let resp_body = gateway_error_json(status, &err, err_locale);
        let resp_headers = gateway_error_headers(&err.code);
        persist_gateway_log(
            &state,
            GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
                project_id: Some(data.project.id),
                api_id: Some(api_entry.id),
                example_id: None,
                protocol: "websocket".to_string(),
                api_name: Some(api_entry.spec.name.clone()),
                example_name: None,
                request_method: Some(method),
                request_path: Some(sub_path),
                request_headers: headers,
                request_query: query,
                request_body: None,
                response_status: Some(i32::from(status)),
                response_headers: resp_headers.clone(),
                response_body: Some(resp_body.clone()),
                response_body_raw: None,
                match_diagnostics: Some(diagnostics_json("ws_handshake_rejected", None)),
                latency_ms: Some(elapsed_ms_i32(started_at)),
                delay_ms: Some(0),
                total_ms: Some(elapsed_ms_i32(started_at)),
                client_ip,
                matched_rule: Some("miss".to_string()),
                steps_detail: None,
            }
            .with_ai_attribution(ai_attribution),
            &data.secret_values,
        )
        .await;
        return build_full_response(status, &resp_headers, Bytes::from(resp_body));
    };

    let stub = &ex_entry.stub;
    let Some(ws_key) = lookup_case_insensitive(&headers, "sec-websocket-key")
        .map(str::trim)
        .filter(|k| !k.is_empty())
    else {
        let err = BilingualError::new(
            "mock.ws_missing_key",
            "WebSocket 握手缺少 Sec-WebSocket-Key 请求头",
            "Missing Sec-WebSocket-Key header for WebSocket upgrade",
        );
        let resp_body = gateway_error_json(400, &err, err_locale);
        let resp_headers = gateway_error_headers(&err.code);
        return build_full_response(400, &resp_headers, Bytes::from(resp_body));
    };

    let Some(on_upgrade) = on_upgrade else {
        let err = BilingualError::new(
            "server.upgrade_required",
            "当前请求通道不支持 WebSocket 协议升级",
            "WebSocket upgrade is not supported on this buffered transport",
        );
        let resp_body = gateway_error_json(426, &err, err_locale);
        let resp_headers = gateway_error_headers(&err.code);
        return build_full_response(426, &resp_headers, Bytes::from(resp_body));
    };

    let faker_locale = non_empty_owned(&data.project.faker_locale);
    let pre_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: route_match.path_params.clone(),
        metadata: headers.clone(),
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
                let err_status = gateway_error_status(&safe_err);
                let err_body = scrub_text_with_secret_values(
                    &gateway_error_json(err_status, &safe_err, err_locale),
                    &data.secret_values,
                );
                let err_headers = gateway_error_headers(&safe_err.code);
                persist_gateway_log(
                    &state,
                    GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
                        project_id: Some(data.project.id),
                        api_id: Some(api_entry.id),
                        example_id: Some(ex_entry.id),
                        protocol: "websocket".to_string(),
                        api_name: Some(api_entry.spec.name.clone()),
                        example_name: Some(stub.name.clone()),
                        request_method: Some(method),
                        request_path: Some(sub_path),
                        request_headers: headers,
                        request_query: query,
                        request_body: None,
                        response_status: Some(i32::from(err_status)),
                        response_headers: err_headers.clone(),
                        response_body: Some(err_body.clone()),
                        response_body_raw: None,
                        match_diagnostics: Some(diagnostics_json(
                            "pre_step_error",
                            Some(&safe_err.code),
                        )),
                        latency_ms: Some(elapsed_ms_i32(started_at)),
                        delay_ms: Some(0),
                        total_ms: Some(elapsed_ms_i32(started_at)),
                        client_ip,
                        matched_rule: Some("stub_error".to_string()),
                        steps_detail: None,
                    }
            .with_ai_attribution(ai_attribution),
                    &data.secret_values,
                )
                .await;
                return build_full_response(err_status, &err_headers, Bytes::from(err_body));
            }
        }
    } else {
        None
    };

    let Ok(conn_permit) = Arc::clone(&WS_CONN_SEMAPHORE).try_acquire_owned() else {
        let err = BilingualError::new(
            "mock.ws_too_many_connections",
            "WebSocket 并发连接数已达上限，请稍后重试",
            "Too many concurrent WebSocket connections",
        );
        let resp_body = gateway_error_json(503, &err, err_locale);
        let resp_headers = gateway_error_headers(&err.code);
        return build_full_response(503, &resp_headers, Bytes::from(resp_body));
    };

    let template_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: route_match.path_params.clone(),
        metadata: headers.clone(),
        client_ip: client_ip.clone(),
        env: resolve_request_env_vars(&data, &headers).clone(),
        vars: vars.clone(),
        ..TemplateRequestContext::default()
    });

    let accept_value = compute_ws_accept_key(ws_key);
    let merged_headers = merge_headers(&data.global_headers, &stub.response_headers);
    let mut resp_headers = render_response_headers_async(
        merged_headers,
        template_ctx.clone(),
        faker_locale.clone(),
        Arc::clone(&state.outbound_policy),
        Arc::clone(&state.template_render_semaphore),
    )
    .await;
    scrub_headers_map(&mut resp_headers, &data.secret_values);
    let negotiated_proto = selected_subprotocol.or_else(|| {
        lookup_case_insensitive(&resp_headers, "sec-websocket-protocol")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });
    resp_headers.retain(|k, _| {
        !matches!(
            k.to_ascii_lowercase().as_str(),
            "upgrade" | "connection" | "sec-websocket-accept" | "sec-websocket-protocol"
        )
    });
    resp_headers.insert("upgrade".to_owned(), "websocket".to_owned());
    resp_headers.insert("connection".to_owned(), "Upgrade".to_owned());
    resp_headers.insert("sec-websocket-accept".to_owned(), accept_value);
    if let Some(proto) = &negotiated_proto {
        resp_headers.insert("sec-websocket-protocol".to_owned(), proto.clone());
    }

    let ws_rules = stub.ws_rules.clone().unwrap_or(WsRulesSpec {
        on_connect: Vec::new(),
        on_message: Vec::new(),
        interval_push: None,
    });
    let outbound_policy = Arc::clone(&state.outbound_policy);
    let render_semaphore = Arc::clone(&state.template_render_semaphore);
    let secret_values = data.secret_values.clone();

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

    tokio::spawn(async move {
        let _conn_permit = conn_permit;
        let Ok(upgraded) = on_upgrade.await else {
            return;
        };
        let ws_config = WebSocketConfig::default()
            .max_message_size(Some(MAX_JSON_BODY_BYTES))
            .max_frame_size(Some(MAX_JSON_BODY_BYTES));
        let mut ws =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(ws_config))
                .await;

        for frame in &ws_rules.on_connect {
            let msg = render_ws_frame(
                frame,
                &template_ctx,
                faker_locale.as_deref(),
                &outbound_policy,
                &render_semaphore,
                &secret_values,
                err_locale,
            )
            .await;
            if ws.send(msg).await.is_err() {
                return;
            }
        }

        let mut interval_state = ws_rules
            .interval_push
            .as_ref()
            .filter(|spec| spec.enabled && spec.interval_ms > 0)
            .map(|spec| {
                let period_ms = spec.interval_ms.clamp(10, MAX_GATEWAY_DELAY_MS);
                let period = Duration::from_millis(period_ms);
                let mut ticker =
                    tokio::time::interval_at(tokio::time::Instant::now() + period, period);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let frame_spec = WsFrameSpec {
                    frame_type: spec.frame_type,
                    payload: spec.payload.clone(),
                };
                (ticker, frame_spec)
            });

        let mut last_activity = tokio::time::Instant::now();
        loop {
            let idle_deadline = last_activity + WS_IDLE_TIMEOUT;
            tokio::select! {
                _ = tokio::time::sleep_until(idle_deadline) => {
                    let _ = ws.close(None).await;
                    break;
                }
                _ = async {
                    if let Some((ticker, _)) = interval_state.as_mut() {
                        ticker.tick().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    if let Some((_, frame_spec)) = interval_state.as_ref() {
                        let msg = render_ws_frame(
                            frame_spec,
                            &template_ctx,
                            faker_locale.as_deref(),
                            &outbound_policy,
                            &render_semaphore,
                            &secret_values,
                            err_locale,
                        )
                        .await;
                        if ws.send(msg).await.is_err() {
                            break;
                        }
                    }
                }
                maybe_msg = ws.next() => {
                    last_activity = tokio::time::Instant::now();
                    match maybe_msg {
                        Some(Ok(Message::Text(text))) => {
                            let inbound = WsFrameMessage {
                                frame_type: "text".to_owned(),
                                payload: text.to_string(),
                            };
                            if !dispatch_ws_inbound_replies(
                                &mut ws,
                                &ws_rules,
                                &inbound,
                                &template_ctx,
                                faker_locale.as_deref(),
                                &outbound_policy,
                                &render_semaphore,
                                &secret_values,
                                err_locale,
                            )
                            .await
                            {
                                break;
                            }
                        }
                        Some(Ok(Message::Binary(bin))) => {
                            let inbound = WsFrameMessage {
                                frame_type: "binary".to_owned(),
                                payload: decode_ws_binary_payload(&bin),
                            };
                            if !dispatch_ws_inbound_replies(
                                &mut ws,
                                &ws_rules,
                                &inbound,
                                &template_ctx,
                                faker_locale.as_deref(),
                                &outbound_policy,
                                &render_semaphore,
                                &secret_values,
                                err_locale,
                            )
                            .await
                            {
                                break;
                            }
                        }
                        Some(Ok(Message::Ping(data))) => {
                            if ws.send(Message::Pong(data)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Pong(_) | Message::Frame(_))) => {}
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                            let _ = ws.close(None).await;
                            break;
                        }
                    }
                }
            }
        }
    });

    let total_ms = elapsed_ms_i32(started_at);
    persist_gateway_log(
        &state,
        GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
            project_id: Some(data.project.id),
            api_id: Some(api_entry.id),
            example_id: Some(ex_entry.id),
            protocol: "websocket".to_string(),
            api_name: Some(api_entry.spec.name.clone()),
            example_name: Some(stub.name.clone()),
            request_method: Some(method),
            request_path: Some(sub_path),
            request_headers: headers,
            request_query: query,
            request_body: None,
            response_status: Some(101),
            response_headers: resp_headers.clone(),
            response_body: None,
            response_body_raw: None,
            match_diagnostics: Some(diagnostics_json("stub", None)),
            latency_ms: Some(total_ms),
            delay_ms: Some(0),
            total_ms: Some(total_ms),
            client_ip,
            matched_rule: Some("stub".to_string()),
            steps_detail,
        }
            .with_ai_attribution(ai_attribution),
        &data.secret_values,
    )
    .await;

    build_full_response(101, &resp_headers, Bytes::new())
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_ws_inbound_replies<S>(
    ws: &mut WebSocketStream<S>,
    ws_rules: &WsRulesSpec,
    inbound: &WsFrameMessage,
    base_ctx: &Value,
    faker_locale: Option<&str>,
    outbound_policy: &Arc<dyn OutboundPolicy>,
    render_semaphore: &Arc<tokio::sync::Semaphore>,
    secret_values: &[String],
    err_locale: ErrorLocale,
) -> bool
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut msg_ctx = base_ctx.clone();
    if let Value::Object(map) = &mut msg_ctx {
        let parsed_json = serde_json::from_str::<Value>(&inbound.payload).ok();
        map.insert(
            "message".to_owned(),
            json!({
                "frame_type": inbound.frame_type,
                "payload": inbound.payload,
                "text": inbound.payload,
                "json": parsed_json,
            }),
        );
    }

    for rule in &ws_rules.on_message {
        let single_config = WsRulesConfig {
            on_connect: Vec::new(),
            on_message: vec![WsMessageRule {
                match_operator: rule.match_operator,
                match_value: rule.match_value.clone(),
                replies: rule
                    .replies
                    .iter()
                    .map(|r| WsFrameMessage {
                        frame_type: ws_frame_type_str(r.frame_type).to_owned(),
                        payload: r.payload.clone(),
                    })
                    .collect(),
            }],
        };

        let eval = evaluate_ws_message(&single_config, Some(inbound));
        if !eval.matched {
            continue;
        }

        let reply_delay = rule.reply_delay_ms.min(MAX_GATEWAY_DELAY_MS);
        if reply_delay > 0 {
            tokio::time::sleep(Duration::from_millis(reply_delay)).await;
        }

        for reply in &eval.replies {
            let spec = WsFrameSpec {
                frame_type: if reply.frame_type.eq_ignore_ascii_case("binary") {
                    WsFrameType::Binary
                } else {
                    WsFrameType::Text
                },
                payload: reply.payload.clone(),
            };
            let msg = render_ws_frame(
                &spec,
                &msg_ctx,
                faker_locale,
                outbound_policy,
                render_semaphore,
                secret_values,
                err_locale,
            )
            .await;
            if ws.send(msg).await.is_err() {
                return false;
            }
        }
    }

    true
}

async fn render_ws_frame(
    spec: &WsFrameSpec,
    ctx: &Value,
    faker_locale: Option<&str>,
    outbound_policy: &Arc<dyn OutboundPolicy>,
    render_semaphore: &Arc<tokio::sync::Semaphore>,
    secret_values: &[String],
    err_locale: ErrorLocale,
) -> Message {
    let rendered = match render_text_async(
        spec.payload.clone(),
        ctx.clone(),
        faker_locale.map(str::to_owned),
        Arc::clone(outbound_policy),
        Arc::clone(render_semaphore),
    )
    .await
    {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!(error_code = %err.code, "WebSocket frame template render failed");
            let safe_err = scrub_bilingual_error(err, secret_values);
            gateway_error_json(500, &safe_err, err_locale)
        }
    };

    let safe = scrub_text_with_secret_values(&rendered, secret_values);

    match spec.frame_type {
        WsFrameType::Text => Message::Text(safe.into()),
        WsFrameType::Binary => {
            let bytes = if let Some(b64) = safe.strip_prefix("base64:") {
                base64::engine::general_purpose::STANDARD
                    .decode(b64.trim())
                    .unwrap_or_else(|_| safe.into_bytes())
            } else {
                safe.into_bytes()
            };
            Message::Binary(bytes.into())
        }
    }
}

fn decode_ws_binary_payload(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) if !text.starts_with("base64:") => text.to_owned(),
        _ => format!(
            "base64:{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
    }
}

fn ws_frame_type_str(frame_type: WsFrameType) -> &'static str {
    match frame_type {
        WsFrameType::Text => "text",
        WsFrameType::Binary => "binary",
    }
}

fn compute_ws_accept_key(sec_ws_key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(sec_ws_key.as_bytes());
    hasher.update(WS_ACCEPT_GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
}

fn select_ws_stub<'a>(
    api: &'a GatewayApiEntry,
    ws_req: &WsHandshakeRequest,
    query: &BTreeMap<String, String>,
    path_params: &BTreeMap<String, String>,
    vars: &BTreeMap<String, Value>,
) -> (Option<&'a GatewayExampleEntry>, Option<String>, Option<u16>) {
    if api.examples.is_empty() {
        return (None, None, Some(404));
    }

    let mut hits: Vec<(&GatewayExampleEntry, u32, Option<String>)> = Vec::new();
    let mut last_reject_status = None;

    for entry in &api.examples {
        let ex = &entry.stub;
        let mut expected_subprotocol = None;
        let mut subprotocol_operator = MatchOperator::EqualTo;
        let mut remaining_headers = BTreeMap::new();

        for (k, v) in &ex.match_headers {
            if k.eq_ignore_ascii_case("sec-websocket-protocol") {
                let (op, val) = extract_string_operator_and_value(v);
                subprotocol_operator = op;
                expected_subprotocol = val;
            } else {
                remaining_headers.insert(k.clone(), v.clone());
            }
        }

        let proto_rule = WsHandshakeRule {
            path: String::new(),
            expected_subprotocol: expected_subprotocol.clone(),
            subprotocol_operator,
            header_predicates: Vec::new(),
        };
        let hs = match_ws_handshake(ws_req, &proto_rule);
        if !hs.matched {
            last_reject_status = Some(hs.status_code);
            continue;
        }

        let has_subproto_check = expected_subprotocol.is_some()
            || matches!(
                subprotocol_operator,
                MatchOperator::Exists | MatchOperator::Absent
            );

        let cand = StubCandidate::from_maps(
            &ex.name,
            ex.match_mode,
            ex.is_default,
            ex.sort_order,
            (!remaining_headers.is_empty()).then_some(&remaining_headers),
            (!ex.match_query.is_empty()).then_some(&ex.match_query),
            (!ex.match_path_params.is_empty()).then_some(&ex.match_path_params),
            None,
        );
        let has_predicates = !cand.predicates.is_empty();
        let mreq = MatchRequest {
            method: ws_req.method.clone(),
            path: ws_req.path.clone(),
            headers: ws_req.headers.clone(),
            query: query.clone(),
            path_params: path_params.clone(),
            vars: vars.clone(),
            ..MatchRequest::default()
        };
        let stub_res = match_stub(&[cand], &mreq);
        if !stub_res.matched {
            last_reject_status = Some(400);
            continue;
        }

        let score = if ex.is_default {
            0
        } else if has_subproto_check {
            if has_predicates {
                stub_res.diagnostics.score.saturating_add(10)
            } else {
                1_010
            }
        } else {
            stub_res.diagnostics.score
        };
        hits.push((entry, score, hs.selected_subprotocol));
    }

    hits.sort_by(|(a, a_score, _), (b, b_score, _)| {
        a.stub
            .is_default
            .cmp(&b.stub.is_default)
            .then_with(|| b_score.cmp(a_score))
            .then_with(|| a.stub.sort_order.cmp(&b.stub.sort_order))
            .then_with(|| a.stub.name.cmp(&b.stub.name))
    });

    match hits.into_iter().next() {
        Some((entry, _, subproto)) => (Some(entry), subproto, None),
        None => (None, None, last_reject_status),
    }
}
