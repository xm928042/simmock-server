use std::time::Duration;

use bytes::Bytes;
use http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::Deserialize;
use serde_json::json;
use sqlx::FromRow;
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
        let bumped: i32 = sqlx::query_scalar(
            "UPDATE simmock_users SET token_version = token_version + 1, updated_at = NOW() WHERE id = $1 RETURNING token_version",
        )
        .bind(user.id)
        .fetch_one(&ctx.state.pool)
        .await?;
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

/// `POST /api/auth/logout` — increments `token_version` to revoke all active JWTs for the user.
pub async fn logout(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;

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

/// `GET /api/auth/me` — returns sanitized profile and permission summary for the authenticated JWT user.
pub async fn me(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;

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

/// `POST /api/auth/change-password` — verifies old password, updates hash, clears `must_change_password`, and bumps `token_version`.
pub async fn change_password(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;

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
    let user = principal.require_user()?;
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
    let user = principal.require_user()?;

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
