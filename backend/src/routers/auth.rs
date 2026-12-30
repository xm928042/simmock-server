use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::Deserialize;
use serde_json::json;
use sqlx::FromRow;
use url::{Host, Url};
use uuid::Uuid;

use crate::ai::{sha256_hex, sniff_safe_raster_image_mime};
use crate::audit::{record_audit_log, AuditLogEntry};
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    deserialize_double_option, parse_uuid_param, validate_max_chars, validate_password,
    validate_username, RequestContext, UserPublic,
};

const DEFAULT_USER_TOKEN_TTL_DAYS: i64 = 90;
const MAX_USER_TOKEN_TTL_DAYS: i64 = 365;
const DESKTOP_AUTH_CODE_TTL_MINUTES: i64 = 5;
const DEFAULT_DESKTOP_TOKEN_NAME: &str = "MengDeck Desktop";

static X_CONTENT_TYPE_OPTIONS: HeaderName = HeaderName::from_static("x-content-type-options");
const MAX_AVATAR_BYTES: usize = 2_097_152;

/// Fixed PostgreSQL advisory lock key serializing initial `super_admin` bootstrap.
const SETUP_ADVISORY_LOCK_KEY: i64 = 0x534D_5F53_4554_5550; // "SM_SETUP"
const SETUP_LOCK_MAX_ATTEMPTS: usize = 200;
const SETUP_LOCK_RETRY_MS: u64 = 15;

#[derive(Debug, Deserialize)]
struct SetupRequest {
    username: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    locale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Debug, Deserialize)]
struct ChangePasswordRequest {
    old_password: String,
    new_password: String,
}

#[derive(Debug, FromRow)]
struct LoginUserRow {
    id: Uuid,
    username: String,
    password_hash: String,
    display_name: Option<String>,
    email: Option<String>,
    avatar_object_id: Option<Uuid>,
    locale: Option<String>,
    is_super_admin: bool,
    is_disabled: bool,
    must_change_password: bool,
    token_version: i32,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<LoginUserRow> for UserPublic {
    fn from(r: LoginUserRow) -> Self {
        Self {
            id: r.id,
            username: r.username,
            display_name: r.display_name,
            email: r.email,
            avatar_object_id: r.avatar_object_id,
            locale: r.locale,
            is_super_admin: r.is_super_admin,
            is_disabled: r.is_disabled,
            must_change_password: r.must_change_password,
            token_version: r.token_version,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// `POST /api/auth/setup` — creates the initial `super_admin` user when `simmock_users` is empty.
pub async fn setup(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let body: SetupRequest = ctx.parse_json()?;
    let username = validate_username(&body.username)?;
    validate_password(&body.password)?;

    let display_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref dn) = display_name {
        validate_max_chars(dn, 120, "显示名称", "display_name")?;
    }

    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref em) = email {
        validate_max_chars(em, 255, "邮箱", "email")?;
    }

    let locale = body
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref loc) = locale {
        validate_max_chars(loc, 16, "语言区域", "locale")?;
    }

    // Fast path check before acquiring the advisory lock.
    let pre_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM simmock_users")
        .fetch_one(&ctx.state.pool)
        .await?;
    if pre_count > 0 {
        return Err(ServerError::setup_already_completed());
    }

    // Acquire a transaction-level advisory lock so future cancellation, panic,
    // or DB errors automatically release the lock without leaking across pooled connections.
    let mut locked_tx = None;
    for _ in 0..SETUP_LOCK_MAX_ATTEMPTS {
        let mut candidate_tx = ctx.state.pool.begin().await?;
        let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
            .bind(SETUP_ADVISORY_LOCK_KEY)
            .fetch_one(&mut *candidate_tx)
            .await?;
        if got {
            locked_tx = Some(candidate_tx);
            break;
        }
        candidate_tx.rollback().await?;

        let count_now: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM simmock_users")
            .fetch_one(&ctx.state.pool)
            .await?;
        if count_now > 0 {
            return Err(ServerError::setup_already_completed());
        }
        tokio::time::sleep(Duration::from_millis(SETUP_LOCK_RETRY_MS)).await;
    }

    let mut tx = locked_tx.ok_or_else(|| {
        ServerError::conflict(
            "初始化锁繁忙，请稍后重试",
            "Platform setup lock is busy, please try again",
        )
    })?;

    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM simmock_users")
        .fetch_one(&mut *tx)
        .await?;
    if user_count > 0 {
        return Err(ServerError::setup_already_completed());
    }

    let password_hash = crypto::hash_password(&body.password)?;
    let user = sqlx::query_as::<_, UserPublic>(
        r#"
        INSERT INTO simmock_users (
            username,
            password_hash,
            display_name,
            email,
            locale,
            is_super_admin
        )
        VALUES ($1, $2, $3, $4, $5, TRUE)
        RETURNING
            id, username, display_name, email, avatar_object_id, locale,
            is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        "#,
    )
    .bind(&username)
    .bind(&password_hash)
    .bind(&display_name)
    .bind(&email)
    .bind(&locale)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry {
            project_id: None,
            actor_type: crate::audit::AuditActorType::User,
            actor_id: Some(user.id),
            actor_label: user.username.clone(),
            action: "auth.setup".to_string(),
            target_type: "user".to_string(),
            target_id: Some(user.id.to_string()),
            detail: json!({
                "username": user.username,
                "is_super_admin": true
            }),
            request_id: Some(ctx.request_id.clone()),
            client_ip: ctx.client_ip.clone(),
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
        },
    )
    .await?;

