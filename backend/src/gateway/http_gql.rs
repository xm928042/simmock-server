use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use serde_json::{json, Value};
use simmock_matcher::{
    evaluate_rule, match_graphql, GraphQlRequest, GraphQlStubRule, MatchMode, MatchOperator,
    MatchRequest, StubCandidate,
};
use simmock_protocol::ProtocolKind;
use simmock_template::{resolve_error_locale_from_headers, BilingualError};
use sqlx::FromRow;
use uuid::Uuid;

use crate::bank::scrub_text_with_secret_values;
use crate::state::AppState;

use super::logs::{diagnostics_json, persist_gateway_log, GatewayLogEntry};
use super::proxy::{extract_upstream_proxy_config, handle_upstream_proxy};
use super::{
    build_full_response, build_route_miss_diagnostics_json, build_stub_miss_diagnostics_json,
    build_template_context, compute_delay_ms_capped, diagnose_project_route_miss, elapsed_ms_i32,
    execute_gateway_steps, execute_post_steps_isolated, extract_string_operator_and_value,
    gateway_error_headers,
    gateway_error_json, gateway_error_status, looks_like_graphql_payload, match_protocol_table,
    merge_headers, non_empty_owned, parse_gateway_request_body, clone_project_vars,
    render_response_headers_async, render_stub_body_async, resolve_request_env_vars,
    scrub_bilingual_error,
    scrub_headers_map, select_stub_example_detailed, AiGatewayAttribution,
    BoxBody, GatewayApiEntry, GatewayExampleEntry, GatewayProjectData, TemplateRequestContext,
};

