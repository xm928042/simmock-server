use std::collections::{BTreeMap, HashSet};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use simmock_runner::validate_sql_access;
use simmock_template::{BilingualError, TemplateEngine};
use sqlx::{FromRow, Postgres, QueryBuilder};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::ai::compiler::{build_ai_preview_context, format_template_repair_hint};
use crate::ai::guide::{self, GuideIntent};
use crate::ai::log_analyzer;
use crate::ai::manual_rag::{self, ManualCitationHit};
use crate::ai::planner;
use crate::ai::probe;
use crate::ai::provider::{
    extract_json_value, invoke_provider_messages, invoke_provider_stream,
    is_config_accessible_to_user, record_ai_usage, resolve_ai_config_for_request,
    strip_thinking_blocks, AiConfigRow, ProviderJsonOrToolOutput, ProviderStreamChunk,
    AI_CONFIG_SELECT_COLS,
};
use crate::ai::stream::spawn_sse_stream;
use crate::ai::{
    require_user_principal, sha256_hex, sniff_safe_raster_image_mime, ChatTurn, MAX_AI_IMAGE_BYTES,
};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::gateway::BoxBody;
use crate::http_app::json_response;
use crate::routers::{escape_like_pattern, parse_uuid_param, validate_max_chars, RequestContext};
use crate::state::AppState;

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
    #[serde(default)]
    page_state: Option<Value>,
    #[serde(default)]
    generation_hint: Option<String>,
    #[serde(default)]
    target_client_id: Option<String>,
    #[serde(default)]
    target_example_id: Option<Uuid>,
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

/// Reads platform `ai_image_*` runtime limits cleanly from `simmock_system_settings`.
pub async fn load_image_runtime_settings(
    pool: &sqlx::PgPool,
) -> Result<ImageRuntimeSettings, ServerError> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT key, value_text FROM simmock_system_settings
         WHERE key IN (
             'ai_image_enabled',
             'ai_image_storage_backend',
             'ai_image_retention_days',
             'ai_image_cleanup_interval_h',
             'ai_image_cleanup_batch',
             'ai_image_per_message_max',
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

    let get_val = |key: &str| -> Option<&str> { map.get(key).map(String::as_str) };

    let image_enabled = get_val("ai_image_enabled")
        .and_then(crate::settings_registry::parse_bool_str)
        .unwrap_or(true);
    let storage_backend = get_val("ai_image_storage_backend")
        .and_then(crate::settings_registry::StorageBackendKind::parse)
        .unwrap_or(crate::settings_registry::StorageBackendKind::Db);
    let retention_days = get_val("ai_image_retention_days")
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v.clamp(1, 365))
        .unwrap_or(7);
    let cleanup_interval_h = get_val("ai_image_cleanup_interval_h")
        .and_then(|s| s.parse::<u64>().ok())
        .map(|v| v.clamp(1, 720))
        .unwrap_or(24);
    let cleanup_batch = get_val("ai_image_cleanup_batch")
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v.clamp(1, 5000))
        .unwrap_or(200);
    let per_message_max = get_val("ai_image_per_message_max")
        .and_then(|s| s.parse::<usize>().ok())
        .map(|v| v.clamp(1, 10))
        .unwrap_or(4);
    let per_request_max = get_val("ai_image_per_request_max")
        .and_then(|s| s.parse::<usize>().ok())
        .map(|v| v.clamp(1, 32))
        .unwrap_or(8);
    let session_quota_mb = get_val("ai_image_session_quota_mb")
        .and_then(|s| s.parse::<i64>().ok())
        .map(|v| v.clamp(1, 10240))
        .unwrap_or(100);
    let user_quota_mb = get_val("ai_image_user_quota_mb")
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
            "image_user_quota_mb": img_settings.user_quota_mb,
            "web_ai_assistant_mode": ctx.state.config.web_ai_assistant_mode.as_str(),
            "mcp_enabled": ctx.state.config.mcp_enabled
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
            "image_user_quota_mb": img_settings.user_quota_mb,
            "web_ai_assistant_mode": ctx.state.config.web_ai_assistant_mode.as_str(),
            "mcp_enabled": ctx.state.config.mcp_enabled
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

fn clip_text_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn is_cjk_char(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch)
}

fn resolve_chat_locale(raw: Option<&str>, query: &str) -> &'static str {
    if let Some(locale) = raw {
        let lower = locale.trim().to_ascii_lowercase();
        if lower.starts_with("zh") {
            return "zh";
        }
        if lower.starts_with("en") {
            return "en";
        }
    }
    if query.chars().any(is_cjk_char) {
        "zh"
    } else {
        "en"
    }
}

fn looks_like_call_log_query(message: &str) -> bool {
    if matches!(
        probe::classify_fast_path(message),
        probe::FastPathIntent::CallLogHint
    ) {
        return true;
    }
    let lower = message.to_lowercase();
    if lower.contains("p95") || lower.contains("p99") {
        return true;
    }
    let strong_terms = [
        "调用日志",
        "调用记录",
        "请求日志",
        "访问日志",
        "错误日志",
        "调用量",
        "调用统计",
        "调用情况",
        "成功率",
        "错误率",
        "调用最多",
        "调用排行",
        "调用分布",
        "慢请求",
        "日志诊断",
        "哪个 ip",
        "哪个ip",
        "客户端 ip",
        "客户端ip",
        "哪个时段",
        "按天统计",
        "按小时统计",
        "call log",
        "request log",
        "access log",
        "error log",
        "api call",
        "slow request",
        "latency",
        "success rate",
        "error rate",
        "status code",
        "timeout",
        "which ip",
        "most calls",
        "hourly",
        "daily",
    ];
    if strong_terms.iter().any(|term| lower.contains(term)) {
        return true;
    }
    let metric_terms = [
        "p95",
        "p99",
        "成功率",
        "错误率",
        "平均延迟",
        "最大延迟",
        "响应延迟",
        "延迟分布",
        "latency",
        "success rate",
        "error rate",
        "status code",
    ];
    let subject_terms = ["调用", "请求", "接口", "日志", "api", "call", "request", "log"];
    metric_terms.iter().any(|term| lower.contains(term))
        && subject_terms.iter().any(|term| lower.contains(term))
}

fn citation_hits_to_json(hits: &[ManualCitationHit]) -> Vec<Value> {
    hits.iter()
        .map(|hit| {
            json!({
                "anchor": hit.anchor.clone(),
                "title": hit.title.clone(),
                "locale": hit.locale.clone(),
                "excerpt": hit.excerpt.clone(),
                "snippet": hit.excerpt.clone()
            })
        })
        .collect()
}

