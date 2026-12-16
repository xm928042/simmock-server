use std::collections::HashMap;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::Full;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::ai::{sha256_hex, sniff_safe_raster_image_mime};
use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::json_response;
use crate::routers::{parse_uuid_param, validate_max_chars, RequestContext};

static X_CONTENT_TYPE_OPTIONS: HeaderName = HeaderName::from_static("x-content-type-options");
pub const MAX_COMMENT_IMAGE_BYTES: usize = 5_242_880; // 5 MiB
pub const MAX_COMMENT_IMAGES_PER_COMMENT: i64 = 8;
pub const MAX_PROJECT_COMMENT_IMAGE_BYTES: i64 = 104_857_600; // 100 MiB

#[derive(Debug, Serialize)]
pub struct CommentImageDto {
    pub id: Uuid,
    pub comment_id: Uuid,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CommentDto {
    pub id: Uuid,
    pub project_id: Uuid,
    pub api_id: Option<Uuid>,
    pub example_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub can_delete: bool,
    pub image_ids: Vec<Uuid>,
    pub images: Vec<CommentImageDto>,
}

#[derive(Debug, FromRow)]
struct CommentQueryRow {
    id: Uuid,
    project_id: Uuid,
    api_id: Option<Uuid>,
    example_id: Option<Uuid>,
    user_id: Option<Uuid>,
    username: Option<String>,
    display_name: Option<String>,
    avatar_object_id: Option<Uuid>,
    body: String,
    created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct CommentImageRow {
    id: Uuid,
    comment_id: Uuid,
    filename: String,
    mime_type: String,
    size_bytes: i64,
    created_at: DateTime<Utc>,
}

async fn load_comment_images_map(
    pool: &sqlx::PgPool,
    comment_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<CommentImageDto>>, ServerError> {
    let mut map: HashMap<Uuid, Vec<CommentImageDto>> = HashMap::new();
    if comment_ids.is_empty() {
        return Ok(map);
    }
    let rows = sqlx::query_as::<_, CommentImageRow>(
        r#"
        SELECT id, comment_id, filename, mime_type, size_bytes, created_at
        FROM simmock_comment_images
        WHERE comment_id = ANY($1)
        ORDER BY created_at ASC
        "#,
    )
    .bind(comment_ids)
    .fetch_all(pool)
    .await?;

    for r in rows {
        map.entry(r.comment_id).or_default().push(CommentImageDto {
            id: r.id,
            comment_id: r.comment_id,
            filename: r.filename,
            mime_type: r.mime_type,
            size_bytes: r.size_bytes,
            created_at: r.created_at,
        });
    }
    Ok(map)
}

fn to_comment_dto(
    row: CommentQueryRow,
    images: Vec<CommentImageDto>,
    caller_user_id: Option<Uuid>,
    caller_is_admin: bool,
) -> CommentDto {
    let can_delete = caller_is_admin
        || (caller_user_id.is_some() && caller_user_id == row.user_id);
    let avatar_url = match (row.user_id, row.avatar_object_id) {
        (Some(uid), Some(_)) => Some(format!("/api/users/{uid}/avatar")),
        _ => None,
    };
    let image_ids = images.iter().map(|img| img.id).collect();
    CommentDto {
        id: row.id,
        project_id: row.project_id,
        api_id: row.api_id,
        example_id: row.example_id,
        user_id: row.user_id,
        username: row.username,
        display_name: row.display_name,
        avatar_url,
        body: row.body,
        created_at: row.created_at,
        can_delete,
        image_ids,
        images,
    }
}

/// `GET /api/projects/{project_ref}/comments` — lists comments (`Viewer+`).
pub async fn list_comments(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let api_id_filter = match ctx.query_param("api_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "接口 ID", "api_id")?)
        }
        _ => None,
    };
    let example_id_filter = match ctx.query_param("example_id") {
        Some(raw) if !raw.trim().is_empty() => {
            Some(parse_uuid_param(&raw, "示例 ID", "example_id")?)
        }
        _ => None,
    };

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            c.id, c.project_id, c.api_id, c.example_id, c.user_id,
            u.username, u.display_name, u.avatar_object_id,
            c.body, c.created_at
        FROM simmock_comments c
        LEFT JOIN simmock_users u ON u.id = c.user_id
        WHERE c.project_id = 
        "#,
    );
    qb.push_bind(project.id);
    if let Some(aid) = api_id_filter {
        qb.push(" AND c.api_id = ");
        qb.push_bind(aid);
    }
    if let Some(eid) = example_id_filter {
        qb.push(" AND c.example_id = ");
        qb.push_bind(eid);
    }
    qb.push(" ORDER BY c.created_at ASC, c.id ASC");

