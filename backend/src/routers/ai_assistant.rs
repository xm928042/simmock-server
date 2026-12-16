use std::collections::HashSet;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::ai::provider::{
    invoke_provider_completion, is_config_accessible_to_user, record_ai_usage,
    resolve_ai_config_for_request, AiConfigRow, AI_CONFIG_SELECT_COLS,
};
use crate::ai::{
    require_user_principal, sha256_hex, sniff_safe_raster_image_mime, ChatTurn, MAX_AI_IMAGE_BYTES,
};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{escape_like_pattern, parse_uuid_param, validate_max_chars, RequestContext};

static X_CONTENT_TYPE_OPTIONS: HeaderName = HeaderName::from_static("x-content-type-options");

const DEFAULT_SYSTEM_PROMPT: &str = "You are SimMock AI Assistant. Give accurate, concise engineering assistance on mock templates and API contracts.";

#[derive(Debug, Clone, Default, Serialize, Deserialize, FromRow)]
pub struct AiPermissionsDto {
    pub allow_create: bool,
    pub allow_update: bool,
    pub allow_delete: bool,
    pub allow_datasource_query: bool,
}

/// Loads fail-closed user AI operation permissions (`false` for all flags when row is absent).
pub async fn load_user_ai_permissions(
    pool: &sqlx::PgPool,
    user_id: Uuid,
) -> Result<AiPermissionsDto, ServerError> {
    let row = sqlx::query_as::<_, AiPermissionsDto>(
        "SELECT allow_create, allow_update, allow_delete, allow_datasource_query
         FROM simmock_user_ai_permissions
         WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AiConversationDto {
    pub id: Uuid,
    pub project_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub scope: String,
    pub kind: String,
    pub title: String,
    pub selected_config_id: Option<Uuid>,
    pub op_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct AiMessageRow {
    id: Uuid,
    role: String,
    content: String,
    meta: Option<Value>,
    context: Option<Value>,
    ai_config_id: Option<Uuid>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct AiImageMetaRow {
    id: Uuid,
    message_id: Option<Uuid>,
    mime: String,
    width: Option<i32>,
    height: Option<i32>,
    expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
struct CreateConversationRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    project_ref: Option<String>,
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    selected_config_id: Option<Uuid>,
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RenameConversationRequest {
    title: String,
}

#[derive(Debug, Deserialize)]
struct SetConversationModelRequest {
    selected_config_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
struct StreamChatRequest {
    #[serde(default)]
    conversation_id: Option<Uuid>,
    message: String,
    #[serde(default)]
    project_ref: Option<String>,
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    selected_config_id: Option<Uuid>,
    #[serde(default)]
    image_ids: Vec<Uuid>,
    #[serde(default)]
    context: Option<Value>,
    #[serde(default)]
    locale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdatePermissionsRequest {
    allow_create: bool,
    allow_update: bool,
    allow_delete: bool,
    allow_datasource_query: bool,
}

#[derive(Debug, Clone)]
pub struct ImageRuntimeSettings {
    pub image_enabled: bool,
    pub storage_backend: crate::settings_registry::StorageBackendKind,
    pub retention_days: i64,
    pub cleanup_interval_h: u64,
    pub cleanup_batch: i64,
    pub per_message_max: usize,
    pub per_request_max: usize,
    pub session_quota_mb: i64,
    pub user_quota_mb: i64,
}

/// Reads platform `ai_image_*` runtime limits cleanly from `simmock_system_settings` (with legacy `ai.image_*` fallback).
pub async fn load_image_runtime_settings(
    pool: &sqlx::PgPool,
) -> Result<ImageRuntimeSettings, ServerError> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT key, value_text FROM simmock_system_settings
         WHERE key IN (
             'ai_image_enabled', 'ai.image_enabled',
             'ai_image_storage_backend',
             'ai_image_retention_days', 'ai.image_retention_days',
             'ai_image_cleanup_interval_h',
             'ai_image_cleanup_batch',
             'ai_image_per_message_max', 'ai.image_per_message_max',
             'ai_image_per_request_max',
             'ai_image_session_quota_mb',
             'ai_image_user_quota_mb'
         )",
    )
    .fetch_all(pool)
    .await?;

    let mut map = std::collections::HashMap::with_capacity(rows.len());
    for (k, v_opt) in rows {
        if let Some(raw) = v_opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            map.insert(k, raw);
        }
    }

    let get_val = |primary: &str, fallback: Option<&str>| -> Option<&str> {
        map.get(primary)
            .map(String::as_str)
            .or_else(|| fallback.and_then(|fb| map.get(fb).map(String::as_str)))
    };

    let image_enabled = get_val("ai_image_enabled", Some("ai.image_enabled"))
        .and_then(crate::settings_registry::parse_bool_str)
        .unwrap_or(true);
    let storage_backend = get_val("ai_image_storage_backend", None)
        .and_then(crate::settings_registry::StorageBackendKind::parse)
        .unwrap_or(crate::settings_registry::StorageBackendKind::Db);
    let retention_days = get_val("ai_image_retention_days", Some("ai.image_retention_days"))
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v.clamp(1, 365))
        .unwrap_or(7);
    let cleanup_interval_h = get_val("ai_image_cleanup_interval_h", None)
        .and_then(|s| s.parse::<u64>().ok())
        .map(|v| v.clamp(1, 720))
        .unwrap_or(24);
    let cleanup_batch = get_val("ai_image_cleanup_batch", None)
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v.clamp(1, 5000))
        .unwrap_or(200);
    let per_message_max = get_val("ai_image_per_message_max", Some("ai.image_per_message_max"))
        .and_then(|s| s.parse::<usize>().ok())
        .map(|v| v.clamp(1, 10))
        .unwrap_or(4);
    let per_request_max = get_val("ai_image_per_request_max", None)
        .and_then(|s| s.parse::<usize>().ok())
        .map(|v| v.clamp(1, 32))
        .unwrap_or(8);
    let session_quota_mb = get_val("ai_image_session_quota_mb", None)
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v.clamp(1, 10240))
        .unwrap_or(100);
    let user_quota_mb = get_val("ai_image_user_quota_mb", None)
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v.clamp(1, 51200))
        .unwrap_or(500);

    Ok(ImageRuntimeSettings {
        image_enabled,
        storage_backend,
        retention_days,
        cleanup_interval_h,
        cleanup_batch,
        per_message_max,
        per_request_max,
        session_quota_mb,
        user_quota_mb,
    })
}