    tx.commit().await?;
    let ttl_secs = ctx
        .state
        .settings_runtime
        .effective_jwt_ttl_secs(&ctx.state.config);
    let access_token = crypto::issue_jwt(
        &ctx.state.config.jwt_secret,
        user.id,
        &user.username,
        user.is_super_admin,
        user.token_version,
        ttl_secs,
    )?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "user": user,
            "access_token": access_token,
            "token_type": "Bearer"
        }),
    ))
}

/// `POST /api/auth/login` — authenticates username/password and issues an HS256 JWT.
pub async fn login(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let body: LoginRequest = ctx.parse_json()?;
    if let Err(retry_after) = ctx
        .state
        .settings_runtime
        .check_login_rate_limit(ctx.client_ip.as_deref())
    {
        let err = ServerError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "server.login_rate_limited",
            format!("登录尝试过于频繁，请在 {retry_after} 秒后重试"),
            format!("Too many login attempts, please retry after {retry_after} seconds"),
        )
        .with_request_id(&ctx.request_id);
        let mut resp = err.into_http_response();
        if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(http::header::RETRY_AFTER, v);
        }
        return Ok(resp);
    }
    let username = body.username.trim();
    if username.is_empty() || body.password.is_empty() {
        return Err(ServerError::invalid_credentials());
    }

    let user_opt = sqlx::query_as::<_, LoginUserRow>(
        r#"
        SELECT
            id, username, password_hash, display_name, email, avatar_object_id,
            locale, is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        FROM simmock_users
        WHERE LOWER(username) = LOWER($1)
        "#,
    )
    .bind(username)
    .fetch_optional(&ctx.state.pool)
    .await?;

    let Some(user_row) = user_opt else {
        return Err(ServerError::invalid_credentials());
    };

    // Verify password BEFORE checking `is_disabled` to prevent disabled-user enumeration.
    let valid_pw = crypto::verify_password(&body.password, &user_row.password_hash)
        .map_err(|_| ServerError::invalid_credentials())?;
    if !valid_pw {
        return Err(ServerError::invalid_credentials());
    }

    if user_row.is_disabled {
        return Err(ServerError::user_disabled());
    }

    let snap = ctx.state.settings_snapshot();
    let mut user = UserPublic::from(user_row);
    if snap.single_session {
        let mut tx = ctx.state.pool.begin().await?;
        let bumped: i32 = sqlx::query_scalar(
            "UPDATE simmock_users SET token_version = token_version + 1, updated_at = NOW() WHERE id = $1 RETURNING token_version",
        )
        .bind(user.id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE simmock_user_tokens SET revoked_at = COALESCE(revoked_at, NOW()) WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE simmock_desktop_auth_codes SET consumed_at = COALESCE(consumed_at, NOW()) WHERE user_id = $1 AND consumed_at IS NULL",
        )
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        user.token_version = bumped;
    }

    let ttl_secs = ctx
        .state
        .settings_runtime
        .effective_jwt_ttl_secs(&ctx.state.config);
    let access_token = crypto::issue_jwt(
        &ctx.state.config.jwt_secret,
        user.id,
        &user.username,
        user.is_super_admin,
        user.token_version,
        ttl_secs,
    )?;

    record_audit_log(
        &ctx.state.pool,
        AuditLogEntry {
            project_id: None,
            actor_type: crate::audit::AuditActorType::User,
            actor_id: Some(user.id),
            actor_label: user.username.clone(),
            action: "auth.login".to_string(),
            target_type: "user".to_string(),
            target_id: Some(user.id.to_string()),
            detail: json!({ "username": user.username }),
            request_id: Some(ctx.request_id.clone()),
            client_ip: ctx.client_ip.clone(),
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
        },
    )
    .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "user": user,
            "access_token": access_token,
            "token_type": "Bearer"
        }),
    ))
}

/// `POST /api/auth/logout` — increments `token_version` to revoke browser JWTs (leaves `smu_` tokens active).
pub async fn logout(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;

    let mut tx = ctx.state.pool.begin().await?;
    sqlx::query(
        "UPDATE simmock_users SET token_version = token_version + 1, updated_at = NOW() WHERE id = $1",
    )
    .bind(user.user_id)
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "auth.logout", "user")
            .with_target_id(user.user_id.to_string())
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &json!({ "ok": true })))
}

