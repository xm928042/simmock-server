use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use sha2::{Digest, Sha256};
use simmock_runner::{RunnerHttpClient, RunnerHttpRequest, RunnerHttpResponse};
use simmock_template::OutboundCaller;
use sqlx::{Postgres, Transaction};
use url::Url;
use uuid::Uuid;

use crate::crypto;
use crate::error::ServerError;
use crate::settings_registry::{
    StorageBackendKind, S3_ACCESS_KEY_SETTING, S3_SECRET_KEY_SETTING,
};
use crate::state::AppState;

type HmacSha256 = Hmac<Sha256>;

const SETTINGS_HKDF_DOMAIN: &str = "system_settings";
const S3_TIMEOUT_MS: u64 = 60_000;

/// AWS SigV4 URI encoding set: everything except `A-Z a-z 0-9 - _ . ~` is percent-encoded.
const AWS_URI_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Debug, Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub path_prefix: String,
    pub access_key: String,
    pub secret_key: String,
}

fn setting_aad(key: &str) -> String {
    format!("simmock_system_settings:global:{key}")
}

/// Validates and builds a content-addressed storage key from a 64-char SHA-256 hex digest.
pub fn build_content_storage_key(sha256_hex: &str) -> Result<String, ServerError> {
    let trimmed = sha256_hex.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(ServerError::validation_failed(
            "底层存储对象 SHA-256 摘要格式无效",
            "Invalid SHA-256 digest for storage object key",
        ));
    }
    Ok(format!("blobs/{}/{}", &trimmed[..2], trimmed))
}

/// Resolves a relative `storage_key` strictly inside `storage_dir`, rejecting traversal or absolute paths.
pub fn resolve_safe_local_path(storage_dir: &Path, storage_key: &str) -> Result<PathBuf, ServerError> {
    let trimmed = storage_key.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err(ServerError::validation_failed(
            "本地存储对象路径无效",
            "Invalid local storage object key",
        ));
    }

    let rel = Path::new(trimmed);
    let mut normalized = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => normalized.push(part),
            _ => {
                return Err(ServerError::validation_failed(
                    "本地存储对象路径禁止目录穿越",
                    "Path traversal is forbidden in local storage object key",
                ));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(ServerError::validation_failed(
            "本地存储对象路径不能为空",
            "Local storage object key must not be empty",
        ));
    }
    Ok(storage_dir.join(normalized))
}

/// Loads and validates active S3 configuration + decrypted AK/SK credentials.
pub async fn load_s3_config(state: &AppState) -> Result<S3Config, ServerError> {
    let snap = state.settings_snapshot();
    let endpoint = snap.storage_s3_endpoint.trim().trim_end_matches('/').to_string();
    let bucket = snap.storage_s3_bucket.trim().to_string();
    let region = if snap.storage_s3_region.trim().is_empty() {
        "us-east-1".to_string()
    } else {
        snap.storage_s3_region.trim().to_string()
    };
    let path_prefix = snap.storage_s3_path_prefix.trim().trim_matches('/').to_string();

    if endpoint.is_empty() || bucket.is_empty() {
        return Err(ServerError::validation_failed(
            "S3 存储尚未配置完整的服务地址（endpoint）与存储桶（bucket）",
            "S3 storage endpoint and bucket must be configured before using S3 backend",
        ));
    }

    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT key, value_ciphertext FROM simmock_system_settings WHERE key IN ($1, $2) AND is_secret = TRUE",
    )
    .bind(S3_ACCESS_KEY_SETTING)
    .bind(S3_SECRET_KEY_SETTING)
    .fetch_all(&state.pool)
    .await?;

    let mut access_ct: Option<String> = None;
    let mut secret_ct: Option<String> = None;
    for (k, ct_opt) in rows {
        if k == S3_ACCESS_KEY_SETTING {
            access_ct = ct_opt.filter(|s| !s.is_empty());
        } else if k == S3_SECRET_KEY_SETTING {
            secret_ct = ct_opt.filter(|s| !s.is_empty());
        }
    }

    let (Some(ak_ct), Some(sk_ct)) = (access_ct, secret_ct) else {
        return Err(ServerError::validation_failed(
            "S3 存储凭据（Access Key / Secret Key）尚未配置，请先在系统设置中配置凭据",
            "S3 storage credentials are not configured; set Access Key and Secret Key in System Settings",
        ));
    };

    let access_key = crypto::decrypt_with_aad(
        &state.config.master_key,
        SETTINGS_HKDF_DOMAIN,
        &setting_aad(S3_ACCESS_KEY_SETTING),
        &ak_ct,
    )?;
    let secret_key = crypto::decrypt_with_aad(
        &state.config.master_key,
        SETTINGS_HKDF_DOMAIN,
        &setting_aad(S3_SECRET_KEY_SETTING),
        &sk_ct,
    )?;

    Ok(S3Config {
        endpoint,
        bucket,
        region,
        path_prefix,
        access_key,
        secret_key,
    })
}

