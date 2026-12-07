use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, ETAG};
use http::{HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::Full;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, Postgres, QueryBuilder};
use url::Url;
use uuid::Uuid;

use crate::audit::{record_audit_log, AuditLogEntry};
use crate::auth::{authorize_project_access, resolve_project, ProjectRole};
use crate::error::ServerError;
use crate::http_app::{json_response, MAX_BLOB_BODY_BYTES, MAX_JSON_BODY_BYTES};
use crate::routers::{
    is_foreign_key_violation, parse_uuid_param, unique_violation_constraint, validate_max_chars,
    RequestContext,
};

const VALID_ASSET_KINDS: &[&str] = &["proto", "dataset_csv", "mock_attachment", "url"];
const RFC5987_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AssetRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub asset_key: String,
    pub kind: String,
    pub name: String,
    pub relative_path: String,
    pub mime_type: String,
    pub filename: String,
    pub sha256: String,
    pub size_bytes: i64,
    pub object_id: Option<Uuid>,
    pub url: Option<String>,
    pub delivery: String,
    pub metadata_json: Value,
    pub canonical_hash: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CreateAssetRequest {
    asset_key: String,
    kind: String,
    name: String,
    #[serde(default)]
    relative_path: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    filename: String,
    #[serde(default)]
    delivery: Option<String>,
    #[serde(default)]
    metadata_json: Option<Value>,
    #[serde(default)]
    content_text: Option<String>,
    #[serde(default)]
    content_b64: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Serialize)]
struct AssetCanonicalPayload<'a> {
    asset_key: &'a str,
    kind: &'a str,
    name: &'a str,
    relative_path: &'a str,
    mime_type: &'a str,
    filename: &'a str,
    sha256: &'a str,
    size_bytes: i64,
    url: Option<&'a str>,
    delivery: &'a str,
    metadata_json: &'a Value,
}

fn validate_asset_kind(raw: &str) -> Result<String, ServerError> {
    let norm = raw.trim().to_ascii_lowercase();
    if VALID_ASSET_KINDS.contains(&norm.as_str()) {
        Ok(norm)
    } else {
        Err(ServerError::validation_failed(
            "不支持的资源类型 kind（仅支持 proto、dataset_csv、mock_attachment、url）",
            "Unsupported asset `kind` (must be one of proto, dataset_csv, mock_attachment, url)",
        ))
    }
}

fn validate_delivery(raw: &str) -> Result<String, ServerError> {
    let norm = raw.trim().to_ascii_lowercase();
    if matches!(norm.as_str(), "inline" | "attachment") {
        Ok(norm)
    } else {
        Err(ServerError::validation_failed(
            "delivery 仅支持 inline 或 attachment",
            "`delivery` must be `inline` or `attachment`",
        ))
    }
}

fn validate_asset_key(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "asset_key 不能为空",
            "`asset_key` must not be empty",
        ));
    }
    validate_max_chars(trimmed, 128, "asset_key", "asset_key")?;
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(ServerError::validation_failed(
            "asset_key 不能包含空白或控制字符",
            "`asset_key` must not contain whitespace or control characters",
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_relative_path(raw: &str) -> Result<String, ServerError> {
    if raw.contains('\0') || raw.contains('\\') {
        return Err(ServerError::validation_failed(
            "relative_path 包含非法字符（不允许 \\ 或空字符）",
            "`relative_path` contains invalid characters",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        return Err(ServerError::validation_failed(
            "relative_path 不能以 `/` 开头",
            "`relative_path` must not start with `/`",
        ));
    }
    validate_max_chars(trimmed, 512, "relative_path", "relative_path")?;
    if !trimmed.is_empty() {
        for seg in trimmed.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." {
                return Err(ServerError::validation_failed(
                    "relative_path 包含非法路径片段（不允许 `.`、`..` 或空片段）",
                    "`relative_path` contains invalid path segments",
                ));
            }
        }
    }
    Ok(trimmed.to_string())
}

fn validate_filename(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::validation_failed(
            "filename 不能为空",
            "`filename` must not be empty",
        ));
    }
    if trimmed.chars().any(char::is_control)
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('"')
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(ServerError::validation_failed(
            "filename 包含非法路径或控制字符",
            "`filename` contains invalid path, quote, or control characters",
        ));
    }
    validate_max_chars(trimmed, 255, "filename", "filename")?;
    Ok(trimmed.to_string())
}