#[derive(Debug, FromRow)]
struct GatewayStaticAssetRow {
    mime_type: String,
    filename: String,
    source: Option<String>,
    storage_key: Option<String>,
    content_bytes: Option<Vec<u8>>,
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_http_or_graphql_request(
    state: AppState,
    data: Arc<GatewayProjectData>,
    method: String,
    sub_path: String,
    raw_query: Option<String>,
    stripped_path: Option<String>,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    body_bytes: Bytes,
    client_ip: Option<String>,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> http::Response<BoxBody> {
    let err_locale = resolve_error_locale_from_headers(&headers);
    let parsed_body = parse_gateway_request_body(&headers, &body_bytes);
    let request_text = parsed_body.raw_text.clone();
    let body_json = parsed_body.json_body_for_template();

    let gql_match = match_protocol_table(&data.graphql_table, &method, stripped_path.as_deref());
    let http_match = match_protocol_table(&data.http_table, &method, stripped_path.as_deref());

    let prefer_graphql = match (&gql_match, &http_match) {
        (Some(_), None) => true,
        (Some(_), Some(_)) => looks_like_graphql_payload(&method, body_json.as_ref(), &query),
        _ => false,
    };

    if prefer_graphql {
        if let Some((effective_path, route_match)) = gql_match {
            return handle_graphql(
                state,
                data,
                method,
                sub_path,
                effective_path,
                headers,
                query,
                request_text,
                body_json,
                route_match.api_index,
                route_match.path_params,
                client_ip,
                started_at,
                ai_attribution,
            )
            .await;
        }
    }

    let mut stub_miss_ctx: Option<(&GatewayApiEntry, Value)> = None;

    if let Some((effective_path, route_match)) = http_match {
        let api_entry = &data.apis[route_match.api_index];
        let mut vars = clone_project_vars(&data);
        let match_req = MatchRequest {
            method: method.clone(),
            path: effective_path.clone(),
            headers: headers.clone(),
            query: query.clone(),
            path_params: route_match.path_params.clone(),
            vars: vars.clone(),
            ..MatchRequest::default()
        }
        .with_parsed_body(&parsed_body);

        let (selected_opt, detailed) = select_stub_example_detailed(api_entry, &match_req);
        if let Some(ex_entry) = selected_opt {
            return execute_http_stub(
                state,
                &data,
                api_entry,
                ex_entry,
                method,
                sub_path,
                effective_path,
                headers,
                query,
                route_match.path_params,
                request_text,
                body_json,
                parsed_body.form,
                &mut vars,
                client_ip,
                started_at,
                ai_attribution,
            )
            .await;
        }
        let diag_json = build_stub_miss_diagnostics_json(
            !api_entry.examples.is_empty(),
            &detailed,
            &parsed_body,
        );
        stub_miss_ctx = Some((api_entry, diag_json));
    }

    // Check upstream passthrough proxy on miss.
    if let Some(proxy_cfg) = extract_upstream_proxy_config(&data.project) {
        if proxy_cfg.enabled {
            return handle_upstream_proxy(
                state,
                data,
                proxy_cfg,
                method,
                sub_path,
                raw_query,
                stripped_path,
                headers,
                query,
                body_bytes,
                request_text,
                client_ip,
                started_at,
                ai_attribution,
            )
            .await;
        }
    }

    // 406 Stub Miss (route matched, no example matched) vs 404 Route Miss.
    if let Some((api_entry, diag_json)) = stub_miss_ctx {
        let miss_err = BilingualError::new(
            "mock.stub_not_matched",
            format!("接口已命中但未匹配到任何示例桩：`{method} {sub_path}`"),
            format!("Route matched but no stub example matched `{method} {sub_path}`"),
        );
        let miss_body = gateway_error_json(406, &miss_err, err_locale);
        let miss_headers = gateway_error_headers(&miss_err.code);

        persist_gateway_log(
            &state,
            GatewayLogEntry {
                ai_step_id: None,
                ai_actor: None,
                project_id: Some(data.project.id),
                api_id: Some(api_entry.id),
                example_id: None,
                protocol: "http".to_string(),
                api_name: Some(api_entry.spec.name.clone()),
                example_name: None,
                request_method: Some(method),
                request_path: Some(sub_path),
                request_headers: headers,
                request_query: query,
                request_body: Some(request_text),
                response_status: Some(406),
                response_headers: miss_headers.clone(),
                response_body: Some(miss_body.clone()),
                response_body_raw: None,
                match_diagnostics: Some(diag_json),
                latency_ms: Some(elapsed_ms_i32(started_at)),
                delay_ms: Some(0),
                total_ms: Some(elapsed_ms_i32(started_at)),
                client_ip,
                matched_rule: Some("stub_miss".to_string()),
                steps_detail: None,
            }
            .with_ai_attribution(ai_attribution),
            &data.secret_values,
        )
        .await;

        return build_full_response(406, &miss_headers, Bytes::from(miss_body));
    }

    let route_diag = diagnose_project_route_miss(&data, &method, stripped_path.as_deref());
    let miss_err = BilingualError::new(
        "mock.not_found",
        format!("未匹配到对应的 Mock 路由或示例桩：`{method} {sub_path}`"),
        format!("No matching mock route or stub example found for `{method} {sub_path}`"),
    );
    let miss_body = gateway_error_json(404, &miss_err, err_locale);
    let miss_headers = gateway_error_headers(&miss_err.code);

    persist_gateway_log(
        &state,
        GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
            project_id: Some(data.project.id),
            api_id: None,
            example_id: None,
            protocol: "http".to_string(),
            api_name: None,
            example_name: None,
            request_method: Some(method),
            request_path: Some(sub_path),
            request_headers: headers,
            request_query: query,
            request_body: Some(request_text),
            response_status: Some(404),
            response_headers: miss_headers.clone(),
            response_body: Some(miss_body.clone()),
            response_body_raw: None,
            match_diagnostics: Some(build_route_miss_diagnostics_json(&route_diag)),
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

    build_full_response(404, &miss_headers, Bytes::from(miss_body))
}

#[allow(clippy::too_many_arguments)]
async fn execute_http_stub(
    state: AppState,
    data: &GatewayProjectData,
    api_entry: &GatewayApiEntry,
    ex_entry: &GatewayExampleEntry,
    method: String,
    sub_path: String,
    effective_path: String,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    path_params: BTreeMap<String, String>,
    request_text: String,
    body_json: Option<Value>,
    form: BTreeMap<String, String>,
    vars: &mut BTreeMap<String, Value>,
    client_ip: Option<String>,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> http::Response<BoxBody> {
    let stub = &ex_entry.stub;
    let err_locale = resolve_error_locale_from_headers(&headers);
    let faker_locale = non_empty_owned(&data.project.faker_locale);

    let pre_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: path_params.clone(),
        metadata: headers.clone(),
        body_json: body_json.clone(),
        raw_body: Some(request_text.clone()),
        form: form.clone(),
        client_ip: client_ip.clone(),
        env: resolve_request_env_vars(data, &headers).clone(),
        vars: vars.clone(),
    });

    let mut steps_detail = if !api_entry.spec.pre_steps.is_empty() || !stub.pre_steps.is_empty() {
        match execute_gateway_steps(
            &state,
            data.project.id,
            &api_entry.spec.pre_steps,
            &stub.pre_steps,
            vars,
            &pre_ctx,
            faker_locale.as_deref(),
            Some(&headers),
        )
        .await
        {
            Ok(trace) => Some(Value::Array(trace)),
            Err(err) => {
                let safe_err = scrub_bilingual_error(err, &data.secret_values);
                let status_code = gateway_error_status(&safe_err);
                let err_body = scrub_text_with_secret_values(
                    &gateway_error_json(status_code, &safe_err, err_locale),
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
                        protocol: "http".to_string(),
                        api_name: Some(api_entry.spec.name.clone()),
                        example_name: Some(stub.name.clone()),
                        request_method: Some(method),
                        request_path: Some(sub_path),
                        request_headers: headers,
                        request_query: query,
                        request_body: Some(request_text),
                        response_status: Some(i32::from(status_code)),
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
                return build_full_response(status_code, &err_headers, Bytes::from(err_body));
            }
        }
    } else {
        None
    };

    let delay_ms = compute_delay_ms_capped(stub);
    if delay_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
    }

    let status_code = if stub.status_code == 0 {
        200
    } else {
        stub.status_code
    };

    let render_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: path_params.clone(),
        metadata: headers.clone(),
        body_json,
        raw_body: Some(request_text.clone()),
        form,
        client_ip: client_ip.clone(),
        env: resolve_request_env_vars(data, &headers).clone(),
        vars: vars.clone(),
    });