fn encode_s3_key_segments(key: &str) -> String {
    key.split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| utf8_percent_encode(seg, AWS_URI_ENCODE_SET).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> Result<Vec<u8>, ServerError> {
    let mut mac = HmacSha256::new_from_slice(key).map_err(|_| ServerError::internal_error())?;
    mac.update(msg);
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Signs an S3 request using pure-Rust AWS SigV4 (`AWS4-HMAC-SHA256`), returning URL + headers.
pub fn build_sigv4_s3_request(
    method: &str,
    cfg: &S3Config,
    storage_key: &str,
    payload: &[u8],
    content_type: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(String, BTreeMap<String, String>), ServerError> {
    let clean_key = storage_key.trim().trim_start_matches('/');
    if clean_key.is_empty() {
        return Err(ServerError::validation_failed(
            "S3 对象键不能为空",
            "S3 object key must not be empty",
        ));
    }
    let full_key = if cfg.path_prefix.is_empty() {
        clean_key.to_string()
    } else {
        format!("{}/{}", cfg.path_prefix.trim_matches('/'), clean_key)
    };

    let base_url = Url::parse(&cfg.endpoint).map_err(|_| {
        ServerError::validation_failed("S3 服务地址格式无效", "Invalid S3 endpoint URL")
    })?;
    let host_str = base_url.host_str().ok_or_else(|| {
        ServerError::validation_failed("S3 服务地址缺少主机名", "S3 endpoint missing host")
    })?;
    let host_header = match base_url.port() {
        Some(p) => format!("{host_str}:{p}"),
        None => host_str.to_string(),
    };

    let base_path = base_url.path().trim_end_matches('/');
    let encoded_bucket = utf8_percent_encode(&cfg.bucket, AWS_URI_ENCODE_SET).to_string();
    let encoded_key = encode_s3_key_segments(&full_key);
    let canonical_uri = if base_path.is_empty() {
        format!("/{encoded_bucket}/{encoded_key}")
    } else {
        format!("{base_path}/{encoded_bucket}/{encoded_key}")
    };

    let mut target_url = base_url;
    target_url.set_path(&canonical_uri);
    target_url.set_query(None);
    target_url.set_fragment(None);

    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();
    let payload_hash = hex::encode(Sha256::digest(payload));

    let canonical_headers = format!(
        "host:{host_header}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let canonical_request_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));

    let credential_scope = format!("{date_stamp}/{}/s3/aws4_request", cfg.region);
    let string_to_sign =
        format!("AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{canonical_request_hash}");

    let k_secret = format!("AWS4{}", cfg.secret_key);
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes())?;
    let k_region = hmac_sha256(&k_date, cfg.region.as_bytes())?;
    let k_service = hmac_sha256(&k_region, b"s3")?;
    let k_signing = hmac_sha256(&k_service, b"aws4_request")?;
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes())?);

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
        cfg.access_key
    );

    let mut headers = BTreeMap::new();
    headers.insert("host".to_string(), host_header);
    headers.insert("x-amz-content-sha256".to_string(), payload_hash);
    headers.insert("x-amz-date".to_string(), amz_date);
    headers.insert("authorization".to_string(), authorization);
    if let Some(ct) = content_type {
        headers.insert("content-type".to_string(), ct.to_string());
    }

    Ok((target_url.to_string(), headers))
}

