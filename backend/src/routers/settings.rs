use std::collections::HashMap;
use std::sync::OnceLock;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::config::ServerConfig;
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{deserialize_double_option, validate_max_chars, RequestContext};
use crate::settings_registry::{
    find_setting_def, is_internal_secret_setting, parse_bool_str,
    validate_and_normalize_registered_value, SettingDef, SettingKind, SETTING_DEFS,
    S3_ACCESS_KEY_SETTING, S3_SECRET_KEY_SETTING,
};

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

/// Sanitized API representation of a system setting (supports registered metadata + custom KV).
#[derive(Debug, Clone, Serialize)]
struct SystemSettingResponse {
    key: String,
    #[serde(rename = "type")]
    setting_type: &'static str,
    label: String,
    label_en: String,
    description: String,
    description_en: String,
    group: String,
    group_en: String,
    placeholder: String,
    placeholder_en: String,
    min: Option<i64>,
    max: Option<i64>,
    value: String,
    value_text: Option<String>,
    effective: Value,
    source: &'static str,
    is_secret: bool,
    has_value: bool,
    masked_hint: Option<String>,
    updated_by: Option<Uuid>,
    updated_at: Option<DateTime<Utc>>,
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

#[derive(Debug, Deserialize)]
struct PutStorageCredentialsRequest {
    #[serde(default)]
    access_key: String,
    #[serde(default)]
    secret_key: String,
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

fn setting_type_str(kind: SettingKind) -> &'static str {
    match kind {
        SettingKind::Bool => "bool",
        SettingKind::Int => "int",
        SettingKind::Str => "str",
        SettingKind::Backend => "backend",
    }
}

fn compute_effective_value(kind: SettingKind, raw: &str) -> Value {
    match kind {
        SettingKind::Bool => Value::Bool(parse_bool_str(raw).unwrap_or(false)),
        SettingKind::Int => raw
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(raw.to_string())),
        SettingKind::Str | SettingKind::Backend => Value::String(raw.to_string()),
    }
}

fn build_registered_response(
    def: &SettingDef,
    row_opt: Option<&SystemSettingRow>,
    config: &ServerConfig,
) -> SystemSettingResponse {
    let env_locked = def.key == "jwt_expires_min" && config.jwt_ttl_from_env;

    let (source, raw_val, updated_by, updated_at) = if env_locked {
        let mins = (config.jwt_ttl_secs / 60).max(1).to_string();
        (
            "env",
            mins,
            row_opt.and_then(|r| r.updated_by),
            row_opt.map(|r| r.updated_at),
        )
    } else if let Some(row) = row_opt {
        let db_val = row
            .value_text
            .clone()
            .unwrap_or_else(|| def.default.to_string());
        ("db", db_val, row.updated_by, Some(row.updated_at))
    } else {
        ("default", def.default.to_string(), None, None)
    };

    let effective = compute_effective_value(def.kind, &raw_val);
    let has_value = !raw_val.is_empty();

    SystemSettingResponse {
        key: def.key.to_string(),
        setting_type: setting_type_str(def.kind),
        label: def.label.to_string(),
        label_en: def.label_en.to_string(),
        description: def.description.to_string(),
        description_en: def.description_en.to_string(),
        group: def.group.to_string(),
        group_en: def.group_en.to_string(),
        placeholder: def.placeholder.to_string(),
        placeholder_en: def.placeholder_en.to_string(),
        min: def.min,
        max: def.max,
        value: raw_val.clone(),
        value_text: Some(raw_val),
        effective,
        source,
        is_secret: false,
        has_value,
        masked_hint: None,
        updated_by,
        updated_at,
    }
}

fn to_custom_setting_response(master_key: &str, row: SystemSettingRow) -> SystemSettingResponse {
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
        let eff = masked_hint.clone().unwrap_or_default();
        SystemSettingResponse {
            key: row.key.clone(),
            setting_type: "str",
            label: row.key,
            label_en: String::new(),
            description: row.description.clone(),
            description_en: row.description,
            group: "general".to_string(),
            group_en: "General".to_string(),
            placeholder: String::new(),
            placeholder_en: String::new(),
            min: None,
            max: None,
            value: String::new(),
            value_text: None,
            effective: Value::String(eff),
            source: "db",
            is_secret: true,
            has_value,
            masked_hint,
            updated_by: row.updated_by,
            updated_at: Some(row.updated_at),
        }
    } else {
        let val = row.value_text.clone().unwrap_or_default();
        let has_value = !val.is_empty();
        SystemSettingResponse {
            key: row.key.clone(),
            setting_type: "str",
            label: row.key,
            label_en: String::new(),
            description: row.description.clone(),
            description_en: row.description,
            group: "general".to_string(),
            group_en: "General".to_string(),
            placeholder: String::new(),
            placeholder_en: String::new(),
            min: None,
            max: None,
            value: val.clone(),
            value_text: row.value_text,
            effective: Value::String(val),
            source: "db",
            is_secret: false,
            has_value,
            masked_hint: None,
            updated_by: row.updated_by,
            updated_at: Some(row.updated_at),
        }
    }
}

