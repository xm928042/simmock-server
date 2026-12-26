use bytes::Bytes;
use http::header::CONTENT_TYPE;
use http::{HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Structured bilingual error payload returned by SimMock Server HTTP endpoints.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiErrorDetail {
    pub code: String,
    pub message_zh: String,
    pub message_en: String,
    pub request_id: String,
}

/// Top-level JSON envelope `{ "error": ... }` for all HTTP error responses.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiErrorBody {
    pub error: ApiErrorDetail,
}

/// Unified server error mapped cleanly to HTTP status codes and bilingual payloads.
#[derive(Debug, Clone, thiserror::Error)]
#[error("[{code}] {message_en} / {message_zh}")]
pub struct ServerError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message_zh: String,
    pub message_en: String,
    pub request_id: Option<String>,
}

impl ServerError {
    #[must_use]
    pub fn new(
        status: StatusCode,
        code: &'static str,
        message_zh: impl Into<String>,
        message_en: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code,
            message_zh: message_zh.into(),
            message_en: message_en.into(),
            request_id: None,
        }
    }

    #[must_use]
    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    #[must_use]
    pub fn to_error_body(&self) -> ApiErrorBody {
        let request_id = self
            .request_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        ApiErrorBody {
            error: ApiErrorDetail {
                code: self.code.to_string(),
                message_zh: self.message_zh.clone(),
                message_en: self.message_en.clone(),
                request_id,
            },
        }
    }

    #[must_use]
    pub fn invalid_database_dialect(scheme_hint: &str) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "server.invalid_database_dialect",
            format!("不支持的数据库方言 `{scheme_hint}`：SimMock Server 仅支持 PostgreSQL（postgres:// 或 postgresql://）"),
            format!("Unsupported database dialect `{scheme_hint}`: SimMock Server only supports PostgreSQL (postgres:// or postgresql://)"),
        )
    }

    #[must_use]
    pub fn config_invalid(message_zh: impl Into<String>, message_en: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "server.config_invalid",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn database_error() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server.database_error",
            "数据库操作失败，请稍后重试",
            "Database operation failed, please try again later",
        )
    }

    #[must_use]
    pub fn internal_error() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server.internal_error",
            "服务内部错误，请稍后重试",
            "Internal server error, please try again later",
        )
    }

    #[must_use]
    pub fn service_unavailable(
        message_zh: impl Into<String>,
        message_en: impl Into<String>,
    ) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server.service_unavailable",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn bad_request(message_zh: impl Into<String>, message_en: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "server.bad_request",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn validation_failed(
        message_zh: impl Into<String>,
        message_en: impl Into<String>,
    ) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "server.validation_failed",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn auth_required() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "server.auth_required",
            "缺少认证凭证，请先登录或提供有效的 Bearer 令牌",
            "Authentication required; provide a valid Bearer credential",
        )
    }

    #[must_use]
    pub fn invalid_credentials() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "server.invalid_credentials",
            "用户名或密码错误",
            "Invalid username or password",
        )
    }

    #[must_use]
    pub fn jwt_invalid() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "server.jwt_invalid",
            "访问令牌无效或已过期",
            "Access token is invalid or expired",
        )
    }

    #[must_use]
    pub fn session_revoked() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "server.session_revoked",
            "当前会话已失效，请重新登录",
            "Session has been revoked; please sign in again",
        )
    }

    #[must_use]
    pub fn token_invalid() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "server.token_invalid",
            "项目令牌无效、已过期或已吊销",
            "Project token is invalid, expired, or revoked",
        )
    }

    #[must_use]
    pub fn user_token_invalid() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "server.user_token_invalid",
            "用户令牌无效、已过期或已吊销",
            "User token is invalid, expired, or revoked",
        )
    }

    #[must_use]
    pub fn desktop_auth_code_invalid() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "server.desktop_auth_code_invalid",
            "桌面端授权码无效、已过期、已使用或 PKCE 校验失败",
            "Desktop authorization code is invalid, expired, already consumed, or failed PKCE verification",
        )
    }

    #[must_use]
    pub fn password_change_required() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "auth.password_change_required",
            "当前账号需先修改初始密码后再授权或连接桌面端",
            "Password change is required before authorizing or signing in from desktop",
        )
    }

    #[must_use]
    pub fn user_disabled() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "server.user_disabled",
            "当前账号已被禁用",
            "User account is disabled",
        )
    }

    #[must_use]
    pub fn forbidden(message_zh: impl Into<String>, message_en: impl Into<String>) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "server.forbidden",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn not_found(message_zh: impl Into<String>, message_en: impl Into<String>) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "server.not_found",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn conflict(message_zh: impl Into<String>, message_en: impl Into<String>) -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "server.conflict",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn setup_already_completed() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "server.setup_already_completed",
            "平台已完成初始化，禁止重复执行 setup",
            "Platform setup has already been completed",
        )
    }

    #[must_use]
    pub fn username_exists() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "server.username_exists",
            "用户名已存在",
            "Username already exists",
        )
    }

    #[must_use]
    pub fn project_code_exists() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "server.project_code_exists",
            "项目编码已存在",
            "Project code already exists",
        )
    }

    #[must_use]
    pub fn reserved_project_code(code: &str) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "server.reserved_project_code",
            format!("项目编码 `{code}` 为系统保留前缀，不允许使用"),
            format!("Project code `{code}` is reserved and cannot be used"),
        )
    }

    #[must_use]
    pub fn last_owner_protected() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "server.last_owner_protected",
            "不能移除或降级项目的最后一个负责人 (owner)",
            "Cannot remove or demote the last project owner",
        )
    }

    #[must_use]
    pub fn crypto_error(message_zh: impl Into<String>, message_en: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server.crypto_error",
            message_zh,
            message_en,
        )
    }

    #[must_use]
    pub fn decryption_failed() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "server.decryption_failed",
            "密文校验或解密失败",
            "Ciphertext authentication or decryption failed",
        )
    }

    #[must_use]
    pub fn payload_too_large(max_bytes: usize) -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "server.payload_too_large",
            format!("请求体大小超出限制（最大 {max_bytes} 字节）"),
            format!("Request payload exceeds maximum allowed size ({max_bytes} bytes)"),
        )
    }

    #[must_use]
    pub fn method_not_allowed(method: &str) -> Self {
        Self::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "server.method_not_allowed",
            format!("当前路径不支持 HTTP 方法 `{method}`"),
            format!("HTTP method `{method}` is not allowed for this route"),
        )
    }
    /// Converts this error into a standard HTTP JSON response (`Full<Bytes>`).
    #[must_use]
    pub fn into_http_response(self) -> Response<Full<Bytes>> {
        let status = self.status;
        let body = self.to_error_body();
        let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| {
            r#"{"error":{"code":"server.internal_error","message_zh":"内部错误","message_en":"Internal server error","request_id":"unknown"}}"#
                .as_bytes()
                .to_vec()
        });
        let mut resp = Response::new(Full::new(Bytes::from(bytes)));
        *resp.status_mut() = status;
        resp.headers_mut().insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        resp
    }
}

