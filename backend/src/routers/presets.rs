use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::json;
use simmock_protocol::{DataSourceSpec, EnvironmentScope};
use sqlx::FromRow;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::bank::{
    db_type_str, encrypt_bank_secret, map_core_error, preset_aad,
    validate_and_normalize_connection_target, validate_db_type, validate_port_opt,
    SERVER_MANAGED_SENTINEL,
};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    deserialize_double_option, is_foreign_key_violation, parse_uuid_param,
    unique_violation_constraint, validate_max_chars, RequestContext,
};

#[derive(Debug, Clone, FromRow)]
struct DatasourcePresetRow {
    id: Uuid,
    name: String,
    db_type: String,
    host: String,
    port: Option<i32>,
    database_name: String,
    username: String,
    secrets_ciphertext: Option<String>,
    is_enabled: bool,
    sort_order: i32,
    remark: String,
    last_test_ok: bool,
    last_test_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// Redacted API representation of a `simmock_datasource_presets` row (never leaks secrets).
#[derive(Debug, Clone, Serialize)]
pub struct DatasourcePresetDto {
    pub id: Uuid,
    pub name: String,
    pub db_type: String,
    pub host: String,
    pub port: Option<i32>,
    pub database_name: String,
    pub username: String,
    pub has_secret: bool,
    pub is_enabled: bool,
    pub sort_order: i32,
    pub remark: String,
    pub last_test_ok: bool,
    pub last_test_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<DatasourcePresetRow> for DatasourcePresetDto {
    fn from(row: DatasourcePresetRow) -> Self {
        let has_secret = row
            .secrets_ciphertext
            .as_deref()
            .is_some_and(|s| !s.is_empty());
        Self {
            id: row.id,
            name: row.name,
            db_type: row.db_type,
            host: row.host,
            port: row.port,
            database_name: row.database_name,
            username: row.username,
            has_secret,
            is_enabled: row.is_enabled,
            sort_order: row.sort_order,
            remark: row.remark,
            last_test_ok: row.last_test_ok,
            last_test_at: row.last_test_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct PresetGrantItem {
    id: Uuid,
    preset_id: Uuid,
    project_id: Uuid,
    project_code: String,
    project_name: String,
    is_enabled: bool,
    granted_by: Option<Uuid>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreatePresetRequest {
    name: String,
    #[serde(default)]
    db_type: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<i32>,
    #[serde(default)]
    database_name: Option<String>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default, alias = "secret")]
    password: Option<String>,
    #[serde(default)]
    is_enabled: Option<bool>,
    #[serde(default)]
    sort_order: Option<i32>,
    #[serde(default)]
    remark: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PatchPresetRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    db_type: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    port: Option<Option<i32>>,
    #[serde(default)]
    database_name: Option<String>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default, alias = "secret", deserialize_with = "deserialize_double_option")]
    password: Option<Option<String>>,
    #[serde(default)]
    clear_secret: Option<bool>,
    #[serde(default)]
    is_enabled: Option<bool>,
    #[serde(default)]
    sort_order: Option<i32>,
    #[serde(default)]
    remark: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GrantPresetRequest {
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    project_ref: Option<String>,
    #[serde(default)]
    is_enabled: Option<bool>,
}

fn validate_preset_name(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "预设数据源名称不能为空",
            "Datasource preset `name` must not be empty",
        ));
    }
    validate_max_chars(trimmed, 120, "预设数据源名称", "Datasource preset `name`")?;
    Ok(trimmed.to_string())
}

fn preset_placeholder_key(name: &str, preset_id: Uuid) -> String {
    let short_hex: String = preset_id.simple().to_string().chars().take(8).collect();
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        format!("preset-{short_hex}")
    } else {
        format!("preset-{trimmed}-{short_hex}")
    }
}

