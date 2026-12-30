use std::collections::BTreeMap;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::Stream;
use http::Response;
use http_body::Frame;
use http_body_util::{BodyExt, StreamBody};
use serde_json::{json, Value};
use simmock_matcher::{match_sse, resolve_sse_resume, MatchRequest, SseRequest, SseResumePlan, SseStubRule};
use simmock_protocol::SseEventSpec;
use simmock_template::{resolve_error_locale_from_headers, BilingualError};
use tokio::sync::mpsc;

use crate::bank::scrub_text_with_secret_values;
use crate::state::AppState;

use super::logs::{diagnostics_json, persist_gateway_log, GatewayLogEntry};
use super::{
    AiGatewayAttribution, build_full_response, build_streaming_response, build_template_context,
    compute_delay_ms_capped, elapsed_ms_i32, execute_gateway_steps, execute_post_steps_isolated,
    gateway_error_headers,
    gateway_error_json, gateway_error_status, match_protocol_table, clone_project_vars, merge_headers,
    non_empty_owned, render_response_headers_async, render_text_async, resolve_request_env_vars,
    scrub_bilingual_error,
    scrub_headers_map, select_stub_example, BoxBody, GatewayProjectData, MAX_GATEWAY_DELAY_MS,
    TemplateRequestContext,
};

struct ReceiverStream<T>(mpsc::Receiver<T>);