/// `GET /api/auth/me` — returns sanitized profile for the authenticated JWT or `smu_` user.
pub async fn me(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_auth()?;

    let profile = sqlx::query_as::<_, UserPublic>(
        r#"
        SELECT
            id, username, display_name, email, avatar_object_id, locale,
            is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        FROM simmock_users
        WHERE id = $1
        "#,
    )
    .bind(user.user_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(ServerError::jwt_invalid)?;

    Ok(json_response(StatusCode::OK, &json!({ "user": profile })))
}

/// `POST /api/auth/change-password` — verifies old password, updates hash, clears `must_change_password`, bumps `token_version`, and revokes active `smu_` tokens.
pub async fn change_password(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;

    let body: ChangePasswordRequest = ctx.parse_json()?;
    if body.old_password.is_empty() {
        return Err(ServerError::invalid_credentials());
    }
    validate_password(&body.new_password)?;

    let stored: (String, i32) = sqlx::query_as(
        "SELECT password_hash, token_version FROM simmock_users WHERE id = $1",
    )
    .bind(user.user_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(ServerError::jwt_invalid)?;

    let ok = crypto::verify_password(&body.old_password, &stored.0)
        .map_err(|_| ServerError::invalid_credentials())?;
    if !ok {
        return Err(ServerError::invalid_credentials());
    }

    let new_hash = crypto::hash_password(&body.new_password)?;
    let new_token_version = stored.1.saturating_add(1);

    let mut tx = ctx.state.pool.begin().await?;
    let updated_token_version: i32 = sqlx::query_scalar(
        r#"
        UPDATE simmock_users
        SET
            password_hash = $1,
            token_version = token_version + 1,
            must_change_password = FALSE,
            updated_at = NOW()
        WHERE id = $2
        RETURNING token_version
        "#,
    )
    .bind(&new_hash)
    .bind(user.user_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_user_tokens SET revoked_at = COALESCE(revoked_at, NOW()) WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user.user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE simmock_desktop_auth_codes SET consumed_at = COALESCE(consumed_at, NOW()) WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(user.user_id)
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "auth.change_password", "user")
            .with_target_id(user.user_id.to_string())
            .with_detail(json!({ "session_revoked": true, "token_version": updated_token_version }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    let ttl_secs = ctx
        .state
        .settings_runtime
        .effective_jwt_ttl_secs(&ctx.state.config);
    let access_token = crypto::issue_jwt(
        &ctx.state.config.jwt_secret,
        user.user_id,
        &user.username,
        user.is_super_admin,
        updated_token_version.max(new_token_version),
        ttl_secs,
    )?;
    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "access_token": access_token,
            "token_type": "Bearer"
        }),
    ))
}

#[derive(Debug, Deserialize)]
struct PatchMeRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    display_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    email: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    locale: Option<Option<String>>,
}

/// `PATCH /api/auth/me` — updates the authenticated JWT user's own profile (`display_name`, `email`, `locale`).
pub async fn patch_me(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;
    let body: PatchMeRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    let existing = sqlx::query_as::<_, UserPublic>(
        r#"
        SELECT
            id, username, display_name, email, avatar_object_id, locale,
            is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        FROM simmock_users
        WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(user.user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ServerError::jwt_invalid)?;

    let display_name = match body.display_name {
        Some(Some(raw)) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                validate_max_chars(&trimmed, 120, "显示名称", "display_name")?;
                Some(trimmed)
            }
        }
        Some(None) => None,
        None => existing.display_name.clone(),
    };

    let email = match body.email {
        Some(Some(raw)) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                validate_max_chars(&trimmed, 255, "邮箱", "email")?;
                Some(trimmed)
            }
        }
        Some(None) => None,
        None => existing.email.clone(),
    };

    let locale = match body.locale {
        Some(Some(raw)) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                validate_max_chars(&trimmed, 16, "语言区域", "locale")?;
                Some(trimmed)
            }
        }
        Some(None) => None,
        None => existing.locale.clone(),
    };

    let updated = sqlx::query_as::<_, UserPublic>(
        r#"
        UPDATE simmock_users
        SET display_name = $1,
            email = $2,
            locale = $3,
            updated_at = NOW()
        WHERE id = $4
        RETURNING
            id, username, display_name, email, avatar_object_id, locale,
            is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        "#,
    )
    .bind(&display_name)
    .bind(&email)
    .bind(&locale)
    .bind(user.user_id)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "auth.update_profile", "user")
            .with_target_id(user.user_id.to_string())
            .with_detail(json!({
                "display_name": updated.display_name,
                "locale": updated.locale
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &json!({ "user": updated })))
}