    let mut resp_headers = render_response_headers_async(
        merge_headers(&data.global_headers, &stub.response_headers),
        render_ctx.clone(),
        faker_locale.clone(),
        Arc::clone(&state.outbound_policy),
        Arc::clone(&state.template_render_semaphore),
    )
    .await;

    // Static asset delivery fallback (`asset_refs` or `asset_delivery == "attachment"`).
    let asset_key_opt = ex_entry
        .asset_refs
        .first()
        .cloned()
        .or_else(|| {
            if stub.asset_delivery.trim().eq_ignore_ascii_case("attachment")
                && !stub.response_body.trim().is_empty()
            {
                Some(stub.response_body.trim().to_string())
            } else {
                None
            }
        });

    if let Some(asset_ref) = asset_key_opt {
        if stub.asset_delivery.trim().eq_ignore_ascii_case("attachment")
            || stub.response_body.trim().is_empty()
        {
            match load_project_static_asset(&state, data.project.id, &asset_ref).await {
                Ok(Some(asset)) => {
                    if !resp_headers.contains_key("content-type") && !asset.mime_type.is_empty() {
                        resp_headers.insert("content-type".to_string(), asset.mime_type);
                    }
                    if stub.asset_delivery.trim().eq_ignore_ascii_case("attachment")
                        && !resp_headers.contains_key("content-disposition")
                    {
                        let safe_name = asset.filename.replace(['"', '\r', '\n', '\\'], "_");
                        resp_headers.insert(
                            "content-disposition".to_string(),
                            format!("attachment; filename=\"{safe_name}\""),
                        );
                    }
                    resp_headers
                        .entry("x-content-type-options".to_string())
                        .or_insert_with(|| "nosniff".to_string());
                    scrub_headers_map(&mut resp_headers, &data.secret_values);
                    let bytes = if let Some(ref src) = asset.source {
                        crate::storage::read_storage_object(
                            &state,
                            src,
                            asset.storage_key.as_deref(),
                            asset.content_bytes,
                        )
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                    } else {
                        asset.content_bytes.unwrap_or_default()
                    };
                    let preview = String::from_utf8_lossy(&bytes).into_owned();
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
                            protocol: "http".to_string(),
                            api_name: Some(api_entry.spec.name.clone()),
                            example_name: Some(stub.name.clone()),
                            request_method: Some(method),
                            request_path: Some(sub_path),
                            request_headers: headers,
                            request_query: query,
                            request_body: Some(request_text),
                            response_status: Some(i32::from(status_code)),
                            response_headers: resp_headers.clone(),
                            response_body: Some(preview),
                            response_body_raw: None,
                            match_diagnostics: Some(diagnostics_json("stub_asset", Some(&asset_ref))),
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
                    return build_full_response(status_code, &resp_headers, Bytes::from(bytes));
                }
                Ok(None) => {}
                Err(err) => {
                    let safe_err = scrub_bilingual_error(err, &data.secret_values);
                    let err_body = scrub_text_with_secret_values(
                        &gateway_error_json(500, &safe_err, err_locale),
                        &data.secret_values,
                    );
                    let err_headers = gateway_error_headers(&safe_err.code);
                    return build_full_response(500, &err_headers, Bytes::from(err_body));
                }
            }
        }
    }

