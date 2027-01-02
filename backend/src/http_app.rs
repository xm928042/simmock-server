use std::convert::Infallible;
use std::future::Future;
use std::io::Read as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use http::header::{ALLOW, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use percent_encoding::percent_decode_str;
use serde_json::Value;
use tower::Service;
use uuid::Uuid;

use crate::ai::stream::collect_box_body_to_full;
use crate::ai::MAX_AI_IMAGE_BYTES;
use crate::error::ServerError;
use crate::gateway::{self, BoxBody};
use crate::routers::{
    ai_actions, ai_assistant, ai_configs, ai_workflows, apis, assets, audit, auth, bank,
    comments, directories, environments, examples, health, logs, members, personal_sync, port,
    presets, projects, search, settings, sync, template, tokens, users, RequestContext,
};
use crate::state::AppState;

/// Hard ceiling for incoming JSON request bodies (1 MiB).
pub const MAX_JSON_BODY_BYTES: usize = 1_048_576;

/// Hard ceiling for user avatar uploads (`POST /api/auth/me/avatar`, 2 MiB).
pub const MAX_AVATAR_BODY_BYTES: usize = 2_097_152;

/// Hard ceiling for content-addressed asset blob uploads (`PUT .../assets/blobs/{sha256}`, 32 MiB).
pub const MAX_BLOB_BODY_BYTES: usize = 33_554_432;

static X_REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");
static X_TOTAL_COUNT_HEADER: HeaderName = HeaderName::from_static("x-total-count");

/// Serializes any JSON value into a standard UTF-8 HTTP response.
#[must_use]
pub fn json_response(status: StatusCode, payload: &Value) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::new(Full::new(Bytes::from(bytes)));
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp
}

/// Serializes any JSON value with an `X-Total-Count` pagination header.
#[must_use]
pub fn json_response_with_total(
    status: StatusCode,
    payload: &Value,
    total: i64,
) -> Response<Full<Bytes>> {
    let mut resp = json_response(status, payload);
    if let Ok(val) = HeaderValue::from_str(&total.to_string()) {
        resp.headers_mut().insert(X_TOTAL_COUNT_HEADER.clone(), val);
    }
    resp
}

fn attach_request_id_header(resp: &mut Response<Full<Bytes>>, request_id: &str) {
    if let Ok(val) = HeaderValue::from_str(request_id) {
        resp.headers_mut().insert(X_REQUEST_ID_HEADER.clone(), val);
    }
}

fn error_response_with_request_id(err: ServerError, request_id: &str) -> Response<Full<Bytes>> {
    let mut resp = err.with_request_id(request_id).into_http_response();
    attach_request_id_header(&mut resp, request_id);
    resp
}

fn method_not_allowed_response(
    method: &Method,
    allowed: &'static str,
    request_id: &str,
) -> Response<Full<Bytes>> {
    let mut resp = error_response_with_request_id(
        ServerError::method_not_allowed(method.as_str()),
        request_id,
    );
    resp.headers_mut()
        .insert(ALLOW, HeaderValue::from_static(allowed));
    resp
}

/// Extracts a safe `x-request-id` header or generates a fresh UUIDv4.
#[must_use]
pub fn resolve_request_id(headers: &HeaderMap) -> String {
    if let Some(raw) = headers.get(&X_REQUEST_ID_HEADER) {
        if let Ok(s) = raw.to_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 64
                && trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
            {
                return trimmed.to_string();
            }
        }
    }
    Uuid::new_v4().to_string()
}

fn parse_ip_candidate(raw: &str) -> Option<IpAddr> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Some(ip);
    }
    if let Ok(sock) = trimmed.parse::<SocketAddr>() {
        return Some(sock.ip());
    }
    if let Some(bracketed) = trimmed.strip_prefix('[') {
        if let Some((inside, _rest)) = bracketed.split_once(']') {
            if let Ok(ip) = inside.parse::<IpAddr>() {
                return Some(ip);
            }
        }
    }
    None
}

