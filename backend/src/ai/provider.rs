use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_runner::{
    RunnerHttpClient, RunnerHttpRequest, RunnerHttpResponse, SseClient, SseClientRequest,
    SseReceivedEvent,
};
use simmock_template::{BilingualError, OutboundCaller};
use sqlx::{FromRow, PgPool};
use tokio::sync::mpsc;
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

/// Incremental delta emitted by a streaming provider response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderStreamChunk {
    pub delta: Option<String>,
    pub reasoning: Option<String>,
}

/// A normalized tool call emitted by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderToolCall {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// Structured JSON or tool-call result from [`invoke_provider_messages`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderJsonOrToolOutput {
    pub text: String,
    pub json: Option<Value>,
    pub tool_calls: Vec<ProviderToolCall>,
    pub message: Value,
    pub finish_reason: Option<String>,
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

fn invalid_json_error() -> ServerError {
    ServerError::new(
        http::StatusCode::BAD_GATEWAY,
        "server.ai_upstream_invalid",
        "AI 模型输出无法解析为有效 JSON",
        "AI provider output could not be parsed as valid JSON",
    )
}

/// Removes reasoning/thinking XML blocks from model output.
#[must_use]
pub fn strip_thinking_blocks(raw: &str) -> String {
    const OPEN_TAGS: [&str; 2] = ["\x3cthink\x3e", "\x3cthinking\x3e"];
    const CLOSE_TAGS: [&str; 2] = ["\x3c/think\x3e", "\x3c/thinking\x3e"];

    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    loop {
        let mut open_pos: Option<(usize, usize)> = None;
        for (idx, tag) in OPEN_TAGS.iter().enumerate() {
            if let Some(pos) = rest.find(tag) {
                let replace = match open_pos {
                    None => true,
                    Some((best, _)) => pos < best,
                };
                if replace {
                    open_pos = Some((pos, idx));
                }
            }
        }
        let Some((pos, tag_idx)) = open_pos else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let after_open = &rest[pos + OPEN_TAGS[tag_idx].len()..];
        let Some(close_pos) = after_open.find(CLOSE_TAGS[tag_idx]) else {
            break;
        };
        rest = &after_open[close_pos + CLOSE_TAGS[tag_idx].len()..];
    }
    out.replace("\x3c/think\x3e", "")
        .replace("\x3c/thinking\x3e", "")
}

fn remove_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_str = false;
    let mut escaped = false;
    let mut idx = 0;
    while idx < chars.len() {
        let c = chars[idx];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            idx += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            idx += 1;
            continue;
        }
        if c == ',' {
            let mut lookahead = idx + 1;
            while lookahead < chars.len() && chars[lookahead].is_whitespace() {
                lookahead += 1;
            }
            if lookahead < chars.len() && matches!(chars[lookahead], '}' | ']') {
                idx += 1;
                continue;
            }
        }
        out.push(c);
        idx += 1;
    }
    out
}

fn extract_markdown_fences(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut buf = String::new();
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_fence {
                out.push(std::mem::take(&mut buf));
                in_fence = false;
            } else {
                in_fence = true;
                buf.clear();
            }
            continue;
        }
        if in_fence {
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(line);
        }
    }
    if in_fence && !buf.is_empty() {
        out.push(buf);
    }
    out
}