fn render_citations_for_prompt(hits: &[ManualCitationHit]) -> String {
    if hits.is_empty() {
        return "无（未检索到相关手册小节）".to_string();
    }
    hits.iter()
        .map(|hit| {
            format!(
                "- [{}] {}（locale={}）\n摘录：{}",
                hit.anchor,
                hit.title,
                hit.locale,
                clip_text_chars(&hit.excerpt, 500)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn value_to_prompt_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        _ => {
            serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
        }
    }
}

#[derive(Debug, Default)]
struct PromptContextSections {
    manual: String,
    projects: String,
    context: String,
    page_state: String,
    generation_hint: String,
    target: String,
    log_report: String,
}

fn describe_context(context: Option<&Value>, target_client_id: Option<&str>) -> String {
    let Some(ctx) = context.and_then(Value::as_object) else {
        return "无".to_string();
    };
    let mut lines = Vec::new();
    for key in ["route", "project_id", "api_id", "log_id"] {
        if let Some(text) = ctx.get(key).and_then(Value::as_str) {
            if !text.trim().is_empty() {
                lines.push(format!("{key}: {}", text.trim()));
            }
        }
    }
    if let Some(items) = ctx.get("items").and_then(Value::as_array) {
        if items.is_empty() {
            lines.push("context.items: []".to_string());
        } else {
            lines.push("context.items:".to_string());
            for (idx, item) in items.iter().enumerate() {
                let obj = item.as_object();
                let label = obj
                    .and_then(|o| o.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let kind = obj
                    .and_then(|o| o.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let client_id = obj
                    .and_then(|o| o.get("client_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let id = obj
                    .and_then(|o| o.get("id").or_else(|| o.get("key")))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let marker = if !client_id.is_empty() && target_client_id == Some(client_id) {
                    "（本轮目标 target_client_id）"
                } else {
                    ""
                };
                lines.push(format!(
                    "- [{idx}] label=\"{label}\" kind={kind} client_id={client_id} id={id}{marker}"
                ));
            }
        }
    }
    if lines.is_empty() {
        "无".to_string()
    } else {
        lines.join("\n")
    }
}

fn describe_page_state(page_state: &Value) -> String {
    if page_state.is_null() {
        return "无".to_string();
    }
    let Some(obj) = page_state.as_object() else {
        return clip_text_chars(&value_to_prompt_string(page_state), 4_000);
    };
    let mut lines = Vec::new();
    for key in [
        "kind",
        "page_token",
        "project_id",
        "api_id",
        "example_id",
        "operation_id",
        "datasource_id",
        "datasource_name",
        "protocol",
        "method",
        "path",
        "response_format",
        "name",
        "readonly",
    ] {
        if let Some(value) = obj.get(key) {
            if !value.is_null() {
                let text = value_to_prompt_string(value);
                if !text.trim().is_empty() {
                    lines.push(format!("{key}: {}", clip_text_chars(&text, 300)));
                }
            }
        }
    }
    for key in [
        "template",
        "current_body",
        "response_body",
        "sse_events",
        "ws_rules",
        "sample_vars",
    ] {
        if let Some(value) = obj.get(key) {
            if !value.is_null() {
                let text = value_to_prompt_string(value);
                if !text.trim().is_empty() {
                    lines.push(format!("{key}: {}", clip_text_chars(&text, 4_000)));
                }
            }
        }
    }
    if let Some(selection) = obj.get("selection") {
        let text = selection
            .get("text")
            .and_then(Value::as_str)
            .or_else(|| selection.as_str())
            .unwrap_or("")
            .trim();
        if !text.is_empty() {
            lines.push(format!("selection: {}", clip_text_chars(text, 2_000)));
            lines.push(
                "选区约束：本次修改尽量只改选中区域（选区仅作提示，不做服务端切片）。".to_string(),
            );
        }
    }
    let raw = clip_text_chars(&value_to_prompt_string(page_state), 5_000);
    if !raw.is_empty() {
        lines.push(format!("page_state（原始裁剪）: {raw}"));
    }
    if lines.is_empty() {
        "无".to_string()
    } else {
        lines.join("\n")
    }
}

async fn collect_projects_summary(
    state: &AppState,
    principal: &crate::auth::AuthPrincipal,
    project_id: Option<Uuid>,
) -> String {
    let mut parts = Vec::new();
    if let Ok(accessible) = probe::list_accessible_projects(&state.pool, principal).await {
        if let Some(items) = accessible.get("items").and_then(Value::as_array) {
            let compact: Vec<Value> = items
                .iter()
                .map(|item| {
                    json!({
                        "id": item.get("id"),
                        "code": item.get("code"),
                        "name": item.get("name"),
                        "my_role": item.get("my_role"),
                        "is_disabled": item.get("is_disabled")
                    })
                })
                .collect();
            parts.push(format!(
                "可访问项目（{} 个，按 RBAC 过滤）：{}",
                compact.len(),
                clip_text_chars(&Value::Array(compact).to_string(), 2_500)
            ));
        }
    }
    if let Some(pid) = project_id {
        match probe::get_project_overview(&state.pool, principal, pid).await {
            Ok(overview) => parts.push(format!(
                "当前项目与接口目录（零密钥）：{}",
                clip_text_chars(&overview.to_string(), 6_000)
            )),
            Err(err) => parts.push(format!(
                "当前项目探查失败：{} / {}",
                err.message_zh, err.message_en
            )),
        }
    } else {
        parts.push("当前未指定项目。".to_string());
    }
    parts.join("\n")
}

#[allow(clippy::too_many_arguments)]
async fn collect_prompt_context_sections(
    state: &AppState,
    principal: &crate::auth::AuthPrincipal,
    effective_project_id: Option<Uuid>,
    context: Option<&Value>,
    page_state: &Value,
    generation_hint: Option<&str>,
    target_client_id: Option<&str>,
    target_example_id: Option<Uuid>,
    citations: &[ManualCitationHit],
) -> PromptContextSections {
    let manual = render_citations_for_prompt(citations);
    let projects = collect_projects_summary(state, principal, effective_project_id).await;
    let context_summary = describe_context(context, target_client_id);
    let page_summary = describe_page_state(page_state);
    let hint = generation_hint
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| clip_text_chars(text, 4_000))
        .unwrap_or_else(|| "无".to_string());
    let target = format!(
        "target_client_id: {}\ntarget_example_id: {}",
        target_client_id
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or("无"),
        target_example_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "无".to_string())
    );
    PromptContextSections {
        manual,
        projects,
        context: context_summary,
        page_state: page_summary,
        generation_hint: hint,
        target,
        log_report: String::new(),
    }
}

fn build_log_report_prompt_block(locale: &str, markdown: &str) -> String {
    if markdown.trim().is_empty() {
        return String::new();
    }
    let diagnosis_guide = guide::log_diagnosis_guide().trim();
    if locale == "zh" {
        format!(
            "\n\n{diagnosis_guide}\n\n## 调用日志确定性诊断报告（权威事实，禁止编造）\n以下报告由后端基于 PostgreSQL 调用日志按确定性规则聚合生成，是本轮回答唯一数字来源。\n\n{markdown}"
        )
    } else {
        format!(
            "\n\n{diagnosis_guide}\n\n## Deterministic Call-Log Diagnostic Report (authoritative facts)\nThe report below was aggregated deterministically from PostgreSQL request logs by the backend and is the only source of numbers for this answer.\n\n{markdown}"
        )
    }
}

fn build_chat_system_prompt(locale: &str, sections: &PromptContextSections) -> String {
    let base = if locale == "zh" {
        "你是 SimMock 团队协作平台的 AI 助手。请用简体中文提供准确、简洁、注重安全与工程规范的帮助。"
    } else {
        DEFAULT_SYSTEM_PROMPT
    };
    let log_block = build_log_report_prompt_block(locale, &sections.log_report);
    format!(
        "{base}\n\n你可以处理通用问答、手册检索问答、项目与接口只读查询、调用日志诊断、工作流规划与页面写回。回答必须遵守 RBAC 与安全边界，严禁泄露任何密钥、密码或连接串。涉及平台用法时优先依据「手册检索结果」，并在回答中引用对应手册 anchor。\n\n## 手册检索结果（Top-K）\n{}\n\n## 只读探查：可访问项目与当前项目接口（零密钥）\n{}\n\n## 上下文托盘（context.items）\n{}\n\n## 页面状态（page_state）\n{}\n\n## 本轮目标\n{}\n\n## 补充示例（generation_hint）\n{}{log_block}",
        sections.manual,
        sections.projects,
        sections.context,
        sections.page_state,
        sections.target,
        sections.generation_hint
    )
}

fn build_generation_user_prompt(message: &str, sections: &PromptContextSections) -> String {
    format!(
        "用户需求：{}\n\n## 手册检索结果（Top-K）\n{}\n\n## 只读探查：可访问项目与当前项目接口（零密钥）\n{}\n\n## 上下文托盘（context.items）\n{}\n\n## 页面状态（page_state）\n{}\n\n## 本轮目标\n{}\n\n## 补充示例（generation_hint）\n{}\n\n请只输出约定的 JSON 对象，不要输出 Markdown 围栏或额外解释。",
        message.trim(),
        sections.manual,
        sections.projects,
        sections.context,
        sections.page_state,
        sections.target,
        sections.generation_hint
    )
}

#[derive(Debug, FromRow)]
struct TemplateEditorExampleRow {
    name: String,
    response_body: String,
    response_format: String,
    sse_events: Option<Value>,
    ws_rules: Option<Value>,
    api_id: Uuid,
    protocol: String,
    method: String,
    path: String,
}

#[derive(Debug, FromRow)]
struct BankOpPageRow {
    name: String,
    sql_text: Option<String>,
    datasource_id: Option<Uuid>,
}

#[derive(Debug, FromRow)]
struct NamedRow {
    name: String,
}

#[derive(Debug, FromRow)]
struct ApiSummaryRow {
    protocol: String,
    method: String,
    path: String,
}

fn insert_if_blank(map: &mut Map<String, Value>, key: &str, value: Value) {
    let blank = match map.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        _ => false,
    };
    if blank {
        map.insert(key.to_string(), value);
    }
}

async fn authorize_page_project(
    pool: &sqlx::PgPool,
    principal: &crate::auth::AuthPrincipal,
    project_id: Uuid,
) -> bool {
    match resolve_project(pool, &project_id.to_string()).await {
        Ok(project) => {
            authorize_project_access(pool, principal, &project, ProjectRole::Viewer)
                .await
                .is_ok()
        }
        Err(_) => false,
    }
}

async fn enrich_page_state(
    pool: &sqlx::PgPool,
    principal: &crate::auth::AuthPrincipal,
    raw_page_state: Option<&Value>,
    context: Option<&Value>,
    effective_project_id: Option<Uuid>,
    target_example_id: Option<Uuid>,
) -> Value {
    let Some(raw) = raw_page_state else {
        return Value::Null;
    };
    let mut map = raw.as_object().cloned().unwrap_or_default();
    if map
        .get("project_id")
        .and_then(Value::as_str)
        .is_none_or(|text| text.trim().is_empty())
    {
        if let Some(pid) = context
            .and_then(|value| value.get("project_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            map.insert("project_id".to_string(), json!(pid));
        } else if let Some(pid) = effective_project_id {
            map.insert("project_id".to_string(), json!(pid));
        }
    }
    if map
        .get("example_id")
        .and_then(Value::as_str)
        .is_none_or(|text| text.trim().is_empty())
    {
        if let Some(example_id) = target_example_id {
            map.insert("example_id".to_string(), json!(example_id));
        }
    }
    if map
        .get("api_id")
        .and_then(Value::as_str)
        .is_none_or(|text| text.trim().is_empty())
    {
        if let Some(api_id) = context
            .and_then(|value| value.get("api_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            map.insert("api_id".to_string(), json!(api_id));
        }
    }
    let kind = map
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let project_uuid = map
        .get("project_id")
        .and_then(Value::as_str)
        .and_then(|text| Uuid::parse_str(text.trim()).ok());
    let Some(project_uuid) = project_uuid else {
        return Value::Object(map);
    };
    if !authorize_page_project(pool, principal, project_uuid).await {
        return Value::Object(map);
    }

    if kind == "example_editor" || kind == "template" {
        let example_uuid = map
            .get("example_id")
            .and_then(Value::as_str)
            .and_then(|text| Uuid::parse_str(text.trim()).ok());
        if let Some(example_id) = example_uuid {
            if let Ok(Some(row)) = sqlx::query_as::<_, TemplateEditorExampleRow>(
                r#"
                SELECT ex.name, ex.response_body, ex.response_format, ex.sse_events, ex.ws_rules,
                       ex.api_id, a.protocol, a.method, a.path
                FROM simmock_api_examples ex
                JOIN simmock_apis a ON a.id = ex.api_id
                WHERE ex.id = $1 AND a.project_id = $2
                "#,
            )
            .bind(example_id)
            .bind(project_uuid)
            .fetch_optional(pool)
            .await
            {
                insert_if_blank(&mut map, "name", json!(row.name));
                insert_if_blank(&mut map, "response_format", json!(row.response_format));
                insert_if_blank(&mut map, "api_id", json!(row.api_id));
                insert_if_blank(&mut map, "protocol", json!(row.protocol));
                insert_if_blank(&mut map, "method", json!(row.method));
                insert_if_blank(&mut map, "path", json!(row.path));
                if let Some(events) = row.sse_events {
                    insert_if_blank(&mut map, "sse_events", events);
                }
                if let Some(rules) = row.ws_rules {
                    insert_if_blank(&mut map, "ws_rules", rules);
                }
                let has_editor_body = map.get("current_body").is_some_and(Value::is_string)
                    || map.get("template").is_some_and(Value::is_string);
                if !has_editor_body {
                    map.insert("current_body".to_string(), json!(row.response_body));
                }
            }
        }
        let api_uuid = map
            .get("api_id")
            .and_then(Value::as_str)
            .and_then(|text| Uuid::parse_str(text.trim()).ok());
        if let Some(api_id) = api_uuid {
            let needs_api = ["protocol", "method", "path"].iter().any(|key| {
                map.get(*key)
                    .and_then(Value::as_str)
                    .is_none_or(|text| text.trim().is_empty())
            });
            if needs_api {
                if let Ok(Some(row)) = sqlx::query_as::<_, ApiSummaryRow>(
                    "SELECT protocol, method, path FROM simmock_apis WHERE id = $1 AND project_id = $2",
                )
                .bind(api_id)
                .bind(project_uuid)
                .fetch_optional(pool)
                .await
                {
                    insert_if_blank(&mut map, "protocol", json!(row.protocol));
                    insert_if_blank(&mut map, "method", json!(row.method));
                    insert_if_blank(&mut map, "path", json!(row.path));
                }
            }
        }
    } else if kind == "bank_op" {
        let operation_uuid = map
            .get("operation_id")
            .and_then(Value::as_str)
            .and_then(|text| Uuid::parse_str(text.trim()).ok());
        if let Some(operation_id) = operation_uuid {
            if let Ok(Some(row)) = sqlx::query_as::<_, BankOpPageRow>(
                "SELECT name, sql_text, datasource_id FROM simmock_bank_operations WHERE id = $1 AND project_id = $2",
            )
            .bind(operation_id)
            .bind(project_uuid)
            .fetch_optional(pool)
            .await
            {
                insert_if_blank(&mut map, "name", json!(row.name));
                if !map.get("current_sql").is_some_and(Value::is_string) {
                    if let Some(sql_text) = row.sql_text {
                        map.insert("current_sql".to_string(), json!(sql_text));
                    }
                }
                if let Some(datasource_id) = row.datasource_id {
                    insert_if_blank(&mut map, "datasource_id", json!(datasource_id));
                }
            }
        }
        let datasource_uuid = map
            .get("datasource_id")
            .and_then(Value::as_str)
            .and_then(|text| Uuid::parse_str(text.trim()).ok());
        if let Some(datasource_id) = datasource_uuid {
            if let Ok(Some(row)) = sqlx::query_as::<_, NamedRow>(
                "SELECT name FROM simmock_data_sources WHERE id = $1 AND project_id = $2",
            )
            .bind(datasource_id)
            .bind(project_uuid)
            .fetch_optional(pool)
            .await
            {
                insert_if_blank(&mut map, "datasource_name", json!(row.name));
            }
        }
    }
    Value::Object(map)
}

#[allow(clippy::too_many_arguments)]
async fn ensure_chat_turn(
    pool: &sqlx::PgPool,
    existing_conv: Option<AiConversationDto>,
    resolved_proj_for_new: Option<Uuid>,
    user_id: Uuid,
    user_text: &str,
    context: &Option<Value>,
    ai_config_id: Option<Uuid>,
    selected_config_id: Option<Uuid>,
    unique_image_ids: &[Uuid],
) -> Result<(AiConversationDto, Uuid), ServerError> {
    let mut tx = pool.begin().await?;
    let conv = if let Some(conv) = existing_conv {
        conv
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
        .bind(user_id)
        .bind(scope)
        .bind(&auto_title)
        .bind(selected_config_id)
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
    .bind(user_text)
    .bind(context)
    .bind(ai_config_id)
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
        .bind(unique_image_ids.to_vec())
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok((conv, user_msg_id))
}

async fn persist_assistant_turn(
    pool: &sqlx::PgPool,
    conversation_id: Uuid,
    content: &str,
    meta: &Value,
    ai_config_id: Option<Uuid>,
) -> Result<(), ServerError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        r#"
        INSERT INTO simmock_ai_messages (conversation_id, role, content, meta, ai_config_id)
        VALUES ($1, 'assistant', $2, $3, $4)
        "#,
    )
    .bind(conversation_id)
    .bind(content)
    .bind(meta)
    .bind(ai_config_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE simmock_ai_conversations SET updated_at = NOW() WHERE id = $1")
        .bind(conversation_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn capability_overview_bilingual() -> &'static str {
    "SimMock AI 助手能力总览：\n\
1. 多协议：支持 5 种协议 HTTP、GraphQL、SSE、WebSocket、gRPC 的接口与响应模板（sse_events / ws_rules / grpc_spec）。\n\
2. 手册问答：基于中英文用户手册检索回答，并附可点击定位的手册 citations 锚点。\n\
3. 调用日志诊断：按时间、协议、状态码聚合调用量、成功率与延迟并归因异常。\n\
4. 工作流规划：受控只读探查项目后拆解步骤，经审批创建/修改项目、接口、响应示例、变量与数据银行操作。\n\
5. 页面写回：在响应模板编辑器与数据银行弹窗中生成模板或 SQL 草稿动作卡，支持应用/填入与试跑。\n\n\
SimMock AI Assistant capabilities:\n\
1. Multi-protocol: HTTP, GraphQL, SSE, WebSocket, and gRPC APIs and response templates.\n\
2. Manual Q&A: answers from the bundled Chinese/English user manual with clickable citation anchors.\n\
3. Call-log diagnosis: aggregates calls, success rate, and latency by time/protocol/status with anomaly attribution.\n\
4. Workflow planning: read-only project probing and approval-gated creation/updates for projects, APIs, response examples, variables, and Data Bank operations.\n\
5. Page write-back: generates template or SQL draft action cards for the response-template editor and Data Bank dialog, with apply/fill and test-run actions."
}

fn spawn_deterministic_text_stream(
    conversation_id: Uuid,
    content: String,
    citations: Vec<Value>,
    navigate: Value,
    permission_denied: Vec<Value>,
    permission_message: Value,
) -> Response<BoxBody> {
    spawn_sse_stream(move |tx| async move {
        if !tx
            .send_event("open", &json!({ "conversation_id": conversation_id }))
            .await
        {
            return;
        }
        if !tx
            .send_event("delta", &json!({ "delta": content }))
            .await
        {
            return;
        }
        let mut done = json!({
            "conversation_id": conversation_id,
            "answer": content,
            "citations": citations,
            "navigate": navigate,
            "ai_config_id": null,
            "model": null,
            "error": null,
            "action": null
        });
        if !permission_denied.is_empty() {
            if let Some(obj) = done.as_object_mut() {
                obj.insert("permission_denied".to_string(), Value::Array(permission_denied));
                if !permission_message.is_null() {
                    obj.insert("permission_message".to_string(), permission_message);
                }
            }
        }
        tx.send_event("done", &done).await;
    })
}

#[derive(Debug, Default)]
struct GenerationAttemptStats {
    attempts: u32,
    prompt_tokens: i32,
    completion_tokens: i32,
    total_tokens: i32,
    cost_usd: Option<f64>,
}

impl GenerationAttemptStats {
    fn record(&mut self, output: &ProviderJsonOrToolOutput) {
        self.attempts += 1;
        self.prompt_tokens = self.prompt_tokens.saturating_add(output.prompt_tokens);
        self.completion_tokens = self.completion_tokens.saturating_add(output.completion_tokens);
        self.total_tokens = self.total_tokens.saturating_add(output.total_tokens);
        if let Some(cost) = output.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + cost);
        }
    }
}

fn parse_generation_payload(output: &ProviderJsonOrToolOutput) -> (Option<Value>, String) {
    let raw = strip_thinking_blocks(&output.text).trim().to_string();
    if let Some(value) = output.json.clone() {
        if !value.is_null() {
            return (Some(value), raw);
        }
    }
    if !raw.is_empty() {
        if let Ok(value) = extract_json_value(&raw) {
            return (Some(value), raw);
        }
    }
    (None, raw)
}

fn parse_string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        }
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn template_value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Object(_) | Value::Array(_) => {
            Some(serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()))
        }
        _ => None,
    }
}

