use bytes::Bytes;
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::Deserialize;
use serde_json::json;
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::crypto;
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    deserialize_double_option, escape_like_pattern, extract_uuid_prefix_filter,
    is_foreign_key_violation, parse_uuid_param, push_uuid_filter, unique_violation_constraint,
    validate_max_chars, validate_password, validate_username, RequestContext, UserPublic,
};

/// Fixed advisory lock key serializing `super_admin` enable/role governance mutations.
const SUPER_ADMIN_GOVERNANCE_LOCK_KEY: i64 = 0x534D_5553_4552_0001;

#[derive(Debug, Deserialize)]
struct CreateUserRequest {
    username: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    is_super_admin: Option<bool>,
    #[serde(default)]
    must_change_password: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PatchUserRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    display_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    email: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    locale: Option<Option<String>>,
    #[serde(default)]
    is_disabled: Option<bool>,
    #[serde(default)]
    is_super_admin: Option<bool>,
    #[serde(default)]
    must_change_password: Option<bool>,
    #[serde(default)]
    password: Option<String>,
}

#[derive(Debug, FromRow)]
struct LockedUserRow {
    id: Uuid,
    username: String,
    display_name: Option<String>,
    email: Option<String>,
    locale: Option<String>,
    is_super_admin: bool,
    is_disabled: bool,
    must_change_password: bool,
    token_version: i32,
}

/// `GET /api/users` — `super_admin` only paginated user search (`pg_trgm` ILIKE on `username`/`display_name`).
pub async fn list_users(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let (page, page_size, offset) = ctx.pagination()?;
    let q_raw = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let q_id_filter = q_raw.as_deref().and_then(extract_uuid_prefix_filter);
    let q_filter = q_raw.map(|s| format!("%{}%", escape_like_pattern(&s)));

    let is_super_admin_filter = match ctx.query_param("is_super_admin") {
        Some(raw) if !raw.trim().is_empty() => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => {
                return Err(ServerError::validation_failed(
                    "参数 is_super_admin 必须为布尔值（true 或 false）",
                    "Query parameter `is_super_admin` must be a boolean (true or false)",
                ));
            }
        },
        _ => None,
    };

    let is_disabled_filter = match ctx.query_param("is_disabled") {
        Some(raw) if !raw.trim().is_empty() => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => {
                return Err(ServerError::validation_failed(
                    "参数 is_disabled 必须为布尔值（true 或 false）",
                    "Query parameter `is_disabled` must be a boolean (true or false)",
                ));
            }
        },
        _ => None,
    };

    let mut count_qb: QueryBuilder<'_, Postgres> =
        QueryBuilder::new("SELECT COUNT(*) FROM simmock_users WHERE 1=1");
    if let Some(ref pattern) = q_filter {
        count_qb.push(" AND (username ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\' OR COALESCE(display_name, '') ILIKE ");
        count_qb.push_bind(pattern);
        count_qb.push(" ESCAPE '\\'");
        if let Some(ref uf) = q_id_filter {
            count_qb.push(" OR");
            push_uuid_filter(&mut count_qb, "id", uf);
        }
        count_qb.push(")");
    }
    if let Some(is_sa) = is_super_admin_filter {
        count_qb.push(" AND is_super_admin = ");
        count_qb.push_bind(is_sa);
    }
    if let Some(is_dis) = is_disabled_filter {
        count_qb.push(" AND is_disabled = ");
        count_qb.push_bind(is_dis);
    }

    let total: i64 = count_qb
        .build_query_scalar()
        .fetch_one(&ctx.state.pool)
        .await?;

    let mut list_qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, username, display_name, email, avatar_object_id, locale,
            is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        FROM simmock_users
        WHERE 1=1
        "#,
    );
    if let Some(ref pattern) = q_filter {
        list_qb.push(" AND (username ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\' OR COALESCE(display_name, '') ILIKE ");
        list_qb.push_bind(pattern);
        list_qb.push(" ESCAPE '\\'");
        if let Some(ref uf) = q_id_filter {
            list_qb.push(" OR");
            push_uuid_filter(&mut list_qb, "id", uf);
        }
        list_qb.push(")");
    }
    if let Some(is_sa) = is_super_admin_filter {
        list_qb.push(" AND is_super_admin = ");
        list_qb.push_bind(is_sa);
    }
    if let Some(is_dis) = is_disabled_filter {
        list_qb.push(" AND is_disabled = ");
        list_qb.push_bind(is_dis);
    }
    list_qb.push(" ORDER BY created_at DESC, id ASC LIMIT ");
    list_qb.push_bind(page_size);
    list_qb.push(" OFFSET ");
    list_qb.push_bind(offset);

    let items = list_qb
        .build_query_as::<UserPublic>()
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