    let rendered = match render_stub_body_async(
        stub.response_body.clone(),
        stub.response_format.clone(),
        render_ctx,
        faker_locale.clone(),
        Arc::clone(&state.outbound_policy),
        Arc::clone(&state.template_render_semaphore),
    )
    .await
    {
        Ok(body) => body,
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
                    protocol: "http".to_string(),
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
                    response_body_raw: Some(stub.response_body.clone()),
                    match_diagnostics: Some(diagnostics_json(
                        "template_error",
                        Some(&safe_err.code),
                    )),
                    latency_ms: Some(elapsed_ms_i32(started_at)),
                    delay_ms: Some(i32::try_from(delay_ms).unwrap_or(i32::MAX)),
                    total_ms: Some(elapsed_ms_i32(started_at)),
                    client_ip,
                    matched_rule: Some("stub_error".to_string()),
                    steps_detail,
                }
            .with_ai_attribution(ai_attribution),
                &data.secret_values,
            )
            .await;
            return build_full_response(err_status, &err_headers, Bytes::from(err_body));
        }
    };

    let safe_rendered = scrub_text_with_secret_values(&rendered, &data.secret_values);
    scrub_headers_map(&mut resp_headers, &data.secret_values);
    resp_headers.retain(|k, _| !k.eq_ignore_ascii_case("content-encoding"));

    if !api_entry.spec.post_steps.is_empty() {
        execute_post_steps_isolated(
            &state,
            data.project.id,
            &api_entry.spec.post_steps,
            vars,
            &pre_ctx,
            faker_locale.as_deref(),
            Some(&headers),
            &mut steps_detail,
        )
        .await;
    }

    if !resp_headers.contains_key("content-type") {
        let fmt = stub.response_format.trim();
        let default_ct = if fmt.eq_ignore_ascii_case("xml") {
            "application/xml; charset=utf-8"
        } else if fmt.eq_ignore_ascii_case("html") {
            "text/html; charset=utf-8"
        } else if fmt.eq_ignore_ascii_case("text") {
            "text/plain; charset=utf-8"
        } else if fmt.eq_ignore_ascii_case("json")
            || safe_rendered.trim_start().starts_with('{')
            || safe_rendered.trim_start().starts_with('[')
        {
            "application/json; charset=utf-8"
        } else {
            "text/plain; charset=utf-8"
        };
        resp_headers.insert("content-type".to_owned(), default_ct.to_owned());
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
            protocol: "http".to_string(),
            api_name: Some(api_entry.spec.name.clone()),
            example_name: Some(stub.name.clone()),
            request_method: Some(method),
            request_path: Some(sub_path),
            request_headers: headers,
            request_query: query,
            request_body: Some(request_text),
            response_status: Some(i32::from(status_code)),
            response_headers: resp_headers.clone(),
            response_body: Some(safe_rendered.clone()),
            response_body_raw: Some(stub.response_body.clone()),
            match_diagnostics: Some(diagnostics_json("stub", None)),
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

    build_full_response(status_code, &resp_headers, Bytes::from(safe_rendered))
}

async fn load_project_static_asset(
    state: &AppState,
    project_id: Uuid,
    asset_ref: &str,
) -> Result<Option<GatewayStaticAssetRow>, BilingualError> {
    sqlx::query_as::<_, GatewayStaticAssetRow>(
        r#"
        SELECT a.mime_type, a.filename, o.source, o.storage_key, o.content_bytes
        FROM simmock_assets a
        LEFT JOIN simmock_storage_objects o ON o.id = a.object_id
        WHERE a.project_id = $1 AND (a.asset_key = $2 OR a.relative_path = $2)
        LIMIT 1
        "#,
    )
    .bind(project_id)
    .bind(asset_ref)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| {
        BilingualError::new(
            "gateway.asset_load_failed",
            "读取项目静态资源失败",
            "Failed to load project static asset",
        )
    })
}