fn extract_template_generation_payload(
    value: Option<&Value>,
    raw_text: &str,
) -> (String, String, Vec<String>) {
    let mut template = String::new();
    let mut explain = String::new();
    let mut notes = Vec::new();
    if let Some(value) = value {
        if let Some(obj) = value.as_object() {
            for key in ["template", "response_body", "after", "body", "content", "text"] {
                if let Some(text) = obj.get(key).and_then(template_value_to_string) {
                    if !text.trim().is_empty() {
                        template = text;
                        break;
                    }
                }
            }
            for key in ["explain", "explanation", "summary", "reason"] {
                if let Some(text) = obj.get(key).and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        explain = text.trim().to_string();
                        break;
                    }
                }
            }
            notes = parse_string_list(obj.get("syntax_notes").or_else(|| obj.get("notes")));
            if template.is_empty()
                && (obj.contains_key("sse_events") || obj.contains_key("ws_rules"))
            {
                template = serde_json::to_string_pretty(value)
                    .unwrap_or_else(|_| value.to_string());
            }
        } else if let Some(text) = template_value_to_string(value) {
            template = text;
        }
    }
    if template.trim().is_empty() {
        let fallback = strip_thinking_blocks(raw_text).trim().to_string();
        if !fallback.is_empty() {
            template = fallback;
        }
    }
    (template, explain, notes)
}