async fn resolve_optional_project_id(
    ctx: &RequestContext,
    principal: &crate::auth::AuthPrincipal,
    project_ref: Option<&str>,
    project_id: Option<Uuid>,
) -> Result<Option<Uuid>, ServerError> {
    let resolved = if let Some(raw_ref) = project_ref.map(str::trim).filter(|s| !s.is_empty()) {
        Some(resolve_project(&ctx.state.pool, raw_ref).await?)
    } else if let Some(pid) = project_id {
        Some(resolve_project(&ctx.state.pool, &pid.to_string()).await?)
    } else {
        None
    };

    if let Some(proj) = resolved {
        authorize_project_access(&ctx.state.pool, principal, &proj, ProjectRole::Viewer).await?;
        return Ok(Some(proj.id));
    }
    Ok(None)
}

async fn load_owned_conversation(
    pool: &sqlx::PgPool,
    conv_id: Uuid,
    principal: &crate::auth::AuthPrincipal,
) -> Result<AiConversationDto, ServerError> {
    let user = require_user_principal(principal)?;
    let row = sqlx::query_as::<_, AiConversationDto>(
        "SELECT id, project_id, user_id, scope, kind, title, selected_config_id, op_id, created_at, updated_at
         FROM simmock_ai_conversations
         WHERE id = $1",
    )
    .bind(conv_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ServerError::not_found("AI 会话不存在", "AI conversation not found"))?;

    if row.user_id != Some(user.user_id) {
        return Err(ServerError::forbidden(
            "无权访问他人的 AI 会话",
            "Forbidden to access another user's AI conversation",
        ));
    }

    if let Some(pid) = row.project_id {
        let proj = resolve_project(pool, &pid.to_string()).await?;
        authorize_project_access(pool, principal, &proj, ProjectRole::Viewer).await?;
    }

    Ok(row)
}

/// `GET /api/ai/assistant/config`
pub async fn get_assistant_config(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;

    let conv_pinned = match ctx.query_param("conversation_id") {
        Some(ref raw) if !raw.trim().is_empty() => {
            let cid = parse_uuid_param(raw, "会话 ID", "conversation_id")?;
            let conv = load_owned_conversation(&ctx.state.pool, cid, &principal).await?;
            conv.selected_config_id
        }
        _ => None,
    };

    if let Some(ref p_ref) = ctx.query_param("project_ref") {
        let _ = resolve_optional_project_id(ctx, &principal, Some(p_ref), None).await?;
    }

    let resolved =
        resolve_ai_config_for_request(&ctx.state.pool, user.user_id, None, conv_pinned).await?;
    let img_settings = load_image_runtime_settings(&ctx.state.pool).await?;

    let payload = match resolved.config {
        Some(cfg) => json!({
            "configured": true,
            "config_id": cfg.id,
            "name": cfg.name,
            "model": cfg.model,
            "source": cfg.scope,
            "supports_vision": cfg.supports_vision,
            "context_window": cfg.context_window,
            "selected_config_invalid": resolved.selected_config_invalid,
            "image_enabled": img_settings.image_enabled,
            "image_retention_days": img_settings.retention_days,
            "image_per_message_max": img_settings.per_message_max,
            "image_per_request_max": img_settings.per_request_max,
            "image_session_quota_mb": img_settings.session_quota_mb,
            "image_user_quota_mb": img_settings.user_quota_mb
        }),
        None => json!({
            "configured": false,
            "config_id": null,
            "name": null,
            "model": null,
            "source": null,
            "supports_vision": false,
            "context_window": null,
            "selected_config_invalid": resolved.selected_config_invalid,
            "image_enabled": img_settings.image_enabled,
            "image_retention_days": img_settings.retention_days,
            "image_per_message_max": img_settings.per_message_max,
            "image_per_request_max": img_settings.per_request_max,
            "image_session_quota_mb": img_settings.session_quota_mb,
            "image_user_quota_mb": img_settings.user_quota_mb
        }),
    };

    Ok(json_response(StatusCode::OK, &payload))
}

/// `GET /api/ai/assistant/permissions`
pub async fn get_assistant_permissions(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let perms = load_user_ai_permissions(&ctx.state.pool, user.user_id).await?;
    Ok(json_response(StatusCode::OK, &json!(perms)))
}