fn balanced_json_candidates(input: &str) -> Vec<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < bytes.len() {
        let first = bytes[idx];
        if first == b'{' || first == b'[' {
            let mut stack: Vec<u8> = vec![if first == b'{' { b'}' } else { b']' }];
            let mut in_str = false;
            let mut escaped = false;
            let mut cursor = idx + 1;
            while cursor < bytes.len() && !stack.is_empty() {
                let c = bytes[cursor];
                if in_str {
                    if escaped {
                        escaped = false;
                    } else if c == b'\\' {
                        escaped = true;
                    } else if c == b'"' {
                        in_str = false;
                    }
                } else {
                    match c {
                        b'"' => in_str = true,
                        b'{' => stack.push(b'}'),
                        b'[' => stack.push(b']'),
                        b'}' | b']' => {
                            if stack.last() == Some(&c) {
                                stack.pop();
                            } else {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                cursor += 1;
            }
            if stack.is_empty() {
                if let Some(slice) = input.get(idx..cursor) {
                    out.push(slice.to_string());
                }
            }
        }
        idx += 1;
    }
    out
}

fn parse_json_candidate(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    let cleaned = remove_trailing_commas(trimmed);
    if cleaned != trimmed {
        if let Ok(value) = serde_json::from_str::<Value>(&cleaned) {
            return Some(value);
        }
    }
    None
}

/// Deterministically extracts a JSON value from model output, tolerating `...` reasoning
/// blocks, Markdown code fences, surrounding prose, and trailing commas.
pub fn extract_json_value(raw: &str) -> Result<Value, ServerError> {
    let stripped = strip_thinking_blocks(raw);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return Err(invalid_json_error());
    }
    if let Some(value) = parse_json_candidate(trimmed) {
        return Ok(value);
    }
    for block in extract_markdown_fences(trimmed) {
        if let Some(value) = parse_json_candidate(&block) {
            return Ok(value);
        }
    }
    for candidate in balanced_json_candidates(trimmed) {
        if let Some(value) = parse_json_candidate(&candidate) {
            return Ok(value);
        }
    }
    Err(invalid_json_error())
}

fn scrub_json_value(value: &Value, secrets: &[&str]) -> Value {
    match value {
        Value::String(s) => Value::String(scrub_ai_secrets(s, secrets)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| scrub_json_value(v, secrets)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), scrub_json_value(v, secrets)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn map_stream_bilingual_error(err: BilingualError, secrets: &[&str]) -> ServerError {
    let forbidden = err.code.starts_with("outbound.");
    let clean_zh = scrub_ai_secrets(&err.zh, secrets);
    let clean_en = scrub_ai_secrets(&err.en, secrets);
    if forbidden {
        ServerError::forbidden(clean_zh, clean_en)
    } else {
        ServerError::new(
            http::StatusCode::BAD_GATEWAY,
            "server.ai_upstream_failed",
            format!("AI 模型上游请求失败：{clean_zh}"),
            format!("AI provider upstream request failed: {clean_en}"),
        )
    }
}

fn error_mentions_status(err: &BilingualError, status: &str) -> bool {
    err.code.contains(status) || err.zh.contains(status) || err.en.contains(status)
}

fn is_retryable_stream_status_error(err: &BilingualError) -> bool {
    error_mentions_status(err, "400") || error_mentions_status(err, "422")
}

fn extract_usage_tuple(val: &Value) -> Option<(i32, i32, i32)> {
    let usage = val
        .get("usage")
        .or_else(|| val.pointer("/response/usage"))
        .and_then(Value::as_object)?;
    let prompt = usage
        .get("prompt_tokens")
        .or_else(|| usage.get("input_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let completion = usage
        .get("completion_tokens")
        .or_else(|| usage.get("output_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let total = usage
        .get("total_tokens")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(prompt.saturating_add(completion));
    Some((prompt, completion, total))
}

fn extract_text_or_parts(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => {
            let mut buf = String::new();
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    buf.push_str(text);
                }
            }
            if buf.is_empty() {
                None
            } else {
                Some(buf)
            }
        }
        _ => None,
    }
}

fn extract_stream_content(val: &Value) -> Option<String> {
    if let Some(content) = val.pointer("/choices/0/delta/content") {
        if let Some(text) = extract_text_or_parts(content) {
            return Some(text);
        }
    }
    if val.get("type").and_then(Value::as_str) == Some("response.output_text.delta") {
        if let Some(delta) = val.get("delta").and_then(Value::as_str) {
            return Some(delta.to_string());
        }
    }
    None
}

fn extract_stream_reasoning(val: &Value) -> Option<String> {
    if let Some(s) = val
        .pointer("/choices/0/delta/reasoning_content")
        .and_then(Value::as_str)
        .or_else(|| {
            val.pointer("/choices/0/delta/reasoning")
                .and_then(Value::as_str)
        })
    {
        return Some(s.to_string());
    }
    let event_type = val.get("type").and_then(Value::as_str);
    if matches!(
        event_type,
        Some("response.reasoning_summary_text.delta" | "response.reasoning_text.delta")
    ) {
        if let Some(delta) = val.get("delta").and_then(Value::as_str) {
            return Some(delta.to_string());
        }
    }
    None
}

fn extract_stream_error_message(val: &Value) -> Option<String> {
    if let Some(err) = val.get("error") {
        if let Some(s) = err.as_str() {
            return Some(s.to_string());
        }
        if let Some(s) = err.get("message").and_then(Value::as_str) {
            return Some(s.to_string());
        }
        return Some(err.to_string());
    }
    if val.get("type").and_then(Value::as_str) == Some("response.failed") {
        if let Some(s) = val
            .pointer("/response/error/message")
            .and_then(Value::as_str)
        {
            return Some(s.to_string());
        }
    }
    None
}

fn partial_prefix_suffix_len(s: &str, tag: &str) -> usize {
    let s_bytes = s.as_bytes();
    let tag_bytes = tag.as_bytes();
    let max_len = s_bytes.len().min(tag_bytes.len().saturating_sub(1));
    for len in (1..=max_len).rev() {
        if s_bytes[s_bytes.len() - len..] == tag_bytes[..len] {
            return len;
        }
    }
    0
}

#[derive(Default)]
struct ThinkingStreamFilter {
    in_think: bool,
    pending: String,
}

impl ThinkingStreamFilter {
    const OPEN: &'static str = "\x3cthink\x3e";
    const CLOSE: &'static str = "\x3c/think\x3e";

    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            if self.in_think {
                if let Some(pos) = self.pending.find(Self::CLOSE) {
                    self.pending.drain(..pos + Self::CLOSE.len());
                    self.in_think = false;
                    continue;
                }
                let keep_len = partial_prefix_suffix_len(&self.pending, Self::CLOSE);
                let drop_len = self.pending.len() - keep_len;
                if drop_len > 0 {
                    self.pending.drain(..drop_len);
                }
                break;
            }
            if let Some(pos) = self.pending.find(Self::OPEN) {
                out.push_str(&self.pending[..pos]);
                self.pending.drain(..pos + Self::OPEN.len());
                self.in_think = true;
                continue;
            }
            let keep_len = partial_prefix_suffix_len(&self.pending, Self::OPEN);
            let emit_len = self.pending.len() - keep_len;
            if emit_len > 0 {
                out.push_str(&self.pending[..emit_len]);
                self.pending.drain(..emit_len);
            }
            break;
        }
        out
    }

    fn finish(&mut self) -> String {
        if self.in_think {
            self.pending.clear();
            String::new()
        } else {
            std::mem::take(&mut self.pending)
        }
    }
}

struct StreamConsumerOutcome {
    text: String,
    saw_data: bool,
    emitted: bool,
    usage: Option<(i32, i32, i32)>,
    error: Option<String>,
}

enum SseAttemptOutcome {
    Success(ProviderCompletionOutput),
    RetryWithoutStreamOptions,
    Fallback,
    Fatal(ServerError),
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
    let default_proxy = state.settings_snapshot().ai_default_proxy;
    let effective_proxy_pw = extract_proxy_password(
        cfg.proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| default_proxy.as_deref().map(str::trim)),
    );
    let secret_slices = collect_provider_secret_slices(key_opt.as_ref(), effective_proxy_pw.as_ref());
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
    req.timeout_ms = Some(u64::try_from(cfg.timeout_s.clamp(5, 600)).unwrap_or(600) * 1_000);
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

fn provider_request_headers(api_key: Option<&str>) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    headers.insert("content-type".to_string(), "application/json".to_string());
    headers.insert(
        "accept".to_string(),
        "application/json, text/event-stream".to_string(),
    );
    if let Some(key) = api_key {
        if !key.trim().is_empty() {
            headers.insert("authorization".to_string(), format!("Bearer {key}"));
        }
    }
    headers
}

fn extract_proxy_password(proxy_url: Option<&str>) -> Option<Zeroizing<String>> {
    let raw = proxy_url?.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    parsed
        .password()
        .filter(|pw| !pw.is_empty())
        .map(|pw| Zeroizing::new(pw.to_string()))
}

fn collect_provider_secret_slices<'a>(
    api_key: Option<&'a Zeroizing<String>>,
    proxy_pw: Option<&'a Zeroizing<String>>,
) -> Vec<&'a str> {
    let mut slices = Vec::new();
    if let Some(k) = api_key {
        slices.push(k.as_str());
    }
    if let Some(p) = proxy_pw {
        slices.push(p.as_str());
    }
    slices
}