impl From<sqlx::Error> for ServerError {
    fn from(err: sqlx::Error) -> Self {
        tracing::error!(error_type = "sqlx", "Database error: {}", err);
        Self::database_error()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[tokio::test]
    async fn error_response_uses_bilingual_envelope_without_leaking_details() {
        let err = ServerError::from(sqlx::Error::RowNotFound).with_request_id("req-123");
        let resp = err.into_http_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);

        let bytes = resp
            .into_body()
            .collect()
            .await
            .expect("collect body")
            .to_bytes();
        let parsed: ApiErrorBody = serde_json::from_slice(&bytes).expect("parse json");

        assert_eq!(parsed.error.code, "server.database_error");
        assert_eq!(parsed.error.request_id, "req-123");
        assert!(!parsed.error.message_zh.is_empty());
        assert!(!parsed.error.message_en.is_empty());
        assert!(!parsed.error.message_en.contains("RowNotFound"));
    }

    #[test]
    fn all_standard_error_codes_use_clean_server_prefix() {
        let errors = [
            ServerError::invalid_database_dialect("sqlite"),
            ServerError::config_invalid("无效配置", "invalid config"),
            ServerError::database_error(),
            ServerError::internal_error(),
            ServerError::service_unavailable("不可用", "unavailable"),
            ServerError::bad_request("错误请求", "bad request"),
            ServerError::validation_failed("校验失败", "validation failed"),
            ServerError::auth_required(),
            ServerError::invalid_credentials(),
            ServerError::jwt_invalid(),
            ServerError::session_revoked(),
            ServerError::token_invalid(),
            ServerError::user_disabled(),
            ServerError::forbidden("无权", "forbidden"),
            ServerError::not_found("不存在", "not found"),
            ServerError::conflict("冲突", "conflict"),
            ServerError::setup_already_completed(),
            ServerError::username_exists(),
            ServerError::project_code_exists(),
            ServerError::reserved_project_code("api"),
            ServerError::last_owner_protected(),
            ServerError::crypto_error("加密失败", "crypto error"),
            ServerError::decryption_failed(),
            ServerError::payload_too_large(1024),
            ServerError::method_not_allowed("POST"),
        ];

        for err in errors {
            assert!(
                err.code.starts_with("server."),
                "unexpected code prefix: {}",
                err.code
            );
            assert!(!err.message_zh.trim().is_empty());
            assert!(!err.message_en.trim().is_empty());
        }
    }
}
