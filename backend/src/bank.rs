use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::Arc;

use http::{Method, StatusCode};
use percent_encoding::{utf8_percent_encode, CONTROLS, NON_ALPHANUMERIC};
use regex::RegexBuilder;
use serde_json::{json, Map, Value};
use simmock_matcher::{compile_linear_regex, eval_jsonpath, JsonPathResult};
use simmock_protocol::{
    validate_bank_set_slug, BankHttpConfigSpec, CaptureRuleSpec, DataSourceSpec, DataSourceType,
    EnvironmentScope, ScenarioStepKind, ScenarioStepSpec,
};
use simmock_runner::{
    clamp_bank_timeout_ms, parse_redis_db_index, RunnerHttpClient, RunnerHttpRequest,
    SecretProvider,
};
use simmock_template::{BilingualError, OutboundCaller, TemplateEngine};
use sqlx::{FromRow, PgConnection, PgPool};
use url::Url;
use uuid::Uuid;

use crate::auth::{AuthPrincipal, ProjectRecord, ProjectRole, TokenScope};
use crate::crypto;
use crate::error::ServerError;
use crate::routers::validate_max_chars;

/// HKDF domain used for encrypting Data Bank credentials and secret variables.
pub const BANK_HKDF_DOMAIN: &str = "data_bank";

/// Canonical sentinel value stored in placeholder project rows for server-managed presets.
pub const SERVER_MANAGED_SENTINEL: &str = "<server-managed>";

/// Builds the AES-256-GCM AAD context for a `simmock_datasource_presets` row.
#[must_use]
pub fn preset_aad(preset_id: Uuid) -> String {
    format!("simmock:datasource-preset:{preset_id}")
}

/// Builds the AES-256-GCM AAD context for a `simmock_data_sources` row.
#[must_use]
pub fn datasource_aad(project_id: Uuid, ds_id: Uuid) -> String {
    format!("simmock:data-source:{project_id}:{ds_id}")
}

/// Builds the AES-256-GCM AAD context for a `simmock_bank_variables` row.
#[must_use]
pub fn bank_variable_aad(project_id: Uuid, var_id: Uuid) -> String {
    format!("simmock:bank-variable:{project_id}:{var_id}")
}

/// Encrypts a Data Bank credential or secret variable with HKDF + AES-256-GCM and AAD binding.
pub fn encrypt_bank_secret(
    master_key: &str,
    aad: &str,
    plaintext: &str,
) -> Result<String, ServerError> {
    crypto::encrypt_with_aad(master_key, BANK_HKDF_DOMAIN, aad, plaintext)
}

/// Decrypts a stored `smenc:` Data Bank secret using its bound AAD context.
pub fn decrypt_bank_secret(
    master_key: &str,
    aad: &str,
    stored: &str,
) -> Result<String, ServerError> {
    crypto::decrypt_with_aad(master_key, BANK_HKDF_DOMAIN, aad, stored)
}

/// Runtime [`SecretProvider`] resolving `server-preset://` and `server-ds://` secrets from PostgreSQL.
#[derive(Clone)]
pub struct ServerDbSecretProvider {
    pool: PgPool,
    master_key: String,
}

impl fmt::Debug for ServerDbSecretProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerDbSecretProvider")
            .field("master_key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl ServerDbSecretProvider {
    /// Creates a new [`ServerDbSecretProvider`] backed by `pool` and `master_key`.
    #[must_use]
    pub fn new(pool: PgPool, master_key: impl Into<String>) -> Self {
        Self {
            pool,
            master_key: master_key.into(),
        }
    }
}

fn to_bilingual_error(err: ServerError) -> BilingualError {
    BilingualError::new(err.code, err.message_zh, err.message_en)
}

#[derive(Debug, FromRow)]
struct DataSourceSecretLookupRow {
    preset_id: Option<Uuid>,
    secrets_ciphertext: Option<String>,
}

#[async_trait::async_trait]
impl SecretProvider for ServerDbSecretProvider {
    async fn get_secret(&self, secret_ref: &str) -> Result<Option<String>, BilingualError> {
        let trimmed = secret_ref.trim();
        if let Some(raw_id) = trimmed.strip_prefix("server-preset://") {
            let preset_id = Uuid::parse_str(raw_id.trim()).map_err(|_| {
                BilingualError::new(
                    "runner.invalid_secret_ref",
                    "无效的系统预设凭据引用",
                    "Invalid server preset secret reference",
                )
            })?;
            let ct_opt: Option<Option<String>> = sqlx::query_scalar(
                "SELECT secrets_ciphertext FROM simmock_datasource_presets WHERE id = $1",
            )
            .bind(preset_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|err| {
                tracing::error!(error_type = "sqlx", "Preset secret lookup failed: {}", err);
                to_bilingual_error(ServerError::database_error())
            })?;

            let Some(Some(ct)) = ct_opt else {
                return Ok(None);
            };
            if ct.is_empty() {
                return Ok(None);
            }
            let pt = decrypt_bank_secret(&self.master_key, &preset_aad(preset_id), &ct)
                .map_err(to_bilingual_error)?;
            return Ok(Some(pt));
        }

        if let Some(rest) = trimmed.strip_prefix("server-ds://") {
            let mut parts = rest.split('/');
            let project_str = parts.next().unwrap_or_default();
            let ds_str = parts.next().unwrap_or_default();
            if parts.next().is_some() {
                return Err(BilingualError::new(
                    "runner.invalid_secret_ref",
                    "无效的数据源凭据引用格式",
                    "Invalid datasource secret reference format",
                ));
            }
            let project_id = Uuid::parse_str(project_str.trim()).map_err(|_| {
                BilingualError::new(
                    "runner.invalid_secret_ref",
                    "数据源凭据引用中的项目 ID 无效",
                    "Invalid project ID in datasource secret reference",
                )
            })?;
            let ds_id = Uuid::parse_str(ds_str.trim()).map_err(|_| {
                BilingualError::new(
                    "runner.invalid_secret_ref",
                    "数据源凭据引用中的数据源 ID 无效",
                    "Invalid datasource ID in datasource secret reference",
                )
            })?;

            let row = sqlx::query_as::<_, DataSourceSecretLookupRow>(
                "SELECT preset_id, secrets_ciphertext FROM simmock_data_sources WHERE id = $1 AND project_id = $2",
            )
            .bind(ds_id)
            .bind(project_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|err| {
                tracing::error!(error_type = "sqlx", "Datasource secret lookup failed: {}", err);
                to_bilingual_error(ServerError::database_error())
            })?;

            let Some(row) = row else {
                return Ok(None);
            };

            if let Some(preset_id) = row.preset_id {
                let ct_opt: Option<Option<String>> = sqlx::query_scalar(
                    "SELECT secrets_ciphertext FROM simmock_datasource_presets WHERE id = $1",
                )
                .bind(preset_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|err| {
                    tracing::error!(error_type = "sqlx", "Preset secret lookup failed: {}", err);
                    to_bilingual_error(ServerError::database_error())
                })?;

                let Some(Some(ct)) = ct_opt else {
                    return Ok(None);
                };
                if ct.is_empty() {
                    return Ok(None);
                }
                let pt = decrypt_bank_secret(&self.master_key, &preset_aad(preset_id), &ct)
                    .map_err(to_bilingual_error)?;
                return Ok(Some(pt));
            }

            let Some(ct) = row.secrets_ciphertext.filter(|s| !s.is_empty()) else {
                return Ok(None);
            };
            let pt = decrypt_bank_secret(&self.master_key, &datasource_aad(project_id, ds_id), &ct)
                .map_err(to_bilingual_error)?;
            return Ok(Some(pt));
        }

        Err(BilingualError::new(
            "runner.invalid_secret_ref",
            "不支持的服务端凭据引用协议",
            "Unsupported server secret reference scheme",
        ))
    }
}

/// Validates and parses a Data Bank `db_type` string (`mysql`, `postgres`, `sqlite`, `redis`).
pub fn validate_db_type(raw: &str) -> Result<DataSourceType, ServerError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mysql" => Ok(DataSourceType::Mysql),
        "postgres" => Ok(DataSourceType::Postgres),
        "sqlite" => Ok(DataSourceType::Sqlite),
        "redis" => Ok(DataSourceType::Redis),
        _ => Err(ServerError::validation_failed(
            "不支持的数据源类型（仅支持 mysql、postgres、sqlite、redis）",
            "Unsupported db_type (must be one of mysql, postgres, sqlite, redis)",
        )),
    }
}

