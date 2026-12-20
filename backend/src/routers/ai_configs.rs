use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::ai::provider::{
    is_config_accessible_to_user, probe_ai_provider, resolve_ai_config_for_request, AiConfigRow,
    AI_CONFIG_SELECT_COLS,
};
use crate::ai::{
    encrypt_ai_api_key, normalize_api_format, normalize_probe_mode, require_user_principal,
    validate_http_url,
};
use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, AuthPrincipal, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    deserialize_double_option, escape_like_pattern, parse_uuid_param, validate_max_chars,
    RequestContext,
};

#[derive(Debug, Clone, Serialize)]
pub struct AiProviderDto {
    pub id: Uuid,
    pub scope: String,
    pub owner_user_id: Option<Uuid>,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub timeout_s: i32,
    pub max_tokens: Option<i32>,
    pub context_window: Option<i32>,
    pub default_timeout_s: i32,
    pub default_max_tokens: Option<i32>,
    pub default_context_window: Option<i32>,
    pub probe_mode: String,
    pub api_format: String,
    pub proxy_url: Option<String>,
    pub default_proxy_url: Option<String>,
    pub is_enabled: bool,
    pub thinking_meta: Option<Value>,
    pub input_price_per_1m: Option<f64>,
    pub output_price_per_1m: Option<f64>,
    pub remark: String,
    pub is_default: bool,
    pub default_all: bool,
    pub supports_vision: bool,
    pub has_key: bool,
    pub has_hosted_key: bool,
    pub user_grant_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn to_provider_dto(row: AiConfigRow, user_grant_count: i64) -> AiProviderDto {
    let has_key = row
        .api_key_ciphertext
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    AiProviderDto {
        id: row.id,
        scope: row.scope,
        owner_user_id: row.owner_user_id,
        name: row.name,
        base_url: row.base_url,
        model: row.model,
        timeout_s: row.timeout_s,
        max_tokens: row.max_tokens,
        context_window: row.context_window,
        default_timeout_s: row.timeout_s,
        default_max_tokens: row.max_tokens,
        default_context_window: row.context_window,
        probe_mode: row.probe_mode,
        api_format: row.api_format,
        proxy_url: row.proxy_url.clone(),
        default_proxy_url: row.proxy_url,
        is_enabled: row.is_enabled,
        thinking_meta: row.thinking_meta,
        input_price_per_1m: row.input_price_per_1m,
        output_price_per_1m: row.output_price_per_1m,
        remark: row.remark,
        is_default: row.is_default,
        default_all: row.default_all,
        supports_vision: row.supports_vision,
        has_key,
        has_hosted_key: has_key,
        user_grant_count,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

#[derive(Debug, Deserialize)]
struct CreateAiConfigRequest {
    name: String,
    base_url: String,
    model: String,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default, alias = "default_timeout_s")]
    timeout_s: Option<i32>,
    #[serde(default, alias = "default_max_tokens")]
    max_tokens: Option<i32>,
    #[serde(default, alias = "default_context_window")]
    context_window: Option<i32>,
    #[serde(default)]
    probe_mode: Option<String>,
    #[serde(default)]
    api_format: Option<String>,
    #[serde(default, alias = "default_proxy_url")]
    proxy_url: Option<String>,
    #[serde(default)]
    is_enabled: Option<bool>,
    #[serde(default)]
    thinking_meta: Option<Value>,
    #[serde(default)]
    input_price_per_1m: Option<f64>,
    #[serde(default)]
    output_price_per_1m: Option<f64>,
    #[serde(default)]
    remark: Option<String>,
    #[serde(default)]
    is_default: Option<bool>,
    #[serde(default)]
    default_all: Option<bool>,
    #[serde(default)]
    supports_vision: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct UpdateAiConfigRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    api_key: Option<Option<String>>,
    #[serde(default, alias = "default_timeout_s")]
    timeout_s: Option<i32>,
    #[serde(default, alias = "default_max_tokens", deserialize_with = "deserialize_double_option")]
    max_tokens: Option<Option<i32>>,
    #[serde(default, alias = "default_context_window", deserialize_with = "deserialize_double_option")]
    context_window: Option<Option<i32>>,
    #[serde(default)]
    probe_mode: Option<String>,
    #[serde(default)]
    api_format: Option<String>,
    #[serde(default, alias = "default_proxy_url", deserialize_with = "deserialize_double_option")]
    proxy_url: Option<Option<String>>,
    #[serde(default)]
    is_enabled: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    thinking_meta: Option<Option<Value>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    input_price_per_1m: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    output_price_per_1m: Option<Option<f64>>,
    #[serde(default)]
    remark: Option<String>,
    #[serde(default)]
    is_default: Option<bool>,
    #[serde(default)]
    default_all: Option<bool>,
    #[serde(default)]
    supports_vision: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct TestAiConfigRequest {
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UserGrantsBody {
    user_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize)]
struct SetMyDefaultConfigRequest {
    config_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
struct SetGrantedPrefRequest {
    user_enabled: bool,
}

fn require_super_admin_user(
    user: &crate::auth::AuthenticatedUser,
) -> Result<&crate::auth::AuthenticatedUser, ServerError> {
    if !user.is_super_admin {
        return Err(ServerError::forbidden(
            "仅系统超级管理员可执行此 AI 配置操作",
            "Only system super administrators can perform this AI provider operation",
        ));
    }
    Ok(user)
}

fn validate_non_negative_price(
    price: Option<f64>,
    field: &str,
) -> Result<Option<f64>, ServerError> {
    match price {
        None => Ok(None),
        Some(v) => {
            if !v.is_finite() || v < 0.0 || v > 999_999.0 {
                return Err(ServerError::validation_failed(
                    format!("{field} 必须为 0 ~ 999999 的有限数值"),
                    format!("`{field}` must be a finite number between 0 and 999999"),
                ));
            }
            Ok(Some(v))
        }
    }
}

fn validate_positive_opt_int(
    val: Option<i32>,
    field: &str,
    min_v: i32,
    max_v: i32,
) -> Result<Option<i32>, ServerError> {
    match val {
        None => Ok(None),
        Some(v) => {
            if v < min_v || v > max_v {
                return Err(ServerError::validation_failed(
                    format!("{field} 必须在 {min_v} ~ {max_v} 之间"),
                    format!("`{field}` must be between {min_v} and {max_v}"),
                ));
            }
            Ok(Some(v))
        }
    }
}

async fn count_grants_for_config(
    pool: &sqlx::PgPool,
    config_id: Uuid,
) -> Result<i64, ServerError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_config_user_grants WHERE system_config_id = $1",
    )
    .bind(config_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

async fn create_ai_config_common(
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    scope: &str,
    owner_user_id: Option<Uuid>,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let body: CreateAiConfigRequest = ctx.parse_json()?;
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(ServerError::validation_failed(
            "配置名称不能为空",
            "AI config name must not be empty",
        ));
    }
    validate_max_chars(&name, 120, "配置名称", "name")?;

    let model = body.model.trim().to_string();
    if model.is_empty() {
        return Err(ServerError::validation_failed(
            "模型名称不能为空",
            "Model name must not be empty",
        ));
    }
    validate_max_chars(&model, 120, "模型名称", "model")?;

    let base_url = validate_http_url(&body.base_url, "Base URL", "base_url", 500)?;
    if let Some(ref raw) = body.proxy_url {
        if !raw.trim().is_empty() {
            return Err(ServerError::validation_failed(
                "当前出站调度器暂不支持 HTTP 代理隧道，请将 proxy_url 留空或传 null",
                "Outbound HTTP proxy routing is not supported; leave `proxy_url` empty or null",
            ));
        }
    }
    let proxy_url: Option<String> = None;

    let timeout_s = body.timeout_s.unwrap_or(600);
    if !(1..=600).contains(&timeout_s) {
        return Err(ServerError::validation_failed(
            "timeout_s 必须在 1 ~ 600 秒之间",
            "`timeout_s` must be between 1 and 600 seconds",
        ));
    }
    let max_tokens = validate_positive_opt_int(body.max_tokens, "max_tokens", 1, 2_000_000)?;
    let context_window =
        validate_positive_opt_int(body.context_window, "context_window", 256, 10_000_000)?;
    let probe_mode = normalize_probe_mode(body.probe_mode.as_deref())?;
    let api_format = normalize_api_format(body.api_format.as_deref())?;
    let input_price = validate_non_negative_price(body.input_price_per_1m, "input_price_per_1m")?;
    let output_price =
        validate_non_negative_price(body.output_price_per_1m, "output_price_per_1m")?;
    let remark = body.remark.unwrap_or_default().trim().to_string();
    validate_max_chars(&remark, 500, "备注", "remark")?;

    let is_enabled = body.is_enabled.unwrap_or(true);
    let is_default = body.is_default.unwrap_or(false);
    let default_all = if scope == "system" {
        body.default_all.unwrap_or(false)
    } else {
        false
    };
    let supports_vision = body.supports_vision.unwrap_or(false);

    let config_id = Uuid::new_v4();
    let api_key_ciphertext = match body.api_key.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Some(encrypt_ai_api_key(
            &ctx.state.config.master_key,
            config_id,
            scope,
            owner_user_id,
            raw,
        )?),
        _ => None,
    };

    let mut tx = ctx.state.pool.begin().await?;
    if is_default {
        if scope == "system" {
            sqlx::query(
                "UPDATE simmock_ai_configs SET is_default = FALSE, updated_at = NOW() WHERE scope = 'system' AND is_default = TRUE",
            )
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "UPDATE simmock_ai_configs SET is_default = FALSE, updated_at = NOW() WHERE scope = 'personal' AND owner_user_id = $1 AND is_default = TRUE",
            )
            .bind(owner_user_id)
            .execute(&mut *tx)
            .await?;
        }
    }