/// `GET /api/system/settings` — `super_admin` JWT only; returns 30 registered settings + custom non-internal KV rows.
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

    let mut by_key: HashMap<String, SystemSettingRow> = HashMap::with_capacity(rows.len());
    for row in rows {
        by_key.insert(row.key.clone(), row);
    }

    let mut registered_items = Vec::with_capacity(SETTING_DEFS.len());
    for def in SETTING_DEFS {
        let row_opt = by_key.remove(def.key);
        registered_items.push(build_registered_response(
            def,
            row_opt.as_ref(),
            &ctx.state.config,
        ));
    }

    let mut custom_rows: Vec<SystemSettingRow> = by_key
        .into_values()
        .filter(|r| !is_internal_secret_setting(&r.key))
        .collect();
    custom_rows.sort_by(|a, b| a.key.cmp(&b.key));

    let mut all_items = registered_items.clone();
    for row in custom_rows {
        all_items.push(to_custom_setting_response(&ctx.state.config.master_key, row));
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "settings": registered_items,
            "items": all_items,
        }),
    ))
}

/// `PUT /api/system/settings/{key}` — `super_admin` JWT only upsert; validates registered settings and hot-reloads runtime state.
pub async fn put_setting(
    ctx: &RequestContext,
    raw_key: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let admin = principal.require_super_admin()?;

    let key = raw_key.trim();
    validate_setting_key(key)?;

    if is_internal_secret_setting(key) {
        return Err(ServerError::validation_failed(
            "S3 凭据请通过 `/api/admin/storage-credentials` 接口成对管理",
            "Manage S3 credentials via `/api/admin/storage-credentials`",
        ));
    }

    let body: PutSystemSettingRequest = ctx.parse_json()?;
    if let Some(ref desc) = body.description {
        validate_max_chars(desc, 500, "配置说明", "description")?;
    }

    if let Some(def) = find_setting_def(key) {
        if body.is_secret == Some(true) {
            return Err(ServerError::validation_failed(
                format!("系统设置 `{key}` 不允许标记为秘密字段"),
                format!("Registered setting `{key}` cannot be marked as secret"),
            ));
        }
        if def.key == "jwt_expires_min" && ctx.state.config.jwt_ttl_from_env {
            return Err(ServerError::validation_failed(
                "环境变量 `SIMMOCK_JWT_TTL_SECS` 已强制锁定登录有效期，无法通过界面修改",
                "Session lifetime is locked by `SIMMOCK_JWT_TTL_SECS` environment variable",
            ));
        }

        let mut tx = ctx.state.pool.begin().await?;
        let resp_setting = match body.value {
            Some(Some(raw_val)) => {
                let normalized = validate_and_normalize_registered_value(def, &raw_val)?;
                let target_desc = body
                    .description
                    .unwrap_or_else(|| def.description.chars().take(500).collect());
                let saved = sqlx::query_as::<_, SystemSettingRow>(
                    r#"
                    INSERT INTO simmock_system_settings (
                        key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
                    )
                    VALUES ($1, $2, NULL, FALSE, $3, $4, NOW())
                    ON CONFLICT (key) DO UPDATE SET
                        value_text = EXCLUDED.value_text,
                        value_ciphertext = NULL,
                        is_secret = FALSE,
                        description = EXCLUDED.description,
                        updated_by = EXCLUDED.updated_by,
                        updated_at = NOW()
                    RETURNING key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
                    "#,
                )
                .bind(key)
                .bind(&normalized)
                .bind(&target_desc)
                .bind(admin.user_id)
                .fetch_one(&mut *tx)
                .await?;
                build_registered_response(def, Some(&saved), &ctx.state.config)
            }
            Some(None) => {
                sqlx::query("DELETE FROM simmock_system_settings WHERE key = $1")
                    .bind(key)
                    .execute(&mut *tx)
                    .await?;
                build_registered_response(def, None, &ctx.state.config)
            }
            None => {
                let existing = sqlx::query_as::<_, SystemSettingRow>(
                    r#"
                    SELECT key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
                    FROM simmock_system_settings
                    WHERE key = $1
                    "#,
                )
                .bind(key)
                .fetch_optional(&mut *tx)
                .await?;
                build_registered_response(def, existing.as_ref(), &ctx.state.config)
            }
        };

        record_audit_log(
            &mut *tx,
            AuditLogEntry::from_principal(&principal, "settings.upsert", "system_setting")
                .with_target_id(key.to_string())
                .with_detail(json!({
                    "key": key,
                    "is_secret": false,
                    "has_value": resp_setting.has_value,
                    "source": resp_setting.source,
                }))
                .with_request_id(Some(ctx.request_id.clone()))
                .with_client_ip(ctx.client_ip.clone()),
        )
        .await?;

        tx.commit().await?;
        ctx.state.reload_settings().await?;

        return Ok(json_response(
            StatusCode::OK,
            &json!({ "setting": resp_setting }),
        ));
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
            Some(prev) if prev.is_secret && !target_is_secret => {
                return Err(ServerError::validation_failed(
                    "受保护密钥配置不可直接降级为明文；请同时传入新值或清空重建",
                    "Cannot downgrade a secret setting to plaintext without supplying a replacement value",
                ));
            }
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

    let resp_setting = to_custom_setting_response(&ctx.state.config.master_key, saved);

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
    ctx.state.reload_settings().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "setting": resp_setting }),
    ))
}