/// `POST /api/auth/me/avatar` — uploads raw raster image bytes (<= 2 MiB) as current user's avatar.
pub async fn upload_my_avatar(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;

    if ctx.body.len() > MAX_AVATAR_BYTES {
        return Err(ServerError::payload_too_large(MAX_AVATAR_BYTES));
    }

    let mime = sniff_safe_raster_image_mime(&ctx.body)?;
    let sha = sha256_hex(&ctx.body);
    let backend = ctx.state.settings_snapshot().avatar_storage_backend;

    let mut tx = ctx.state.pool.begin().await?;
    let (object_id, created_external) = crate::storage::store_object_tracked(
        &ctx.state,
        &mut tx,
        backend,
        "avatar",
        &sha,
        mime,
        &ctx.body,
        Some(user.user_id),
    )
    .await?;

    let updated = match sqlx::query_as::<_, UserPublic>(
        r#"
        UPDATE simmock_users
        SET avatar_object_id = $1,
            updated_at = NOW()
        WHERE id = $2
        RETURNING
            id, username, display_name, email, avatar_object_id, locale,
            is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        "#,
    )
    .bind(object_id)
    .bind(user.user_id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(row) => row,
        Err(err) => {
            if let Some((ext_backend, ref ext_key)) = created_external {
                crate::storage::compensate_external_write(&ctx.state, ext_backend, ext_key).await;
            }
            return Err(ServerError::from(err));
        }
    };

    if let Err(err) = tx.commit().await {
        if let Some((ext_backend, ref ext_key)) = created_external {
            crate::storage::delete_physical_object_best_effort(
                &ctx.state,
                ext_backend.as_str(),
                Some(ext_key),
            )
            .await;
        }
        return Err(ServerError::from(err));
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "user": updated,
            "avatar_url": format!("/api/users/{}/avatar", user.user_id)
        }),
    ))
}

/// `GET /api/users/{user_id}/avatar` — streams a user's avatar raster bytes to authenticated JWT users.
pub async fn get_user_avatar(
    ctx: &RequestContext,
    raw_user_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _caller = principal.require_user()?;
    let target_user_id = parse_uuid_param(raw_user_id, "用户 ID", "user_id")?;

    let row: Option<(String, Option<String>, Option<Vec<u8>>)> = sqlx::query_as(
        r#"
        SELECT obj.source, obj.storage_key, obj.content_bytes
        FROM simmock_users u
        JOIN simmock_storage_objects obj ON obj.id = u.avatar_object_id
        WHERE u.id = $1
        "#,
    )
    .bind(target_user_id)
    .fetch_optional(&ctx.state.pool)
    .await?;

    let bytes = match row {
        Some((source, storage_key, content_bytes)) => {
            crate::storage::read_storage_object(
                &ctx.state,
                &source,
                storage_key.as_deref(),
                content_bytes,
            )
            .await?
        }
        None => None,
    }
    .ok_or_else(|| ServerError::not_found("用户头像不存在", "User avatar not found"))?;
    let safe_mime = sniff_safe_raster_image_mime(&bytes)?;
    let byte_len = bytes.len();

    let mut resp = Response::new(Full::new(Bytes::from(bytes)));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(hv) = HeaderValue::from_str(safe_mime) {
        resp.headers_mut().insert(CONTENT_TYPE, hv);
    }
    resp.headers_mut()
        .insert(X_CONTENT_TYPE_OPTIONS.clone(), HeaderValue::from_static("nosniff"));
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=300"));
    if let Ok(len_hv) = HeaderValue::from_str(&byte_len.to_string()) {
        resp.headers_mut().insert(CONTENT_LENGTH, len_hv);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
struct DesktopAuthorizeRequest {
    redirect_uri: String,
    code_challenge: String,
    code_challenge_method: String,
    state: String,
    #[serde(default)]
    token_name: Option<String>,
    #[serde(default)]
    expires_in_days: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct DesktopExchangeRequest {
    code: String,
    code_verifier: String,
    redirect_uri: String,
}

#[derive(Debug, Deserialize)]
struct DesktopLoginRequest {
    username: String,
    password: String,
    #[serde(default)]
    token_name: Option<String>,
    #[serde(default)]
    expires_in_days: Option<i64>,
}

#[derive(Debug, FromRow)]
struct DesktopExchangeRow {
    id: Uuid,
    user_id: Uuid,
    code_challenge: String,
    code_challenge_method: String,
    redirect_uri: String,
    token_name: String,
    token_ttl_days: i32,
    expires_at: DateTime<Utc>,
    consumed_at: Option<DateTime<Utc>>,
    username: String,
    display_name: Option<String>,
    email: Option<String>,
    avatar_object_id: Option<Uuid>,
    locale: Option<String>,
    is_super_admin: bool,
    is_disabled: bool,
    must_change_password: bool,
    token_version: i32,
    user_created_at: DateTime<Utc>,
    user_updated_at: DateTime<Utc>,
}

pub(crate) fn validate_user_token_ttl_days(opt: Option<i64>) -> Result<i64, ServerError> {
    let days = opt.unwrap_or(DEFAULT_USER_TOKEN_TTL_DAYS);
    if !(1..=MAX_USER_TOKEN_TTL_DAYS).contains(&days) {
        return Err(ServerError::validation_failed(
            "令牌有效期 expires_in_days 必须在 1 到 365 天之间",
            "Token TTL `expires_in_days` must be between 1 and 365 days",
        ));
    }
    Ok(days)
}

fn validate_desktop_token_name(opt: Option<&str>) -> Result<String, ServerError> {
    let raw = opt.unwrap_or(DEFAULT_DESKTOP_TOKEN_NAME).trim();
    if raw.is_empty() {
        return Err(ServerError::validation_failed(
            "令牌名称不能为空",
            "Token name must not be empty",
        ));
    }
    validate_max_chars(raw, 120, "令牌名称", "token_name")?;
    Ok(raw.to_string())
}

fn validate_desktop_redirect_uri(raw: &str) -> Result<Url, &'static str> {
    if raw.is_empty()
        || raw.len() > 512
        || raw != raw.trim()
        || raw.chars().any(char::is_control)
        || raw.contains('\\')
        || raw.contains('@')
    {
        return Err("invalid_url");
    }

    let parsed = Url::parse(raw).map_err(|_| "invalid_url")?;
    if parsed.scheme() != "http" {
        return Err("invalid_scheme");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("userinfo_not_allowed");
    }
    let is_loopback = matches!(parsed.host(), Some(Host::Ipv4(ip)) if ip == Ipv4Addr::LOCALHOST)
        || matches!(parsed.host(), Some(Host::Ipv6(ip)) if ip == Ipv6Addr::LOCALHOST);
    if !is_loopback || !matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]")) {
        return Err("non_loopback_host");
    }
    if !parsed.port().is_some_and(|p| p > 0) {
        return Err("missing_or_invalid_port");
    }
    if parsed.path() != "/callback" {
        return Err("invalid_path");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("query_or_fragment_not_allowed");
    }
    Ok(parsed)
}