/// Returns the canonical lowercase database representation of [`DataSourceType`].
#[must_use]
pub const fn db_type_str(db_type: DataSourceType) -> &'static str {
    match db_type {
        DataSourceType::Mysql => "mysql",
        DataSourceType::Postgres => "postgres",
        DataSourceType::Sqlite => "sqlite",
        DataSourceType::Redis => "redis",
    }
}

/// Validates and parses an [`EnvironmentScope`] (`local` or `server`).
pub fn validate_env_scope(raw: &str) -> Result<EnvironmentScope, ServerError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" => Ok(EnvironmentScope::Local),
        "server" => Ok(EnvironmentScope::Server),
        _ => Err(ServerError::validation_failed(
            "无效的环境作用域 scope（仅支持 local 或 server）",
            "Invalid scope (must be local or server)",
        )),
    }
}

/// Validates an optional TCP port (`1..=65535`), stripping port for SQLite datasources.
pub fn validate_port_opt(
    port: Option<i32>,
    db_type: DataSourceType,
) -> Result<Option<i32>, ServerError> {
    if db_type == DataSourceType::Sqlite {
        return Ok(None);
    }
    if let Some(p) = port {
        if !(1..=65535).contains(&p) {
            return Err(ServerError::validation_failed(
                "数据源端口 port 必须在 1 到 65535 之间",
                "Datasource `port` must be between 1 and 65535",
            ));
        }
    }
    Ok(port)
}

/// Validates and normalizes `(host, database_name)` for server-side datasource or preset storage.
///
/// Enforces `:memory:`-only SQLite access so arbitrary host filesystem paths can never be probed.
pub fn validate_and_normalize_connection_target(
    db_type: DataSourceType,
    raw_host: &str,
    raw_database_name: &str,
) -> Result<(String, String), ServerError> {
    let host = raw_host.trim();
    let db_name = raw_database_name.trim();

    if host == SERVER_MANAGED_SENTINEL || db_name == SERVER_MANAGED_SENTINEL {
        return Err(ServerError::validation_failed(
            "不能使用保留占位符 `<server-managed>` 作为连接地址",
            "Reserved sentinel `<server-managed>` cannot be used as a connection target",
        ));
    }

    if db_type == DataSourceType::Sqlite {
        let target = if !db_name.is_empty() { db_name } else { host };
        if target != ":memory:" {
            return Err(ServerError::validation_failed(
                "服务端 SQLite 数据源仅允许使用 `:memory:` 内存库，禁止访问服务端本地文件路径",
                "Server SQLite datasources only allow `:memory:`; host filesystem paths are forbidden",
            ));
        }
        return Ok((String::new(), ":memory:".to_string()));
    }

    if host.is_empty() {
        return Err(ServerError::validation_failed(
            "数据源主机地址 host 不能为空",
            "Datasource `host` must not be empty",
        ));
    }
    validate_max_chars(host, 255, "数据源主机地址 host", "Datasource `host`")?;
    if host.chars().any(|c| {
        c.is_whitespace() || c.is_ascii_control() || matches!(c, '@' | '/' | '?' | '#' | '\\')
    }) {
        return Err(ServerError::validation_failed(
            "数据源主机地址 host 包含非法字符",
            "Datasource `host` contains forbidden characters",
        ));
    }
    if (host.contains(':') || host.contains('[') || host.contains(']'))
        && host.parse::<IpAddr>().is_err()
    {
        return Err(ServerError::validation_failed(
            "数据源主机地址 host 格式无效（如需 IPv6 请填写合法字面量，端口请填在 port 字段）",
            "Invalid datasource `host` (ports must use `port` and colons require a valid IPv6 literal)",
        ));
    }

    validate_max_chars(
        db_name,
        120,
        "数据库名称 database_name",
        "Datasource `database_name`",
    )?;
    if db_name.chars().any(char::is_control) {
        return Err(ServerError::validation_failed(
            "数据库名称 database_name 包含非法控制字符",
            "Datasource `database_name` contains invalid control characters",
        ));
    }

    if db_type == DataSourceType::Redis && !db_name.is_empty() {
        parse_redis_db_index(db_name).map_err(|err| map_core_error(err, None))?;
    }

    Ok((host.to_string(), db_name.to_string()))
}

/// Validates a Data Bank `key` slug (`1..=128` chars, `[a-zA-Z0-9._:-]`).
pub fn validate_bank_key(raw: &str, field_zh: &str, field_en: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            format!("{field_zh}不能为空"),
            format!("{field_en} must not be empty"),
        ));
    }
    validate_max_chars(trimmed, 128, field_zh, field_en)?;
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(ServerError::validation_failed(
            format!("{field_zh}格式无效（仅支持字母、数字、点、下划线、冒号或连字符）"),
            format!(
                "{field_en} must contain only ASCII letters, digits, `.`, `_`, `:`, or `-`"
            ),
        ));
    }
    Ok(trimmed.to_string())
}

/// Database row loaded from `simmock_data_sources`.
#[derive(Debug, Clone, FromRow)]
pub struct DataSourceRow {
    pub id: Uuid,
    pub project_id: Uuid,
    pub key: String,
    pub name: String,
    pub scope: String,
    pub managed_by_server: bool,
    pub db_type: String,
    pub host: String,
    pub port: Option<i32>,
    pub database_name: String,
    pub username: String,
    pub secrets_ciphertext: Option<String>,
    pub description: String,
    pub preset_id: Option<Uuid>,
    pub is_enabled: bool,
}

#[derive(Debug, FromRow)]
struct PresetExecRow {
    db_type: String,
    host: String,
    port: Option<i32>,
    database_name: String,
    username: String,
    secrets_ciphertext: Option<String>,
    is_enabled: bool,
}

/// Values scrubbed from runtime error messages when executing a server-managed preset.
#[derive(Debug, Clone)]
pub struct PresetRedactions {
    pub host: String,
    pub port: Option<i32>,
    pub database_name: String,
    pub username: String,
}

/// Authorized runtime datasource specification ready for [`simmock_runner::BankConnectorManager`].
#[derive(Debug, Clone)]
pub struct AuthorizedDatasource {
    pub spec: DataSourceSpec,
    pub preset_redactions: Option<PresetRedactions>,
}

/// Authorizes execution/testing of `ds_row` for `principal` in `project` and builds the real runtime [`DataSourceSpec`].
pub async fn authorize_datasource_execution(
    pool: &PgPool,
    principal: &AuthPrincipal,
    project: &ProjectRecord,
    ds_row: &DataSourceRow,
) -> Result<AuthorizedDatasource, ServerError> {
    let mut conn = pool.acquire().await?;
    authorize_datasource_execution_conn(&mut conn, principal, project, ds_row).await
}