/// `POST /api/users` — `super_admin` only user creation.
pub async fn create_user(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let body: CreateUserRequest = ctx.parse_json()?;
    let username = validate_username(&body.username)?;
    validate_password(&body.password)?;

    let display_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref dn) = display_name {
        validate_max_chars(dn, 120, "显示名称", "display_name")?;
    }

    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref em) = email {
        validate_max_chars(em, 255, "邮箱", "email")?;
    }

    let locale = body
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref loc) = locale {
        validate_max_chars(loc, 16, "语言区域", "locale")?;
    }

    let is_super_admin = body.is_super_admin.unwrap_or(false);
    let must_change_password = body.must_change_password.unwrap_or(false);
    let password_hash = crypto::hash_password(&body.password)?;

    let mut tx = ctx.state.pool.begin().await?;
    let insert_res = sqlx::query_as::<_, UserPublic>(
        r#"
        INSERT INTO simmock_users (
            username, password_hash, display_name, email, locale,
            is_super_admin, must_change_password
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING
            id, username, display_name, email, avatar_object_id, locale,
            is_super_admin, is_disabled, must_change_password, token_version,
            created_at, updated_at
        "#,
    )
    .bind(&username)
    .bind(&password_hash)
    .bind(&display_name)
    .bind(&email)
    .bind(&locale)
    .bind(is_super_admin)
    .bind(must_change_password)
    .fetch_one(&mut *tx)
    .await;

    let created = match insert_res {
        Ok(u) => u,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::username_exists());
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "user.create", "user")
            .with_target_id(created.id.to_string())
            .with_detail(json!({
                "username": created.username,
                "is_super_admin": created.is_super_admin
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(StatusCode::CREATED, &json!({ "user": created })))
}

/// `PATCH /api/users/{user_id}` — `super_admin` only user profile/role/status update & password reset.
pub async fn patch_user(
    ctx: &RequestContext,
    raw_user_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _admin = principal.require_super_admin()?;

    let target_user_id = parse_uuid_param(raw_user_id, "用户 ID", "user_id")?;
    let body: PatchUserRequest = ctx.parse_json()?;

    let new_password_hash = match body.password {
        Some(ref raw_pw) => {
            validate_password(raw_pw)?;
            Some(crypto::hash_password(raw_pw)?)
        }
        None => None,
    };

    let mut tx = ctx.state.pool.begin().await?;
    if body.is_super_admin.is_some() || body.is_disabled.is_some() {
        // Serialize governance transitions first so concurrent mutations of the last two
        // active super_admins cannot acquire row locks in opposite order (AB-BA deadlock).
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(SUPER_ADMIN_GOVERNANCE_LOCK_KEY)
            .execute(&mut *tx)
            .await?;
    }
    let existing = sqlx::query_as::<_, LockedUserRow>(
        r#"
        SELECT
            id, username, display_name, email, locale,
            is_super_admin, is_disabled, must_change_password, token_version
        FROM simmock_users
        WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("用户不存在", "User not found"))?;

    let display_name = match body.display_name {
        Some(Some(raw)) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                validate_max_chars(&trimmed, 120, "显示名称", "display_name")?;
                Some(trimmed)
            }
        }
        Some(None) => None,
        None => existing.display_name.clone(),
    };

    let email = match body.email {
        Some(Some(raw)) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                validate_max_chars(&trimmed, 255, "邮箱", "email")?;
                Some(trimmed)
            }
        }
        Some(None) => None,
        None => existing.email.clone(),
    };

    let locale = match body.locale {
        Some(Some(raw)) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                validate_max_chars(&trimmed, 16, "语言区域", "locale")?;
                Some(trimmed)
            }
        }
        Some(None) => None,
        None => existing.locale.clone(),
    };

    let new_is_super_admin = body.is_super_admin.unwrap_or(existing.is_super_admin);
    let new_is_disabled = body.is_disabled.unwrap_or(existing.is_disabled);
    let new_must_change_password = body
        .must_change_password
        .unwrap_or(existing.must_change_password);

    // Protect the last active super_admin from being disabled or demoted.
    if existing.is_super_admin
        && !existing.is_disabled
        && (!new_is_super_admin || new_is_disabled)
    {
        let other_active_super_admins: Vec<Uuid> = sqlx::query_scalar(
            r#"
            SELECT id
            FROM simmock_users
            WHERE is_super_admin = TRUE AND is_disabled = FALSE AND id <> $1
            FOR UPDATE
            "#,
        )
        .bind(existing.id)
        .fetch_all(&mut *tx)
        .await?;

        if other_active_super_admins.is_empty() {
            return Err(ServerError::conflict(
                "不能禁用或降级系统最后一个活跃超级管理员",
                "Cannot disable or demote the last active super administrator",
            ));
        }
    }

    let bump_token_version = new_password_hash.is_some() || (!existing.is_disabled && new_is_disabled);
    let new_token_version = if bump_token_version {
        existing.token_version.saturating_add(1)
    } else {
        existing.token_version
    };

    let updated = if let Some(ref pw_hash) = new_password_hash {
        sqlx::query_as::<_, UserPublic>(
            r#"
            UPDATE simmock_users
            SET
                display_name = $1,
                email = $2,
                locale = $3,
                is_disabled = $4,
                is_super_admin = $5,
                must_change_password = $6,
                password_hash = $7,
                token_version = $8,
                updated_at = NOW()
            WHERE id = $9
            RETURNING
                id, username, display_name, email, avatar_object_id, locale,
                is_super_admin, is_disabled, must_change_password, token_version,
                created_at, updated_at
            "#,
        )
        .bind(&display_name)
        .bind(&email)
        .bind(&locale)
        .bind(new_is_disabled)
        .bind(new_is_super_admin)
        .bind(new_must_change_password)
        .bind(pw_hash)
        .bind(new_token_version)
        .bind(existing.id)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, UserPublic>(
            r#"
            UPDATE simmock_users
            SET
                display_name = $1,
                email = $2,
                locale = $3,
                is_disabled = $4,
                is_super_admin = $5,
                must_change_password = $6,
                token_version = $7,
                updated_at = NOW()
            WHERE id = $8
            RETURNING
                id, username, display_name, email, avatar_object_id, locale,
                is_super_admin, is_disabled, must_change_password, token_version,
                created_at, updated_at
            "#,
        )
        .bind(&display_name)
        .bind(&email)
        .bind(&locale)
        .bind(new_is_disabled)
        .bind(new_is_super_admin)
        .bind(new_must_change_password)
        .bind(new_token_version)
        .bind(existing.id)
        .fetch_one(&mut *tx)
        .await?
    };

    let force_password_change = !existing.must_change_password && new_must_change_password;
    if bump_token_version || new_is_disabled || force_password_change {
        sqlx::query(
            "UPDATE simmock_user_tokens SET revoked_at = COALESCE(revoked_at, NOW()) WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(existing.id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE simmock_desktop_auth_codes SET consumed_at = COALESCE(consumed_at, NOW()) WHERE user_id = $1 AND consumed_at IS NULL",
        )
        .bind(existing.id)
        .execute(&mut *tx)
        .await?;
    }

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "user.update", "user")
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "username": existing.username,
                "is_super_admin": updated.is_super_admin,
                "is_disabled": updated.is_disabled,
                "password_reset": new_password_hash.is_some(),
                "token_version": updated.token_version
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(StatusCode::OK, &json!({ "user": updated })))
}