    let insert_sql = format!(
        r#"
        INSERT INTO simmock_ai_configs (
            id, scope, owner_user_id, name, base_url, api_key_ciphertext, model,
            timeout_s, max_tokens, context_window, probe_mode, api_format, proxy_url,
            is_enabled, thinking_meta, input_price_per_1m, output_price_per_1m,
            remark, is_default, default_all, supports_vision
        )
        VALUES (
            $1, $2, $3, $4, $5, $6, $7,
            $8, $9, $10, $11, $12, $13,
            $14, $15, $16::numeric(12, 6), $17::numeric(12, 6),
            $18, $19, $20, $21
        )
        RETURNING {AI_CONFIG_SELECT_COLS}
        "#
    );

    let inserted = sqlx::query_as::<_, AiConfigRow>(&insert_sql)
        .bind(config_id)
        .bind(scope)
        .bind(owner_user_id)
        .bind(&name)
        .bind(&base_url)
        .bind(&api_key_ciphertext)
        .bind(&model)
        .bind(timeout_s)
        .bind(max_tokens)
        .bind(context_window)
        .bind(&probe_mode)
        .bind(&api_format)
        .bind(&proxy_url)
        .bind(is_enabled)
        .bind(&body.thinking_meta)
        .bind(input_price)
        .bind(output_price)
        .bind(&remark)
        .bind(is_default)
        .bind(default_all)
        .bind(supports_vision)
        .fetch_one(&mut *tx)
        .await?;

