use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_runner::{RunnerHttpClient, RunnerHttpRequest};
use simmock_template::OutboundCaller;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::ai::{
    decrypt_ai_api_key, scrub_ai_secrets, trim_chat_history_to_budget, ChatTurn,
    ContextBudgetReport,
};
use crate::error::ServerError;
use crate::state::AppState;

/// Raw row loaded from `simmock_ai_configs` with numeric price fields cast to `double precision`.
#[derive(Debug, Clone, FromRow)]
pub struct AiConfigRow {
    pub id: Uuid,
    pub scope: String,
    pub owner_user_id: Option<Uuid>,
    pub name: String,
    pub base_url: String,
    pub api_key_ciphertext: Option<String>,
    pub model: String,
    pub timeout_s: i32,
    pub max_tokens: Option<i32>,
    pub context_window: Option<i32>,
    pub probe_mode: String,
    pub api_format: String,
    pub proxy_url: Option<String>,
    pub is_enabled: bool,
    pub thinking_meta: Option<Value>,
    pub input_price_per_1m: Option<f64>,
    pub output_price_per_1m: Option<f64>,
    pub remark: String,
    pub is_default: bool,
    pub default_all: bool,
    pub supports_vision: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Resolution result for the assistant panel / stream.
#[derive(Debug, Clone)]
pub struct EffectiveConfigResolution {
    pub config: Option<AiConfigRow>,
    pub selected_config_invalid: bool,
}

/// SQL select list matching [`AiConfigRow`] (`NUMERIC` columns cast to `double precision`).
pub const AI_CONFIG_SELECT_COLS: &str = r#"
    id, scope, owner_user_id, name, base_url, api_key_ciphertext, model,
    timeout_s, max_tokens, context_window, probe_mode, api_format, proxy_url,
    is_enabled, thinking_meta,
    input_price_per_1m::double precision AS input_price_per_1m,
    output_price_per_1m::double precision AS output_price_per_1m,
    remark, is_default, default_all, supports_vision, created_at, updated_at
"#;

/// Checks whether `user_id` is currently authorized and enabled to invoke `cfg`.
pub async fn is_config_accessible_to_user(
    pool: &PgPool,
    cfg: &AiConfigRow,
    user_id: Uuid,
) -> Result<bool, ServerError> {
    if !cfg.is_enabled {
        return Ok(false);
    }
    if cfg.scope == "personal" {
        return Ok(cfg.owner_user_id == Some(user_id));
    }

    // System scope: check user opt-out preference first.
    let user_pref: Option<bool> = sqlx::query_scalar(
        "SELECT is_enabled FROM simmock_ai_config_user_prefs WHERE system_config_id = $1 AND user_id = $2",
    )
    .bind(cfg.id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    if user_pref == Some(false) {
        return Ok(false);
    }

    if cfg.default_all {
        return Ok(true);
    }

    let granted: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_config_user_grants WHERE system_config_id = $1 AND user_id = $2",
    )
    .bind(cfg.id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(granted.is_some())
}

/// Resolves the effective AI configuration strictly respecting an explicit override if provided,
/// or falling back through user preference -> personal default -> granted system default.
pub async fn resolve_ai_config_for_request(
    pool: &PgPool,
    user_id: Uuid,
    explicit_config_id: Option<Uuid>,
    conversation_pinned_id: Option<Uuid>,
) -> Result<EffectiveConfigResolution, ServerError> {
    if let Some(cfg_id) = explicit_config_id {
        let query = format!("SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1");
        let cfg = sqlx::query_as::<_, AiConfigRow>(&query)
            .bind(cfg_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| {
                ServerError::not_found("指定的 AI 模型配置不存在", "Specified AI config not found")
            })?;
        if !is_config_accessible_to_user(pool, &cfg, user_id).await? {
            return Err(ServerError::forbidden(
                "当前账号未获授权使用该 AI 模型配置，或该配置已停用",
                "Current user is not authorized for the specified AI config or it is disabled",
            ));
        }
        return Ok(EffectiveConfigResolution {
            config: Some(cfg),
            selected_config_invalid: false,
        });
    }

    let mut selected_config_invalid = false;
    if let Some(pinned_id) = conversation_pinned_id {
        let query = format!("SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1");
        if let Some(cfg) = sqlx::query_as::<_, AiConfigRow>(&query)
            .bind(pinned_id)
            .fetch_optional(pool)
            .await?
        {
            if is_config_accessible_to_user(pool, &cfg, user_id).await? {
                return Ok(EffectiveConfigResolution {
                    config: Some(cfg),
                    selected_config_invalid: false,
                });
            }
        }
        selected_config_invalid = true;
    }

    let user_default_id: Option<Uuid> =
        sqlx::query_scalar("SELECT default_ai_config_id FROM simmock_users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?
            .flatten();

    if let Some(uid_cfg) = user_default_id {
        let query = format!("SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1");
        if let Some(cfg) = sqlx::query_as::<_, AiConfigRow>(&query)
            .bind(uid_cfg)
            .fetch_optional(pool)
            .await?
        {
            if is_config_accessible_to_user(pool, &cfg, user_id).await? {
                return Ok(EffectiveConfigResolution {
                    config: Some(cfg),
                    selected_config_invalid,
                });
            }
        }
    }

    // Personal default, then any enabled personal config.
    let personal_query = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE scope = 'personal' AND owner_user_id = $1 AND is_enabled = TRUE
         ORDER BY is_default DESC, updated_at DESC
         LIMIT 1"
    );
    if let Some(cfg) = sqlx::query_as::<_, AiConfigRow>(&personal_query)
        .bind(user_id)
        .fetch_optional(pool)
        .await?
    {
        return Ok(EffectiveConfigResolution {
            config: Some(cfg),
            selected_config_invalid,
        });
    }

    // System candidates sorted by default flag first.
    let sys_query = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE scope = 'system' AND is_enabled = TRUE
         ORDER BY is_default DESC, updated_at DESC"
    );
    let system_rows = sqlx::query_as::<_, AiConfigRow>(&sys_query)
        .fetch_all(pool)
        .await?;
    for cfg in system_rows {
        if is_config_accessible_to_user(pool, &cfg, user_id).await? {
            return Ok(EffectiveConfigResolution {
                config: Some(cfg),
                selected_config_invalid,
            });
        }
    }

    Ok(EffectiveConfigResolution {
        config: None,
        selected_config_invalid,
    })
}

/// Output produced by an OpenAI-compatible chat/responses invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderCompletionOutput {
    pub text: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
    pub total_tokens: i32,
    pub cost_usd: Option<f64>,
    pub budget: ContextBudgetReport,
}