#[allow(clippy::too_many_arguments)]
async fn handle_graphql(
    state: AppState,
    data: Arc<GatewayProjectData>,
    method: String,
    sub_path: String,
    effective_path: String,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    request_text: String,
    body_json: Option<Value>,
    api_index: usize,
    path_params: BTreeMap<String, String>,
    client_ip: Option<String>,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> http::Response<BoxBody> {
    let api_entry = &data.apis[api_index];
    let err_locale = resolve_error_locale_from_headers(&headers);
    let mut vars = clone_project_vars(&data);

    let gql_req = GraphQlRequest::from_http_parts(
        method.clone(),
        effective_path.clone(),
        headers.clone(),
        &query,
        body_json.clone(),
    );

    let Some((ex_entry, resolved_operation_name)) =
        select_graphql_stub(api_entry, &gql_req, &query, &path_params, &vars)
    else {
        let miss_err = BilingualError::new(
            "mock.graphql_not_found",
            "未匹配到对应的 GraphQL 示例桩",
            "No matching GraphQL stub example found",
        );
        let resp_body = gateway_error_json(404, &miss_err, err_locale);
        let resp_headers = gateway_error_headers(&miss_err.code);
        persist_gateway_log(
            &state,
            GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
                project_id: Some(data.project.id),
                api_id: Some(api_entry.id),
                example_id: None,
                protocol: protocol_str(ProtocolKind::Graphql).to_string(),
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
    let template_body_json = enrich_graphql_body_json(
        body_json,
        resolved_operation_name.as_deref(),
        &gql_req,
    );

    let mut pre_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: path_params.clone(),
        metadata: headers.clone(),
        body_json: template_body_json.clone(),
        raw_body: Some(request_text.clone()),
        client_ip: client_ip.clone(),
        env: resolve_request_env_vars(&data, &headers).clone(),
        vars: vars.clone(),
        ..TemplateRequestContext::default()
    });
    if let Value::Object(map) = &mut pre_ctx {
        map.insert(
            "graphql".to_owned(),
            json!({
                "operationName": resolved_operation_name,
                "operation_name": resolved_operation_name,
                "query": gql_req.query,
                "variables": gql_req.variables.clone().unwrap_or_else(|| json!({})),
            }),
        );
    }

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
                        protocol: "graphql".to_string(),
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

    let delay_ms = compute_delay_ms_capped(stub);
    if delay_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
    }

    let mut render_ctx = build_template_context(&TemplateRequestContext {
        method: method.clone(),
        path: effective_path.clone(),
        headers: headers.clone(),
        query: query.clone(),
        path_params: path_params.clone(),
        metadata: headers.clone(),
        body_json: template_body_json,
        raw_body: Some(request_text.clone()),
        client_ip: client_ip.clone(),
        env: resolve_request_env_vars(&data, &headers).clone(),
        vars: vars.clone(),
        ..TemplateRequestContext::default()
    });
    if let Value::Object(map) = &mut render_ctx {
        map.insert(
            "graphql".to_owned(),
            json!({
                "operationName": resolved_operation_name,
                "operation_name": resolved_operation_name,
                "query": gql_req.query,
                "variables": gql_req.variables.clone().unwrap_or_else(|| json!({})),
            }),
        );
    }

    let rendered = match render_stub_body_async(
        stub.response_body.clone(),
        stub.response_format.clone(),
        render_ctx.clone(),
        faker_locale.clone(),
        Arc::clone(&state.outbound_policy),
        Arc::clone(&state.template_render_semaphore),
    )
    .await
    {
        Ok(body) => body,
        Err(err) => {
            let safe_err = scrub_bilingual_error(err, &data.secret_values);
            let err_status = gateway_error_status(&safe_err);
            let resp_body = scrub_text_with_secret_values(
                &gateway_error_json(err_status, &safe_err, err_locale),
                &data.secret_values,
            );
            let resp_headers = gateway_error_headers(&safe_err.code);
            persist_gateway_log(
                &state,
                GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
                    project_id: Some(data.project.id),
                    api_id: Some(api_entry.id),
                    example_id: Some(ex_entry.id),
                    protocol: "graphql".to_string(),
                    api_name: Some(api_entry.spec.name.clone()),
                    example_name: Some(stub.name.clone()),
                    request_method: Some(method),
                    request_path: Some(sub_path),
                    request_headers: headers,
                    request_query: query,
                    request_body: Some(request_text),
                    response_status: Some(i32::from(err_status)),
                    response_headers: resp_headers.clone(),
                    response_body: Some(resp_body.clone()),
                    response_body_raw: Some(stub.response_body.clone()),
                    match_diagnostics: Some(diagnostics_json(
                        "template_error",
                        Some(&safe_err.code),
                    )),
                    latency_ms: Some(elapsed_ms_i32(started_at)),
                    delay_ms: Some(i32::try_from(delay_ms).unwrap_or(i32::MAX)),
                    total_ms: Some(elapsed_ms_i32(started_at)),
                    client_ip,
                    matched_rule: Some("stub_error".to_string()),
                    steps_detail,
                }
            .with_ai_attribution(ai_attribution),
                &data.secret_values,
            )
            .await;
            return build_full_response(err_status, &resp_headers, Bytes::from(resp_body));
        }
    };

    let status_code = if stub.status_code == 0 {
        200
    } else {
        stub.status_code
    };
    let mut resp_headers = render_response_headers_async(
        merge_headers(&data.global_headers, &stub.response_headers),
        render_ctx,
        faker_locale.clone(),
        Arc::clone(&state.outbound_policy),
        Arc::clone(&state.template_render_semaphore),
    )
    .await;
    scrub_headers_map(&mut resp_headers, &data.secret_values);
    resp_headers.retain(|k, _| !k.eq_ignore_ascii_case("content-encoding"));
    if !resp_headers.contains_key("content-type") {
        resp_headers.insert(
            "content-type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        );
    }

    let safe_rendered = scrub_text_with_secret_values(&rendered, &data.secret_values);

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
            protocol: "graphql".to_string(),
            api_name: Some(api_entry.spec.name.clone()),
            example_name: Some(stub.name.clone()),
            request_method: Some(method),
            request_path: Some(sub_path),
            request_headers: headers,
            request_query: query,
            request_body: Some(request_text),
            response_status: Some(i32::from(status_code)),
            response_headers: resp_headers.clone(),
            response_body: Some(safe_rendered.clone()),
            response_body_raw: Some(stub.response_body.clone()),
            match_diagnostics: Some(diagnostics_json("stub", resolved_operation_name.as_deref())),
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

    build_full_response(status_code, &resp_headers, Bytes::from(safe_rendered))
}

