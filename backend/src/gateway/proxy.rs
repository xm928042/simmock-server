use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use http::Response;
use serde_json::{json, Value};
use simmock_matcher::lookup_case_insensitive;
use simmock_runner::{RunnerHttpClient, RunnerHttpRequest};
use simmock_template::{BilingualError, OutboundCaller};
use url::Url;
use uuid::Uuid;

use crate::auth::ProjectRecord;
use crate::bank::{scrub_json_with_secret_values, scrub_text_with_secret_values};
use crate::http_app::MAX_JSON_BODY_BYTES;
use crate::state::AppState;

use super::logs::{diagnostics_json, persist_gateway_log, GatewayLogEntry};
use super::{
    AiGatewayAttribution, build_full_response, elapsed_ms_i32, extract_non_secret_env_vars,
    gateway_error_headers, gateway_error_json,
    is_hop_by_hop_header, scrub_bilingual_error, BoxBody,
    GatewayProjectData,
};

#[derive(Debug, Clone)]
pub struct UpstreamProxyConfig {
    pub enabled: bool,
    pub base_url: Option<String>,
    pub target_env_slug: String,
    pub record_misses: bool,
    pub timeout_s: u64,
}

#[must_use]
pub fn extract_upstream_proxy_config(project: &ProjectRecord) -> Option<UpstreamProxyConfig> {
    let raw = project.upstream_proxy.as_ref()?;
    let obj = raw.as_object()?;
    let enabled = obj
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let base_url = obj
        .get("base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let target_env_slug = obj
        .get("target_env_slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let cfg_record = obj
        .get("record_misses")
        .or_else(|| obj.get("record_on_miss"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let timeout_s = obj
        .get("timeout_s")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 30);
    Some(UpstreamProxyConfig {
        enabled,
        base_url,
        target_env_slug,
        record_misses: project.record_misses || cfg_record,
        timeout_s,
    })
}

fn resolve_proxy_base_url(
    data: &GatewayProjectData,
    cfg: &UpstreamProxyConfig,
) -> Result<String, BilingualError> {
    if let Some(ref direct) = cfg.base_url {
        return Ok(direct.clone());
    }
    let env = if !cfg.target_env_slug.is_empty() {
        data.environments
            .iter()
            .find(|e| e.slug == cfg.target_env_slug)
    } else {
        data.environments
            .iter()
            .find(|e| e.is_default)
            .or_else(|| data.environments.first())
    };
    let Some(env) = env else {
        return Err(BilingualError::new(
            "server.proxy_config_invalid",
            format!("未找到透传代理目标环境 `{}`", cfg.target_env_slug),
            format!(
                "Upstream proxy target environment `{}` not found",
                cfg.target_env_slug
            ),
        ));
    };
    let mut env_vars = BTreeMap::new();
    extract_non_secret_env_vars(&env.variables_json, &mut env_vars);
    env_vars
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("BASE_URL"))
        .and_then(|(_, v)| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            BilingualError::new(
                "server.proxy_config_invalid",
                format!("透传代理环境 `{}` 缺少非敏感变量 BASE_URL", env.slug),
                format!(
                    "Upstream proxy environment `{}` is missing non-secret BASE_URL",
                    env.slug
                ),
            )
        })
}

fn build_upstream_target_url(
    base_url: &str,
    sub_path: &str,
    raw_query: Option<&str>,
) -> Result<String, BilingualError> {
    let trimmed_base = base_url.trim().trim_end_matches('/');
    let path_part = if sub_path.starts_with('/') {
        sub_path.to_owned()
    } else {
        format!("/{sub_path}")
    };
    let joined = match raw_query.filter(|q| !q.is_empty()) {
        Some(q) => format!("{trimmed_base}{path_part}?{q}"),
        None => format!("{trimmed_base}{path_part}"),
    };
    Url::parse(&joined).map_err(|e| {
        BilingualError::new(
            "server.proxy_invalid_url",
            format!("构造透传目标 URL 失败: {e}"),
            format!("Failed to build upstream target URL: {e}"),
        )
    })?;
    Ok(joined)
}

fn is_sensitive_forwarding_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host"
            | "content-length"
            | "authorization"
            | "proxy-authorization"
            | "cookie"
            | "x-mock-token"
            | "x-simmock-hop"
            | "forwarded"
            | "x-forwarded-for"
            | "x-forwarded-host"
            | "x-forwarded-proto"
            | "x-real-ip"
    )
}