/// Result from probing a provider's connectivity and model list.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderProbeResult {
    pub ok: bool,
    pub detail: String,
    pub url: String,
    pub models: Vec<String>,
    pub tried: Vec<String>,
}

fn decrypt_config_key_opt(
    master_key: &str,
    cfg: &AiConfigRow,
    override_plaintext: Option<&str>,
) -> Result<Option<Zeroizing<String>>, ServerError> {
    if let Some(raw) = override_plaintext {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(Some(Zeroizing::new(trimmed.to_string())));
        }
    }
    match cfg.api_key_ciphertext.as_deref() {
        Some(ct) if !ct.trim().is_empty() => {
            let plain = decrypt_ai_api_key(master_key, cfg.id, &cfg.scope, cfg.owner_user_id, ct)?;
            Ok(Some(Zeroizing::new(plain)))
        }
        _ => Ok(None),
    }
}

fn compute_cost_usd(
    cfg: &AiConfigRow,
    prompt_tokens: i32,
    completion_tokens: i32,
) -> Option<f64> {
    let in_p = cfg.input_price_per_1m;
    let out_p = cfg.output_price_per_1m;
    if in_p.is_none() && out_p.is_none() {
        return None;
    }
    let cost = (f64::from(prompt_tokens.max(0)) / 1_000_000.0) * in_p.unwrap_or(0.0)
        + (f64::from(completion_tokens.max(0)) / 1_000_000.0) * out_p.unwrap_or(0.0);
    if cost.is_finite() && cost >= 0.0 {
        Some((cost * 1_000_000.0).round() / 1_000_000.0)
    } else {
        None
    }
}