/// Same as [`authorize_datasource_execution`] but runs directly on an existing [`sqlx::PgConnection`]
/// (e.g., inside an open transaction) to avoid nested pool checkout deadlocks.
pub async fn authorize_datasource_execution_conn(
    conn: &mut sqlx::PgConnection,
    principal: &AuthPrincipal,
    project: &ProjectRecord,
    ds_row: &DataSourceRow,
) -> Result<AuthorizedDatasource, ServerError> {
    if !ds_row.is_enabled {
        return Err(ServerError::forbidden(
            "该数据源已被禁用",
            "Datasource is disabled",
        ));
    }

    if ds_row.managed_by_server || ds_row.preset_id.is_some() {
        let preset_id = ds_row.preset_id.ok_or_else(|| {
            ServerError::forbidden(
                "系统托管数据源缺少关联预设配置",
                "Server-managed datasource is missing preset reference",
            )
        })?;

        let preset = sqlx::query_as::<_, PresetExecRow>(
            r#"
            SELECT db_type, host, port, database_name, username, secrets_ciphertext, is_enabled
            FROM simmock_datasource_presets
            WHERE id = $1
            "#,
        )
        .bind(preset_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| {
            ServerError::forbidden(
                "关联的系统预设数据源不存在",
                "Referenced server datasource preset does not exist",
            )
        })?;

        let grant_enabled: Option<bool> = sqlx::query_scalar(
            r#"
            SELECT is_enabled
            FROM simmock_datasource_preset_grants
            WHERE preset_id = $1 AND project_id = $2
            "#,
        )
        .bind(preset_id)
        .bind(project.id)
        .fetch_optional(&mut *conn)
        .await?;

        if grant_enabled != Some(true) || !preset.is_enabled {
            return Err(ServerError::forbidden(
                "该系统预设数据源或其项目授权已禁用",
                "Server datasource preset or its project grant is disabled",
            ));
        }

        match principal {
            AuthPrincipal::UserJwt(user) | AuthPrincipal::UserToken { user, .. } => {
                if !principal.is_platform_super_admin() {
                    let role_str: Option<String> = sqlx::query_scalar(
                        r#"
                        SELECT role
                        FROM simmock_project_members
                        WHERE project_id = $1 AND user_id = $2
                        "#,
                    )
                    .bind(project.id)
                    .bind(user.user_id)
                    .fetch_optional(&mut *conn)
                    .await?;

                    let is_admin_or_owner = role_str
                        .as_deref()
                        .and_then(|r| ProjectRole::from_str(r).ok())
                        .is_some_and(|role| role.has_at_least(ProjectRole::Admin));

                    if !is_admin_or_owner {
                        let has_user_grant: Option<Uuid> = sqlx::query_scalar(
                            r#"
                            SELECT id
                            FROM simmock_datasource_user_grants
                            WHERE preset_id = $1 AND project_id = $2 AND user_id = $3
                            "#,
                        )
                        .bind(preset_id)
                        .bind(project.id)
                        .bind(user.user_id)
                        .fetch_optional(&mut *conn)
                        .await?;

                        if has_user_grant.is_none() {
                            return Err(ServerError::forbidden(
                                "您尚未获得该系统预设数据源的使用授权，请联系项目管理员开通",
                                "You do not have a user grant for this server datasource preset; contact a project admin",
                            ));
                        }
                    }
                }
            }
            AuthPrincipal::ProjectToken(token) => {
                // `smp_` tokens are project-scoped automation credentials; only `Write` tokens whose
                // creator remains active AND holds preset authorization may execute server presets.
                if token.project_id != project.id || token.scope != TokenScope::Write {
                    return Err(ServerError::forbidden(
                        "只读项目令牌无权执行系统预设数据源，需使用 write 作用域令牌",
                        "Read-only project tokens cannot execute server datasource presets; a write token is required",
                    ));
                }

                #[derive(FromRow)]
                struct TokenCreatorRow {
                    creator_id: Uuid,
                    is_disabled: bool,
                    is_super_admin: bool,
                }

                let creator = sqlx::query_as::<_, TokenCreatorRow>(
                    r#"
                    SELECT u.id AS creator_id, u.is_disabled, u.is_super_admin
                    FROM simmock_project_tokens t
                    INNER JOIN simmock_users u ON u.id = t.created_by
                    WHERE t.id = $1 AND t.project_id = $2 AND t.revoked_at IS NULL
                    "#,
                )
                .bind(token.token_id)
                .bind(project.id)
                .fetch_optional(&mut *conn)
                .await?;

                let Some(creator) = creator else {
                    return Err(ServerError::forbidden(
                        "项目令牌创建者不存在或令牌已失效，无法执行系统预设数据源",
                        "Project token creator is missing or token is inactive",
                    ));
                };
                if creator.is_disabled {
                    return Err(ServerError::forbidden(
                        "项目令牌创建者已被禁用，无法执行系统预设数据源",
                        "Project token creator is disabled and cannot execute server datasource presets",
                    ));
                }

                let creator_is_privileged =
                    creator.is_super_admin || creator.creator_id == project.owner_id;
                if !creator_is_privileged {
                    let creator_role: Option<String> = sqlx::query_scalar(
                        r#"
                        SELECT role
                        FROM simmock_project_members
                        WHERE project_id = $1 AND user_id = $2
                        "#,
                    )
                    .bind(project.id)
                    .bind(creator.creator_id)
                    .fetch_optional(&mut *conn)
                    .await?;

                    let creator_is_admin = creator_role
                        .as_deref()
                        .and_then(|r| ProjectRole::from_str(r).ok())
                        .is_some_and(|role| role.has_at_least(ProjectRole::Admin));

                    if !creator_is_admin {
                        let has_user_grant: Option<Uuid> = sqlx::query_scalar(
                            r#"
                            SELECT id
                            FROM simmock_datasource_user_grants
                            WHERE preset_id = $1 AND project_id = $2 AND user_id = $3
                            "#,
                        )
                        .bind(preset_id)
                        .bind(project.id)
                        .bind(creator.creator_id)
                        .fetch_optional(&mut *conn)
                        .await?;

                        if has_user_grant.is_none() {
                            return Err(ServerError::forbidden(
                                "项目令牌创建者无权使用该系统预设数据源",
                                "Project token creator is not authorized to use this server datasource preset",
                            ));
                        }
                    }
                }
            }
        }

        let db_type = validate_db_type(&preset.db_type)?;
        let (norm_host, norm_db) = validate_and_normalize_connection_target(
            db_type,
            &preset.host,
            &preset.database_name,
        )?;
        let port = preset
            .port
            .map(u16::try_from)
            .transpose()
            .map_err(|_| ServerError::internal_error())?;
        let has_secret = preset
            .secrets_ciphertext
            .as_deref()
            .is_some_and(|s| !s.is_empty());

        let redactions = PresetRedactions {
            host: preset.host.clone(),
            port: preset.port,
            database_name: preset.database_name.clone(),
            username: preset.username.clone(),
        };

        let spec = DataSourceSpec {
            key: ds_row.key.clone(),
            name: ds_row.name.clone(),
            scope: EnvironmentScope::Server,
            managed_by_server: false,
            db_type,
            host: norm_host,
            port,
            database_name: norm_db,
            username: preset.username,
            secret_ref: if has_secret {
                Some(format!("server-preset://{preset_id}"))
            } else {
                None
            },
            is_enabled: true,
        };

        return Ok(AuthorizedDatasource {
            spec,
            preset_redactions: Some(redactions),
        });
    }

    let db_type = validate_db_type(&ds_row.db_type)?;
    let scope = validate_env_scope(&ds_row.scope)?;
    let (norm_host, norm_db) =
        validate_and_normalize_connection_target(db_type, &ds_row.host, &ds_row.database_name)?;
    let port = ds_row
        .port
        .map(u16::try_from)
        .transpose()
        .map_err(|_| ServerError::internal_error())?;
    let has_secret = ds_row
        .secrets_ciphertext
        .as_deref()
        .is_some_and(|s| !s.is_empty());

    let spec = DataSourceSpec {
        key: ds_row.key.clone(),
        name: ds_row.name.clone(),
        scope,
        managed_by_server: false,
        db_type,
        host: norm_host,
        port,
        database_name: norm_db,
        username: ds_row.username.clone(),
        secret_ref: if has_secret {
            Some(format!("server-ds://{}/{}", ds_row.project_id, ds_row.id))
        } else {
            None
        },
        is_enabled: true,
    };

    Ok(AuthorizedDatasource {
        spec,
        preset_redactions: None,
    })
}

fn static_core_error_code(code: &str) -> &'static str {
    match code {
        "runner.write_not_allowed" => "runner.write_not_allowed",
        "runner.datasource_type_mismatch" => "runner.datasource_type_mismatch",
        "runner.datasource_disabled" => "runner.datasource_disabled",
        "runner.datasource_server_managed" => "runner.datasource_server_managed",
        "runner.sql_multi_statement_forbidden" => "runner.sql_multi_statement_forbidden",
        "runner.sql_compile_failed" => "runner.sql_compile_failed",
        "runner.invalid_redis_command" => "runner.invalid_redis_command",
        "runner.invalid_datasource" => "runner.invalid_datasource",
        "runner.invalid_url" => "runner.invalid_url",
        "runner.invalid_secret_ref" => "runner.invalid_secret_ref",
        "runner.timeout" => "runner.timeout",
        "runner.connect_failed" => "runner.connect_failed",
        "runner.db_connect_failed" => "runner.db_connect_failed",
        "runner.db_query_failed" => "runner.db_query_failed",
        "runner.redis_failed" => "runner.redis_failed",
        "runner.protocol_error" => "runner.protocol_error",
        "runner.body_too_large" => "runner.body_too_large",
        "runner.secret_not_found" => "runner.secret_not_found",
        "outbound.ssrf_blocked" => "outbound.ssrf_blocked",
        "outbound.self_loop" => "outbound.self_loop",
        "template.var_cycle_detected" => "template.var_cycle_detected",
        _ if code.starts_with("outbound.") => "outbound.ssrf_blocked",
        _ if code.starts_with("template.") => "template.eval_failed",
        _ if code.starts_with("matcher.") => "matcher.eval_failed",
        _ => "server.bad_request",
    }
}