fn sanitize_s3_error_text(raw: &str, max_chars: usize) -> Option<String> {
    let mut normalized = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space && !normalized.is_empty() {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() > max_chars {
        let mut truncated: String = trimmed.chars().take(max_chars).collect();
        truncated.push_str("...");
        Some(truncated)
    } else {
        Some(trimmed.to_string())
    }
}

fn unescape_basic_xml(raw: &str) -> String {
    raw.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn extract_xml_tag_value(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end_rel = xml[start..].find(&close)?;
    let unescaped = unescape_basic_xml(&xml[start..start + end_rel]);
    sanitize_s3_error_text(&unescaped, 200)
}

fn summarize_s3_error_body(body: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    let slice = &body[..body.len().min(4096)];
    let text = String::from_utf8_lossy(slice);
    let code = extract_xml_tag_value(&text, "Code");
    let message = extract_xml_tag_value(&text, "Message");
    let detail = match (code.as_deref(), message.as_deref()) {
        (Some(c), Some(m)) => Some(format!("{c}: {m}")),
        (Some(c), None) => Some(c.to_string()),
        (None, Some(m)) => Some(m.to_string()),
        (None, None) => {
            if !text.trim_start().starts_with('<') {
                sanitize_s3_error_text(&text, 160)
            } else {
                None
            }
        }
    };
    (code, message, detail)
}

fn build_s3_status_error(
    op: &str,
    op_zh: &str,
    cfg: &S3Config,
    storage_key: &str,
    resp: &RunnerHttpResponse,
) -> ServerError {
    let (code, message, detail) = summarize_s3_error_body(&resp.body);
    tracing::warn!(
        op,
        status = resp.status,
        endpoint = %cfg.endpoint,
        bucket = %cfg.bucket,
        region = %cfg.region,
        storage_key,
        s3_code = code.as_deref().unwrap_or(""),
        s3_message = message.as_deref().unwrap_or(""),
        "S3 storage request returned non-2xx status"
    );
    let (zh, en) = match detail {
        Some(d) => (
            format!("S3 {op_zh}返回异常状态码 {}（{d}）", resp.status),
            format!("S3 storage {op} returned HTTP {} ({d})", resp.status),
        ),
        None => (
            format!("S3 {op_zh}返回异常状态码 {}", resp.status),
            format!("S3 storage {op} returned HTTP {}", resp.status),
        ),
    };
    ServerError::new(
        http::StatusCode::BAD_GATEWAY,
        "server.storage_s3_error",
        zh,
        en,
    )
}

/// 单次 S3 请求的最大尝试次数（含首次）。PUT/GET/DELETE 对内容寻址对象均幂等，可安全重试。
const S3_MAX_ATTEMPTS: u32 = 3;

/// 签名的 `x-amz-date` 在 R2/S3 的 15 分钟窗口内有效，重试沿用同一份签名请求即可。
async fn execute_s3_request(
    state: &AppState,
    req: RunnerHttpRequest,
    fail_zh: &str,
    fail_en: &str,
) -> Result<RunnerHttpResponse, ServerError> {
    let client = RunnerHttpClient::new(Arc::clone(&state.outbound_policy), OutboundCaller::RunnerStep);
    let mut attempt = 1u32;
    loop {
        match Box::pin(client.execute(req.clone())).await {
            Ok(resp) => return Ok(resp),
            Err(err) => {
                tracing::warn!(
                    error_code = %err.code,
                    error = %err.en,
                    attempt,
                    "S3 outbound HTTP request failed"
                );
                if err.code.starts_with("outbound.") {
                    return Err(ServerError::forbidden(err.zh, err.en));
                }
                if attempt < S3_MAX_ATTEMPTS {
                    tokio::time::sleep(std::time::Duration::from_millis(300 * u64::from(attempt))).await;
                    attempt += 1;
                    continue;
                }
                return Err(ServerError::new(
                    http::StatusCode::BAD_GATEWAY,
                    "server.storage_s3_error",
                    format!("{fail_zh}：{}", err.zh),
                    format!("{fail_en}: {}", err.en),
                ));
            }
        }
    }
}

async fn execute_s3_request_truncatable(
    state: &AppState,
    req: RunnerHttpRequest,
    fail_zh: &str,
    fail_en: &str,
) -> Result<(RunnerHttpResponse, bool), ServerError> {
    let client = RunnerHttpClient::new(Arc::clone(&state.outbound_policy), OutboundCaller::RunnerStep);
    let mut attempt = 1u32;
    loop {
        match Box::pin(client.execute_with_hop_truncatable(req.clone(), 0)).await {
            Ok(out) => return Ok(out),
            Err(err) => {
                tracing::warn!(
                    error_code = %err.code,
                    error = %err.en,
                    attempt,
                    "S3 outbound HTTP request failed"
                );
                if err.code.starts_with("outbound.") {
                    return Err(ServerError::forbidden(err.zh, err.en));
                }
                if attempt < S3_MAX_ATTEMPTS {
                    tokio::time::sleep(std::time::Duration::from_millis(300 * u64::from(attempt))).await;
                    attempt += 1;
                    continue;
                }
                return Err(ServerError::new(
                    http::StatusCode::BAD_GATEWAY,
                    "server.storage_s3_error",
                    format!("{fail_zh}：{}", err.zh),
                    format!("{fail_en}: {}", err.en),
                ));
            }
        }
    }
}

/// R2/S3 常在请求头阶段（鉴权失败等）就返回错误并关闭连接，而此时客户端仍在写请求体，
/// 传输层只会看到 `connection error` 而丢失真实响应。此处用一个不带请求体的签名 GET 探测，
/// 取回真实状态码与 S3 错误码，附在失败信息里。
async fn s3_probe_hint(state: &AppState, cfg: &S3Config) -> Option<String> {
    let (url, headers) = build_sigv4_s3_request(
        "GET",
        cfg,
        "__simmock_probe__/connectivity",
        b"",
        None,
        Utc::now(),
    )
    .ok()?;
    let mut req = RunnerHttpRequest::new("GET", url);
    req.headers = headers;
    req.timeout_ms = Some(15_000);
    req.follow_redirects = false;
    req.max_response_bytes = 8 * 1024;
    let client = RunnerHttpClient::new(Arc::clone(&state.outbound_policy), OutboundCaller::RunnerStep);
    let (resp, _) = Box::pin(client.execute_with_hop_truncatable(req, 0)).await.ok()?;
    let (_, _, detail) = summarize_s3_error_body(&resp.body);
    let hint = match detail {
        Some(d) => format!("HTTP {}，{d}", resp.status),
        None => format!("HTTP {}", resp.status),
    };
    tracing::warn!(status = resp.status, hint = %hint, "S3 connectivity probe after upload transport failure");
    Some(hint)
}

async fn s3_put_object(
    state: &AppState,
    storage_key: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<(), ServerError> {
    let cfg = load_s3_config(state).await?;
    let (url, headers) =
        build_sigv4_s3_request("PUT", &cfg, storage_key, bytes, Some(mime), Utc::now())?;
    let mut req = RunnerHttpRequest::new("PUT", url);
    req.headers = headers;
    req.body = Some(bytes.to_vec());
    req.timeout_ms = Some(S3_TIMEOUT_MS);
    req.follow_redirects = false;

    let resp = match execute_s3_request(
        state,
        req,
        "上传对象至 S3 存储失败",
        "Failed to upload object to S3 storage",
    )
    .await
    {
        Ok(resp) => resp,
        Err(err) if err.code == "server.storage_s3_error" => {
            if let Some(hint) = s3_probe_hint(state, &cfg).await {
                return Err(ServerError::new(
                    err.status,
                    "server.storage_s3_error",
                    format!("{}（服务端探测：{hint}）", err.message_zh),
                    format!("{} (server probe: {hint})", err.message_en),
                ));
            }
            return Err(err);
        }
        Err(err) => return Err(err),
    };

    if !(200..300).contains(&resp.status) {
        return Err(build_s3_status_error("PUT", "存储写入", &cfg, storage_key, &resp));
    }
    Ok(())
}

async fn s3_get_object(state: &AppState, storage_key: &str) -> Result<Option<Vec<u8>>, ServerError> {
    let cfg = load_s3_config(state).await?;
    let (url, headers) =
        build_sigv4_s3_request("GET", &cfg, storage_key, b"", None, Utc::now())?;
    let mut req = RunnerHttpRequest::new("GET", url);
    req.headers = headers;
    req.timeout_ms = Some(S3_TIMEOUT_MS);
    req.follow_redirects = false;
    req.max_response_bytes = crate::http_app::MAX_BLOB_BODY_BYTES;

    let (resp, truncated) = execute_s3_request_truncatable(
        state,
        req,
        "从 S3 存储读取对象失败",
        "Failed to read object from S3 storage",
    )
    .await?;

    if truncated {
        return Err(ServerError::payload_too_large(
            crate::http_app::MAX_BLOB_BODY_BYTES,
        ));
    }

    if resp.status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&resp.status) {
        return Err(build_s3_status_error("GET", "存储读取", &cfg, storage_key, &resp));
    }
    Ok(Some(resp.body))
}

async fn s3_delete_object(state: &AppState, storage_key: &str) -> Result<(), ServerError> {
    let cfg = load_s3_config(state).await?;
    let (url, headers) =
        build_sigv4_s3_request("DELETE", &cfg, storage_key, b"", None, Utc::now())?;
    let mut req = RunnerHttpRequest::new("DELETE", url);
    req.headers = headers;
    req.timeout_ms = Some(S3_TIMEOUT_MS);
    req.follow_redirects = false;

    let resp = execute_s3_request(
        state,
        req,
        "删除 S3 存储对象失败",
        "Failed to delete object from S3 storage",
    )
    .await?;
    if resp.status == 404 || (200..300).contains(&resp.status) {
        Ok(())
    } else {
        Err(build_s3_status_error("DELETE", "删除对象", &cfg, storage_key, &resp))
    }
}

async fn write_local_object(storage_dir: &Path, storage_key: &str, bytes: &[u8]) -> Result<(), ServerError> {
    let target = resolve_safe_local_path(storage_dir, storage_key)?;
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|err| {
            tracing::error!(error = %err, "Failed to create local storage directory");
            ServerError::internal_error()
        })?;
    }
    if let Ok(meta) = tokio::fs::metadata(&target).await {
        if meta.len() == bytes.len() as u64 {
            return Ok(());
        }
    }
    let tmp_path = target.with_extension(format!("tmp-{}", Uuid::new_v4().simple()));
    tokio::fs::write(&tmp_path, bytes).await.map_err(|err| {
        tracing::error!(error = %err, "Failed to write temporary local storage object");
        ServerError::internal_error()
    })?;
    if let Err(err) = tokio::fs::rename(&tmp_path, &target).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        tracing::error!(error = %err, "Failed to finalize local storage object");
        return Err(ServerError::internal_error());
    }
    Ok(())
}