fn default_mime_for_kind(kind: &str) -> &'static str {
    match kind {
        "proto" => "text/plain; charset=utf-8",
        "dataset_csv" => "text/csv; charset=utf-8",
        "url" => "text/uri-list",
        _ => "application/octet-stream",
    }
}

fn build_content_disposition(delivery: &str, filename: &str) -> String {
    let ascii_fallback: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe_ascii = if ascii_fallback.is_empty() {
        "download.bin".to_string()
    } else {
        ascii_fallback
    };
    let encoded = utf8_percent_encode(filename, RFC5987_ENCODE_SET).to_string();
    format!("{delivery}; filename=\"{safe_ascii}\"; filename*=UTF-8''{encoded}")
}

fn is_truthy_query(raw: Option<String>) -> bool {
    raw.as_deref()
        .map(str::trim)
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
}

/// `GET /api/projects/{project_ref}/assets` — lists project assets (metadata only, optional `?kind=`).
pub async fn list_assets(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let kind_filter = match ctx.query_param("kind") {
        Some(raw) if !raw.trim().is_empty() => Some(validate_asset_kind(&raw)?),
        _ => None,
    };

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        r#"
        SELECT
            id, project_id, asset_key, kind, name, relative_path, mime_type,
            filename, sha256, size_bytes, object_id, url, delivery, metadata_json,
            canonical_hash, created_by, created_at, updated_at
        FROM simmock_assets
        WHERE project_id = 
        "#,
    );
    qb.push_bind(project.id);
    if let Some(ref k) = kind_filter {
        qb.push(" AND kind = ");
        qb.push_bind(k);
    }
    qb.push(" ORDER BY created_at DESC, id ASC");

    let items = qb
        .build_query_as::<AssetRecord>()
        .fetch_all(&ctx.state.pool)
        .await?;

    Ok(json_response(StatusCode::OK, &json!({ "items": items })))
}