fn lowercase_percent_hex(encoded: &str) -> String {
    let bytes = encoded.as_bytes();
    let mut out = String::with_capacity(encoded.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && bytes[idx + 1].is_ascii_hexdigit()
            && bytes[idx + 2].is_ascii_hexdigit()
        {
            out.push('%');
            out.push((bytes[idx + 1] as char).to_ascii_lowercase());
            out.push((bytes[idx + 2] as char).to_ascii_lowercase());
            idx += 3;
        } else if let Some(ch) = encoded[idx..].chars().next() {
            out.push(ch);
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn collect_secret_variants(secrets: &[String]) -> (Vec<String>, Vec<String>) {
    let mut exact_short = Vec::new();
    let mut substring_long = Vec::new();

    for secret in secrets {
        if secret.is_empty() {
            continue;
        }
        if secret.len() < 4 {
            exact_short.push(secret.clone());
            continue;
        }

        substring_long.push(secret.clone());

        let form_encoded: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
        substring_long.push(lowercase_percent_hex(&form_encoded));
        substring_long.push(form_encoded);

        let non_alnum = utf8_percent_encode(secret, NON_ALPHANUMERIC).to_string();
        substring_long.push(lowercase_percent_hex(&non_alnum));
        substring_long.push(non_alnum);

        let controls = utf8_percent_encode(secret, CONTROLS).to_string();
        substring_long.push(lowercase_percent_hex(&controls));
        substring_long.push(controls);
    }

    exact_short.sort();
    exact_short.dedup();
    substring_long.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    substring_long.dedup();
    (exact_short, substring_long)
}

/// Scrubs known secret patterns plus explicit decrypted secret values (raw and URL-encoded) from text.
#[must_use]
pub fn scrub_text_with_secret_values(input: &str, secrets: &[String]) -> String {
    let mut out = crypto::scrub_secrets(input);
    let (exact_short, substring_long) = collect_secret_variants(secrets);

    for short in &exact_short {
        if out == *short {
            return "[REDACTED]".to_string();
        }
    }
    for variant in &substring_long {
        if !variant.is_empty() && out.contains(variant) {
            out = out.replace(variant, "[REDACTED]");
        }
    }
    out
}

fn scrub_json_strings_with_variants(
    val: &mut Value,
    exact_short: &[String],
    substring_long: &[String],
) {
    match val {
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
        Value::String(s) => {
            let mut out = crypto::scrub_secrets(s);
            let mut replaced_short = false;
            for short in exact_short {
                if out == *short {
                    out = "[REDACTED]".to_string();
                    replaced_short = true;
                    break;
                }
            }
            if !replaced_short {
                for variant in substring_long {
                    if !variant.is_empty() && out.contains(variant) {
                        out = out.replace(variant, "[REDACTED]");
                    }
                }
            }
            *s = out;
        }
        Value::Array(items) => {
            for item in items {
                scrub_json_strings_with_variants(item, exact_short, substring_long);
            }
        }
        Value::Object(map) => {
            let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (k, mut v) in entries {
                let mut scrubbed_key = crypto::scrub_secrets(&k);
                let mut replaced_short = false;
                for short in exact_short {
                    if scrubbed_key == *short {
                        scrubbed_key = "[REDACTED]".to_string();
                        replaced_short = true;
                        break;
                    }
                }
                if !replaced_short {
                    for variant in substring_long {
                        if !variant.is_empty() && scrubbed_key.contains(variant) {
                            scrubbed_key = scrubbed_key.replace(variant, "[REDACTED]");
                        }
                    }
                }
                scrub_json_strings_with_variants(&mut v, exact_short, substring_long);
                map.insert(scrubbed_key, v);
            }
        }
    }
}

/// Recursively scrubs sensitive JSON keys and any decrypted secret values (including URL-encoded forms).
pub fn scrub_json_with_secret_values(val: &mut Value, secrets: &[String]) {
    *val = crypto::scrub_json_secrets(val);
    let (exact_short, substring_long) = collect_secret_variants(secrets);
    scrub_json_strings_with_variants(val, &exact_short, &substring_long);
}

/// Recursively scrubs secret patterns (`smp_`, `smenc:`, `Bearer`, JWT, URL passwords) and
/// decrypted `secrets` variants from JSON string values while preserving mock business field names.
pub fn scrub_json_string_values_preserving_keys(val: &mut Value, secrets: &[String]) {
    let (exact_short, substring_long) = collect_secret_variants(secrets);
    scrub_json_strings_with_variants(val, &exact_short, &substring_long);
}

fn replace_case_insensitive_literal(input: &str, needle: &str, replacement: &str) -> String {
    let trimmed = needle.trim();
    if trimmed.is_empty() {
        return input.to_string();
    }
    if let Ok(re) = RegexBuilder::new(&regex::escape(trimmed))
        .case_insensitive(true)
        .build()
    {
        re.replace_all(input, replacement).into_owned()
    } else {
        input.replace(trimmed, replacement)
    }
}

fn redact_preset_text(raw: &str, redactions: &PresetRedactions) -> String {
    let mut out = crypto::scrub_secrets(raw);
    if !redactions.host.trim().is_empty() {
        out = replace_case_insensitive_literal(&out, &redactions.host, SERVER_MANAGED_SENTINEL);
    }
    if let Some(port) = redactions.port {
        let port_colon = format!(":{port}");
        out = out.replace(&port_colon, ":<port>");
    }
    if !redactions.database_name.trim().is_empty() && redactions.database_name.trim().len() > 2 {
        out = replace_case_insensitive_literal(
            &out,
            &redactions.database_name,
            SERVER_MANAGED_SENTINEL,
        );
    }
    if !redactions.username.trim().is_empty() && redactions.username.trim().len() > 2 {
        out = replace_case_insensitive_literal(&out, &redactions.username, SERVER_MANAGED_SENTINEL);
    }
    if let Ok(ip_re) = RegexBuilder::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").build() {
        out = ip_re.replace_all(&out, SERVER_MANAGED_SENTINEL).into_owned();
    }
    out
}

/// Maps a core [`BilingualError`] to an HTTP [`ServerError`], scrubbing preset internals when applicable.
#[must_use]
pub fn map_core_error(
    err: BilingualError,
    preset_redactions: Option<&PresetRedactions>,
) -> ServerError {
    let status = match err.code.as_str() {
        "runner.write_not_allowed"
        | "runner.datasource_disabled"
        | "runner.datasource_server_managed" => StatusCode::FORBIDDEN,
        c if c.starts_with("outbound.") => StatusCode::FORBIDDEN,
        "runner.timeout" => StatusCode::GATEWAY_TIMEOUT,
        "runner.connect_failed"
        | "runner.db_connect_failed"
        | "runner.db_query_failed"
        | "runner.redis_failed"
        | "runner.protocol_error"
        | "runner.body_too_large" => StatusCode::BAD_GATEWAY,
        "runner.secret_not_found" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_REQUEST,
    };

    let code = static_core_error_code(&err.code);
    if let Some(redactions) = preset_redactions {
        if err.code.starts_with("outbound.") {
            return ServerError::new(
                status,
                code,
                "系统预设数据源访问目标被服务端出站安全策略拦截",
                "Server datasource preset target blocked by outbound security policy",
            );
        }
        if matches!(
            err.code.as_str(),
            "runner.connect_failed" | "runner.db_connect_failed" | "runner.redis_failed"
        ) {
            return ServerError::new(
                status,
                code,
                "系统预设数据源连接失败，请联系平台管理员检查预设配置",
                "Failed to connect to server datasource preset; contact a platform administrator",
            );
        }
        return ServerError::new(
            status,
            code,
            redact_preset_text(&err.zh, redactions),
            redact_preset_text(&err.en, redactions),
        );
    }

    ServerError::new(
        status,
        code,
        crypto::scrub_secrets(&err.zh),
        crypto::scrub_secrets(&err.en),
    )
}

/// Validates a `bank_variable_sets.slug` value for create/rename (rejects reserved namespaces and `"global"`).
pub fn validate_custom_bank_set_slug(raw: &str) -> Result<String, ServerError> {
    let slug = raw.trim();
    validate_bank_set_slug(slug).map_err(|err| {
        ServerError::new(
            StatusCode::BAD_REQUEST,
            "protocol.invalid_bank_set_slug",
            err.zh,
            err.en,
        )
    })?;
    if slug == "global" {
        return Err(ServerError::new(
            StatusCode::BAD_REQUEST,
            "protocol.invalid_bank_set_slug",
            "变量集 slug `global` 为系统内置保留集合，禁止手动创建或覆盖",
            "Bank variable set slug `global` is built-in and reserved",
        ));
    }
    Ok(slug.to_owned())
}

/// Validates a `bank_variable_sets.slug` lookup value (permits built-in `"global"`).
pub fn validate_lookup_bank_set_slug(raw: &str) -> Result<String, ServerError> {
    let slug = raw.trim();
    validate_bank_set_slug(slug).map_err(|err| {
        ServerError::new(
            StatusCode::BAD_REQUEST,
            "protocol.invalid_bank_set_slug",
            err.zh,
            err.en,
        )
    })?;
    Ok(slug.to_owned())
}

/// Idempotently ensures a project owns its built-in `global` variable set and returns its ID.
pub async fn ensure_project_global_set(
    conn: &mut PgConnection,
    project_id: Uuid,
) -> Result<Uuid, ServerError> {
    sqlx::query(
        r#"
        INSERT INTO simmock_bank_variable_sets (
            project_id, owner_user_id, slug, name, description, is_builtin, sort_order
        )
        VALUES ($1, NULL, 'global', 'Global', 'Built-in global variable set', TRUE, 0)
        ON CONFLICT (project_id, slug) WHERE project_id IS NOT NULL DO NOTHING
        "#,
    )
    .bind(project_id)
    .execute(&mut *conn)
    .await?;

    let set_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM simmock_bank_variable_sets WHERE project_id = $1 AND owner_user_id IS NULL AND slug = 'global'",
    )
    .bind(project_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(set_id)
}

/// Validates a `capture_rules` JSON array and parses it into [`CaptureRuleSpec`] entries.
/// Supports JSONPath rules, regex-only rules, and optional `target_set_slug`.
pub fn parse_capture_rules(raw: &Value) -> Result<Vec<CaptureRuleSpec>, ServerError> {
    let arr = raw.as_array().ok_or_else(|| {
        ServerError::validation_failed(
            "capture_rules 必须为数组",
            "`capture_rules` must be a JSON array",
        )
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let obj = entry.as_object().ok_or_else(|| {
            ServerError::validation_failed(
                "capture_rules 中的每一项必须为 JSON 对象",
                "Each entry in `capture_rules` must be a JSON object",
            )
        })?;
        let var = obj
            .get("var")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if var.is_empty() {
            return Err(ServerError::validation_failed(
                "capture_rules 中的 `var` 不能为空",
                "`var` in `capture_rules` must not be empty",
            ));
        }
        if var.chars().count() > 120 {
            return Err(ServerError::validation_failed(
                "capture_rules 中的 `var` 长度不能超过 120 字符",
                "`var` in `capture_rules` must not exceed 120 characters",
            ));
        }
        let target_set_slug = match obj.get("target_set_slug") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw_slug)) => {
                let trimmed = raw_slug.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(validate_lookup_bank_set_slug(trimmed)?)
                }
            }
            Some(_) => {
                return Err(ServerError::validation_failed(
                    "capture_rules 中的 `target_set_slug` 必须为字符串",
                    "`target_set_slug` in `capture_rules` must be a string",
                ));
            }
        };
        let path = obj
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let regex = obj
            .get("regex")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if path.is_empty() && regex.is_none() {
            return Err(ServerError::validation_failed(
                "capture_rules 中的 `path` 与 `regex` 不能同时为空",
                "`path` and `regex` in `capture_rules` must not both be empty",
            ));
        }
        if !path.is_empty() {
            // Pre-validate JSONPath syntax against Null document.
            let _ = eval_jsonpath(&Value::Null, path).map_err(|err| map_core_error(err, None))?;
        }
        if let Some(pattern) = regex {
            let _ = compile_linear_regex(pattern).map_err(|err| map_core_error(err, None))?;
        }
        out.push(CaptureRuleSpec {
            var: var.to_owned(),
            path: path.to_owned(),
            regex: regex.map(str::to_owned),
            target_set_slug,
        });
    }
    Ok(out)
}