fn protocol_str(kind: ProtocolKind) -> &'static str {
    match kind {
        ProtocolKind::Http => "http",
        ProtocolKind::Graphql => "graphql",
        ProtocolKind::Sse => "sse",
        ProtocolKind::Websocket => "websocket",
        ProtocolKind::Grpc => "grpc",
    }
}

fn select_graphql_stub<'a>(
    api: &'a GatewayApiEntry,
    gql_req: &GraphQlRequest,
    query: &BTreeMap<String, String>,
    path_params: &BTreeMap<String, String>,
    vars: &BTreeMap<String, Value>,
) -> Option<(&'a GatewayExampleEntry, Option<String>)> {
    if api.examples.is_empty() {
        return None;
    }

    let effective_variables = gql_req
        .variables
        .as_ref()
        .filter(|v| !v.is_null())
        .or_else(|| {
            gql_req
                .body
                .as_ref()
                .and_then(|b| b.get("variables"))
                .filter(|v| !v.is_null())
        })
        .cloned();

    let vars_match_req = MatchRequest {
        method: gql_req.method.clone(),
        path: gql_req.path.clone(),
        headers: gql_req.headers.clone(),
        body: effective_variables,
        vars: vars.clone(),
        ..MatchRequest::default()
    };
    let full_body_match_req = MatchRequest {
        method: gql_req.method.clone(),
        path: gql_req.path.clone(),
        headers: gql_req.headers.clone(),
        query: query.clone(),
        path_params: path_params.clone(),
        body: gql_req.body.clone(),
        vars: vars.clone(),
        ..MatchRequest::default()
    };

    let mut hits: Vec<(&GatewayExampleEntry, u32, Option<String>)> = Vec::new();
    for entry in &api.examples {
        let ex = &entry.stub;
        let mut operation_name = None;
        let mut operation_operator = MatchOperator::EqualTo;
        let mut var_map = BTreeMap::new();
        let mut body_extra_map = BTreeMap::new();

        for (k, v) in &ex.match_body {
            if matches!(
                k.as_str(),
                "operationName"
                    | "operation_name"
                    | "$.operationName"
                    | "jsonpath:$.operationName"
                    | "$.operation_name"
                    | "jsonpath:$.operation_name"
            ) {
                let (op, val) = extract_string_operator_and_value(v);
                operation_operator = op;
                operation_name = val;
            } else if let Some(rest) = k.strip_prefix("jsonpath:$.variables.") {
                var_map.insert(format!("jsonpath:$.{rest}"), v.clone());
            } else if let Some(rest) = k.strip_prefix("$.variables.") {
                var_map.insert(format!("jsonpath:$.{rest}"), v.clone());
            } else if let Some(rest) = k.strip_prefix("variables.") {
                var_map.insert(format!("jsonpath:$.{rest}"), v.clone());
            } else if matches!(k.as_str(), "query" | "$.query" | "jsonpath:$.query") {
                body_extra_map.insert(k.clone(), v.clone());
            } else {
                var_map.insert(k.clone(), v.clone());
            }
        }

        let has_op_check = operation_name.is_some()
            || matches!(
                operation_operator,
                MatchOperator::Exists | MatchOperator::Absent
            );

        let op_rule = GraphQlStubRule {
            path: String::new(),
            method: None,
            operation_name,
            operation_operator,
            variable_predicates: Vec::new(),
            header_predicates: Vec::new(),
            match_mode: MatchMode::All,
        };
        let op_res = match_graphql(gql_req, &op_rule);

        let header_and_var_predicates = StubCandidate::from_maps(
            &ex.name,
            ex.match_mode,
            ex.is_default,
            ex.sort_order,
            (!ex.match_headers.is_empty()).then_some(&ex.match_headers),
            None,
            None,
            (!var_map.is_empty()).then_some(&var_map),
        )
        .predicates;

        let extra_predicates = StubCandidate::from_maps(
            &ex.name,
            ex.match_mode,
            ex.is_default,
            ex.sort_order,
            None,
            (!ex.match_query.is_empty()).then_some(&ex.match_query),
            (!ex.match_path_params.is_empty()).then_some(&ex.match_path_params),
            (!body_extra_map.is_empty()).then_some(&body_extra_map),
        )
        .predicates;

        let mut total_predicates = 0usize;
        let mut passed_predicates = 0usize;

        if has_op_check {
            total_predicates += 1;
            if op_res.matched {
                passed_predicates += 1;
            }
        }

        for rule in &header_and_var_predicates {
            total_predicates += 1;
            if evaluate_rule(&vars_match_req, rule).matched {
                passed_predicates += 1;
            }
        }

        for rule in &extra_predicates {
            total_predicates += 1;
            if evaluate_rule(&full_body_match_req, rule).matched {
                passed_predicates += 1;
            }
        }

        let matched = if total_predicates == 0 {
            true
        } else {
            match ex.match_mode {
                MatchMode::All => passed_predicates == total_predicates,
                MatchMode::Any => passed_predicates >= 1,
            }
        };
        if !matched {
            continue;
        }

        let score = if ex.is_default {
            0
        } else if total_predicates == 0 {
            1
        } else {
            match ex.match_mode {
                MatchMode::All => 1_000_u32.saturating_add(
                    u32::try_from(total_predicates)
                        .unwrap_or(u32::MAX / 10)
                        .saturating_mul(10),
                ),
                MatchMode::Any => u32::try_from(passed_predicates)
                    .unwrap_or(u32::MAX / 5)
                    .saturating_mul(5),
            }
        };
        hits.push((entry, score, op_res.operation_name));
    }

    hits.sort_by(|(a, a_score, _), (b, b_score, _)| {
        a.stub
            .is_default
            .cmp(&b.stub.is_default)
            .then_with(|| b_score.cmp(a_score))
            .then_with(|| a.stub.sort_order.cmp(&b.stub.sort_order))
            .then_with(|| a.stub.name.cmp(&b.stub.name))
    });

    hits.into_iter().next().map(|(entry, _, op)| (entry, op))
}