async fn acquire_storage_advisory_lock(
    tx: &mut Transaction<'_, Postgres>,
    source: &str,
    storage_key: &str,
) -> Result<(), ServerError> {
    let lock_key = format!("{source}:{storage_key}");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&lock_key)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn compensate_external_write(
    state: &AppState,
    backend: StorageBackendKind,
    storage_key: &str,
) {
    match backend {
        StorageBackendKind::Db => {}
        StorageBackendKind::Local => {
            if let Ok(path) = resolve_safe_local_path(&state.config.storage_dir, storage_key) {
                let _ = tokio::fs::remove_file(&path).await;
            }
        }
        StorageBackendKind::S3 => {
            let _ = s3_delete_object(state, storage_key).await;
        }
    }
}

/// Persists binary bytes and returns `(object_id, newly_written_external_locator)` so callers
/// must compensate external `local`/`s3` writes if a downstream DB insert or commit fails.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn store_object_tracked(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    backend: StorageBackendKind,
    _namespace: &str,
    sha256: &str,
    mime: &str,
    bytes: &[u8],
    created_by: Option<Uuid>,
) -> Result<(Uuid, Option<(StorageBackendKind, String)>), ServerError> {
    let storage_key = build_content_storage_key(sha256)?;
    let size_bytes = i64::try_from(bytes.len()).map_err(|_| ServerError::internal_error())?;

    acquire_storage_advisory_lock(tx, backend.as_str(), &storage_key).await?;

    let existing_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id
        FROM simmock_storage_objects
        WHERE source = $1
          AND sha256 = $2
          AND (content_bytes IS NOT NULL OR storage_key IS NOT NULL)
        LIMIT 1
        "#,
    )
    .bind(backend.as_str())
    .bind(sha256)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(oid) = existing_id {
        return Ok((oid, None));
    }

    let (db_bytes, wrote_external): (Option<&[u8]>, bool) = match backend {
        StorageBackendKind::Db => (Some(bytes), false),
        StorageBackendKind::Local => {
            write_local_object(&state.config.storage_dir, &storage_key, bytes).await?;
            (None, true)
        }
        StorageBackendKind::S3 => {
            s3_put_object(state, &storage_key, mime, bytes).await?;
            (None, true)
        }
    };

    let insert_res: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
        r#"
        INSERT INTO simmock_storage_objects (
            source, storage_key, content_bytes, mime, size_bytes, sha256, created_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (source, sha256) DO UPDATE
            SET storage_key = COALESCE(simmock_storage_objects.storage_key, EXCLUDED.storage_key),
                content_bytes = COALESCE(simmock_storage_objects.content_bytes, EXCLUDED.content_bytes),
                size_bytes = CASE
                    WHEN simmock_storage_objects.size_bytes = 0 THEN EXCLUDED.size_bytes
                    ELSE simmock_storage_objects.size_bytes
                END
        RETURNING id
        "#,
    )
    .bind(backend.as_str())
    .bind(&storage_key)
    .bind(db_bytes)
    .bind(mime)
    .bind(size_bytes)
    .bind(sha256)
    .bind(created_by)
    .fetch_one(&mut **tx)
    .await;

    match insert_res {
        Ok(id) => Ok((
            id,
            if wrote_external {
                Some((backend, storage_key))
            } else {
                None
            },
        )),
        Err(err) => {
            if wrote_external {
                compensate_external_write(state, backend, &storage_key).await;
            }
            Err(ServerError::from(err))
        }
    }
}