    let audit_action = if scope == "system" {
        "ai_provider.create"
    } else {
        "ai_personal_config.create"
    };
    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(principal, audit_action, "ai_config")
            .with_target_id(inserted.id.to_string())
            .with_detail(json!({
                "scope": scope,
                "name": inserted.name,
                "model": inserted.model,
                "api_format": inserted.api_format,
                "is_default": inserted.is_default,
                "default_all": inserted.default_all,
                "supports_vision": inserted.supports_vision
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    let dto = to_provider_dto(inserted, 0);
    Ok(json_response(StatusCode::CREATED, &json!(dto)))
}

async fn update_ai_config_common(
    ctx: &RequestContext,
    principal: &AuthPrincipal,
    config_id: Uuid,
    scope: &str,
    owner_user_id: Option<Uuid>,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let body: UpdateAiConfigRequest = ctx.parse_json()?;
    let mut tx = ctx.state.pool.begin().await?;

    let select_sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1 AND scope = $2 FOR UPDATE"
    );
    let existing = sqlx::query_as::<_, AiConfigRow>(&select_sql)
        .bind(config_id)
        .bind(scope)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ServerError::not_found("AI 配置不存在", "AI config not found"))?;

    if scope == "personal" && existing.owner_user_id != owner_user_id {
        return Err(ServerError::forbidden(
            "无权修改他人的个人 AI 配置",
            "Forbidden to modify another user's personal AI config",
        ));
    }

    let name = match body.name {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "配置名称不能为空",
                    "AI config name must not be empty",
                ));
            }
            validate_max_chars(&trimmed, 120, "配置名称", "name")?;
            trimmed
        }
        None => existing.name,
    };

    let model = match body.model {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "模型名称不能为空",
                    "Model name must not be empty",
                ));
            }
            validate_max_chars(&trimmed, 120, "模型名称", "model")?;
            trimmed
        }
        None => existing.model,
    };

    let base_url = match body.base_url {
        Some(raw) => validate_http_url(&raw, "Base URL", "base_url", 500)?,
        None => existing.base_url,
    };

    let proxy_url = match body.proxy_url {
        None => existing.proxy_url,
        Some(None) => None,
        Some(Some(raw)) if raw.trim().is_empty() => None,
        Some(Some(_)) => {
            return Err(ServerError::validation_failed(
                "当前出站调度器暂不支持 HTTP 代理隧道，请将 proxy_url 留空或传 null",
                "Outbound HTTP proxy routing is not supported; leave `proxy_url` empty or null",
            ));
        }
    };

    let api_key_ciphertext = match body.api_key {
        None => existing.api_key_ciphertext,
        Some(None) => None,
        Some(Some(raw)) if raw.trim().is_empty() => None,
        Some(Some(raw)) => Some(encrypt_ai_api_key(
            &ctx.state.config.master_key,
            existing.id,
            scope,
            existing.owner_user_id,
            raw.trim(),
        )?),
    };

    let timeout_s = match body.timeout_s {
        Some(v) => {
            if !(1..=600).contains(&v) {
                return Err(ServerError::validation_failed(
                    "timeout_s 必须在 1 ~ 600 秒之间",
                    "`timeout_s` must be between 1 and 600 seconds",
                ));
            }
            v
        }
        None => existing.timeout_s,
    };

    let max_tokens = match body.max_tokens {
        None => existing.max_tokens,
        Some(opt) => validate_positive_opt_int(opt, "max_tokens", 1, 2_000_000)?,
    };
    let context_window = match body.context_window {
        None => existing.context_window,
        Some(opt) => validate_positive_opt_int(opt, "context_window", 256, 10_000_000)?,
    };
    let probe_mode = match body.probe_mode {
        Some(ref s) => normalize_probe_mode(Some(s))?,
        None => existing.probe_mode,
    };
    let api_format = match body.api_format {
        Some(ref s) => normalize_api_format(Some(s))?,
        None => existing.api_format,
    };
    let thinking_meta = match body.thinking_meta {
        None => existing.thinking_meta,
        Some(v) => v,
    };
    let input_price = match body.input_price_per_1m {
        None => existing.input_price_per_1m,
        Some(opt) => validate_non_negative_price(opt, "input_price_per_1m")?,
    };
    let output_price = match body.output_price_per_1m {
        None => existing.output_price_per_1m,
        Some(opt) => validate_non_negative_price(opt, "output_price_per_1m")?,
    };
    let remark = match body.remark {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            validate_max_chars(&trimmed, 500, "备注", "remark")?;
            trimmed
        }
        None => existing.remark,
    };

    let is_enabled = body.is_enabled.unwrap_or(existing.is_enabled);
    let is_default = body.is_default.unwrap_or(existing.is_default);
    let default_all = if scope == "system" {
        body.default_all.unwrap_or(existing.default_all)
    } else {
        false
    };
    let supports_vision = body.supports_vision.unwrap_or(existing.supports_vision);

    if is_default && !existing.is_default {
        if scope == "system" {
            sqlx::query(
                "UPDATE simmock_ai_configs SET is_default = FALSE, updated_at = NOW() WHERE scope = 'system' AND id <> $1",
            )
            .bind(config_id)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "UPDATE simmock_ai_configs SET is_default = FALSE, updated_at = NOW() WHERE scope = 'personal' AND owner_user_id = $1 AND id <> $2",
            )
            .bind(owner_user_id)
            .bind(config_id)
            .execute(&mut *tx)
            .await?;
        }
    }

    let update_sql = format!(
        r#"
        UPDATE simmock_ai_configs
        SET name = $2, base_url = $3, api_key_ciphertext = $4, model = $5,
            timeout_s = $6, max_tokens = $7, context_window = $8, probe_mode = $9,
            api_format = $10, proxy_url = $11, is_enabled = $12, thinking_meta = $13,
            input_price_per_1m = $14::numeric(12, 6), output_price_per_1m = $15::numeric(12, 6),
            remark = $16, is_default = $17, default_all = $18, supports_vision = $19,
            updated_at = NOW()
        WHERE id = $1
        RETURNING {AI_CONFIG_SELECT_COLS}
        "#
    );

    let updated = sqlx::query_as::<_, AiConfigRow>(&update_sql)
        .bind(config_id)
        .bind(&name)
        .bind(&base_url)
        .bind(&api_key_ciphertext)
        .bind(&model)
        .bind(timeout_s)
        .bind(max_tokens)
        .bind(context_window)
        .bind(&probe_mode)
        .bind(&api_format)
        .bind(&proxy_url)
        .bind(is_enabled)
        .bind(&thinking_meta)
        .bind(input_price)
        .bind(output_price)
        .bind(&remark)
        .bind(is_default)
        .bind(default_all)
        .bind(supports_vision)
        .fetch_one(&mut *tx)
        .await?;

    let grants_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_config_user_grants WHERE system_config_id = $1",
    )
    .bind(config_id)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(
            principal,
            if scope == "system" {
                "ai_provider.update"
            } else {
                "ai_personal_config.update"
            },
            "ai_config",
        )
        .with_target_id(config_id.to_string())
        .with_detail(json!({
            "name": updated.name,
            "model": updated.model,
            "is_enabled": updated.is_enabled,
            "is_default": updated.is_default,
            "default_all": updated.default_all
        }))
        .with_request_id(Some(ctx.request_id.clone()))
        .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    Ok(json_response(
        StatusCode::OK,
        &json!(to_provider_dto(updated, grants_count)),
    ))
}