/// GraphQL 的 `operationName` 可以省略在 JSON 请求体里（例如部分客户端的 GraphQL Body
/// 只在 query 文本中写 `query GetUser { ... }`，由服务端从 query 推断）。
/// 匹配阶段已按推断出的 operationName 命中示例桩；模板上下文补回 `request.body.operationName`，
/// 避免模板 `${request.body.operationName}` 报 undefined。
pub(crate) fn enrich_graphql_body_json(
    mut body_json: Option<Value>,
    resolved_operation_name: Option<&str>,
    gql_request: &GraphQlRequest,
) -> Option<Value> {
    // GraphQL GET（以及 query 串传输）没有 JSON 请求体：用解析出的 query /
    // operationName / variables 补出一份 request.body，模板里的
    // `${request.body.operationName}` / `${request.body.variables.*}` 才可用。
    if body_json.is_none() {
        let mut synthesized = serde_json::Map::new();
        if let Some(query) = gql_request
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
        {
            synthesized.insert("query".to_owned(), Value::String(query.to_owned()));
        }
        if let Some(op) = resolved_operation_name
            .map(str::trim)
            .filter(|op| !op.is_empty())
            .or(gql_request.operation_name.as_deref())
        {
            synthesized.insert("operationName".to_owned(), Value::String(op.to_owned()));
        }
        if let Some(variables) = gql_request.variables.clone() {
            synthesized.insert("variables".to_owned(), variables);
        }
        if !synthesized.is_empty() {
            body_json = Some(Value::Object(synthesized));
        }
    }
    let Some(Value::Object(map)) = body_json.as_mut() else {
        return body_json;
    };
    let explicit_op = map
        .get("operationName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    if explicit_op.is_none() {
        let fallback_op = map
            .get("operation_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                resolved_operation_name
                    .map(str::trim)
                    .filter(|op| !op.is_empty())
                    .map(ToOwned::to_owned)
            })
            .or_else(|| {
                gql_request
                    .operation_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|op| !op.is_empty())
                    .map(ToOwned::to_owned)
            });
        if let Some(op_name) = fallback_op {
            map.insert("operationName".to_owned(), Value::String(op_name));
        }
    }
    if !map.contains_key("variables") {
        if let Some(variables) = gql_request.variables.clone() {
            map.insert("variables".to_owned(), variables);
        }
    }
    body_json
}

