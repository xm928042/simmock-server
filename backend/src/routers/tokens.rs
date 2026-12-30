use std::str::FromStr;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole, TokenScope};
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::{json_response, json_response_with_total};
use crate::routers::{parse_uuid_param, validate_max_chars, RequestContext};

/// Sanitized project token metadata (NEVER contains `token_hash` or `plaintext_token`).
#[derive(Debug, Clone, Serialize, FromRow)]
struct ProjectTokenMetadata {
    id: Uuid,
    project_id: Uuid,
    name: String,
    token_prefix: String,
    scopes: String,
    expires_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    created_by: Option<Uuid>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateProjectTokenRequest {
    name: String,
    #[serde(default, alias = "scope")]
    scopes: Option<String>,
    #[serde(default)]
    expires_at: Option<DateTime<Utc>>,
}

/// `GET /api/projects/{project_ref}/tokens` — `Admin+` JWT only; lists masked metadata.
pub async fn list_tokens(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user_jwt()?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let items = sqlx::query_as::<_, ProjectTokenMetadata>(
        r#"
        SELECT
            id, project_id, name, token_prefix, scopes,
            expires_at, revoked_at, created_by, created_at
        FROM simmock_project_tokens
        WHERE project_id = $1
        ORDER BY created_at DESC, id ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/projects/{project_ref}/tokens` — `Admin+` JWT only; returns `plaintext_token` once.
pub async fn create_token(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let body: CreateProjectTokenRequest = ctx.parse_json()?;
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(ServerError::validation_failed(
            "项目令牌名称不能为空",
            "Project token name must not be empty",
        ));
    }
    validate_max_chars(&name, 120, "令牌名称", "name")?;

    let scope = match body.scopes {
        Some(ref raw) => TokenScope::from_str(raw)?,
        None => TokenScope::Read,
    };

    if let Some(exp) = body.expires_at {
        if exp <= Utc::now() {
            return Err(ServerError::validation_failed(
                "令牌过期时间必须晚于当前时间",
                "Token expiration time must be in the future",
            ));
        }
    }

    let generated = crypto::generate_project_token();

    let mut tx = ctx.state.pool.begin().await?;
    let created = sqlx::query_as::<_, ProjectTokenMetadata>(
        r#"
        INSERT INTO simmock_project_tokens (
            project_id, name, token_prefix, token_hash, scopes, expires_at, created_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING
            id, project_id, name, token_prefix, scopes,
            expires_at, revoked_at, created_by, created_at
        "#,
    )
    .bind(project.id)
    .bind(&name)
    .bind(&generated.prefix)
    .bind(&generated.token_hash)
    .bind(scope.as_str())
    .bind(body.expires_at)
    .bind(user.user_id)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "token.create", "project_token")
            .with_project_id(Some(project.id))
            .with_target_id(created.id.to_string())
            .with_detail(json!({
                "name": created.name,
                "token_prefix": created.token_prefix,
                "scopes": created.scopes,
                "expires_at": created.expires_at
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "token": created,
            "plaintext_token": generated.plaintext
        }),
    ))
}

/// `DELETE /api/projects/{project_ref}/tokens/{token_id}` — `Admin+` JWT only soft revocation.
pub async fn revoke_token(
    ctx: &RequestContext,
    project_ref: &str,
    raw_token_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = principal.require_user_jwt()?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;
    let token_id = parse_uuid_param(raw_token_id, "令牌 ID", "token_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let revoked = sqlx::query_as::<_, ProjectTokenMetadata>(
        r#"
        UPDATE simmock_project_tokens
        SET revoked_at = COALESCE(revoked_at, NOW())
        WHERE id = $1 AND project_id = $2
        RETURNING
            id, project_id, name, token_prefix, scopes,
            expires_at, revoked_at, created_by, created_at
        "#,
    )
    .bind(token_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("项目令牌不存在", "Project token not found"))?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "token.revoke", "project_token")
            .with_project_id(Some(project.id))
            .with_target_id(revoked.id.to_string())
            .with_detail(json!({
                "token_prefix": revoked.token_prefix,
                "revoked_at": revoked.revoked_at
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "token": revoked
        }),
    ))
}

#[derive(Debug, Clone, FromRow)]
struct UserTokenRow {
    id: Uuid,
    name: String,
    token_prefix: String,
    expires_at: Option<DateTime<Utc>>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

/// Sanitized `smu_` user token metadata (NEVER contains `token_hash` or plaintext `token`).
#[derive(Debug, Clone, Serialize)]
struct UserTokenMetadata {
    id: Uuid,
    name: String,
    token_prefix: String,
    expires_at: Option<DateTime<Utc>>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    status: &'static str,
}

impl UserTokenRow {
    fn into_metadata(self, now: DateTime<Utc>) -> UserTokenMetadata {
        let status = if self.revoked_at.is_some() {
            "revoked"
        } else if self.expires_at.is_some_and(|exp| exp <= now) {
            "expired"
        } else {
            "active"
        };
        UserTokenMetadata {
            id: self.id,
            name: self.name,
            token_prefix: self.token_prefix,
            expires_at: self.expires_at,
            last_used_at: self.last_used_at,
            revoked_at: self.revoked_at,
            created_at: self.created_at,
            status,
        }
    }
}

#[derive(Debug, Deserialize)]
struct CreateUserTokenRequest {
    name: String,
    #[serde(default)]
    expires_in_days: Option<i64>,
}

/// `GET /api/auth/tokens` — `UserJwt` only; lists current user's `smu_` token metadata.
pub async fn list_user_tokens(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;
    let (limit, offset) = ctx.limit_offset(1000, 1000)?;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_user_tokens WHERE user_id = $1",
    )
    .bind(user.user_id)
    .fetch_one(&ctx.state.pool)
    .await?;

    let rows = sqlx::query_as::<_, UserTokenRow>(
        r#"
        SELECT
            id, name, token_prefix, expires_at, last_used_at, revoked_at, created_at
        FROM simmock_user_tokens
        WHERE user_id = $1
        ORDER BY created_at DESC, id ASC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(user.user_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&ctx.state.pool)
    .await?;

    let now = Utc::now();
    let items: Vec<UserTokenMetadata> = rows.into_iter().map(|r| r.into_metadata(now)).collect();

    Ok(json_response_with_total(
        StatusCode::OK,
        &json!({ "items": items }),
        total,
    ))
}

/// `POST /api/auth/tokens` — `UserJwt` only; creates a named `smu_` token and returns plaintext ONCE.
pub async fn create_user_token(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;
    if user.must_change_password {
        return Err(ServerError::password_change_required());
    }

    let body: CreateUserTokenRequest = ctx.parse_json()?;
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(ServerError::validation_failed(
            "用户令牌名称不能为空",
            "User token name must not be empty",
        ));
    }
    validate_max_chars(&name, 120, "令牌名称", "name")?;

    let ttl_days = crate::routers::auth::validate_user_token_ttl_days(body.expires_in_days)?;
    let now = Utc::now();
    let expires_at = now + chrono::Duration::days(ttl_days);
    let generated = crypto::generate_user_token();

    let mut tx = ctx.state.pool.begin().await?;
    let row = sqlx::query_as::<_, UserTokenRow>(
        r#"
        INSERT INTO simmock_user_tokens (
            user_id, name, token_prefix, token_hash, expires_at, token_version
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING
            id, name, token_prefix, expires_at, last_used_at, revoked_at, created_at
        "#,
    )
    .bind(user.user_id)
    .bind(&name)
    .bind(&generated.prefix)
    .bind(&generated.token_hash)
    .bind(expires_at)
    .bind(user.token_version)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "user_token.create", "user_token")
            .with_target_id(row.id.to_string())
            .with_detail(json!({
                "name": row.name,
                "token_prefix": row.token_prefix,
                "expires_at": row.expires_at
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    let item = row.into_metadata(now);
    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "token": generated.plaintext,
            "token_id": item.id,
            "token_prefix": item.token_prefix,
            "expires_at": item.expires_at,
            "item": item
        }),
    ))
}

/// `DELETE /api/auth/tokens/{token_id}` — `UserJwt` only; revokes only the caller's own active `smu_` token.
pub async fn revoke_user_token(
    ctx: &RequestContext,
    raw_token_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user_jwt()?;
    let token_id = parse_uuid_param(raw_token_id, "令牌 ID", "token_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let revoked = sqlx::query_as::<_, UserTokenRow>(
        r#"
        UPDATE simmock_user_tokens
        SET revoked_at = NOW()
        WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL
        RETURNING
            id, name, token_prefix, expires_at, last_used_at, revoked_at, created_at
        "#,
    )
    .bind(token_id)
    .bind(user.user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ServerError::not_found(
            "用户令牌不存在或已吊销",
            "User token not found or already revoked",
        )
    })?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "user_token.revoke", "user_token")
            .with_target_id(revoked.id.to_string())
            .with_detail(json!({
                "token_prefix": revoked.token_prefix,
                "revoked_at": revoked.revoked_at
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "item": revoked.into_metadata(Utc::now())
        }),
    ))
}