/// Inserts a usage row into `simmock_ai_usage` (with `cost_usd` cast as `numeric(12, 6)`).
#[allow(clippy::too_many_arguments)]
pub async fn record_ai_usage(
    pool: &PgPool,
    project_id: Option<Uuid>,
    user_id: Uuid,
    cfg: &AiConfigRow,
    prompt_tokens: i32,
    completion_tokens: i32,
    total_tokens: i32,
    cost_usd: Option<f64>,
    purpose: &str,
) -> Result<(), ServerError> {
    sqlx::query(
        r#"
        INSERT INTO simmock_ai_usage (
            project_id, user_id, ai_config_id, model,
            prompt_tokens, completion_tokens, total_tokens, cost_usd, purpose
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8::numeric(12, 6), $9)
        "#,
    )
    .bind(project_id)
    .bind(user_id)
    .bind(cfg.id)
    .bind(&cfg.model)
    .bind(prompt_tokens.max(0))
    .bind(completion_tokens.max(0))
    .bind(total_tokens.max(0))
    .bind(cost_usd)
    .bind(purpose)
    .execute(pool)
    .await?;
    Ok(())
}

fn build_openai_chat_messages(turns: &[ChatTurn]) -> Vec<Value> {
    turns
        .iter()
        .map(|turn| {
            if turn.image_data_urls.is_empty() {
                json!({
                    "role": turn.role,
                    "content": turn.content
                })
            } else {
                let mut parts = vec![json!({ "type": "text", "text": turn.content })];
                for data_url in &turn.image_data_urls {
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": { "url": data_url }
                    }));
                }
                json!({
                    "role": turn.role,
                    "content": parts
                })
            }
        })
        .collect()
}

fn build_openai_responses_input(turns: &[ChatTurn]) -> Vec<Value> {
    turns
        .iter()
        .map(|turn| {
            if turn.image_data_urls.is_empty() {
                json!({
                    "role": turn.role,
                    "content": [{ "type": "input_text", "text": turn.content }]
                })
            } else {
                let mut parts = vec![json!({ "type": "input_text", "text": turn.content })];
                for data_url in &turn.image_data_urls {
                    parts.push(json!({
                        "type": "input_image",
                        "image_url": data_url
                    }));
                }
                json!({
                    "role": turn.role,
                    "content": parts
                })
            }
        })
        .collect()
}

fn extract_chat_content(v: &Value) -> String {
    if let Some(s) = v
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
    {
        return s.to_string();
    }
    if let Some(parts) = v
        .pointer("/choices/0/message/content")
        .and_then(Value::as_array)
    {
        let mut buf = String::new();
        for p in parts {
            if let Some(t) = p.get("text").and_then(Value::as_str) {
                buf.push_str(t);
            }
        }
        return buf;
    }
    String::new()
}

fn extract_responses_content(v: &Value) -> String {
    if let Some(s) = v.get("output_text").and_then(Value::as_str) {
        return s.to_string();
    }
    if let Some(items) = v.get("output").and_then(Value::as_array) {
        let mut buf = String::new();
        for item in items {
            if let Some(contents) = item.get("content").and_then(Value::as_array) {
                for c in contents {
                    if let Some(t) = c.get("text").and_then(Value::as_str) {
                        buf.push_str(t);
                    }
                }
            }
        }
        if !buf.is_empty() {
            return buf;
        }
    }
    extract_chat_content(v)
}

type ParsedSseUsage = (i32, i32, i32);

