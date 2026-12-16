use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::ai::actions::{
    apply_confirmed_action, build_action_plan, compute_grant_scope_key, issue_confirm_token_tx,
    undo_applied_action, ActionApplyRequest, ActionPreviewRequest, ConfirmTokenRequest,
};
use crate::ai::require_user_principal;
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::ai_assistant::load_user_ai_permissions;
use crate::routers::{parse_uuid_param, validate_max_chars, RequestContext};

#[derive(Debug, Deserialize)]
struct GrantActionCapabilityRequest {
    conversation_id: Uuid,
    #[serde(default)]
    project_id: Option<Uuid>,
    capability: String,
    action: String,
}

#[derive(Debug, Deserialize)]
struct UndoActionRequest {
    conversation_id: Uuid,
}

#[derive(Debug, FromRow, Serialize)]
struct AiActionListItem {
    id: Uuid,
    conversation_id: Option<Uuid>,
    project_id: Option<Uuid>,
    capability: String,
    action_type: String,
    status: String,
    target_type: String,
    target_id: Option<Uuid>,
    payload_digest: String,
    applied_at: Option<DateTime<Utc>>,
    undone_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

/// `GET /api/ai/assistant/actions/grant`
pub async fn list_action_grants(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let conv_id = match ctx.query_param("conversation_id") {
        Some(ref raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(raw, "会话 ID", "conversation_id")?)
        }
        _ => None,
    };

    type GrantRowTuple = (Uuid, Uuid, Option<Uuid>, String, String, String, DateTime<Utc>);
    let rows: Vec<GrantRowTuple> = if let Some(cid) = conv_id {
        sqlx::query_as(
            "SELECT id, conversation_id, project_id, capability, action, scope_key, created_at
             FROM simmock_ai_capability_grants
             WHERE user_id = $1 AND conversation_id = $2
             ORDER BY created_at DESC",
        )
        .bind(user.user_id)
        .bind(cid)
        .fetch_all(&ctx.state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, conversation_id, project_id, capability, action, scope_key, created_at
             FROM simmock_ai_capability_grants
             WHERE user_id = $1
             ORDER BY created_at DESC
             LIMIT 100",
        )
        .bind(user.user_id)
        .fetch_all(&ctx.state.pool)
        .await?
    };

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.0,
                "conversation_id": r.1,
                "project_id": r.2,
                "capability": r.3,
                "action": r.4,
                "scope_key": r.5,
                "created_at": r.6
            })
        })
        .collect();
    Ok(json_response(StatusCode::OK, &json!(items)))
}

/// `POST /api/ai/assistant/actions/grant` — grants session-level `create`/`update` capability (never `delete`).
pub async fn grant_action_capability(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let body: GrantActionCapabilityRequest = ctx.parse_json()?;

    let capability = body.capability.trim().to_string();
    if capability.is_empty() {
        return Err(ServerError::validation_failed(
            "capability 不能为空",
            "`capability` must not be empty",
        ));
    }
    validate_max_chars(&capability, 64, "capability", "capability")?;

    let action = body.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "create" | "update") {
        return Err(ServerError::validation_failed(
            "仅 create / update 动作支持会话级授权，删除操作必须逐次确认",
            "Only `create` and `update` actions can be session-granted; delete actions require per-action approval",
        ));
    }

    // Verify conversation ownership and optional project membership.
    let conv_owner: Option<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM simmock_ai_conversations WHERE id = $1",
    )
    .bind(body.conversation_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .flatten();
    if conv_owner != Some(user.user_id) {
        return Err(ServerError::forbidden(
            "AI 会话不存在或无权操作",
            "AI conversation not found or access forbidden",
        ));
    }
    if let Some(pid) = body.project_id {
        let proj = resolve_project(&ctx.state.pool, &pid.to_string()).await?;
        authorize_project_access(&ctx.state.pool, &principal, &proj, ProjectRole::Member).await?;
    }

    let perms = load_user_ai_permissions(&ctx.state.pool, user.user_id).await?;
    if (action == "create" && !perms.allow_create) || (action == "update" && !perms.allow_update) {
        return Err(ServerError::forbidden(
            format!("当前用户未开启 AI `{action}` 全局操作权限"),
            format!("User AI permission `allow_{action}` is disabled"),
        ));
    }
    if capability == "sql_operation" && !perms.allow_datasource_query {
        return Err(ServerError::forbidden(
            "当前用户未开启 AI 数据源 SQL 权限",
            "User AI permission `allow_datasource_query` is disabled",
        ));
    }

    let scope_key = compute_grant_scope_key(
        user.user_id,
        body.conversation_id,
        body.project_id,
        &capability,
        &action,
    );

    let mut tx = ctx.state.pool.begin().await?;
    let inserted = sqlx::query(
        r#"
        INSERT INTO simmock_ai_capability_grants (
            user_id, conversation_id, project_id, capability, action, scope_key
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (scope_key) DO NOTHING
        "#,
    )
    .bind(user.user_id)
    .bind(body.conversation_id)
    .bind(body.project_id)
    .bind(&capability)
    .bind(&action)
    .bind(&scope_key)
    .execute(&mut *tx)
    .await?;

    if inserted.rows_affected() > 0 {
        sqlx::query(
            r#"
            INSERT INTO simmock_ai_actions (
                user_id, conversation_id, project_id, capability,
                action_type, status, target_type, payload_digest, payload
            )
            VALUES ($1, $2, $3, $4, 'grant', 'granted', 'capability', $5, $6)
            "#,
        )
        .bind(user.user_id)
        .bind(body.conversation_id)
        .bind(body.project_id)
        .bind(&capability)
        .bind(&scope_key)
        .bind(json!({ "action": action, "scope_key": scope_key }))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "granted": true, "scope_key": scope_key }),
    ))
}

