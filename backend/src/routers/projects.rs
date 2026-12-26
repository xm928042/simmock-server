use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, QueryBuilder};
use url::Url;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, validate_project_code, ProjectRecord, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    deserialize_double_option, escape_like_pattern, extract_uuid_prefix_filter, push_uuid_filter,
    unique_violation_constraint, validate_max_chars, RequestContext,
};

#[derive(Debug, Clone, Serialize, FromRow)]
struct ProjectListItem {
    id: Uuid,
    code: String,
    name: String,
    description: String,
    faker_locale: String,
    base_path: String,
    default_port: i32,
    global_headers: Value,
    cors_origins: Option<Value>,
    upstream_proxy: Option<Value>,
    default_datasource_id: Option<Uuid>,
    owner_id: Uuid,
    is_public: bool,
    is_disabled: bool,
    record_misses: bool,
    log_retention_days: Option<i32>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    my_role: String,
}

#[derive(Debug, Deserialize)]
struct CreateProjectRequest {
    code: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    faker_locale: Option<String>,
    #[serde(default)]
    base_path: Option<String>,
    #[serde(default)]
    default_port: Option<i32>,
    #[serde(default)]
    is_public: Option<bool>,
    #[serde(default)]
    record_misses: Option<bool>,
    #[serde(default)]
    log_retention_days: Option<i32>,
    #[serde(default)]
    global_headers: Option<Value>,
    #[serde(default)]
    cors_origins: Option<Value>,
    #[serde(default)]
    upstream_proxy: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct PatchProjectRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    faker_locale: Option<String>,
    #[serde(default)]
    base_path: Option<String>,
    #[serde(default)]
    default_port: Option<i32>,
    #[serde(default)]
    is_public: Option<bool>,
    #[serde(default)]
    is_disabled: Option<bool>,
    #[serde(default)]
    record_misses: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    log_retention_days: Option<Option<i32>>,
    #[serde(default)]
    global_headers: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    cors_origins: Option<Option<Value>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    upstream_proxy: Option<Option<Value>>,
}

pub(crate) fn project_audit_snapshot(rec: &ProjectRecord) -> Value {
    json!({
        "id": rec.id,
        "code": rec.code,
        "name": rec.name,
        "description": rec.description,
        "faker_locale": rec.faker_locale,
        "base_path": rec.base_path,
        "default_port": rec.default_port,
        "global_headers": rec.global_headers,
        "cors_origins": rec.cors_origins,
        "upstream_proxy": rec.upstream_proxy,
        "default_datasource_id": rec.default_datasource_id,
        "owner_id": rec.owner_id,
        "is_public": rec.is_public,
        "is_disabled": rec.is_disabled,
        "record_misses": rec.record_misses,
        "log_retention_days": rec.log_retention_days
    })
}

fn validate_default_port(port: i32) -> Result<(), ServerError> {
    if !(1..=65535).contains(&port) {
        return Err(ServerError::validation_failed(
            "默认端口 default_port 必须在 1 到 65535 之间",
            "Project `default_port` must be between 1 and 65535",
        ));
    }
    Ok(())
}

fn validate_log_retention_days(days: i32) -> Result<(), ServerError> {
    if days <= 0 {
        return Err(ServerError::validation_failed(
            "日志保留天数 log_retention_days 必须大于 0",
            "Project `log_retention_days` must be greater than 0",
        ));
    }
    Ok(())
}

fn validate_global_headers(val: &Value) -> Result<(), ServerError> {
    if !val.is_object() {
        return Err(ServerError::validation_failed(
            "global_headers 必须为 JSON 对象",
            "Project `global_headers` must be a JSON object",
        ));
    }
    Ok(())
}

fn validate_cors_origins(val: &Value) -> Result<(), ServerError> {
    let arr = val.as_array().ok_or_else(|| {
        ServerError::validation_failed(
            "cors_origins 必须为字符串数组",
            "Project `cors_origins` must be an array of origin strings",
        )
    })?;
    for item in arr {
        let origin = item.as_str().ok_or_else(|| {
            ServerError::validation_failed(
                "cors_origins 中的每一项必须为字符串",
                "Each entry in `cors_origins` must be a string",
            )
        })?;
        let trimmed = origin.trim();
        if trimmed.is_empty() {
            return Err(ServerError::validation_failed(
                "cors_origins 不允许包含空字符串",
                "Project `cors_origins` must not contain empty strings",
            ));
        }
        if trimmed == "*" {
            return Err(ServerError::validation_failed(
                "出于安全策略，cors_origins 禁止使用通配符 `*`",
                "Wildcard `*` is not allowed in `cors_origins`",
            ));
        }
    }
    Ok(())
}

