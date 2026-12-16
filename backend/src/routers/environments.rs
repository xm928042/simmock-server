use std::collections::{BTreeMap, BTreeSet};

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simmock_protocol::{
    environment_canonical_sha256, EnvVariableSpec, EnvironmentScope, EnvironmentSpec,
};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::bank::validate_env_scope;
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    is_foreign_key_violation, parse_uuid_param, unique_violation_constraint, validate_max_chars,
    RequestContext,
};

/// HKDF domain used for encrypting environment secret variable maps.
pub const ENV_HKDF_DOMAIN: &str = "environment";

/// Builds the AES-256-GCM AAD context for a `simmock_environments` row.
#[must_use]
pub fn env_aad(project_id: Uuid, env_id: Uuid) -> String {
    format!("simmock:environment:{project_id}:{env_id}")
}

#[derive(Debug, Clone, FromRow)]
pub(crate) struct EnvironmentRow {
    pub(crate) id: Uuid,
    pub(crate) project_id: Uuid,
    pub(crate) slug: String,
    pub(crate) name: String,
    pub(crate) scope: String,
    pub(crate) is_default: bool,
    pub(crate) variables_json: Value,
    pub(crate) secrets_ciphertext: Option<String>,
    pub(crate) canonical_hash: String,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) updated_at: DateTime<Utc>,
}

/// Sanitized environment DTO returned by HTTP endpoints (never exposes secret values or ciphertext).
#[derive(Debug, Clone, Serialize)]
pub struct EnvironmentDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub slug: String,
    pub name: String,
    pub scope: String,
    pub is_default: bool,
    pub variables: Vec<EnvVariableSpec>,
    pub secret_keys: Vec<String>,
    pub has_secret: bool,
    pub canonical_hash: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateEnvironmentRequest {
    slug: String,
    name: String,
    scope: String,
    #[serde(default)]
    is_default: Option<bool>,
    #[serde(default)]
    variables: Option<Vec<EnvVariableSpec>>,
    #[serde(default)]
    secret_values: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Deserialize)]
struct PatchEnvironmentRequest {
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    is_default: Option<bool>,
    #[serde(default)]
    variables: Option<Vec<EnvVariableSpec>>,
    #[serde(default)]
    secret_values: Option<BTreeMap<String, String>>,
    #[serde(default)]
    clear_secret_keys: Option<Vec<String>>,
}

/// Validates and trims an environment `slug` (`[a-zA-Z0-9._-]{1,64}`).
pub fn validate_env_slug(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "环境标识 slug 不能为空",
            "Environment `slug` must not be empty",
        ));
    }
    validate_max_chars(trimmed, 64, "环境标识 slug", "Environment `slug`")?;
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(ServerError::validation_failed(
            "环境标识 slug 仅允许字母、数字、点、下划线或连字符",
            "Environment `slug` must match [a-zA-Z0-9._-]{1,64}",
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates and trims an environment `name` (`1..=120` chars).
pub fn validate_env_name(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "环境名称不能为空",
            "Environment `name` must not be empty",
        ));
    }
    if trimmed.contains('\0') {
        return Err(ServerError::validation_failed(
            "环境名称包含非法空字符",
            "Environment `name` contains null byte",
        ));
    }
    validate_max_chars(trimmed, 120, "环境名称", "Environment `name`")?;
    Ok(trimmed.to_string())
}

/// Validates and normalizes `Vec<EnvVariableSpec>`, rejecting plaintext `default_value` on secret variables.
pub fn validate_and_sanitize_env_variables(
    vars: Vec<EnvVariableSpec>,
) -> Result<Vec<EnvVariableSpec>, ServerError> {
    let mut seen_keys = BTreeSet::new();
    let mut sanitized = Vec::with_capacity(vars.len());
    for mut var in vars {
        let key = var.key.trim().to_string();
        if key.is_empty() {
            return Err(ServerError::validation_failed(
                "环境变量 key 不能为空",
                "Environment variable `key` must not be empty",
            ));
        }
        validate_max_chars(&key, 128, "环境变量 key", "Environment variable `key`")?;
        if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ServerError::validation_failed(
                "环境变量 key 不能包含空白或控制字符",
                "Environment variable `key` must not contain whitespace or control characters",
            ));
        }
        if !seen_keys.insert(key.clone()) {
            return Err(ServerError::validation_failed(
                format!("环境变量 `{key}` 重复声明"),
                format!("Duplicate environment variable key `{key}`"),
            ));
        }
        if var.is_secret && var.default_value.is_some() {
            return Err(ServerError::new(
                StatusCode::BAD_REQUEST,
                "server.secret_plaintext_forbidden",
                format!(
                    "敏感环境变量 `{key}` 禁止在 default_value 中传入明文，请使用 secret_values 提交"
                ),
                format!(
                    "Secret environment variable `{key}` must not set `default_value`; submit secrets via `secret_values`"
                ),
            ));
        }
        if var.is_secret {
            var.default_value = None;
        }
        var.key = key;
        sanitized.push(var);
    }
    Ok(sanitized)
}