fn is_valid_pkce_challenge(raw: &str) -> bool {
    raw.len() == 43
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

async fn record_desktop_auth_failure(
    ctx: &RequestContext,
    principal: Option<&crate::auth::AuthPrincipal>,
    user_id: Option<Uuid>,
    actor_label: Option<&str>,
    action: &str,
    target_type: &str,
    reason: &str,
) {
    let entry = if let Some(p) = principal {
        AuditLogEntry::from_principal(p, action, target_type)
    } else {
        AuditLogEntry {
            project_id: None,
            actor_type: crate::audit::AuditActorType::User,
            actor_id: user_id,
            actor_label: actor_label.unwrap_or("anonymous").to_string(),
            action: action.to_string(),
            target_type: target_type.to_string(),
            target_id: user_id.map(|id| id.to_string()),
            detail: json!({}),
            request_id: Some(ctx.request_id.clone()),
            client_ip: ctx.client_ip.clone(),
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
        }
    }
    .with_detail(json!({
        "outcome": "failed",
        "reason": reason
    }))
    .with_request_id(Some(ctx.request_id.clone()))
    .with_client_ip(ctx.client_ip.clone());

    if let Err(err) = record_audit_log(&ctx.state.pool, entry).await {
        tracing::warn!(action = action, reason = reason, "Failed to persist desktop auth failure audit log: {}", err.code);
    }
}

fn is_valid_pkce_verifier(raw: &str) -> bool {
    (43..=128).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

/// `POST /api/auth/desktop/authorize` — `UserJwt` only; issues a 5-minute single-use PKCE auth code.
pub async fn desktop_authorize(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;
    if user.must_change_password {
        return Err(ServerError::password_change_required());
    }

    let body: DesktopAuthorizeRequest = ctx.parse_json()?;
    let redirect_url_base = match validate_desktop_redirect_uri(&body.redirect_uri) {
        Ok(url) => url,
        Err(reason) => {
            record_audit_log(
                &ctx.state.pool,
                AuditLogEntry::from_principal(&principal, "auth.desktop_authorize", "desktop_auth_code")
                    .with_detail(json!({
                        "outcome": "failed",
                        "reason": reason
                    }))
                    .with_request_id(Some(ctx.request_id.clone()))
                    .with_client_ip(ctx.client_ip.clone()),
            )
            .await?;
            return Err(ServerError::validation_failed(
                "回调地址 redirect_uri 必须为 http://127.0.0.1:<port>/callback 或 http://[::1]:<port>/callback，且不得包含用户信息、查询参数或片段",
                "Invalid `redirect_uri`: must be exact http://127.0.0.1:<port>/callback or http://[::1]:<port>/callback without userinfo, query, or fragment",
            ));
        }
    };

    if body.code_challenge_method != "S256" {
        record_desktop_auth_failure(
            ctx,
            Some(&principal),
            None,
            None,
            "auth.desktop_authorize",
            "desktop_auth_code",
            "invalid_challenge_method",
        )
        .await;
        return Err(ServerError::validation_failed(
            "PKCE code_challenge_method 仅支持 S256",
            "PKCE `code_challenge_method` must be `S256`",
        ));
    }
    if !is_valid_pkce_challenge(&body.code_challenge) {
        record_desktop_auth_failure(
            ctx,
            Some(&principal),
            None,
            None,
            "auth.desktop_authorize",
            "desktop_auth_code",
            "invalid_code_challenge",
        )
        .await;
        return Err(ServerError::validation_failed(
            "PKCE code_challenge 格式无效（需为 43 位 base64url 字符）",
            "Invalid PKCE `code_challenge` (must be exact 43 base64url characters)",
        ));
    }

    let state = body.state.trim();
    if state.is_empty() || state.len() > 256 || state.chars().any(char::is_control) {
        record_desktop_auth_failure(
            ctx,
            Some(&principal),
            None,
            None,
            "auth.desktop_authorize",
            "desktop_auth_code",
            "invalid_state",
        )
        .await;
        return Err(ServerError::validation_failed(
            "授权 state 参数无效（不能为空且长度不超过 256 字符）",
            "Invalid `state` parameter (must be non-empty, <= 256 chars, no control characters)",
        ));
    }

    let token_name = validate_desktop_token_name(body.token_name.as_deref())?;
    let ttl_days = validate_user_token_ttl_days(body.expires_in_days)?;
    let canonical_redirect_uri = redirect_url_base.as_str().to_string();
    let generated = crypto::generate_desktop_auth_code();
    let expires_at = Utc::now() + chrono::Duration::minutes(DESKTOP_AUTH_CODE_TTL_MINUTES);

    let mut tx = ctx.state.pool.begin().await?;
    let code_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_desktop_auth_codes (
            user_id, code_hash, code_challenge, code_challenge_method,
            redirect_uri, token_name, token_ttl_days, expires_at
        )
        VALUES ($1, $2, $3, 'S256', $4, $5, $6, $7)
        RETURNING id
        "#,
    )
    .bind(user.user_id)
    .bind(&generated.code_hash)
    .bind(&body.code_challenge)
    .bind(&canonical_redirect_uri)
    .bind(&token_name)
    .bind(ttl_days as i32)
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "auth.desktop_authorize", "desktop_auth_code")
            .with_target_id(code_id.to_string())
            .with_detail(json!({
                "outcome": "succeeded",
                "redirect_uri": canonical_redirect_uri,
                "token_name": token_name,
                "expires_in_days": ttl_days
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    let mut redirect_url = redirect_url_base;
    redirect_url
        .query_pairs_mut()
        .append_pair("code", &generated.plaintext)
        .append_pair("state", state);

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "code": generated.plaintext,
            "redirect_url": redirect_url.as_str(),
            "expires_at": expires_at
        }),
    ))
}