/// `POST /api/projects/{project_ref}/assets` — uploads/registers a content-addressed asset or URL asset.
pub async fn create_asset(
    ctx: &RequestContext,
    project_ref: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let body: CreateAssetRequest = ctx.parse_json()?;
    let asset_key = validate_asset_key(&body.asset_key)?;
    let kind = validate_asset_kind(&body.kind)?;

    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(ServerError::validation_failed(
            "资源名称不能为空",
            "Asset name must not be empty",
        ));
    }
    validate_max_chars(&name, 120, "资源名称", "Asset name")?;

    let filename = validate_filename(&body.filename)?;
    let relative_path = validate_relative_path(body.relative_path.as_deref().unwrap_or(""))?;
    let delivery = validate_delivery(body.delivery.as_deref().unwrap_or("attachment"))?;

    let mime_type = body
        .mime_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_mime_for_kind(&kind))
        .to_string();
    validate_max_chars(&mime_type, 120, "MIME 类型", "mime_type")?;
    if mime_type.contains('\r') || mime_type.contains('\n') || mime_type.contains('\0') {
        return Err(ServerError::validation_failed(
            "mime_type 包含非法控制字符",
            "`mime_type` contains invalid control characters",
        ));
    }

    let metadata_json = body.metadata_json.unwrap_or_else(|| json!({}));
    if !metadata_json.is_object() {
        return Err(ServerError::validation_failed(
            "metadata_json 必须为 JSON 对象",
            "`metadata_json` must be a JSON object",
        ));
    }

    let creator_id = principal.as_user().map(|u| u.user_id);

    let (sha256_hex, size_bytes, stored_url, content_bytes_opt): (
        String,
        i64,
        Option<String>,
        Option<Vec<u8>>,
    ) = if kind == "url" {
        if body.content_text.is_some() || body.content_b64.is_some() {
            return Err(ServerError::validation_failed(
                "url 类型资源不允许提交 content_text 或 content_b64",
                "URL assets must not specify `content_text` or `content_b64`",
            ));
        }
        let raw_url = body
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ServerError::validation_failed(
                    "url 类型资源必须提供合法的 url",
                    "URL assets require a non-empty `url`",
                )
            })?;
        validate_max_chars(raw_url, 2048, "资源 URL", "url")?;
        let parsed = Url::parse(raw_url).map_err(|_| {
            ServerError::validation_failed(
                "资源 url 格式无效",
                "Invalid asset `url` format",
            )
        })?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            return Err(ServerError::validation_failed(
                "资源 url 仅支持包含主机名的 http 或 https 协议",
                "Asset `url` must use http or https scheme with a valid host",
            ));
        }
        let digest = hex::encode(Sha256::digest(raw_url.as_bytes()));
        (digest, 0, Some(raw_url.to_string()), None)
    } else {
        if body
            .url
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(ServerError::validation_failed(
                "非 url 类型资源不应设置 url 字段",
                "Non-URL assets must not set `url`",
            ));
        }
        let bytes = match (body.content_text, body.content_b64) {
            (Some(text), None) => text.into_bytes(),
            (None, Some(b64)) => BASE64_STANDARD.decode(b64.trim()).map_err(|_| {
                ServerError::validation_failed(
                    "content_b64 Base64 编码无效",
                    "Invalid base64 encoding in `content_b64`",
                )
            })?,
            (Some(_), Some(_)) => {
                return Err(ServerError::validation_failed(
                    "content_text 与 content_b64 不能同时提供",
                    "Provide either `content_text` or `content_b64`, not both",
                ));
            }
            (None, None) => {
                return Err(ServerError::validation_failed(
                    "必须提供 content_text 或 content_b64",
                    "Either `content_text` or `content_b64` must be provided",
                ));
            }
        };

        if bytes.len() > MAX_JSON_BODY_BYTES {
            return Err(ServerError::payload_too_large(MAX_JSON_BODY_BYTES));
        }

        let digest = hex::encode(Sha256::digest(&bytes));
        let len_i64 = i64::try_from(bytes.len()).map_err(|_| ServerError::internal_error())?;
        (digest, len_i64, None, Some(bytes))
    };

    let canonical_payload = AssetCanonicalPayload {
        asset_key: &asset_key,
        kind: &kind,
        name: &name,
        relative_path: &relative_path,
        mime_type: &mime_type,
        filename: &filename,
        sha256: &sha256_hex,
        size_bytes,
        url: stored_url.as_deref(),
        delivery: &delivery,
        metadata_json: &metadata_json,
    };
    let canonical_hash = simmock_protocol::canonical_sha256(&canonical_payload)
        .map_err(|_| ServerError::internal_error())?;

    let mut tx = ctx.state.pool.begin().await?;

    let object_id: Option<Uuid> = if let Some(content_bytes) = content_bytes_opt {
        let oid: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_storage_objects (source, content_bytes, mime, size_bytes, sha256, created_by)
            VALUES ('db', $1, $2, $3, $4, $5)
            ON CONFLICT (source, sha256) DO UPDATE
                SET mime = simmock_storage_objects.mime
            RETURNING id
            "#,
        )
        .bind(&content_bytes)
        .bind(&mime_type)
        .bind(size_bytes)
        .bind(&sha256_hex)
        .bind(creator_id)
        .fetch_one(&mut *tx)
        .await?;
        Some(oid)
    } else {
        None
    };

    let insert_res = sqlx::query_as::<_, AssetRecord>(
        r#"
        INSERT INTO simmock_assets (
            project_id, asset_key, kind, name, relative_path, mime_type,
            filename, sha256, size_bytes, object_id, url, delivery,
            metadata_json, canonical_hash, created_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
        RETURNING
            id, project_id, asset_key, kind, name, relative_path, mime_type,
            filename, sha256, size_bytes, object_id, url, delivery, metadata_json,
            canonical_hash, created_by, created_at, updated_at
        "#,
    )
    .bind(project.id)
    .bind(&asset_key)
    .bind(&kind)
    .bind(&name)
    .bind(&relative_path)
    .bind(&mime_type)
    .bind(&filename)
    .bind(&sha256_hex)
    .bind(size_bytes)
    .bind(object_id)
    .bind(&stored_url)
    .bind(&delivery)
    .bind(&metadata_json)
    .bind(&canonical_hash)
    .bind(creator_id)
    .fetch_one(&mut *tx)
    .await;

    let asset = match insert_res {
        Ok(rec) => rec,
        Err(err) => {
            if unique_violation_constraint(&err).is_some() {
                return Err(ServerError::conflict(
                    "同项目下已存在相同 asset_key 或 name 的资源",
                    "An asset with this `asset_key` or `name` already exists in the project",
                ));
            }
            if crate::routers::is_foreign_key_violation(&err) {
                return Err(ServerError::not_found(
                    "目标项目不存在或已被删除",
                    "Target project does not exist or was deleted",
                ));
            }
            return Err(ServerError::from(err));
        }
    };

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "asset.create", "asset")
            .with_project_id(Some(project.id))
            .with_target_id(asset.id.to_string())
            .with_detail(json!({
                "asset_key": asset.asset_key,
                "kind": asset.kind,
                "sha256": asset.sha256,
                "object_id": asset.object_id
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::CREATED,
        &json!({ "asset": asset }),
    ))
}