/// `GET /api/datasource-presets` — `super_admin` JWT only.
pub async fn list_presets(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let rows = sqlx::query_as::<_, DatasourcePresetRow>(
        r#"
        SELECT
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark,
            last_test_ok, last_test_at, created_at, updated_at
        FROM simmock_datasource_presets
        ORDER BY sort_order ASC, created_at ASC, id ASC
        "#,
    )
    .fetch_all(&ctx.state.pool)
    .await?;

    let items: Vec<DatasourcePresetDto> = rows.into_iter().map(DatasourcePresetDto::from).collect();
    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/datasource-presets` — `super_admin` JWT only.
pub async fn create_preset(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let body: CreatePresetRequest = ctx.parse_json()?;
    let name = validate_preset_name(&body.name)?;
    let db_type_raw = body.db_type.as_deref().unwrap_or("mysql");
    let db_type = validate_db_type(db_type_raw)?;
    let port = validate_port_opt(body.port, db_type)?;

    let raw_host = body.host.as_deref().unwrap_or("");
    let raw_db = body.database_name.as_deref().unwrap_or("");
    let (host, database_name) =
        validate_and_normalize_connection_target(db_type, raw_host, raw_db)?;

    let username = body.username.unwrap_or_default().trim().to_string();
    validate_max_chars(&username, 120, "用户名 username", "Datasource `username`")?;

    let remark = body.remark.unwrap_or_default().trim().to_string();
    validate_max_chars(&remark, 500, "备注 remark", "Datasource preset `remark`")?;

    let is_enabled = body.is_enabled.unwrap_or(true);
    let sort_order = body.sort_order.unwrap_or(0);

    let preset_id = Uuid::new_v4();
    let secrets_ciphertext = match body.password {
        Some(ref pw) if !pw.is_empty() => Some(encrypt_bank_secret(
            &ctx.state.config.master_key,
            &preset_aad(preset_id),
            pw,
        )?),
        _ => None,
    };

    let mut tx = ctx.state.pool.begin().await?;
    let insert_res = sqlx::query_as::<_, DatasourcePresetRow>(
        r#"
        INSERT INTO simmock_datasource_presets (
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark,
            last_test_ok, last_test_at, created_at, updated_at
        "#,
    )
    .bind(preset_id)
    .bind(&name)
    .bind(db_type_str(db_type))
    .bind(&host)
    .bind(port)
    .bind(&database_name)
    .bind(&username)
    .bind(&secrets_ciphertext)
    .bind(is_enabled)
    .bind(sort_order)
    .bind(&remark)
    .fetch_one(&mut *tx)
    .await;

    let row = match insert_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "系统预设数据源名称已存在",
                    "Datasource preset name already exists",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "datasource_preset.create", "datasource_preset")
            .with_target_id(row.id.to_string())
            .with_detail(json!({
                "name": row.name,
                "db_type": row.db_type,
                "is_enabled": row.is_enabled
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_all_gateway_caches().await;

    let dto = DatasourcePresetDto::from(row);
    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "preset": dto }),
    ))
}

/// `GET /api/datasource-presets/{preset_id}` — `super_admin` JWT only.
pub async fn get_preset(
    ctx: &RequestContext,
    raw_preset_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;
    let preset_id = parse_uuid_param(raw_preset_id, "预设数据源 ID", "preset_id")?;

    let row = sqlx::query_as::<_, DatasourcePresetRow>(
        r#"
        SELECT
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark,
            last_test_ok, last_test_at, created_at, updated_at
        FROM simmock_datasource_presets
        WHERE id = $1
        "#,
    )
    .bind(preset_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| {
        ServerError::not_found("系统预设数据源不存在", "Datasource preset not found")
    })?;

    let dto = DatasourcePresetDto::from(row);
    Ok(json_response(StatusCode::OK, &json!({ "preset": dto })))
}

/// `PATCH /api/datasource-presets/{preset_id}` — `super_admin` JWT only.
pub async fn patch_preset(
    ctx: &RequestContext,
    raw_preset_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;
    let preset_id = parse_uuid_param(raw_preset_id, "预设数据源 ID", "preset_id")?;

    let body: PatchPresetRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    let existing = sqlx::query_as::<_, DatasourcePresetRow>(
        r#"
        SELECT
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark,
            last_test_ok, last_test_at, created_at, updated_at
        FROM simmock_datasource_presets
        WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(preset_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ServerError::not_found("系统预设数据源不存在", "Datasource preset not found")
    })?;

    let name = match body.name {
        Some(ref raw) => validate_preset_name(raw)?,
        None => existing.name.clone(),
    };
    let db_type = match body.db_type {
        Some(ref raw) => validate_db_type(raw)?,
        None => validate_db_type(&existing.db_type)?,
    };
    let raw_port = match body.port {
        Some(p) => p,
        None => existing.port,
    };
    let port = validate_port_opt(raw_port, db_type)?;

    let raw_host = body.host.unwrap_or_else(|| existing.host.clone());
    let raw_db = body
        .database_name
        .unwrap_or_else(|| existing.database_name.clone());
    let (host, database_name) =
        validate_and_normalize_connection_target(db_type, &raw_host, &raw_db)?;

    let username = match body.username {
        Some(u) => {
            let trimmed = u.trim().to_string();
            validate_max_chars(&trimmed, 120, "用户名 username", "Datasource `username`")?;
            trimmed
        }
        None => existing.username.clone(),
    };
    let remark = match body.remark {
        Some(r) => {
            let trimmed = r.trim().to_string();
            validate_max_chars(&trimmed, 500, "备注 remark", "Datasource preset `remark`")?;
            trimmed
        }
        None => existing.remark.clone(),
    };
    let is_enabled = body.is_enabled.unwrap_or(existing.is_enabled);
    let sort_order = body.sort_order.unwrap_or(existing.sort_order);

    let secrets_ciphertext = if body.clear_secret == Some(true) {
        None
    } else {
        match body.password {
            Some(None) => None,
            Some(Some(ref pw)) if pw.is_empty() => None,
            Some(Some(ref pw)) => Some(encrypt_bank_secret(
                &ctx.state.config.master_key,
                &preset_aad(preset_id),
                pw,
            )?),
            None => existing.secrets_ciphertext.clone(),
        }
    };

    let update_res = sqlx::query_as::<_, DatasourcePresetRow>(
        r#"
        UPDATE simmock_datasource_presets
        SET
            name = $1,
            db_type = $2,
            host = $3,
            port = $4,
            database_name = $5,
            username = $6,
            secrets_ciphertext = $7,
            is_enabled = $8,
            sort_order = $9,
            remark = $10,
            updated_at = NOW()
        WHERE id = $11
        RETURNING
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark,
            last_test_ok, last_test_at, created_at, updated_at
        "#,
    )
    .bind(&name)
    .bind(db_type_str(db_type))
    .bind(&host)
    .bind(port)
    .bind(&database_name)
    .bind(&username)
    .bind(&secrets_ciphertext)
    .bind(is_enabled)
    .bind(sort_order)
    .bind(&remark)
    .bind(preset_id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "系统预设数据源名称已存在",
                    "Datasource preset name already exists",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    // Keep project placeholder rows strictly redacted while syncing name, db_type, and enablement.
    sqlx::query(
        r#"
        UPDATE simmock_data_sources ds
        SET
            name = $2,
            db_type = $3,
            host = $4,
            port = NULL,
            database_name = $4,
            username = '',
            secrets_ciphertext = NULL,
            is_enabled = ($5 AND g.is_enabled),
            updated_at = NOW()
        FROM simmock_datasource_preset_grants g
        WHERE ds.preset_id = $1
          AND ds.managed_by_server = TRUE
          AND g.preset_id = ds.preset_id
          AND g.project_id = ds.project_id
        "#,
    )
    .bind(preset_id)
    .bind(&updated.name)
    .bind(&updated.db_type)
    .bind(SERVER_MANAGED_SENTINEL)
    .bind(updated.is_enabled)
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "datasource_preset.update", "datasource_preset")
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "name": updated.name,
                "db_type": updated.db_type,
                "is_enabled": updated.is_enabled
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_all_gateway_caches().await;

    let dto = DatasourcePresetDto::from(updated);
    Ok(json_response(StatusCode::OK, &json!({ "preset": dto })))
}

/// `DELETE /api/datasource-presets/{preset_id}` — `super_admin` JWT only.
pub async fn delete_preset(
    ctx: &RequestContext,
    raw_preset_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;
    let preset_id = parse_uuid_param(raw_preset_id, "预设数据源 ID", "preset_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let existing_name: Option<String> = sqlx::query_scalar(
        "SELECT name FROM simmock_datasource_presets WHERE id = $1 FOR UPDATE",
    )
    .bind(preset_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(preset_name) = existing_name else {
        return Err(ServerError::not_found(
            "系统预设数据源不存在",
            "Datasource preset not found",
        ));
    };

    // `simmock_projects.default_datasource_id` intentionally has no FK; clear references before cascade delete.
    sqlx::query(
        r#"
        UPDATE simmock_projects
        SET default_datasource_id = NULL, updated_at = NOW()
        WHERE default_datasource_id IN (
            SELECT id FROM simmock_data_sources WHERE preset_id = $1
        )
        "#,
    )
    .bind(preset_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM simmock_datasource_presets WHERE id = $1")
        .bind(preset_id)
        .execute(&mut *tx)
        .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "datasource_preset.delete", "datasource_preset")
            .with_target_id(preset_id.to_string())
            .with_detail(json!({
                "deleted_preset_id": preset_id,
                "name": preset_name
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_all_gateway_caches().await;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_preset_id": preset_id
        }),
    ))
}

/// `POST /api/datasource-presets/{preset_id}/test` — `super_admin` JWT only.
pub async fn test_preset(
    ctx: &RequestContext,
    raw_preset_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;
    let preset_id = parse_uuid_param(raw_preset_id, "预设数据源 ID", "preset_id")?;

    let row = sqlx::query_as::<_, DatasourcePresetRow>(
        r#"
        SELECT
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark,
            last_test_ok, last_test_at, created_at, updated_at
        FROM simmock_datasource_presets
        WHERE id = $1
        "#,
    )
    .bind(preset_id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| {
        ServerError::not_found("系统预设数据源不存在", "Datasource preset not found")
    })?;

    let db_type = validate_db_type(&row.db_type)?;
    let (host, database_name) =
        validate_and_normalize_connection_target(db_type, &row.host, &row.database_name)?;
    let port = row
        .port
        .map(u16::try_from)
        .transpose()
        .map_err(|_| ServerError::internal_error())?;
    let has_secret = row
        .secrets_ciphertext
        .as_deref()
        .is_some_and(|s| !s.is_empty());

    let ds_spec = DataSourceSpec {
        key: format!("preset-{preset_id}"),
        name: row.name,
        scope: EnvironmentScope::Server,
        managed_by_server: false,
        db_type,
        host,
        port,
        database_name,
        username: row.username,
        secret_ref: if has_secret {
            Some(format!("server-preset://{preset_id}"))
        } else {
            None
        },
        is_enabled: true,
    };

    let test_res = ctx.state.bank_manager.test_connection(&ds_spec).await;
    let test_ok = test_res.is_ok();

    sqlx::query(
        r#"
        UPDATE simmock_datasource_presets
        SET last_test_ok = $1, last_test_at = NOW(), updated_at = NOW()
        WHERE id = $2
        "#,
    )
    .bind(test_ok)
    .bind(preset_id)
    .execute(&ctx.state.pool)
    .await?;

    match test_res {
        Ok(report) => {
            let payload = serde_json::to_value(&report).map_err(|_| ServerError::internal_error())?;
            Ok(json_response(StatusCode::OK, &payload))
        }
        Err(err) => Err(map_core_error(err, None)),
    }
}

/// `GET /api/datasource-presets/{preset_id}/grants` — `super_admin` JWT only.
pub async fn list_preset_grants(
    ctx: &RequestContext,
    raw_preset_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;
    let preset_id = parse_uuid_param(raw_preset_id, "预设数据源 ID", "preset_id")?;

    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_datasource_presets WHERE id = $1")
            .bind(preset_id)
            .fetch_optional(&ctx.state.pool)
            .await?;
    if exists.is_none() {
        return Err(ServerError::not_found(
            "系统预设数据源不存在",
            "Datasource preset not found",
        ));
    }

    let items = sqlx::query_as::<_, PresetGrantItem>(
        r#"
        SELECT
            g.id,
            g.preset_id,
            g.project_id,
            p.code AS project_code,
            p.name AS project_name,
            g.is_enabled,
            g.granted_by,
            g.created_at
        FROM simmock_datasource_preset_grants g
        JOIN simmock_projects p ON p.id = g.project_id
        WHERE g.preset_id = $1
        ORDER BY g.created_at ASC, p.code ASC
        "#,
    )
    .bind(preset_id)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

#[derive(Debug, FromRow)]
struct ResolvedProjectTx {
    id: Uuid,
    code: String,
}

async fn resolve_project_for_grant(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    project_id: Option<Uuid>,
    project_ref: Option<&str>,
) -> Result<ResolvedProjectTx, ServerError> {
    let ref_trimmed = project_ref.map(str::trim).filter(|s| !s.is_empty());

    match (project_id, ref_trimmed) {
        (Some(pid), Some(pref)) => {
            let by_id = sqlx::query_as::<_, ResolvedProjectTx>(
                "SELECT id, code FROM simmock_projects WHERE id = $1 FOR UPDATE",
            )
            .bind(pid)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;
            let matches_ref = Uuid::parse_str(pref)
                .map(|u| u == by_id.id)
                .unwrap_or_else(|_| pref == by_id.code);
            if !matches_ref {
                return Err(ServerError::validation_failed(
                    "project_id 与 project_ref 指向不同项目",
                    "`project_id` and `project_ref` refer to different projects",
                ));
            }
            Ok(by_id)
        }
        (Some(pid), None) => sqlx::query_as::<_, ResolvedProjectTx>(
            "SELECT id, code FROM simmock_projects WHERE id = $1 FOR UPDATE",
        )
        .bind(pid)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found")),
        (None, Some(pref)) => {
            if let Ok(pid) = Uuid::parse_str(pref) {
                sqlx::query_as::<_, ResolvedProjectTx>(
                    "SELECT id, code FROM simmock_projects WHERE id = $1 FOR UPDATE",
                )
                .bind(pid)
                .fetch_optional(&mut **tx)
                .await?
            } else {
                sqlx::query_as::<_, ResolvedProjectTx>(
                    "SELECT id, code FROM simmock_projects WHERE code = $1 FOR UPDATE",
                )
                .bind(pref)
                .fetch_optional(&mut **tx)
                .await?
            }
            .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))
        }
        (None, None) => Err(ServerError::validation_failed(
            "必须提供 project_id 或 project_ref",
            "Either `project_id` or `project_ref` must be provided",
        )),
    }
}

/// `POST /api/datasource-presets/{preset_id}/grants` — `super_admin` JWT only.
pub async fn grant_preset_to_project(
    ctx: &RequestContext,
    raw_preset_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let admin = principal.require_super_admin()?;
    let preset_id = parse_uuid_param(raw_preset_id, "预设数据源 ID", "preset_id")?;

    let body: GrantPresetRequest = ctx.parse_json()?;
    let grant_enabled = body.is_enabled.unwrap_or(true);

    let mut tx = ctx.state.pool.begin().await?;
    let preset = sqlx::query_as::<_, DatasourcePresetRow>(
        r#"
        SELECT
            id, name, db_type, host, port, database_name, username,
            secrets_ciphertext, is_enabled, sort_order, remark,
            last_test_ok, last_test_at, created_at, updated_at
        FROM simmock_datasource_presets
        WHERE id = $1
        FOR SHARE
        "#,
    )
    .bind(preset_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ServerError::not_found("系统预设数据源不存在", "Datasource preset not found")
    })?;

    let project =
        resolve_project_for_grant(&mut tx, body.project_id, body.project_ref.as_deref()).await?;

    let existing_grant: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_datasource_preset_grants WHERE preset_id = $1 AND project_id = $2 FOR UPDATE",
    )
    .bind(preset_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let grant_id: Uuid = match sqlx::query_scalar(
        r#"
        INSERT INTO simmock_datasource_preset_grants (preset_id, project_id, is_enabled, granted_by)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (preset_id, project_id)
        DO UPDATE SET is_enabled = EXCLUDED.is_enabled, granted_by = EXCLUDED.granted_by
        RETURNING id
        "#,
    )
    .bind(preset_id)
    .bind(project.id)
    .bind(grant_enabled)
    .bind(admin.user_id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(err) if is_foreign_key_violation(&err) => {
            return Err(ServerError::not_found(
                "预设数据源或目标项目不存在",
                "Datasource preset or target project not found",
            ));
        }
        Err(err) => return Err(ServerError::from(err)),
    };

    let effective_enabled = preset.is_enabled && grant_enabled;
    let existing_placeholder: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id
        FROM simmock_data_sources
        WHERE project_id = $1 AND preset_id = $2
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .bind(preset_id)
    .fetch_optional(&mut *tx)
    .await?;

    let datasource_id = if let Some(ds_id) = existing_placeholder {
        sqlx::query(
            r#"
            UPDATE simmock_data_sources
            SET
                name = $2,
                scope = 'server',
                managed_by_server = TRUE,
                db_type = $3,
                host = $4,
                port = NULL,
                database_name = $4,
                username = '',
                secrets_ciphertext = NULL,
                is_enabled = $5,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(ds_id)
        .bind(&preset.name)
        .bind(&preset.db_type)
        .bind(SERVER_MANAGED_SENTINEL)
        .bind(effective_enabled)
        .execute(&mut *tx)
        .await?;
        ds_id
    } else {
        let candidate_key = preset_placeholder_key(&preset.name, preset.id);
        let key_taken: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM simmock_data_sources WHERE project_id = $1 AND key = $2",
        )
        .bind(project.id)
        .bind(&candidate_key)
        .fetch_optional(&mut *tx)
        .await?;
        let mut final_key = if key_taken.is_some() {
            format!("preset-{}", preset.id.simple())
        } else {
            candidate_key
        };

        let short_id: String = preset.id.simple().to_string().chars().take(8).collect();
        let mut inserted_ds_id = None;
        for attempt in 0..4 {
            sqlx::query("SAVEPOINT sp_ds_insert")
                .execute(&mut *tx)
                .await?;
            let insert_res: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
                r#"
                INSERT INTO simmock_data_sources (
                    project_id, key, name, scope, managed_by_server,
                    db_type, host, port, database_name, username,
                    secrets_ciphertext, description, preset_id, is_enabled
                )
                VALUES ($1, $2, $3, 'server', TRUE, $4, $5, NULL, $5, '', NULL, $6, $7, $8)
                RETURNING id
                "#,
            )
            .bind(project.id)
            .bind(&final_key)
            .bind(&preset.name)
            .bind(&preset.db_type)
            .bind(SERVER_MANAGED_SENTINEL)
            .bind(&preset.remark)
            .bind(preset.id)
            .bind(effective_enabled)
            .fetch_one(&mut *tx)
            .await;

            match insert_res {
                Ok(id) => {
                    sqlx::query("RELEASE SAVEPOINT sp_ds_insert")
                        .execute(&mut *tx)
                        .await?;
                    inserted_ds_id = Some(id);
                    break;
                }
                Err(err) => {
                    sqlx::query("ROLLBACK TO SAVEPOINT sp_ds_insert")
                        .execute(&mut *tx)
                        .await?;
                    if unique_violation_constraint(&err).as_deref()
                        == Some("uq_simmock_data_sources_project_key")
                        && attempt < 3
                    {
                        let rand_suffix: String =
                            Uuid::new_v4().simple().to_string().chars().take(4).collect();
                        final_key = format!("preset-{short_id}-{rand_suffix}");
                        continue;
                    }
                    if unique_violation_constraint(&err).is_some() {
                        return Err(ServerError::conflict(
                            "项目内预设数据源占位记录冲突，请重试",
                            "Preset placeholder datasource conflict; please retry",
                        ));
                    }
                    if is_foreign_key_violation(&err) {
                        return Err(ServerError::not_found(
                            "预设数据源或目标项目不存在",
                            "Datasource preset or target project not found",
                        ));
                    }
                    return Err(ServerError::from(err));
                }
            }
        }
        inserted_ds_id.ok_or_else(|| {
            ServerError::conflict(
                "生成唯一数据源 key 失败，请重试",
                "Failed to allocate unique datasource key; please retry",
            )
        })?
    };

    let grant = sqlx::query_as::<_, PresetGrantItem>(
        r#"
        SELECT
            g.id,
            g.preset_id,
            g.project_id,
            p.code AS project_code,
            p.name AS project_name,
            g.is_enabled,
            g.granted_by,
            g.created_at
        FROM simmock_datasource_preset_grants g
        JOIN simmock_projects p ON p.id = g.project_id
        WHERE g.id = $1
        "#,
    )
    .bind(grant_id)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "datasource_preset.grant", "datasource_preset_grant")
            .with_project_id(Some(project.id))
            .with_target_id(grant.id.to_string())
            .with_detail(json!({
                "preset_id": preset_id,
                "project_code": project.code,
                "is_enabled": grant_enabled,
                "datasource_id": datasource_id
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_all_gateway_caches().await;

    let status = if existing_grant.is_some() {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok(json_response(
        status,
        &json!({
            "grant": grant,
            "datasource_id": datasource_id
        }),
    ))
}

/// `DELETE /api/datasource-presets/{preset_id}/grants/{project_ref}` — `super_admin` JWT only.
pub async fn revoke_preset_grant(
    ctx: &RequestContext,
    raw_preset_id: &str,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;
    let preset_id = parse_uuid_param(raw_preset_id, "预设数据源 ID", "preset_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let preset_exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_datasource_presets WHERE id = $1 FOR SHARE",
    )
    .bind(preset_id)
    .fetch_optional(&mut *tx)
    .await?;
    if preset_exists.is_none() {
        return Err(ServerError::not_found(
            "系统预设数据源不存在",
            "Datasource preset not found",
        ));
    }

    let project = resolve_project_for_grant(&mut tx, None, Some(project_ref)).await?;

    let revoked_grant_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        DELETE FROM simmock_datasource_preset_grants
        WHERE preset_id = $1 AND project_id = $2
        RETURNING id
        "#,
    )
    .bind(preset_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(grant_id) = revoked_grant_id else {
        return Err(ServerError::not_found(
            "该项目未获得此系统预设数据源的授权",
            "Preset grant not found for this project",
        ));
    };

    sqlx::query(
        "DELETE FROM simmock_datasource_user_grants WHERE preset_id = $1 AND project_id = $2",
    )
    .bind(preset_id)
    .bind(project.id)
    .execute(&mut *tx)
    .await?;

    // Clear default_datasource_id before removing the placeholder row (projects row is already FOR UPDATE locked).
    sqlx::query(
        r#"
        UPDATE simmock_projects
        SET default_datasource_id = NULL, updated_at = NOW()
        WHERE id = $1
          AND default_datasource_id IN (
              SELECT id
              FROM simmock_data_sources
              WHERE preset_id = $2 AND project_id = $1
          )
        "#,
    )
    .bind(project.id)
    .bind(preset_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        DELETE FROM simmock_data_sources
        WHERE preset_id = $1 AND project_id = $2 AND managed_by_server = TRUE
        "#,
    )
    .bind(preset_id)
    .bind(project.id)
    .execute(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(
            &principal,
            "datasource_preset.revoke",
            "datasource_preset_grant",
        )
        .with_project_id(Some(project.id))
        .with_target_id(grant_id.to_string())
        .with_detail(json!({
            "preset_id": preset_id,
            "project_id": project.id,
            "project_code": project.code
        }))
        .with_request_id(Some(ctx.request_id.clone()))
        .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_all_gateway_caches().await;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "revoked_grant_id": grant_id,
            "preset_id": preset_id,
            "project_id": project.id
        }),
    ))
}