/// Reads stored binary bytes from `db`, `local`, or `s3` based on the row's `source`.
pub async fn read_storage_object(
    state: &AppState,
    source: &str,
    storage_key: Option<&str>,
    content_bytes: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, ServerError> {
    match source.trim().to_ascii_lowercase().as_str() {
        "db" => Ok(content_bytes),
        "local" => {
            let Some(key) = storage_key.map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(content_bytes);
            };
            let path = resolve_safe_local_path(&state.config.storage_dir, key)?;
            match tokio::fs::read(&path).await {
                Ok(data) => Ok(Some(data)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(content_bytes),
                Err(err) => {
                    tracing::error!(error = %err, "Failed to read local storage object");
                    Err(ServerError::internal_error())
                }
            }
        }
        "s3" => {
            let Some(key) = storage_key.map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(content_bytes);
            };
            s3_get_object(state, key).await
        }
        _ => Ok(content_bytes),
    }
}

/// Loads stored bytes by `simmock_storage_objects.id`, dispatching transparently across `db` / `local` / `s3`.
pub async fn load_object_bytes_by_id(
    state: &AppState,
    object_id: Uuid,
) -> Result<Option<Vec<u8>>, ServerError> {
    let row: Option<(String, Option<String>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT source, storage_key, content_bytes FROM simmock_storage_objects WHERE id = $1",
    )
    .bind(object_id)
    .fetch_optional(&state.pool)
    .await?;

    let Some((source, storage_key, content_bytes)) = row else {
        return Ok(None);
    };
    read_storage_object(state, &source, storage_key.as_deref(), content_bytes).await
}