fn validate_upstream_proxy(val: &Value) -> Result<(), ServerError> {
    let obj = val.as_object().ok_or_else(|| {
        ServerError::validation_failed(
            "upstream_proxy 必须为 JSON 对象",
            "Project `upstream_proxy` must be a JSON object",
        )
    })?;

    let enabled = match obj.get("enabled") {
        Some(v) => v.as_bool().ok_or_else(|| {
            ServerError::validation_failed(
                "upstream_proxy.enabled 必须为布尔值",
                "`upstream_proxy.enabled` must be a boolean",
            )
        })?,
        None => false,
    };

    if let Some(rec) = obj.get("record_misses").or_else(|| obj.get("record_on_miss")) {
        if !rec.is_null() && !rec.is_boolean() {
            return Err(ServerError::validation_failed(
                "upstream_proxy.record_misses 必须为布尔值",
                "`upstream_proxy.record_misses` must be a boolean",
            ));
        }
    }

    let has_base_url = match obj.get("base_url") {
        Some(v) if !v.is_null() => {
            let raw = v.as_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "upstream_proxy.base_url 必须为字符串",
                    "`upstream_proxy.base_url` must be a string",
                )
            })?;
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                validate_max_chars(trimmed, 2048, "upstream_proxy.base_url", "upstream_proxy.base_url")?;
                let parsed = Url::parse(trimmed).map_err(|_| {
                    ServerError::validation_failed(
                        "upstream_proxy.base_url 格式无效",
                        "`upstream_proxy.base_url` is not a valid URL",
                    )
                })?;
                if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
                    return Err(ServerError::validation_failed(
                        "upstream_proxy.base_url 必须使用包含主机名的 http 或 https 协议",
                        "`upstream_proxy.base_url` must use http or https with a valid host",
                    ));
                }
                if !parsed.username().is_empty()
                    || parsed.password().is_some()
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                {
                    return Err(ServerError::validation_failed(
                        "upstream_proxy.base_url 不允许包含用户名密码、查询参数或片段",
                        "`upstream_proxy.base_url` must not contain userinfo, query parameters, or fragments",
                    ));
                }
                true
            } else {
                false
            }
        }
        _ => false,
    };

    let has_env_slug = match obj.get("target_env_slug") {
        Some(v) if !v.is_null() => {
            let raw = v.as_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "upstream_proxy.target_env_slug 必须为字符串",
                    "`upstream_proxy.target_env_slug` must be a string",
                )
            })?;
            let trimmed = raw.trim();
            validate_max_chars(
                trimmed,
                64,
                "upstream_proxy.target_env_slug",
                "upstream_proxy.target_env_slug",
            )?;
            !trimmed.is_empty()
        }
        _ => false,
    };

    if enabled && !has_base_url && !has_env_slug {
        return Err(ServerError::validation_failed(
            "开启 upstream_proxy 时必须提供 base_url 或 target_env_slug",
            "Enabling `upstream_proxy` requires `base_url` or `target_env_slug`",
        ));
    }
    Ok(())
}