#[cfg(test)]
mod tests {
    use super::enrich_graphql_body_json;
    use serde_json::json;
    use simmock_matcher::GraphQlRequest;

    fn gql_req(
        query: Option<&str>,
        operation_name: Option<&str>,
        variables: Option<serde_json::Value>,
    ) -> GraphQlRequest {
        GraphQlRequest {
            method: "POST".to_owned(),
            path: "/graphql".to_owned(),
            headers: Default::default(),
            body: None,
            query: query.map(ToOwned::to_owned),
            variables,
            operation_name: operation_name.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn enrich_body_json_inserts_inferred_operation_name_when_missing() {
        let body = json!({"query": "query GetUser { hello }", "variables": {"id": "42"}});
        let enriched = enrich_graphql_body_json(
            Some(body),
            Some("GetUser"),
            &gql_req(None, None, None),
        )
        .expect("enriched");
        assert_eq!(enriched["operationName"], json!("GetUser"));
        assert_eq!(enriched["variables"], json!({"id": "42"}));
    }

    #[test]
    fn enrich_body_json_keeps_explicit_operation_name() {
        let body = json!({"query": "query Other { hello }", "operationName": "Other"});
        let enriched = enrich_graphql_body_json(
            Some(body),
            Some("GetUser"),
            &gql_req(None, None, None),
        )
        .expect("enriched");
        assert_eq!(enriched["operationName"], json!("Other"));
    }

    #[test]
    fn enrich_body_json_synthesizes_request_body_for_graphql_get() {
        let req = gql_req(
            Some("query GetUser { hello }"),
            Some("GetUser"),
            Some(json!({"id": "42"})),
        );
        let enriched = enrich_graphql_body_json(None, Some("GetUser"), &req).expect("synthesized");
        assert_eq!(enriched["operationName"], json!("GetUser"));
        assert_eq!(enriched["query"], json!("query GetUser { hello }"));
        assert_eq!(enriched["variables"], json!({"id": "42"}));
    }

    #[test]
    fn enrich_body_json_leaves_non_objects_and_empty_operation_alone() {
        assert_eq!(
            enrich_graphql_body_json(None, Some("GetUser"), &gql_req(None, None, None)),
            Some(json!({"operationName": "GetUser"}))
        );
        assert!(enrich_graphql_body_json(None, None, &gql_req(None, None, None)).is_none());
        let array = json!([1, 2]);
        assert_eq!(
            enrich_graphql_body_json(Some(array.clone()), Some("GetUser"), &gql_req(None, None, None)),
            Some(array)
        );
        let body = json!({"query": "query GetUser { hello }"});
        assert_eq!(
            enrich_graphql_body_json(Some(body.clone()), None, &gql_req(None, None, None)),
            Some(body)
        );
    }
}
