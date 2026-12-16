use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{
    deserialize_double_option, is_foreign_key_violation, parse_uuid_param,
    unique_violation_constraint, validate_max_chars, RequestContext,
};

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct DirectoryRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub path: String,
    pub name: String,
    pub sort_order: i32,
    pub canonical_hash: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateDirectoryRequest {
    name: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    parent_id: Option<Uuid>,
    #[serde(default)]
    sort_order: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct PatchDirectoryRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    parent_id: Option<Option<Uuid>>,
    #[serde(default)]
    sort_order: Option<i32>,
}

#[derive(Serialize)]
struct DirectoryCanonicalPayload<'a> {
    parent_id: Option<Uuid>,
    path: &'a str,
    name: &'a str,
    sort_order: i32,
}

pub(crate) fn validate_directory_name(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "目录名称不能为空",
            "Directory name must not be empty",
        ));
    }
    validate_max_chars(trimmed, 120, "目录名称", "Directory name")?;
    if trimmed.contains('\0') {
        return Err(ServerError::validation_failed(
            "目录名称包含非法空字符",
            "Directory name contains null byte",
        ));
    }
    Ok(trimmed.to_string())
}

/// Normalizes a directory path: starts with `/`, collapses `//`, strips trailing `/`,
/// and rejects `.`, `..`, backslashes, and null bytes.
pub(crate) fn normalize_directory_path(raw: &str) -> Result<String, ServerError> {
    if raw.contains('\0') || raw.contains('\\') {
        return Err(ServerError::validation_failed(
            "目录路径包含非法字符（不允许 \\ 或空字符）",
            "Directory path contains invalid characters (backslashes and null bytes are not allowed)",
        ));
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "目录路径不能为空",
            "Directory path must not be empty",
        ));
    }

    let mut clean_segments: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        let seg_trimmed = seg.trim();
        if seg_trimmed.is_empty() {
            continue;
        }
        if seg_trimmed == "." || seg_trimmed == ".." {
            return Err(ServerError::validation_failed(
                "目录路径不允许包含 `.` 或 `..` 片段",
                "Directory path must not contain `.` or `..` segments",
            ));
        }
        clean_segments.push(seg_trimmed);
    }

    let normalized = if clean_segments.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", clean_segments.join("/"))
    };

    validate_max_chars(&normalized, 512, "目录路径", "Directory path")?;
    Ok(normalized)
}

fn derive_directory_path(parent_path: Option<&str>, name: &str) -> Result<String, ServerError> {
    let seg: String = name
        .trim()
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | '\0' => '-',
            _ => ch,
        })
        .collect();
    let seg_trimmed = seg.trim();
    if seg_trimmed.is_empty() || seg_trimmed == "." || seg_trimmed == ".." {
        return Err(ServerError::validation_failed(
            "无法根据目录名称推导合法路径，请显式提供 path",
            "Cannot derive a valid directory path from name; please provide `path` explicitly",
        ));
    }

    let candidate = match parent_path {
        Some("/") | None => format!("/{seg_trimmed}"),
        Some(p) => format!("{p}/{seg_trimmed}"),
    };
    normalize_directory_path(&candidate)
}

pub(crate) fn compute_directory_hash(
    parent_id: Option<Uuid>,
    path: &str,
    name: &str,
    sort_order: i32,
) -> Result<String, ServerError> {
    let payload = DirectoryCanonicalPayload {
        parent_id,
        path,
        name,
        sort_order,
    };
    simmock_protocol::canonical_sha256(&payload).map_err(|_| ServerError::internal_error())
}

pub(crate) fn directory_audit_snapshot(rec: &DirectoryRecord) -> Value {
    json!({
        "id": rec.id,
        "project_id": rec.project_id,
        "parent_id": rec.parent_id,
        "path": rec.path,
        "name": rec.name,
        "sort_order": rec.sort_order
    })
}