fn is_ignorable_template_error(err: &BilingualError) -> bool {
    err.code == "template.http_disabled" || err.code == "template.http_failed"
}

fn format_template_validation_error(err: &BilingualError) -> String {
    let (zh, en) = format_template_repair_hint(err);
    format!("[{}] {} / {}", err.code, zh, en)
}

fn render_template_fragment(
    engine: &mut TemplateEngine,
    text: &str,
    label: &str,
    preview_ctx: &Value,
    errors: &mut Vec<String>,
) -> Option<String> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            match engine.render_json(&parsed, preview_ctx) {
                Ok(rendered) => {
                    return Some(
                        serde_json::to_string(&rendered)
                            .unwrap_or_else(|_| rendered.to_string()),
                    );
                }
                Err(err) => {
                    if !is_ignorable_template_error(&err) {
                        errors.push(format!("{label}: {}", format_template_validation_error(&err)));
                    }
                    return None;
                }
            }
        }
    }
    match engine.render_text(text, preview_ctx) {
        Ok(rendered) => Some(rendered),
        Err(err) => {
            if !is_ignorable_template_error(&err) {
                errors.push(format!("{label}: {}", format_template_validation_error(&err)));
            }
            None
        }
    }
}

fn validate_sse_template(
    engine: &mut TemplateEngine,
    template: &str,
    preview_ctx: &Value,
    errors: &mut Vec<String>,
) -> Option<String> {
    let parsed = match serde_json::from_str::<Value>(template) {
        Ok(value) => value,
        Err(err) => {
            errors.push(format!("SSE 模板必须是合法 JSON：{err}"));
            return None;
        }
    };
    let frames = match parsed {
        Value::Array(items) => items,
        Value::Object(obj) => match obj.get("sse_events").and_then(Value::as_array) {
            Some(items) => items.clone(),
            None => {
                errors.push(
                    "SSE 模板必须是事件帧数组或包含 sse_events 数组的对象".to_string(),
                );
                return None;
            }
        },
        _ => {
            errors.push("SSE 模板必须是事件帧数组或包含 sse_events 数组的对象".to_string());
            return None;
        }
    };
    if frames.is_empty() {
        errors.push("SSE 模板至少需要 1 个事件帧".to_string());
        return None;
    }
    let mut rendered_frames = Vec::new();
    for (idx, frame) in frames.iter().enumerate() {
        let Some(obj) = frame.as_object() else {
            errors.push(format!("sse_events[{idx}] 必须为 JSON 对象"));
            continue;
        };
        if let Some(delay) = obj.get("delay_ms") {
            if !delay.as_i64().is_some_and(|value| (0..=30_000).contains(&value)) {
                errors.push(format!("sse_events[{idx}].delay_ms 必须在 0 到 30000 毫秒之间"));
            }
        }
        let Some(data) = obj.get("data").and_then(Value::as_str) else {
            errors.push(format!("sse_events[{idx}].data 必须为字符串"));
            continue;
        };
        let rendered_data = render_template_fragment(
            engine,
            data,
            &format!("sse_events[{idx}].data"),
            preview_ctx,
            errors,
        );
        let mut rendered_frame = obj.clone();
        if let Some(text) = rendered_data {
            rendered_frame.insert("data".to_string(), json!(text));
        }
        rendered_frames.push(Value::Object(rendered_frame));
    }
    if errors.is_empty() {
        Some(
            serde_json::to_string_pretty(&Value::Array(rendered_frames))
                .unwrap_or_else(|_| "[]".to_string()),
        )
    } else {
        None
    }
}

fn render_ws_frame(
    engine: &mut TemplateEngine,
    frame: &Value,
    label: &str,
    preview_ctx: &Value,
    errors: &mut Vec<String>,
) -> Option<Value> {
    let Some(obj) = frame.as_object() else {
        errors.push(format!("{label} 必须为 JSON 对象"));
        return None;
    };
    if let Some(frame_type) = obj.get("frame_type") {
        if !frame_type.is_null()
            && !frame_type
                .as_str()
                .is_some_and(|text| matches!(text.trim(), "text" | "binary"))
        {
            errors.push(format!("{label}.frame_type 仅支持 text 或 binary"));
        }
    }
    let Some(payload) = obj.get("payload") else {
        errors.push(format!("{label} 缺少 payload"));
        return None;
    };
    let Some(payload_str) = payload.as_str() else {
        errors.push(format!("{label}.payload 必须为字符串"));
        return None;
    };
    let rendered = render_template_fragment(
        engine,
        payload_str,
        &format!("{label}.payload"),
        preview_ctx,
        errors,
    );
    let mut out = obj.clone();
    if let Some(text) = rendered {
        out.insert("payload".to_string(), json!(text));
    }
    Some(Value::Object(out))
}

fn validate_ws_template(
    engine: &mut TemplateEngine,
    template: &str,
    preview_ctx: &Value,
    ws_msg_ctx: &Value,
    errors: &mut Vec<String>,
) -> Option<String> {
    let parsed = match serde_json::from_str::<Value>(template) {
        Ok(value) => value,
        Err(err) => {
            errors.push(format!("WebSocket 模板必须是合法 JSON：{err}"));
            return None;
        }
    };
    let rules_value = match parsed {
        Value::Object(mut obj) => {
            if obj.get("ws_rules").and_then(Value::as_object).is_some() {
                obj.remove("ws_rules").unwrap_or(Value::Null)
            } else if obj.contains_key("on_connect")
                || obj.contains_key("on_message")
                || obj.contains_key("interval_push")
            {
                Value::Object(obj)
            } else {
                errors.push(
                    "WebSocket 模板必须包含 ws_rules（on_connect/on_message/interval_push）"
                        .to_string(),
                );
                return None;
            }
        }
        _ => {
            errors.push("WebSocket 模板必须是包含 ws_rules 的 JSON 对象".to_string());
            return None;
        }
    };
    let Some(rules) = rules_value.as_object() else {
        errors.push("ws_rules 必须为 JSON 对象".to_string());
        return None;
    };
    let mut rendered_rules = Map::new();
    if let Some(on_connect) = rules.get("on_connect") {
        if on_connect.is_null() {
            rendered_rules.insert("on_connect".to_string(), Value::Null);
        } else if let Some(items) = on_connect.as_array() {
            let mut out = Vec::new();
            for (idx, frame) in items.iter().enumerate() {
                if let Some(rendered) = render_ws_frame(
                    engine,
                    frame,
                    &format!("ws_rules.on_connect[{idx}]"),
                    preview_ctx,
                    errors,
                ) {
                    out.push(rendered);
                }
            }
            rendered_rules.insert("on_connect".to_string(), Value::Array(out));
        } else {
            errors.push("ws_rules.on_connect 必须为数组".to_string());
        }
    }
    if let Some(on_message) = rules.get("on_message") {
        if on_message.is_null() {
            rendered_rules.insert("on_message".to_string(), Value::Null);
        } else if let Some(items) = on_message.as_array() {
            let mut out = Vec::new();
            for (idx, rule) in items.iter().enumerate() {
                let Some(rule_obj) = rule.as_object() else {
                    errors.push(format!("ws_rules.on_message[{idx}] 必须为 JSON 对象"));
                    continue;
                };
                if let Some(delay) = rule_obj.get("reply_delay_ms") {
                    if !delay.as_i64().is_some_and(|value| (0..=30_000).contains(&value)) {
                        errors.push(format!(
                            "ws_rules.on_message[{idx}].reply_delay_ms 必须在 0 到 30000 毫秒之间"
                        ));
                    }
                }
                let mut out_rule = rule_obj.clone();
                if let Some(replies) = rule_obj.get("replies") {
                    if let Some(reply_items) = replies.as_array() {
                        let mut rendered_replies = Vec::new();
                        for (ridx, reply) in reply_items.iter().enumerate() {
                            if let Some(rendered) = render_ws_frame(
                                engine,
                                reply,
                                &format!("ws_rules.on_message[{idx}].replies[{ridx}]"),
                                ws_msg_ctx,
                                errors,
                            ) {
                                rendered_replies.push(rendered);
                            }
                        }
                        out_rule.insert(
                            "replies".to_string(),
                            Value::Array(rendered_replies),
                        );
                    } else if !replies.is_null() {
                        errors.push(format!("ws_rules.on_message[{idx}].replies 必须为数组"));
                    }
                }
                out.push(Value::Object(out_rule));
            }
            rendered_rules.insert("on_message".to_string(), Value::Array(out));
        } else {
            errors.push("ws_rules.on_message 必须为数组".to_string());
        }
    }
    if let Some(interval) = rules.get("interval_push") {
        if interval.is_null() {
            rendered_rules.insert("interval_push".to_string(), Value::Null);
        } else if let Some(interval_obj) = interval.as_object() {
            if let Some(ms) = interval_obj.get("interval_ms") {
                if !ms.as_i64().is_some_and(|value| (10..=30_000).contains(&value)) {
                    errors.push(
                        "ws_rules.interval_push.interval_ms 必须在 10 到 30000 毫秒之间"
                            .to_string(),
                    );
                }
            }
            let mut frame_map = Map::new();
            frame_map.insert(
                "frame_type".to_string(),
                interval_obj
                    .get("frame_type")
                    .cloned()
                    .unwrap_or_else(|| json!("text")),
            );
            if let Some(payload) = interval_obj.get("payload") {
                frame_map.insert("payload".to_string(), payload.clone());
            }
            let mut rendered_interval = interval_obj.clone();
            if let Some(rendered) = render_ws_frame(
                engine,
                &Value::Object(frame_map),
                "ws_rules.interval_push",
                preview_ctx,
                errors,
            ) {
                if let Some(payload) = rendered.get("payload") {
                    rendered_interval.insert("payload".to_string(), payload.clone());
                }
            }
            rendered_rules.insert("interval_push".to_string(), Value::Object(rendered_interval));
        } else {
            errors.push("ws_rules.interval_push 必须为 JSON 对象".to_string());
        }
    }
    if errors.is_empty() {
        Some(
            serde_json::to_string_pretty(&Value::Object(rendered_rules))
                .unwrap_or_else(|_| "{}".to_string()),
        )
    } else {
        None
    }
}