    let rows = qb
        .build_query_as::<CommentQueryRow>()
        .fetch_all(&ctx.state.pool)
        .await?;

    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let mut images_map = load_comment_images_map(&ctx.state.pool, &ids).await?;
    let caller_user_id = principal.as_user().map(|u| u.user_id);
    let caller_is_admin = access.effective_role.has_at_least(ProjectRole::Admin);

    let items: Vec<CommentDto> = rows
        .into_iter()
        .map(|row| {
            let imgs = images_map.remove(&row.id).unwrap_or_default();
            to_comment_dto(row, imgs, caller_user_id, caller_is_admin)
        })
        .collect();

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
struct CreateCommentRequest {
    #[serde(default)]
    body: String,
    #[serde(default)]
    api_id: Option<Uuid>,
    #[serde(default)]
    example_id: Option<Uuid>,
}

/// `POST /api/projects/{project_ref}/comments` — creates a comment (`Member+`).
pub async fn create_comment(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let req: CreateCommentRequest = ctx.parse_json()?;
    let trimmed_body = req.body.trim().to_string();
    validate_max_chars(&trimmed_body, 4000, "评论内容", "Comment body")?;

    if let Some(aid) = req.api_id {
        let ok: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM simmock_apis WHERE id = $1 AND project_id = $2")
                .bind(aid)
                .bind(project.id)
                .fetch_optional(&ctx.state.pool)
                .await?;
        if ok.is_none() {
            return Err(ServerError::not_found("接口不存在", "API not found"));
        }
    }
    if let Some(eid) = req.example_id {
        let ok: Option<Uuid> = sqlx::query_scalar(
            r#"
            SELECT e.id
            FROM simmock_api_examples e
            INNER JOIN simmock_apis a ON a.id = e.api_id
            WHERE e.id = $1 AND a.project_id = $2
            "#,
        )
        .bind(eid)
        .bind(project.id)
        .fetch_optional(&ctx.state.pool)
        .await?;
        if ok.is_none() {
            return Err(ServerError::not_found("示例不存在", "Example not found"));
        }
    }

    let user_id = principal.as_user().map(|u| u.user_id);
    let mut tx = ctx.state.pool.begin().await?;

    #[derive(FromRow)]
    struct InsertedComment {
        id: Uuid,
        project_id: Uuid,
        api_id: Option<Uuid>,
        example_id: Option<Uuid>,
        user_id: Option<Uuid>,
        body: String,
        created_at: DateTime<Utc>,
    }

    let inserted = sqlx::query_as::<_, InsertedComment>(
        r#"
        INSERT INTO simmock_comments (project_id, api_id, example_id, user_id, body)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, project_id, api_id, example_id, user_id, body, created_at
        "#,
    )
    .bind(project.id)
    .bind(req.api_id)
    .bind(req.example_id)
    .bind(user_id)
    .bind(&trimmed_body)
    .fetch_one(&mut *tx)
    .await?;

    let user_info: Option<(String, Option<String>, Option<Uuid>)> = if let Some(uid) = user_id {
        sqlx::query_as("SELECT username, display_name, avatar_object_id FROM simmock_users WHERE id = $1")
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        None
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "comment.create", "comment")
            .with_project_id(Some(project.id))
            .with_target_id(inserted.id.to_string())
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    let (username, display_name, avatar_object_id) = match user_info {
        Some((u, d, a)) => (Some(u), d, a),
        None => (None, None, None),
    };
    let dto = to_comment_dto(
        CommentQueryRow {
            id: inserted.id,
            project_id: inserted.project_id,
            api_id: inserted.api_id,
            example_id: inserted.example_id,
            user_id: inserted.user_id,
            username,
            display_name,
            avatar_object_id,
            body: inserted.body,
            created_at: inserted.created_at,
        },
        Vec::new(),
        user_id,
        access.effective_role.has_at_least(ProjectRole::Admin),
    );

    Ok(json_response(StatusCode::CREATED, &json!({ "comment": dto })))
}

/// `POST /api/projects/{project_ref}/comments/{comment_id}/images` — attaches raw raster image <= 5 MiB (`Member+`).
pub async fn upload_comment_image(
    ctx: &RequestContext,
    project_ref: &str,
    comment_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let comment_id = parse_uuid_param(comment_id_raw, "评论 ID", "comment_id")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    if ctx.body.len() > MAX_COMMENT_IMAGE_BYTES {
        return Err(ServerError::payload_too_large(MAX_COMMENT_IMAGE_BYTES));
    }

    let mime = sniff_safe_raster_image_mime(&ctx.body)?;
    let sha = sha256_hex(&ctx.body);
    let size_bytes = i64::try_from(ctx.body.len()).unwrap_or(i64::MAX);
    let storage_key = format!("comment_image/{sha}");
    let filename = ctx
        .query_param("filename")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "comment-image".to_string());