impl<T> Stream for ReceiverStream<T> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_sse_request(
    state: AppState,
    data: Arc<GatewayProjectData>,
    method: String,
    sub_path: String,
    stripped_path: Option<String>,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    body_bytes: Bytes,
    client_ip: Option<String>,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> Response<BoxBody> {
    let err_locale = resolve_error_locale_from_headers(&headers);
    let Some((effective_path, route_match)) =
        match_protocol_table(&data.sse_table, &method, stripped_path.as_deref())
    else {
        let err = BilingualError::new(
            "mock.sse_not_found",
            "未匹配到对应的 SSE 路由",
            "No matching SSE route found",
        );
        let body = gateway_error_json(404, &err, err_locale);
        let resp_headers = gateway_error_headers(&err.code);
        return build_full_response(404, &resp_headers, Bytes::from(body));
    };

    let request_text = String::from_utf8_lossy(&body_bytes).into_owned();
    let body_json: Option<Value> = serde_json::from_slice(&body_bytes).ok();

    let api_entry = &data.apis[route_match.api_index];
    let mut vars = clone_project_vars(&data);

    let sse_req = SseRequest {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
    };
    let accept_ok = match_sse(
        &sse_req,
        &SseStubRule {
            path: String::new(),
            method: None,
            header_predicates: Vec::new(),
            ..SseStubRule::default()
        },
    )
    .matched;

    let stub_match_req = MatchRequest {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: route_match.path_params.clone(),
        body: body_json.clone(),
        vars: vars.clone(),
        ..MatchRequest::default()
    };

    let selected = if accept_ok {
        select_stub_example(api_entry, &stub_match_req)
    } else {
        None
    };

    let Some(ex_entry) = selected else {
        let err = BilingualError::new(
            "mock.sse_not_found",
            "未匹配到对应的 SSE 示例桩",
            "No matching SSE stub example found",
        );
        let resp_body = gateway_error_json(404, &err, err_locale);
        let resp_headers = gateway_error_headers(&err.code);
        persist_gateway_log(
            &state,
            GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
                project_id: Some(data.project.id),
                api_id: Some(api_entry.id),
                example_id: None,
                protocol: "sse".to_string(),
                api_name: Some(api_entry.spec.name.clone()),
                example_name: None,
                request_method: Some(method),
                request_path: Some(sub_path),
                request_headers: headers,
                request_query: query,
                request_body: Some(request_text),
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

    let stub = &ex_entry.stub;
    let faker_locale = non_empty_owned(&data.project.faker_locale);

    let pre_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: route_match.path_params.clone(),
        metadata: headers.clone(),
        body_json: body_json.clone(),
        raw_body: Some(request_text.clone()),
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
                        protocol: "sse".to_string(),
                        api_name: Some(api_entry.spec.name.clone()),
                        example_name: Some(stub.name.clone()),
                        request_method: Some(method),
                        request_path: Some(sub_path),
                        request_headers: headers,
                        request_query: query,
                        request_body: Some(request_text),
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

    let initial_delay = compute_delay_ms_capped(stub);
    if initial_delay > 0 {
        tokio::time::sleep(Duration::from_millis(initial_delay)).await;
    }

    let all_events: Vec<SseEventSpec> = match &stub.sse_events {
        Some(list) if !list.is_empty() => list.clone(),
        _ if !stub.response_body.is_empty() => vec![SseEventSpec {
            event: String::new(),
            id: None,
            delay_ms: 0,
            data: stub.response_body.clone(),
        }],
        _ => Vec::new(),
    };
    let total_event_count = all_events.len();
    let resume_plan = resolve_sse_resume(&headers, all_events.iter().map(|ev| ev.id.as_deref()));
    let events: Vec<SseEventSpec> = if resume_plan.resumed {
        all_events
            .into_iter()
            .skip(resume_plan.start_index)
            .collect()
    } else {
        all_events
    };

    let status_code = if stub.status_code == 0 {
        200
    } else {
        stub.status_code
    };
    let template_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: route_match.path_params.clone(),
        metadata: headers.clone(),
        body_json,
        raw_body: Some(request_text.clone()),
        client_ip: client_ip.clone(),
        env: resolve_request_env_vars(&data, &headers).clone(),
        vars: vars.clone(),
        ..TemplateRequestContext::default()
    });
    let mut resp_headers = render_response_headers_async(
        merge_headers(&data.global_headers, &stub.response_headers),
        template_ctx.clone(),
        faker_locale.clone(),
        Arc::clone(&state.outbound_policy),
        Arc::clone(&state.template_render_semaphore),
    )
    .await;
    scrub_headers_map(&mut resp_headers, &data.secret_values);
    resp_headers.insert(
        "content-type".to_owned(),
        "text/event-stream; charset=utf-8".to_owned(),
    );
    resp_headers.insert("cache-control".to_owned(), "no-cache".to_owned());

    let outbound_policy = Arc::clone(&state.outbound_policy);
    let render_semaphore = Arc::clone(&state.template_render_semaphore);
    let secret_values = data.secret_values.clone();
    let event_count = events.len();
    let faker_locale_stream = faker_locale.clone();

    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(32);
    tokio::spawn(async move {
        for ev in events {
            if tx.is_closed() {
                break;
            }
            let ev_delay = ev.delay_ms.min(MAX_GATEWAY_DELAY_MS);
            if ev_delay > 0 {
                tokio::select! {
                    () = tx.closed() => break,
                    () = tokio::time::sleep(Duration::from_millis(ev_delay)) => {}
                }
            }
            if tx.is_closed() {
                break;
            }
            let rendered_data = match render_text_async(
                ev.data.clone(),
                template_ctx.clone(),
                faker_locale_stream.clone(),
                Arc::clone(&outbound_policy),
                Arc::clone(&render_semaphore),
            )
            .await
            {
                Ok(text) => text,
                Err(err) => {
                    tracing::warn!(error_code = %err.code, "SSE frame template render failed");
                    let safe_err = scrub_bilingual_error(err, &secret_values);
                    gateway_error_json(500, &safe_err, err_locale)
                }
            };
            let safe_data = scrub_text_with_secret_values(&rendered_data, &secret_values);
            let wire = format_sse_wire_frame(&ev.event, ev.id.as_deref(), &safe_data);
            if tx.send(Ok(Frame::data(Bytes::from(wire)))).await.is_err() {
                break;
            }
        }
    });

    let total_ms = elapsed_ms_i32(started_at);
    let delay_i32 = i32::try_from(initial_delay).unwrap_or(i32::MAX);
    let (response_summary, match_diag) = build_sse_log_summary(
        &resume_plan,
        event_count,
        total_event_count,
        &data.secret_values,
    );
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
    persist_gateway_log(
        &state,
        GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
            project_id: Some(data.project.id),
            api_id: Some(api_entry.id),
            example_id: Some(ex_entry.id),
            protocol: "sse".to_string(),
            api_name: Some(api_entry.spec.name.clone()),
            example_name: Some(stub.name.clone()),
            request_method: Some(method),
            request_path: Some(sub_path),
            request_headers: headers,
            request_query: query,
            request_body: Some(request_text),
            response_status: Some(i32::from(status_code)),
            response_headers: resp_headers.clone(),
            response_body: Some(response_summary),
            response_body_raw: None,
            match_diagnostics: Some(match_diag),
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

    let body = BodyExt::boxed(StreamBody::new(ReceiverStream(rx)));
    build_streaming_response(status_code, &resp_headers, body)
}

fn truncate_resume_id(raw: &str) -> String {
    raw.chars().take(64).collect()
}

fn build_sse_log_summary(
    resume_plan: &SseResumePlan,
    emitted_events: usize,
    total_events: usize,
    secret_values: &[String],
) -> (String, Value) {
    let mut diag = diagnostics_json("stub", None);
    if let Some(matched_id) = resume_plan
        .matched_last_event_id
        .as_deref()
        .filter(|_| resume_plan.resumed)
    {
        let scrubbed = scrub_text_with_secret_values(matched_id, secret_values);
        let safe_resume_id = truncate_resume_id(&scrubbed);
        if let Value::Object(ref mut map) = diag {
            map.insert(
                "sse_resume".to_owned(),
                json!({
                    "resumed": true,
                    "matched_last_event_id": safe_resume_id,
                    "start_index": resume_plan.start_index,
                    "emitted_events": emitted_events,
                    "total_events": total_events,
                }),
            );
        }
        let summary = format!(
            "sse_stream({emitted_events}/{total_events} events, resumed_after={safe_resume_id})"
        );
        (summary, diag)
    } else {
        (format!("sse_stream({emitted_events} events)"), diag)
    }
}

fn format_sse_wire_frame(event: &str, id: Option<&str>, data: &str) -> String {
    let mut out = String::new();
    let clean_event = event.replace(['\r', '\n'], "");
    if !clean_event.is_empty() {
        out.push_str("event: ");
        out.push_str(&clean_event);
        out.push('\n');
    }
    if let Some(id_val) = id {
        let clean_id = id_val.replace(['\r', '\n'], "");
        if !clean_id.is_empty() {
            out.push_str("id: ");
            out.push_str(&clean_id);
            out.push('\n');
        }
    }
    for line in data.split('\n') {
        out.push_str("data: ");
        out.push_str(line.trim_end_matches('\r'));
        out.push('\n');
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_sse_wire_frame_strips_control_line_breaks() {
        assert_eq!(
            format_sse_wire_frame("tick\r\n", Some("ev\n1"), "a\nb\r"),
            "event: tick\nid: ev1\ndata: a\ndata: b\n\n"
        );
        assert_eq!(format_sse_wire_frame("\r\n", Some("\n"), "ok"), "data: ok\n\n");
    }

    #[test]
    fn build_sse_log_summary_keeps_non_resumed_format_and_scrubs_resumed_id() {
        let (summary, diag) = build_sse_log_summary(&SseResumePlan::default(), 3, 3, &[]);
        assert_eq!(summary, "sse_stream(3 events)");
        assert_eq!(diag, json!({ "source": "stub" }));

        let secret = "super-secret-token-xyz".to_owned();
        let plan = SseResumePlan {
            start_index: 2,
            resumed: true,
            matched_last_event_id: Some(format!("prefix-{secret}")),
        };
        let (resumed_summary, resumed_diag) =
            build_sse_log_summary(&plan, 1, 3, std::slice::from_ref(&secret));
        assert!(!resumed_summary.contains(&secret));
        assert!(resumed_summary.starts_with("sse_stream(1/3 events, resumed_after=prefix-"));
        assert_eq!(resumed_diag["source"], json!("stub"));
        assert_eq!(resumed_diag["sse_resume"]["resumed"], json!(true));
        assert_eq!(resumed_diag["sse_resume"]["start_index"], json!(2));
        assert_eq!(resumed_diag["sse_resume"]["emitted_events"], json!(1));
        assert_eq!(resumed_diag["sse_resume"]["total_events"], json!(3));
        assert!(!resumed_diag["sse_resume"]["matched_last_event_id"]
            .as_str()
            .unwrap_or_default()
            .contains(&secret));

        let long_plan = SseResumePlan {
            start_index: 1,
            resumed: true,
            matched_last_event_id: Some("字".repeat(80)),
        };
        let (_, long_diag) = build_sse_log_summary(&long_plan, 0, 1, &[]);
        assert_eq!(
            long_diag["sse_resume"]["matched_last_event_id"]
                .as_str()
                .expect("safe id")
                .chars()
                .count(),
            64
        );
    }
}