fn build_provider_runner_client(state: &AppState, cfg: &AiConfigRow) -> RunnerHttpClient {
    let effective_proxy = cfg
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| state.settings_snapshot().ai_default_proxy);
    RunnerHttpClient::new(Arc::clone(&state.outbound_policy), OutboundCaller::RunnerStep)
        .with_proxy_url(effective_proxy)
}

fn build_provider_stream_payload(
    cfg: &AiConfigRow,
    turns: &[ChatTurn],
    json_mode: bool,
    include_stream_options: bool,
) -> Value {
    if cfg.api_format == "openai_responses" {
        let mut obj = serde_json::Map::new();
        obj.insert("model".into(), json!(cfg.model));
        obj.insert(
            "input".into(),
            Value::Array(build_openai_responses_input(turns)),
        );
        if let Some(max_tok) = cfg.max_tokens.filter(|v| *v > 0) {
            obj.insert("max_output_tokens".into(), json!(max_tok));
        }
        if json_mode {
            obj.insert(
                "text".into(),
                json!({ "format": { "type": "json_object" } }),
            );
        }
        obj.insert("stream".into(), json!(true));
        Value::Object(obj)
    } else {
        let mut obj = serde_json::Map::new();
        obj.insert("model".into(), json!(cfg.model));
        obj.insert(
            "messages".into(),
            Value::Array(build_openai_chat_messages(turns)),
        );
        if let Some(max_tok) = cfg.max_tokens.filter(|v| *v > 0) {
            obj.insert("max_tokens".into(), json!(max_tok));
        }
        if json_mode {
            obj.insert("response_format".into(), json!({ "type": "json_object" }));
        }
        obj.insert("stream".into(), json!(true));
        if include_stream_options {
            obj.insert(
                "stream_options".into(),
                json!({ "include_usage": true }),
            );
        }
        Value::Object(obj)
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_provider_stream_attempt(
    sse_client: &SseClient,
    cfg: &AiConfigRow,
    target_url: &str,
    payload: &Value,
    headers: &BTreeMap<String, String>,
    secret_slices: &[&str],
    chunk_tx: &Option<mpsc::Sender<ProviderStreamChunk>>,
    budget: &ContextBudgetReport,
) -> SseAttemptOutcome {
    let Ok(body_bytes) = serde_json::to_vec(payload) else {
        return SseAttemptOutcome::Fallback;
    };
    let timeout_ms = Some(u64::try_from(cfg.timeout_s.clamp(5, 600)).unwrap_or(600) * 1_000);
    let sse_req = SseClientRequest {
        url: target_url.to_string(),
        body: Some(body_bytes),
        timeout_ms,
        max_events: Some(100_000),
        method: "POST".to_string(),
        max_response_bytes: Some(8 * 1024 * 1024),
        headers: headers.clone(),
        unlimited_stream: false,
    };
    let (sse_tx, mut sse_rx) = mpsc::channel::<SseReceivedEvent>(64);
    let exec_fut = sse_client.execute_streaming(sse_req, Some(sse_tx));
    let consume_fut = async {
        let mut filter = ThinkingStreamFilter::default();
        let mut text = String::new();
        let mut saw_data = false;
        let mut emitted = false;
        let mut usage: Option<(i32, i32, i32)> = None;
        let mut stream_error: Option<String> = None;
        let mut client_gone = false;
        while let Some(event) = sse_rx.recv().await {
            let payload_str = event.data.trim();
            if payload_str.is_empty() || payload_str == "[DONE]" {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(payload_str) else {
                continue;
            };
            saw_data = true;
            if let Some(found) = extract_usage_tuple(&val) {
                usage = Some(found);
            }
            if let Some(err_msg) = extract_stream_error_message(&val) {
                stream_error = Some(scrub_ai_secrets(&err_msg, secret_slices));
                continue;
            }
            let reasoning = extract_stream_reasoning(&val)
                .map(|r| scrub_ai_secrets(&r, secret_slices))
                .filter(|r| !r.is_empty());
            let delta = extract_stream_content(&val)
                .map(|c| scrub_ai_secrets(&c, secret_slices))
                .filter(|c| !c.is_empty())
                .map(|c| filter.push(&c))
                .filter(|d| !d.is_empty());
            if delta.is_some() || reasoning.is_some() {
                emitted = true;
                if let Some(ref d) = delta {
                    text.push_str(d);
                }
                let chunk = ProviderStreamChunk { delta, reasoning };
                if let Some(tx) = chunk_tx {
                    if tx.send(chunk).await.is_err() {
                        client_gone = true;
                        break;
                    }
                }
            }
        }
        if !client_gone {
            let flushed = filter.finish();
            if !flushed.is_empty() {
                emitted = true;
                text.push_str(&flushed);
                if let Some(tx) = chunk_tx {
                    if tx
                        .send(ProviderStreamChunk {
                            delta: Some(flushed),
                            reasoning: None,
                        })
                        .await
                        .is_err()
                    {
                        client_gone = true;
                    }
                }
            }
        }
        StreamConsumerOutcome {
            text,
            saw_data,
            emitted,
            usage,
            error: if client_gone { None } else { stream_error },
        }
    };
    let (exec_res, outcome) = tokio::join!(exec_fut, consume_fut);

    if let Some(err_msg) = &outcome.error {
        if !outcome.emitted {
            return SseAttemptOutcome::Fatal(ServerError::new(
                http::StatusCode::BAD_GATEWAY,
                "server.ai_upstream_error",
                format!("AI 模型流式返回错误：{err_msg}"),
                format!("AI provider stream returned error: {err_msg}"),
            ));
        }
    }

    match exec_res {
        Ok(_result) => {
            if !outcome.saw_data && !outcome.emitted {
                return SseAttemptOutcome::Fallback;
            }
            let text = scrub_ai_secrets(&strip_thinking_blocks(&outcome.text), secret_slices);
            let (prompt_tokens, completion_tokens, total_tokens) =
                outcome.usage.unwrap_or_else(|| {
                    let completion = crate::ai::estimate_tokens(&text);
                    (
                        budget.estimated_input_tokens,
                        completion,
                        budget.estimated_input_tokens.saturating_add(completion),
                    )
                });
            let cost_usd = compute_cost_usd(cfg, prompt_tokens, completion_tokens);
            SseAttemptOutcome::Success(ProviderCompletionOutput {
                text,
                prompt_tokens,
                completion_tokens,
                total_tokens,
                cost_usd,
                budget: budget.clone(),
            })
        }
        Err(err) => {
            if outcome.emitted {
                return SseAttemptOutcome::Fatal(map_stream_bilingual_error(
                    err,
                    secret_slices,
                ));
            }
            if err.code.starts_with("outbound.") {
                return SseAttemptOutcome::Fatal(map_stream_bilingual_error(
                    err,
                    secret_slices,
                ));
            }
            if is_retryable_stream_status_error(&err) {
                SseAttemptOutcome::RetryWithoutStreamOptions
            } else {
                SseAttemptOutcome::Fallback
            }
        }
    }
}

/// Streams an OpenAI-compatible provider response incrementally, forwarding scrubbed
/// [`ProviderStreamChunk`] values to `chunk_tx` and falling back to a non-streaming completion
/// when the upstream rejects streaming/`stream_options` or responds with plain JSON.
pub async fn invoke_provider_stream(
    state: &AppState,
    cfg: &AiConfigRow,
    system_prompt: &str,
    history: &[ChatTurn],
    latest_user_turn: &ChatTurn,
    json_mode: bool,
    chunk_tx: Option<mpsc::Sender<ProviderStreamChunk>>,
) -> Result<ProviderCompletionOutput, ServerError> {
    let key_opt = decrypt_config_key_opt(&state.config.master_key, cfg, None)?;
    let default_proxy = state.settings_snapshot().ai_default_proxy;
    let effective_proxy_pw = extract_proxy_password(
        cfg.proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| default_proxy.as_deref().map(str::trim)),
    );
    let secret_slices = collect_provider_secret_slices(key_opt.as_ref(), effective_proxy_pw.as_ref());
    let (turns, budget) = trim_chat_history_to_budget(
        system_prompt,
        history,
        latest_user_turn,
        cfg.context_window,
        cfg.max_tokens,
    );
    let base = cfg.base_url.trim_end_matches('/');
    let target_url = if cfg.api_format == "openai_responses" {
        format!("{base}/responses")
    } else {
        format!("{base}/chat/completions")
    };
    let headers = provider_request_headers(key_opt.as_ref().map(|s| s.as_str()));
    let sse_client = SseClient::from_http_client(build_provider_runner_client(state, cfg));

    let mut include_stream_options = cfg.api_format == "openai_chat";
    let mut payload = build_provider_stream_payload(cfg, &turns, json_mode, include_stream_options);
    loop {
        match run_provider_stream_attempt(
            &sse_client,
            cfg,
            &target_url,
            &payload,
            &headers,
            &secret_slices,
            &chunk_tx,
            &budget,
        )
        .await
        {
            SseAttemptOutcome::Success(output) => return Ok(output),
            SseAttemptOutcome::Fatal(err) => return Err(err),
            SseAttemptOutcome::RetryWithoutStreamOptions if include_stream_options => {
                include_stream_options = false;
                payload = build_provider_stream_payload(cfg, &turns, json_mode, false);
            }
            SseAttemptOutcome::RetryWithoutStreamOptions | SseAttemptOutcome::Fallback => break,
        }
    }

    let mut output = invoke_provider_completion(
        state,
        cfg,
        system_prompt,
        history,
        latest_user_turn,
        json_mode,
    )
    .await?;
    output.text = strip_thinking_blocks(&output.text);
    if let Some(tx) = &chunk_tx {
        if !output.text.is_empty() {
            let _ = tx
                .send(ProviderStreamChunk {
                    delta: Some(output.text.clone()),
                    reasoning: None,
                })
                .await;
        }
    }
    Ok(output)
}

fn build_responses_input_from_messages(messages: &[Value]) -> Value {
    Value::Array(
        messages
            .iter()
            .map(|msg| {
                let Some(map) = msg.as_object() else {
                    return msg.clone();
                };
                let mut cloned = map.clone();
                if let Some(Value::String(text)) = cloned.get("content").cloned() {
                    cloned.insert(
                        "content".into(),
                        json!([{ "type": "input_text", "text": text }]),
                    );
                }
                Value::Object(cloned)
            })
            .collect(),
    )
}

fn build_fallback_instruction(tools: Option<&[Value]>) -> String {
    let names: Vec<&str> = tools
        .unwrap_or(&[])
        .iter()
        .filter_map(|tool| {
            tool.pointer("/function/name")
                .or_else(|| tool.get("name"))
                .and_then(Value::as_str)
        })
        .collect();
    if names.is_empty() {
        "Return only a single valid JSON object with no Markdown fences or extra prose.".to_string()
    } else {
        format!(
            "Tool calling is unavailable. Return only a single valid JSON object with no Markdown fences or extra prose. If you need to call a tool, use {{\"tool_calls\":[{{\"name\":\"...\",\"arguments\":{{}}}}]}} with one of these tool names: {}.",
            names.join(", ")
        )
    }
}

fn build_provider_messages_payload(
    cfg: &AiConfigRow,
    messages: &[Value],
    tools: Option<&[Value]>,
    json_mode: bool,
    fallback_text_protocol: bool,
) -> Value {
    let has_tools = tools.is_some_and(|items| !items.is_empty());
    if cfg.api_format == "openai_responses" {
        let mut input = build_responses_input_from_messages(messages);
        if fallback_text_protocol {
            if let Value::Array(items) = &mut input {
                items.insert(
                    0,
                    json!({
                        "role": "system",
                        "content": [{ "type": "input_text", "text": build_fallback_instruction(tools) }]
                    }),
                );
            }
        }
        let mut obj = serde_json::Map::new();
        obj.insert("model".into(), json!(cfg.model));
        obj.insert("input".into(), input);
        if let Some(max_tok) = cfg.max_tokens.filter(|v| *v > 0) {
            obj.insert("max_output_tokens".into(), json!(max_tok));
        }
        if !fallback_text_protocol {
            if json_mode {
                obj.insert(
                    "text".into(),
                    json!({ "format": { "type": "json_object" } }),
                );
            }
            if has_tools {
                if let Some(items) = tools {
                    obj.insert("tools".into(), Value::Array(items.to_vec()));
                }
            }
        }
        Value::Object(obj)
    } else {
        let mut chat_messages = messages.to_vec();
        if fallback_text_protocol {
            chat_messages.insert(
                0,
                json!({
                    "role": "system",
                    "content": build_fallback_instruction(tools)
                }),
            );
        }
        let mut obj = serde_json::Map::new();
        obj.insert("model".into(), json!(cfg.model));
        obj.insert("messages".into(), Value::Array(chat_messages));
        if let Some(max_tok) = cfg.max_tokens.filter(|v| *v > 0) {
            obj.insert("max_tokens".into(), json!(max_tok));
        }
        if !fallback_text_protocol {
            if json_mode {
                obj.insert("response_format".into(), json!({ "type": "json_object" }));
            }
            if has_tools {
                if let Some(items) = tools {
                    obj.insert("tools".into(), Value::Array(items.to_vec()));
                }
            }
        }
        Value::Object(obj)
    }
}

async fn execute_provider_json_request(
    state: &AppState,
    cfg: &AiConfigRow,
    target_url: &str,
    payload: &Value,
    api_key: Option<&str>,
    secret_slices: &[&str],
) -> Result<RunnerHttpResponse, ServerError> {
    let body = serde_json::to_vec(payload).map_err(|_| ServerError::internal_error())?;
    let mut req = RunnerHttpRequest::new("POST", target_url.to_string());
    req.headers = provider_request_headers(api_key);
    req.body = Some(body);
    req.timeout_ms = Some(u64::try_from(cfg.timeout_s.clamp(5, 600)).unwrap_or(600) * 1_000);
    req.max_response_bytes = 4 * 1024 * 1024;
    req.follow_redirects = false;
    let client = build_provider_runner_client(state, cfg);
    client.execute(req).await.map_err(|err| {
        let clean_zh = scrub_ai_secrets(&err.zh, secret_slices);
        let clean_en = scrub_ai_secrets(&err.en, secret_slices);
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
    })
}

fn upstream_http_status_error(status: u16, raw_body: &str, secrets: &[&str]) -> ServerError {
    let snippet: String = raw_body.chars().take(320).collect();
    let clean = scrub_ai_secrets(&snippet, secrets);
    ServerError::new(
        http::StatusCode::BAD_GATEWAY,
        "server.ai_upstream_error",
        format!("AI 模型接口返回异常状态 {status}：{clean}"),
        format!("AI provider returned HTTP {status}: {clean}"),
    )
}

fn parse_provider_tool_calls(value: Option<&Value>, secrets: &[&str]) -> Vec<ProviderToolCall> {
    let Some(value) = value else {
        return Vec::new();
    };
    let items: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![value],
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for (idx, item) in items.into_iter().enumerate() {
        let function = item.get("function");
        let name = function
            .and_then(|f| f.get("name"))
            .or_else(|| item.get("name"))
            .and_then(Value::as_str);
        let Some(name) = name else {
            continue;
        };
        let raw_arguments = function
            .and_then(|f| f.get("arguments"))
            .or_else(|| item.get("arguments"))
            .or_else(|| item.get("input"));
        let arguments = match raw_arguments {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s)
                .unwrap_or_else(|_| Value::String(scrub_ai_secrets(s, secrets))),
            Some(v) => scrub_json_value(v, secrets),
            None => json!({}),
        };
        let id = item
            .get("id")
            .or_else(|| item.get("call_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("call_{}", idx + 1));
        out.push(ProviderToolCall {
            id,
            name: scrub_ai_secrets(name, secrets),
            arguments,
        });
    }
    out
}

fn parse_fallback_tool_calls(value: &Value, secrets: &[&str]) -> Vec<ProviderToolCall> {
    if let Some(calls_value) = value.get("tool_calls") {
        let calls = parse_provider_tool_calls(Some(calls_value), secrets);
        if !calls.is_empty() {
            return calls;
        }
    }
    if value.get("name").is_some() || value.pointer("/function/name").is_some() {
        return parse_provider_tool_calls(Some(value), secrets);
    }
    if let Some(tool_name) = value.get("tool").and_then(Value::as_str) {
        let raw_arguments = value.get("arguments").or_else(|| value.get("input"));
        let arguments = match raw_arguments {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s)
                .unwrap_or_else(|_| Value::String(scrub_ai_secrets(s, secrets))),
            Some(v) => scrub_json_value(v, secrets),
            None => json!({}),
        };
        return vec![ProviderToolCall {
            id: value
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| "call_1".to_string()),
            name: scrub_ai_secrets(tool_name, secrets),
            arguments,
        }];
    }
    Vec::new()
}

fn build_messages_budget(cfg: &AiConfigRow, messages: &[Value]) -> ContextBudgetReport {
    let context_window = cfg
        .context_window
        .filter(|v| *v > 0)
        .unwrap_or(crate::ai::DEFAULT_CONTEXT_WINDOW_TOKENS);
    let reserved_output = cfg
        .max_tokens
        .filter(|v| *v > 0)
        .unwrap_or(crate::ai::DEFAULT_MAX_OUTPUT_TOKENS)
        .min((context_window / 2).max(256));
    let safety_margin = (context_window / 20).clamp(64, 1_024);
    let available_input = (context_window - reserved_output - safety_margin).max(128);
    let serialized = serde_json::to_string(messages).unwrap_or_default();
    let estimated_input = crate::ai::estimate_tokens(&serialized);
    ContextBudgetReport {
        context_window,
        reserved_output_tokens: reserved_output,
        available_input_tokens: available_input,
        estimated_input_tokens: estimated_input,
        trimmed_messages: 0,
    }
}

/// Invokes an OpenAI-compatible provider with a multi-turn `messages` array and optional
/// `tools`, automatically degrading to a plain-text structured prompt when the upstream rejects
/// `tools` or `response_format`.
pub async fn invoke_provider_messages(
    state: &AppState,
    cfg: &AiConfigRow,
    messages: &[Value],
    tools: Option<&[Value]>,
    json_mode: bool,
) -> Result<ProviderJsonOrToolOutput, ServerError> {
    let key_opt = decrypt_config_key_opt(&state.config.master_key, cfg, None)?;
    let default_proxy = state.settings_snapshot().ai_default_proxy;
    let effective_proxy_pw = extract_proxy_password(
        cfg.proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| default_proxy.as_deref().map(str::trim)),
    );
    let secret_slices = collect_provider_secret_slices(key_opt.as_ref(), effective_proxy_pw.as_ref());
    let base = cfg.base_url.trim_end_matches('/');
    let target_url = if cfg.api_format == "openai_responses" {
        format!("{base}/responses")
    } else {
        format!("{base}/chat/completions")
    };
    let api_key = key_opt.as_ref().map(|s| s.as_str());

    let mut used_fallback = false;
    let first_payload = build_provider_messages_payload(cfg, messages, tools, json_mode, false);
    let mut resp = execute_provider_json_request(
        state,
        cfg,
        &target_url,
        &first_payload,
        api_key,
        &secret_slices,
    )
    .await?;
    let has_structured_options = tools.is_some_and(|items| !items.is_empty()) || json_mode;
    if !(200..300).contains(&resp.status) && matches!(resp.status, 400 | 422) && has_structured_options {
        used_fallback = true;
        let fallback_payload = build_provider_messages_payload(cfg, messages, tools, json_mode, true);
        resp = execute_provider_json_request(
            state,
            cfg,
            &target_url,
            &fallback_payload,
            api_key,
            &secret_slices,
        )
        .await?;
    }
    if !(200..300).contains(&resp.status) {
        return Err(upstream_http_status_error(
            resp.status,
            &resp.body_text(),
            &secret_slices,
        ));
    }
    let root = resp.json().ok_or_else(invalid_json_error)?;
    let budget = build_messages_budget(cfg, messages);

    let (raw_text, message, finish_reason, mut tool_calls) = if cfg.api_format == "openai_responses" {
        let text = extract_responses_content(&root);
        let message = root.get("output").cloned().unwrap_or(Value::Null);
        let finish_reason = root
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_string);
        let calls = parse_provider_tool_calls(root.get("output"), &secret_slices);
        (text, message, finish_reason, calls)
    } else {
        let message = root
            .pointer("/choices/0/message")
            .cloned()
            .unwrap_or(Value::Null);
        let text = message
            .get("content")
            .and_then(extract_text_or_parts)
            .unwrap_or_default();
        let finish_reason = root
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        let calls = parse_provider_tool_calls(message.get("tool_calls"), &secret_slices);
        (text, message, finish_reason, calls)
    };

    let clean_text = scrub_ai_secrets(&strip_thinking_blocks(&raw_text), &secret_slices);
    let json = if raw_text.trim().is_empty() {
        None
    } else {
        extract_json_value(&raw_text)
            .ok()
            .map(|value| scrub_json_value(&value, &secret_slices))
    };
    if tool_calls.is_empty()
        && used_fallback
        && tools.is_some_and(|items| !items.is_empty())
    {
        if let Some(ref parsed) = json {
            tool_calls = parse_fallback_tool_calls(parsed, &secret_slices);
        }
    }

    let usage = root.get("usage").and_then(Value::as_object);
    let prompt_tokens = usage
        .and_then(|u| u.get("prompt_tokens").or_else(|| u.get("input_tokens")))
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(budget.estimated_input_tokens);
    let completion_tokens = usage
        .and_then(|u| {
            u.get("completion_tokens")
                .or_else(|| u.get("output_tokens"))
        })
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or_else(|| crate::ai::estimate_tokens(&clean_text));
    let total_tokens = usage
        .and_then(|u| u.get("total_tokens"))
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or_else(|| prompt_tokens.saturating_add(completion_tokens));
    let cost_usd = compute_cost_usd(cfg, prompt_tokens, completion_tokens);

    Ok(ProviderJsonOrToolOutput {
        text: clean_text,
        json,
        tool_calls,
        message: scrub_json_value(&message, &secret_slices),
        finish_reason,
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
    let effective_proxy = cfg
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| state.settings_snapshot().ai_default_proxy);
    let proxy_pw_opt = extract_proxy_password(effective_proxy.as_deref());
    let secret_slices = collect_provider_secret_slices(key_opt.as_ref(), proxy_pw_opt.as_ref());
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