/// `PUT /api/ai/assistant/permissions`
pub async fn put_assistant_permissions(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let body: UpdatePermissionsRequest = ctx.parse_json()?;

    let saved = sqlx::query_as::<_, AiPermissionsDto>(
        r#"
        INSERT INTO simmock_user_ai_permissions (
            user_id, allow_create, allow_update, allow_delete, allow_datasource_query, updated_at
        )
        VALUES ($1, $2, $3, $4, $5, NOW())
        ON CONFLICT (user_id) DO UPDATE
            SET allow_create = EXCLUDED.allow_create,
                allow_update = EXCLUDED.allow_update,
                allow_delete = EXCLUDED.allow_delete,
                allow_datasource_query = EXCLUDED.allow_datasource_query,
                updated_at = NOW()
        RETURNING allow_create, allow_update, allow_delete, allow_datasource_query
        "#,
    )
    .bind(user.user_id)
    .bind(body.allow_create)
    .bind(body.allow_update)
    .bind(body.allow_delete)
    .bind(body.allow_datasource_query)
    .fetch_one(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!(saved)))
}

/// `GET /api/ai/assistant/conversations`
pub async fn list_conversations(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;

    let project_id = match ctx.query_param("project_ref") {
        Some(ref r) if !r.trim().is_empty() => {
            resolve_optional_project_id(ctx, &principal, Some(r), None).await?
        }
        _ => None,
    };
    let q_opt = ctx
        .query_param("q")
        .map(|s| s.trim().chars().take(120).collect::<String>())
        .filter(|s| !s.is_empty());
    let limit: i64 = ctx
        .query_param("limit")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(1, 200);

    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, project_id, user_id, scope, kind, title, selected_config_id, op_id, created_at, updated_at
         FROM simmock_ai_conversations
         WHERE user_id = ",
    );
    qb.push_bind(user.user_id);
    if let Some(pid) = project_id {
        qb.push(" AND project_id = ");
        qb.push_bind(pid);
    }
    if let Some(ref q) = q_opt {
        let pat = format!("%{}%", escape_like_pattern(q));
        qb.push(" AND title ILIKE ");
        qb.push_bind(pat);
        qb.push(" ESCAPE '\\'");
    }
    qb.push(" ORDER BY updated_at DESC LIMIT ");
    qb.push_bind(limit);

    let rows = qb
        .build_query_as::<AiConversationDto>()
        .fetch_all(&ctx.state.pool)
        .await?;
    Ok(json_response(StatusCode::OK, &json!(rows)))
}

/// `POST /api/ai/assistant/conversations`
pub async fn create_conversation(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let body: CreateConversationRequest = if ctx.body.is_empty() {
        CreateConversationRequest {
            title: None,
            project_ref: None,
            project_id: None,
            selected_config_id: None,
            kind: None,
        }
    } else {
        ctx.parse_json()?
    };

    let resolved_proj = resolve_optional_project_id(
        ctx,
        &principal,
        body.project_ref.as_deref(),
        body.project_id,
    )
    .await?;
    let scope = if resolved_proj.is_some() {
        "project"
    } else {
        "global"
    };
    let kind = body
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("assistant");
    validate_max_chars(kind, 24, "会话类型", "kind")?;

    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("New AI Session")
        .to_string();
    validate_max_chars(&title, 200, "会话标题", "title")?;

    if let Some(cfg_id) = body.selected_config_id {
        let _ =
            resolve_ai_config_for_request(&ctx.state.pool, user.user_id, Some(cfg_id), None).await?;
    }

    let created = sqlx::query_as::<_, AiConversationDto>(
        r#"
        INSERT INTO simmock_ai_conversations (
            project_id, user_id, scope, kind, title, selected_config_id
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id, project_id, user_id, scope, kind, title, selected_config_id, op_id, created_at, updated_at
        "#,
    )
    .bind(resolved_proj)
    .bind(user.user_id)
    .bind(scope)
    .bind(kind)
    .bind(&title)
    .bind(body.selected_config_id)
    .fetch_one(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::CREATED, &json!(created)))
}

/// `GET /api/ai/assistant/conversations/{conversation_id}`
pub async fn get_conversation(
    ctx: &RequestContext,
    conv_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let conv_id = parse_uuid_param(conv_id_raw, "会话 ID", "conversation_id")?;
    let conv = load_owned_conversation(&ctx.state.pool, conv_id, &principal).await?;
    Ok(json_response(StatusCode::OK, &json!(conv)))
}

/// `PATCH /api/ai/assistant/conversations/{conversation_id}`
pub async fn rename_conversation(
    ctx: &RequestContext,
    conv_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _user = require_user_principal(&principal)?;
    let conv_id = parse_uuid_param(conv_id_raw, "会话 ID", "conversation_id")?;
    let _ = load_owned_conversation(&ctx.state.pool, conv_id, &principal).await?;

    let body: RenameConversationRequest = ctx.parse_json()?;
    let title = body.title.trim().to_string();
    if title.is_empty() {
        return Err(ServerError::validation_failed(
            "会话标题不能为空",
            "Conversation title must not be empty",
        ));
    }
    validate_max_chars(&title, 200, "会话标题", "title")?;

    let updated = sqlx::query_as::<_, AiConversationDto>(
        "UPDATE simmock_ai_conversations SET title = $2, updated_at = NOW()
         WHERE id = $1
         RETURNING id, project_id, user_id, scope, kind, title, selected_config_id, op_id, created_at, updated_at",
    )
    .bind(conv_id)
    .bind(&title)
    .fetch_one(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!(updated)))
}

/// `DELETE /api/ai/assistant/conversations/{conversation_id}`
pub async fn delete_conversation(
    ctx: &RequestContext,
    conv_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let conv_id = parse_uuid_param(conv_id_raw, "会话 ID", "conversation_id")?;
    let _ = load_owned_conversation(&ctx.state.pool, conv_id, &principal).await?;

    sqlx::query("DELETE FROM simmock_ai_conversations WHERE id = $1 AND user_id = $2")
        .bind(conv_id)
        .bind(user.user_id)
        .execute(&ctx.state.pool)
        .await?;

    Ok(json_response(StatusCode::OK, &json!({ "deleted": true })))
}

