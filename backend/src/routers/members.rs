use std::str::FromStr;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{parse_uuid_param, unique_violation_constraint, RequestContext};

#[derive(Debug, Clone, Serialize, FromRow)]
struct ProjectMemberItem {
    id: Uuid,
    project_id: Uuid,
    user_id: Uuid,
    username: String,
    display_name: Option<String>,
    email: Option<String>,
    avatar_object_id: Option<Uuid>,
    is_disabled: bool,
    role: String,
    joined_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct AddMemberRequest {
    #[serde(default)]
    user_id: Option<Uuid>,
    #[serde(default)]
    username: Option<String>,
    role: String,
}

#[derive(Debug, Deserialize)]
struct PatchMemberRequest {
    role: String,
}

#[derive(Debug, FromRow)]
struct TargetUserSummary {
    id: Uuid,
    username: String,
}

/// `GET /api/projects/{project_ref}/members` — `Viewer+` (includes `smp_` read/write for same project).
pub async fn list_members(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let mut items = sqlx::query_as::<_, ProjectMemberItem>(
        r#"
        SELECT
            m.id,
            m.project_id,
            m.user_id,
            u.username,
            u.display_name,
            u.email,
            u.avatar_object_id,
            u.is_disabled,
            m.role,
            m.joined_at
        FROM simmock_project_members m
        JOIN simmock_users u ON u.id = m.user_id
        WHERE m.project_id = $1
        ORDER BY m.joined_at ASC, u.username ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&ctx.state.pool)
    .await?;

    let can_view_all_emails = access.effective_role.has_at_least(ProjectRole::Admin);
    let viewer_user_id = principal.as_user().map(|u| u.user_id);
    if !can_view_all_emails {
        for item in &mut items {
            if Some(item.user_id) != viewer_user_id {
                item.email = None;
            }
        }
    }

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/projects/{project_ref}/members` — `Admin+` JWT only (`Owner`/`super_admin` to grant `owner`).
pub async fn add_member(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;

    let body: AddMemberRequest = ctx.parse_json()?;
    let target_role = ProjectRole::from_str(&body.role)?;
    if target_role == ProjectRole::Owner && !access.effective_role.has_at_least(ProjectRole::Owner)
    {
        return Err(ServerError::forbidden(
            "只有项目负责人或超级管理员可以授予 owner 角色",
            "Only project owners or super administrators can grant the owner role",
        ));
    }

    let username_clean = body
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let target_user = match (body.user_id, username_clean) {
        (Some(uid), Some(uname)) => {
            let found = sqlx::query_as::<_, TargetUserSummary>(
                "SELECT id, username FROM simmock_users WHERE id = $1",
            )
            .bind(uid)
            .fetch_optional(&ctx.state.pool)
            .await?
            .ok_or_else(|| ServerError::not_found("目标用户不存在", "Target user not found"))?;
            if !found.username.eq_ignore_ascii_case(uname) {
                return Err(ServerError::validation_failed(
                    "提供的 user_id 与 username 不匹配",
                    "Provided `user_id` and `username` refer to different users",
                ));
            }
            found
        }
        (Some(uid), None) => sqlx::query_as::<_, TargetUserSummary>(
            "SELECT id, username FROM simmock_users WHERE id = $1",
        )
        .bind(uid)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("目标用户不存在", "Target user not found"))?,
        (None, Some(uname)) => sqlx::query_as::<_, TargetUserSummary>(
            "SELECT id, username FROM simmock_users WHERE LOWER(username) = LOWER($1)",
        )
        .bind(uname)
        .fetch_optional(&ctx.state.pool)
        .await?
        .ok_or_else(|| ServerError::not_found("目标用户不存在", "Target user not found"))?,
        (None, None) => {
            return Err(ServerError::validation_failed(
                "必须提供 user_id 或 username",
                "Either `user_id` or `username` must be provided",
            ));
        }
    };

    let mut tx = ctx.state.pool.begin().await?;
    let insert_res = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO simmock_project_members (project_id, user_id, role)
        VALUES ($1, $2, $3)
        RETURNING id
        "#,
    )
    .bind(project.id)
    .bind(target_user.id)
    .bind(target_role.as_str())
    .fetch_one(&mut *tx)
    .await;

    let membership_id = match insert_res {
        Ok(id) => id,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "该用户已是项目成员",
                    "User is already a member of this project",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    let member = sqlx::query_as::<_, ProjectMemberItem>(
        r#"
        SELECT
            m.id,
            m.project_id,
            m.user_id,
            u.username,
            u.display_name,
            u.email,
            u.avatar_object_id,
            u.is_disabled,
            m.role,
            m.joined_at
        FROM simmock_project_members m
        JOIN simmock_users u ON u.id = m.user_id
        WHERE m.id = $1
        "#,
    )
    .bind(membership_id)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "member.add", "project_member")
            .with_project_id(Some(project.id))
            .with_target_id(target_user.id.to_string())
            .with_detail(json!({
                "username": target_user.username,
                "role": target_role.as_str()
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "member": member }),
    ))
}

/// `PATCH /api/projects/{project_ref}/members/{user_id}` — updates member role with owner protection.
pub async fn patch_member(
    ctx: &RequestContext,
    project_ref: &str,
    raw_user_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;
    let target_user_id = parse_uuid_param(raw_user_id, "用户 ID", "user_id")?;

    let body: PatchMemberRequest = ctx.parse_json()?;
    let new_role = ProjectRole::from_str(&body.role)?;

    let mut tx = ctx.state.pool.begin().await?;
    // Lock the project row and read fresh `owner_id` inside the transaction.
    let current_owner_id: Uuid = sqlx::query_scalar(
        "SELECT owner_id FROM simmock_projects WHERE id = $1 FOR UPDATE",
    )
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;

    let current_role_raw: Option<String> = sqlx::query_scalar(
        "SELECT role FROM simmock_project_members WHERE project_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(project.id)
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(current_role_raw) = current_role_raw else {
        return Err(ServerError::not_found(
            "该项目成员不存在",
            "Project member not found",
        ));
    };

    let current_role = ProjectRole::from_str(&current_role_raw)?;

    if (new_role == ProjectRole::Owner || current_role == ProjectRole::Owner)
        && !access.effective_role.has_at_least(ProjectRole::Owner)
    {
        return Err(ServerError::forbidden(
            "只有项目负责人或超级管理员可以授予或变更 owner 角色",
            "Only project owners or super administrators can grant or modify the owner role",
        ));
    }

    if current_role == ProjectRole::Owner && new_role != ProjectRole::Owner {
        let other_owner_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM simmock_project_members WHERE project_id = $1 AND role = 'owner' AND user_id <> $2 ORDER BY joined_at ASC, user_id ASC LIMIT 1",
        )
        .bind(project.id)
        .bind(target_user_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(successor_owner_id) = other_owner_id else {
            return Err(ServerError::last_owner_protected());
        };

        if current_owner_id == target_user_id {
            sqlx::query(
                "UPDATE simmock_projects SET owner_id = $1, updated_at = NOW() WHERE id = $2",
            )
            .bind(successor_owner_id)
            .bind(project.id)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query(
        "UPDATE simmock_project_members SET role = $1 WHERE project_id = $2 AND user_id = $3",
    )
    .bind(new_role.as_str())
    .bind(project.id)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await?;

    let member = sqlx::query_as::<_, ProjectMemberItem>(
        r#"
        SELECT
            m.id,
            m.project_id,
            m.user_id,
            u.username,
            u.display_name,
            u.email,
            u.avatar_object_id,
            u.is_disabled,
            m.role,
            m.joined_at
        FROM simmock_project_members m
        JOIN simmock_users u ON u.id = m.user_id
        WHERE m.project_id = $1 AND m.user_id = $2
        "#,
    )
    .bind(project.id)
    .bind(target_user_id)
    .fetch_one(&mut *tx)
    .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "member.update_role", "project_member")
            .with_project_id(Some(project.id))
            .with_target_id(target_user_id.to_string())
            .with_detail(json!({
                "username": member.username,
                "previous_role": current_role.as_str(),
                "new_role": new_role.as_str()
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(StatusCode::OK, &json!({ "member": member })))
}

/// `DELETE /api/projects/{project_ref}/members/{user_id}` — removes member with owner protection.
pub async fn delete_member(
    ctx: &RequestContext,
    project_ref: &str,
    raw_user_id: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Admin).await?;
    let target_user_id = parse_uuid_param(raw_user_id, "用户 ID", "user_id")?;

    let mut tx = ctx.state.pool.begin().await?;
    let current_owner_id: Uuid = sqlx::query_scalar(
        "SELECT owner_id FROM simmock_projects WHERE id = $1 FOR UPDATE",
    )
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("项目不存在", "Project not found"))?;

    let current_role_raw: Option<String> = sqlx::query_scalar(
        "SELECT role FROM simmock_project_members WHERE project_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(project.id)
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(current_role_raw) = current_role_raw else {
        return Err(ServerError::not_found(
            "该项目成员不存在",
            "Project member not found",
        ));
    };

    let current_role = ProjectRole::from_str(&current_role_raw)?;
    if current_role == ProjectRole::Owner {
        if !access.effective_role.has_at_least(ProjectRole::Owner) {
            return Err(ServerError::forbidden(
                "只有项目负责人或超级管理员可以移除 owner",
                "Only project owners or super administrators can remove an owner",
            ));
        }

        let other_owner_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM simmock_project_members WHERE project_id = $1 AND role = 'owner' AND user_id <> $2 ORDER BY joined_at ASC, user_id ASC LIMIT 1",
        )
        .bind(project.id)
        .bind(target_user_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(successor_owner_id) = other_owner_id else {
            return Err(ServerError::last_owner_protected());
        };

        if current_owner_id == target_user_id {
            sqlx::query(
                "UPDATE simmock_projects SET owner_id = $1, updated_at = NOW() WHERE id = $2",
            )
            .bind(successor_owner_id)
            .bind(project.id)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query("DELETE FROM simmock_project_members WHERE project_id = $1 AND user_id = $2")
        .bind(project.id)
        .bind(target_user_id)
        .execute(&mut *tx)
        .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "member.remove", "project_member")
            .with_project_id(Some(project.id))
            .with_target_id(target_user_id.to_string())
            .with_detail(json!({ "removed_role": current_role.as_str() }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(StatusCode::OK, &json!({ "ok": true })))
}