/// Validates an `http_config` JSON object for `op_type == 'http_call'`.
pub fn validate_http_config(raw: &Value) -> Result<(), ServerError> {
    let obj = raw.as_object().ok_or_else(|| {
        ServerError::validation_failed(
            "http_config 必须为 JSON 对象",
            "`http_config` must be a JSON object",
        )
    })?;
    let url = obj
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if url.is_empty() {
        return Err(ServerError::validation_failed(
            "http_config.url 不能为空",
            "`http_config.url` must not be empty",
        ));
    }
    if let Some(method_val) = obj.get("method") {
        let method_str = method_val.as_str().map(str::trim).unwrap_or_default();
        if method_str.is_empty() || Method::from_bytes(method_str.as_bytes()).is_err() {
            return Err(ServerError::validation_failed(
                "http_config.method 为无效的 HTTP 方法",
                "`http_config.method` is not a valid HTTP method",
            ));
        }
    }
    if let Some(headers) = obj.get("headers") {
        if !headers.is_object() {
            return Err(ServerError::validation_failed(
                "http_config.headers 必须为 JSON 对象",
                "`http_config.headers` must be a JSON object",
            ));
        }
    }
    if let Some(query) = obj.get("query") {
        if !query.is_object() {
            return Err(ServerError::validation_failed(
                "http_config.query 必须为 JSON 对象",
                "`http_config.query` must be a JSON object",
            ));
        }
    }
    Ok(())
}

fn render_scalar_value(
    engine: &mut TemplateEngine,
    val: &Value,
    template_ctx: &Value,
) -> Result<String, ServerError> {
    match val {
        Value::String(s) => engine
            .render_text(s, template_ctx)
            .map_err(|err| map_core_error(err, None)),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Null => Ok(String::new()),
        other => serde_json::to_string(other).map_err(|_| ServerError::internal_error()),
    }
}