/// Checks all reference tables inside `tx`; if unreferenced, deletes `simmock_storage_objects` and returns `(source, storage_key)`.
pub async fn delete_unreferenced_storage_object_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    object_id: Uuid,
) -> Result<Option<(String, Option<String>)>, ServerError> {
    let meta: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT source, storage_key FROM simmock_storage_objects WHERE id = $1",
    )
    .bind(object_id)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some((ref source, Some(ref key))) = meta {
        acquire_storage_advisory_lock(tx, &source.trim().to_ascii_lowercase(), key).await?;
    }

    let _locked: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM simmock_storage_objects WHERE id = $1 FOR UPDATE",
    )
    .bind(object_id)
    .fetch_optional(&mut **tx)
    .await?;

    let ref_count: i64 = sqlx::query_scalar(
        r#"
        SELECT
            (SELECT COUNT(*) FROM simmock_assets WHERE object_id = $1)
          + (SELECT COUNT(*) FROM simmock_ai_images WHERE object_id = $1 OR thumb_object_id = $1)
          + (SELECT COUNT(*) FROM simmock_users WHERE avatar_object_id = $1)
          + (SELECT COUNT(*) FROM simmock_comment_images WHERE storage_object_id = $1)
        "#,
    )
    .bind(object_id)
    .fetch_one(&mut **tx)
    .await?;

    if ref_count > 0 {
        return Ok(None);
    }

    let removed: Option<(String, Option<String>)> = sqlx::query_as(
        "DELETE FROM simmock_storage_objects WHERE id = $1 RETURNING source, storage_key",
    )
    .bind(object_id)
    .fetch_optional(&mut **tx)
    .await?;

    Ok(removed)
}

/// Collects distinct `simmock_storage_objects.id` referenced by comment images on any of `api_ids`
/// (including comments bound to the API itself or to examples belonging to those APIs).
pub async fn collect_comment_image_objects_for_apis(
    tx: &mut Transaction<'_, Postgres>,
    api_ids: &[Uuid],
) -> Result<Vec<Uuid>, ServerError> {
    if api_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT ci.storage_object_id
        FROM simmock_comment_images ci
        INNER JOIN simmock_comments c ON c.id = ci.comment_id
        WHERE c.api_id = ANY($1)
           OR c.example_id IN (
               SELECT e.id FROM simmock_api_examples e WHERE e.api_id = ANY($1)
           )
        "#,
    )
    .bind(api_ids)
    .fetch_all(&mut **tx)
    .await?;
    Ok(ids)
}

/// Collects distinct `simmock_storage_objects.id` referenced by comment images on any of `example_ids`.
pub async fn collect_comment_image_objects_for_examples(
    tx: &mut Transaction<'_, Postgres>,
    example_ids: &[Uuid],
) -> Result<Vec<Uuid>, ServerError> {
    if example_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT ci.storage_object_id
        FROM simmock_comment_images ci
        INNER JOIN simmock_comments c ON c.id = ci.comment_id
        WHERE c.example_id = ANY($1)
        "#,
    )
    .bind(example_ids)
    .fetch_all(&mut **tx)
    .await?;
    Ok(ids)
}