/// `POST /api/auth/desktop/exchange` — anonymous single-use PKCE exchange issuing an `smu_` token.
pub async fn desktop_exchange(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    if let Err(retry_after) = ctx
        .state
        .settings_runtime
        .check_desktop_exchange_rate_limit(ctx.client_ip.as_deref())
    {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            None,
            "auth.desktop_exchange",
            "desktop_auth_code",
            "rate_limited",
        )
        .await;
        let err = ServerError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "server.login_rate_limited",
            format!("授权兑换尝试过于频繁，请在 {retry_after} 秒后重试"),
            format!("Too many exchange attempts, please retry after {retry_after} seconds"),
        )
        .with_request_id(&ctx.request_id);
        let mut resp = err.into_http_response();
        if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(http::header::RETRY_AFTER, v);
        }
        return Ok(resp);
    }

    let body: DesktopExchangeRequest = ctx.parse_json()?;

    let raw_code = body.code.trim();
    if raw_code.is_empty() || raw_code.len() > 256 {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            None,
            "auth.desktop_exchange",
            "desktop_auth_code",
            "invalid_code_format",
        )
        .await;
        return Err(ServerError::desktop_auth_code_invalid());
    }
    if !is_valid_pkce_verifier(&body.code_verifier) {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            None,
            "auth.desktop_exchange",
            "desktop_auth_code",
            "invalid_code_verifier",
        )
        .await;
        return Err(ServerError::desktop_auth_code_invalid());
    }
    let supplied_redirect_uri = body.redirect_uri.trim();
    if supplied_redirect_uri.is_empty() {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            None,
            "auth.desktop_exchange",
            "desktop_auth_code",
            "missing_redirect_uri",
        )
        .await;
        return Err(ServerError::bad_request(
            "缺少必填字段 redirect_uri",
            "Missing required field `redirect_uri`",
        ));
    }

    let code_hash = crypto::hash_token_sha256(raw_code);
    let mut tx = ctx.state.pool.begin().await?;
    let row_opt = sqlx::query_as::<_, DesktopExchangeRow>(
        r#"
        SELECT
            c.id,
            c.user_id,
            c.code_challenge,
            c.code_challenge_method,
            c.redirect_uri,
            c.token_name,
            c.token_ttl_days,
            c.expires_at,
            c.consumed_at,
            u.username,
            u.display_name,
            u.email,
            u.avatar_object_id,
            u.locale,
            u.is_super_admin,
            u.is_disabled,
            u.must_change_password,
            u.token_version,
            u.created_at AS user_created_at,
            u.updated_at AS user_updated_at
        FROM simmock_desktop_auth_codes c
        JOIN simmock_users u ON u.id = c.user_id
        WHERE c.code_hash = $1
        FOR UPDATE OF c
        "#,
    )
    .bind(&code_hash)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = row_opt else {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            None,
            "auth.desktop_exchange",
            "desktop_auth_code",
            "code_not_found",
        )
        .await;
        return Err(ServerError::desktop_auth_code_invalid());
    };

    let now = Utc::now();
    if row.consumed_at.is_some()
        || row.expires_at <= now
        || row.code_challenge_method != "S256"
    {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(row.user_id),
            Some(&row.username),
            "auth.desktop_exchange",
            "desktop_auth_code",
            if row.consumed_at.is_some() {
                "code_already_consumed"
            } else if row.expires_at <= now {
                "code_expired"
            } else {
                "invalid_challenge_method"
            },
        )
        .await;
        return Err(ServerError::desktop_auth_code_invalid());
    }
    if !crypto::constant_time_eq_str(supplied_redirect_uri, &row.redirect_uri) {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(row.user_id),
            Some(&row.username),
            "auth.desktop_exchange",
            "desktop_auth_code",
            "redirect_uri_mismatch",
        )
        .await;
        return Err(ServerError::desktop_auth_code_invalid());
    }
    if !crypto::verify_pkce_s256(&body.code_verifier, &row.code_challenge) {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(row.user_id),
            Some(&row.username),
            "auth.desktop_exchange",
            "desktop_auth_code",
            "pkce_verification_failed",
        )
        .await;
        return Err(ServerError::desktop_auth_code_invalid());
    }
    if row.is_disabled {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(row.user_id),
            Some(&row.username),
            "auth.desktop_exchange",
            "desktop_auth_code",
            "user_disabled",
        )
        .await;
        return Err(ServerError::user_disabled());
    }
    if row.must_change_password {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(row.user_id),
            Some(&row.username),
            "auth.desktop_exchange",
            "desktop_auth_code",
            "password_change_required",
        )
        .await;
        return Err(ServerError::password_change_required());
    }

    let consumed = sqlx::query(
        r#"
        UPDATE simmock_desktop_auth_codes
        SET consumed_at = NOW()
        WHERE id = $1 AND consumed_at IS NULL
        "#,
    )
    .bind(row.id)
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() != 1 {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(row.user_id),
            Some(&row.username),
            "auth.desktop_exchange",
            "desktop_auth_code",
            "code_already_consumed",
        )
        .await;
        return Err(ServerError::desktop_auth_code_invalid());
    }

    let generated = crypto::generate_user_token();
    let token_expires_at = now + chrono::Duration::days(i64::from(row.token_ttl_days));
    let token_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_user_tokens (
            user_id, name, token_prefix, token_hash, expires_at, token_version
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id
        "#,
    )
    .bind(row.user_id)
    .bind(&row.token_name)
    .bind(&generated.prefix)
    .bind(&generated.token_hash)
    .bind(token_expires_at)
    .bind(row.token_version)
    .fetch_one(&mut *tx)
    .await?;

    let user = UserPublic {
        id: row.user_id,
        username: row.username,
        display_name: row.display_name,
        email: row.email,
        avatar_object_id: row.avatar_object_id,
        locale: row.locale,
        is_super_admin: row.is_super_admin,
        is_disabled: row.is_disabled,
        must_change_password: row.must_change_password,
        token_version: row.token_version,
        created_at: row.user_created_at,
        updated_at: row.user_updated_at,
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry {
            project_id: None,
            actor_type: crate::audit::AuditActorType::User,
            actor_id: Some(user.id),
            actor_label: user.username.clone(),
            action: "auth.desktop_exchange".to_string(),
            target_type: "user_token".to_string(),
            target_id: Some(token_id.to_string()),
            detail: json!({
                "auth_code_id": row.id,
                "token_prefix": generated.prefix,
                "name": row.token_name,
                "expires_at": token_expires_at
            }),
            request_id: Some(ctx.request_id.clone()),
            client_ip: ctx.client_ip.clone(),
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
        },
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "token": generated.plaintext,
            "token_id": token_id,
            "token_prefix": generated.prefix,
            "expires_at": token_expires_at,
            "user": user
        }),
    ))
}