/// `PUT /api/ai/assistant/conversations/{conversation_id}/model`
pub async fn set_conversation_model(
    ctx: &RequestContext,
    conv_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let conv_id = parse_uuid_param(conv_id_raw, "会话 ID", "conversation_id")?;
    let _ = load_owned_conversation(&ctx.state.pool, conv_id, &principal).await?;
    let body: SetConversationModelRequest = ctx.parse_json()?;

    if let Some(cfg_id) = body.selected_config_id {
        let sql = format!("SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1");
        let cfg = sqlx::query_as::<_, AiConfigRow>(&sql)
            .bind(cfg_id)
            .fetch_optional(&ctx.state.pool)
            .await?
            .ok_or_else(|| ServerError::not_found("AI 配置不存在", "AI config not found"))?;
        if !is_config_accessible_to_user(&ctx.state.pool, &cfg, user.user_id).await? {
            return Err(ServerError::forbidden(
                "当前账号无权绑定该 AI 模型配置",
                "Forbidden to bind unauthorized or disabled AI config",
            ));
        }
    }

    let updated = sqlx::query_as::<_, AiConversationDto>(
        "UPDATE simmock_ai_conversations SET selected_config_id = $2, updated_at = NOW()
         WHERE id = $1
         RETURNING id, project_id, user_id, scope, kind, title, selected_config_id, op_id, created_at, updated_at",
    )
    .bind(conv_id)
    .bind(body.selected_config_id)
    .fetch_one(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!(updated)))
}

/// `GET /api/ai/assistant/conversations/{conversation_id}/messages`
pub async fn list_conversation_messages(
    ctx: &RequestContext,
    conv_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let conv_id = parse_uuid_param(conv_id_raw, "会话 ID", "conversation_id")?;
    let _ = load_owned_conversation(&ctx.state.pool, conv_id, &principal).await?;

    let msgs = sqlx::query_as::<_, AiMessageRow>(
        "SELECT id, role, content, meta, context, ai_config_id, created_at
         FROM simmock_ai_messages
         WHERE conversation_id = $1
         ORDER BY created_at ASC",
    )
    .bind(conv_id)
    .fetch_all(&ctx.state.pool)
    .await?;

    let imgs = sqlx::query_as::<_, AiImageMetaRow>(
        "SELECT img.id, img.message_id, obj.mime, obj.width, obj.height, img.expires_at
         FROM simmock_ai_images img
         JOIN simmock_storage_objects obj ON obj.id = img.object_id
         WHERE img.conversation_id = $1 AND img.user_id = $2
         ORDER BY img.created_at ASC",
    )
    .bind(conv_id)
    .bind(user.user_id)
    .fetch_all(&ctx.state.pool)
    .await?;

    let now = Utc::now();
    let out: Vec<Value> = msgs
        .into_iter()
        .map(|m| {
            let msg_imgs: Vec<Value> = imgs
                .iter()
                .filter(|img| img.message_id == Some(m.id))
                .map(|img| {
                    let expired = img.expires_at.is_some_and(|exp| exp <= now);
                    json!({
                        "id": img.id,
                        "mime": img.mime,
                        "width": img.width,
                        "height": img.height,
                        "expired": expired
                    })
                })
                .collect();
            json!({
                "id": m.id,
                "role": m.role,
                "content": m.content,
                "meta": m.meta,
                "context": m.context,
                "ai_config_id": m.ai_config_id,
                "images": msg_imgs,
                "created_at": m.created_at
            })
        })
        .collect();

    Ok(json_response(StatusCode::OK, &json!(out)))
}

/// Precheck run before buffering request body on `POST /api/ai/assistant/images`.
pub async fn precheck_ai_image_upload_guard(
    state: &crate::state::AppState,
    headers: &http::HeaderMap,
) -> Result<(), ServerError> {
    let principal =
        crate::auth::authenticate_request(&state.pool, &state.config.jwt_secret, headers).await?;
    let _user = require_user_principal(&principal)?;
    let img_settings = load_image_runtime_settings(&state.pool).await?;
    if !img_settings.image_enabled {
        return Err(ServerError::forbidden(
            "系统已关闭 AI 图片上传功能",
            "AI image uploads are disabled by system policy",
        ));
    }
    Ok(())
}