/// `GET /api/admin/storage-credentials` — `super_admin` JWT only; returns `{ has_credentials }` without leaking keys.
pub async fn get_storage_credentials(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT key, value_ciphertext FROM simmock_system_settings WHERE key IN ($1, $2) AND is_secret = TRUE",
    )
    .bind(S3_ACCESS_KEY_SETTING)
    .bind(S3_SECRET_KEY_SETTING)
    .fetch_all(&ctx.state.pool)
    .await?;

    let has_access = rows
        .iter()
        .any(|(k, ct)| k == S3_ACCESS_KEY_SETTING && ct.as_deref().is_some_and(|s| !s.is_empty()));
    let has_secret = rows
        .iter()
        .any(|(k, ct)| k == S3_SECRET_KEY_SETTING && ct.as_deref().is_some_and(|s| !s.is_empty()));

    Ok(json_response(
        StatusCode::OK,
        &json!({ "has_credentials": has_access && has_secret }),
    ))
}

/// `PUT /api/admin/storage-credentials` — `super_admin` JWT only; pair-validates and encrypts/clears S3 AK/SK.
pub async fn put_storage_credentials(
    ctx: &RequestContext,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let admin = principal.require_super_admin()?;

    let body: PutStorageCredentialsRequest = ctx.parse_json()?;
    let access_key = body.access_key.trim();
    let secret_key = body.secret_key.trim();

    if access_key.is_empty() != secret_key.is_empty() {
        return Err(ServerError::validation_failed(
            "Access Key 和 Secret Key 必须同时填写，或同时留空以清除凭据",
            "Access Key and Secret Key must both be provided, or both left empty to clear",
        ));
    }

    let mut tx = ctx.state.pool.begin().await?;
    let has_credentials = if access_key.is_empty() {
        sqlx::query("DELETE FROM simmock_system_settings WHERE key IN ($1, $2)")
            .bind(S3_ACCESS_KEY_SETTING)
            .bind(S3_SECRET_KEY_SETTING)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        for (key, plaintext, desc) in [
            (
                S3_ACCESS_KEY_SETTING,
                access_key,
                "Object storage S3 access key",
            ),
            (
                S3_SECRET_KEY_SETTING,
                secret_key,
                "Object storage S3 secret key",
            ),
        ] {
            let aad = setting_aad(key);
            let ct = crypto::encrypt_with_aad(
                &ctx.state.config.master_key,
                SETTINGS_HKDF_DOMAIN,
                &aad,
                plaintext,
            )?;
            sqlx::query(
                r#"
                INSERT INTO simmock_system_settings (
                    key, value_text, value_ciphertext, is_secret, description, updated_by, updated_at
                )
                VALUES ($1, NULL, $2, TRUE, $3, $4, NOW())
                ON CONFLICT (key) DO UPDATE SET
                    value_text = NULL,
                    value_ciphertext = EXCLUDED.value_ciphertext,
                    is_secret = TRUE,
                    description = EXCLUDED.description,
                    updated_by = EXCLUDED.updated_by,
                    updated_at = NOW()
                "#,
            )
            .bind(key)
            .bind(&ct)
            .bind(desc)
            .bind(admin.user_id)
            .execute(&mut *tx)
            .await?;
        }
        true
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(
            &principal,
            "settings.storage_credentials_update",
            "system_setting",
        )
        .with_target_id("storage.s3.credentials".to_string())
        .with_detail(json!({ "has_credentials": has_credentials }))
        .with_request_id(Some(ctx.request_id.clone()))
        .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "has_credentials": has_credentials }),
    ))
}