/// `GET /api/projects/{project_ref}/assets/{asset_id}` — returns metadata JSON or raw binary download (`?download=true`).
pub async fn get_asset(
    ctx: &RequestContext,
    project_ref: &str,
    asset_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let asset_id = parse_uuid_param(asset_id_raw, "资源 ID", "asset ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let asset = sqlx::query_as::<_, AssetRecord>(
        r#"
        SELECT
            id, project_id, asset_key, kind, name, relative_path, mime_type,
            filename, sha256, size_bytes, object_id, url, delivery, metadata_json,
            canonical_hash, created_by, created_at, updated_at
        FROM simmock_assets
        WHERE id = $1 AND project_id = $2
        "#,
    )
    .bind(asset_id)
    .bind(project.id)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("资源不存在", "Asset not found"))?;

    if is_truthy_query(ctx.query_param("download")) {
        let Some(object_id) = asset.object_id else {
            return Err(ServerError::not_found(
                "该资源没有可下载的二进制内容",
                "Asset has no stored binary content to download",
            ));
        };

        let content_bytes: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT content_bytes FROM simmock_storage_objects WHERE id = $1",
        )
        .bind(object_id)
        .fetch_optional(&ctx.state.pool)
        .await?
        .flatten();

        let bytes = content_bytes.ok_or_else(|| {
            ServerError::not_found(
                "底层存储对象内容不存在",
                "Stored object content not found",
            )
        })?;

        let mut resp = Response::new(Full::new(Bytes::from(bytes)));
        *resp.status_mut() = StatusCode::OK;

        let content_type_val = HeaderValue::from_str(&asset.mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
        resp.headers_mut().insert(CONTENT_TYPE, content_type_val);

        let disposition = build_content_disposition(&asset.delivery, &asset.filename);
        if let Ok(disp_val) = HeaderValue::from_str(&disposition) {
            resp.headers_mut().insert(CONTENT_DISPOSITION, disp_val);
        }
        resp.headers_mut().insert(
            HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        );
        return Ok(resp);
    }

    if asset.kind == "proto" && is_truthy_query(ctx.query_param("include_content")) {
        if let Some(object_id) = asset.object_id {
            let content_bytes: Option<Vec<u8>> = sqlx::query_scalar(
                "SELECT content_bytes FROM simmock_storage_objects WHERE id = $1",
            )
            .bind(object_id)
            .fetch_optional(&ctx.state.pool)
            .await?
            .flatten();
            if let Some(bytes) = content_bytes {
                if let Ok(text) = String::from_utf8(bytes) {
                    return Ok(json_response(
                        StatusCode::OK,
                        &json!({
                            "asset": asset,
                            "content_text": text
                        }),
                    ));
                }
            }
        }
    }

    Ok(json_response(StatusCode::OK, &json!({ "asset": asset })))
}

/// `DELETE /api/projects/{project_ref}/assets/{asset_id}` — deletes an asset metadata record.
pub async fn delete_asset(
    ctx: &RequestContext,
    project_ref: &str,
    asset_id_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let asset_id = parse_uuid_param(asset_id_raw, "资源 ID", "asset ID")?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    let mut tx = ctx.state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, (Uuid, String, String)>(
        "DELETE FROM simmock_assets WHERE id = $1 AND project_id = $2 RETURNING id, asset_key, name",
    )
    .bind(asset_id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerError::not_found("资源不存在", "Asset not found"))?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "asset.delete", "asset")
            .with_project_id(Some(project.id))
            .with_target_id(deleted.0.to_string())
            .with_detail(json!({
                "asset_key": deleted.1,
                "name": deleted.2
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({ "deleted": true, "id": deleted.0 }),
    ))
}

#[derive(Debug, FromRow)]
struct BlobHeadRow {
    size_bytes: i64,
    mime: String,
    filename: String,
    delivery: String,
}

#[derive(Debug, FromRow)]
struct BlobGetRow {
    content_bytes: Option<Vec<u8>>,
    mime: String,
    filename: String,
    delivery: String,
}