/// Renders and executes an `http_call` Data Bank operation under `outbound_policy`.
pub async fn execute_http_bank_call(
    outbound_policy: Arc<dyn simmock_template::OutboundPolicy>,
    op_key: &str,
    http_config: &Value,
    capture_rules: &[CaptureRuleSpec],
    timeout_ms: u64,
    template_ctx: &Value,
) -> Result<Value, ServerError> {
    validate_http_config(http_config)?;
    let obj = http_config.as_object().ok_or_else(ServerError::internal_error)?;

    let mut engine = TemplateEngine::new();
    let expanded_ctx = engine
        .expand_context_vars(template_ctx, simmock_template::VarExpandOptions::default())
        .map_err(|err| map_core_error(err, None))?;
    let template_ctx = &expanded_ctx;
    let raw_url = obj
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(ServerError::internal_error)?;
    let rendered_url = engine
        .render_text(raw_url, template_ctx)
        .map_err(|err| map_core_error(err, None))?;

    let mut parsed_url = Url::parse(rendered_url.trim()).map_err(|_| {
        ServerError::validation_failed(
            "渲染后的目标 URL 格式无效",
            "Rendered target URL is invalid",
        )
    })?;

    if let Some(query_obj) = obj.get("query").and_then(Value::as_object) {
        let mut pairs = parsed_url.query_pairs_mut();
        for (k, v) in query_obj {
            let rendered_k = if k.contains("${") || k.contains("$${") {
                engine
                    .render_text(k, template_ctx)
                    .map_err(|err| map_core_error(err, None))?
            } else {
                k.clone()
            };
            let rendered_v = render_scalar_value(&mut engine, v, template_ctx)?;
            pairs.append_pair(&rendered_k, &rendered_v);
        }
    }

    let method_str = obj
        .get("method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("GET")
        .to_ascii_uppercase();

    let mut headers_map = BTreeMap::new();
    if let Some(hdr_obj) = obj.get("headers").and_then(Value::as_object) {
        for (k, v) in hdr_obj {
            let rendered_k = if k.contains("${") || k.contains("$${") {
                engine
                    .render_text(k, template_ctx)
                    .map_err(|err| map_core_error(err, None))?
            } else {
                k.clone()
            };
            let rendered_v = render_scalar_value(&mut engine, v, template_ctx)?;
            headers_map.insert(rendered_k, rendered_v);
        }
    }

    let body_format = obj
        .get("body_format")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let body_bytes = match obj.get("body") {
        Some(Value::String(s)) if !s.is_empty() || (body_format != "urlencoded" && body_format != "form" && body_format != "multipart") => {
            let rendered = engine
                .render_text(s, template_ctx)
                .map_err(|err| map_core_error(err, None))?;
            Some(rendered.into_bytes())
        }
        Some(structured @ (Value::Object(_) | Value::Array(_))) => {
            let rendered = engine
                .render_json(structured, template_ctx)
                .map_err(|err| map_core_error(err, None))?;
            if !headers_map
                .keys()
                .any(|k| k.eq_ignore_ascii_case("content-type"))
            {
                headers_map.insert("content-type".to_string(), "application/json".to_string());
            }
            let bytes = serde_json::to_vec(&rendered).map_err(|_| ServerError::internal_error())?;
            Some(bytes)
        }
        Some(Value::Null) | None | Some(Value::String(_)) => {
            if body_format == "urlencoded" {
                if let Some(map) = obj.get("urlencoded").and_then(Value::as_object) {
                    let mut ser = url::form_urlencoded::Serializer::new(String::new());
                    for (k, v) in map {
                        let rk = engine
                            .render_text(k, template_ctx)
                            .map_err(|err| map_core_error(err, None))?;
                        let rv = render_scalar_value(&mut engine, v, template_ctx)?;
                        ser.append_pair(&rk, &rv);
                    }
                    if !headers_map
                        .keys()
                        .any(|k| k.eq_ignore_ascii_case("content-type"))
                    {
                        headers_map.insert(
                            "content-type".to_string(),
                            "application/x-www-form-urlencoded".to_string(),
                        );
                    }
                    Some(ser.finish().into_bytes())
                } else {
                    None
                }
            } else if body_format == "form" || body_format == "multipart" {
                if let Some(fields) = obj.get("form_data").and_then(Value::as_array) {
                    let boundary = format!("----simmock-bank-{}", Uuid::new_v4().simple());
                    let mut out = String::new();
                    for item in fields {
                        let Some(fobj) = item.as_object() else {
                            continue;
                        };
                        let name = fobj.get("key").and_then(Value::as_str).unwrap_or_default();
                        if name.is_empty() {
                            continue;
                        }
                        let rv = fobj
                            .get("value")
                            .map(|v| render_scalar_value(&mut engine, v, template_ctx))
                            .transpose()?
                            .unwrap_or_default();
                        out.push_str(&format!(
                            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{rv}\r\n",
                            name.replace(['\r', '\n', '"'], "")
                        ));
                    }
                    out.push_str(&format!("--{boundary}--\r\n"));
                    if !headers_map
                        .keys()
                        .any(|k| k.eq_ignore_ascii_case("content-type"))
                    {
                        headers_map.insert(
                            "content-type".to_string(),
                            format!("multipart/form-data; boundary={boundary}"),
                        );
                    }
                    Some(out.into_bytes())
                } else {
                    None
                }
            } else {
                None
            }
        }
        Some(other) => Some(other.to_string().into_bytes()),
    };

    let mut req = RunnerHttpRequest::new(method_str, parsed_url.to_string());
    req.headers = headers_map;
    req.body = body_bytes;
    req.timeout_ms = Some(clamp_bank_timeout_ms(timeout_ms, 5_000));
    if let Some(follow) = obj.get("follow_redirects").and_then(Value::as_bool) {
        req.follow_redirects = follow;
    }

    let client = RunnerHttpClient::new(outbound_policy, OutboundCaller::RunnerStep);
    let resp = client
        .execute(req)
        .await
        .map_err(|err| map_core_error(err, None))?;

    let parsed_body = if resp.body.is_empty() {
        Value::Null
    } else if let Some(json_body) = resp.json() {
        json_body
    } else {
        Value::String(resp.body_text())
    };

    let result_json = json!({
        "status_code": resp.status,
        "final_url": resp.final_url,
        "headers": resp.headers,
        "body": parsed_body,
        "duration_ms": resp.timings.total_ms,
    });

    let mut captured_vars: Map<String, Value> = Map::new();
    for rule in capture_rules {
        if let Some(val) = evaluate_capture_rule_spec(rule, &result_json)? {
            captured_vars.insert(rule.var.clone(), val);
        }
    }

    Ok(json!({
        "operation_key": op_key,
        "op_type": "http_call",
        "status_code": resp.status,
        "final_url": resp.final_url,
        "headers": resp.headers,
        "body": parsed_body,
        "result_json": result_json,
        "captured_vars": captured_vars,
        "duration_ms": resp.timings.total_ms,
    }))
}

fn value_to_capture_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn capture_regex_single(re: &regex::Regex, text: &str) -> Option<Value> {
    re.captures(text).and_then(|caps| {
        caps.get(1)
            .or_else(|| caps.get(0))
            .map(|m| Value::String(m.as_str().to_string()))
    })
}

/// Evaluates a [`CaptureRuleSpec`] supporting JSONPath, JSONPath+regex, and regex-only rules.
pub fn evaluate_capture_rule_spec(
    rule: &CaptureRuleSpec,
    result_json: &Value,
) -> Result<Option<Value>, ServerError> {
    let re = match rule
        .regex
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(pattern) => {
            Some(compile_linear_regex(pattern).map_err(|err| map_core_error(err, None))?)
        }
        None => None,
    };

    if !rule.path.trim().is_empty() {
        let value = match eval_jsonpath(result_json, rule.path.trim())
            .map_err(|err| map_core_error(err, None))?
        {
            JsonPathResult::Present(v) => v.into_owned(),
            JsonPathResult::Absent => return Ok(None),
        };
        if let Some(re) = re.as_ref() {
            return match value {
                Value::Null => Ok(None),
                Value::Array(items) => {
                    let vals: Vec<Value> = items
                        .iter()
                        .filter_map(|item| capture_regex_single(re, &value_to_capture_text(item)))
                        .collect();
                    Ok(match vals.len() {
                        0 => None,
                        1 => vals.into_iter().next(),
                        _ => Some(Value::Array(vals)),
                    })
                }
                other => Ok(capture_regex_single(re, &value_to_capture_text(&other))),
            };
        }
        return Ok(Some(value));
    }

    let Some(re) = re else {
        return Ok(None);
    };
    const MAX_REGEX_CAPTURE_MATCHES: usize = 256;
    const MAX_CAPTURE_BYTES: usize = 65_535;
    let text = match result_json {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    };
    let mut vals: Vec<Value> = Vec::new();
    let mut approx_bytes: usize = 0;
    for caps in re.captures_iter(&text) {
        if vals.len() >= MAX_REGEX_CAPTURE_MATCHES {
            break;
        }
        let Some(m) = caps.get(1).or_else(|| caps.get(0)) else {
            continue;
        };
        let s = m.as_str().to_string();
        approx_bytes = approx_bytes.saturating_add(s.len());
        if approx_bytes > MAX_CAPTURE_BYTES + 1024 {
            break;
        }
        vals.push(Value::String(s));
    }
    Ok(match vals.len() {
        0 => None,
        1 => vals.into_iter().next(),
        _ => Some(Value::Array(vals)),
    })
}