/// `GET /api/projects` — lists projects accessible to the authenticated JWT user.
pub async fn list_projects(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;

    let (page, page_size, offset) = ctx.pagination()?;
    let q_raw = ctx
        .query_param("q")
        .or_else(|| ctx.query_param("search"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let q_id_filter = q_raw.as_deref().and_then(extract_uuid_prefix_filter);
    let q_filter = q_raw.map(|s| format!("%{}%", escape_like_pattern(&s)));

    let view_filter = match ctx.query_param("view") {
        Some(raw) if !raw.trim().is_empty() => match raw.trim().to_ascii_lowercase().as_str() {
            "mine" => Some("mine"),
            "joined" => Some("joined"),
            "public" => Some("public"),
            "all" => None,
            _ => {
                return Err(ServerError::validation_failed(
                    "参数 view 必须为 mine、joined、public 或 all",
                    "Query parameter `view` must be one of: mine, joined, public, all",
                ));
            }
        },
        _ => None,
    };

    let mut count_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT COUNT(*)
        FROM simmock_projects p
        LEFT JOIN simmock_project_members m
            ON m.project_id = p.id AND m.user_id = 
        "#,
    );
    count_qb.push_bind(user.user_id);
    count_qb.push(" WHERE 1=1");
    if !user.is_super_admin {
        count_qb.push(" AND (m.user_id IS NOT NULL OR (p.is_public = TRUE AND p.is_disabled = FALSE))");
    }
    match view_filter {
        Some("mine") => {
            count_qb.push(" AND p.owner_id = ");
            count_qb.push_bind(user.user_id);
        }
        Some("joined") => {
            count_qb.push(" AND m.user_id IS NOT NULL AND p.owner_id <> ");
            count_qb.push_bind(user.user_id);
        }
        Some("public") => {
            count_qb.push(" AND p.is_public = TRUE");
        }
        _ => {}
    }
    if let Some(ref pattern) = q_filter {
        count_qb.push(" AND (p.code ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\' OR p.name ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\'");
        if let Some(ref uf) = q_id_filter {
            count_qb.push(" OR");
            push_uuid_filter(&mut count_qb, "p.id", uf);
        }
        count_qb.push(")");
    }

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            p.id, p.code, p.name, p.description, p.faker_locale, p.base_path, p.default_port,
            p.global_headers, p.cors_origins, p.upstream_proxy, p.default_datasource_id,
            p.owner_id, p.is_public, p.is_disabled, p.record_misses, p.log_retention_days,
            p.created_at, p.updated_at,
        "#,
    );
    if user.is_super_admin {
        list_qb.push(" COALESCE(m.role, 'owner') AS my_role");
    } else {
        list_qb.push(" COALESCE(m.role, 'viewer') AS my_role");
    }
    list_qb.push(
        r#"
        FROM simmock_projects p
        LEFT JOIN simmock_project_members m
            ON m.project_id = p.id AND m.user_id = 
        "#,
    );
    list_qb.push_bind(user.user_id);
    list_qb.push(" WHERE 1=1");
    if !user.is_super_admin {
        list_qb.push(" AND (m.user_id IS NOT NULL OR (p.is_public = TRUE AND p.is_disabled = FALSE))");
    }
    match view_filter {
        Some("mine") => {
            list_qb.push(" AND p.owner_id = ");
            list_qb.push_bind(user.user_id);
        }
        Some("joined") => {
            list_qb.push(" AND m.user_id IS NOT NULL AND p.owner_id <> ");
            list_qb.push_bind(user.user_id);
        }
        Some("public") => {
            list_qb.push(" AND p.is_public = TRUE");
        }
        _ => {}
    }
    if let Some(ref pattern) = q_filter {
        list_qb.push(" AND (p.code ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\' OR p.name ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\'");
        if let Some(ref uf) = q_id_filter {
            list_qb.push(" OR");
            push_uuid_filter(&mut list_qb, "p.id", uf);
        }
        list_qb.push(")");
    }
    list_qb.push(" ORDER BY p.created_at DESC, p.id ASC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let items = list_qb
        .build_query_as::<ProjectListItem>()
        .fetch_all(&ctx.state.pool)
        .await?;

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

/// `POST /api/projects` — creates a project and grants the creator `owner` membership in one transaction.
pub async fn create_project(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let user = principal.require_user()?;

    let body: CreateProjectRequest = ctx.parse_json()?;
    let code = body.code.trim().to_string();
    validate_project_code(&code)?;

    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(ServerError::validation_failed(
            "项目名称不能为空",
            "Project name must not be empty",
        ));
    }
    validate_max_chars(&name, 120, "项目名称", "name")?;

    let description = body.description.unwrap_or_default();
    let faker_locale = body
        .faker_locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("zh_CN")
        .to_string();
    validate_max_chars(&faker_locale, 16, "Faker 语言区域", "faker_locale")?;

    let base_path = body.base_path.unwrap_or_default().trim().to_string();
    validate_max_chars(&base_path, 255, "基础路径", "base_path")?;

    let default_port = body.default_port.unwrap_or(8080);
    validate_default_port(default_port)?;

    if let Some(days) = body.log_retention_days {
        validate_log_retention_days(days)?;
    }

    let global_headers = body.global_headers.unwrap_or_else(|| json!({}));
    validate_global_headers(&global_headers)?;

    if let Some(ref cors) = body.cors_origins {
        if !cors.is_null() {
            validate_cors_origins(cors)?;
        }
    }
    let cors_origins = body.cors_origins.filter(|v| !v.is_null());

    if let Some(ref proxy) = body.upstream_proxy {
        if !proxy.is_null() {
            validate_upstream_proxy(proxy)?;
        }
    }
    let upstream_proxy = body.upstream_proxy.filter(|v| !v.is_null());

    let is_public = body.is_public.unwrap_or(false);
    let record_misses = body.record_misses.unwrap_or(false);

    let mut tx = ctx.state.pool.begin().await?;
    let insert_res = sqlx::query_as::<_, ProjectRecord>(
        r#"
        INSERT INTO simmock_projects (
            code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, owner_id, is_public, record_misses, log_retention_days
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
        RETURNING
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        "#,
    )
    .bind(&code)
    .bind(&name)
    .bind(&description)
    .bind(&faker_locale)
    .bind(&base_path)
    .bind(default_port)
    .bind(&global_headers)
    .bind(&cors_origins)
    .bind(&upstream_proxy)
    .bind(user.user_id)
    .bind(is_public)
    .bind(record_misses)
    .bind(body.log_retention_days)
    .fetch_one(&mut *tx)
    .await;

    let project = match insert_res {
        Ok(p) => p,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::project_code_exists());
            }
            return Err(ServerError::from(err));
        }
    };

    sqlx::query(
        "INSERT INTO simmock_project_members (project_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(project.id)
    .bind(user.user_id)
    .execute(&mut *tx)
    .await?;

    crate::bank::ensure_project_global_set(&mut tx, project.id).await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "project.create", "project")
            .with_project_id(Some(project.id))
            .with_target_id(project.id.to_string())
            .with_detail(json!({
                "code": project.code,
                "name": project.name,
                "is_public": project.is_public
            }))
            .with_snapshot_after(Some(project_audit_snapshot(&project)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({
            "project": project,
            "my_role": "owner"
        }),
    ))
}