struct TemplateValidationOutcome {
    render_ok: bool,
    errors: Vec<String>,
    sample_output: Option<String>,
}

fn validate_template_with_engine(template: &str, page_state: &Value) -> TemplateValidationOutcome {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return TemplateValidationOutcome {
            render_ok: false,
            errors: vec!["模板内容为空".to_string()],
            sample_output: None,
        };
    }
    let protocol = page_state
        .get("protocol")
        .and_then(Value::as_str)
        .map(|text| text.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let format = page_state
        .get("response_format")
        .and_then(Value::as_str)
        .map(|text| text.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let has_sse_state = page_state.get("sse_events").is_some_and(|value| {
        value.as_array().is_some_and(|items| !items.is_empty())
    });
    let has_ws_state = page_state.get("ws_rules").is_some_and(|value| {
        value.as_object().is_some_and(|obj| !obj.is_empty())
    });
    let preview_ctx = build_ai_preview_context(BTreeMap::new(), Some(protocol.as_str()), false);
    let ws_msg_ctx = build_ai_preview_context(BTreeMap::new(), Some("websocket"), true);
    let mut engine = TemplateEngine::new();
    let mut errors = Vec::new();
    let sample = if protocol == "sse"
        || (protocol.is_empty() && (format == "sse" || has_sse_state))
    {
        validate_sse_template(&mut engine, trimmed, &preview_ctx, &mut errors)
    } else if matches!(protocol.as_str(), "websocket" | "ws")
        || (protocol.is_empty() && (matches!(format.as_str(), "websocket" | "ws") || has_ws_state))
    {
        validate_ws_template(&mut engine, trimmed, &preview_ctx, &ws_msg_ctx, &mut errors)
    } else if format == "text" {
        match engine.render_text(trimmed, &preview_ctx) {
            Ok(rendered) => Some(rendered),
            Err(err) => {
                if !is_ignorable_template_error(&err) {
                    errors.push(format_template_validation_error(&err));
                }
                None
            }
        }
    } else if format == "json" || trimmed.starts_with('{') || trimmed.starts_with('[') {
        match serde_json::from_str::<Value>(trimmed) {
            Ok(parsed) => match engine.render_json(&parsed, &preview_ctx) {
                Ok(rendered) => Some(
                    serde_json::to_string_pretty(&rendered)
                        .unwrap_or_else(|_| rendered.to_string()),
                ),
                Err(err) => {
                    if !is_ignorable_template_error(&err) {
                        errors.push(format_template_validation_error(&err));
                    }
                    None
                }
            },
            Err(err) => {
                errors.push(format!("JSON 语法错误：{err}"));
                None
            }
        }
    } else {
        match engine.render_text(trimmed, &preview_ctx) {
            Ok(rendered) => Some(rendered),
            Err(err) => {
                if !is_ignorable_template_error(&err) {
                    errors.push(format_template_validation_error(&err));
                }
                None
            }
        }
    };
    let render_ok = errors.is_empty();
    TemplateValidationOutcome {
        render_ok,
        errors,
        sample_output: if render_ok {
            sample.map(|text| clip_text_chars(&text, 4_000))
        } else {
            None
        },
    }
}

fn extract_sql_generation_payload(
    value: Option<&Value>,
    raw_text: &str,
) -> (String, String, Vec<Value>) {
    let mut sql = String::new();
    let mut explain = String::new();
    let mut suggestions = Vec::new();
    if let Some(value) = value {
        if let Some(obj) = value.as_object() {
            for key in ["sql", "sql_text", "query", "statement", "after"] {
                if let Some(text) = obj.get(key).and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        sql = text.trim().to_string();
                        break;
                    }
                }
            }
            for key in ["explain", "explanation", "summary", "reason", "description"] {
                if let Some(text) = obj.get(key).and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        explain = text.trim().to_string();
                        break;
                    }
                }
            }
            let suggestions_value = obj
                .get("capture_suggestions")
                .or_else(|| obj.get("capture_rules"))
                .or_else(|| obj.get("recommended_vars"));
            if let Some(Value::Array(items)) = suggestions_value {
                for item in items {
                    let Some(item_obj) = item.as_object() else {
                        continue;
                    };
                    let var = item_obj
                        .get("var")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let path = item_obj
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    if !var.is_empty() && !path.is_empty() {
                        suggestions.push(json!({ "var": var, "path": path }));
                    }
                }
            }
        } else if let Some(text) = value.as_str() {
            if !text.trim().is_empty() {
                sql = text.trim().to_string();
            }
        }
    }
    if sql.trim().is_empty() {
        let fallback = strip_thinking_blocks(raw_text).trim().to_string();
        if !fallback.is_empty() {
            sql = fallback;
        }
    }
    (sql, explain, suggestions)
}