/// Losslessly deserializes `BankHttpConfigSpec`, preserving `query`/`body_format`/`form_data`/`urlencoded`
/// and adapting legacy structured JSON `body` objects/arrays into JSON strings.
#[must_use]
pub fn deserialize_bank_http_config(raw: Value) -> Option<BankHttpConfigSpec> {
    let mut obj = match raw {
        Value::Object(m) => m,
        _ => return None,
    };
    if let Some(body_val) = obj.get("body").cloned() {
        match body_val {
            Value::Null | Value::String(_) => {}
            other => {
                let as_str = serde_json::to_string(&other).ok()?;
                obj.insert("body".to_string(), Value::String(as_str));
                obj.entry("body_format".to_string())
                    .or_insert_with(|| Value::String("json".to_string()));
            }
        }
    }
    serde_json::from_value(Value::Object(obj)).ok()
}

/// Leniently deserializes `capture_rules` preserving regex-only entries where `path` is empty/omitted.
#[must_use]
pub fn deserialize_capture_rules_preserving_regex(raw: &Value) -> Vec<CaptureRuleSpec> {
    let Some(arr) = raw.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let var = obj
            .get("var")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if var.is_empty() {
            continue;
        }
        let path = obj
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let regex = obj
            .get("regex")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if path.is_empty() && regex.is_none() {
            continue;
        }
        let target_set_slug = obj
            .get("target_set_slug")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push(CaptureRuleSpec {
            var: var.to_string(),
            path,
            regex,
            target_set_slug,
        });
    }
    out
}

fn invalid_step_spec_error(zh: impl Into<String>, en: impl Into<String>) -> ServerError {
    ServerError::new(
        StatusCode::BAD_REQUEST,
        "server.invalid_step_spec",
        zh.into(),
        en.into(),
    )
}

fn validate_single_scenario_step(spec: &ScenarioStepSpec, idx: usize) -> Result<(), ServerError> {
    if spec.id.trim().is_empty() {
        return Err(invalid_step_spec_error(
            format!("步骤 [{idx}] 缺少非空 id"),
            format!("Step [{idx}] requires a non-empty `id`"),
        ));
    }
    match spec.kind {
        ScenarioStepKind::BankOp => {
            if spec
                .operation_key
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err(invalid_step_spec_error(
                    format!("步骤 [{idx}] (bank_op) 缺少非空 operation_key"),
                    format!("Step [{idx}] (`bank_op`) requires a non-empty `operation_key`"),
                ));
            }
        }
        ScenarioStepKind::SetVar => {
            if spec
                .var_name
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err(invalid_step_spec_error(
                    format!("步骤 [{idx}] (set_var) 缺少非空 var_name"),
                    format!("Step [{idx}] (`set_var`) requires a non-empty `var_name`"),
                ));
            }
        }
        ScenarioStepKind::Delay | ScenarioStepKind::ApiCall => {}
    }
    Ok(())
}

/// In-memory step list normalizer converting legacy `{ op_id: "<uuid>" }` entries into
/// canonical [`ScenarioStepSpec`] values using `ops_by_id: op_id -> (op_key, set_slug)`.
pub fn normalize_step_list_with_ops(
    raw: &Value,
    ops_by_id: &HashMap<Uuid, (String, String)>,
) -> Result<Vec<ScenarioStepSpec>, ServerError> {
    let arr = raw.as_array().ok_or_else(|| {
        invalid_step_spec_error("步骤列表必须为 JSON 数组", "Step list must be a JSON array")
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            invalid_step_spec_error(
                format!("步骤 [{idx}] 必须为 JSON 对象"),
                format!("Step [{idx}] must be a JSON object"),
            )
        })?;
        let is_legacy_op_id = obj.contains_key("op_id")
            && obj
                .get("kind")
                .and_then(Value::as_str)
                .is_none_or(|k| k.eq_ignore_ascii_case("bank_op"));
        if is_legacy_op_id {
            let raw_id = obj
                .get("op_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let op_uuid = Uuid::parse_str(raw_id).map_err(|_| {
                invalid_step_spec_error(
                    format!("步骤 [{idx}] 的历史 op_id `{raw_id}` 不是有效 UUID"),
                    format!("Step [{idx}] legacy `op_id` `{raw_id}` is not a valid UUID"),
                )
            })?;
            let (op_key, set_slug) = ops_by_id.get(&op_uuid).ok_or_else(|| {
                invalid_step_spec_error(
                    format!("步骤 [{idx}] 引用的历史 op_id `{op_uuid}` 不存在或不属于当前项目"),
                    format!(
                        "Step [{idx}] referenced legacy `op_id` `{op_uuid}` does not exist in this project"
                    ),
                )
            })?;
            let step_id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("step_{}", idx + 1));
            out.push(ScenarioStepSpec {
                id: step_id,
                kind: ScenarioStepKind::BankOp,
                api_key: None,
                operation_key: Some(op_key.clone()),
                operation_set_slug: Some(set_slug.clone()),
                override_body: None,
                var_name: None,
                value: None,
                target_set_slug: None,
                delay_ms: None,
                extract: Vec::new(),
                assertions: Vec::new(),
            });
            continue;
        }
        let spec: ScenarioStepSpec = serde_json::from_value(item.clone()).map_err(|err| {
            invalid_step_spec_error(
                format!("步骤 [{idx}] 不符合 ScenarioStepSpec 规范：{err}"),
                format!("Step [{idx}] is not a valid `ScenarioStepSpec`: {err}"),
            )
        })?;
        validate_single_scenario_step(&spec, idx)?;
        out.push(spec);
    }
    Ok(out)
}

/// Validates and normalizes an API/example step list against PostgreSQL `simmock_bank_operations`.
pub async fn normalize_step_list(
    pool: &PgPool,
    project_id: Uuid,
    raw: &Value,
) -> Result<Value, ServerError> {
    let arr = raw.as_array().ok_or_else(|| {
        invalid_step_spec_error("步骤列表必须为 JSON 数组", "Step list must be a JSON array")
    })?;
    let mut legacy_ids = Vec::new();
    for (idx, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            invalid_step_spec_error(
                format!("步骤 [{idx}] 必须为 JSON 对象"),
                format!("Step [{idx}] must be a JSON object"),
            )
        })?;
        let is_legacy_op_id = obj.contains_key("op_id")
            && obj
                .get("kind")
                .and_then(Value::as_str)
                .is_none_or(|k| k.eq_ignore_ascii_case("bank_op"));
        if is_legacy_op_id {
            let raw_id = obj
                .get("op_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let op_uuid = Uuid::parse_str(raw_id).map_err(|_| {
                invalid_step_spec_error(
                    format!("步骤 [{idx}] 的历史 op_id `{raw_id}` 不是有效 UUID"),
                    format!("Step [{idx}] legacy `op_id` `{raw_id}` is not a valid UUID"),
                )
            })?;
            legacy_ids.push(op_uuid);
        }
    }

    let mut ops_by_id = HashMap::new();
    if !legacy_ids.is_empty() {
        let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
            r#"
            SELECT o.id, o.key, s.slug
            FROM simmock_bank_operations o
            INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
            WHERE o.project_id = $1
              AND s.owner_user_id IS NULL
              AND o.id = ANY($2)
            "#,
        )
        .bind(project_id)
        .bind(&legacy_ids)
        .fetch_all(pool)
        .await?;
        for (id, key, slug) in rows {
            ops_by_id.insert(id, (key, slug));
        }
    }

    let normalized = normalize_step_list_with_ops(raw, &ops_by_id)?;
    serde_json::to_value(normalized).map_err(|_| ServerError::internal_error())
}

/// Resolved project template context (`env` + `vars`) and redaction list for secret-tiered execution.
pub struct ResolvedContextSecrets {
    pub env_map: Map<String, Value>,
    pub vars_map: Map<String, Value>,
    pub secret_values: Vec<String>,
    pub faker_locale: String,
}

#[derive(FromRow)]
struct CtxBankVarRow {
    id: Uuid,
    set_slug: String,
    key: String,
    name: String,
    value: Option<String>,
    secrets_ciphertext: Option<String>,
    is_secret: bool,
}

#[derive(FromRow)]
struct CtxEnvRow {
    id: Uuid,
    variables_json: Value,
    secrets_ciphertext: Option<String>,
}