fn is_sensitive_recorded_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "cookie" | "set-cookie" | "x-api-key"
    )
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_upstream_proxy(
    state: AppState,
    data: Arc<GatewayProjectData>,
    proxy_cfg: UpstreamProxyConfig,
    method: String,
    sub_path: String,
    raw_query: Option<String>,
    stripped_path: Option<String>,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    body_bytes: Bytes,
    request_text: String,
    client_ip: Option<String>,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> Response<BoxBody> {
    let base_url = match resolve_proxy_base_url(&data, &proxy_cfg) {
        Ok(u) => u,
        Err(err) => {
            return finish_proxy_error(
                &state,
                &data,
                method,
                sub_path,
                headers,
                query,
                request_text,
                &err,
                client_ip,
                started_at,
                ai_attribution,
            )
            .await;
        }
    };

    let target_url = match build_upstream_target_url(&base_url, &sub_path, raw_query.as_deref()) {
        Ok(u) => u,
        Err(err) => {
            return finish_proxy_error(
                &state,
                &data,
                method,
                sub_path,
                headers,
                query,
                request_text,
                &err,
                client_ip,
                started_at,
                ai_attribution,
            )
            .await;
        }
    };

    const MAX_PROXY_HOPS: u32 = 5;
    const MAX_PROXY_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

    let current_hop = match lookup_case_insensitive(&headers, "x-simmock-hop") {
        None => 0,
        Some(raw) => raw.trim().parse::<u32>().unwrap_or(u32::MAX),
    };
    if current_hop >= MAX_PROXY_HOPS {
        let hop_err = BilingualError::new(
            "server.proxy_hop_limit_exceeded",
            format!("透传代理跳数 ({current_hop}) 超过上限 ({MAX_PROXY_HOPS})，已终止防环路"),
            format!("Upstream passthrough hop count ({current_hop}) reached maximum limit ({MAX_PROXY_HOPS})"),
        );
        return finish_proxy_error(
            &state,
            &data,
            method,
            sub_path,
            headers,
            query,
            request_text,
            &hop_err,
            client_ip,
            started_at,
            ai_attribution,
        )
        .await;
    }
    let next_hop = current_hop.saturating_add(1);

    let mut proxy_headers = BTreeMap::new();
    for (k, v) in &headers {
        if !is_hop_by_hop_header(k) && !is_sensitive_forwarding_header(k) {
            proxy_headers.insert(k.clone(), v.clone());
        }
    }
    proxy_headers.insert("x-simmock-hop".to_owned(), next_hop.to_string());

    let mut proxy_req = RunnerHttpRequest::new(method.clone(), target_url);
    proxy_req.headers = proxy_headers;
    proxy_req.follow_redirects = false;
    proxy_req.timeout_ms = Some(proxy_cfg.timeout_s.clamp(1, 30) * 1_000);
    proxy_req.max_response_bytes = MAX_PROXY_RESPONSE_BYTES;
    if !body_bytes.is_empty() {
        proxy_req.body = Some(body_bytes.to_vec());
    }

    let proxy_client = RunnerHttpClient::new(
        Arc::clone(&state.outbound_policy),
        OutboundCaller::MockPassthrough,
    )
    .with_local_mock_port(state.listen_port());

    let (upstream_resp, was_truncated) =
        match proxy_client.execute_with_hop_truncatable(proxy_req, next_hop).await {
        Ok(res) => res,
        Err(err) => {
            let mapped = if err.code.starts_with("outbound.") {
                BilingualError::new("server.proxy_blocked", err.zh, err.en)
            } else {
                BilingualError::new("server.proxy_failed", err.zh, err.en)
            };
            return finish_proxy_error(
                &state,
                &data,
                method,
                sub_path,
                headers,
                query,
                request_text,
                &mapped,
                client_ip,
                started_at,
                ai_attribution,
            )
            .await;
        }
    };

    let drop_content_encoding = upstream_resp.decompressed_from.is_some();
    let mut clean_resp_headers = BTreeMap::new();
    for (k, v) in &upstream_resp.headers {
        if !is_hop_by_hop_header(k)
            && !k.eq_ignore_ascii_case("content-length")
            && !(drop_content_encoding && k.eq_ignore_ascii_case("content-encoding"))
            && !k.eq_ignore_ascii_case("x-mock-fallback")
            && !k.eq_ignore_ascii_case("x-mock-truncated")
        {
            clean_resp_headers.insert(k.clone(), v.clone());
        }
    }
    clean_resp_headers.insert("x-mock-fallback".to_owned(), "upstream".to_owned());
    if was_truncated {
        clean_resp_headers.insert("x-mock-truncated".to_owned(), "1".to_owned());
    }

    let response_text = String::from_utf8_lossy(&upstream_resp.body).into_owned();
    let mut recorded_ids: Option<(Uuid, Uuid, String)> = None;

    if proxy_cfg.record_misses {
        if let Some(recorded_path) = stripped_path.as_deref() {
            if upstream_resp.body.len() <= MAX_JSON_BODY_BYTES {
                if let Ok(utf8_body) = std::str::from_utf8(&upstream_resp.body) {
                    match record_missed_stub(
                        &state,
                        data.project.id,
                        &method,
                        recorded_path,
                        upstream_resp.status,
                        &clean_resp_headers,
                        utf8_body,
                        &data.secret_values,
                    )
                    .await
                    {
                        Ok(ids) => recorded_ids = Some(ids),
                        Err(err) => {
                            tracing::warn!(error = %err, "Failed to record upstream proxy miss stub");
                        }
                    }
                }
            }
        }
    }

    let total_ms = elapsed_ms_i32(started_at);
    let (api_id, example_id, example_name, matched_rule) = match recorded_ids {
        Some((aid, eid, ename)) => (Some(aid), Some(eid), Some(ename), "proxy_recorded"),
        None => (None, None, None, "proxy"),
    };

    persist_gateway_log(
        &state,
        GatewayLogEntry {
            ai_step_id: None,
            ai_actor: None,
            project_id: Some(data.project.id),
            api_id,
            example_id,
            protocol: "http".to_string(),
            api_name: None,
            example_name,
            request_method: Some(method),
            request_path: Some(sub_path),
            request_headers: headers,
            request_query: query,
            request_body: Some(request_text),
            response_status: Some(i32::from(upstream_resp.status)),
            response_headers: clean_resp_headers.clone(),
            response_body: Some(response_text),
            response_body_raw: None,
            match_diagnostics: Some(diagnostics_json(
                matched_rule,
                Some(&upstream_resp.final_url),
            )),
            latency_ms: Some(total_ms),
            delay_ms: Some(0),
            total_ms: Some(total_ms),
            client_ip,
            matched_rule: Some(matched_rule.to_string()),
            steps_detail: None,
        }
            .with_ai_attribution(ai_attribution),
        &data.secret_values,
    )
    .await;

    build_full_response(
        upstream_resp.status,
        &clean_resp_headers,
        Bytes::from(upstream_resp.body),
    )
}

#[allow(clippy::too_many_arguments)]
async fn record_missed_stub(
    state: &AppState,
    project_id: Uuid,
    method: &str,
    recorded_path: &str,
    status_code: u16,
    resp_headers: &BTreeMap<String, String>,
    response_text: &str,
    secret_values: &[String],
) -> Result<(Uuid, Uuid, String), crate::error::ServerError> {
    let norm_method = method.trim().to_ascii_uppercase();
    let norm_path = if recorded_path.trim().is_empty() {
        "/"
    } else {
        recorded_path.trim()
    };
    if norm_method.chars().count() > 16 || norm_path.chars().count() > 512 {
        return Err(crate::error::ServerError::validation_failed(
            "未命中请求的方法或路径超出可录制长度上限",
            "Missed request method or path exceeds recordable column length limits",
        ));
    }
    let raw_api_name = format!("{norm_method} {norm_path}");
    let api_name: String = if raw_api_name.chars().count() > 120 {
        raw_api_name.chars().take(120).collect()
    } else {
        raw_api_name
    };

    let mut clean_recorded_headers = serde_json::Map::new();
    for (k, v) in resp_headers {
        if is_sensitive_recorded_header(k) {
            continue;
        }
        clean_recorded_headers.insert(
            k.clone(),
            Value::String(scrub_text_with_secret_values(v, secret_values)),
        );
    }
    let mut resp_headers_val = Value::Object(clean_recorded_headers);
    scrub_json_with_secret_values(&mut resp_headers_val, secret_values);

    let scrubbed_body = if let Ok(mut parsed) = serde_json::from_str::<Value>(response_text) {
        scrub_json_with_secret_values(&mut parsed, secret_values);
        serde_json::to_string(&parsed)
            .unwrap_or_else(|_| scrub_text_with_secret_values(response_text, secret_values))
    } else {
        scrub_text_with_secret_values(response_text, secret_values)
    };

    let response_format = if resp_headers
        .get("content-type")
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("json"))
    {
        "json"
    } else {
        "text"
    };

    let mut tx = state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project_id).await?;

    let canonical_api_hash = simmock_protocol::canonical_sha256(&json!({
        "protocol": "http",
        "method": norm_method,
        "path": norm_path,
        "match_type": "exact",
        "name": api_name,
    }))
    .unwrap_or_default();

    let api_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_apis (
            project_id, protocol, method, path, match_type, priority, sort_order, name, canonical_hash
        )
        VALUES ($1, 'http', $2, $3, 'exact', 0, 0, $4, $5)
        ON CONFLICT (project_id, protocol, method, path)
        DO UPDATE SET updated_at = NOW()
        RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(&norm_method)
    .bind(norm_path)
    .bind(&api_name)
    .bind(&canonical_api_hash)
    .fetch_one(&mut *tx)
    .await?;

    let short_uid = Uuid::new_v4().simple().to_string();
    let example_name = format!("recorded-{}", &short_uid[..12]);
    let status_i32 = i32::from(status_code).clamp(100, 599);

    let example_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_api_examples (
            api_id, name, match_headers, match_query, match_body, match_mode,
            match_path_params, pre_steps, status_code, response_headers, response_body,
            response_format, asset_refs, response_delay, delay_strategy, is_recorded,
            is_default, sort_order, latest_version_no
        )
        VALUES (
            $1, $2, '{}'::jsonb, '{}'::jsonb, '{}'::jsonb, 'all',
            '{}'::jsonb, '[]'::jsonb, $3, $4, $5,
            $6, '[]'::jsonb, 0, 'none', TRUE,
            FALSE, 0, 1
        )
        RETURNING id
        "#,
    )
    .bind(api_id)
    .bind(&example_name)
    .bind(status_i32)
    .bind(&resp_headers_val)
    .bind(&scrubbed_body)
    .bind(response_format)
    .fetch_one(&mut *tx)
    .await?;

    let snapshot = json!({
        "name": example_name,
        "match_headers": {},
        "match_query": {},
        "match_body": {},
        "match_mode": "all",
        "match_path_params": {},
        "pre_steps": [],
        "status_code": status_i32,
        "response_headers": resp_headers_val,
        "response_body": scrubbed_body,
        "response_format": response_format,
        "asset_refs": [],
        "response_delay": 0,
        "delay_strategy": "none",
        "delay_min": null,
        "delay_max": null,
        "asset_delivery": null,
        "is_recorded": true,
        "is_default": false,
        "sort_order": 0,
        "sse_events": null,
        "ws_rules": null
    });

    sqlx::query(
        r#"
        INSERT INTO simmock_example_versions (
            example_id, version_no, snapshot, source, created_by
        )
        VALUES ($1, 1, $2, 'recorded', NULL)
        "#,
    )
    .bind(example_id)
    .bind(&snapshot)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    state.invalidate_gateway_cache(project_id).await;
    Ok((api_id, example_id, example_name))
}

