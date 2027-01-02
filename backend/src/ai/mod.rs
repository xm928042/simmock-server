pub mod actions;
pub mod compiler;
pub mod forms;
pub mod guide;
pub mod log_analyzer;
pub mod manual_rag;
pub mod planner;
pub mod probe;
pub mod provider;
pub mod stream;
pub mod try_send;
pub mod workflow;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::auth::{AuthPrincipal, AuthenticatedUser};
use crate::crypto;
use crate::error::ServerError;

/// HKDF domain used to derive the encryption key for `simmock_ai_configs.api_key_ciphertext`.
pub const AI_CONFIG_HKDF_DOMAIN: &str = "ai_config";

/// Hard ceiling for uploaded AI assistant multimodal images (10 MiB).
pub const MAX_AI_IMAGE_BYTES: usize = 10_485_760;

/// Default model context window when a provider config omits `context_window`.
pub const DEFAULT_CONTEXT_WINDOW_TOKENS: i32 = 128_000;

/// Default output completion reservation when `max_tokens` is omitted.
pub const DEFAULT_MAX_OUTPUT_TOKENS: i32 = 4_096;

/// Estimated token budget per attached image.
pub const ESTIMATED_TOKENS_PER_IMAGE: i32 = 1_024;

/// Supported wire protocol formats for OpenAI-compatible providers.
pub const VALID_API_FORMATS: &[&str] = &["openai_chat", "openai_responses"];

/// Supported probe modes when validating a provider endpoint.
pub const VALID_PROBE_MODES: &[&str] = &["auto", "models_only", "completion_only"];

/// Execution context distinguishing Web AI assistant conversations from external MCP sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallerContext {
    WebConversation(Uuid),
    McpSession(String),
}

/// Actor identity stored in `simmock_ai_actions` (`user` vs `project_token`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrincipalActor {
    pub actor_type: &'static str,
    pub user_id: Option<Uuid>,
    pub project_token_id: Option<Uuid>,
    pub bound_project_id: Option<Uuid>,
    pub can_write: bool,
    pub is_project_token: bool,
}

impl PrincipalActor {
    /// Extracts an actor descriptor from `principal` for MCP or Web action persistence.
    #[must_use]
    pub fn from_principal(principal: &AuthPrincipal) -> Self {
        match principal {
            AuthPrincipal::UserJwt(u) | AuthPrincipal::UserToken { user: u, .. } => Self {
                actor_type: "user",
                user_id: Some(u.user_id),
                project_token_id: None,
                bound_project_id: None,
                can_write: true,
                is_project_token: false,
            },
            AuthPrincipal::ProjectToken(tok) => Self {
                actor_type: "project_token",
                user_id: None,
                project_token_id: Some(tok.token_id),
                bound_project_id: Some(tok.project_id),
                can_write: tok.scope == crate::auth::TokenScope::Write,
                is_project_token: true,
            },
        }
    }

    /// Stable actor UUID used to bind `confirm_token` tickets against cross-actor replay.
    #[must_use]
    pub fn actor_uuid(&self) -> Uuid {
        self.user_id
            .or(self.project_token_id)
            .expect("PrincipalActor always holds either user_id or project_token_id")
    }
}

/// Ensures built-in Web AI LLM chat/workflow endpoints are allowed under `SIMMOCK_WEB_AI_ASSISTANT_MODE`.
pub fn ensure_web_ai_llm_enabled(
    mode: crate::config::WebAiAssistantMode,
) -> Result<(), ServerError> {
    match mode {
        crate::config::WebAiAssistantMode::Full => Ok(()),
        crate::config::WebAiAssistantMode::Lite => Err(ServerError::new(
            http::StatusCode::FORBIDDEN,
            "server.web_ai_assistant_lite_mode",
            "当前服务处于 AI 轻量模式 (lite)，已禁用内置助手 LLM 对话与工作流生成；请使用离线诊断 API 或通过 /mcp 连接本地编程 Agent。",
            "Built-in Web AI assistant is in lite mode: drawer LLM chat and workflow generation are disabled. Use offline diagnostic APIs or connect a local coding agent via /mcp.",
        )),
        crate::config::WebAiAssistantMode::Disabled => Err(ServerError::new(
            http::StatusCode::FORBIDDEN,
            "server.web_ai_assistant_disabled",
            "当前服务已禁用内置 Web AI 助手，请通过 /mcp 连接本地编程 Agent（Cursor / Claude Code / Codex / Antigravity）。",
            "Built-in Web AI assistant is disabled on this server. Connect a local coding agent via /mcp (Cursor / Claude Code / Codex / Antigravity).",
        )),
    }
}

