pub mod ai_actions;
pub mod ai_assistant;
pub mod ai_configs;
pub mod ai_workflows;
pub mod apis;
pub mod assets;
pub mod audit;
pub mod auth;
pub mod bank;
pub mod directories;
pub mod environments;
pub mod examples;
pub mod health;
pub mod load_plans;
pub mod load_reports;
pub mod logs;
pub mod members;
pub mod presets;
pub mod projects;
pub mod scenarios;
pub mod settings;
pub mod sync;
pub mod tokens;
pub mod users;

use std::sync::OnceLock;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::HeaderMap;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{self as auth_guard, AuthPrincipal};
use crate::error::ServerError;
use crate::state::AppState;

/// Per-request context passed from [`crate::http_app::SimMockHttpService`] to route handlers.
#[derive(Clone, Debug)]
pub struct RequestContext {
    pub state: AppState,
    pub request_id: String,
    pub client_ip: Option<String>,
    pub headers: HeaderMap,
    pub query_raw: String,
    pub body: Bytes,
}

impl RequestContext {
    /// Parses the request body as JSON, returning a bilingual 400 error on empty or malformed payloads.
    pub fn parse_json<T: DeserializeOwned>(&self) -> Result<T, ServerError> {
        if self.body.is_empty() {
            return Err(ServerError::bad_request(
                "请求体不能为空",
                "Request body must not be empty",
            ));
        }
        serde_json::from_slice(&self.body).map_err(|_| {
            ServerError::bad_request(
                "请求体 JSON 格式或字段类型无效",
                "Invalid JSON request body or field type",
            )
        })
    }

    /// Returns the first value for `key` from the decoded query string, if present.
    #[must_use]
    pub fn query_param(&self, key: &str) -> Option<String> {
        if self.query_raw.is_empty() {
            return None;
        }
        url::form_urlencoded::parse(self.query_raw.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    }

    /// Parses `?page=` (default 1, >= 1) and `?page_size=` (default 20, clamped 1..=100).
    pub fn pagination(&self) -> Result<(i64, i64, i64), ServerError> {
        let page = match self.query_param("page") {
            Some(raw) if !raw.trim().is_empty() => {
                let parsed = raw.trim().parse::<i64>().map_err(|_| {
                    ServerError::validation_failed(
                        "分页参数 page 必须为正整数",
                        "Pagination parameter `page` must be a positive integer",
                    )
                })?;
                if parsed < 1 {
                    return Err(ServerError::validation_failed(
                        "分页参数 page 必须大于或等于 1",
                        "Pagination parameter `page` must be >= 1",
                    ));
                }
                parsed
            }
            _ => 1,
        };

        let page_size = match self.query_param("page_size") {
            Some(raw) if !raw.trim().is_empty() => {
                let parsed = raw.trim().parse::<i64>().map_err(|_| {
                    ServerError::validation_failed(
                        "分页参数 page_size 必须为整数",
                        "Pagination parameter `page_size` must be an integer",
                    )
                })?;
                parsed.clamp(1, 100)
            }
            _ => 20,
        };

        let offset = page
            .saturating_sub(1)
            .saturating_mul(page_size);
        Ok((page, page_size, offset))
    }

    /// Authenticates the caller via `Authorization: Bearer ...` (JWT or `smp_` project token).
    pub async fn authenticate(&self) -> Result<AuthPrincipal, ServerError> {
        auth_guard::authenticate_request(
            &self.state.pool,
            &self.state.config.jwt_secret,
            &self.headers,
        )
        .await
    }
}

/// Sanitized public representation of a `simmock_users` row (never exposes `password_hash`).
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct UserPublic {
    pub id: Uuid,
    pub username: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub avatar_object_id: Option<Uuid>,
    pub locale: Option<String>,
    pub is_super_admin: bool,
    pub is_disabled: bool,
    pub must_change_password: bool,
    pub token_version: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Parses a UUID path or query segment cleanly with a bilingual validation error.
pub fn parse_uuid_param(raw: &str, label_zh: &str, label_en: &str) -> Result<Uuid, ServerError> {
    Uuid::parse_str(raw.trim()).map_err(|_| {
        ServerError::validation_failed(
            format!("{label_zh}格式无效（必须为 UUID）"),
            format!("Invalid {label_en} (must be a valid UUID)"),
        )
    })
}

fn username_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9_.-]{1,63}$").ok())
        .as_ref()
}

/// Validates and trims a platform username (`2..=64` chars, `[a-zA-Z0-9][a-zA-Z0-9_.-]{1,63}`).
pub fn validate_username(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    let re = username_regex().ok_or_else(ServerError::internal_error)?;
    if !re.is_match(trimmed) {
        return Err(ServerError::validation_failed(
            "用户名格式无效（长度 2~64，需以字母或数字开头，仅含字母、数字、点、下划线或连字符）",
            "Invalid username (must be 2..=64 chars matching ^[a-zA-Z0-9][a-zA-Z0-9_.-]{1,63}$)",
        ));
    }
    Ok(trimmed.to_string())
}

/// Enforces platform password strength (`8..=128` characters).
pub fn validate_password(raw: &str) -> Result<(), ServerError> {
    let char_len = raw.chars().count();
    if !(8..=128).contains(&char_len) || raw.len() > 512 {
        return Err(ServerError::validation_failed(
            "密码长度必须在 8 到 128 个字符之间",
            "Password length must be between 8 and 128 characters",
        ));
    }
    Ok(())
}

/// Validates an optional text field against a maximum character count.
pub fn validate_max_chars(
    raw: &str,
    max_chars: usize,
    field_zh: &str,
    field_en: &str,
) -> Result<(), ServerError> {
    if raw.chars().count() > max_chars {
        return Err(ServerError::validation_failed(
            format!("{field_zh}长度不能超过 {max_chars} 个字符"),
            format!("{field_en} must not exceed {max_chars} characters"),
        ));
    }
    Ok(())
}

/// Escapes `%`, `_`, and `\` for safe PostgreSQL `ILIKE ... ESCAPE '\'` searches.
#[must_use]
pub fn escape_like_pattern(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Returns the PostgreSQL constraint name if `err` is a unique violation (`23505`).
#[must_use]
pub fn unique_violation_constraint(err: &sqlx::Error) -> Option<String> {
    err.as_database_error().and_then(|db_err| {
        if db_err.code().as_deref() == Some("23505") {
            Some(db_err.constraint().unwrap_or_default().to_string())
        } else {
            None
        }
    })
}

/// Returns `true` if `err` is a PostgreSQL foreign key violation (`23503`).
#[must_use]
pub fn is_foreign_key_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .is_some_and(|db_err| db_err.code().as_deref() == Some("23503"))
}

/// Deserializes an optional nullable JSON field (`missing` -> `None`, `null` -> `Some(None)`, `val` -> `Some(Some(val))`).
pub fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}