#[allow(clippy::too_many_arguments)]
async fn finish_proxy_error(
    state: &AppState,
    data: &GatewayProjectData,
    method: String,
    sub_path: String,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    request_text: String,
    err: &BilingualError,
    client_ip: Option<String>,
    started_at: Instant,
    ai_attribution: Option<&AiGatewayAttribution>,
) -> Response<BoxBody> {
    let err_locale = simmock_template::resolve_error_locale_from_headers(&headers);
    let safe_err = scrub_bilingual_error(err.clone(), &data.secret_values);
    let resp_body = scrub_text_with_secret_values(
        &gateway_error_json(502, &safe_err, err_locale),
        &data.secret_values,
    );
    let resp_headers = gateway_error_headers(&safe_err.code);
    let total_ms = elapsed_ms_i32(started_at);

    persist_gateway_log(
        state,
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
            response_status: Some(502),
            response_headers: resp_headers.clone(),
            response_body: Some(resp_body.clone()),
            response_body_raw: None,
            match_diagnostics: Some(diagnostics_json("proxy_error", Some(&safe_err.code))),
            latency_ms: Some(total_ms),
            delay_ms: Some(0),
            total_ms: Some(total_ms),
            client_ip,
            matched_rule: Some("proxy_error".to_string()),
            steps_detail: None,
        }
            .with_ai_attribution(ai_attribution),
        &data.secret_values,
    )
    .await;

    build_full_response(502, &resp_headers, Bytes::from(resp_body))
}