    let mut tx = ctx.state.pool.begin().await?;
    let locked_project: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM simmock_projects WHERE id = $1 FOR UPDATE")
            .bind(project.id)
            .fetch_optional(&mut *tx)
            .await?;
    if locked_project.is_none() {
        return Err(ServerError::not_found("项目不存在", "Project not found"));
    }

    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_comments WHERE id = $1 AND project_id = $2 FOR UPDATE",
    )
    .bind(comment_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;
    if exists.is_none() {
        return Err(ServerError::not_found("评论不存在", "Comment not found"));
    }

    let comment_img_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_comment_images WHERE comment_id = $1",
    )
    .bind(comment_id)
    .fetch_one(&mut *tx)
    .await?;
    if comment_img_count >= MAX_COMMENT_IMAGES_PER_COMMENT {
        return Err(ServerError::validation_failed(
            format!("单条评论最多上传 {MAX_COMMENT_IMAGES_PER_COMMENT} 张图片"),
            format!("A single comment may contain at most {MAX_COMMENT_IMAGES_PER_COMMENT} images"),
        ));
    }

    let project_comment_bytes: i64 = sqlx::query_scalar(
        r#"
        SELECT COALESCE(SUM(ci.size_bytes), 0)::BIGINT
        FROM simmock_comment_images ci
        INNER JOIN simmock_comments c ON c.id = ci.comment_id
        WHERE c.project_id = $1
        "#,
    )
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await?;
    if project_comment_bytes.saturating_add(size_bytes) > MAX_PROJECT_COMMENT_IMAGE_BYTES {
        return Err(ServerError::payload_too_large(
            usize::try_from(MAX_PROJECT_COMMENT_IMAGE_BYTES).unwrap_or(104_857_600),
        ));
    }
    let object_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_storage_objects (
            source, storage_key, content_bytes, mime, size_bytes, sha256, created_by
        )
        VALUES ('db', $1, $2, $3, $4, $5, $6)
        ON CONFLICT (source, sha256) DO UPDATE
            SET content_bytes = COALESCE(simmock_storage_objects.content_bytes, EXCLUDED.content_bytes),
                size_bytes = EXCLUDED.size_bytes
        RETURNING id
        "#,
    )
    .bind(&storage_key)
    .bind(ctx.body.as_ref())
    .bind(mime)
    .bind(size_bytes)
    .bind(&sha)
    .bind(principal.as_user().map(|u| u.user_id))
    .fetch_one(&mut *tx)
    .await?;

    let row = sqlx::query_as::<_, CommentImageRow>(
        r#"
        INSERT INTO simmock_comment_images (comment_id, storage_object_id, filename, mime_type, size_bytes)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, comment_id, filename, mime_type, size_bytes, created_at
        "#,
    )
    .bind(comment_id)
    .bind(object_id)
    .bind(&filename)
    .bind(mime)
    .bind(size_bytes)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    let dto = CommentImageDto {
        id: row.id,
        comment_id: row.comment_id,
        filename: row.filename,
        mime_type: row.mime_type,
        size_bytes: row.size_bytes,
        created_at: row.created_at,
    };

    Ok(json_response(StatusCode::CREATED, &json!({ "image": dto })))
}