/// `GET /api/projects/{project_ref}` — resolves UUID or `code` and enforces `Viewer+` / `smp_` read access.
pub async fn get_project(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "project": access.project,
            "effective_role": access.effective_role.as_str()
        }),
    ))
}

/// `PATCH /api/projects/{project_ref}` — `Admin+` JWT only project settings update.
pub async fn patch_project(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let body: PatchProjectRequest = ctx.parse_json()?;

    let validated_name = match body.name {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "项目名称不能为空",
                    "Project name must not be empty",
                ));
            }
            validate_max_chars(&trimmed, 120, "项目名称", "name")?;
            Some(trimmed)
        }
        None => None,
    };

    let validated_faker_locale = match body.faker_locale {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(ServerError::validation_failed(
                    "Faker 语言区域不能为空",
                    "Project `faker_locale` must not be empty",
                ));
            }
            validate_max_chars(&trimmed, 16, "Faker 语言区域", "faker_locale")?;
            Some(trimmed)
        }
        None => None,
    };

    let validated_base_path = match body.base_path {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            validate_max_chars(&trimmed, 255, "基础路径", "base_path")?;
            Some(trimmed)
        }
        None => None,
    };

    if let Some(port) = body.default_port {
        validate_default_port(port)?;
    }

    if let Some(Some(days)) = body.log_retention_days {
        validate_log_retention_days(days)?;
    }

    if let Some(ref val) = body.global_headers {
        validate_global_headers(val)?;
    }

    let validated_cors_origins = match body.cors_origins {
        Some(Some(val)) => {
            if val.is_null() {
                Some(None)
            } else {
                validate_cors_origins(&val)?;
                Some(Some(val))
            }
        }
        Some(None) => Some(None),
        None => None,
    };

    let validated_upstream_proxy = match body.upstream_proxy {
        Some(Some(val)) => {
            if val.is_null() {
                Some(None)
            } else {
                validate_upstream_proxy(&val)?;
                Some(Some(val))
            }
        }
        Some(None) => Some(None),
        None => None,
    };

    let mut tx = ctx.state.pool.begin().await?;
    // Re-read the project row under `FOR UPDATE` so concurrent partial updates never clobber fields.
    let locked_project = sqlx::query_as::<_, ProjectRecord>(
        r#"
        SELECT
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        FROM simmock_projects
        WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;

    let name = validated_name.unwrap_or_else(|| locked_project.name.clone());
    let description = body.description.unwrap_or_else(|| locked_project.description.clone());
    let faker_locale = validated_faker_locale.unwrap_or_else(|| locked_project.faker_locale.clone());
    let base_path = validated_base_path.unwrap_or_else(|| locked_project.base_path.clone());
    let default_port = body.default_port.unwrap_or(locked_project.default_port);
    let log_retention_days = match body.log_retention_days {
        Some(v) => v,
        None => locked_project.log_retention_days,
    };
    let global_headers = body
        .global_headers
        .unwrap_or_else(|| locked_project.global_headers.clone());
    let cors_origins = validated_cors_origins.unwrap_or_else(|| locked_project.cors_origins.clone());
    let upstream_proxy =
        validated_upstream_proxy.unwrap_or_else(|| locked_project.upstream_proxy.clone());
    let is_public = body.is_public.unwrap_or(locked_project.is_public);
    let is_disabled = body.is_disabled.unwrap_or(locked_project.is_disabled);
    if (is_public != locked_project.is_public || is_disabled != locked_project.is_disabled)
        && !access.effective_role.has_at_least(ProjectRole::Owner)
    {
        return Err(ServerError::forbidden(
            "仅项目负责人（Owner）或超级管理员可以修改公开可见性或禁用状态",
            "Only project owners or super administrators can modify `is_public` or `is_disabled`",
        ));
    }
    let record_misses = body.record_misses.unwrap_or(locked_project.record_misses);
    let updated = sqlx::query_as::<_, ProjectRecord>(
        r#"
        UPDATE simmock_projects
        SET
            name = $1,
            description = $2,
            faker_locale = $3,
            base_path = $4,
            default_port = $5,
            is_public = $6,
            is_disabled = $7,
            record_misses = $8,
            log_retention_days = $9,
            global_headers = $10,
            cors_origins = $11,
            upstream_proxy = $12,
            updated_at = NOW()
        WHERE id = $13
        RETURNING
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        "#,
    )
    .bind(&name)
    .bind(&description)
    .bind(&faker_locale)
    .bind(&base_path)
    .bind(default_port)
    .bind(is_public)
    .bind(is_disabled)
    .bind(record_misses)
    .bind(log_retention_days)
    .bind(&global_headers)
    .bind(&cors_origins)
    .bind(&upstream_proxy)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "project.update", "project")
            .with_project_id(Some(updated.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "code": updated.code,
                "name": updated.name,
                "is_public": updated.is_public,
                "is_disabled": updated.is_disabled,
                "default_port": updated.default_port
            }))
            .with_snapshots(
                Some(project_audit_snapshot(&locked_project)),
                Some(project_audit_snapshot(&updated)),
            )
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(updated.id).await;

    Ok(json_response(StatusCode::OK, &json!({ "project": updated })))
}