/// Ensures the caller authenticated with a user session JWT rather than an `smp_` project token.
pub fn require_user_principal(principal: &AuthPrincipal) -> Result<&AuthenticatedUser, ServerError> {
    principal.as_user().ok_or_else(|| {
        ServerError::forbidden(
            "项目服务令牌 (smp_) 无权访问 AI 接口，请使用用户登录凭证",
            "Project service tokens (smp_) are not permitted on AI endpoints; user authentication required",
        )
    })
}

/// Builds the contextual AES-256-GCM AAD string for a `simmock_ai_configs` row.
#[must_use]
pub fn ai_config_aad(config_id: Uuid, scope: &str, owner_user_id: Option<Uuid>) -> String {
    match owner_user_id {
        Some(uid) => format!("simmock:ai_config:{config_id}:{scope}:{uid}"),
        None => format!("simmock:ai_config:{config_id}:{scope}:system"),
    }
}

/// Encrypts an AI provider API key bound to its `(config_id, scope, owner_user_id)` context.
pub fn encrypt_ai_api_key(
    master_key: &str,
    config_id: Uuid,
    scope: &str,
    owner_user_id: Option<Uuid>,
    plaintext: &str,
) -> Result<String, ServerError> {
    let aad = ai_config_aad(config_id, scope, owner_user_id);
    crypto::encrypt_with_aad(master_key, AI_CONFIG_HKDF_DOMAIN, &aad, plaintext)
}

/// Decrypts a stored `smenc:` AI provider API key using its bound AAD context.
pub fn decrypt_ai_api_key(
    master_key: &str,
    config_id: Uuid,
    scope: &str,
    owner_user_id: Option<Uuid>,
    stored: &str,
) -> Result<String, ServerError> {
    let aad = ai_config_aad(config_id, scope, owner_user_id);
    crypto::decrypt_with_aad(master_key, AI_CONFIG_HKDF_DOMAIN, &aad, stored)
}

/// Computes lowercase hex SHA-256 of arbitrary bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Computes canonical SHA-256 hex digest of any JSON value using `simmock_protocol::canonical_sha256`.
pub fn canonical_sha256_hex(value: &Value) -> Result<String, ServerError> {
    simmock_protocol::canonical_sha256(value).map_err(|err| {
        ServerError::validation_failed(err.zh, err.en)
    })
}

/// Constant-time comparison of two digest strings.
#[must_use]
pub fn constant_time_str_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

/// Validates and normalizes an OpenAI-compatible HTTP/HTTPS base or proxy URL.
pub fn validate_http_url(
    raw: &str,
    field_zh: &str,
    field_en: &str,
    max_len: usize,
) -> Result<String, ServerError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.chars().count() > max_len {
        return Err(ServerError::validation_failed(
            format!("{field_zh}不能为空且长度不能超过 {max_len} 字符"),
            format!("{field_en} must be non-empty and at most {max_len} characters"),
        ));
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        ServerError::validation_failed(
            format!("{field_zh} URL 格式无效"),
            format!("Invalid {field_en} URL format"),
        )
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(ServerError::validation_failed(
            format!("{field_zh}仅支持 http:// 或 https:// 协议并需包含主机名"),
            format!("{field_en} must use http:// or https:// and include a host"),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ServerError::validation_failed(
            format!("{field_zh}不允许在 URL 中内嵌用户名或密码"),
            format!("{field_en} must not embed userinfo credentials in the URL"),
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates `api_format`.
pub fn normalize_api_format(raw: Option<&str>) -> Result<String, ServerError> {
    let fmt = raw.unwrap_or("openai_chat").trim().to_ascii_lowercase();
    if !VALID_API_FORMATS.contains(&fmt.as_str()) {
        return Err(ServerError::validation_failed(
            "api_format 仅支持 openai_chat 或 openai_responses",
            "`api_format` must be `openai_chat` or `openai_responses`",
        ));
    }
    Ok(fmt)
}

/// Validates `probe_mode`.
pub fn normalize_probe_mode(raw: Option<&str>) -> Result<String, ServerError> {
    let mode = raw.unwrap_or("auto").trim().to_ascii_lowercase();
    if !VALID_PROBE_MODES.contains(&mode.as_str()) {
        return Err(ServerError::validation_failed(
            "probe_mode 仅支持 auto、models_only 或 completion_only",
            "`probe_mode` must be `auto`, `models_only`, or `completion_only`",
        ));
    }
    Ok(mode)
}

/// Masks secret values appearing in arbitrary strings (upstream error text, logs, URLs).
#[must_use]
pub fn scrub_ai_secrets(input: &str, secrets: &[&str]) -> String {
    let mut cleaned = input.to_string();
    for secret in secrets {
        let trimmed = secret.trim();
        if !trimmed.is_empty() && trimmed.len() >= 4 {
            cleaned = cleaned.replace(trimmed, "[REDACTED]");
        }
    }
    if cleaned.contains("smenc:") {
        cleaned = "[REDACTED]".to_string();
    }
    cleaned
}

/// Approximate deterministic token counter (ASCII ~4 chars/token, non-ASCII ~1.5 chars/token + framing overhead).
#[must_use]
pub fn estimate_tokens(text: &str) -> i32 {
    if text.is_empty() {
        return 4;
    }
    let mut ascii_chars = 0usize;
    let mut non_ascii_chars = 0usize;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars += 1;
        } else {
            non_ascii_chars += 1;
        }
    }
    let ascii_tok = ascii_chars.div_ceil(4);
    let non_ascii_tok = (non_ascii_chars * 2).div_ceil(3);
    let total = ascii_tok.saturating_add(non_ascii_tok).saturating_add(6);
    i32::try_from(total).unwrap_or(i32::MAX / 4)
}

/// Chat message item passed into the LLM budgeter and dispatcher.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatTurn {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub image_data_urls: Vec<String>,
}

/// Token budget diagnostics produced before sending an LLM request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextBudgetReport {
    pub context_window: i32,
    pub reserved_output_tokens: i32,
    pub available_input_tokens: i32,
    pub estimated_input_tokens: i32,
    pub trimmed_messages: usize,
}