/// `GET /api/projects/{project_ref}/comment-images/{image_id}` — streams comment image bytes (`Viewer+`).
pub async fn get_comment_image(
    ctx: &RequestContext,
    project_ref: &str,
    image_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let image_id = parse_uuid_param(image_id_raw, "图片 ID", "image_id")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let row: Option<(String, Option<String>, Option<Vec<u8>>)> = sqlx::query_as(
        r#"
        SELECT obj.source, obj.storage_key, obj.content_bytes
        FROM simmock_comment_images ci
        INNER JOIN simmock_comments c ON c.id = ci.comment_id
        INNER JOIN simmock_storage_objects obj ON obj.id = ci.storage_object_id
        WHERE ci.id = $1 AND c.project_id = $2
        "#,
    )
    .bind(image_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?;

    let bytes = match row {
        Some((source, storage_key, content_bytes)) => {
            crate::storage::read_storage_object(
                &ctx.state,
                &source,
                storage_key.as_deref(),
                content_bytes,
            )
            .await?
        }
        None => None,
    }
    .ok_or_else(|| ServerError::not_found("评论图片不存在", "Comment image not found"))?;
    let safe_mime = sniff_safe_raster_image_mime(&bytes)?;
    let byte_len = bytes.len();

    let mut resp = Response::new(Full::new(Bytes::from(bytes)));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(hv) = HeaderValue::from_str(safe_mime) {
        resp.headers_mut().insert(CONTENT_TYPE, hv);
    }
    resp.headers_mut()
        .insert(X_CONTENT_TYPE_OPTIONS.clone(), HeaderValue::from_static("nosniff"));
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=300"));
    if let Ok(len_hv) = HeaderValue::from_str(&byte_len.to_string()) {
        resp.headers_mut().insert(CONTENT_LENGTH, len_hv);
    }
    Ok(resp)
}

/// `DELETE /api/projects/{project_ref}/comments/{comment_id}` — deletes own comment (`Member+`) or any (`Admin+`).
pub async fn delete_comment(
    ctx: &RequestContext,
    project_ref: &str,
    comment_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let comment_id = parse_uuid_param(comment_id_raw, "评论 ID", "comment_id")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;
    let owner_opt: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT user_id FROM simmock_comments WHERE id = $1 AND project_id = $2 FOR UPDATE",
    )
    .bind(comment_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?;

    let comment_owner = owner_opt
        .ok_or_else(|| ServerError::not_found("评论不存在", "Comment not found"))?;

    let is_admin = access.effective_role.has_at_least(ProjectRole::Admin);
    let caller_uid = principal.as_user().map(|u| u.user_id);
    if !is_admin && (caller_uid.is_none() || caller_uid != comment_owner) {
        return Err(ServerError::forbidden(
            "只能删除自己发表的评论",
            "You can only delete your own comments",
        ));
    }

    let image_object_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT storage_object_id FROM simmock_comment_images WHERE comment_id = $1",
    )
    .bind(comment_id)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM simmock_comments WHERE id = $1 AND project_id = $2")
        .bind(comment_id)
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    let mut physical_cleanups = Vec::new();
    for oid in image_object_ids {
        if let Some(removed) =
            crate::storage::delete_unreferenced_storage_object_in_tx(&mut tx, oid).await?
        {
            physical_cleanups.push(removed);
        }
    }

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "comment.delete", "comment")
            .with_project_id(Some(project.id))
            .with_target_id(comment_id.to_string())
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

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
        &json!({ "deleted": true, "id": comment_id }),
    ))
}