/// `GET /api/ai/providers` (`super_admin`)
pub async fn list_system_providers(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE scope = 'system'
         ORDER BY is_default DESC, created_at ASC"
    );
    let rows = sqlx::query_as::<_, AiConfigRow>(&sql)
        .fetch_all(&ctx.state.pool)
        .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let count = count_grants_for_config(&ctx.state.pool, row.id).await?;
        out.push(to_provider_dto(row, count));
    }
    Ok(json_response(StatusCode::OK, &json!(out)))
}

/// `POST /api/ai/providers` (`super_admin`)
pub async fn create_system_provider(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    create_ai_config_common(ctx, &principal, "system", None).await
}

/// `GET /api/ai/providers/{config_id}` (`super_admin`)
pub async fn get_system_provider(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1 AND scope = 'system'"
    );
    let row = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(config_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("系统 AI 供应商不存在", "AI provider not found"))?;
    let count = count_grants_for_config(&ctx.state.pool, config_id).await?;
    Ok(json_response(
        StatusCode::OK,
        &json!(to_provider_dto(row, count)),
    ))
}

/// `PUT`/`PATCH /api/ai/providers/{config_id}` (`super_admin`)
pub async fn update_system_provider(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;
    update_ai_config_common(ctx, &principal, config_id, "system", None).await
}