/// Deterministically trims oldest non-system history turns to stay within the model's context budget.
/// Always preserves the optional system prompt and the latest user turn.
#[must_use]
pub fn trim_chat_history_to_budget(
    system_prompt: &str,
    history: &[ChatTurn],
    latest_user_turn: &ChatTurn,
    context_window_opt: Option<i32>,
    max_tokens_opt: Option<i32>,
) -> (Vec<ChatTurn>, ContextBudgetReport) {
    let context_window = context_window_opt
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS);
    let raw_max_out = max_tokens_opt
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS);
    let reserved_output = raw_max_out.min((context_window / 2).max(256));
    let safety_margin = (context_window / 20).clamp(64, 1_024);
    let available_input = (context_window - reserved_output - safety_margin).max(128);

    let turn_cost = |turn: &ChatTurn| -> i32 {
        let img_cost = i32::try_from(turn.image_data_urls.len())
            .unwrap_or(10)
            .saturating_mul(ESTIMATED_TOKENS_PER_IMAGE);
        estimate_tokens(&turn.content).saturating_add(img_cost)
    };

    let system_cost = estimate_tokens(system_prompt);
    let latest_cost = turn_cost(latest_user_turn);
    let mut used = system_cost.saturating_add(latest_cost);

    let mut kept_reversed: Vec<ChatTurn> = Vec::new();
    for turn in history.iter().rev() {
        if turn.role == "system" {
            continue;
        }
        let mut candidate = turn.clone();
        let mut cost = turn_cost(&candidate);
        while used.saturating_add(cost) > available_input && !candidate.image_data_urls.is_empty() {
            candidate.image_data_urls.pop();
            cost = turn_cost(&candidate);
        }
        if used.saturating_add(cost) > available_input {
            break;
        }
        used = used.saturating_add(cost);
        kept_reversed.push(candidate);
    }
    kept_reversed.reverse();
    let trimmed_messages = history
        .iter()
        .filter(|t| t.role != "system")
        .count()
        .saturating_sub(kept_reversed.len());

    let mut out = Vec::with_capacity(2 + kept_reversed.len());
    out.push(ChatTurn {
        role: "system".to_string(),
        content: system_prompt.to_string(),
        image_data_urls: Vec::new(),
    });
    out.extend(kept_reversed);
    out.push(latest_user_turn.clone());

    let report = ContextBudgetReport {
        context_window,
        reserved_output_tokens: reserved_output,
        available_input_tokens: available_input,
        estimated_input_tokens: used,
        trimmed_messages,
    };
    (out, report)
}