/// Attempts to reclaim each storage object ID inside `tx`, returning `(source, storage_key)` pairs
/// for physical post-commit deletion.
pub async fn reclaim_storage_objects_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    object_ids: &[Uuid],
) -> Result<Vec<(String, Option<String>)>, ServerError> {
    let mut pending = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for &oid in object_ids {
        if !seen.insert(oid) {
            continue;
        }
        if let Some(removed) = delete_unreferenced_storage_object_in_tx(tx, oid).await? {
            pending.push(removed);
        }
    }
    Ok(pending)
}

/// Best-effort cleanup of physical local/S3 storage objects after the database row has been deleted.
pub async fn delete_physical_object_best_effort(
    state: &AppState,
    source: &str,
    storage_key: Option<&str>,
) {
    let Some(key) = storage_key.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let normalized_source = source.trim().to_ascii_lowercase();
    if !matches!(normalized_source.as_str(), "local" | "s3") {
        return;
    }

    let mut tx = match state.pool.begin().await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(
                error = %err,
                storage_key = %key,
                "Skipped physical object cleanup after transaction start failure"
            );
            return;
        }
    };
    if let Err(err) = acquire_storage_advisory_lock(&mut tx, &normalized_source, key).await {
        tracing::warn!(
            error = %err,
            storage_key = %key,
            "Skipped physical object cleanup after advisory lock failure"
        );
        return;
    }

    // Hold the `(source, storage_key)` advisory lock across both the DB existence recheck and
    // physical deletion so concurrent `store_object_tracked` uploads serialize cleanly (P1-16).
    let still_referenced: bool = match sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM simmock_storage_objects WHERE source = $1 AND storage_key = $2)",
    )
    .bind(&normalized_source)
    .bind(key)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(exists) => exists,
        Err(err) => {
            tracing::warn!(
                error = %err,
                storage_key = %key,
                "Skipped physical object cleanup after database recheck failure"
            );
            return;
        }
    };
    if still_referenced {
        return;
    }

    match normalized_source.as_str() {
        "local" => {
            if let Ok(path) = resolve_safe_local_path(&state.config.storage_dir, key) {
                if let Err(err) = tokio::fs::remove_file(&path).await {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        tracing::warn!(error = %err, storage_key = %key, "Failed to delete local object file");
                    }
                }
            }
        }
        "s3" => {
            if let Err(err) = s3_delete_object(state, key).await {
                tracing::warn!(error = %err, storage_key = %key, "Failed to delete S3 object");
            }
        }
        _ => {}
    }
    drop(tx);
}