/// `DELETE /api/ai/providers/{config_id}` (`super_admin`)
pub async fn delete_system_provider(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let row: Option<(bool,)> =
        sqlx::query_as("SELECT is_default FROM simmock_ai_configs WHERE id = $1 AND scope = 'system' FOR UPDATE")
            .bind(config_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((was_default,)) = row else {
        return Err(ServerError::not_found(
            "系统 AI 供应商不存在",
            "AI provider not found",
        ));
    };

    let revoked_users: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_ai_config_user_grants WHERE system_config_id = $1",
    )
    .bind(config_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("UPDATE simmock_users SET default_ai_config_id = NULL, updated_at = NOW() WHERE default_ai_config_id = $1")
        .bind(config_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query("DELETE FROM simmock_ai_configs WHERE id = $1")
        .bind(config_id)
        .execute(&mut *tx)
        .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "ai_provider.delete", "ai_config")
            .with_target_id(config_id.to_string())
            .with_detail(json!({ "was_default": was_default, "revoked_users": revoked_users }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    Ok(json_response(
        StatusCode::OK,
        &json!({
            "deleted": true,
            "revoked_users": revoked_users,
            "was_default": was_default
        }),
    ))
}

/// `PUT /api/ai/providers/{config_id}/default` (`super_admin`)
pub async fn set_default_system_provider(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_configs WHERE id = $1 AND scope = 'system' FOR UPDATE",
    )
    .bind(config_id)
    .fetch_optional(&mut *tx)
    .await?;
    if exists.is_none() {
        return Err(ServerError::not_found(
            "系统 AI 供应商不存在",
            "AI provider not found",
        ));
    }

    sqlx::query("UPDATE simmock_ai_configs SET is_default = FALSE, updated_at = NOW() WHERE scope = 'system'")
        .execute(&mut *tx)
        .await?;

    let sql = format!(
        "UPDATE simmock_ai_configs SET is_default = TRUE, updated_at = NOW() WHERE id = $1 RETURNING {AI_CONFIG_SELECT_COLS}"
    );
    let updated = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(config_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;

    let count = count_grants_for_config(&ctx.state.pool, config_id).await?;
    Ok(json_response(
        StatusCode::OK,
        &json!(to_provider_dto(updated, count)),
    ))
}

/// `POST /api/ai/providers/{config_id}/test` (`super_admin`)
pub async fn test_system_provider(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let body: TestAiConfigRequest = if ctx.body.is_empty() {
        TestAiConfigRequest {
            api_key: None,
            model: None,
        }
    } else {
        ctx.parse_json()?
    };

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1 AND scope = 'system'"
    );
    let cfg = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(config_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("系统 AI 供应商不存在", "AI provider not found"))?;

    let probe = probe_ai_provider(
        &ctx.state,
        &cfg,
        body.api_key.as_deref(),
        body.model.as_deref(),
    )
    .await?;
    Ok(json_response(StatusCode::OK, &json!(probe)))
}

#[derive(Debug, FromRow)]
struct GrantCandidateRow {
    user_id: Uuid,
    username: String,
    display_name: Option<String>,
    grant_id: Option<Uuid>,
    granted_at: Option<DateTime<Utc>>,
    granted_by: Option<Uuid>,
    granted_by_name: Option<String>,
}

/// `GET /api/ai/providers/{config_id}/grant-candidates` (`super_admin`)
pub async fn list_provider_grant_candidates(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_configs WHERE id = $1 AND scope = 'system'",
    )
    .bind(config_id)
    .fetch_optional(&ctx.state.pool)
    .await?;
    if exists.is_none() {
        return Err(ServerError::not_found(
            "系统 AI 供应商不存在",
            "AI provider not found",
        ));
    }

    let (page, page_size, offset) = ctx.pagination()?;
    let q_opt = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let project_filter = match ctx.query_param("project_ref") {
        Some(ref r) if !r.trim().is_empty() => Some(resolve_project(&ctx.state.pool, r).await?.id),
        _ => None,
    };
    let granted_filter: Option<bool> = match ctx.query_param("granted") {
        Some(ref s) if s.eq_ignore_ascii_case("true") => Some(true),
        Some(ref s) if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    };

    let mut count_qb = QueryBuilder::<Postgres>::new(
        "SELECT COUNT(*) FROM simmock_users u
         LEFT JOIN simmock_ai_config_user_grants g
           ON g.user_id = u.id AND g.system_config_id = ",
    );
    count_qb.push_bind(config_id);
    count_qb.push(" WHERE u.is_disabled = FALSE");
    if let Some(ref q) = q_opt {
        let pat = format!("%{}%", escape_like_pattern(q));
        count_qb.push(" AND (u.username ILIKE ");
        count_qb.push_bind(pat.clone());
        count_qb.push(" ESCAPE '\\' OR COALESCE(u.display_name, '') ILIKE ");
        count_qb.push_bind(pat);
        count_qb.push(" ESCAPE '\\')");
    }
    if let Some(pid) = project_filter {
        count_qb.push(
            " AND (EXISTS (SELECT 1 FROM simmock_project_members pm WHERE pm.project_id = ",
        );
        count_qb.push_bind(pid);
        count_qb.push(" AND pm.user_id = u.id) OR EXISTS (SELECT 1 FROM simmock_projects p WHERE p.id = ");
        count_qb.push_bind(pid);
        count_qb.push(" AND p.owner_id = u.id))");
    }
    match granted_filter {
        Some(true) => {
            count_qb.push(" AND g.id IS NOT NULL");
        }
        Some(false) => {
            count_qb.push(" AND g.id IS NULL");
        }
        None => {}
    }

    let total: i64 = count_qb.build_query_scalar().fetch_one(&ctx.state.pool).await?;

    let mut list_qb = QueryBuilder::<Postgres>::new(
        "SELECT u.id AS user_id, u.username, u.display_name,
                g.id AS grant_id, g.created_at AS granted_at, g.granted_by,
                gb.username AS granted_by_name
         FROM simmock_users u
         LEFT JOIN simmock_ai_config_user_grants g
           ON g.user_id = u.id AND g.system_config_id = ",
    );
    list_qb.push_bind(config_id);
    list_qb.push(" LEFT JOIN simmock_users gb ON gb.id = g.granted_by WHERE u.is_disabled = FALSE");
    if let Some(ref q) = q_opt {
        let pat = format!("%{}%", escape_like_pattern(q));
        list_qb.push(" AND (u.username ILIKE ");
        list_qb.push_bind(pat.clone());
        list_qb.push(" ESCAPE '\\' OR COALESCE(u.display_name, '') ILIKE ");
        list_qb.push_bind(pat);
        list_qb.push(" ESCAPE '\\')");
    }
    if let Some(pid) = project_filter {
        list_qb.push(
            " AND (EXISTS (SELECT 1 FROM simmock_project_members pm WHERE pm.project_id = ",
        );
        list_qb.push_bind(pid);
        list_qb.push(" AND pm.user_id = u.id) OR EXISTS (SELECT 1 FROM simmock_projects p WHERE p.id = ");
        list_qb.push_bind(pid);
        list_qb.push(" AND p.owner_id = u.id))");
    }
    match granted_filter {
        Some(true) => {
            list_qb.push(" AND g.id IS NOT NULL");
        }
        Some(false) => {
            list_qb.push(" AND g.id IS NULL");
        }
        None => {}
    }
    list_qb.push(" ORDER BY u.username ASC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let rows = list_qb
        .build_query_as::<GrantCandidateRow>()
        .fetch_all(&ctx.state.pool)
        .await?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let project_names: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT p.name FROM simmock_projects p
             LEFT JOIN simmock_project_members pm ON pm.project_id = p.id AND pm.user_id = $1
             WHERE p.owner_id = $1 OR pm.user_id = $1
             ORDER BY p.name ASC",
        )
        .bind(row.user_id)
        .fetch_all(&ctx.state.pool)
        .await?;
        items.push(json!({
            "user_id": row.user_id,
            "username": row.username,
            "display_name": row.display_name,
            "granted": row.grant_id.is_some(),
            "grant_id": row.grant_id,
            "granted_at": row.granted_at,
            "granted_by": row.granted_by,
            "granted_by_name": row.granted_by_name,
            "project_names": project_names
        }));
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "items": items,
            "total": total,
            "page": page,
            "page_size": page_size
        }),
    ))
}