fn parse_sse_delta_stream(raw: &str) -> Option<(String, Option<ParsedSseUsage>)> {
    if !raw.contains("data:") {
        return None;
    }
    let mut text = String::new();
    let mut usage: Option<(i32, i32, i32)> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        if let Some(delta) = val.pointer("/choices/0/delta/content").and_then(Value::as_str) {
            text.push_str(delta);
        } else if val.get("type").and_then(Value::as_str) == Some("response.output_text.delta") {
            if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                text.push_str(delta);
            }
        }
        if let Some(u) = val
            .get("usage")
            .or_else(|| val.pointer("/response/usage"))
            .and_then(Value::as_object)
        {
            let p = u
                .get("prompt_tokens")
                .or_else(|| u.get("input_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let c = u
                .get("completion_tokens")
                .or_else(|| u.get("output_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let t = u
                .get("total_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(i64::from(p + c)) as i32;
            usage = Some((p, c, t));
        }
    }
    if text.is_empty() && usage.is_none() {
        None
    } else {
        Some((text, usage))
    }
}

/// Calls an OpenAI-compatible provider cleanly through [`RunnerHttpClient`] (with `OutboundPolicy`).
pub async fn invoke_provider_completion(
    state: &AppState,
    cfg: &AiConfigRow,
    system_prompt: &str,
    history: &[ChatTurn],
    latest_user_turn: &ChatTurn,
    json_mode: bool,
) -> Result<ProviderCompletionOutput, ServerError> {
    let key_opt = decrypt_config_key_opt(&state.config.master_key, cfg, None)?;
    let secret_slices: Vec<&str> = key_opt.iter().map(|s| s.as_str()).collect();
    let (turns, budget) = trim_chat_history_to_budget(
        system_prompt,
        history,
        latest_user_turn,
        cfg.context_window,
        cfg.max_tokens,
    );

    let base = cfg.base_url.trim_end_matches('/');
    let (target_url, payload) = if cfg.api_format == "openai_responses" {
        let mut obj = serde_json::Map::new();
        obj.insert("model".into(), json!(cfg.model));
        obj.insert("input".into(), Value::Array(build_openai_responses_input(&turns)));
        if let Some(max_tok) = cfg.max_tokens.filter(|v| *v > 0) {
            obj.insert("max_output_tokens".into(), json!(max_tok));
        }
        if json_mode {
            obj.insert("text".into(), json!({ "format": { "type": "json_object" } }));
        }
        (format!("{base}/responses"), Value::Object(obj))
    } else {
        let mut obj = serde_json::Map::new();
        obj.insert("model".into(), json!(cfg.model));
        obj.insert(
            "messages".into(),
            Value::Array(build_openai_chat_messages(&turns)),
        );
        if let Some(max_tok) = cfg.max_tokens.filter(|v| *v > 0) {
            obj.insert("max_tokens".into(), json!(max_tok));
        }
        if json_mode {
            obj.insert("response_format".into(), json!({ "type": "json_object" }));
        }
        (format!("{base}/chat/completions"), Value::Object(obj))
    };

    let body_bytes = serde_json::to_vec(&payload).map_err(|_| ServerError::internal_error())?;
    let mut headers = BTreeMap::new();
    headers.insert("content-type".to_string(), "application/json".to_string());
    headers.insert("accept".to_string(), "application/json, text/event-stream".to_string());
    if let Some(ref k) = key_opt {
        headers.insert("authorization".to_string(), format!("Bearer {}", k.as_str()));
    }

    const MAX_AI_PROVIDER_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
    let mut req = RunnerHttpRequest::new("POST", target_url);
    req.headers = headers;
    req.body = Some(body_bytes);
    req.timeout_ms = Some(u64::try_from(cfg.timeout_s.clamp(5, 180)).unwrap_or(180) * 1_000);
    req.max_response_bytes = MAX_AI_PROVIDER_RESPONSE_BYTES;
    req.follow_redirects = false;

    let effective_proxy = cfg
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| state.settings_snapshot().ai_default_proxy);
    let client = RunnerHttpClient::new(Arc::clone(&state.outbound_policy), OutboundCaller::RunnerStep)
        .with_proxy_url(effective_proxy);
    let resp = client.execute(req).await.map_err(|err| {
        let clean_zh = scrub_ai_secrets(&err.zh, &secret_slices);
        let clean_en = scrub_ai_secrets(&err.en, &secret_slices);
        if err.code.starts_with("outbound.") {
            ServerError::forbidden(clean_zh, clean_en)
        } else {
            ServerError::new(
                http::StatusCode::BAD_GATEWAY,
                "server.ai_upstream_failed",
                format!("AI 模型上游请求失败：{clean_zh}"),
                format!("AI provider upstream request failed: {clean_en}"),
            )
        }
    })?;

    if !(200..300).contains(&resp.status) {
        let snippet: String = resp.body_text().chars().take(320).collect();
        let clean_snip = scrub_ai_secrets(&snippet, &secret_slices);
        return Err(ServerError::new(
            http::StatusCode::BAD_GATEWAY,
            "server.ai_upstream_error",
            format!("AI 模型接口返回异常状态 {}：{}", resp.status, clean_snip),
            format!("AI provider returned HTTP {}: {}", resp.status, clean_snip),
        ));
    }

    let (answer, prompt_tokens, completion_tokens, total_tokens) =
        if let Some(json_val) = resp.json() {
            drop(resp);
            let text = if cfg.api_format == "openai_responses" {
                extract_responses_content(&json_val)
            } else {
                extract_chat_content(&json_val)
            };
            let usage = json_val.get("usage").and_then(Value::as_object);
            let p_tok = usage
                .and_then(|u| u.get("prompt_tokens").or_else(|| u.get("input_tokens")))
                .and_then(Value::as_i64)
                .map(|v| v as i32)
                .unwrap_or(budget.estimated_input_tokens);
            let c_tok = usage
                .and_then(|u| u.get("completion_tokens").or_else(|| u.get("output_tokens")))
                .and_then(Value::as_i64)
                .map(|v| v as i32)
                .unwrap_or_else(|| crate::ai::estimate_tokens(&text));
            let t_tok = usage
                .and_then(|u| u.get("total_tokens"))
                .and_then(Value::as_i64)
                .map(|v| v as i32)
                .unwrap_or_else(|| p_tok.saturating_add(c_tok));
            (text, p_tok, c_tok, t_tok)
        } else {
            let raw_text = resp.body_text();
            drop(resp);
            if let Some((sse_text, sse_usage)) = parse_sse_delta_stream(&raw_text) {
                let (p_tok, c_tok, t_tok) = sse_usage.unwrap_or_else(|| {
                    let c = crate::ai::estimate_tokens(&sse_text);
                    (
                        budget.estimated_input_tokens,
                        c,
                        budget.estimated_input_tokens.saturating_add(c),
                    )
                });
                (sse_text, p_tok, c_tok, t_tok)
            } else {
                return Err(ServerError::new(
                    http::StatusCode::BAD_GATEWAY,
                    "server.ai_upstream_invalid",
                    "AI 模型响应既非有效 JSON 也非有效 SSE 流",
                    "AI provider returned neither valid JSON nor valid SSE response",
                ));
            }
        };

    let clean_answer = scrub_ai_secrets(&answer, &secret_slices);
    let cost_usd = compute_cost_usd(cfg, prompt_tokens, completion_tokens);
    Ok(ProviderCompletionOutput {
        text: clean_answer,
        prompt_tokens,
        completion_tokens,
        total_tokens,
        cost_usd,
        budget,
    })
}

/// Probes an OpenAI-compatible provider config (`/models` and/or lightweight completion ping).
pub async fn probe_ai_provider(
    state: &AppState,
    cfg: &AiConfigRow,
    override_api_key: Option<&str>,
    override_model: Option<&str>,
) -> Result<ProviderProbeResult, ServerError> {
    let key_opt = decrypt_config_key_opt(&state.config.master_key, cfg, override_api_key)?;
    let secret_slices: Vec<&str> = key_opt.iter().map(|s| s.as_str()).collect();
    let effective_proxy = cfg
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| state.settings_snapshot().ai_default_proxy);
    let client = RunnerHttpClient::new(Arc::clone(&state.outbound_policy), OutboundCaller::RunnerStep)
        .with_proxy_url(effective_proxy);
    let base = cfg.base_url.trim_end_matches('/');
    let model = override_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.model)
        .to_string();

    let mut tried = Vec::new();
    let models_url = format!("{base}/models");

    const MAX_AI_PROBE_RESPONSE_BYTES: usize = 1_048_576;
    if cfg.probe_mode != "completion_only" {
        tried.push(models_url.clone());
        let mut req = RunnerHttpRequest::new("GET", models_url.clone());
        req.timeout_ms = Some(15_000);
        req.max_response_bytes = MAX_AI_PROBE_RESPONSE_BYTES;
        req.follow_redirects = false;
        req.headers
            .insert("accept".to_string(), "application/json".to_string());
        if let Some(ref k) = key_opt {
            req.headers
                .insert("authorization".to_string(), format!("Bearer {}", k.as_str()));
        }
        match client.execute(req).await {
            Ok(resp) if (200..300).contains(&resp.status) => {
                let mut models = Vec::new();
                if let Some(data) = resp.json().and_then(|v| v.get("data").and_then(Value::as_array).cloned()) {
                    for item in data {
                        if let Some(id) = item.get("id").and_then(Value::as_str) {
                            models.push(id.to_string());
                        }
                    }
                }
                return Ok(ProviderProbeResult {
                    ok: true,
                    detail: if models.is_empty() {
                        "Provider /models endpoint reachable".to_string()
                    } else {
                        format!("Found {} models", models.len())
                    },
                    url: models_url,
                    models,
                    tried,
                });
            }
            Ok(resp) if cfg.probe_mode == "models_only" => {
                let snip: String = resp.body_text().chars().take(240).collect();
                let clean = scrub_ai_secrets(&snip, &secret_slices);
                return Ok(ProviderProbeResult {
                    ok: false,
                    detail: format!("HTTP {}: {}", resp.status, clean),
                    url: models_url,
                    models: Vec::new(),
                    tried,
                });
            }
            Err(err) if err.code.starts_with("outbound.") || cfg.probe_mode == "models_only" => {
                let clean_en = scrub_ai_secrets(&err.en, &secret_slices);
                if err.code.starts_with("outbound.") {
                    let clean_zh = scrub_ai_secrets(&err.zh, &secret_slices);
                    return Err(ServerError::forbidden(clean_zh, clean_en));
                }
                return Ok(ProviderProbeResult {
                    ok: false,
                    detail: clean_en,
                    url: models_url,
                    models: Vec::new(),
                    tried,
                });
            }
            _ => {}
        }
    }

    // Fallback or completion_only probe.
    let comp_url = if cfg.api_format == "openai_responses" {
        format!("{base}/responses")
    } else {
        format!("{base}/chat/completions")
    };
    tried.push(comp_url.clone());

    let ping_body = if cfg.api_format == "openai_responses" {
        json!({
            "model": model,
            "input": [{ "role": "user", "content": [{ "type": "input_text", "text": "ping" }] }],
            "max_output_tokens": 8
        })
    } else {
        json!({
            "model": model,
            "messages": [{ "role": "user", "content": "ping" }],
            "max_tokens": 8
        })
    };

    let mut req = RunnerHttpRequest::new("POST", comp_url.clone());
    req.timeout_ms = Some(20_000);
    req.max_response_bytes = MAX_AI_PROBE_RESPONSE_BYTES;
    req.follow_redirects = false;
    req.headers
        .insert("content-type".to_string(), "application/json".to_string());
    if let Some(ref k) = key_opt {
        req.headers
            .insert("authorization".to_string(), format!("Bearer {}", k.as_str()));
    }
    req.body = serde_json::to_vec(&ping_body).ok();

    match client.execute(req).await {
        Ok(resp) if (200..300).contains(&resp.status) => Ok(ProviderProbeResult {
            ok: true,
            detail: "Completion probe succeeded".to_string(),
            url: comp_url,
            models: vec![model],
            tried,
        }),
        Ok(resp) => {
            let snip: String = resp.body_text().chars().take(240).collect();
            let clean = scrub_ai_secrets(&snip, &secret_slices);
            Ok(ProviderProbeResult {
                ok: false,
                detail: format!("HTTP {}: {}", resp.status, clean),
                url: comp_url,
                models: Vec::new(),
                tried,
            })
        }
        Err(err) => {
            let clean_en = scrub_ai_secrets(&err.en, &secret_slices);
            if err.code.starts_with("outbound.") {
                let clean_zh = scrub_ai_secrets(&err.zh, &secret_slices);
                return Err(ServerError::forbidden(clean_zh, clean_en));
            }
            Ok(ProviderProbeResult {
                ok: false,
                detail: clean_en,
                url: comp_url,
                models: Vec::new(),
                tried,
            })
        }
    }
}