/// Loads project `env` and `vars` namespaces with secret-tier gating (D-07):
/// - When `allow_secrets == true`, requires project `Member+` access, injects decrypted bank & env
///   secrets into memory-only `vars_map`/`env_map`, and records every plaintext in `secret_values`
///   so callers can scrub all outputs/headers/results/SQL.
/// - When `allow_secrets == false`, only non-secret values are injected while decrypting secrets
///   solely into `secret_values` for redaction.
pub async fn resolve_context_secrets_for_principal(
    pool: &PgPool,
    master_key: &str,
    principal: &AuthPrincipal,
    project: &ProjectRecord,
    allow_secrets: bool,
    env_slug_override: Option<&str>,
) -> Result<ResolvedContextSecrets, ServerError> {
    resolve_context_secrets_inner(
        pool,
        master_key,
        principal,
        project,
        allow_secrets,
        true,
        env_slug_override,
    )
    .await
}

/// Variant of [`resolve_context_secrets_for_principal`] that omits internal `row.key` aliases
/// (used by `/api/template/preview`, which binds canonical display variable names only).
pub async fn resolve_context_secrets_for_preview(
    pool: &PgPool,
    master_key: &str,
    principal: &AuthPrincipal,
    project: &ProjectRecord,
    allow_secrets: bool,
    env_slug_override: Option<&str>,
) -> Result<ResolvedContextSecrets, ServerError> {
    resolve_context_secrets_inner(
        pool,
        master_key,
        principal,
        project,
        allow_secrets,
        false,
        env_slug_override,
    )
    .await
}

async fn resolve_context_secrets_inner(
    pool: &PgPool,
    master_key: &str,
    principal: &AuthPrincipal,
    project: &ProjectRecord,
    allow_secrets: bool,
    include_key_aliases: bool,
    env_slug_override: Option<&str>,
) -> Result<ResolvedContextSecrets, ServerError> {
    if allow_secrets {
        crate::auth::authorize_project_access(pool, principal, project, ProjectRole::Member)
            .await?;
    }

    let set_slugs: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT slug
        FROM simmock_bank_variable_sets
        WHERE project_id = $1 AND owner_user_id IS NULL
        ORDER BY is_builtin DESC, sort_order ASC, slug ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(pool)
    .await?;
    let set_slug_set: std::collections::HashSet<String> = set_slugs.iter().cloned().collect();

    let mut vars_map = Map::new();
    for slug in &set_slugs {
        vars_map.insert(slug.clone(), Value::Object(Map::new()));
    }
    vars_map
        .entry("global".to_string())
        .or_insert_with(|| Value::Object(Map::new()));

    let var_rows = sqlx::query_as::<_, CtxBankVarRow>(
        r#"
        SELECT v.id, s.slug AS set_slug, v.key, v.name, v.value, v.secrets_ciphertext, v.is_secret
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE v.project_id = $1 AND s.owner_user_id IS NULL
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC, v.created_at ASC, v.name ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(pool)
    .await?;

    let mut secret_values = Vec::new();
    for row in var_rows {
        if row.is_secret {
            if let Some(ct) = row.secrets_ciphertext.as_deref().filter(|s| !s.is_empty()) {
                let pt = decrypt_bank_secret(
                    master_key,
                    &bank_variable_aad(project.id, row.id),
                    ct,
                )?;
                secret_values.push(pt.clone());
                if allow_secrets {
                    let val = Value::String(pt);
                    if let Some(Value::Object(set_obj)) = vars_map.get_mut(&row.set_slug) {
                        set_obj.insert(row.name.clone(), val.clone());
                        if include_key_aliases {
                            set_obj.insert(row.key.clone(), val.clone());
                        }
                    }
                    if row.set_slug == "global" {
                        if !set_slug_set.contains(&row.name) {
                            vars_map.insert(row.name, val.clone());
                        }
                        if include_key_aliases && !set_slug_set.contains(&row.key) {
                            vars_map.insert(row.key, val);
                        }
                    }
                }
            }
            continue;
        }
        let val = Value::String(row.value.unwrap_or_default());
        if let Some(Value::Object(set_obj)) = vars_map.get_mut(&row.set_slug) {
            set_obj.insert(row.name.clone(), val.clone());
            // Only callers requesting key aliases (bank execution) bind internal `key` names.
            if include_key_aliases {
                set_obj.insert(row.key.clone(), val.clone());
            }
        }
        if row.set_slug == "global" {
            if !set_slug_set.contains(&row.name) {
                vars_map.insert(row.name, val.clone());
            }
            if include_key_aliases && !set_slug_set.contains(&row.key) {
                vars_map.insert(row.key, val);
            }
        }
    }

    let env_row_opt = if let Some(slug) = env_slug_override.map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query_as::<_, CtxEnvRow>(
            r#"
            SELECT id, variables_json, secrets_ciphertext
            FROM simmock_environments
            WHERE project_id = $1 AND slug = $2
            LIMIT 1
            "#,
        )
        .bind(project.id)
        .bind(slug)
        .fetch_optional(pool)
        .await?
    } else {
        sqlx::query_as::<_, CtxEnvRow>(
            r#"
            SELECT id, variables_json, secrets_ciphertext
            FROM simmock_environments
            WHERE project_id = $1
            ORDER BY is_default DESC, CASE WHEN scope = 'server' THEN 0 ELSE 1 END ASC, created_at ASC
            LIMIT 1
            "#,
        )
        .bind(project.id)
        .fetch_optional(pool)
        .await?
    };

    let mut env_btree = BTreeMap::new();
    if let Some(env_row) = env_row_opt {
        crate::gateway::extract_non_secret_env_vars(&env_row.variables_json, &mut env_btree);
        if let Some(ct) = env_row
            .secrets_ciphertext
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            if let Ok(sec_map) = crate::routers::environments::decrypt_env_secrets_map(
                master_key,
                project.id,
                env_row.id,
                Some(ct),
            ) {
                for (k, v) in sec_map {
                    if !v.is_empty() {
                        secret_values.push(v.clone());
                    }
                    if allow_secrets {
                        env_btree.insert(k, Value::String(v));
                    }
                }
            }
        }
    }

    Ok(ResolvedContextSecrets {
        env_map: env_btree.into_iter().collect(),
        vars_map,
        secret_values,
        faker_locale: project.faker_locale.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn execute_http_bank_call_renders_dynamic_keys_and_expands_vars() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.expect("read");
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
            socket.write_all(resp.as_bytes()).await.expect("write");
            req_text
        });

        let policy: Arc<dyn simmock_template::OutboundPolicy> =
            Arc::new(simmock_template::DesktopLocalPolicy::new());
        let http_cfg = json!({
            "method": "GET",
            "url": format!("http://{addr}/echo"),
            "query": { "${vars.global.qkey}": "${vars.global.qval}" },
            "headers": { "${vars.global.hkey}": "${vars.global.derived}" }
        });
        let template_ctx = json!({
            "vars": {
                "global": {
                    "qkey": "dyn_q",
                    "qval": "42",
                    "hkey": "x-dyn-header",
                    "base": "tok",
                    "derived": "${vars.global.base}-expanded"
                }
            }
        });

        let res = execute_http_bank_call(
            policy,
            "dyn_test",
            &http_cfg,
            &[],
            5_000,
            &template_ctx,
        )
        .await
        .expect("http bank call should succeed");
        assert_eq!(res["status_code"], json!(200));

        let raw_req = server.await.expect("server task").to_ascii_lowercase();
        assert!(raw_req.contains("dyn_q=42"), "raw request missing dynamic query key: {raw_req}");
        assert!(
            raw_req.contains("x-dyn-header: tok-expanded"),
            "raw request missing dynamic header key/expanded value: {raw_req}"
        );
    }

    #[tokio::test]
    async fn execute_http_bank_call_rejects_var_cycle_with_400() {
        let policy: Arc<dyn simmock_template::OutboundPolicy> =
            Arc::new(simmock_template::DesktopLocalPolicy::new());
        let http_cfg = json!({
            "method": "GET",
            "url": "https://example.com/ping"
        });
        let cyclic_ctx = json!({
            "vars": {
                "global": {
                    "a": "${vars.global.b}",
                    "b": "${vars.global.a}"
                }
            }
        });
        let err = execute_http_bank_call(policy, "cyc", &http_cfg, &[], 5_000, &cyclic_ctx)
            .await
            .expect_err("cyclic vars must fail");
        assert_eq!(err.code, "template.var_cycle_detected");
        assert!(err.status.is_client_error());
    }
}