/// Validates magic bytes of an uploaded raster image and blocks SVG/HTML/active payloads.
pub fn sniff_safe_raster_image_mime(bytes: &[u8]) -> Result<&'static str, ServerError> {
    if bytes.is_empty() {
        return Err(ServerError::validation_failed(
            "图片内容不能为空",
            "Image payload must not be empty",
        ));
    }

    // Check textual prefixes for SVG/HTML/XML rejection explicitly.
    let head = std::str::from_utf8(&bytes[..bytes.len().min(256)])
        .unwrap_or_default()
        .trim_start()
        .to_ascii_lowercase();
    if head.starts_with("<svg")
        || head.starts_with("<?xml")
        || head.starts_with("<!doctype")
        || head.starts_with("<html")
    {
        return Err(ServerError::validation_failed(
            "安全策略禁止上传 SVG 或 HTML 文档作为 AI 图片",
            "Security policy rejects SVG/HTML documents as AI images",
        ));
    }

    if bytes.len() >= 8 && bytes[..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A] {
        return Ok("image/png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Ok("image/jpeg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Ok("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok("image/webp");
    }

    Err(ServerError::validation_failed(
        "仅支持 PNG、JPEG、GIF 或 WEBP 栅格图片",
        "Only PNG, JPEG, GIF, or WEBP raster images are supported",
    ))
}

/// Removes sensitive keys recursively from diagnostic/snapshot JSON metadata.
#[must_use]
pub fn redact_ai_json(val: &Value) -> Value {
    let sensitive: BTreeSet<&'static str> = [
        "api_key",
        "api_key_ciphertext",
        "password",
        "secret",
        "secrets_ciphertext",
        "token",
        "confirm_token",
    ]
    .into_iter()
    .collect();

    match val {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if sensitive.contains(k.to_ascii_lowercase().as_str()) {
                    out.insert(k.clone(), Value::String("[REDACTED]".to_string()));
                } else {
                    out.insert(k.clone(), redact_ai_json(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(redact_ai_json).collect()),
        Value::String(s) if s.contains("smenc:") => Value::String("[REDACTED]".to_string()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_budget_trims_oldest_turns_preserving_system_and_latest() {
        let history = vec![
            ChatTurn {
                role: "user".into(),
                content: "A".repeat(800),
                image_data_urls: vec![],
            },
            ChatTurn {
                role: "assistant".into(),
                content: "B".repeat(800),
                image_data_urls: vec![],
            },
            ChatTurn {
                role: "user".into(),
                content: "recent".into(),
                image_data_urls: vec![],
            },
        ];
        let latest = ChatTurn {
            role: "user".into(),
            content: "latest question".into(),
            image_data_urls: vec![],
        };
        let (kept, report) = trim_chat_history_to_budget(
            "You are SimMock AI.",
            &history,
            &latest,
            Some(600),
            Some(256),
        );
        assert!(report.trimmed_messages >= 1);
        assert_eq!(kept.first().unwrap().role, "system");
        assert_eq!(kept.last().unwrap().content, "latest question");
    }

    #[test]
    fn context_budget_strips_history_images_before_dropping_text_turn() {
        let history = vec![
            ChatTurn {
                role: "user".into(),
                content: "X".repeat(6000),
                image_data_urls: vec![],
            },
            ChatTurn {
                role: "user".into(),
                content: "Describe attached schema diagram".into(),
                image_data_urls: vec!["data:image/png;base64,AAA".into()],
            },
            ChatTurn {
                role: "assistant".into(),
                content: "Schema looks valid.".into(),
                image_data_urls: vec![],
            },
        ];
        let latest = ChatTurn {
            role: "user".into(),
            content: "Short follow-up".into(),
            image_data_urls: vec![],
        };
        let (kept, report) = trim_chat_history_to_budget(
            "You are SimMock AI.",
            &history,
            &latest,
            Some(1024),
            Some(256),
        );
        assert_eq!(report.trimmed_messages, 1);
        let preserved = kept
            .iter()
            .find(|t| t.content == "Describe attached schema diagram")
            .expect("text turn should be preserved after stripping history image");
        assert!(preserved.image_data_urls.is_empty());
    }

    #[test]
    fn raster_magic_sniffing_blocks_svg_and_accepts_png_jpeg_webp_gif() {
        assert_eq!(
            sniff_safe_raster_image_mime(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0])
                .unwrap(),
            "image/png"
        );
        assert_eq!(
            sniff_safe_raster_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap(),
            "image/jpeg"
        );
        assert_eq!(
            sniff_safe_raster_image_mime(b"GIF89a...").unwrap(),
            "image/gif"
        );
        assert_eq!(
            sniff_safe_raster_image_mime(b"RIFF1234WEBPVP8 ").unwrap(),
            "image/webp"
        );
        assert!(sniff_safe_raster_image_mime(b"<svg onload=alert(1)>").is_err());
        assert!(sniff_safe_raster_image_mime(b"<!DOCTYPE html><html></html>").is_err());
    }
}