/// Parses `variables_json` (supporting both array and legacy object forms), forcing `default_value = None` on secrets.
#[must_use]
pub fn parse_variables_json(raw: &Value) -> Vec<EnvVariableSpec> {
    let mut out = match raw {
        Value::Array(items) => {
            if let Ok(parsed) = serde_json::from_value::<Vec<EnvVariableSpec>>(raw.clone()) {
                parsed
            } else {
                let mut list = Vec::with_capacity(items.len());
                for item in items {
                    let Some(key) = item
                        .get("key")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let is_secret = item
                        .get("is_secret")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let default_value = if is_secret {
                        None
                    } else {
                        item.get("default_value")
                            .or_else(|| item.get("value"))
                            .and_then(|v| match v {
                                Value::Null => None,
                                Value::String(s) => Some(s.clone()),
                                other => Some(other.to_string()),
                            })
                    };
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    list.push(EnvVariableSpec {
                        key: key.to_string(),
                        default_value,
                        is_secret,
                        description,
                    });
                }
                list
            }
        }
        Value::Object(map) => {
            let mut list = Vec::with_capacity(map.len());
            for (k, v) in map {
                if let Some(obj) = v.as_object() {
                    let is_secret = obj
                        .get("is_secret")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let default_value = if is_secret {
                        None
                    } else {
                        obj.get("default_value")
                            .or_else(|| obj.get("value"))
                            .and_then(|val| match val {
                                Value::Null => None,
                                Value::String(s) => Some(s.clone()),
                                other => Some(other.to_string()),
                            })
                    };
                    let description = obj
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    list.push(EnvVariableSpec {
                        key: k.clone(),
                        default_value,
                        is_secret,
                        description,
                    });
                } else {
                    let default_value = match v {
                        Value::Null => None,
                        Value::String(s) => Some(s.clone()),
                        other => Some(other.to_string()),
                    };
                    list.push(EnvVariableSpec {
                        key: k.clone(),
                        default_value,
                        is_secret: false,
                        description: String::new(),
                    });
                }
            }
            list
        }
        _ => Vec::new(),
    };

    for var in &mut out {
        if var.is_secret {
            var.default_value = None;
        }
    }
    out
}

/// Decrypts an environment's stored `secrets_ciphertext` map into a `BTreeMap<String, String>`.
pub fn decrypt_env_secrets_map(
    master_key: &str,
    project_id: Uuid,
    env_id: Uuid,
    ciphertext: Option<&str>,
) -> Result<BTreeMap<String, String>, ServerError> {
    let Some(ct) = ciphertext.filter(|s| !s.is_empty()) else {
        return Ok(BTreeMap::new());
    };
    let pt = Zeroizing::new(crypto::decrypt_with_aad(
        master_key,
        ENV_HKDF_DOMAIN,
        &env_aad(project_id, env_id),
        ct,
    )?);
    serde_json::from_str::<BTreeMap<String, String>>(&pt).map_err(|_| ServerError::decryption_failed())
}

/// Encrypts a secret map into `smenc:` ciphertext (or `None` if empty).
pub fn encrypt_env_secrets_map(
    master_key: &str,
    project_id: Uuid,
    env_id: Uuid,
    map: &BTreeMap<String, String>,
) -> Result<Option<String>, ServerError> {
    if map.is_empty() {
        return Ok(None);
    }
    let json_text = Zeroizing::new(serde_json::to_string(map).map_err(|_| ServerError::internal_error())?);
    let ct = crypto::encrypt_with_aad(
        master_key,
        ENV_HKDF_DOMAIN,
        &env_aad(project_id, env_id),
        &json_text,
    )?;
    Ok(Some(ct))
}

pub(crate) fn env_scope_str(scope: EnvironmentScope) -> &'static str {
    match scope {
        EnvironmentScope::Local => "local",
        EnvironmentScope::Server => "server",
    }
}