/// Validates that `raw` is a strict 64-character lowercase hexadecimal SHA-256 digest.
pub fn validate_sha256_hex(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.len() != 64
        || !trimmed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(ServerError::validation_failed(
            "sha256 必须为 64 位小写十六进制摘要",
            "`sha256` must be a 64-character lowercase hexadecimal digest",
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_mime_type(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("application/octet-stream".to_string());
    }
    validate_max_chars(trimmed, 120, "MIME 类型", "mime_type")?;
    if trimmed.contains('\r') || trimmed.contains('\n') || trimmed.contains('\0') {
        return Err(ServerError::validation_failed(
            "mime_type 包含非法控制字符",
            "`mime_type` contains invalid control characters",
        ));
    }
    Ok(trimmed.to_string())
}

fn apply_blob_response_headers(
    resp: &mut Response<Full<Bytes>>,
    mime: &str,
    size_bytes: usize,
    sha256: &str,
    delivery: &str,
    filename: &str,
) {
    let content_type_val = HeaderValue::from_str(mime)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    resp.headers_mut().insert(CONTENT_TYPE, content_type_val);

    if let Ok(len_val) = HeaderValue::from_str(&size_bytes.to_string()) {
        resp.headers_mut().insert(CONTENT_LENGTH, len_val);
    }
    if let Ok(etag_val) = HeaderValue::from_str(&format!("\"{sha256}\"")) {
        resp.headers_mut().insert(ETAG, etag_val);
    }
    let disposition = build_content_disposition(delivery, filename);
    if let Ok(disp_val) = HeaderValue::from_str(&disposition) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, disp_val);
    }
    resp.headers_mut().insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
}

/// `HEAD /api/projects/{project_ref}/assets/blobs/{sha256}` — checks project-owned blob existence (`Viewer+`).
pub async fn head_asset_blob(
    ctx: &RequestContext,
    project_ref: &str,
    sha256_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let sha256 = validate_sha256_hex(sha256_raw)?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let row = sqlx::query_as::<_, BlobHeadRow>(
        r#"
        SELECT o.size_bytes, o.mime, a.filename, a.delivery
        FROM simmock_assets a
        INNER JOIN simmock_storage_objects o ON o.id = a.object_id
        WHERE a.project_id = $1 AND a.sha256 = $2 AND o.content_bytes IS NOT NULL
        ORDER BY a.created_at ASC, a.id ASC
        LIMIT 1
        "#,
    )
    .bind(project.id)
    .bind(&sha256)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("资源二进制内容不存在", "Asset blob not found"))?;

    let mut resp = Response::new(Full::new(Bytes::new()));
    *resp.status_mut() = StatusCode::OK;
    let size_usize = usize::try_from(row.size_bytes.max(0)).unwrap_or(0);
    apply_blob_response_headers(
        &mut resp,
        &row.mime,
        size_usize,
        &sha256,
        &row.delivery,
        &row.filename,
    );
    Ok(resp)
}