/// `POST /api/ai/assistant/images`
pub async fn upload_ai_image(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let img_settings = load_image_runtime_settings(&ctx.state.pool).await?;
    if !img_settings.image_enabled {
        return Err(ServerError::forbidden(
            "系统已关闭 AI 图片上传功能",
            "AI image uploads are disabled by system policy",
        ));
    }

    if ctx.body.len() > MAX_AI_IMAGE_BYTES {
        return Err(ServerError::payload_too_large(MAX_AI_IMAGE_BYTES));
    }

    let mime = sniff_safe_raster_image_mime(&ctx.body)?;
    let sha = sha256_hex(&ctx.body);
    let size_bytes = i64::try_from(ctx.body.len()).unwrap_or(i64::MAX);
    let user_quota_bytes = img_settings.user_quota_mb.clamp(1, 51_200).saturating_mul(1_048_576);
    let used_bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(obj.size_bytes), 0)::BIGINT
         FROM simmock_ai_images img
         JOIN simmock_storage_objects obj ON obj.id = img.object_id
         WHERE img.user_id = $1 AND (img.expires_at IS NULL OR img.expires_at > NOW())",
    )
    .bind(user.user_id)
    .fetch_one(&ctx.state.pool)
    .await?;
    if used_bytes.saturating_add(size_bytes) > user_quota_bytes {
        return Err(ServerError::validation_failed(
            format!(
                "单用户 AI 图片配额已超限（已用 {} B，本次 {} B，配额 {} MB），请先清理旧图片",
                used_bytes, size_bytes, img_settings.user_quota_mb
            ),
            format!(
                "Per-user AI image quota exceeded (used {} bytes, adding {} bytes, quota {} MB); clean up old images",
                used_bytes, size_bytes, img_settings.user_quota_mb
            ),
        ));
    }

    let expires_at = Utc::now() + Duration::days(img_settings.retention_days);

    let mut tx = ctx.state.pool.begin().await?;
    let (object_id, created_external) = crate::storage::store_object_tracked(
        &ctx.state,
        &mut tx,
        img_settings.storage_backend,
        "ai_image",
        &sha,
        mime,
        &ctx.body,
        Some(user.user_id),
    )
    .await?;

    let image_id: Uuid = match sqlx::query_scalar(
        r#"
        INSERT INTO simmock_ai_images (user_id, object_id, expires_at)
        VALUES ($1, $2, $3)
        RETURNING id
        "#,
    )
    .bind(user.user_id)
    .bind(object_id)
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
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
        StatusCode::CREATED,
        &json!({
            "id": image_id,
            "mime": mime,
            "size_bytes": size_bytes,
            "sha256": sha,
            "expires_at": expires_at
        }),
    ))
}

#[derive(Debug, FromRow)]
struct LoadedAiImageBlob {
    user_id: Uuid,
    expires_at: Option<DateTime<Utc>>,
    size_bytes: i64,
    source: String,
    storage_key: Option<String>,
    content_bytes: Option<Vec<u8>>,
}

