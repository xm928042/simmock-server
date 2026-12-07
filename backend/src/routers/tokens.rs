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
use crate::http_app::json_response;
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
    let user = principal.require_user()?;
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