/// `POST /api/auth/desktop/login` — anonymous username/password login returning an `smu_` token without bumping `token_version`.
pub async fn desktop_login(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let body: DesktopLoginRequest = ctx.parse_json()?;
    if let Err(retry_after) = ctx
        .state
        .settings_runtime
        .check_login_rate_limit(ctx.client_ip.as_deref())
    {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            None,
            "auth.desktop_login",
            "user",
            "rate_limited",
        )
        .await;
        let err = ServerError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "server.login_rate_limited",
            format!("登录尝试过于频繁，请在 {retry_after} 秒后重试"),
            format!("Too many login attempts, please retry after {retry_after} seconds"),
        )
        .with_request_id(&ctx.request_id);
        let mut resp = err.into_http_response();
        if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(http::header::RETRY_AFTER, v);
        }
        return Ok(resp);
    }

    let username = body.username.trim();
    if username.is_empty() || body.password.is_empty() {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            (!username.is_empty()).then_some(username),
            "auth.desktop_login",
            "user",
            "missing_credentials",
        )
        .await;
        return Err(ServerError::invalid_credentials());
    }
    let token_name = validate_desktop_token_name(body.token_name.as_deref())?;
    let ttl_days = validate_user_token_ttl_days(body.expires_in_days)?;

    let user_opt = sqlx::query_as::<_, LoginUserRow>(
        r#"
        SELECT
            id, username, password_hash, display_name, email, avatar_object_id,
            locale, is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        FROM simmock_users
        WHERE LOWER(username) = LOWER($1)
        "#,
    )
    .bind(username)
    .fetch_optional(&ctx.state.pool)
    .await?;

    let Some(user_row) = user_opt else {
        record_desktop_auth_failure(
            ctx,
            None,
            None,
            Some(username),
            "auth.desktop_login",
            "user",
            "user_not_found",
        )
        .await;
        return Err(ServerError::invalid_credentials());
    };

    // Verify password BEFORE status checks to prevent account state enumeration.
    let valid_pw = crypto::verify_password(&body.password, &user_row.password_hash)
        .map_err(|_| ServerError::invalid_credentials())?;
    if !valid_pw {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(user_row.id),
            Some(&user_row.username),
            "auth.desktop_login",
            "user",
            "invalid_password",
        )
        .await;
        return Err(ServerError::invalid_credentials());
    }
    if user_row.is_disabled {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(user_row.id),
            Some(&user_row.username),
            "auth.desktop_login",
            "user",
            "user_disabled",
        )
        .await;
        return Err(ServerError::user_disabled());
    }
    if user_row.must_change_password {
        record_desktop_auth_failure(
            ctx,
            None,
            Some(user_row.id),
            Some(&user_row.username),
            "auth.desktop_login",
            "user",
            "password_change_required",
        )
        .await;
        return Err(ServerError::password_change_required());
    }

    let user = UserPublic::from(user_row);
    let generated = crypto::generate_user_token();
    let expires_at = Utc::now() + chrono::Duration::days(ttl_days);

    // Intentionally do NOT increment `simmock_users.token_version` so browser JWTs survive
    // even when `single_session = true`.
    let mut tx = ctx.state.pool.begin().await?;
    let token_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_user_tokens (
            user_id, name, token_prefix, token_hash, expires_at, token_version
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id
        "#,
    )
    .bind(user.id)
    .bind(&token_name)
    .bind(&generated.prefix)
    .bind(&generated.token_hash)
    .bind(expires_at)
    .bind(user.token_version)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry {
            project_id: None,
            actor_type: crate::audit::AuditActorType::User,
            actor_id: Some(user.id),
            actor_label: user.username.clone(),
            action: "auth.desktop_login".to_string(),
            target_type: "user_token".to_string(),
            target_id: Some(token_id.to_string()),
            detail: json!({
                "username": user.username,
                "token_prefix": generated.prefix,
                "name": token_name,
                "expires_at": expires_at
            }),
            request_id: Some(ctx.request_id.clone()),
            client_ip: ctx.client_ip.clone(),
            snapshot_before: None,
            snapshot_after: None,
            snapshot_master_key: None,
        },
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "token": generated.plaintext,
            "token_id": token_id,
            "token_prefix": generated.prefix,
            "expires_at": expires_at,
            "user": user
        }),
    ))
}