/// `GET /api/ai/assistant/images/{image_id}`
pub async fn get_ai_image(
    ctx: &RequestContext,
    image_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let image_id = parse_uuid_param(image_id_raw, "图片 ID", "image_id")?;

    let row = sqlx::query_as::<_, LoadedAiImageBlob>(
        "SELECT img.user_id, img.expires_at, obj.size_bytes, obj.source, obj.storage_key, obj.content_bytes
         FROM simmock_ai_images img
         JOIN simmock_storage_objects obj ON obj.id = img.object_id
         WHERE img.id = $1",
    )
    .bind(image_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("AI 图片不存在", "AI image not found"))?;

    if row.user_id != user.user_id {
        return Err(ServerError::forbidden(
            "无权读取他人上传的 AI 图片",
            "Forbidden to read another user's AI image",
        ));
    }
    if row.expires_at.is_some_and(|exp| exp <= Utc::now()) {
        return Err(ServerError::new(
            StatusCode::GONE,
            "server.ai_image_expired",
            "AI 图片已超过保留期并失效",
            "AI image has expired",
        ));
    }

    let bytes = crate::storage::read_storage_object(
        &ctx.state,
        &row.source,
        row.storage_key.as_deref(),
        row.content_bytes,
    )
    .await?
    .unwrap_or_default();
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

/// `DELETE /api/ai/assistant/images/{image_id}`
pub async fn delete_ai_image(
    ctx: &RequestContext,
    image_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let image_id = parse_uuid_param(image_id_raw, "图片 ID", "image_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT user_id, object_id FROM simmock_ai_images WHERE id = $1 FOR UPDATE",
    )
    .bind(image_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((owner_id, object_id)) = row else {
        return Err(ServerError::not_found("AI 图片不存在", "AI image not found"));
    };
    if owner_id != user.user_id {
        return Err(ServerError::forbidden(
            "无权删除他人的 AI 图片",
            "Forbidden to delete another user's AI image",
        ));
    }

    sqlx::query("DELETE FROM simmock_ai_images WHERE id = $1")
        .bind(image_id)
        .execute(&mut *tx)
        .await?;

    let orphan_physical =
        crate::storage::delete_unreferenced_storage_object_in_tx(&mut tx, object_id).await?;

    tx.commit().await?;

    if let Some((source, storage_key)) = orphan_physical {
        crate::storage::delete_physical_object_best_effort(
            &ctx.state,
            &source,
            storage_key.as_deref(),
        )
        .await;
    }

    Ok(json_response(StatusCode::OK, &json!({ "deleted": true })))
}

/// Cleans up a batch of expired `simmock_ai_images` rows and any orphaned physical storage objects.
pub async fn cleanup_expired_ai_images(
    state: &crate::state::AppState,
    batch_size: i64,
) -> Result<u64, ServerError> {
    let limit = batch_size.clamp(1, 5000);
    let mut tx = state.pool.begin().await?;
    let expired_rows: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, object_id, thumb_object_id
         FROM simmock_ai_images
         WHERE expires_at IS NOT NULL AND expires_at <= NOW()
         ORDER BY expires_at ASC
         LIMIT $1
         FOR UPDATE SKIP LOCKED",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;

    if expired_rows.is_empty() {
        tx.commit().await?;
        return Ok(0);
    }

    let image_ids: Vec<Uuid> = expired_rows.iter().map(|r| r.0).collect();
    let mut candidate_obj_ids = HashSet::new();
    for (_, oid, thumb_oid) in &expired_rows {
        candidate_obj_ids.insert(*oid);
        if let Some(tid) = thumb_oid {
            candidate_obj_ids.insert(*tid);
        }
    }

    let deleted_res = sqlx::query("DELETE FROM simmock_ai_images WHERE id = ANY($1)")
        .bind(&image_ids)
        .execute(&mut *tx)
        .await?;
    let deleted_count = deleted_res.rows_affected();

    let mut physical_orphans = Vec::new();
    for oid in candidate_obj_ids {
        if let Some(orphan) =
            crate::storage::delete_unreferenced_storage_object_in_tx(&mut tx, oid).await?
        {
            physical_orphans.push(orphan);
        }
    }

    tx.commit().await?;

    for (source, storage_key) in physical_orphans {
        crate::storage::delete_physical_object_best_effort(state, &source, storage_key.as_deref())
            .await;
    }

    Ok(deleted_count)
}

fn sse_response(frames: String) -> Response<Full<Bytes>> {
    let mut resp = Response::new(Full::new(Bytes::from(frames)));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp
}

fn format_sse_event(event: &str, data: &Value) -> String {
    let serialized = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string());
    format!("event: {event}\ndata: {serialized}\n\n")
}

/// `POST /api/ai/assistant/stream` — context-budgeted multimodal SSE chat completion.
pub async fn stream_assistant_chat(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let body: StreamChatRequest = ctx.parse_json()?;

    let user_text = body.message.trim().to_string();
    if user_text.is_empty() && body.image_ids.is_empty() {
        return Err(ServerError::validation_failed(
            "发送消息内容与附图不能同时为空",
            "Message content and attached images cannot both be empty",
        ));
    }
    validate_max_chars(&user_text, 16_000, "消息内容", "message")?;

    let existing_conv = if let Some(cid) = body.conversation_id {
        Some(load_owned_conversation(&ctx.state.pool, cid, &principal).await?)
    } else {
        None
    };

    let resolved_proj_for_new = if existing_conv.is_none() {
        resolve_optional_project_id(
            ctx,
            &principal,
            body.project_ref.as_deref(),
            body.project_id,
        )
        .await?
    } else {
        None
    };

    let resolved = resolve_ai_config_for_request(
        &ctx.state.pool,
        user.user_id,
        body.selected_config_id,
        existing_conv.as_ref().and_then(|c| c.selected_config_id),
    )
    .await?;
    let Some(cfg) = resolved.config else {
        return Err(ServerError::bad_request(
            "尚未配置或启用可用的 AI 模型，请先配置或联系管理员授权",
            "No enabled AI model configuration is available; configure or request access first",
        ));
    };

    // Validate multimodal image attachments BEFORE creating a new conversation row.
    let img_settings = load_image_runtime_settings(&ctx.state.pool).await?;
    let mut image_data_urls = Vec::new();
    let mut dedup_ids = HashSet::new();
    let mut unique_image_ids = Vec::new();
    for img_id in &body.image_ids {
        if dedup_ids.insert(*img_id) {
            unique_image_ids.push(*img_id);
        }
    }

    if !unique_image_ids.is_empty() {
        if !img_settings.image_enabled {
            return Err(ServerError::forbidden(
                "系统已关闭 AI 多模态图片功能",
                "AI image attachments are disabled by system policy",
            ));
        }
        if unique_image_ids.len() > img_settings.per_message_max {
            return Err(ServerError::validation_failed(
                format!("单条消息最多附带 {} 张图片", img_settings.per_message_max),
                format!(
                    "At most {} images allowed per message",
                    img_settings.per_message_max
                ),
            ));
        }
        if !cfg.supports_vision {
            return Err(ServerError::validation_failed(
                format!("当前模型 `{}` 未启用视觉/多模态输入支持 (supports_vision=false)", cfg.model),
                format!(
                    "Current model `{}` does not support vision inputs (supports_vision=false)",
                    cfg.model
                ),
            ));
        }

        let now = Utc::now();
        let mut new_images_total_bytes = 0_i64;
        for img_id in &unique_image_ids {
            let img_row = sqlx::query_as::<_, LoadedAiImageBlob>(
                "SELECT img.user_id, img.expires_at, obj.size_bytes, obj.source, obj.storage_key, obj.content_bytes
                 FROM simmock_ai_images img
                 JOIN simmock_storage_objects obj ON obj.id = img.object_id
                 WHERE img.id = $1",
            )
            .bind(img_id)
            .fetch_optional(&ctx.state.pool)
            .await?
            .ok_or_else(|| {
                ServerError::not_found("附带的 AI 图片不存在", "Attached AI image not found")
            })?;
            if img_row.user_id != user.user_id {
                return Err(ServerError::forbidden(
                    "无权引用他人上传的图片",
                    "Forbidden to attach another user's AI image",
                ));
            }
            if img_row.expires_at.is_some_and(|exp| exp <= now) {
                return Err(ServerError::validation_failed(
                    "附带的图片已过期，请重新上传",
                    "Attached image has expired; please re-upload",
                ));
            }
            new_images_total_bytes = new_images_total_bytes.saturating_add(img_row.size_bytes.max(0));
            let raw = crate::storage::read_storage_object(
                &ctx.state,
                &img_row.source,
                img_row.storage_key.as_deref(),
                img_row.content_bytes,
            )
            .await?
            .unwrap_or_default();
            let safe_mime = sniff_safe_raster_image_mime(&raw)?;
            let b64 = BASE64_STANDARD.encode(&raw);
            image_data_urls.push(format!("data:{safe_mime};base64,{b64}"));
        }

        let session_quota_bytes = img_settings
            .session_quota_mb
            .clamp(1, 10_240)
            .saturating_mul(1_048_576);
        let existing_conv_bytes: i64 = if let Some(ref c) = existing_conv {
            sqlx::query_scalar(
                "SELECT COALESCE(SUM(obj.size_bytes), 0)::BIGINT
                 FROM simmock_ai_images img
                 JOIN simmock_storage_objects obj ON obj.id = img.object_id
                 WHERE img.conversation_id = $1
                   AND img.message_id IS NOT NULL
                   AND (img.expires_at IS NULL OR img.expires_at > NOW())",
            )
            .bind(c.id)
            .fetch_one(&ctx.state.pool)
            .await?
        } else {
            0
        };
        if existing_conv_bytes.saturating_add(new_images_total_bytes) > session_quota_bytes {
            return Err(ServerError::validation_failed(
                format!(
                    "当前会话图片存储配额已超限（已用 {} B，本次 {} B，配额 {} MB）",
                    existing_conv_bytes, new_images_total_bytes, img_settings.session_quota_mb
                ),
                format!(
                    "Per-conversation AI image quota exceeded (used {} bytes, adding {} bytes, quota {} MB)",
                    existing_conv_bytes, new_images_total_bytes, img_settings.session_quota_mb
                ),
            ));
        }
    }

    // Load conversation history before persisting the new user turn.
    let history_rows = if let Some(ref c) = existing_conv {
        sqlx::query_as::<_, AiMessageRow>(
            "SELECT id, role, content, meta, context, ai_config_id, created_at
             FROM simmock_ai_messages
             WHERE conversation_id = $1
             ORDER BY created_at ASC",
        )
        .bind(c.id)
        .fetch_all(&ctx.state.pool)
        .await?
    } else {
        Vec::new()
    };

    // Enforce `ai_image_per_request_max` (current message images first, remaining budget backfilled from newest history).
    if image_data_urls.len() > img_settings.per_request_max {
        image_data_urls.truncate(img_settings.per_request_max);
    }
    let mut remaining_image_budget = img_settings
        .per_request_max
        .saturating_sub(image_data_urls.len());
    let mut history_images_by_msg: std::collections::HashMap<Uuid, Vec<String>> =
        std::collections::HashMap::new();
    if cfg.supports_vision
        && img_settings.image_enabled
        && remaining_image_budget > 0
    {
        if let Some(ref c) = existing_conv {
            const MAX_HISTORY_IMAGE_TOTAL_BYTES: i64 = 4 * 1024 * 1024;
            #[derive(Debug, FromRow)]
            struct HistoryImageMetaRow {
                message_id: Uuid,
                object_id: Uuid,
                size_bytes: i64,
                source: String,
                storage_key: Option<String>,
            }
            let meta_limit = i64::try_from(remaining_image_budget.saturating_mul(2).max(1)).unwrap_or(16);
            let hist_metas = sqlx::query_as::<_, HistoryImageMetaRow>(
                "SELECT img.message_id, img.object_id, obj.size_bytes, obj.source, obj.storage_key
                 FROM simmock_ai_images img
                 JOIN simmock_storage_objects obj ON obj.id = img.object_id
                 WHERE img.conversation_id = $1
                   AND img.message_id IS NOT NULL
                   AND (img.expires_at IS NULL OR img.expires_at > NOW())
                 ORDER BY img.created_at DESC
                 LIMIT $2",
            )
            .bind(c.id)
            .bind(meta_limit)
            .fetch_all(&ctx.state.pool)
            .await?;

            let mut accumulated_bytes: i64 = 0;
            for hmeta in hist_metas {
                if remaining_image_budget == 0 {
                    break;
                }
                if hmeta.size_bytes <= 0 || hmeta.size_bytes > MAX_AI_IMAGE_BYTES as i64 {
                    continue;
                }
                if accumulated_bytes.saturating_add(hmeta.size_bytes) > MAX_HISTORY_IMAGE_TOTAL_BYTES {
                    continue;
                }
                let db_bytes = if hmeta.source == "db" {
                    sqlx::query_scalar::<_, Option<Vec<u8>>>(
                        "SELECT content_bytes FROM simmock_storage_objects WHERE id = $1",
                    )
                    .bind(hmeta.object_id)
                    .fetch_optional(&ctx.state.pool)
                    .await?
                    .flatten()
                } else {
                    None
                };
                if let Ok(Some(raw)) = crate::storage::read_storage_object(
                    &ctx.state,
                    &hmeta.source,
                    hmeta.storage_key.as_deref(),
                    db_bytes,
                )
                .await
                {
                    if let Ok(safe_mime) = sniff_safe_raster_image_mime(&raw) {
                        let b64 = BASE64_STANDARD.encode(&raw);
                        history_images_by_msg
                            .entry(hmeta.message_id)
                            .or_default()
                            .push(format!("data:{safe_mime};base64,{b64}"));
                        accumulated_bytes = accumulated_bytes.saturating_add(hmeta.size_bytes);
                        remaining_image_budget -= 1;
                    }
                }
            }
        }
    }

    let history_turns: Vec<ChatTurn> = history_rows
        .into_iter()
        .map(|m| {
            let mut imgs = history_images_by_msg.remove(&m.id).unwrap_or_default();
            imgs.reverse();
            ChatTurn {
                role: m.role,
                content: m.content,
                image_data_urls: imgs,
            }
        })
        .collect();

    let latest_turn = ChatTurn {
        role: "user".to_string(),
        content: user_text.clone(),
        image_data_urls,
    };

    let system_prompt = if body
        .locale
        .as_deref()
        .is_some_and(|l| l.to_ascii_lowercase().starts_with("zh"))
    {
        "你是 SimMock 团队协作平台的 AI 助手。请用简体中文提供准确、简洁、注重安全与工程规范的帮助。"
    } else {
        DEFAULT_SYSTEM_PROMPT
    };

    // Persist conversation (if new), user message, and unbound image bindings atomically after validation.
    let mut tx = ctx.state.pool.begin().await?;
    let mut conv = if let Some(c) = existing_conv {
        c
    } else {
        let scope = if resolved_proj_for_new.is_some() {
            "project"
        } else {
            "global"
        };
        let auto_title: String = if user_text.is_empty() {
            "Image Chat".to_string()
        } else {
            user_text.chars().take(60).collect()
        };
        sqlx::query_as::<_, AiConversationDto>(
            r#"
            INSERT INTO simmock_ai_conversations (
                project_id, user_id, scope, kind, title, selected_config_id
            )
            VALUES ($1, $2, $3, 'assistant', $4, $5)
            RETURNING id, project_id, user_id, scope, kind, title, selected_config_id, op_id, created_at, updated_at
            "#,
        )
        .bind(resolved_proj_for_new)
        .bind(user.user_id)
        .bind(scope)
        .bind(&auto_title)
        .bind(body.selected_config_id)
        .fetch_one(&mut *tx)
        .await?
    };

    let user_msg_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_ai_messages (conversation_id, role, content, context, ai_config_id)
        VALUES ($1, 'user', $2, $3, $4)
        RETURNING id
        "#,
    )
    .bind(conv.id)
    .bind(&user_text)
    .bind(&body.context)
    .bind(cfg.id)
    .fetch_one(&mut *tx)
    .await?;

    if !unique_image_ids.is_empty() {
        sqlx::query(
            "UPDATE simmock_ai_images
             SET conversation_id = $1, message_id = $2
             WHERE id = ANY($3) AND user_id = $4 AND message_id IS NULL",
        )
        .bind(conv.id)
        .bind(user_msg_id)
        .bind(&unique_image_ids)
        .bind(user.user_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let completion = match invoke_provider_completion(
        &ctx.state,
        &cfg,
        system_prompt,
        &history_turns,
        &latest_turn,
        false,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => {
            let mut frames = format_sse_event("open", &json!({ "conversation_id": conv.id }));
            frames.push_str(&format_sse_event(
                "error",
                &json!({
                    "code": err.code,
                    "message": err.message_zh,
                    "message_en": err.message_en,
                    "status_code": err.status.as_u16()
                }),
            ));
            return Ok(sse_response(frames));
        }
    };

    let mut tx2 = ctx.state.pool.begin().await?;
    sqlx::query(
        r#"
        INSERT INTO simmock_ai_messages (conversation_id, role, content, meta, ai_config_id)
        VALUES ($1, 'assistant', $2, $3, $4)
        "#,
    )
    .bind(conv.id)
    .bind(&completion.text)
    .bind(json!({
        "ai_config_id": cfg.id,
        "model": cfg.model,
        "budget": completion.budget,
        "usage": {
            "prompt_tokens": completion.prompt_tokens,
            "completion_tokens": completion.completion_tokens,
            "total_tokens": completion.total_tokens,
            "cost_usd": completion.cost_usd
        }
    }))
    .bind(cfg.id)
    .execute(&mut *tx2)
    .await?;

    sqlx::query("UPDATE simmock_ai_conversations SET updated_at = NOW() WHERE id = $1")
        .bind(conv.id)
        .execute(&mut *tx2)
        .await?;
    conv.updated_at = Utc::now();
    tx2.commit().await?;

    record_ai_usage(
        &ctx.state.pool,
        conv.project_id,
        user.user_id,
        &cfg,
        completion.prompt_tokens,
        completion.completion_tokens,
        completion.total_tokens,
        completion.cost_usd,
        "assistant_chat",
    )
    .await?;

    const MAX_SSE_ANSWER_BYTES: usize = 4 * 1024 * 1024;
    const SSE_DELTA_CHUNK_BYTES: usize = 256;

    let mut frames = format_sse_event("open", &json!({ "conversation_id": conv.id }));
    let bounded_end = if completion.text.len() > MAX_SSE_ANSWER_BYTES {
        let mut end = MAX_SSE_ANSWER_BYTES;
        while end > 0 && !completion.text.is_char_boundary(end) {
            end -= 1;
        }
        end
    } else {
        completion.text.len()
    };
    let stream_text = &completion.text[..bounded_end];

    // Emit bounded UTF-8 chunks along valid char boundaries without intermediate Vec<char>.
    let mut offset = 0usize;
    while offset < stream_text.len() {
        let mut next = offset.saturating_add(SSE_DELTA_CHUNK_BYTES).min(stream_text.len());
        while next > offset && !stream_text.is_char_boundary(next) {
            next -= 1;
        }
        if next == offset {
            next = stream_text[offset..]
                .char_indices()
                .nth(1)
                .map(|(i, _)| offset + i)
                .unwrap_or(stream_text.len());
        }
        let delta = &stream_text[offset..next];
        frames.push_str(&format_sse_event("delta", &json!({ "delta": delta })));
        offset = next;
    }

    frames.push_str(&format_sse_event(
        "done",
        &json!({
            "conversation_id": conv.id,
            "ai_config_id": cfg.id,
            "model": cfg.model,
            "budget": completion.budget,
            "usage": {
                "prompt_tokens": completion.prompt_tokens,
                "completion_tokens": completion.completion_tokens,
                "total_tokens": completion.total_tokens,
                "cost_usd": completion.cost_usd
            },
            "error": null
        }),
    ));

    Ok(sse_response(frames))
}