/// `DELETE /api/projects/{project_ref}` — `Owner` or `super_admin` JWT only project deletion.
pub async fn delete_project(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Owner).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let before_project = sqlx::query_as::<_, ProjectRecord>(
        r#"
        SELECT
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        FROM simmock_projects
        WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;

    let deleted_id = before_project.id;
    let candidate_object_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT object_id FROM (
            SELECT object_id FROM simmock_assets WHERE project_id = $1 AND object_id IS NOT NULL
            UNION ALL
            SELECT ci.storage_object_id AS object_id
            FROM simmock_comment_images ci
            INNER JOIN simmock_comments c ON c.id = ci.comment_id
            WHERE c.project_id = $1
        ) objs
        "#,
    )
    .bind(deleted_id)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM simmock_projects WHERE id = $1")
        .bind(deleted_id)
        .execute(&mut *tx)
        .await?;

    let mut physical_cleanups = Vec::new();
    for oid in candidate_object_ids {
        if let Some(removed) =
            crate::storage::delete_unreferenced_storage_object_in_tx(&mut tx, oid).await?
        {
            physical_cleanups.push(removed);
        }
    }

    // Record after deleting with `project_id = None` (consistent with `ON DELETE SET NULL`)
    // so the audit trail survives project deletion without FK conflicts.
    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "project.delete", "project")
            .with_project_id(None)
            .with_target_id(deleted_id.to_string())
            .with_detail(json!({
                "deleted_project_id": deleted_id,
                "code": before_project.code,
                "name": before_project.name
            }))
            .with_snapshot_before(Some(project_audit_snapshot(&before_project)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    for (source, storage_key) in physical_cleanups {
        crate::storage::delete_physical_object_best_effort(
            &ctx.state,
            &source,
            storage_key.as_deref(),
        )
        .await;
    }

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_project_id": deleted_id
        }),
    ))
}