/// Scans local `blobs/` directory and deletes orphaned files older than `min_age_secs` not referenced by `simmock_storage_objects`.
pub async fn cleanup_orphan_local_objects(
    state: &AppState,
    min_age_secs: u64,
) -> Result<u64, ServerError> {
    let blobs_root = state.config.storage_dir.join("blobs");
    let Ok(mut level1) = tokio::fs::read_dir(&blobs_root).await else {
        return Ok(0);
    };

    let mut deleted: u64 = 0;
    let cutoff = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(min_age_secs))
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);

    while let Ok(Some(prefix_entry)) = level1.next_entry().await {
        let prefix_path = prefix_entry.path();
        if !prefix_path.is_dir() {
            continue;
        }
        let Ok(mut level2) = tokio::fs::read_dir(&prefix_path).await else {
            continue;
        };
        while let Ok(Some(file_entry)) = level2.next_entry().await {
            let file_path = file_entry.path();
            if !file_path.is_file() {
                continue;
            }
            let Ok(meta) = file_entry.metadata().await else {
                continue;
            };
            if meta.modified().is_ok_and(|mtime| mtime > cutoff) {
                continue;
            }
            let Some(prefix_name) = prefix_path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(file_name) = file_path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if file_name.contains(".tmp-") {
                let _ = tokio::fs::remove_file(&file_path).await;
                continue;
            }
            let storage_key = format!("blobs/{prefix_name}/{file_name}");
            let mut tx = state.pool.begin().await?;
            acquire_storage_advisory_lock(&mut tx, "local", &storage_key).await?;
            let referenced: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM simmock_storage_objects WHERE source = 'local' AND storage_key = $1)",
            )
            .bind(&storage_key)
            .fetch_one(&mut *tx)
            .await?;
            if !referenced && tokio::fs::remove_file(&file_path).await.is_ok() {
                deleted = deleted.saturating_add(1);
            }
            drop(tx);
        }
    }

    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use super::*;

    #[test]
    fn resolve_safe_local_path_rejects_traversal_and_resolves_nested_blob() {
        let root = Path::new("/tmp/simmock-storage-test");
        assert!(resolve_safe_local_path(root, "../secret").is_err());
        assert!(resolve_safe_local_path(root, "blobs/../../etc/passwd").is_err());
        assert!(resolve_safe_local_path(root, "blobs\\ab\\cd").is_err());
        assert!(resolve_safe_local_path(root, "").is_err());

        let ok = resolve_safe_local_path(root, "blobs/ab/abcdef").unwrap();
        assert_eq!(ok, root.join("blobs/ab/abcdef"));
    }

    #[test]
    fn build_sigv4_s3_request_produces_expected_auth_headers_and_canonical_path() {
        let cfg = S3Config {
            endpoint: "http://127.0.0.1:9000".to_string(),
            bucket: "simmock-bucket".to_string(),
            region: "cn-hangzhou".to_string(),
            path_prefix: "env/prod".to_string(),
            access_key: "AKIA_TEST_KEY".to_string(),
            secret_key: "SECRET_TEST_KEY".to_string(),
        };
        let ts = Utc.with_ymd_and_hms(2026, 12, 14, 1, 0, 0).unwrap();
        let (url, headers) = build_sigv4_s3_request(
            "PUT",
            &cfg,
            "blobs/ab/abcd",
            b"hello s3",
            Some("text/plain"),
            ts,
        )
        .unwrap();

        assert_eq!(url, "http://127.0.0.1:9000/simmock-bucket/env/prod/blobs/ab/abcd");
        assert_eq!(headers.get("host").map(String::as_str), Some("127.0.0.1:9000"));
        assert_eq!(
            headers.get("x-amz-date").map(String::as_str),
            Some("20261214T010000Z")
        );
        let auth = headers.get("authorization").expect("authorization header");
        assert!(auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIA_TEST_KEY/20261214/cn-hangzhou/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="
        ));
        assert!(!auth.contains("SECRET_TEST_KEY"));
    }

    #[tokio::test]
    async fn local_object_write_and_cleanup_roundtrip() {
        let root = std::env::temp_dir().join(format!(
            "simmock-local-storage-{}",
            Uuid::new_v4().simple()
        ));
        let sha = hex::encode(Sha256::digest(b"sample-payload"));
        let key = build_content_storage_key(&sha).unwrap();
        write_local_object(&root, &key, b"sample-payload")
            .await
            .expect("write local blob");

        let target = resolve_safe_local_path(&root, &key).unwrap();
        let read_back = tokio::fs::read(&target).await.expect("read back");
        assert_eq!(read_back, b"sample-payload");

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[test]
    fn summarize_s3_error_body_extracts_xml_code_and_message_without_leaking_keys() {
        let xml = concat!(
            "<Error>",
            "<Code>AuthorizationHeaderMalformed</Code>",
            "<Message>The region &apos;ENAM&apos; is wrong; expecting &apos;auto&apos;</Message>",
            "<AWSAccessKeyId>AKIA_DO_NOT_LEAK</AWSAccessKeyId>",
            "</Error>"
        );
        let (code, message, detail) = summarize_s3_error_body(xml.as_bytes());
        assert_eq!(code.as_deref(), Some("AuthorizationHeaderMalformed"));
        assert_eq!(
            message.as_deref(),
            Some("The region 'ENAM' is wrong; expecting 'auto'")
        );
        let detail_str = detail.expect("detail should be present");
        assert_eq!(
            detail_str,
            "AuthorizationHeaderMalformed: The region 'ENAM' is wrong; expecting 'auto'"
        );
        assert!(!detail_str.contains("AKIA_DO_NOT_LEAK"));
    }

    #[test]
    fn summarize_s3_error_body_handles_html_plain_text_empty_and_utf8_truncation() {
        assert_eq!(summarize_s3_error_body(b""), (None, None, None));
        assert_eq!(
            summarize_s3_error_body(b"<html><body>502 Bad Gateway</body></html>"),
            (None, None, None)
        );
        assert_eq!(
            summarize_s3_error_body(b"  upstream\nerror\ttext  "),
            (None, None, Some("upstream error text".to_string()))
        );
        let long_msg = format!(
            "<Error><Code>InvalidArgument</Code><Message>{}</Message></Error>",
            "错".repeat(250)
        );
        let (code, message, detail) = summarize_s3_error_body(long_msg.as_bytes());
        assert_eq!(code.as_deref(), Some("InvalidArgument"));
        let msg = message.expect("truncated utf8 message");
        assert!(msg.ends_with("..."));
        assert_eq!(msg.chars().count(), 203);
        assert!(detail.expect("detail").starts_with("InvalidArgument: "));
    }
}