#[derive(Debug, serde::Serialize, FromRow)]
struct UserSearchItem {
    id: Uuid,
    username: String,
    display_name: Option<String>,
    is_super_admin: bool,
    is_disabled: bool,
}

/// `GET /api/users/search` — active user autocomplete for authenticated JWT users.
pub async fn search_users(ctx: &RequestContext) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let _caller = principal.require_user()?;

    let limit: i64 = match ctx.query_param("limit") {
        Some(raw) if !raw.trim().is_empty() => raw
            .trim()
            .parse::<i64>()
            .map_err(|_| {
                ServerError::validation_failed(
                    "参数 limit 必须为整数",
                    "Query parameter `limit` must be an integer",
                )
            })?
            .clamp(1, 50),
        _ => 10,
    };

    let q_filter = ctx
        .query_param("q")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like_pattern(&s)));

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT id, username, display_name, is_super_admin, is_disabled
        FROM simmock_users
        WHERE is_disabled = FALSE
        "#,
    );
    if let Some(ref pattern) = q_filter {
        qb.push(" AND (username ILIKE ");
        qb.push_bind(pattern);
        qb.push(" ESCAPE '\\' OR COALESCE(display_name, '') ILIKE ");
        qb.push_bind(pattern);
        qb.push(" ESCAPE '\\')");
    }
    qb.push(" ORDER BY username ASC LIMIT ");
    qb.push_bind(limit);

    let items = qb
        .build_query_as::<UserSearchItem>()
        .fetch_all(&ctx.state.pool)
        .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `DELETE /api/users/{user_id}` — `super_admin` only user deletion with governance protection.