fn split_sql_select_items(list: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut depth = 0_i32;
    let mut in_single = false;
    let mut in_double = false;
    for ch in list.chars() {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                current.push(ch);
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(ch);
            }
            '(' if !in_single && !in_double => {
                depth += 1;
                current.push(ch);
            }
            ')' if !in_single && !in_double => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 && !in_single && !in_double => {
                let trimmed = current.trim();
                if !trimmed.is_empty() {
                    items.push(trimmed.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        items.push(trimmed.to_string());
    }
    items
}

fn find_top_level_from(lower: &str) -> Option<usize> {
    let chars: Vec<(usize, char)> = lower.char_indices().collect();
    let mut depth = 0_i32;
    let mut in_single = false;
    let mut in_double = false;
    for (idx, &(byte_idx, ch)) in chars.iter().enumerate() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '(' if !in_single && !in_double => depth += 1,
            ')' if !in_single && !in_double => depth -= 1,
            'f' if depth == 0
                && !in_single
                && !in_double
                && lower[byte_idx..].starts_with("from") =>
            {
                let before = if idx == 0 {
                    None
                } else {
                    chars.get(idx - 1).map(|(_, c)| *c)
                };
                let after = chars.get(idx + 4).map(|(_, c)| *c);
                let left_ok = before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
                let right_ok = after.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
                if left_ok && right_ok {
                    return Some(byte_idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn sanitize_capture_var(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|ch| matches!(ch, '"' | '`' | '[' | ']'));
    let candidate = trimmed
        .rsplit_once('.')
        .map_or(trimmed, |(_, tail)| tail)
        .trim()
        .trim_matches(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'));
    if candidate.is_empty() {
        return None;
    }
    let mut chars = candidate.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !candidate
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    Some(candidate.to_string())
}

fn extract_select_alias(item: &str) -> Option<String> {
    let lower = item.to_lowercase();
    if let Some(pos) = lower.rfind(" as ") {
        return Some(item[pos + 4..].trim().to_string());
    }
    if item.contains('(') {
        return None;
    }
    let parts: Vec<&str> = item.split_whitespace().collect();
    if parts.len() >= 2 {
        return Some(parts.last().copied().unwrap_or("").to_string());
    }
    Some(item.trim().to_string())
}

fn derive_capture_suggestions(sql: &str) -> Vec<Value> {
    let lower = sql.to_lowercase();
    let Some(select_pos) = lower.find("select") else {
        return Vec::new();
    };
    let Some(after_select) = sql.get(select_pos + 6..) else {
        return Vec::new();
    };
    let Some(lower_after) = lower.get(select_pos + 6..) else {
        return Vec::new();
    };
    let from_idx = find_top_level_from(lower_after).unwrap_or(lower_after.len());
    let list = after_select
        .get(..from_idx.min(after_select.len()))
        .unwrap_or(after_select);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (idx, raw_item) in split_sql_select_items(list).into_iter().enumerate() {
        let mut item = raw_item.trim().to_string();
        if idx == 0 {
            let lower_item = item.to_lowercase();
            if let Some(rest) = lower_item.strip_prefix("distinct") {
                if rest.chars().next().is_some_and(char::is_whitespace) {
                    item = item["distinct".len()..].trim().to_string();
                }
            }
        }
        if item.is_empty() || item == "*" || item.ends_with(".*") {
            continue;
        }
        let Some(alias) = extract_select_alias(&item) else {
            continue;
        };
        let Some(var) = sanitize_capture_var(&alias) else {
            continue;
        };
        if !seen.insert(var.clone()) {
            continue;
        }
        out.push(json!({ "var": var, "path": format!("$.rows[0].{var}") }));
        if out.len() >= 20 {
            break;
        }
    }
    out
}

fn validate_sql_with_access(sql: &str) -> Result<(), String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err("SQL 不能为空".to_string());
    }
    validate_sql_access(trimmed, false)
        .map(|_| ())
        .map_err(|err| format!("[{}] {} / {}", err.code, err.zh, err.en))
}

fn template_generation_system_prompt(locale: &str, intent: &GuideIntent) -> String {
    let mut prompt = String::from(if locale == "zh" {
        "你是 SimMock 响应模板生成器。请根据用户需求、页面状态（当前正文/协议/选区）、手册小节与补充示例生成最终响应模板。"
    } else {
        "You are the SimMock response-template generator. Generate the final response template from the user request, page state (current body/protocol/selection), manual sections, and sample hint."
    });
    prompt.push_str(&format!(
        r#"

必须只输出一个 JSON 对象（不要 Markdown 围栏或额外解释）：
{{"template":"最终模板文本","explain":"生成说明","syntax_notes":["可选语法说明"]}}

规则：
{guide}
- 若 response_format 为 json：template 必须是合法 JSON 文本；若为 text：template 为纯文本。
- 若存在 selection，必须在保留其余内容结构的前提下遵守「本次修改尽量只改选中区域」。
- 若存在 generation_hint，参照其结构但不要原样照抄。
"#,
        guide = guide::assemble_ai_guides(intent)
    ));
    prompt
}

fn sql_generation_system_prompt(locale: &str) -> String {
    let mut prompt = String::from(if locale == "zh" {
        "你是 SimMock 数据银行 SQL 生成器。请根据用户需求、页面状态（当前 SQL/数据源）与补充示例生成只读 SQL。"
    } else {
        "You are the SimMock Data Bank SQL generator. Produce a read-only SQL query from the user request, page state (current SQL/datasource), and sample hint."
    });
    prompt.push_str(&format!(
        r#"

必须只输出一个 JSON 对象（不要 Markdown 围栏或额外解释）：
{{"sql":"SELECT ...","explain":"生成说明","capture_suggestions":[{{"var":"id","path":"$.rows[0].id"}}]}}

{}

规则：
- 只允许只读查询（SELECT / WITH ... SELECT 等），禁止 INSERT/UPDATE/DELETE/DDL/多语句写操作。
- 尽量只使用真实存在的表/列；不确定时使用常见别名并说明。
- capture_suggestions 的 path 使用 $.rows[0].<列名> 形式，变量名必须以字母或下划线开头。
- 若存在 selection，必须在保留其余内容结构的前提下遵守「本次修改尽量只改选中区域」。
- 若存在 generation_hint，参照补充示例结构。
"#,
        guide::data_bank_and_steps_guide().trim()
    ));
    prompt
}

struct TemplateGenerationOutcome {
    after: String,
    explain: String,
    render_ok: bool,
    syntax_notes: Vec<String>,
    sample_output: Option<String>,
    attempts: u32,
    stats: GenerationAttemptStats,
}

async fn generate_template_with_repair(
    state: &AppState,
    cfg: &AiConfigRow,
    locale: &str,
    sections: &PromptContextSections,
    message: &str,
    page_state: &Value,
) -> Result<TemplateGenerationOutcome, ServerError> {
    let mut protocols = guide::detect_protocols_from_text(message);
    protocols.extend(guide::detect_protocols_from_value(page_state));
    let intent = GuideIntent {
        include_template_syntax: true,
        include_orchestration: false,
        include_log_diagnosis: false,
        include_data_bank: guide::detect_data_bank_intent(message, Some(page_state)),
        protocols,
    };
    let system_content = format!(
        "{}\n\n{}",
        template_generation_system_prompt(locale, &intent),
        build_generation_user_prompt(message, sections)
    );
    let mut messages = vec![
        json!({ "role": "system", "content": system_content }),
        json!({ "role": "user", "content": message.trim() }),
    ];
    let mut stats = GenerationAttemptStats::default();
    let mut last_after = String::new();
    let mut last_explain = String::new();
    let mut last_notes = Vec::new();
    let mut last_errors = vec!["模板内容为空".to_string()];
    let mut last_sample = None;
    for attempt in 1..=3_u32 {
        let output = invoke_provider_messages(state, cfg, &messages, None, true).await?;
        stats.record(&output);
        let (parsed, raw_text) = parse_generation_payload(&output);
        let (after, explain, notes) =
            extract_template_generation_payload(parsed.as_ref(), &raw_text);
        let validation = validate_template_with_engine(&after, page_state);
        if validation.render_ok || attempt == 3 {
            let syntax_notes = if validation.render_ok {
                let mut out = notes;
                if out.is_empty() {
                    out.push(if locale == "zh" {
                        "模板已通过 simmock-template 语法校验".to_string()
                    } else {
                        "Template passed simmock-template validation".to_string()
                    });
                }
                out
            } else {
                validation.errors.clone()
            };
            return Ok(TemplateGenerationOutcome {
                after,
                explain,
                render_ok: validation.render_ok,
                syntax_notes,
                sample_output: validation.sample_output,
                attempts: attempt,
                stats,
            });
        }
        let assistant_text = if output.text.trim().is_empty() {
            parsed.map(|value| value.to_string()).unwrap_or_default()
        } else {
            output.text.clone()
        };
        messages.push(json!({ "role": "assistant", "content": assistant_text }));
        messages.push(json!({
            "role": "user",
            "content": format!(
                "上一轮生成的响应模板未通过 simmock-template 语法校验，错误如下：\n{}\n请修复后只输出符合约定的 JSON 对象（template/explain/syntax_notes）。",
                validation.errors.join("\n")
            )
        }));
        last_after = after;
        last_explain = explain;
        last_notes = notes;
        last_errors = validation.errors;
        last_sample = validation.sample_output;
    }
    Ok(TemplateGenerationOutcome {
        after: last_after,
        explain: last_explain,
        render_ok: false,
        syntax_notes: if last_notes.is_empty() {
            last_errors
        } else {
            last_notes
        },
        sample_output: last_sample,
        attempts: stats.attempts,
        stats,
    })
}

struct SqlGenerationOutcome {
    sql: String,
    explain: String,
    capture_suggestions: Vec<Value>,
    run_ok: bool,
    attempts: u32,
    stats: GenerationAttemptStats,
}

async fn generate_sql_with_repair(
    state: &AppState,
    cfg: &AiConfigRow,
    locale: &str,
    sections: &PromptContextSections,
    message: &str,
) -> Result<SqlGenerationOutcome, ServerError> {
    let system_content = format!(
        "{}\n\n{}",
        sql_generation_system_prompt(locale),
        build_generation_user_prompt(message, sections)
    );
    let mut messages = vec![
        json!({ "role": "system", "content": system_content }),
        json!({ "role": "user", "content": message.trim() }),
    ];
    let mut stats = GenerationAttemptStats::default();
    let mut last_sql = String::new();
    let mut last_explain = String::new();
    let mut last_suggestions = Vec::new();
    for attempt in 1..=3_u32 {
        let output = invoke_provider_messages(state, cfg, &messages, None, true).await?;
        stats.record(&output);
        let (parsed, raw_text) = parse_generation_payload(&output);
        let (sql, explain, extracted_suggestions) =
            extract_sql_generation_payload(parsed.as_ref(), &raw_text);
        let validation = validate_sql_with_access(&sql);
        if validation.is_ok() || attempt == 3 {
            let mut capture_suggestions = extracted_suggestions;
            if capture_suggestions.is_empty() {
                capture_suggestions = derive_capture_suggestions(&sql);
            }
            return Ok(SqlGenerationOutcome {
                sql,
                explain,
                capture_suggestions,
                run_ok: validation.is_ok(),
                attempts: attempt,
                stats,
            });
        }
        let assistant_text = if output.text.trim().is_empty() {
            parsed.map(|value| value.to_string()).unwrap_or_default()
        } else {
            output.text.clone()
        };
        messages.push(json!({ "role": "assistant", "content": assistant_text }));
        messages.push(json!({
            "role": "user",
            "content": format!(
                "上一轮生成的 SQL 未通过只读安全校验，错误如下：\n{}\n请修复为只读查询并只输出符合约定的 JSON 对象（sql/explain/capture_suggestions）。",
                validation.err().unwrap_or_default()
            )
        }));
        last_sql = sql;
        last_explain = explain;
        last_suggestions = extracted_suggestions;
    }
    Ok(SqlGenerationOutcome {
        sql: last_sql,
        explain: last_explain,
        capture_suggestions: last_suggestions,
        run_ok: false,
        attempts: stats.attempts,
        stats,
    })
}

fn page_state_text(page_state: &Value, key: &str) -> Option<String> {
    page_state
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn page_state_id_json(page_state: &Value, key: &str) -> Value {
    page_state
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map_or(Value::Null, |text| json!(text))
}

async fn send_assistant_stream_error(
    tx: &crate::ai::stream::SseFrameSender,
    err: &ServerError,
) {
    tx.send_event(
        "error",
        &json!({
            "code": err.code,
            "message": err.message_zh,
            "message_en": err.message_en,
            "status_code": err.status.as_u16()
        }),
    )
    .await;
}

/// `POST /api/ai/assistant/stream` — context-budgeted multimodal streaming SSE chat completion.
pub async fn stream_assistant_chat_box(
    ctx: &RequestContext,
) -> Result<Response<BoxBody>, ServerError> {
    crate::ai::ensure_web_ai_llm_enabled(ctx.state.config.web_ai_assistant_mode)?;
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
    let conversation_project_id = existing_conv
        .as_ref()
        .and_then(|conv| conv.project_id)
        .or(resolved_proj_for_new);
    let locale = resolve_chat_locale(body.locale.as_deref(), &user_text);

    let mut unique_image_ids = Vec::new();
    let mut dedup_ids = HashSet::new();
    for img_id in &body.image_ids {
        if dedup_ids.insert(*img_id) {
            unique_image_ids.push(*img_id);
        }
    }

    let fast_intent = probe::classify_fast_path(&user_text);
    if let probe::FastPathIntent::Navigate {
        route_name,
        label_zh,
        label_en,
    } = fast_intent
    {
        if !unique_image_ids.is_empty() {
            return Err(ServerError::validation_failed(
                "导航指令不支持附带图片",
                "Navigation commands do not support attached images",
            ));
        }
        let content = if locale == "zh" {
            format!("正在前往{}…", label_zh)
        } else {
            format!("Opening {}...", label_en)
        };
        let (conv, _) = ensure_chat_turn(
            &ctx.state.pool,
            existing_conv,
            resolved_proj_for_new,
            user.user_id,
            &user_text,
            &body.context,
            None,
            None,
            &unique_image_ids,
        )
        .await?;
        let meta = json!({
            "citations": [],
            "navigate": { "route": route_name }
        });
        persist_assistant_turn(&ctx.state.pool, conv.id, &content, &meta, None).await?;
        return Ok(spawn_deterministic_text_stream(
            conv.id,
            content,
            Vec::new(),
            json!({ "route": route_name }),
            Vec::new(),
            Value::Null,
        ));
    }

    let target_log_id = log_analyzer::extract_log_id_from_query(&user_text, body.context.as_ref());
    let call_log_query = target_log_id.is_some()
        || matches!(fast_intent, probe::FastPathIntent::CallLogHint)
        || (matches!(fast_intent, probe::FastPathIntent::None)
            && looks_like_call_log_query(&user_text));
    let mut log_report_markdown: Option<String> = None;
    if call_log_query {
        let mut sections_md: Vec<String> = Vec::new();
        if let Some(lid) = target_log_id {
            if let Some(single) = log_analyzer::inspect_single_request_log(
                &ctx.state.pool,
                &principal,
                lid,
                conversation_project_id,
            )
            .await?
            {
                sections_md.push(log_analyzer::render_single_log_diagnosis_markdown(
                    &single,
                    locale == "en",
                ));
            } else {
                sections_md.push(if locale == "en" {
                    format!("Single request log `{lid}` was not found or is not accessible.")
                } else {
                    format!("未找到日志 `{lid}` 或当前账号无权查看该日志。")
                });
            }
        }
        if target_log_id.is_none() {
            let report = log_analyzer::analyze_call_logs(
                &ctx.state.pool,
                &principal,
                &user_text,
                body.context.as_ref(),
            )
            .await?;
            sections_md.push(log_analyzer::render_log_report_markdown(
                &report,
                locale == "en",
            ));
        }
        let markdown = sections_md.join("\n\n---\n\n");
        let resolved_for_log = resolve_ai_config_for_request(
            &ctx.state.pool,
            user.user_id,
            body.selected_config_id,
            existing_conv.as_ref().and_then(|c| c.selected_config_id),
        )
        .await?;
        if resolved_for_log.config.is_none() {
            let (conv, _) = ensure_chat_turn(
                &ctx.state.pool,
                existing_conv,
                resolved_proj_for_new,
                user.user_id,
                &user_text,
                &body.context,
                None,
                None,
                &unique_image_ids,
            )
            .await?;
            let meta = json!({
                "kind": "text",
                "intent_reason": "call_log_diagnosis",
                "citations": [],
                "navigate": null
            });
            persist_assistant_turn(&ctx.state.pool, conv.id, &markdown, &meta, None).await?;
            return Ok(spawn_deterministic_text_stream(
                conv.id,
                markdown,
                Vec::new(),
                Value::Null,
                Vec::new(),
                Value::Null,
            ));
        }
        log_report_markdown = Some(markdown);
    }

    let template_generation = !call_log_query
        && planner::is_template_generation_request(&user_text, body.page_state.as_ref());
    let sql_generation = !call_log_query
        && planner::is_sql_generation_request(&user_text, body.page_state.as_ref());

    if sql_generation {
        let perms = load_user_ai_permissions(&ctx.state.pool, user.user_id).await?;
        if !perms.allow_datasource_query {
            let citations = manual_rag::search_manual_sections(
                "数据银行 SQL 数据源查询 操作权限 授权",
                locale,
                3,
            );
            let citations_json = citation_hits_to_json(&citations);
            let manual_text = if citations.is_empty() {
                String::new()
            } else {
                format!(
                    "\n\n手册指引：\n{}",
                    citations
                        .iter()
                        .map(|hit| format!(
                            "- {}（{}）：{}",
                            hit.title,
                            hit.anchor,
                            clip_text_chars(&hit.excerpt, 240)
                        ))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            };
            let guidance = if locale == "zh" {
                format!(
                    "当前账号尚未开启「数据源查询」操作权限，我无法直接生成或执行数据银行 SQL。\n请到「AI 助手 → 操作权限」开启「数据源查询」后再试；关闭时仍可问答、查看项目接口或按人工步骤操作。{manual_text}"
                )
            } else {
                format!(
                    "The Data source query permission is disabled for this account, so I cannot generate or run Data Bank SQL directly.\nEnable \"Data source query\" under \"AI Assistant → Operation permissions\" and try again; Q&A and manual steps remain available.{manual_text}"
                )
            };
            let (conv, _) = ensure_chat_turn(
                &ctx.state.pool,
                existing_conv,
                resolved_proj_for_new,
                user.user_id,
                &user_text,
                &body.context,
                None,
                None,
                &unique_image_ids,
            )
            .await?;
            let meta = json!({
                "kind": "text",
                "citations": citations_json.clone(),
                "permission_denied": ["datasource_query"],
                "permission_message": guidance.clone()
            });
            persist_assistant_turn(&ctx.state.pool, conv.id, &guidance, &meta, None).await?;
            return Ok(spawn_deterministic_text_stream(
                conv.id,
                guidance.clone(),
                citations_json,
                Value::Null,
                vec![json!("datasource_query")],
                json!(guidance),
            ));
        }
    }

    let resolved = resolve_ai_config_for_request(
        &ctx.state.pool,
        user.user_id,
        body.selected_config_id,
        existing_conv.as_ref().and_then(|c| c.selected_config_id),
    )
    .await?;
    let Some(cfg) = resolved.config else {
        if matches!(fast_intent, probe::FastPathIntent::CapabilityOverview) {
            let citations = manual_rag::search_manual_sections(
                "AI 助手 能力 多协议 手册 日志 工作流 页面写回",
                locale,
                3,
            );
            let citations_json = citation_hits_to_json(&citations);
            let content = capability_overview_bilingual().to_string();
            let (conv, _) = ensure_chat_turn(
                &ctx.state.pool,
                existing_conv,
                resolved_proj_for_new,
                user.user_id,
                &user_text,
                &body.context,
                None,
                None,
                &unique_image_ids,
            )
            .await?;
            let meta = json!({
                "kind": "text",
                "intent_reason": "capability_overview",
                "citations": citations_json.clone(),
                "navigate": null
            });
            persist_assistant_turn(&ctx.state.pool, conv.id, &content, &meta, None).await?;
            return Ok(spawn_deterministic_text_stream(
                conv.id,
                content,
                citations_json,
                Value::Null,
                Vec::new(),
                Value::Null,
            ));
        }
        return Err(ServerError::bad_request(
            "尚未配置或启用可用的 AI 模型，请先配置或联系管理员授权",
            "No enabled AI model configuration is available; configure or request access first",
        ));
    };

    // Validate multimodal image attachments BEFORE creating a new conversation row.
    let img_settings = load_image_runtime_settings(&ctx.state.pool).await?;
    let mut image_data_urls = Vec::new();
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
            new_images_total_bytes =
                new_images_total_bytes.saturating_add(img_row.size_bytes.max(0));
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

    if image_data_urls.len() > img_settings.per_request_max {
        image_data_urls.truncate(img_settings.per_request_max);
    }
    let mut remaining_image_budget = img_settings
        .per_request_max
        .saturating_sub(image_data_urls.len());
    let mut history_images_by_msg: std::collections::HashMap<Uuid, Vec<String>> =
        std::collections::HashMap::new();
    if cfg.supports_vision && img_settings.image_enabled && remaining_image_budget > 0 {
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
            let meta_limit =
                i64::try_from(remaining_image_budget.saturating_mul(2).max(1)).unwrap_or(16);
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
                if accumulated_bytes.saturating_add(hmeta.size_bytes)
                    > MAX_HISTORY_IMAGE_TOTAL_BYTES
                {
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

    let enriched_page_state = if body.page_state.is_some() {
        enrich_page_state(
            &ctx.state.pool,
            &principal,
            body.page_state.as_ref(),
            body.context.as_ref(),
            conversation_project_id,
            body.target_example_id,
        )
        .await
    } else {
        Value::Null
    };
    let citations_hits = manual_rag::search_manual_sections(&user_text, locale, 3);
    let citations_json = citation_hits_to_json(&citations_hits);
    let mut sections = collect_prompt_context_sections(
        &ctx.state,
        &principal,
        conversation_project_id,
        body.context.as_ref(),
        &enriched_page_state,
        body.generation_hint.as_deref(),
        body.target_client_id.as_deref(),
        body.target_example_id,
        &citations_hits,
    )
    .await;
    if let Some(report_markdown) = log_report_markdown.as_deref() {
        sections.log_report = report_markdown.to_string();
    }
    let system_prompt = build_chat_system_prompt(locale, &sections);

    let (conv, _user_msg_id) = ensure_chat_turn(
        &ctx.state.pool,
        existing_conv,
        resolved_proj_for_new,
        user.user_id,
        &user_text,
        &body.context,
        Some(cfg.id),
        body.selected_config_id,
        &unique_image_ids,
    )
    .await?;

    let stream_state = ctx.state.clone();
    let stream_cfg = cfg.clone();
    let stream_history = history_turns;
    let stream_latest = latest_turn;
    let stream_system_prompt = system_prompt;
    let stream_message = user_text;
    let stream_page_state = enriched_page_state;
    let stream_sections = sections;
    let stream_citations = citations_json;
    let conv_id = conv.id;
    let conv_project_id = conv.project_id;
    let user_id = user.user_id;

    Ok(spawn_sse_stream(move |tx| async move {
        if !tx
            .send_event("open", &json!({ "conversation_id": conv_id }))
            .await
        {
            return;
        }

        if template_generation {
            let outcome = match generate_template_with_repair(
                &stream_state,
                &stream_cfg,
                locale,
                &stream_sections,
                &stream_message,
                &stream_page_state,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(err) => {
                    send_assistant_stream_error(&tx, &err).await;
                    return;
                }
            };
            let before = stream_page_state
                .get("current_body")
                .and_then(Value::as_str)
                .or_else(|| stream_page_state.get("template").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let assistant_content = if outcome.explain.trim().is_empty() {
                if locale == "zh" {
                    "已生成响应模板草稿，请查看动作卡并应用到编辑器。".to_string()
                } else {
                    "Response template draft generated; review the action card to apply it to the editor."
                        .to_string()
                }
            } else {
                outcome.explain.clone()
            };
            let action = json!({
                "kind": "diff",
                "capability": "response_template",
                "payload_kind": "response_body",
                "apply_target": "example_editor",
                "page_token": page_state_id_json(&stream_page_state, "page_token"),
                "project_id": page_state_id_json(&stream_page_state, "project_id"),
                "api_id": page_state_id_json(&stream_page_state, "api_id"),
                "example_id": page_state_id_json(&stream_page_state, "example_id"),
                "before": before,
                "after": outcome.after,
                "render_ok": outcome.render_ok,
                "syntax_notes": outcome.syntax_notes,
                "sample_output": outcome.sample_output,
                "explain": outcome.explain,
                "attempts": outcome.attempts
            });
            let meta = json!({
                "kind": "action_card",
                "citations": stream_citations.clone(),
                "ai_config_id": stream_cfg.id,
                "model": stream_cfg.model,
                "usage": {
                    "prompt_tokens": outcome.stats.prompt_tokens,
                    "completion_tokens": outcome.stats.completion_tokens,
                    "total_tokens": outcome.stats.total_tokens,
                    "cost_usd": outcome.stats.cost_usd
                }
            });
            if let Err(err) = persist_assistant_turn(
                &stream_state.pool,
                conv_id,
                &assistant_content,
                &meta,
                Some(stream_cfg.id),
            )
            .await
            {
                send_assistant_stream_error(&tx, &err).await;
                return;
            }
            if let Err(err) = record_ai_usage(
                &stream_state.pool,
                conv_project_id,
                user_id,
                &stream_cfg,
                outcome.stats.prompt_tokens,
                outcome.stats.completion_tokens,
                outcome.stats.total_tokens,
                outcome.stats.cost_usd,
                "assistant_generate_template",
            )
            .await
            {
                send_assistant_stream_error(&tx, &err).await;
                return;
            }
            if !tx
                .send_event("delta", &json!({ "delta": assistant_content }))
                .await
            {
                return;
            }
            tx.send_event(
                "done",
                &json!({
                    "conversation_id": conv_id,
                    "answer": assistant_content,
                    "citations": stream_citations,
                    "navigate": null,
                    "ai_config_id": stream_cfg.id,
                    "model": stream_cfg.model,
                    "error": null,
                    "action": action
                }),
            )
            .await;
            return;
        }

        if sql_generation {
            let outcome = match generate_sql_with_repair(
                &stream_state,
                &stream_cfg,
                locale,
                &stream_sections,
                &stream_message,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(err) => {
                    send_assistant_stream_error(&tx, &err).await;
                    return;
                }
            };
            let before = stream_page_state
                .get("current_sql")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let assistant_content = if outcome.explain.trim().is_empty() {
                if locale == "zh" {
                    "已生成数据银行 SQL 草稿，请查看动作卡并填入表单。".to_string()
                } else {
                    "Data Bank SQL draft generated; review the action card to fill the form."
                        .to_string()
                }
            } else {
                outcome.explain.clone()
            };
            let name_json = page_state_text(&stream_page_state, "name")
                .map_or(Value::Null, |text| json!(text));
            let datasource_name_json = page_state_text(&stream_page_state, "datasource_name")
                .map_or(Value::Null, |text| json!(text));
            let action = json!({
                "kind": "diff",
                "capability": "sql",
                "payload_kind": "sql",
                "apply_target": "bank_op",
                "page_token": page_state_id_json(&stream_page_state, "page_token"),
                "project_id": page_state_id_json(&stream_page_state, "project_id"),
                "operation_id": page_state_id_json(&stream_page_state, "operation_id"),
                "datasource_id": page_state_id_json(&stream_page_state, "datasource_id"),
                "datasource_name": datasource_name_json,
                "name": name_json,
                "before": before,
                "after": outcome.sql,
                "run_ok": outcome.run_ok,
                "capture_suggestions": outcome.capture_suggestions,
                "explain": outcome.explain,
                "attempts": outcome.attempts
            });
            let meta = json!({
                "kind": "action_card",
                "citations": stream_citations.clone(),
                "ai_config_id": stream_cfg.id,
                "model": stream_cfg.model,
                "usage": {
                    "prompt_tokens": outcome.stats.prompt_tokens,
                    "completion_tokens": outcome.stats.completion_tokens,
                    "total_tokens": outcome.stats.total_tokens,
                    "cost_usd": outcome.stats.cost_usd
                }
            });
            if let Err(err) = persist_assistant_turn(
                &stream_state.pool,
                conv_id,
                &assistant_content,
                &meta,
                Some(stream_cfg.id),
            )
            .await
            {
                send_assistant_stream_error(&tx, &err).await;
                return;
            }
            if let Err(err) = record_ai_usage(
                &stream_state.pool,
                conv_project_id,
                user_id,
                &stream_cfg,
                outcome.stats.prompt_tokens,
                outcome.stats.completion_tokens,
                outcome.stats.total_tokens,
                outcome.stats.cost_usd,
                "assistant_generate_sql",
            )
            .await
            {
                send_assistant_stream_error(&tx, &err).await;
                return;
            }
            if !tx
                .send_event("delta", &json!({ "delta": assistant_content }))
                .await
            {
                return;
            }
            tx.send_event(
                "done",
                &json!({
                    "conversation_id": conv_id,
                    "answer": assistant_content,
                    "citations": stream_citations,
                    "navigate": null,
                    "ai_config_id": stream_cfg.id,
                    "model": stream_cfg.model,
                    "error": null,
                    "action": action
                }),
            )
            .await;
            return;
        }

        let (chunk_tx, mut chunk_rx) = mpsc::channel::<ProviderStreamChunk>(64);
        let provider_fut = invoke_provider_stream(
            &stream_state,
            &stream_cfg,
            &stream_system_prompt,
            &stream_history,
            &stream_latest,
            false,
            Some(chunk_tx),
        );
        tokio::pin!(provider_fut);
        let mut channel_closed = false;
        let provider_result = loop {
            tokio::select! {
                maybe_chunk = chunk_rx.recv(), if !channel_closed => {
                    match maybe_chunk {
                        Some(chunk) => {
                            if let Some(delta) = chunk.delta {
                                if !tx.send_event("delta", &json!({ "delta": delta })).await {
                                    return;
                                }
                            }
                        }
                        None => {
                            channel_closed = true;
                        }
                    }
                }
                result = &mut provider_fut => break result,
            }
        };
        while let Ok(chunk) = chunk_rx.try_recv() {
            if let Some(delta) = chunk.delta {
                if !tx.send_event("delta", &json!({ "delta": delta })).await {
                    return;
                }
            }
        }

        let completion = match provider_result {
            Ok(out) => out,
            Err(err) => {
                send_assistant_stream_error(&tx, &err).await;
                return;
            }
        };

        let meta = json!({
            "ai_config_id": stream_cfg.id,
            "model": stream_cfg.model,
            "citations": stream_citations.clone(),
            "budget": completion.budget,
            "usage": {
                "prompt_tokens": completion.prompt_tokens,
                "completion_tokens": completion.completion_tokens,
                "total_tokens": completion.total_tokens,
                "cost_usd": completion.cost_usd
            }
        });
        if let Err(err) = persist_assistant_turn(
            &stream_state.pool,
            conv_id,
            &completion.text,
            &meta,
            Some(stream_cfg.id),
        )
        .await
        {
            send_assistant_stream_error(&tx, &err).await;
            return;
        }
        if let Err(err) = record_ai_usage(
            &stream_state.pool,
            conv_project_id,
            user_id,
            &stream_cfg,
            completion.prompt_tokens,
            completion.completion_tokens,
            completion.total_tokens,
            completion.cost_usd,
            "assistant_chat",
        )
        .await
        {
            send_assistant_stream_error(&tx, &err).await;
            return;
        }

        tx.send_event(
            "done",
            &json!({
                "conversation_id": conv_id,
                "citations": stream_citations,
                "navigate": null,
                "ai_config_id": stream_cfg.id,
                "model": stream_cfg.model,
                "budget": completion.budget,
                "usage": {
                    "prompt_tokens": completion.prompt_tokens,
                    "completion_tokens": completion.completion_tokens,
                    "total_tokens": completion.total_tokens,
                    "cost_usd": completion.cost_usd
                },
                "error": null,
                "action": null
            }),
        )
        .await;
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_template_with_engine_catches_raw_body_and_accepts_preview_safe_fallbacks() {
        let bad_tpl = r#"{"picker":"${req.body.picker}","time":"${datetime.now}"}"#;
        let bad_res = validate_template_with_engine(bad_tpl, &json!({ "response_format": "json" }));
        assert!(!bad_res.render_ok, "raw req.body.picker must fail empty preview validation");
        assert!(
            bad_res.errors.iter().any(|e| e.contains("template.undefined_variable")),
            "expected template.undefined_variable error, got: {:?}",
            bad_res.errors
        );

        let good_tpl = r#"{
            "traceId": "${faker.uuid()}",
            "picker": "${default(request.body, {}).get('picker', '张三')}",
            "pickTime": "${date_format(now(), '%Y-%m-%d %H:%M:%S')}",
            "docNo": "${default(request.query.doc_no, 'LL-20261214')}"
        }"#;
        let good_res = validate_template_with_engine(good_tpl, &json!({ "response_format": "json" }));
        assert!(good_res.render_ok, "preview-safe template should succeed: {:?}", good_res.errors);

        let ws_tpl = r#"{"on_message":[{"match_operator":"contains","match_value":"ping","replies":[{"frame_type":"text","payload":"echo:${default(message.payload, 'pong')}"}]}]}"#;
        let ws_res = validate_template_with_engine(ws_tpl, &json!({ "protocol": "websocket" }));
        assert!(ws_res.render_ok, "ws on_message template should validate cleanly: {:?}", ws_res.errors);
    }
}