/// `POST /api/ai/providers/{config_id}/user-grants` (`super_admin`)
pub async fn grant_provider_users(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;
    let body: UserGrantsBody = ctx.parse_json()?;
    if body.user_ids.len() > 200 {
        return Err(ServerError::validation_failed(
            "单次最多授权 200 名用户",
            "At most 200 user_ids can be granted at once",
        ));
    }

    let mut tx = ctx.state.pool.begin().await?;
    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_configs WHERE id = $1 AND scope = 'system' FOR UPDATE",
    )
    .bind(config_id)
    .fetch_optional(&mut *tx)
    .await?;
    if exists.is_none() {
        return Err(ServerError::not_found(
            "系统 AI 供应商不存在",
            "AI provider not found",
        ));
    }

    let mut unique_ids = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for uid in &body.user_ids {
        if seen_ids.insert(*uid) {
            unique_ids.push(*uid);
        }
    }

    let mut granted_items = Vec::new();
    for uid in &unique_ids {
        let valid_user: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT username, display_name FROM simmock_users WHERE id = $1 AND is_disabled = FALSE",
        )
        .bind(uid)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((username, display_name)) = valid_user else {
            return Err(ServerError::not_found(
                format!("用户 `{uid}` 不存在或已禁用"),
                format!("User `{uid}` not found or disabled"),
            ));
        };

        let row: (Uuid, DateTime<Utc>) = sqlx::query_as(
            r#"
            INSERT INTO simmock_ai_config_user_grants (system_config_id, user_id, granted_by)
            VALUES ($1, $2, $3)
            ON CONFLICT (system_config_id, user_id) DO UPDATE
                SET granted_by = EXCLUDED.granted_by
            RETURNING id, created_at
            "#,
        )
        .bind(config_id)
        .bind(uid)
        .bind(user.user_id)
        .fetch_one(&mut *tx)
        .await?;

        granted_items.push(json!({
            "id": row.0,
            "provider_id": config_id,
            "user_id": uid,
            "username": username,
            "display_name": display_name,
            "granted_by": user.user_id,
            "granted_by_name": user.username,
            "granted_at": row.1
        }));
    }

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "ai_provider.grant_users", "ai_config")
            .with_target_id(config_id.to_string())
            .with_detail(json!({ "granted_count": granted_items.len() }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &json!(granted_items)))
}

/// `DELETE /api/ai/providers/{config_id}/user-grants` (`super_admin`)
pub async fn revoke_provider_users(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    require_super_admin_user(user)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;
    let body: UserGrantsBody = ctx.parse_json()?;
    if body.user_ids.is_empty() {
        return Ok(json_response(StatusCode::OK, &json!({ "revoked": 0 })));
    }

    let mut tx = ctx.state.pool.begin().await?;
    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_ai_configs WHERE id = $1 AND scope = 'system' FOR UPDATE",
    )
    .bind(config_id)
    .fetch_optional(&mut *tx)
    .await?;
    if exists.is_none() {
        return Err(ServerError::not_found(
            "系统 AI 供应商不存在",
            "AI provider not found",
        ));
    }

    let res = sqlx::query(
        "DELETE FROM simmock_ai_config_user_grants WHERE system_config_id = $1 AND user_id = ANY($2)",
    )
    .bind(config_id)
    .bind(&body.user_ids)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE simmock_users SET default_ai_config_id = NULL, updated_at = NOW()
         WHERE default_ai_config_id = $1 AND id = ANY($2)",
    )
    .bind(config_id)
    .bind(&body.user_ids)
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "ai_provider.revoke_users", "ai_config")
            .with_target_id(config_id.to_string())
            .with_detail(json!({ "revoked": res.rows_affected() }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    Ok(json_response(
        StatusCode::OK,
        &json!({ "revoked": res.rows_affected() }),
    ))
}

/// `GET /api/users/me/ai-configs`
pub async fn list_my_ai_configs(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE scope = 'personal' AND owner_user_id = $1
         ORDER BY is_default DESC, created_at ASC"
    );
    let rows = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(user.user_id)
        .fetch_all(&ctx.state.pool)
        .await?;
    let out: Vec<AiProviderDto> = rows.into_iter().map(|r| to_provider_dto(r, 0)).collect();
    Ok(json_response(StatusCode::OK, &json!(out)))
}

/// `POST /api/users/me/ai-configs`
pub async fn create_my_ai_config(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    create_ai_config_common(ctx, &principal, "personal", Some(user.user_id)).await
}