pub async fn delete_user(
    ctx: &RequestContext,
    raw_user_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let admin = principal.require_super_admin()?;
    let target_user_id = parse_uuid_param(raw_user_id, "用户 ID", "user_id")?;

    if target_user_id == admin.user_id {
        return Err(ServerError::conflict(
            "不能删除当前登录的管理员账号",
            "Cannot delete the currently authenticated administrator account",
        ));
    }

    let mut tx = ctx.state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SUPER_ADMIN_GOVERNANCE_LOCK_KEY)
        .execute(&mut *tx)
        .await?;

    let existing = sqlx::query_as::<_, LockedUserRow>(
        r#"
        SELECT
            id, username, display_name, email, locale,
            is_super_admin, is_disabled, must_change_password, token_version
        FROM simmock_users
        WHERE id = $1
        FOR UPDATE
        "#,
    )
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("用户不存在", "User not found"))?;

    if existing.is_super_admin && !existing.is_disabled {
        let other_active_super_admins: Vec<Uuid> = sqlx::query_scalar(
            r#"
            SELECT id
            FROM simmock_users
            WHERE is_super_admin = TRUE AND is_disabled = FALSE AND id <> $1
            FOR UPDATE
            "#,
        )
        .bind(existing.id)
        .fetch_all(&mut *tx)
        .await?;

        if other_active_super_admins.is_empty() {
            return Err(ServerError::conflict(
                "不能删除系统最后一个活跃超级管理员",
                "Cannot delete the last active super administrator",
            ));
        }
    }

    let owned_projects: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM simmock_projects WHERE owner_id = $1")
            .bind(existing.id)
            .fetch_one(&mut *tx)
            .await?;
    if owned_projects > 0 {
        return Err(ServerError::conflict(
            "该用户仍是项目所有者，请先移交或删除其项目后再删除账号",
            "User still owns projects; transfer or delete those projects before deleting the user",
        ));
    }

    let del_res = sqlx::query("DELETE FROM simmock_users WHERE id = $1")
        .bind(existing.id)
        .execute(&mut *tx)
        .await;
    if let Err(err) = del_res {
        if is_foreign_key_violation(&err) {
            return Err(ServerError::conflict(
                "该用户存在受保护的关联审计/审批记录，无法直接删除，建议改为禁用账号",
                "User has protected approval/audit records and cannot be deleted; disable the user instead",
            ));
        }
        return Err(ServerError::from(err));
    }

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "user.delete", "user")
            .with_target_id(existing.id.to_string())
            .with_detail(json!({ "username": existing.username }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "deleted_user_id": existing.id
        }),
    ))
}