pub(crate) async fn acquire_directory_tree_lock(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    project_id: Uuid,
) -> Result<(), ServerError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('simmock_dir_tree:' || $1::text))")
        .bind(project_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// `GET /api/projects/{project_ref}/directories` — lists project directories ordered by `sort_order, path, created_at`.
pub async fn list_directories(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let items = sqlx::query_as::<_, DirectoryRecord>(
        r#"
        SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
        FROM simmock_directories
        WHERE project_id = $1
        ORDER BY sort_order ASC, path ASC, created_at ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&ctx.state.pool)
    .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/projects/{project_ref}/directories` — creates a directory (`Member+` or `smp_` write).
pub async fn create_directory(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateDirectoryRequest = ctx.parse_json()?;
    let name = validate_directory_name(&body.name)?;
    let sort_order = body.sort_order.unwrap_or(0);

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    acquire_directory_tree_lock(&mut tx, project.id).await?;

    let parent_path: Option<String> = if let Some(pid) = body.parent_id {
        let p = sqlx::query_scalar::<_, String>(
            "SELECT path FROM simmock_directories WHERE id = $1 AND project_id = $2",
        )
        .bind(pid)
        .bind(project.id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            ServerError::not_found(
                "父目录不存在或不属于当前项目",
                "Parent directory not found in this project",
            )
        })?;
        Some(p)
    } else {
        None
    };

    let path = match body.path.as_deref() {
        Some(raw) => normalize_directory_path(raw)?,
        None => derive_directory_path(parent_path.as_deref(), &name)?,
    };

    let canonical_hash = compute_directory_hash(body.parent_id, &path, &name, sort_order)?;

    let insert_res = sqlx::query_as::<_, DirectoryRecord>(
        r#"
        INSERT INTO simmock_directories (project_id, parent_id, path, name, sort_order, canonical_hash)
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
        "#,
    )
    .bind(project.id)
    .bind(body.parent_id)
    .bind(&path)
    .bind(&name)
    .bind(sort_order)
    .bind(&canonical_hash)
    .fetch_one(&mut *tx)
    .await;

    let directory = match insert_res {
        Ok(dir) => dir,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下已存在相同路径的目录",
                    "A directory with this path already exists in the project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "父目录不存在或已被并发删除",
                    "Parent directory not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "directory.create", "directory")
            .with_project_id(Some(project.id))
            .with_target_id(directory.id.to_string())
            .with_detail(json!({
                "path": directory.path,
                "name": directory.name,
                "parent_id": directory.parent_id
            }))
            .with_snapshot_after(Some(directory_audit_snapshot(&directory)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "directory": directory }),
    ))
}

/// `PATCH /api/projects/{project_ref}/directories/{dir_id}` — updates a directory with cycle detection.
///
/// Note: changing `parent_id` without supplying `path` preserves the directory's existing `path`
/// unless explicitly updated by the caller/client.
pub async fn patch_directory(
    ctx: &RequestContext,
    project_ref: &str,
    dir_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let dir_id = parse_uuid_param(dir_id_raw, "目录 ID", "directory ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: PatchDirectoryRequest = ctx.parse_json()?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    acquire_directory_tree_lock(&mut tx, project.id).await?;

    let current = sqlx::query_as::<_, DirectoryRecord>(
        r#"
        SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
        FROM simmock_directories
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(dir_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("目录不存在", "Directory not found"))?;

    let next_parent_id = match body.parent_id {
        Some(Some(new_pid)) => {
            if new_pid == dir_id {
                return Err(ServerError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "server.directory_cycle",
                    "目录不能将自身设为父目录",
                    "Directory cannot be set as its own parent",
                ));
            }
            let parent_exists: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM simmock_directories WHERE id = $1 AND project_id = $2",
            )
            .bind(new_pid)
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;

            if parent_exists.is_none() {
                return Err(ServerError::not_found(
                    "目标父目录不存在或不属于当前项目",
                    "Target parent directory not found in this project",
                ));
            }

            // Detect whether `dir_id` is an ancestor of `new_pid` (which would form a cycle).
            let forms_cycle: bool = sqlx::query_scalar(
                r#"
                WITH RECURSIVE ancestors AS (
                    SELECT id, parent_id, 0 AS depth
                    FROM simmock_directories
                    WHERE id = $1 AND project_id = $2
                    UNION ALL
                    SELECT d.id, d.parent_id, a.depth + 1
                    FROM simmock_directories d
                    JOIN ancestors a ON d.id = a.parent_id
                    WHERE d.project_id = $2 AND a.depth < 1024
                )
                SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = $3)
                "#,
            )
            .bind(new_pid)
            .bind(project.id)
            .bind(dir_id)
            .fetch_one(&mut *tx)
            .await?;

            if forms_cycle {
                return Err(ServerError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "server.directory_cycle",
                    "不能将子孙目录设为父目录（存在循环引用）",
                    "Cannot assign a descendant directory as parent (cycle detected)",
                ));
            }

            Some(new_pid)
        }
        Some(None) => None,
        None => current.parent_id,
    };

    let next_name = match body.name.as_deref() {
        Some(raw) => validate_directory_name(raw)?,
        None => current.name.clone(),
    };

    let next_path = match body.path.as_deref() {
        Some(raw) => normalize_directory_path(raw)?,
        None => current.path.clone(),
    };

    let next_sort_order = body.sort_order.unwrap_or(current.sort_order);
    let next_hash = compute_directory_hash(next_parent_id, &next_path, &next_name, next_sort_order)?;

    let update_res = sqlx::query_as::<_, DirectoryRecord>(
        r#"
        UPDATE simmock_directories
        SET parent_id = $1,
            path = $2,
            name = $3,
            sort_order = $4,
            canonical_hash = $5,
            updated_at = NOW()
        WHERE id = $6 AND project_id = $7
        RETURNING id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
        "#,
    )
    .bind(next_parent_id)
    .bind(&next_path)
    .bind(&next_name)
    .bind(next_sort_order)
    .bind(&next_hash)
    .bind(dir_id)
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await;

    let updated = match update_res {
        Ok(dir) => dir,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下已存在相同路径的目录",
                    "A directory with this path already exists in the project",
                ));
            }
            if is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "目标父目录不存在或已被并发删除",
                    "Target parent directory not found or was concurrently deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "directory.update", "directory")
            .with_project_id(Some(project.id))
            .with_target_id(updated.id.to_string())
            .with_detail(json!({
                "path": updated.path,
                "name": updated.name,
                "parent_id": updated.parent_id
            }))
            .with_snapshots(
                Some(directory_audit_snapshot(&current)),
                Some(directory_audit_snapshot(&updated)),
            )
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "directory": updated }),
    ))
}

/// `DELETE /api/projects/{project_ref}/directories/{dir_id}` — deletes a directory in the project.
pub async fn delete_directory(
    ctx: &RequestContext,
    project_ref: &str,
    dir_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let dir_id = parse_uuid_param(dir_id_raw, "目录 ID", "directory ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;
    crate::routers::lock_project_for_update(&mut *tx, project.id).await?;
    acquire_directory_tree_lock(&mut tx, project.id).await?;

    let before_dir = sqlx::query_as::<_, DirectoryRecord>(
        r#"
        SELECT id, project_id, parent_id, path, name, sort_order, canonical_hash, created_at, updated_at
        FROM simmock_directories
        WHERE id = $1 AND project_id = $2
        FOR UPDATE
        "#,
    )
    .bind(dir_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("目录不存在", "Directory not found"))?;

    let cascade_dir_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        WITH RECURSIVE tree AS (
            SELECT id
            FROM simmock_directories
            WHERE id = $1 AND project_id = $2
            UNION ALL
            SELECT d.id
            FROM simmock_directories d
            INNER JOIN tree t ON d.parent_id = t.id
            WHERE d.project_id = $2
        )
        SELECT id FROM tree ORDER BY id
        "#,
    )
    .bind(dir_id)
    .bind(project.id)
    .fetch_all(&mut *tx)
    .await?;

    let affected_api_ids: Vec<Uuid> = if cascade_dir_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar(
            "SELECT id FROM simmock_apis WHERE project_id = $1 AND directory_id = ANY($2) ORDER BY id",
        )
        .bind(project.id)
        .bind(&cascade_dir_ids)
        .fetch_all(&mut *tx)
        .await?
    };

    let affected_example_count: i64 = if affected_api_ids.is_empty() {
        0
    } else {
        sqlx::query_scalar(
            "SELECT COUNT(*)::BIGINT FROM simmock_api_examples WHERE api_id = ANY($1)",
        )
        .bind(&affected_api_ids)
        .fetch_one(&mut *tx)
        .await?
    };

    sqlx::query("DELETE FROM simmock_directories WHERE id = $1 AND project_id = $2")
        .bind(dir_id)
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "directory.delete", "directory")
            .with_project_id(Some(project.id))
            .with_target_id(before_dir.id.to_string())
            .with_detail(json!({
                "path": before_dir.path,
                "name": before_dir.name,
                "cascade_directory_ids": cascade_dir_ids,
                "cascade_directory_count": cascade_dir_ids.len(),
                "affected_api_ids": affected_api_ids,
                "affected_api_count": affected_api_ids.len(),
                "affected_example_count": affected_example_count,
                "api_disposition": "directory_id_set_null"
            }))
            .with_snapshot_before(Some(directory_audit_snapshot(&before_dir)))
            .with_snapshot_encryption(&ctx.state.config.master_key)
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;
    ctx.state.invalidate_gateway_cache(project.id).await;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "deleted": true, "id": before_dir.id }),
    ))
}
