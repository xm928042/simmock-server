use std::sync::OnceLock;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{deserialize_double_option, validate_max_chars, RequestContext};

const SETTINGS_HKDF_DOMAIN: &str = "system_settings";

#[derive(Debug, FromRow)]
struct SystemSettingRow {
    key: String,
    value_text: Option<String>,
    value_ciphertext: Option<String>,
    is_secret: bool,
    description: String,
    updated_by: Option<Uuid>,
    updated_at: DateTime<Utc>,
}

/// Sanitized API representation of a system setting (never exposes secret plaintext or `smenc:` ciphertext).
#[derive(Debug, Clone, Serialize)]
struct SystemSettingResponse {
    key: String,
    value_text: Option<String>,
    is_secret: bool,
    has_value: bool,
    masked_hint: Option<String>,
    description: String,
    updated_by: Option<Uuid>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct PutSystemSettingRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    value: Option<Option<String>>,
    #[serde(default)]
    is_secret: Option<bool>,
    #[serde(default)]
    description: Option<String>,
}

fn setting_key_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-zA-Z0-9._:-]{1,128}$").ok())
        .as_ref()
}

fn validate_setting_key(key: &str) -> Result<(), ServerError> {
    let re = setting_key_regex().ok_or_else(ServerError::internal_error)?;
    if !re.is_match(key) {
        return Err(ServerError::validation_failed(
            "系统配置键名格式无效（仅支持 1~128 位字母、数字、点、下划线、冒号或连字符）",
            "Invalid system setting key (must match ^[a-zA-Z0-9._:-]{1,128}$)",
        ));
    }
    Ok(())
}

fn setting_aad(key: &str) -> String {
    format!("simmock_system_settings:global:{key}")
}

fn mask_secret_hint(plaintext: &str) -> String {
    let chars: Vec<char> = plaintext.chars().collect();
    if chars.len() >= 8 {
        let head: String = chars[..2].iter().collect();
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("{head}****{tail}")
    } else {
        "****".to_string()
    }
}

fn to_setting_response(master_key: &str, row: SystemSettingRow) -> SystemSettingResponse {
    if row.is_secret {
        let ct_opt = row
            .value_ciphertext
            .as_deref()
            .filter(|s| !s.is_empty());
        let has_value = ct_opt.is_some();
        let masked_hint = ct_opt.map(|ct| {
            let aad = setting_aad(&row.key);
            match crypto::decrypt_with_aad(master_key, SETTINGS_HKDF_DOMAIN, &aad, ct) {
                Ok(pt) => mask_secret_hint(&pt),
                Err(_) => "****".to_string(),
            }
        });
        SystemSettingResponse {
            key: row.key,
            value_text: None,
            is_secret: true,
            has_value,
            masked_hint,
            description: row.description,
            updated_by: row.updated_by,
            updated_at: row.updated_at,
        }
    } else {
        let has_value = row
            .value_text
            .as_deref()
            .is_some_and(|s| !s.is_empty());
        SystemSettingResponse {
            key: row.key,
            value_text: row.value_text,
            is_secret: false,
            has_value,
            masked_hint: None,
            description: row.description,
            updated_by: row.updated_by,
            updated_at: row.updated_at,
        }
    }
}

/// `GET /api/system/settings` — `super_admin` JWT only; secret values are strictly masked.
pub async fn list_settings(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let rows = sqlx::query_as::<_, SystemSettingRow>(
        r#"
        SELECT key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
        FROM simmock_system_settings
        ORDER BY key ASC
        "#,
    )
    .fetch_all(&ctx.state.pool)
    .await?;

    let items: Vec<SystemSettingResponse> = rows
        .into_iter()
        .map(|row| to_setting_response(&ctx.state.config.master_key, row))
        .collect();

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `PUT /api/system/settings/{key}` — `super_admin` JWT only upsert with AAD AES-256-GCM encryption for secrets.
pub async fn put_setting(
    ctx: &RequestContext,
    raw_key: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let admin = principal.require_super_admin()?;

    let key = raw_key.trim();
    validate_setting_key(key)?;

    let body: PutSystemSettingRequest = ctx.parse_json()?;
    if let Some(ref desc) = body.description {
        validate_max_chars(desc, 500, "配置说明", "description")?;
    }

    let mut tx = ctx.state.pool.begin().await?;
    let existing = sqlx::query_as::<_, SystemSettingRow>(
        r#"
        SELECT key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
        FROM simmock_system_settings
        WHERE key = $1
        FOR UPDATE
        "#,
    )
    .bind(key)
    .fetch_optional(&mut *tx)
    .await?;

    let target_is_secret = body
        .is_secret
        .unwrap_or_else(|| existing.as_ref().is_some_and(|e| e.is_secret));
    let target_description = body.description.unwrap_or_else(|| {
        existing
            .as_ref()
            .map(|e| e.description.clone())
            .unwrap_or_default()
    });

    let aad = setting_aad(key);
    let (value_text, value_ciphertext): (Option<String>, Option<String>) = match body.value {
        Some(Some(raw_val)) => {
            if target_is_secret {
                let ct = crypto::encrypt_with_aad(
                    &ctx.state.config.master_key,
                    SETTINGS_HKDF_DOMAIN,
                    &aad,
                    &raw_val,
                )?;
                (None, Some(ct))
            } else {
                (Some(raw_val), None)
            }
        }
        Some(None) => (None, None),
        None => match existing {
            Some(prev) if prev.is_secret == target_is_secret => {
                (prev.value_text, prev.value_ciphertext)
            }
            Some(prev) if !prev.is_secret && target_is_secret => match prev.value_text {
                Some(pt) => {
                    let ct = crypto::encrypt_with_aad(
                        &ctx.state.config.master_key,
                        SETTINGS_HKDF_DOMAIN,
                        &aad,
                        &pt,
                    )?;
                    (None, Some(ct))
                }
                None => (None, None),
            },
            Some(prev) if prev.is_secret && !target_is_secret => match prev.value_ciphertext {
                Some(ct) => {
                    let pt = crypto::decrypt_with_aad(
                        &ctx.state.config.master_key,
                        SETTINGS_HKDF_DOMAIN,
                        &aad,
                        &ct,
                    )?;
                    (Some(pt), None)
                }
                None => (None, None),
            },
            _ => (None, None),
        },
    };

    let saved = sqlx::query_as::<_, SystemSettingRow>(
        r#"
        INSERT INTO simmock_system_settings (
            key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
        )
        VALUES ($1, $2, $3, $4, $5, $6, NOW())
        ON CONFLICT (key) DO UPDATE SET
            value_text = EXCLUDED.value_text,
            value_ciphertext = EXCLUDED.value_ciphertext,
            is_secret = EXCLUDED.is_secret,
            description = EXCLUDED.description,
            updated_by = EXCLUDED.updated_by,
            updated_at = NOW()
        RETURNING key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
        "#,
    )
    .bind(key)
    .bind(&value_text)
    .bind(&value_ciphertext)
    .bind(target_is_secret)
    .bind(&target_description)
    .bind(admin.user_id)
    .fetch_one(&mut *tx)
    .await?;

    let resp_setting = to_setting_response(&ctx.state.config.master_key, saved);

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "settings.upsert", "system_setting")
            .with_target_id(key.to_string())
            .with_detail(json!({
                "key": key,
                "is_secret": resp_setting.is_secret,
                "has_value": resp_setting.has_value
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "setting": resp_setting }),
    ))
}