/// Safely extracts client IP, honoring proxy headers ONLY when `peer_addr` belongs to `trusted_proxies`.
#[must_use]
pub fn extract_client_ip(
    headers: &HeaderMap,
    peer_addr: Option<SocketAddr>,
    trusted_proxies: &[simmock_template::IpCidr],
) -> Option<String> {
    let peer_ip = peer_addr.map(|addr| addr.ip())?;
    let is_trusted_peer = !trusted_proxies.is_empty()
        && trusted_proxies.iter().any(|cidr| cidr.contains(peer_ip));
    if !is_trusted_peer {
        return Some(peer_ip.to_string());
    }

    if let Some(forwarded) = headers.get("forwarded").and_then(|v| v.to_str().ok()) {
        for entry in forwarded.split(',').rev() {
            for param in entry.split(';') {
                let param = param.trim();
                if let Some((k, v)) = param.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("for") {
                        if let Some(ip) = parse_ip_candidate(v) {
                            if !trusted_proxies.iter().any(|cidr| cidr.contains(ip)) {
                                return Some(ip.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        for candidate in xff.split(',').rev() {
            if let Some(ip) = parse_ip_candidate(candidate) {
                if !trusted_proxies.iter().any(|cidr| cidr.contains(ip)) {
                    return Some(ip.to_string());
                }
            }
        }
    }

    if let Some(x_real) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
        if let Some(ip) = parse_ip_candidate(x_real) {
            if !trusted_proxies.iter().any(|cidr| cidr.contains(ip)) {
                return Some(ip.to_string());
            }
        }
    }

    Some(peer_ip.to_string())
}

fn is_versioned_api_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/v") else {
        return false;
    };
    let digit_count = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_count == 0 {
        return false;
    }
    matches!(rest.as_bytes().get(digit_count), None | Some(b'/'))
}

fn decode_path_segments(raw_path: &str) -> Result<Vec<String>, ServerError> {
    if !raw_path.starts_with('/') {
        return Err(ServerError::not_found("路由不存在", "Route not found"));
    }
    let trimmed = &raw_path[1..];
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    for raw_seg in trimmed.split('/') {
        if raw_seg.is_empty() {
            return Err(ServerError::not_found("路由不存在", "Route not found"));
        }
        let decoded = percent_decode_str(raw_seg)
            .decode_utf8()
            .map_err(|_| {
                ServerError::bad_request(
                    "请求路径包含无效 UTF-8 编码",
                    "Request path contains invalid UTF-8 percent-encoding",
                )
            })?
            .into_owned();
        if decoded.is_empty()
            || decoded == "."
            || decoded == ".."
            || decoded.contains('/')
            || decoded.contains('\0')
        {
            return Err(ServerError::bad_request(
                "请求路径包含非法片段",
                "Request path contains invalid segment",
            ));
        }
        out.push(decoded);
    }
    Ok(out)
}

fn max_body_bytes_for_request(method: &Method, raw_path: &str) -> usize {
    if let Ok(segments) = decode_path_segments(raw_path) {
        let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
        if (*method == Method::PUT
            && matches!(refs.as_slice(), ["api", "projects", _, "assets", "blobs", _]))
            || (*method == Method::POST
                && matches!(refs.as_slice(), ["api", "projects", _, "assets", "upload"]))
        {
            return MAX_BLOB_BODY_BYTES;
        }
        if *method == Method::POST
            && matches!(refs.as_slice(), ["api", "ai", "assistant", "images"])
        {
            return MAX_AI_IMAGE_BYTES;
        }
        if *method == Method::POST && matches!(refs.as_slice(), ["api", "auth", "me", "avatar"]) {
            return MAX_AVATAR_BODY_BYTES;
        }
        if *method == Method::POST
            && matches!(
                refs.as_slice(),
                ["api", "projects", _, "comments", _, "images"]
            )
        {
            return comments::MAX_COMMENT_IMAGE_BYTES;
        }
    }
    MAX_JSON_BODY_BYTES
}

enum AiStreamRoute {
    Assistant,
    WorkflowPlan,
    OutlineConfirm(String),
    OutlineRevise(String),
}

fn match_ai_stream_route(method: &Method, raw_path: &str) -> Option<AiStreamRoute> {
    if *method != Method::POST {
        return None;
    }
    let segments = decode_path_segments(raw_path).ok()?;
    let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
    match refs.as_slice() {
        ["api", "ai", "assistant", "stream"] => Some(AiStreamRoute::Assistant),
        ["api", "ai", "workflows", "plan", "stream"] => Some(AiStreamRoute::WorkflowPlan),
        ["api", "ai", "workflows", "tasks", task_id, "outline", "confirm", "stream"] => {
            Some(AiStreamRoute::OutlineConfirm((*task_id).to_string()))
        }
        ["api", "ai", "workflows", "tasks", task_id, "outline", "revise", "stream"] => {
            Some(AiStreamRoute::OutlineRevise((*task_id).to_string()))
        }
        _ => None,
    }
}

async fn dispatch_ai_stream_route(
    state: AppState,
    peer_addr: Option<SocketAddr>,
    parts: http::request::Parts,
    body_bytes: Bytes,
    request_id: String,
    route: AiStreamRoute,
) -> Response<BoxBody> {
    let client_ip = extract_client_ip(&parts.headers, peer_addr, &state.config.trusted_proxies);
    let query_raw = parts.uri.query().unwrap_or_default().to_string();
    let ctx = RequestContext {
        state,
        request_id: request_id.clone(),
        client_ip,
        headers: parts.headers,
        query_raw,
        body: body_bytes,
    };
    let result: Result<Response<BoxBody>, ServerError> = match route {
        AiStreamRoute::Assistant => ai_assistant::stream_assistant_chat_box(&ctx).await,
        AiStreamRoute::WorkflowPlan => ai_workflows::plan_workflow_stream_box(&ctx).await,
        AiStreamRoute::OutlineConfirm(task_id) => {
            ai_workflows::confirm_outline_stream_box(&ctx, &task_id).await
        }
        AiStreamRoute::OutlineRevise(task_id) => {
            ai_workflows::revise_outline_stream_box(&ctx, &task_id).await
        }
    };
    let mut resp = match result {
        Ok(resp) => resp,
        Err(err) => error_response_with_request_id(err, &request_id).map(|body| body.boxed()),
    };
    gateway::attach_request_id_box(&mut resp, &request_id);
    resp
}

fn log_http_completed(
    method: &Method,
    raw_path: &str,
    status: StatusCode,
    request_id: &str,
    started_at: Instant,
) {
    let latency_ms = started_at.elapsed().as_millis();
    tracing::info!(
        method = %method,
        path = %raw_path,
        status = status.as_u16(),
        request_id = %request_id,
        latency_ms = %latency_ms,
        "HTTP request completed"
    );
}

async fn precheck_jwt_upload(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(), ServerError> {
    let principal =
        crate::auth::authenticate_request(&state.pool, &state.config.jwt_secret, headers).await?;
    let _user = principal.require_user_jwt()?;
    Ok(())
}

async fn precheck_comment_image_upload(
    state: &AppState,
    headers: &HeaderMap,
    raw_path: &str,
) -> Result<(), ServerError> {
    let segments = decode_path_segments(raw_path)?;
    let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
    let ["api", "projects", project_ref, "comments", comment_id_raw, "images"] = refs.as_slice()
    else {
        return Ok(());
    };
    crate::routers::parse_uuid_param(comment_id_raw, "评论 ID", "comment_id")?;
    let principal =
        crate::auth::authenticate_request(&state.pool, &state.config.jwt_secret, headers).await?;
    let project = crate::auth::resolve_project(&state.pool, project_ref).await?;
    let _access = crate::auth::authorize_project_access(
        &state.pool,
        &principal,
        &project,
        crate::auth::ProjectRole::Member,
    )
    .await?;
    Ok(())
}

async fn precheck_blob_upload(
    state: &AppState,
    headers: &HeaderMap,
    raw_path: &str,
) -> Result<(), ServerError> {
    let segments = decode_path_segments(raw_path)?;
    let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
    let project_ref = match refs.as_slice() {
        ["api", "projects", project_ref, "assets", "blobs", sha256_raw] => {
            assets::validate_sha256_hex(sha256_raw)?;
            *project_ref
        }
        ["api", "projects", project_ref, "assets", "upload"] => *project_ref,
        _ => return Ok(()),
    };
    let principal =
        crate::auth::authenticate_request(&state.pool, &state.config.jwt_secret, headers).await?;
    let project = crate::auth::resolve_project(&state.pool, project_ref).await?;
    let _access = crate::auth::authorize_project_access(
        &state.pool,
        &principal,
        &project,
        crate::auth::ProjectRole::Member,
    )
    .await?;
    Ok(())
}

fn check_content_length(headers: &HeaderMap, max_bytes: usize) -> Result<(), ServerError> {
    if let Some(val) = headers.get(CONTENT_LENGTH) {
        let len_str = val.to_str().map_err(|_| {
            ServerError::bad_request("无效的 Content-Length 头", "Invalid Content-Length header")
        })?;
        let parsed = len_str.trim().parse::<usize>().map_err(|_| {
            ServerError::bad_request("无效的 Content-Length 头", "Invalid Content-Length header")
        })?;
        if parsed > max_bytes {
            return Err(ServerError::payload_too_large(max_bytes));
        }
    }
    Ok(())
}

fn is_long_running_ai_route(raw_path: &str) -> bool {
    if !raw_path.starts_with("/api/ai/") {
        return false;
    }
    raw_path.ends_with("/plan")
        || raw_path.ends_with("/compile")
        || raw_path.ends_with("/replan")
        || raw_path.ends_with("/continue")
        || raw_path.ends_with("/execute")
        || raw_path.ends_with("/stream")
        || raw_path.ends_with("/test")
        || raw_path.ends_with("/models")
        || raw_path.ends_with("/outline/confirm")
        || raw_path.ends_with("/outline/revise")
        || raw_path.ends_with("/clarifications")
}

/// Unified `tower::Service` HTTP router for SimMock Server.
#[derive(Clone, Debug)]
pub struct SimMockHttpService {
    state: AppState,
    peer_addr: Option<SocketAddr>,
}

impl SimMockHttpService {
    /// Creates a new [`SimMockHttpService`] without a peer socket address (ideal for in-process tests).
    #[must_use]
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            peer_addr: None,
        }
    }

    /// Creates a new [`SimMockHttpService`] bound to a specific client socket address.
    #[must_use]
    pub fn with_peer_addr(state: AppState, peer_addr: Option<SocketAddr>) -> Self {
        Self { state, peer_addr }
    }

    async fn dispatch_parts(
        state: AppState,
        peer_addr: Option<SocketAddr>,
        parts: http::request::Parts,
        body_bytes: Bytes,
    ) -> Response<Full<Bytes>> {
        let started_at = Instant::now();
        let request_id = resolve_request_id(&parts.headers);
        let method = parts.method.clone();
        let raw_path = parts.uri.path().to_string();
        let query_raw = parts.uri.query().unwrap_or_default().to_string();
        let max_body_bytes = max_body_bytes_for_request(&method, &raw_path);

        if body_bytes.len() > max_body_bytes {
            return error_response_with_request_id(
                ServerError::payload_too_large(max_body_bytes),
                &request_id,
            );
        }

        let mut resp = if let Some(route) = match_ai_stream_route(&method, &raw_path) {
            let box_resp = Box::pin(dispatch_ai_stream_route(
                state,
                peer_addr,
                parts,
                body_bytes,
                request_id.clone(),
                route,
            ))
            .await;
            collect_box_body_to_full(box_resp).await
        } else {
            let client_ip =
                extract_client_ip(&parts.headers, peer_addr, &state.config.trusted_proxies);
            let ctx = RequestContext {
                state,
                request_id: request_id.clone(),
                client_ip,
                headers: parts.headers,
                query_raw,
                body: body_bytes,
            };

            let timeout_secs = if is_long_running_ai_route(&raw_path) {
                660
            } else {
                60
            };
            match tokio::time::timeout(
                Duration::from_secs(timeout_secs),
                Box::pin(route_request(&ctx, &method, &raw_path)),
            )
            .await
            {
                Ok(resp) => resp,
                Err(_) => error_response_with_request_id(
                    ServerError::new(
                        StatusCode::GATEWAY_TIMEOUT,
                        "server.request_timeout",
                        format!("请求处理超时（超过 {timeout_secs} 秒）"),
                        format!("Request processing timed out after {timeout_secs}s"),
                    ),
                    &request_id,
                ),
            }
        };
        attach_request_id_header(&mut resp, &request_id);
        log_http_completed(&method, &raw_path, resp.status(), &request_id, started_at);
        resp
    }
}

impl Service<Request<Full<Bytes>>> for SimMockHttpService {
    type Response = Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Request<Full<Bytes>>) -> Self::Future {
        let state = self.state.clone();
        let peer_addr = self.peer_addr;

        Box::pin(async move {
            let (parts, body) = req.into_parts();
            let request_id = resolve_request_id(&parts.headers);
            let max_body_bytes = max_body_bytes_for_request(&parts.method, parts.uri.path());

            if let Err(err) = check_content_length(&parts.headers, max_body_bytes) {
                return Ok(error_response_with_request_id(err, &request_id));
            }
            if max_body_bytes == MAX_BLOB_BODY_BYTES {
                if let Err(err) = precheck_blob_upload(&state, &parts.headers, parts.uri.path()).await {
                    return Ok(error_response_with_request_id(err, &request_id));
                }
            } else if max_body_bytes == MAX_AI_IMAGE_BYTES {
                if let Err(err) = ai_assistant::precheck_ai_image_upload_guard(&state, &parts.headers).await {
                    return Ok(error_response_with_request_id(err, &request_id));
                }
            } else if max_body_bytes == MAX_AVATAR_BODY_BYTES {
                if let Err(err) = precheck_jwt_upload(&state, &parts.headers).await {
                    return Ok(error_response_with_request_id(err, &request_id));
                }
            } else if max_body_bytes == comments::MAX_COMMENT_IMAGE_BYTES {
                if let Err(err) =
                    precheck_comment_image_upload(&state, &parts.headers, parts.uri.path()).await
                {
                    return Ok(error_response_with_request_id(err, &request_id));
                }
            }

            let collected = match body.collect().await {
                Ok(c) => c.to_bytes(),
                Err(_) => {
                    return Ok(error_response_with_request_id(
                        ServerError::bad_request("读取请求体失败", "Failed to read request body"),
                        &request_id,
                    ));
                }
            };

            if collected.len() > max_body_bytes {
                return Ok(error_response_with_request_id(
                    ServerError::payload_too_large(max_body_bytes),
                    &request_id,
                ));
            }

            if gateway::is_gateway_request(&parts.method, parts.uri.path(), &parts.headers) {
                let gw_resp = Box::pin(gateway::handle_gateway_request(
                    state,
                    peer_addr,
                    parts,
                    collected,
                    None,
                    request_id.clone(),
                ))
                .await;
                let (gw_parts, gw_body) = gw_resp.into_parts();
                let bytes = gw_body
                    .collect()
                    .await
                    .map(|c| c.to_bytes())
                    .unwrap_or_default();
                let mut full_resp = Response::from_parts(gw_parts, Full::new(bytes));
                attach_request_id_header(&mut full_resp, &request_id);
                return Ok(full_resp);
            }

            Ok(Self::dispatch_parts(state, peer_addr, parts, collected).await)
        })
    }
}

/// Streams a `hyper::body::Incoming` request with strict 1 MiB body protection and dispatches
/// either to the public multi-protocol Mock Gateway (`BoxBody` streaming/upgrades/HTTP2 trailers)
/// or to management `/api/...` routes via [`SimMockHttpService`].
pub async fn handle_incoming_request(
    state: AppState,
    peer_addr: Option<SocketAddr>,
    req: Request<Incoming>,
) -> Result<Response<BoxBody>, Infallible> {
    let started_at = Instant::now();
    let request_id = resolve_request_id(req.headers());
    let max_body_bytes = max_body_bytes_for_request(req.method(), req.uri().path());

    if let Err(err) = check_content_length(req.headers(), max_body_bytes) {
        return Ok(error_response_with_request_id(err, &request_id).map(|b| b.boxed()));
    }
    if max_body_bytes == MAX_BLOB_BODY_BYTES {
        if let Err(err) = precheck_blob_upload(&state, req.headers(), req.uri().path()).await {
            return Ok(error_response_with_request_id(err, &request_id).map(|b| b.boxed()));
        }
    } else if max_body_bytes == MAX_AI_IMAGE_BYTES {
        if let Err(err) = ai_assistant::precheck_ai_image_upload_guard(&state, req.headers()).await {
            return Ok(error_response_with_request_id(err, &request_id).map(|b| b.boxed()));
        }
    } else if max_body_bytes == MAX_AVATAR_BODY_BYTES {
        if let Err(err) = precheck_jwt_upload(&state, req.headers()).await {
            return Ok(error_response_with_request_id(err, &request_id).map(|b| b.boxed()));
        }
    } else if max_body_bytes == comments::MAX_COMMENT_IMAGE_BYTES {
        if let Err(err) =
            precheck_comment_image_upload(&state, req.headers(), req.uri().path()).await
        {
            return Ok(error_response_with_request_id(err, &request_id).map(|b| b.boxed()));
        }
    }

    if gateway::is_gateway_request(req.method(), req.uri().path(), req.headers())
        && gateway::is_ws_upgrade_headers(req.headers())
    {
        let mut builder = Request::builder()
            .method(req.method().clone())
            .uri(req.uri().clone())
            .version(req.version());
        if let Some(h) = builder.headers_mut() {
            *h = req.headers().clone();
        }
        let (parts, _) = builder
            .body(())
            .unwrap_or_else(|_| Request::new(()))
            .into_parts();
        let on_upgrade = hyper::upgrade::on(req);
        return Ok(Box::pin(gateway::handle_gateway_request(
            state,
            peer_addr,
            parts,
            Bytes::new(),
            Some(on_upgrade),
            request_id,
        ))
        .await);
    }

    if let Some(route) =
        gateway::reflection::detect_reflection_route(req.method(), req.uri(), req.headers())
    {
        let method = req.method().clone();
        let raw_path = req.uri().path().to_owned();
        let resp =
            Box::pin(gateway::reflection::handle_reflection_request(state, req, route, &request_id))
                .await;
        log_http_completed(&method, &raw_path, resp.status(), &request_id, started_at);
        return Ok(resp);
    }

    let (parts, mut body) = req.into_parts();
    let mut buf = BytesMut::new();
    while let Some(frame_res) = body.frame().await {
        match frame_res {
            Ok(frame) => {
                if let Some(chunk) = frame.data_ref() {
                    if buf.len().saturating_add(chunk.len()) > max_body_bytes {
                        return Ok(error_response_with_request_id(
                            ServerError::payload_too_large(max_body_bytes),
                            &request_id,
                        )
                        .map(|b| b.boxed()));
                    }
                    buf.extend_from_slice(chunk);
                }
            }
            Err(_) => {
                return Ok(error_response_with_request_id(
                    ServerError::bad_request("读取请求流失败", "Failed to read HTTP body stream"),
                    &request_id,
                )
                .map(|b| b.boxed()));
            }
        }
    }

    let body_bytes = buf.freeze();
    if gateway::is_gateway_request(&parts.method, parts.uri.path(), &parts.headers) {
        return Ok(Box::pin(gateway::handle_gateway_request(
            state,
            peer_addr,
            parts,
            body_bytes,
            None,
            request_id,
        ))
        .await);
    }

    if let Some(route) = match_ai_stream_route(&parts.method, parts.uri.path()) {
        let method = parts.method.clone();
        let raw_path = parts.uri.path().to_string();
        let resp = Box::pin(dispatch_ai_stream_route(
            state,
            peer_addr,
            parts,
            body_bytes,
            request_id.clone(),
            route,
        ))
        .await;
        log_http_completed(&method, &raw_path, resp.status(), &request_id, started_at);
        return Ok(resp);
    }

    Ok(SimMockHttpService::dispatch_parts(state, peer_addr, parts, body_bytes)
        .await
        .map(|b| b.boxed()))
}

async fn route_request(
    ctx: &RequestContext,
    method: &Method,
    raw_path: &str,
) -> Response<Full<Bytes>> {
    if is_versioned_api_path(raw_path) {
        return error_response_with_request_id(
            ServerError::not_found(
                "不支持带版本号的 API 路径，请使用无版本前缀 /api/...",
                "Versioned API paths are not supported; use unversioned /api/...",
            ),
            &ctx.request_id,
        );
    }

    let effective_path: &str = if ctx.state.config.static_dir.is_some()
        && matches!(*method, Method::GET | Method::HEAD)
        && raw_path.len() > 1
        && raw_path.ends_with('/')
        && !raw_path.ends_with("//")
    {
        let stripped = raw_path.trim_end_matches('/');
        if matches!(
            decode_path_segments(stripped)
                .ok()
                .and_then(|s| s.into_iter().next())
                .as_deref(),
            Some("api" | "mock")
        ) {
            raw_path
        } else {
            stripped
        }
    } else {
        raw_path
    };

    let segments = match decode_path_segments(effective_path) {
        Ok(segs) => segs,
        Err(err) => return error_response_with_request_id(err, &ctx.request_id),
    };

    let seg_refs: Vec<&str> = segments.iter().map(String::as_str).collect();
    if let ["api", seg, ..] = seg_refs.as_slice() {
        if let Some(rest) = seg.strip_prefix('v') {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                return error_response_with_request_id(
                    ServerError::not_found(
                        "不支持带版本号的 API 路径，请使用无版本前缀 /api/...",
                        "Versioned API paths are not supported; use unversioned /api/...",
                    ),
                    &ctx.request_id,
                );
            }
        }
    }
    let result: Result<Response<Full<Bytes>>, ServerError> = match seg_refs.as_slice() {
        ["mcp"] => crate::mcp::handle_mcp_http_request(ctx, method).await,
        [ver, "mcp", ..]
            if ver
                .strip_prefix('v')
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())) =>
        {
            return error_response_with_request_id(
                ServerError::not_found(
                    "不支持带版本号的 MCP 路径，请使用无版本前缀 /mcp",
                    "Versioned MCP paths are not supported; use unversioned /mcp",
                ),
                &ctx.request_id,
            );
        }
        ["llms.txt"] => match *method {
            Method::GET => template::llms_txt(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["llms-full.txt"] => match *method {
            Method::GET => template::llms_full_txt(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["llms", "guides", filename] => match *method {
            Method::GET => template::llms_guide_card(ctx, filename).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "health"] => match *method {
            Method::GET => Ok(health::get_health(ctx).await),
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "health", "ready"] => match *method {
            Method::GET => health::get_ready(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "auth", "setup"] => match *method {
            Method::POST => auth::setup(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "login"] => match *method {
            Method::POST => auth::login(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "logout"] => match *method {
            Method::POST => auth::logout(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "me"] => match *method {
            Method::GET => auth::me(ctx).await,
            Method::PATCH => auth::patch_me(ctx).await,
            _ => return method_not_allowed_response(method, "GET, PATCH", &ctx.request_id),
        },
        ["api", "auth", "me", "avatar"] => match *method {
            Method::POST => auth::upload_my_avatar(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "change-password"] => match *method {
            Method::POST => auth::change_password(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "desktop", "authorize"] => match *method {
            Method::POST => auth::desktop_authorize(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "desktop", "exchange"] => match *method {
            Method::POST => auth::desktop_exchange(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "desktop", "login"] => match *method {
            Method::POST => auth::desktop_login(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "auth", "tokens"] => match *method {
            Method::GET => tokens::list_user_tokens(ctx).await,
            Method::POST => tokens::create_user_token(ctx).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "auth", "tokens", token_id] => match *method {
            Method::DELETE => tokens::revoke_user_token(ctx, token_id).await,
            _ => return method_not_allowed_response(method, "DELETE", &ctx.request_id),
        },
        ["api", "personal", "sync"] => match *method {
            Method::GET => Box::pin(personal_sync::personal_sync_pull(ctx)).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "personal", "sync", "summary"] => match *method {
            Method::GET => Box::pin(personal_sync::personal_sync_summary(ctx)).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "personal", "sync", "push"] => match *method {
            Method::POST => Box::pin(personal_sync::personal_sync_push(ctx)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "search"] => match *method {
            Method::GET => search::global_search(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "template", "preview"] => match *method {
            Method::POST => template::preview(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "template", "validate"] => match *method {
            Method::POST => template::validate(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "template", "json-duplicates"] => match *method {
            Method::POST => template::json_duplicates(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "template", "try"] => match *method {
            Method::POST => template::try_expression(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "template", "resolve-vars"] => match *method {
            Method::POST => template::resolve_vars(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "template", "faker", "locales"] => match *method {
            Method::GET => template::faker_locales(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "template", "functions"] => match *method {
            Method::GET => template::functions(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "template", "manual"] => match *method {
            Method::GET => template::manual(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "users"] => match *method {
            Method::GET => users::list_users(ctx).await,
            Method::POST => users::create_user(ctx).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "users", "search"] => match *method {
            Method::GET => users::search_users(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "users", user_id] => match *method {
            Method::PATCH => users::patch_user(ctx, user_id).await,
            Method::DELETE => users::delete_user(ctx, user_id).await,
            _ => return method_not_allowed_response(method, "PATCH, DELETE", &ctx.request_id),
        },
        ["api", "users", user_id, "avatar"] => match *method {
            Method::GET => auth::get_user_avatar(ctx, user_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects"] => match *method {
            Method::GET => projects::list_projects(ctx).await,
            Method::POST => projects::create_project(ctx).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref] => match *method {
            Method::GET => projects::get_project(ctx, project_ref).await,
            Method::PATCH => projects::patch_project(ctx, project_ref).await,
            Method::DELETE => projects::delete_project(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, PATCH, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "members"] => match *method {
            Method::GET => members::list_members(ctx, project_ref).await,
            Method::POST => members::add_member(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "members", user_id] => match *method {
            Method::PATCH => members::patch_member(ctx, project_ref, user_id).await,
            Method::DELETE => members::delete_member(ctx, project_ref, user_id).await,
            _ => return method_not_allowed_response(method, "PATCH, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "tokens"] => match *method {
            Method::GET => tokens::list_tokens(ctx, project_ref).await,
            Method::POST => tokens::create_token(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "tokens", token_id] => match *method {
            Method::DELETE => tokens::revoke_token(ctx, project_ref, token_id).await,
            _ => return method_not_allowed_response(method, "DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "directories"] => match *method {
            Method::GET => directories::list_directories(ctx, project_ref).await,
            Method::POST => directories::create_directory(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "directories", dir_id] => match *method {
            Method::PATCH => directories::patch_directory(ctx, project_ref, dir_id).await,
            Method::DELETE => directories::delete_directory(ctx, project_ref, dir_id).await,
            _ => return method_not_allowed_response(method, "PATCH, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "apis"] => match *method {
            Method::GET => apis::list_apis(ctx, project_ref).await,
            Method::POST => apis::create_api(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "apis", api_id] => match *method {
            Method::GET => apis::get_api(ctx, project_ref, api_id).await,
            Method::PATCH => apis::patch_api(ctx, project_ref, api_id).await,
            Method::DELETE => apis::delete_api(ctx, project_ref, api_id).await,
            _ => return method_not_allowed_response(method, "GET, PATCH, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "apis", api_id, "example-hits"] => match *method {
            Method::GET => examples::get_example_hits(ctx, project_ref, api_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "apis", api_id, "examples"] => match *method {
            Method::GET => examples::list_examples(ctx, project_ref, api_id).await,
            Method::POST => examples::create_example(ctx, project_ref, api_id).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "apis", api_id, "examples", example_id] => match *method {
            Method::GET => examples::get_example(ctx, project_ref, api_id, example_id).await,
            Method::PATCH => examples::patch_example(ctx, project_ref, api_id, example_id).await,
            Method::DELETE => examples::delete_example(ctx, project_ref, api_id, example_id).await,
            _ => return method_not_allowed_response(method, "GET, PATCH, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "apis", api_id, "examples", example_id, "match-test"] => {
            match *method {
                Method::POST => {
                    Box::pin(examples::match_test(ctx, project_ref, api_id, example_id)).await
                }
                _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
            }
        }
        ["api", "projects", project_ref, "apis", api_id, "examples", example_id, "versions"] => {
            match *method {
                Method::GET => {
                    examples::list_example_versions(ctx, project_ref, api_id, example_id).await
                }
                _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
            }
        }
        ["api", "projects", project_ref, "apis", api_id, "examples", example_id, "versions", version_no, "rollback"] => {
            match *method {
                Method::POST => {
                    examples::rollback_example_version(
                        ctx,
                        project_ref,
                        api_id,
                        example_id,
                        version_no,
                    )
                    .await
                }
                _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
            }
        }
        ["api", "projects", project_ref, "examples", example_id, "image"] => match *method {
            Method::GET => examples::get_example_image(ctx, project_ref, example_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "assets"] => match *method {
            Method::GET => assets::list_assets(ctx, project_ref).await,
            Method::POST => assets::create_asset(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "assets", "upload"] => match *method {
            Method::POST => assets::upload_asset(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "assets", asset_id] => match *method {
            Method::GET => assets::get_asset(ctx, project_ref, asset_id).await,
            Method::DELETE => assets::delete_asset(ctx, project_ref, asset_id).await,
            _ => return method_not_allowed_response(method, "GET, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "assets", "blobs", sha256] => match *method {
            Method::HEAD => assets::head_asset_blob(ctx, project_ref, sha256).await,
            Method::PUT => assets::put_asset_blob(ctx, project_ref, sha256).await,
            Method::GET => assets::get_asset_blob(ctx, project_ref, sha256).await,
            _ => return method_not_allowed_response(method, "HEAD, PUT, GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "environments"] => match *method {
            Method::GET => environments::list_environments(ctx, project_ref).await,
            Method::POST => environments::create_environment(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "environments", env_id] => match *method {
            Method::GET => environments::get_environment(ctx, project_ref, env_id).await,
            Method::PATCH => environments::patch_environment(ctx, project_ref, env_id).await,
            Method::DELETE => environments::delete_environment(ctx, project_ref, env_id).await,
            _ => {
                return method_not_allowed_response(
                    method,
                    "GET, PATCH, DELETE",
                    &ctx.request_id,
                )
            }
        },
        ["api", "projects", project_ref, "sync", "pull"] => match *method {
            Method::GET => Box::pin(sync::sync_pull(ctx, project_ref)).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "sync", "push"] => match *method {
            Method::POST => Box::pin(sync::sync_push(ctx, project_ref)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "import-openapi"] => match *method {
            Method::POST => Box::pin(port::import_openapi(ctx, project_ref)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "comments"] => match *method {
            Method::GET => comments::list_comments(ctx, project_ref).await,
            Method::POST => comments::create_comment(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "comments", comment_id] => match *method {
            Method::DELETE => comments::delete_comment(ctx, project_ref, comment_id).await,
            _ => return method_not_allowed_response(method, "DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "comments", comment_id, "images"] => match *method {
            Method::POST => comments::upload_comment_image(ctx, project_ref, comment_id).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "comment-images", image_id] => match *method {
            Method::GET => comments::get_comment_image(ctx, project_ref, image_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "logs"] => match *method {
            Method::GET => logs::list_logs(ctx, project_ref).await,
            Method::DELETE => logs::clear_logs(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "logs", "stats"] => match *method {
            Method::GET => logs::get_log_stats(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "logs", log_id] => match *method {
            Method::GET => logs::get_log(ctx, project_ref, log_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "logs", log_id, "to-example"] => match *method {
            Method::POST => Box::pin(logs::log_to_example(ctx, project_ref, log_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "audit-logs"] => match *method {
            Method::GET => audit::list_global_audit_logs(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "audit-logs", "expired"] => match *method {
            Method::DELETE => audit::delete_expired_audit_logs(ctx).await,
            _ => return method_not_allowed_response(method, "DELETE", &ctx.request_id),
        },
        ["api", "audit-logs", audit_id] => match *method {
            Method::GET => audit::get_global_audit_log(ctx, audit_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "audit-logs", audit_id, "restore"] => match *method {
            Method::POST => Box::pin(audit::restore_global_audit_log(ctx, audit_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "audit-logs"] => match *method {
            Method::GET => audit::list_project_audit_logs(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "audit-logs", audit_id] => match *method {
            Method::GET => audit::get_project_audit_log(ctx, project_ref, audit_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "projects", project_ref, "audit-logs", audit_id, "restore"] => match *method {
            Method::POST => {
                Box::pin(audit::restore_project_audit_log(ctx, project_ref, audit_id)).await
            }
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "system", "settings"] => match *method {
            Method::GET => settings::list_settings(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "system", "settings", key] => match *method {
            Method::PUT => settings::put_setting(ctx, key).await,
            _ => return method_not_allowed_response(method, "PUT", &ctx.request_id),
        },
        ["api", "admin", "storage-credentials"] => match *method {
            Method::GET => settings::get_storage_credentials(ctx).await,
            Method::PUT => settings::put_storage_credentials(ctx).await,
            _ => return method_not_allowed_response(method, "GET, PUT", &ctx.request_id),
        },
        ["api", "datasource-presets"] => match *method {
            Method::GET => presets::list_presets(ctx).await,
            Method::POST => presets::create_preset(ctx).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "datasource-presets", preset_id] => match *method {
            Method::GET => presets::get_preset(ctx, preset_id).await,
            Method::PATCH => presets::patch_preset(ctx, preset_id).await,
            Method::DELETE => presets::delete_preset(ctx, preset_id).await,
            _ => {
                return method_not_allowed_response(
                    method,
                    "GET, PATCH, DELETE",
                    &ctx.request_id,
                )
            }
        },
        ["api", "datasource-presets", preset_id, "test"] => match *method {
            Method::POST => Box::pin(presets::test_preset(ctx, preset_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "datasource-presets", preset_id, "grants"] => match *method {
            Method::GET => presets::list_preset_grants(ctx, preset_id).await,
            Method::POST => presets::grant_preset_to_project(ctx, preset_id).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "datasource-presets", preset_id, "grants", project_ref] => match *method {
            Method::DELETE => presets::revoke_preset_grant(ctx, preset_id, project_ref).await,
            _ => return method_not_allowed_response(method, "DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "datasources"] => match *method {
            Method::GET => bank::list_datasources(ctx, project_ref).await,
            Method::POST => bank::create_datasource(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "datasources", ds_id] => match *method {
            Method::GET => bank::get_datasource(ctx, project_ref, ds_id).await,
            Method::PATCH => bank::patch_datasource(ctx, project_ref, ds_id).await,
            Method::DELETE => bank::delete_datasource(ctx, project_ref, ds_id).await,
            _ => {
                return method_not_allowed_response(
                    method,
                    "GET, PATCH, DELETE",
                    &ctx.request_id,
                )
            }
        },
        ["api", "projects", project_ref, "datasources", ds_id, "test"] => match *method {
            Method::POST => Box::pin(bank::test_datasource(ctx, project_ref, ds_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "datasources", ds_id, "user-grants"] => match *method {
            Method::GET => bank::list_user_grants(ctx, project_ref, ds_id).await,
            Method::POST => bank::add_user_grant(ctx, project_ref, ds_id).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "datasources", ds_id, "user-grants", user_id] => {
            match *method {
                Method::DELETE => bank::delete_user_grant(ctx, project_ref, ds_id, user_id).await,
                _ => return method_not_allowed_response(method, "DELETE", &ctx.request_id),
            }
        }
        ["api", "projects", project_ref, "bank", "sets"] => match *method {
            Method::GET => bank::list_bank_sets(ctx, project_ref).await,
            Method::POST => bank::create_bank_set(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank", "sets", set_id] => match *method {
            Method::PATCH => bank::patch_bank_set(ctx, project_ref, set_id).await,
            Method::DELETE => bank::delete_bank_set(ctx, project_ref, set_id).await,
            _ => return method_not_allowed_response(method, "PATCH, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank-variables"] => match *method {
            Method::GET => bank::list_bank_variables(ctx, project_ref).await,
            Method::POST => bank::create_bank_variable(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank-variables", "batch"] => match *method {
            Method::POST => bank::batch_create_bank_variables(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank-variables", var_id] => match *method {
            Method::PATCH => bank::patch_bank_variable(ctx, project_ref, var_id).await,
            Method::DELETE => bank::delete_bank_variable(ctx, project_ref, var_id).await,
            _ => return method_not_allowed_response(method, "PATCH, DELETE", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank-jsonpath-test"] => match *method {
            Method::POST => bank::test_jsonpath(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank-operations"] => match *method {
            Method::GET => bank::list_bank_operations(ctx, project_ref).await,
            Method::POST => bank::create_bank_operation(ctx, project_ref).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank-operations", "preview"] => match *method {
            Method::POST => Box::pin(bank::preview_bank_operation(ctx, project_ref)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "projects", project_ref, "bank-operations", op_id] => match *method {
            Method::GET => bank::get_bank_operation(ctx, project_ref, op_id).await,
            Method::PATCH => bank::patch_bank_operation(ctx, project_ref, op_id).await,
            Method::DELETE => bank::delete_bank_operation(ctx, project_ref, op_id).await,
            _ => {
                return method_not_allowed_response(
                    method,
                    "GET, PATCH, DELETE",
                    &ctx.request_id,
                )
            }
        },
        ["api", "projects", project_ref, "bank-operations", op_id, "execute"] => match *method {
            Method::POST => Box::pin(bank::execute_bank_operation(ctx, project_ref, op_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "providers"] => match *method {
            Method::GET => ai_configs::list_system_providers(ctx).await,
            Method::POST => ai_configs::create_system_provider(ctx).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "ai", "providers", config_id] => match *method {
            Method::GET => ai_configs::get_system_provider(ctx, config_id).await,
            Method::PUT | Method::PATCH => ai_configs::update_system_provider(ctx, config_id).await,
            Method::DELETE => ai_configs::delete_system_provider(ctx, config_id).await,
            _ => {
                return method_not_allowed_response(
                    method,
                    "GET, PUT, PATCH, DELETE",
                    &ctx.request_id,
                )
            }
        },
        ["api", "ai", "providers", config_id, "default"] => match *method {
            Method::PUT => ai_configs::set_default_system_provider(ctx, config_id).await,
            _ => return method_not_allowed_response(method, "PUT", &ctx.request_id),
        },
        ["api", "ai", "providers", config_id, "test"] => match *method {
            Method::POST => Box::pin(ai_configs::test_system_provider(ctx, config_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "providers", config_id, "grant-candidates"] => match *method {
            Method::GET => ai_configs::list_provider_grant_candidates(ctx, config_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "providers", config_id, "user-grants"] => match *method {
            Method::POST => ai_configs::grant_provider_users(ctx, config_id).await,
            Method::DELETE => ai_configs::revoke_provider_users(ctx, config_id).await,
            _ => return method_not_allowed_response(method, "POST, DELETE", &ctx.request_id),
        },
        ["api", "users", "me", "ai-configs"] => match *method {
            Method::GET => ai_configs::list_my_ai_configs(ctx).await,
            Method::POST => ai_configs::create_my_ai_config(ctx).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "users", "me", "ai-configs", config_id] => match *method {
            Method::GET => ai_configs::get_my_ai_config(ctx, config_id).await,
            Method::PUT | Method::PATCH => ai_configs::update_my_ai_config(ctx, config_id).await,
            Method::DELETE => ai_configs::delete_my_ai_config(ctx, config_id).await,
            _ => {
                return method_not_allowed_response(
                    method,
                    "GET, PUT, PATCH, DELETE",
                    &ctx.request_id,
                )
            }
        },
        ["api", "users", "me", "ai-configs", config_id, "test"] => match *method {
            Method::POST => Box::pin(ai_configs::test_my_ai_config(ctx, config_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "users", "me", "ai-config"] => match *method {
            Method::PUT => ai_configs::set_my_selected_ai_config(ctx).await,
            _ => return method_not_allowed_response(method, "PUT", &ctx.request_id),
        },
        ["api", "users", "me", "granted-ai-configs"] => match *method {
            Method::GET => ai_configs::list_my_granted_ai_configs(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "users", "me", "granted-ai-configs", config_id] => match *method {
            Method::PUT => ai_configs::set_my_granted_ai_config_pref(ctx, config_id).await,
            _ => return method_not_allowed_response(method, "PUT", &ctx.request_id),
        },
        ["api", "users", "me", "available-ai-configs"] => match *method {
            Method::GET => ai_configs::list_my_available_ai_configs(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "usage"] => match *method {
            Method::GET => ai_configs::list_ai_usage(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "assistant", "config"] => match *method {
            Method::GET => ai_assistant::get_assistant_config(ctx).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "assistant", "permissions"] => match *method {
            Method::GET => ai_assistant::get_assistant_permissions(ctx).await,
            Method::PUT => ai_assistant::put_assistant_permissions(ctx).await,
            _ => return method_not_allowed_response(method, "GET, PUT", &ctx.request_id),
        },
        ["api", "ai", "assistant", "conversations"] => match *method {
            Method::GET => ai_assistant::list_conversations(ctx).await,
            Method::POST => ai_assistant::create_conversation(ctx).await,
            _ => return method_not_allowed_response(method, "GET, POST", &ctx.request_id),
        },
        ["api", "ai", "assistant", "conversations", conv_id] => match *method {
            Method::GET => ai_assistant::get_conversation(ctx, conv_id).await,
            Method::PATCH => ai_assistant::rename_conversation(ctx, conv_id).await,
            Method::DELETE => ai_assistant::delete_conversation(ctx, conv_id).await,
            _ => return method_not_allowed_response(method, "GET, PATCH, DELETE", &ctx.request_id),
        },
        ["api", "ai", "assistant", "conversations", conv_id, "model"] => match *method {
            Method::PUT => ai_assistant::set_conversation_model(ctx, conv_id).await,
            _ => return method_not_allowed_response(method, "PUT", &ctx.request_id),
        },
        ["api", "ai", "assistant", "conversations", conv_id, "messages"] => match *method {
            Method::GET => ai_assistant::list_conversation_messages(ctx, conv_id).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "assistant", "images"] => match *method {
            Method::POST => ai_assistant::upload_ai_image(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "assistant", "images", image_id] => match *method {
            Method::GET => ai_assistant::get_ai_image(ctx, image_id).await,
            Method::DELETE => ai_assistant::delete_ai_image(ctx, image_id).await,
            _ => return method_not_allowed_response(method, "GET, DELETE", &ctx.request_id),
        },
        ["api", "ai", "assistant", "stream"] => {
            return method_not_allowed_response(method, "POST", &ctx.request_id);
        }
        ["api", "ai", "assistant", "actions", "grant"] => match *method {
            Method::POST => ai_actions::grant_action_capability(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "assistant", "actions", "preview"] => match *method {
            Method::POST => Box::pin(ai_actions::preview_action(ctx)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "assistant", "actions", "confirm-token"] => match *method {
            Method::POST => ai_actions::issue_confirm_token(ctx).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "assistant", "actions", "apply"] => match *method {
            Method::POST => Box::pin(ai_actions::apply_action(ctx)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "assistant", "actions", action_id, "undo"] => match *method {
            Method::POST => Box::pin(ai_actions::undo_action(ctx, action_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "plan"] => match *method {
            Method::POST => Box::pin(ai_workflows::plan_workflow(ctx)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "plan", "stream"] => {
            return method_not_allowed_response(method, "POST", &ctx.request_id);
        }
        ["api", "ai", "workflows", "tasks"] => match *method {
            Method::GET => Box::pin(ai_workflows::list_workflow_tasks(ctx)).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id] => match *method {
            Method::GET => Box::pin(ai_workflows::get_workflow_task(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "outline", "confirm"] => match *method {
            Method::POST => Box::pin(ai_workflows::confirm_outline(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "outline", "confirm", "stream"] => {
            let _ = task_id;
            return method_not_allowed_response(method, "POST", &ctx.request_id);
        }
        ["api", "ai", "workflows", "tasks", task_id, "outline", "revise"] => match *method {
            Method::POST => Box::pin(ai_workflows::revise_outline(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "outline", "revise", "stream"] => {
            let _ = task_id;
            return method_not_allowed_response(method, "POST", &ctx.request_id);
        }
        ["api", "ai", "workflows", "tasks", task_id, "clarifications"] => match *method {
            Method::POST => Box::pin(ai_workflows::answer_clarifications(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "steps", step_key, "input"] => match *method {
            Method::PATCH => Box::pin(ai_workflows::patch_step_input(ctx, task_id, step_key)).await,
            _ => return method_not_allowed_response(method, "PATCH", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "steps", step_key, "body"] => match *method {
            Method::GET => Box::pin(ai_workflows::get_step_body(ctx, task_id, step_key)).await,
            _ => return method_not_allowed_response(method, "GET", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "steps", step_key, "grant"] => match *method {
            Method::POST => {
                Box::pin(ai_workflows::grant_workflow_step(ctx, task_id, step_key)).await
            }
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "steps", step_key, "approve"] => {
            match *method {
                Method::POST => {
                    Box::pin(ai_workflows::approve_workflow_step(ctx, task_id, step_key)).await
                }
                _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
            }
        }
        ["api", "ai", "workflows", "tasks", task_id, "steps", step_key, "reject"] => match *method {
            Method::POST => {
                Box::pin(ai_workflows::reject_workflow_step(ctx, task_id, step_key)).await
            }
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "steps", step_key, "retry"] => match *method {
            Method::POST => {
                Box::pin(ai_workflows::retry_workflow_step(ctx, task_id, step_key)).await
            }
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "run"] => match *method {
            Method::POST => Box::pin(ai_workflows::run_workflow_step(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "checkpoints", step_key, "continue"] => {
            match *method {
                Method::POST => {
                    Box::pin(ai_workflows::continue_workflow_checkpoint(
                        ctx, task_id, step_key,
                    ))
                    .await
                }
                _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
            }
        }
        ["api", "ai", "workflows", "tasks", task_id, "checkpoints", step_key, "skip"] => {
            match *method {
                Method::POST => {
                    Box::pin(ai_workflows::skip_workflow_checkpoint(ctx, task_id, step_key)).await
                }
                _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
            }
        }
        ["api", "ai", "workflows", "tasks", task_id, "reconcile"] => match *method {
            Method::POST => Box::pin(ai_workflows::reconcile_workflow_task(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "effects", effect_id, "undo"] => {
            match *method {
                Method::POST => {
                    Box::pin(ai_workflows::undo_workflow_effect(ctx, task_id, effect_id)).await
                }
                _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
            }
        }
        ["api", "ai", "workflows", "tasks", task_id, "replan", "run"] => match *method {
            Method::POST => Box::pin(ai_workflows::run_replan(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "replan", "confirm"] => match *method {
            Method::POST => Box::pin(ai_workflows::confirm_replan(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "replan", "reject"] => match *method {
            Method::POST => Box::pin(ai_workflows::reject_replan(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "pause"] => match *method {
            Method::POST => Box::pin(ai_workflows::pause_workflow_task(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "resume"] => match *method {
            Method::POST => Box::pin(ai_workflows::resume_workflow_task(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        ["api", "ai", "workflows", "tasks", task_id, "cancel"] => match *method {
            Method::POST => Box::pin(ai_workflows::cancel_workflow_task(ctx, task_id)).await,
            _ => return method_not_allowed_response(method, "POST", &ctx.request_id),
        },
        _ => {
            if !matches!(seg_refs.first().copied(), Some("api" | "mock")) {
                if let Some(static_root) = ctx.state.config.static_dir.clone() {
                    let method_owned = method.clone();
                    let segments_owned = segments.clone();
                    let req_id = ctx.request_id.clone();
                    return tokio::task::spawn_blocking(move || {
                        serve_static_spa(&static_root, &method_owned, &segments_owned, &req_id)
                    })
                    .await
                    .unwrap_or_else(|_| {
                        error_response_with_request_id(
                            ServerError::new(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "server.static_error",
                                "静态资源读取失败",
                                "Failed to read static asset",
                            ),
                            &ctx.request_id,
                        )
                    });
                }
            }
            Err(ServerError::not_found("路由不存在", "Route not found"))
        }
    };

    match result {
        Ok(resp) => resp,
        Err(err) => error_response_with_request_id(err, &ctx.request_id),
    }
}

fn static_not_found(request_id: &str) -> Response<Full<Bytes>> {
    error_response_with_request_id(
        ServerError::not_found("静态资源不存在", "Static asset not found"),
        request_id,
    )
}

fn has_static_asset_extension(segment: &str) -> bool {
    let Some((_stem, ext)) = segment.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "js" | "mjs"
            | "css"
            | "map"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "svg"
            | "ico"
            | "woff"
            | "woff2"
            | "ttf"
            | "eot"
            | "otf"
            | "json"
            | "wasm"
            | "txt"
            | "xml"
            | "pdf"
            | "html"
            | "htm"
    )
}

fn static_content_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("eot") => "application/vnd.ms-fontobject",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn serve_static_file_response(
    canonical_root: &Path,
    canonical_file: &Path,
    method: &Method,
    request_id: &str,
) -> Response<Full<Bytes>> {
    let file = match std::fs::File::open(canonical_file) {
        Ok(f) => f,
        Err(_) => return static_not_found(request_id),
    };
    let mut buf = Vec::new();
    let limit = (MAX_BLOB_BODY_BYTES as u64).saturating_add(1);
    if file.take(limit).read_to_end(&mut buf).is_err() {
        return static_not_found(request_id);
    }
    if buf.len() > MAX_BLOB_BODY_BYTES {
        return error_response_with_request_id(
            ServerError::payload_too_large(MAX_BLOB_BODY_BYTES),
            request_id,
        );
    }

    let content_type = static_content_type(canonical_file);
    let len_str = buf.len().to_string();
    let body = if *method == Method::HEAD {
        Full::new(Bytes::new())
    } else {
        Full::new(Bytes::from(buf))
    };

    let rel = canonical_file.strip_prefix(canonical_root).ok();
    let is_immutable_asset = rel
        .and_then(|p| p.components().next())
        .and_then(|c| c.as_os_str().to_str())
        == Some("assets");
    let is_html = canonical_file
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "html" | "htm"));
    let cache_control = if is_html {
        "no-cache"
    } else if is_immutable_asset {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };

    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    if let Ok(hv) = HeaderValue::from_str(content_type) {
        resp.headers_mut().insert(CONTENT_TYPE, hv);
    }
    if let Ok(lv) = HeaderValue::from_str(&len_str) {
        resp.headers_mut().insert(CONTENT_LENGTH, lv);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    resp.headers_mut().insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    attach_request_id_header(&mut resp, request_id);
    resp
}

fn serve_static_spa(
    static_root: &Path,
    method: &Method,
    segments: &[String],
    request_id: &str,
) -> Response<Full<Bytes>> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return method_not_allowed_response(method, "GET, HEAD", request_id);
    }
    for seg in segments {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.contains('/')
            || seg.contains('\\')
            || seg.contains('\0')
            || seg.contains(':')
        {
            return static_not_found(request_id);
        }
    }

    let Ok(canonical_root) = std::fs::canonicalize(static_root) else {
        return static_not_found(request_id);
    };

    let candidate: PathBuf = if segments.is_empty() {
        canonical_root.join("index.html")
    } else {
        segments
            .iter()
            .fold(canonical_root.clone(), |acc, seg| acc.join(seg))
    };

    match std::fs::symlink_metadata(&candidate) {
        Ok(_) => {
            let Ok(canonical_target) = std::fs::canonicalize(&candidate) else {
                return static_not_found(request_id);
            };
            if !canonical_target.starts_with(&canonical_root) {
                return static_not_found(request_id);
            }
            if canonical_target.is_file() {
                return serve_static_file_response(
                    &canonical_root,
                    &canonical_target,
                    method,
                    request_id,
                );
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return static_not_found(request_id),
    }

    if segments.first().map(String::as_str) == Some("assets")
        || segments.last().is_some_and(|s| has_static_asset_extension(s))
    {
        return static_not_found(request_id);
    }

    let index_candidate = canonical_root.join("index.html");
    let Ok(canonical_index) = std::fs::canonicalize(&index_candidate) else {
        return static_not_found(request_id);
    };
    if !canonical_index.starts_with(&canonical_root) || !canonical_index.is_file() {
        return static_not_found(request_id);
    }
    serve_static_file_response(&canonical_root, &canonical_index, method, request_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioned_api_path_detection() {
        assert!(is_versioned_api_path("/api/v1/health"));
        assert!(is_versioned_api_path("/api/v2/users"));
        assert!(is_versioned_api_path("/api/v10"));
        assert!(!is_versioned_api_path("/api/health"));
        assert!(!is_versioned_api_path("/api/version"));
        assert!(!is_versioned_api_path("/api/v"));
    }

    #[test]
    fn request_id_and_client_ip_extraction() {
        let mut headers = HeaderMap::new();
        headers.insert("x-request-id", HeaderValue::from_static("req_abc-123:1"));
        assert_eq!(resolve_request_id(&headers), "req_abc-123:1");

        headers.insert("x-request-id", HeaderValue::from_static("bad value with spaces"));
        let generated = resolve_request_id(&headers);
        assert!(Uuid::parse_str(&generated).is_ok());

        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.195, 10.0.0.2"),
        );
        let untrusted_peer: SocketAddr = "198.51.100.44:54321".parse().unwrap();
        let trusted_peer: SocketAddr = "10.0.0.5:54321".parse().unwrap();
        let trusted = crate::config::parse_trusted_proxies("10.0.0.0/8").unwrap();

        // Untrusted peer or empty trusted list ignores spoofed XFF
        assert_eq!(extract_client_ip(&headers, None, &trusted), None);
        assert_eq!(
            extract_client_ip(&headers, Some(untrusted_peer), &[]).as_deref(),
            Some("198.51.100.44")
        );
        assert_eq!(
            extract_client_ip(&headers, Some(untrusted_peer), &trusted).as_deref(),
            Some("198.51.100.44")
        );

        // Trusted peer strips trusted proxy hops right-to-left
        assert_eq!(
            extract_client_ip(&headers, Some(trusted_peer), &trusted).as_deref(),
            Some("203.0.113.195")
        );

        headers.insert(
            "forwarded",
            HeaderValue::from_static("for=\"[2001:db8:cafe::17]:4711\";proto=https"),
        );
        assert_eq!(
            extract_client_ip(&headers, Some(trusted_peer), &trusted).as_deref(),
            Some("2001:db8:cafe::17")
        );
    }

    #[test]
    fn decode_path_segments_handles_percent_encoding_and_blocks_traversal() {
        let segs = decode_path_segments("/api/system/settings/ai.openai%3Adefault")
            .expect("valid percent-encoded segment");
        assert_eq!(segs, vec!["api", "system", "settings", "ai.openai:default"]);

        assert!(decode_path_segments("/api/users/..").is_err());
        assert!(decode_path_segments("/api/projects/a%2Fb").is_err());
    }

    #[tokio::test]
    async fn static_spa_hosting_serves_assets_fallbacks_and_blocks_api_mock_and_traversal() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use crate::config::ServerConfig;

        static STATIC_SEQ: AtomicUsize = AtomicUsize::new(0);
        let seq = STATIC_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "simmock_server_static_test_{}_{}",
            std::process::id(),
            seq
        ));
        let assets_dir = root.join("assets");
        std::fs::create_dir_all(&assets_dir).expect("create static assets dir");
        std::fs::write(root.join("index.html"), "<!doctype html><html><body>SimMock</body></html>")
            .expect("write index.html");
        std::fs::write(assets_dir.join("app.js"), "console.log('ok');").expect("write app.js");

        let outside = std::env::temp_dir().join(format!(
            "simmock_server_static_outside_{}_{}.txt",
            std::process::id(),
            seq
        ));
        std::fs::write(&outside, "TOP_SECRET").expect("write outside file");

        #[cfg(unix)]
        {
            let _ = std::os::unix::fs::symlink(&outside, assets_dir.join("leak.txt"));
        }

        let cfg = ServerConfig::new(
            "postgres://simmock:simmock@127.0.0.1:15432/simmock_test",
            "127.0.0.1:0",
            "jwt-secret",
            "master-key",
            3600,
            5,
        )
        .expect("config")
        .with_static_dir(Some(root.clone()));

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy(&cfg.database_url)
            .expect("lazy pool");
        let state = AppState::new(pool, cfg);
        let mut svc = SimMockHttpService::new(state);

        // 1. Root serves index.html with no-cache
        let req_root = Request::builder()
            .method(Method::GET)
            .uri("/")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let resp_root = svc.call(req_root).await.unwrap();
        assert_eq!(resp_root.status(), StatusCode::OK);
        assert_eq!(
            resp_root.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            resp_root.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );

        // 2. Asset GET & HEAD work with immutable caching and accurate Content-Length
        let req_js = Request::builder()
            .method(Method::GET)
            .uri("/assets/app.js")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let resp_js = svc.call(req_js).await.unwrap();
        assert_eq!(resp_js.status(), StatusCode::OK);
        assert_eq!(
            resp_js.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("application/javascript; charset=utf-8")
        );
        assert_eq!(
            resp_js.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("public, max-age=31536000, immutable")
        );

        let req_head = Request::builder()
            .method(Method::HEAD)
            .uri("/assets/app.js")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let resp_head = svc.call(req_head).await.unwrap();
        assert_eq!(resp_head.status(), StatusCode::OK);
        assert_eq!(
            resp_head.headers().get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()),
            Some("18")
        );
        assert!(resp_head.into_body().collect().await.unwrap().to_bytes().is_empty());

        // 3. SPA client routes (both without and with single trailing slash) fall back to index.html
        for spa_uri in ["/projects/demo/apis", "/projects/", "/projects/demo/apis/"] {
            let req_spa = Request::builder()
                .method(Method::GET)
                .uri(spa_uri)
                .body(Full::new(Bytes::new()))
                .unwrap();
            let resp_spa = svc.call(req_spa).await.unwrap();
            assert_eq!(resp_spa.status(), StatusCode::OK, "spa_uri={spa_uri}");
            let spa_bytes = resp_spa.into_body().collect().await.unwrap().to_bytes();
            assert!(std::str::from_utf8(&spa_bytes).unwrap().contains("SimMock"));
        }

        // 4. Missing asset, /assets/, /projects//, & /api/* MUST return 404 JSON via service, and /mock* MUST return 404 JSON in route_request.
        for missing_uri in [
            "/assets/missing.js",
            "/assets/",
            "/projects//",
            "/api/nonexistent",
            "/api",
            "/api/",
            "/%61pi/",
        ] {
            let req = Request::builder()
                .method(Method::GET)
                .uri(missing_uri)
                .body(Full::new(Bytes::new()))
                .unwrap();
            let resp = svc.call(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "uri={missing_uri}");
            assert_eq!(
                resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
                Some("application/json; charset=utf-8")
            );
        }
        for mock_uri in ["/mock", "/mock/", "/mock/nonexistent"] {
            let req = Request::builder()
                .method(Method::GET)
                .uri(mock_uri)
                .body(Full::new(Bytes::new()))
                .unwrap();
            let (parts, _body) = req.into_parts();
            let resp = SimMockHttpService::dispatch_parts(
                svc.state.clone(),
                None,
                parts,
                Bytes::new(),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "uri={mock_uri}");
            assert_eq!(
                resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
                Some("application/json; charset=utf-8")
            );
        }

        // 5. Symlink escape & traversal must be blocked with 404/400, never leaked
        #[cfg(unix)]
        {
            let req_leak = Request::builder()
                .method(Method::GET)
                .uri("/assets/leak.txt")
                .body(Full::new(Bytes::new()))
                .unwrap();
            let resp_leak = svc.call(req_leak).await.unwrap();
            assert_eq!(resp_leak.status(), StatusCode::NOT_FOUND);
        }
        let direct_trav = serve_static_spa(&root, &Method::GET, &["..".to_owned(), "etc".to_owned()], "r1");
        assert_eq!(direct_trav.status(), StatusCode::NOT_FOUND);

        // 6. Non-GET/HEAD method on static route returns 405 Method Not Allowed
        let req_post = Request::builder()
            .method(Method::POST)
            .uri("/projects/demo")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let resp_post = svc.call(req_post).await.unwrap();
        assert_eq!(resp_post.status(), StatusCode::METHOD_NOT_ALLOWED);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&outside);
    }
}