/// `POST /api/ai/assistant/actions/preview`
pub async fn preview_action(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let body: ActionPreviewRequest = ctx.parse_json()?;
    let plan = build_action_plan(&ctx.state.pool, &principal, &body).await?;
    Ok(json_response(StatusCode::OK, &plan.preview_response))
}

/// `POST /api/ai/assistant/actions/confirm-token`
pub async fn issue_confirm_token(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let body: ConfirmTokenRequest = ctx.parse_json()?;
    let (token, expires_in) =
        issue_confirm_token_tx(&ctx.state.pool, &principal, &body).await?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "token": token, "expires_in": expires_in }),
    ))
}

/// `POST /api/ai/assistant/actions/apply`
pub async fn apply_action(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let body: ActionApplyRequest = ctx.parse_json()?;
    let (action_id, project_id, operation_id) = apply_confirmed_action(
        &ctx.state.pool,
        &principal,
        &body,
        &ctx.request_id,
        ctx.client_ip.as_deref(),
    )
    .await?;
    if let Some(pid) = project_id {
        ctx.state.invalidate_gateway_cache(pid).await;
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "applied": true,
            "action_id": action_id,
            "project_id": project_id,
            "operation_id": operation_id
        }),
    ))
}

/// `POST /api/ai/assistant/actions/{action_id}/undo`
pub async fn undo_action(
    ctx: &RequestContext,
    action_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let action_id = parse_uuid_param(action_id_raw, "动作 ID", "action_id")?;
    let body: UndoActionRequest = ctx.parse_json()?;

    let project_id = undo_applied_action(
        &ctx.state.pool,
        &principal,
        action_id,
        body.conversation_id,
        &ctx.request_id,
        ctx.client_ip.as_deref(),
    )
    .await?;
    if let Some(pid) = project_id {
        ctx.state.invalidate_gateway_cache(pid).await;
    }

    Ok(json_response(StatusCode::OK, &json!({ "undone": true })))
}

/// `GET /api/ai/assistant/actions`
pub async fn list_actions(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let conv_id = match ctx.query_param("conversation_id") {
        Some(ref raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(raw, "会话 ID", "conversation_id")?)
        }
        _ => None,
    };

    let items: Vec<AiActionListItem> = if let Some(cid) = conv_id {
        sqlx::query_as(
            "SELECT id, conversation_id, project_id, capability, action_type, status,
                    target_type, target_id, TRIM(payload_digest) AS payload_digest,
                    applied_at, undone_at, created_at
             FROM simmock_ai_actions
             WHERE user_id = $1 AND conversation_id = $2
             ORDER BY created_at DESC
             LIMIT 100",
        )
        .bind(user.user_id)
        .bind(cid)
        .fetch_all(&ctx.state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, conversation_id, project_id, capability, action_type, status,
                    target_type, target_id, TRIM(payload_digest) AS payload_digest,
                    applied_at, undone_at, created_at
             FROM simmock_ai_actions
             WHERE user_id = $1
             ORDER BY created_at DESC
             LIMIT 100",
        )
        .bind(user.user_id)
        .fetch_all(&ctx.state.pool)
        .await?
    };

    Ok(json_response(StatusCode::OK, &json!(items)))
}