/// `GET /api/users/me/ai-configs/{config_id}`
pub async fn get_my_ai_config(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE id = $1 AND scope = 'personal' AND owner_user_id = $2"
    );
    let row = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(config_id)
        .bind(user.user_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("个人 AI 配置不存在", "Personal AI config not found"))?;
    Ok(json_response(
        StatusCode::OK,
        &json!(to_provider_dto(row, 0)),
    ))
}

/// `PUT`/`PATCH /api/users/me/ai-configs/{config_id}`
pub async fn update_my_ai_config(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;
    update_ai_config_common(ctx, &principal, config_id, "personal", Some(user.user_id)).await
}

/// `DELETE /api/users/me/ai-configs/{config_id}`
pub async fn delete_my_ai_config(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let res = sqlx::query(
        "DELETE FROM simmock_ai_configs WHERE id = $1 AND scope = 'personal' AND owner_user_id = $2",
    )
    .bind(config_id)
    .bind(user.user_id)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ServerError::not_found(
            "个人 AI 配置不存在",
            "Personal AI config not found",
        ));
    }
    sqlx::query(
        "UPDATE simmock_users SET default_ai_config_id = NULL, updated_at = NOW() WHERE default_ai_config_id = $1",
    )
    .bind(config_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(json_response(StatusCode::OK, &json!({ "deleted": true })))
}

/// `POST /api/users/me/ai-configs/{config_id}/test`
pub async fn test_my_ai_config(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;

    let body: TestAiConfigRequest = if ctx.body.is_empty() {
        TestAiConfigRequest {
            api_key: None,
            model: None,
        }
    } else {
        ctx.parse_json()?
    };

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE id = $1 AND scope = 'personal' AND owner_user_id = $2"
    );
    let cfg = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(config_id)
        .bind(user.user_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("个人 AI 配置不存在", "Personal AI config not found"))?;

    let probe = probe_ai_provider(
        &ctx.state,
        &cfg,
        body.api_key.as_deref(),
        body.model.as_deref(),
    )
    .await?;
    Ok(json_response(StatusCode::OK, &json!(probe)))
}

/// `PUT /api/users/me/ai-config`
pub async fn set_my_selected_ai_config(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let body: SetMyDefaultConfigRequest = ctx.parse_json()?;

    if let Some(cfg_id) = body.config_id {
        let sql = format!("SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs WHERE id = $1");
        let cfg = sqlx::query_as::<_, AiConfigRow>(&sql)
            .bind(cfg_id)
            .fetch_optional(&ctx.state.pool)
            .await?
            .ok_or_else(|| ServerError::not_found("AI 配置不存在", "AI config not found"))?;
        if !is_config_accessible_to_user(&ctx.state.pool, &cfg, user.user_id).await? {
            return Err(ServerError::forbidden(
                "当前账号无权将该停用或未授权的 AI 配置设为默认",
                "Cannot select disabled or unauthorized AI config as default",
            ));
        }
    }

    sqlx::query(
        "UPDATE simmock_users SET default_ai_config_id = $1, updated_at = NOW() WHERE id = $2",
    )
    .bind(body.config_id)
    .bind(user.user_id)
    .execute(&ctx.state.pool)
    .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "default_ai_config_id": body.config_id }),
    ))
}

/// `GET /api/users/me/granted-ai-configs`
pub async fn list_my_granted_ai_configs(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE scope = 'system' AND is_enabled = TRUE
         ORDER BY is_default DESC, name ASC"
    );
    let rows = sqlx::query_as::<_, AiConfigRow>(&sql)
        .fetch_all(&ctx.state.pool)
        .await?;

    let mut out = Vec::new();
    for row in rows {
        let granted: bool = if row.default_all {
            true
        } else {
            sqlx::query_scalar::<_, Option<Uuid>>(
                "SELECT id FROM simmock_ai_config_user_grants WHERE system_config_id = $1 AND user_id = $2",
            )
            .bind(row.id)
            .bind(user.user_id)
            .fetch_optional(&ctx.state.pool)
            .await?
            .flatten()
            .is_some()
        };
        if !granted {
            continue;
        }
        let user_enabled: bool = sqlx::query_scalar::<_, bool>(
            "SELECT is_enabled FROM simmock_ai_config_user_prefs WHERE system_config_id = $1 AND user_id = $2",
        )
        .bind(row.id)
        .bind(user.user_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .unwrap_or(true);
        let has_key = row
            .api_key_ciphertext
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        out.push(json!({
            "id": row.id,
            "name": row.name,
            "model": row.model,
            "scope": "system",
            "is_enabled": row.is_enabled,
            "user_enabled": user_enabled,
            "has_key": has_key,
            "is_default": row.is_default,
            "supports_vision": row.supports_vision
        }));
    }

    Ok(json_response(StatusCode::OK, &json!(out)))
}