/// `PUT /api/projects/{project_ref}/assets/blobs/{sha256}` — uploads content-addressed blob up to 32 MiB (`Member+`).
pub async fn put_asset_blob(
    ctx: &RequestContext,
    project_ref: &str,
    sha256_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let sha256 = validate_sha256_hex(sha256_raw)?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Member).await?;

    if ctx.body.len() > MAX_BLOB_BODY_BYTES {
        return Err(ServerError::payload_too_large(MAX_BLOB_BODY_BYTES));
    }

    let actual_sha256 = hex::encode(Sha256::digest(&ctx.body));
    if actual_sha256 != sha256 {
        return Err(ServerError::new(
            StatusCode::BAD_REQUEST,
            "server.sha256_mismatch",
            "上传内容实际 SHA-256 与请求路径摘要不匹配",
            "Uploaded blob SHA-256 digest does not match path parameter",
        ));
    }

    let mime_type = match ctx.query_param("mime_type") {
        Some(raw) if !raw.trim().is_empty() => validate_mime_type(&raw)?,
        _ => {
            let db_mime: Option<String> = sqlx::query_scalar(
                "SELECT mime_type FROM simmock_assets WHERE project_id = $1 AND sha256 = $2 ORDER BY created_at ASC LIMIT 1",
            )
            .bind(project.id)
            .bind(&sha256)
            .fetch_optional(&ctx.state.pool)
            .await?;
            match db_mime {
                Some(m) if !m.trim().is_empty() => validate_mime_type(&m)?,
                _ => "application/octet-stream".to_string(),
            }
        }
    };

    let size_bytes = i64::try_from(ctx.body.len()).map_err(|_| ServerError::internal_error())?;
    let creator_id = principal.as_user().map(|u| u.user_id);

    let mut tx = ctx.state.pool.begin().await?;
    let object_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_storage_objects (source, content_bytes, mime, size_bytes, sha256, created_by)
        VALUES ('db', $1, $2, $3, $4, $5)
        ON CONFLICT (source, sha256) DO UPDATE
            SET content_bytes = COALESCE(simmock_storage_objects.content_bytes, EXCLUDED.content_bytes),
                size_bytes = CASE
                    WHEN simmock_storage_objects.content_bytes IS NULL THEN EXCLUDED.size_bytes
                    ELSE simmock_storage_objects.size_bytes
                END
        RETURNING id
        "#,
    )
    .bind(ctx.body.as_ref())
    .bind(&mime_type)
    .bind(size_bytes)
    .bind(&sha256)
    .bind(creator_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| {
        if is_foreign_key_violation(&err) {
            ServerError::not_found("目标项目或用户不存在", "Target project or user not found")
        } else {
            ServerError::from(err)
        }
    })?;

    let linked_res = sqlx::query(
        r#"
        UPDATE simmock_assets
        SET object_id = $1, updated_at = NOW()
        WHERE project_id = $2 AND sha256 = $3 AND object_id IS NULL
        "#,
    )
    .bind(object_id)
    .bind(project.id)
    .bind(&sha256)
    .execute(&mut *tx)
    .await
    .map_err(|err| {
        if is_foreign_key_violation(&err) {
            ServerError::not_found("目标项目不存在", "Target project not found")
        } else {
            ServerError::from(err)
        }
    })?;

    record_audit_log(
        &mut *tx,
        AuditLogEntry::from_principal(&principal, "asset.blob_upload", "asset_blob")
            .with_project_id(Some(project.id))
            .with_target_id(object_id.to_string())
            .with_detail(json!({
                "sha256": sha256,
                "size_bytes": size_bytes,
                "mime_type": mime_type,
                "linked_assets": linked_res.rows_affected()
            }))
            .with_request_id(Some(ctx.request_id.clone()))
            .with_client_ip(ctx.client_ip.clone()),
    )
    .await?;

    tx.commit().await?;

    Ok(json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "sha256": sha256,
            "object_id": object_id,
            "size_bytes": size_bytes
        }),
    ))
}

/// `GET /api/projects/{project_ref}/assets/blobs/{sha256}` — downloads project-owned blob bytes (`Viewer+`).
pub async fn get_asset_blob(
    ctx: &RequestContext,
    project_ref: &str,
    sha256_raw: &str,
) -> Result<Response<Full<Bytes>>, ServerError> {
    let sha256 = validate_sha256_hex(sha256_raw)?;
    let principal = ctx.authenticate().await?;
    let project = resolve_project(&ctx.state.pool, project_ref).await?;
    let _access =
        authorize_project_access(&ctx.state.pool, &principal, &project, ProjectRole::Viewer).await?;

    let row = sqlx::query_as::<_, BlobGetRow>(
        r#"
        SELECT o.content_bytes, o.mime, a.filename, a.delivery
        FROM simmock_assets a
        INNER JOIN simmock_storage_objects o ON o.id = a.object_id
        WHERE a.project_id = $1 AND a.sha256 = $2 AND o.content_bytes IS NOT NULL
        ORDER BY a.created_at ASC, a.id ASC
        LIMIT 1
        "#,
    )
    .bind(project.id)
    .bind(&sha256)
    .fetch_optional(&ctx.state.pool)
    .await?
    .ok_or_else(|| ServerError::not_found("资源二进制内容不存在", "Asset blob not found"))?;

    let bytes = row
        .content_bytes
        .ok_or_else(|| ServerError::not_found("资源二进制内容不存在", "Asset blob not found"))?;
    let size_usize = bytes.len();

    let mut resp = Response::new(Full::new(Bytes::from(bytes)));
    *resp.status_mut() = StatusCode::OK;
    apply_blob_response_headers(
        &mut resp,
        &row.mime,
        size_usize,
        &sha256,
        &row.delivery,
        &row.filename,
    );
    Ok(resp)
}