pub(crate) fn row_to_dto(
    master_key: &str,
    row: EnvironmentRow,
) -> Result<EnvironmentDto, ServerError> {
    let variables = parse_variables_json(&row.variables_json);
    let secret_var_keys: BTreeSet<&str> = variables
        .iter()
        .filter(|v| v.is_secret)
        .map(|v| v.key.as_str())
        .collect();

    let secret_keys: Vec<String> = if let Some(ct) = row.secrets_ciphertext.as_deref().filter(|s| !s.is_empty()) {
        let map = decrypt_env_secrets_map(master_key, row.project_id, row.id, Some(ct))?;
        map.into_keys()
            .filter(|k| secret_var_keys.contains(k.as_str()))
            .collect()
    } else {
        Vec::new()
    };

    let has_secret = !secret_keys.is_empty();
    Ok(EnvironmentDto {
        id: row.id,
        project_id: row.project_id,
        slug: row.slug,
        name: row.name,
        scope: row.scope,
        is_default: row.is_default,
        variables,
        secret_keys,
        has_secret,
        canonical_hash: row.canonical_hash,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

pub(crate) fn compute_env_hash(
    slug: &str,
    name: &str,
    scope: EnvironmentScope,
    is_default: bool,
    variables: Vec<EnvVariableSpec>,
) -> Result<String, ServerError> {
    let spec = EnvironmentSpec {
        slug: slug.to_string(),
        name: name.to_string(),
        scope,
        is_default,
        variables,
    };
    environment_canonical_sha256(&spec).map_err(|_| ServerError::internal_error())
}

/// Builds a secret-free audit snapshot from a sanitized [`EnvironmentDto`].
/// Never stores plaintext secret values or `secrets_ciphertext`.
pub(crate) fn environment_audit_snapshot(dto: &EnvironmentDto) -> Value {
    let safe_variables: Vec<EnvVariableSpec> = dto
        .variables
        .iter()
        .cloned()
        .map(|mut v| {
            if v.is_secret {
                v.default_value = None;
            }
            v
        })
        .collect();
    json!({
        "id": dto.id,
        "project_id": dto.project_id,
        "slug": dto.slug,
        "name": dto.name,
        "scope": dto.scope,
        "is_default": dto.is_default,
        "variables": safe_variables,
        "secret_keys": dto.secret_keys,
        "has_secret": dto.has_secret
    })
}

fn validate_secret_values_against_vars(
    secret_values: &BTreeMap<String, String>,
    variables: &[EnvVariableSpec],
) -> Result<(), ServerError> {
    let declared_secrets: BTreeSet<&str> = variables
        .iter()
        .filter(|v| v.is_secret)
        .map(|v| v.key.as_str())
        .collect();

    for key in secret_values.keys() {
        if !declared_secrets.contains(key.as_str()) {
            return Err(ServerError::validation_failed(
                format!("secret_values 中的键 `{key}` 未在 variables 中声明为 is_secret=true"),
                format!("Key `{key}` in `secret_values` is not declared as `is_secret: true` in `variables`"),
            ));
        }
    }
    Ok(())
}

/// `GET /api/projects/{project_ref}/environments` — lists environments (`Viewer+`, optional `?scope=local|server`).
pub async fn list_environments(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let scope_filter = match ctx.query_param("scope") {
        Some(raw) if !raw.trim().is_empty() => Some(env_scope_str(validate_env_scope(&raw)?)),
        _ => None,
    };

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash,
            created_at, updated_at
        FROM simmock_environments
        WHERE project_id = 
        "#,
    );
    qb.push_bind(project.id);
    if let Some(scope) = scope_filter {
        qb.push(" AND scope = ");
        qb.push_bind(scope);
    }
    qb.push(" ORDER BY scope ASC, is_default DESC, created_at ASC, slug ASC");

    let rows = qb
        .build_query_as::<EnvironmentRow>()
        .fetch_all(&ctx.state.pool)
        .await?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(row_to_dto(&ctx.state.config.master_key, row)?);
    }

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/projects/{project_ref}/environments` — creates an environment (`Member+`).
pub async fn create_environment(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateEnvironmentRequest = ctx.parse_json()?;
    let slug = validate_env_slug(&body.slug)?;
    let name = validate_env_name(&body.name)?;
    let scope_enum = validate_env_scope(&body.scope)?;
    let scope = env_scope_str(scope_enum);
    let is_default = body.is_default.unwrap_or(false);
    let variables = validate_and_sanitize_env_variables(body.variables.unwrap_or_default())?;

    let env_id = Uuid::new_v4();
    let secrets_ciphertext = if let Some(secret_map) = body.secret_values {
        validate_secret_values_against_vars(&secret_map, &variables)?;
        encrypt_env_secrets_map(&ctx.state.config.master_key, project.id, env_id, &secret_map)?
    } else {
        None
    };

    let variables_json = serde_json::to_value(&variables).map_err(|_| ServerError::internal_error())?;
    let canonical_hash = compute_env_hash(&slug, &name, scope_enum, is_default, variables)?;

    let mut tx = ctx.state.pool.begin().await?;
    let locked_project: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1 FOR UPDATE")
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
    if locked_project.is_none() {
        return Err(ServerError::not_found("项目不存在", "Project not found"));
    }

    if is_default {
        sqlx::query(
            "UPDATE simmock_environments SET is_default = FALSE, updated_at = NOW() WHERE project_id = $1 AND scope = $2 AND is_default = TRUE",
        )
        .bind(project.id)
        .bind(scope)
        .execute(&mut *tx)
        .await?;
    }

    let insert_res = sqlx::query_as::<_, EnvironmentRow>(
        r#"
        INSERT INTO simmock_environments (
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash,
            created_at, updated_at
        "#,
    )
    .bind(env_id)
    .bind(project.id)
    .bind(&slug)
    .bind(&name)
    .bind(scope)
    .bind(is_default)
    .bind(&variables_json)
    .bind(&secrets_ciphertext)
    .bind(&canonical_hash)
    .fetch_one(&mut *tx)
    .await;

    let row = match insert_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下已存在相同 slug 的环境",
                    "An environment with this `slug` already exists in the project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found("项目不存在", "Project not found"));
            }
            return Err(ServerError::from(err));
        }
    };

    let dto = row_to_dto(&ctx.state.config.master_key, row)?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "environment.create", "environment")
            .with_project_id(Some(project.id))
            .with_target_id(dto.id.to_string())
            .with_detail(json!({
                "slug": dto.slug,
                "name": dto.name,
                "scope": dto.scope,
                "is_default": dto.is_default,
                "has_secret": dto.has_secret
            }))
            .with_snapshot_after(Some(environment_audit_snapshot(&dto)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "environment": dto }),
    ))
}

/// `GET /api/projects/{project_ref}/environments/{env_id}` — returns environment details (`Viewer+`).
pub async fn get_environment(
    ctx: &RequestContext,
    project_ref: &str,
    env_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let env_id = parse_uuid_param(env_id_raw, "环境 ID", "environment ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let row = sqlx::query_as::<_, EnvironmentRow>(
        r#"
        SELECT
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash,
            created_at, updated_at
        FROM simmock_environments
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(env_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("环境不存在", "Environment not found"))?;

    let dto = row_to_dto(&ctx.state.config.master_key, row)?;
    Ok(json_response(StatusCode::OK, &json!({ "environment": dto })))
}

/// `PATCH /api/projects/{project_ref}/environments/{env_id}` — updates an environment (`Member+`).
pub async fn patch_environment(
    ctx: &RequestContext,
    project_ref: &str,
    env_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let env_id = parse_uuid_param(env_id_raw, "环境 ID", "environment ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: PatchEnvironmentRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    let locked_project: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1 FOR UPDATE")
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
    if locked_project.is_none() {
        return Err(ServerError::not_found("项目不存在", "Project not found"));
    }

    let current = sqlx::query_as::<_, EnvironmentRow>(
        r#"
        SELECT
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash,
            created_at, updated_at
        FROM simmock_environments
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(env_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("环境不存在", "Environment not found"))?;

    let before_dto = row_to_dto(&ctx.state.config.master_key, current.clone())?;
    let before_snapshot = environment_audit_snapshot(&before_dto);

    let slug = match body.slug {
        Some(raw) => validate_env_slug(&raw)?,
        None => current.slug,
    };
    let name = match body.name {
        Some(raw) => validate_env_name(&raw)?,
        None => current.name,
    };
    let scope_enum = match body.scope {
        Some(raw) => validate_env_scope(&raw)?,
        None => validate_env_scope(&current.scope)?,
    };
    let scope = env_scope_str(scope_enum);
    let is_default = body.is_default.unwrap_or(current.is_default);

    let variables = match body.variables {
        Some(vars) => validate_and_sanitize_env_variables(vars)?,
        None => parse_variables_json(&current.variables_json),
    };

    let mut secret_map = decrypt_env_secrets_map(
        &ctx.state.config.master_key,
        project.id,
        env_id,
        current.secrets_ciphertext.as_deref(),
    )?;

    if let Some(clear_keys) = body.clear_secret_keys {
        for key in clear_keys {
            secret_map.remove(key.trim());
        }
    }
    if let Some(incoming_secrets) = body.secret_values {
        validate_secret_values_against_vars(&incoming_secrets, &variables)?;
        for (k, v) in incoming_secrets {
            secret_map.insert(k, v);
        }
    }

    let declared_secret_keys: BTreeSet<&str> = variables
        .iter()
        .filter(|v| v.is_secret)
        .map(|v| v.key.as_str())
        .collect();
    secret_map.retain(|k, _| declared_secret_keys.contains(k.as_str()));

    let secrets_ciphertext = encrypt_env_secrets_map(
        &ctx.state.config.master_key,
        project.id,
        env_id,
        &secret_map,
    )?;

    let variables_json = serde_json::to_value(&variables).map_err(|_| ServerError::internal_error())?;
    let canonical_hash = compute_env_hash(&slug, &name, scope_enum, is_default, variables)?;

    if is_default {
        sqlx::query(
            "UPDATE simmock_environments SET is_default = FALSE, updated_at = NOW() WHERE project_id = $1 AND scope = $2 AND is_default = TRUE AND id <> $3",
        )
        .bind(project.id)
        .bind(scope)
        .bind(env_id)
        .execute(&mut *tx)
        .await?;
    }

    let update_res = sqlx::query_as::<_, EnvironmentRow>(
        r#"
        UPDATE simmock_environments
        SET slug = $1,
            name = $2,
            scope = $3,
            is_default = $4,
            variables_json = $5,
            secrets_ciphertext = $6,
            canonical_hash = $7,
            updated_at = NOW()
        WHERE id = $8 AND project_id = $9
        RETURNING
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash,
            created_at, updated_at
        "#,
    )
    .bind(&slug)
    .bind(&name)
    .bind(scope)
    .bind(is_default)
    .bind(&variables_json)
    .bind(&secrets_ciphertext)
    .bind(&canonical_hash)
    .bind(env_id)
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await;

    let row = match update_res {
        Ok(r) => r,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下已存在相同 slug 的环境",
                    "An environment with this `slug` already exists in the project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found("项目不存在", "Project not found"));
            }
            return Err(ServerError::from(err));
        }
    };

    let dto = row_to_dto(&ctx.state.config.master_key, row)?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "environment.update", "environment")
            .with_project_id(Some(project.id))
            .with_target_id(dto.id.to_string())
            .with_detail(json!({
                "slug": dto.slug,
                "name": dto.name,
                "scope": dto.scope,
                "is_default": dto.is_default,
                "has_secret": dto.has_secret
            }))
            .with_snapshots(
                Some(before_snapshot),
                Some(environment_audit_snapshot(&dto)),
            )
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(StatusCode::OK, &json!({ "environment": dto })))
}

/// `DELETE /api/projects/{project_ref}/environments/{env_id}` — deletes an environment (`Member+`).
pub async fn delete_environment(
    ctx: &RequestContext,
    project_ref: &str,
    env_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let env_id = parse_uuid_param(env_id_raw, "环境 ID", "environment ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let locked_project: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1 FOR UPDATE")
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
    if locked_project.is_none() {
        return Err(ServerError::not_found("项目不存在", "Project not found"));
    }

    let before_row = sqlx::query_as::<_, EnvironmentRow>(
        r#"
        SELECT
            id, project_id, slug, name, scope, is_default,
            variables_json, secrets_ciphertext, canonical_hash,
            created_at, updated_at
        FROM simmock_environments
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(env_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("环境不存在", "Environment not found"))?;

    let before_dto = row_to_dto(&ctx.state.config.master_key, before_row)?;
    let before_snapshot = environment_audit_snapshot(&before_dto);

    sqlx::query("DELETE FROM simmock_environments WHERE id = $1 AND project_id = $2")
        .bind(env_id)
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "environment.delete", "environment")
            .with_project_id(Some(project.id))
            .with_target_id(before_dto.id.to_string())
            .with_detail(json!({
                "slug": before_dto.slug,
                "name": before_dto.name,
                "scope": before_dto.scope,
                "has_secret": before_dto.has_secret
            }))
            .with_snapshot_before(Some(before_snapshot))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "deleted": true, "id": before_dto.id }),
    ))
}