/// `PUT /api/users/me/granted-ai-configs/{config_id}`
pub async fn set_my_granted_ai_config_pref(
    ctx: &RequestContext,
    config_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let config_id = parse_uuid_param(config_id_raw, "配置 ID", "config_id")?;
    let body: SetGrantedPrefRequest = ctx.parse_json()?;

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE id = $1 AND scope = 'system' AND is_enabled = TRUE"
    );
    let cfg = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(config_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| {
            ServerError::not_found(
                "授权的系统 AI 配置不存在或已停用",
                "Granted system AI config not found or disabled",
            )
        })?;

    let has_grant = if cfg.default_all {
        true
    } else {
        sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT id FROM simmock_ai_config_user_grants WHERE system_config_id = $1 AND user_id = $2",
        )
        .bind(config_id)
        .bind(user.user_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .flatten()
        .is_some()
    };
    if !has_grant {
        return Err(ServerError::forbidden(
            "当前账号未被授权该系统 AI 配置",
            "User is not granted access to this system AI config",
        ));
    }

    sqlx::query(
        r#"
        INSERT INTO simmock_ai_config_user_prefs (system_config_id, user_id, is_enabled, updated_at)
        VALUES ($1, $2, $3, NOW())
        ON CONFLICT (system_config_id, user_id) DO UPDATE
            SET is_enabled = EXCLUDED.is_enabled, updated_at = NOW()
        "#,
    )
    .bind(config_id)
    .bind(user.user_id)
    .bind(body.user_enabled)
    .execute(&ctx.state.pool)
    .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "user_enabled": body.user_enabled }),
    ))
}

/// `GET /api/users/me/available-ai-configs`
pub async fn list_my_available_ai_configs(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;

    let effective = resolve_ai_config_for_request(&ctx.state.pool, user.user_id, None, None)
        .await?
        .config
        .map(|c| c.id);

    let sql = format!(
        "SELECT {AI_CONFIG_SELECT_COLS} FROM simmock_ai_configs
         WHERE is_enabled = TRUE
           AND ((scope = 'personal' AND owner_user_id = $1) OR scope = 'system')
         ORDER BY CASE WHEN scope = 'personal' THEN 0 ELSE 1 END ASC, is_default DESC, name ASC"
    );
    let rows = sqlx::query_as::<_, AiConfigRow>(&sql)
        .bind(user.user_id)
        .fetch_all(&ctx.state.pool)
        .await?;

    let mut out = Vec::new();
    for row in rows {
        if !is_config_accessible_to_user(&ctx.state.pool, &row, user.user_id).await? {
            continue;
        }
        out.push(json!({
            "id": row.id,
            "name": row.name,
            "model": row.model,
            "scope": row.scope,
            "supports_vision": row.supports_vision,
            "context_window": row.context_window,
            "is_effective_default": Some(row.id) == effective
        }));
    }

    Ok(json_response(StatusCode::OK, &json!(out)))
}

#[derive(Debug, FromRow, Serialize)]
struct AiUsageItem {
    id: Uuid,
    project_id: Option<Uuid>,
    user_id: Option<Uuid>,
    ai_config_id: Option<Uuid>,
    model: String,
    prompt_tokens: i32,
    completion_tokens: i32,
    total_tokens: i32,
    cost_usd: Option<f64>,
    purpose: Option<String>,
    created_at: DateTime<Utc>,
}

/// `GET /api/ai/usage`
pub async fn list_ai_usage(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = require_user_principal(&principal)?;
    let (_, page_size, offset) = ctx.pagination()?;

    let (project_id, can_view_all_project_usage) = match ctx.query_param("project_ref") {
        Some(ref r) if !r.trim().is_empty() => {
            let proj = resolve_project(&ctx.state.pool, r).await?;
            let access =
                authorize_project_access(&ctx.state.pool, &principal, &proj, ProjectRole::Viewer)
                    .await?;
            let allow_all = access.via_super_admin
                || (!access.via_public_read
                    && access.effective_role.has_at_least(ProjectRole::Admin));
            (Some(proj.id), allow_all)
        }
        _ => (None, false),
    };

    let scope_all = ctx
        .query_param("all")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        && user.is_super_admin;

    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, project_id, user_id, ai_config_id, model,
                prompt_tokens, completion_tokens, total_tokens,
                cost_usd::double precision AS cost_usd,
                purpose, created_at
         FROM simmock_ai_usage WHERE 1=1",
    );
    if let Some(pid) = project_id {
        qb.push(" AND project_id = ");
        qb.push_bind(pid);
        if !can_view_all_project_usage {
            qb.push(" AND user_id = ");
            qb.push_bind(user.user_id);
        }
    } else if !scope_all {
        qb.push(" AND user_id = ");
        qb.push_bind(user.user_id);
    }
    qb.push(" ORDER BY created_at DESC LIMIT ");
    qb.push_bind(page_size);
    qb.push(" OFFSET ");
    qb.push_bind(offset);

    let items = qb
        .build_query_as::<AiUsageItem>()
        .fetch_all(&ctx.state.pool)
        .await?;

    let mut sum_qb = QueryBuilder::<Postgres>::new(
        "SELECT COALESCE(SUM(prompt_tokens), 0)::bigint,
                COALESCE(SUM(completion_tokens), 0)::bigint,
                COALESCE(SUM(total_tokens), 0)::bigint,
                COALESCE(SUM(cost_usd), 0)::double precision
         FROM simmock_ai_usage WHERE 1=1",
    );
    if let Some(pid) = project_id {
        sum_qb.push(" AND project_id = ");
        sum_qb.push_bind(pid);
        if !can_view_all_project_usage {
            sum_qb.push(" AND user_id = ");
            sum_qb.push_bind(user.user_id);
        }
    } else if !scope_all {
        sum_qb.push(" AND user_id = ");
        sum_qb.push_bind(user.user_id);
    }

    let totals: (i64, i64, i64, f64) = sum_qb
        .build_query_as()
        .fetch_one(&ctx.state.pool)
        .await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "items": items,
            "summary": {
                "prompt_tokens": totals.0,
                "completion_tokens": totals.1,
                "total_tokens": totals.2,
                "total_cost_usd": totals.3
            }
        }),
    ))
}
