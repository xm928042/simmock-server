//! gRPC Server Reflection (`grpc.reflection.v1` / `v1alpha`) over HTTP/2 h2c.
//!
//! Reflection is a bidirectional streaming RPC: clients send `ServerReflectionRequest`
//! frames and expect `ServerReflectionResponse` frames before closing the request
//! stream. This handler therefore bypasses the normal full-body buffering path in
//! `http_app` and pipes frames incrementally.
//!
//! Project routing follows the same rules as normal gRPC mock calls:
//! `x-simmock-project` metadata, `<project_code>.grpc.<domain>` authority, or the
//! `/mock/{project_code}/grpc.reflection...` path.
//!
//! Reflection is opt-in per gRPC API: only `(service, method_name)` pairs referenced
//! by gRPC APIs with `grpc_spec.use_reflection = true` are exposed via `list_services`,
//! `file_containing_symbol`, and `file_by_filename`. Non-enabled methods in the same
//! service are stripped from returned `FileDescriptorProto` definitions.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::convert::Infallible;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use http::header::{CONTENT_TYPE, HeaderName, HeaderValue};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::Incoming;
use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use prost::Message;
use prost_reflect::prost_types::FileDescriptorProto;
use prost_reflect::{DescriptorPool, FileDescriptor};
use simmock_runner::{encode_grpc_frame, DynamicProtoRegistry};
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};

use super::{grpc, BoxBody, GatewayProjectData};
use crate::state::AppState;

/// `grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo` path.
pub const REFLECTION_V1ALPHA_PATH: &str =
    "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo";
/// `grpc.reflection.v1.ServerReflection/ServerReflectionInfo` path.
pub const REFLECTION_V1_PATH: &str = "/grpc.reflection.v1.ServerReflection/ServerReflectionInfo";

const MAX_REFLECTION_FRAME_BYTES: usize = 64 * 1024;
const MAX_REFLECTION_CONCURRENT_STREAMS: usize = 64;
const MAX_REFLECTION_MESSAGES_PER_STREAM: usize = 64;
const REFLECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const REFLECTION_STREAM_DEADLINE: Duration = Duration::from_secs(120);
const GRPC_MESSAGE_ENCODE_SET: &AsciiSet = &CONTROLS.add(b'%').add(b'\r').add(b'\n');

static REFLECTION_SEMAPHORE: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_REFLECTION_CONCURRENT_STREAMS)));

// ---- Protobuf wire definitions for grpc.reflection.v1alpha / v1 (same shape) ----

#[derive(Clone, PartialEq, ::prost::Message)]
struct ServerReflectionRequest {
    #[prost(string, tag = "1")]
    host: String,
    #[prost(oneof = "server_reflection_request::MessageRequest", tags = "3, 4, 5, 6, 7")]
    message_request: Option<server_reflection_request::MessageRequest>,
}

mod server_reflection_request {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum MessageRequest {
        #[prost(string, tag = "3")]
        FileByFilename(String),
        #[prost(string, tag = "4")]
        FileContainingSymbol(String),
        #[prost(message, tag = "5")]
        FileContainingExtension(super::ExtensionRequest),
        #[prost(string, tag = "6")]
        AllExtensionNumbersOfType(String),
        #[prost(string, tag = "7")]
        ListServices(String),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct ExtensionRequest {
    #[prost(string, tag = "1")]
    containing_type: String,
    #[prost(int32, tag = "2")]
    extension_number: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct ServerReflectionResponse {
    #[prost(string, tag = "1")]
    valid_host: String,
    #[prost(message, optional, tag = "2")]
    original_request: Option<ServerReflectionRequest>,
    #[prost(
        oneof = "server_reflection_response::MessageResponse",
        tags = "4, 5, 6, 7"
    )]
    message_response: Option<server_reflection_response::MessageResponse>,
}

mod server_reflection_response {
    #[allow(clippy::enum_variant_names)]
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum MessageResponse {
        #[prost(message, tag = "4")]
        FileDescriptorResponse(super::FileDescriptorResponse),
        #[prost(message, tag = "5")]
        AllExtensionNumbersResponse(super::ExtensionNumberResponse),
        #[prost(message, tag = "6")]
        ListServicesResponse(super::ListServiceResponse),
        #[prost(message, tag = "7")]
        ErrorResponse(super::ErrorResponse),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct FileDescriptorResponse {
    #[prost(bytes = "vec", repeated, tag = "1")]
    file_descriptor_proto: Vec<Vec<u8>>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct ExtensionNumberResponse {
    #[prost(string, tag = "1")]
    base_type_name: String,
    #[prost(int32, repeated, tag = "2")]
    extension_number: Vec<i32>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct ListServiceResponse {
    #[prost(message, repeated, tag = "1")]
    service: Vec<ServiceResponse>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct ServiceResponse {
    #[prost(string, tag = "1")]
    name: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
struct ErrorResponse {
    #[prost(int32, tag = "1")]
    error_code: i32,
    #[prost(string, tag = "2")]
    error_message: String,
}

// ---- Routing ----

/// Resolved reflection request target. `mock_sub_path` is set when the request arrived as
/// `/mock/{project_code}/...`.
#[derive(Debug, Clone)]
pub struct ReflectionRoute {
    pub project_code: Option<String>,
    pub mock_sub_path: Option<String>,
}

fn reflection_path_matches(path: &str) -> bool {
    let trimmed = path.trim_end_matches('/');
    trimmed == REFLECTION_V1_PATH || trimmed == REFLECTION_V1ALPHA_PATH
}

fn reflection_path_suffix_matches(path: &str) -> bool {
    let trimmed = path.trim_end_matches('/');
    if reflection_path_matches(trimmed) {
        return true;
    }
    [REFLECTION_V1_PATH, REFLECTION_V1ALPHA_PATH]
        .iter()
        .any(|candidate| trimmed.strip_suffix(candidate).is_some())
}

/// Detects whether this HTTP request targets the gRPC reflection service.
#[must_use]
pub fn detect_reflection_route(
    method: &Method,
    uri: &http::Uri,
    headers: &HeaderMap,
) -> Option<ReflectionRoute> {
    if *method != Method::POST || !super::is_grpc_headers(headers) {
        return None;
    }
    let raw_path = uri.path();
    if raw_path == "/mock" || raw_path.starts_with("/mock/") {
        let (project_code, sub_path) = super::parse_mock_path(raw_path).ok()?;
        if reflection_path_suffix_matches(&sub_path) {
            return Some(ReflectionRoute {
                project_code: Some(project_code),
                mock_sub_path: Some(sub_path),
            });
        }
        return None;
    }
    if reflection_path_matches(raw_path) {
        return Some(ReflectionRoute {
            project_code: super::extract_grpc_project_code_from_headers_uri(headers, uri),
            mock_sub_path: None,
        });
    }
    None
}

/// Method-level reflection allowlist collected from project gRPC APIs with `use_reflection = true`.
///
/// Maps fully-qualified protobuf service name (e.g. `demo.Greeter`) to:
/// - `Some(methods)`: only the explicitly listed RPC method names are exposed
/// - `None`: all methods of that service are exposed (fallback when a legacy/service-only API
///   enables reflection with a non-empty service but no resolvable method name)
#[derive(Debug, Clone, Default)]
pub(crate) struct ReflectionScope {
    services: BTreeMap<String, Option<BTreeSet<String>>>,
}

impl ReflectionScope {
    pub(crate) fn is_empty(&self) -> bool {
        self.services.is_empty()
    }

    pub(crate) fn methods_for_service(&self, service_full_name: &str) -> Option<Option<&BTreeSet<String>>> {
        self.services.get(service_full_name).map(Option::as_ref)
    }

    pub(crate) fn allows_method(&self, service_full_name: &str, method_name: &str) -> bool {
        match self.services.get(service_full_name) {
            None => false,
            Some(None) => true,
            Some(Some(methods)) => methods.contains(method_name),
        }
    }

    pub(crate) fn service_has_enabled_method(
        &self,
        service: &prost_reflect::ServiceDescriptor,
    ) -> bool {
        match self.services.get(service.full_name()) {
            None => false,
            Some(None) => true,
            Some(Some(methods)) => service.methods().any(|method| methods.contains(method.name())),
        }
    }

    pub(crate) fn insert_service_method(&mut self, service: String, method: Option<String>) {
        match self.services.entry(service) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                let value = method.map(|m| {
                    let mut set = BTreeSet::new();
                    set.insert(m);
                    set
                });
                entry.insert(value);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => match method {
                None => {
                    entry.insert(None);
                }
                Some(m) => {
                    if let Some(methods) = entry.get_mut() {
                        methods.insert(m);
                    }
                }
            },
        }
    }
}

/// Method-level reflection scope exposed for a project: `(service, method_name)` pairs from gRPC
/// APIs with `use_reflection = true`.
#[must_use]
pub(crate) fn reflection_enabled_scope(data: &GatewayProjectData) -> ReflectionScope {
    let mut scope = ReflectionScope::default();
    for &idx in &data.grpc_apis {
        let Some(entry) = data.apis.get(idx) else {
            continue;
        };
        let Some(spec) = entry.spec.grpc.as_ref() else {
            continue;
        };
        if !spec.use_reflection {
            continue;
        }
        let mut service = spec
            .service
            .trim()
            .trim_start_matches('/')
            .trim_start_matches('.')
            .to_owned();
        let mut method = spec.method_name.trim().trim_start_matches('/').to_owned();
        if service.is_empty() || method.is_empty() {
            let trimmed_path = entry.spec.path.trim().trim_start_matches('/');
            if let Some((path_service, path_method)) = trimmed_path.split_once('/') {
                let path_service = path_service.trim().trim_start_matches('.');
                let path_method = path_method.trim();
                if service.is_empty() && !path_service.is_empty() {
                    service = path_service.to_owned();
                }
                if method.is_empty() && !path_method.is_empty() && !path_method.contains('/') {
                    method = path_method.to_owned();
                }
            }
        }
        if service.is_empty() {
            continue;
        }
        if method.is_empty() {
            scope.insert_service_method(service, None);
        } else {
            scope.insert_service_method(service, Some(method));
        }
    }
    scope
}

// ---- Request handling ----

/// Handles a streaming gRPC reflection request. The incoming request body is consumed by a
/// background task so response frames can be flushed before the client half-closes.
pub async fn handle_reflection_request(
    state: AppState,
    req: Request<Incoming>,
    route: ReflectionRoute,
    request_id: &str,
) -> Response<BoxBody> {
    let Some(project_code) = route
        .project_code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .map(ToOwned::to_owned)
    else {
        return grpc::grpc_error_response(
            5,
            "Missing x-simmock-project header or <project_code>.grpc.<domain> authority",
            request_id,
        );
    };

    let entry = match super::load_cached_gateway_project(&state, &project_code).await {
        Ok(Some(entry)) => entry,
        Ok(None) => {
            return grpc::grpc_error_response(
                5,
                "Mock project not found or disabled",
                request_id,
            );
        }
        Err(_) => {
            return grpc::grpc_error_response(13, "Internal server error", request_id);
        }
    };

    if let Some(sub_path) = route.mock_sub_path.as_deref() {
        let effective = super::strip_base_path(&entry.data.normalized_base_path, sub_path)
            .unwrap_or_default();
        if !reflection_path_matches(&effective) {
            return grpc::grpc_error_response(
                5,
                "gRPC method not found (outside base_path)",
                request_id,
            );
        }
    }

    let scope = reflection_enabled_scope(&entry.data);
    if scope.is_empty() {
        return grpc::grpc_error_response(
            12,
            "gRPC server reflection is disabled for this project (enable 'Allow server reflection' on a gRPC API)",
            request_id,
        );
    }

    let registry = match super::get_or_compile_proto_registry(&state, &entry.data).await {
        Ok(Some(registry)) => registry,
        Ok(None) => {
            return grpc::grpc_error_response(
                13,
                "no compiled .proto descriptor registry configured for project",
                request_id,
            );
        }
        Err(err) => {
            let safe_msg = crate::crypto::scrub_secrets(&err.en);
            return grpc::grpc_error_response(13, &safe_msg, request_id);
        }
    };

    let Ok(permit) = Arc::clone(&REFLECTION_SEMAPHORE).try_acquire_owned() else {
        return grpc::grpc_error_response(
            8,
            "too many concurrent gRPC reflection streams",
            request_id,
        );
    };

    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(4);
    let body = req.into_body();
    tokio::spawn(async move {
        process_reflection_stream(body, tx, registry, scope, permit).await;
    });

    let response_stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let body = BodyExt::boxed(StreamBody::new(response_stream));
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/grpc")
        .body(body)
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()));
    super::attach_request_id_box(&mut resp, request_id);
    resp
}

async fn process_reflection_stream(
    mut body: Incoming,
    tx: mpsc::Sender<Result<Frame<Bytes>, Infallible>>,
    registry: Arc<DynamicProtoRegistry>,
    scope: ReflectionScope,
    _permit: OwnedSemaphorePermit,
) {
    let pool = registry.pool();
    let allowed_files = collect_allowed_files(pool, &scope);
    let mut buffer = BytesMut::new();
    let mut status: u32 = 0;
    let mut message = String::new();
    let mut message_count: usize = 0;
    let stream_deadline = tokio::time::Instant::now() + REFLECTION_STREAM_DEADLINE;

    'read: loop {
        let now = tokio::time::Instant::now();
        if now >= stream_deadline {
            status = 4;
            message = "reflection stream deadline exceeded".to_owned();
            break;
        }
        let wait = REFLECTION_IDLE_TIMEOUT.min(stream_deadline.saturating_duration_since(now));
        let next = match tokio::time::timeout(wait, body.frame()).await {
            Ok(item) => item,
            Err(_) => {
                status = 4;
                message = "reflection stream timed out".to_owned();
                break;
            }
        };
        match next {
            None => break,
            Some(Err(_)) => {
                status = 13;
                message = "failed to read HTTP/2 request stream".to_owned();
                break;
            }
            Some(Ok(frame)) => {
                let Some(data) = frame.data_ref() else {
                    continue;
                };
                if buffer.len().saturating_add(data.len()) > MAX_REFLECTION_FRAME_BYTES + 5 {
                    status = 8;
                    message = "reflection request buffer exceeds size limit".to_owned();
                    break;
                }
                buffer.extend_from_slice(data);
                loop {
                    if buffer.len() < 5 {
                        break;
                    }
                    let compressed = buffer[0];
                    let len = u32::from_be_bytes([buffer[1], buffer[2], buffer[3], buffer[4]]) as usize;
                    if compressed != 0 {
                        status = 12;
                        message = "compressed gRPC frames are not supported".to_owned();
                        break 'read;
                    }
                    if len > MAX_REFLECTION_FRAME_BYTES {
                        status = 8;
                        message = "reflection request frame exceeds size limit".to_owned();
                        break 'read;
                    }
                    if buffer.len() < 5 + len {
                        break;
                    }
                    message_count += 1;
                    if message_count > MAX_REFLECTION_MESSAGES_PER_STREAM {
                        status = 8;
                        message = "reflection stream message limit exceeded".to_owned();
                        break 'read;
                    }
                    let frame_bytes = buffer.split_to(5 + len);
                    let payload = &frame_bytes[5..];
                    match build_reflection_response(
                        pool,
                        &scope,
                        &allowed_files,
                        payload,
                    ) {
                        Ok(response_bytes) => {
                            let wire = encode_grpc_frame(&response_bytes);
                            if tx.send(Ok(Frame::data(Bytes::from(wire)))).await.is_err() {
                                return;
                            }
                        }
                        Err(err) => {
                            status = 13;
                            message = err;
                            break 'read;
                        }
                    }
                }
            }
        }
    }

    let mut trailers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&status.to_string()) {
        trailers.insert(HeaderName::from_static("grpc-status"), value);
    }
    if !message.is_empty() {
        let encoded = utf8_percent_encode(&message, GRPC_MESSAGE_ENCODE_SET).to_string();
        if let Ok(value) = HeaderValue::from_str(&encoded) {
            trailers.insert(HeaderName::from_static("grpc-message"), value);
        }
    }
    let _ = tx.send(Ok(Frame::trailers(trailers))).await;
}

fn collect_allowed_files(pool: &DescriptorPool, scope: &ReflectionScope) -> HashSet<String> {
    let mut allowed = HashSet::new();
    let mut queue = VecDeque::new();
    for service in pool.services() {
        if scope.service_has_enabled_method(&service) {
            queue.push_back(service.parent_file());
        }
    }
    while let Some(file) = queue.pop_front() {
        if !allowed.insert(file.name().to_owned()) {
            continue;
        }
        for dependency in file.dependencies() {
            if !allowed.contains(dependency.name()) {
                queue.push_back(dependency);
            }
        }
    }
    allowed
}

/// Decodes one `ServerReflectionRequest` payload and encodes the corresponding
/// `ServerReflectionResponse` payload.
fn build_reflection_response(
    pool: &DescriptorPool,
    scope: &ReflectionScope,
    allowed_files: &HashSet<String>,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let request = ServerReflectionRequest::decode(payload)
        .map_err(|err| format!("invalid ServerReflectionRequest: {err}"))?;
    let valid_host = request.host.clone();
    let original = request.clone();
    let response = match request.message_request {
        Some(server_reflection_request::MessageRequest::ListServices(_)) => {
            let service = pool
                .services()
                .filter(|service| scope.service_has_enabled_method(service))
                .map(|service| ServiceResponse {
                    name: service.full_name().to_owned(),
                })
                .collect();
            ServerReflectionResponse {
                valid_host,
                original_request: Some(original),
                message_response: Some(
                    server_reflection_response::MessageResponse::ListServicesResponse(
                        ListServiceResponse { service },
                    ),
                ),
            }
        }
        Some(server_reflection_request::MessageRequest::FileContainingSymbol(symbol)) => {
            match resolve_symbol_file(pool, scope, allowed_files, &symbol) {
                Some(file) => file_descriptor_response(
                    scope,
                    allowed_files,
                    valid_host,
                    original,
                    file,
                )?,
                None => error_response(
                    valid_host,
                    original,
                    5,
                    format!("Symbol not found: {symbol}"),
                ),
            }
        }
        Some(server_reflection_request::MessageRequest::FileByFilename(filename)) => {
            let trimmed = filename.trim();
            match pool
                .get_file_by_name(trimmed)
                .filter(|file| allowed_files.contains(file.name()))
            {
                Some(file) => file_descriptor_response(
                    scope,
                    allowed_files,
                    valid_host,
                    original,
                    file,
                )?,
                None => error_response(
                    valid_host,
                    original,
                    5,
                    format!("File not found: {filename}"),
                ),
            }
        }
        Some(server_reflection_request::MessageRequest::FileContainingExtension(_)) => {
            error_response(
                valid_host,
                original,
                12,
                "FileContainingExtension is not supported by this server",
            )
        }
        Some(server_reflection_request::MessageRequest::AllExtensionNumbersOfType(_)) => {
            error_response(
                valid_host,
                original,
                12,
                "AllExtensionNumbersOfType is not supported by this server",
            )
        }
        None => error_response(
            valid_host,
            original,
            3,
            "ServerReflectionRequest is missing message_request",
        ),
    };
    Ok(response.encode_to_vec())
}

fn error_response(
    valid_host: String,
    original: ServerReflectionRequest,
    error_code: i32,
    error_message: impl Into<String>,
) -> ServerReflectionResponse {
    ServerReflectionResponse {
        valid_host,
        original_request: Some(original),
        message_response: Some(server_reflection_response::MessageResponse::ErrorResponse(
            ErrorResponse {
                error_code,
                error_message: error_message.into(),
            },
        )),
    }
}

fn resolve_symbol_file(
    pool: &DescriptorPool,
    scope: &ReflectionScope,
    allowed_files: &HashSet<String>,
    symbol: &str,
) -> Option<FileDescriptor> {
    let symbol = symbol.trim().trim_start_matches('.');
    if symbol.is_empty() {
        return None;
    }
    let file = if let Some(service) = pool.get_service_by_name(symbol) {
        if !scope.service_has_enabled_method(&service) {
            return None;
        }
        Some(service.parent_file())
    } else if let Some((service_name, method_name)) = symbol.rsplit_once('.') {
        if let Some(service) = pool.get_service_by_name(service_name) {
            if !service.methods().any(|method| method.name() == method_name) {
                return None;
            }
            if !scope.allows_method(service.full_name(), method_name) {
                return None;
            }
            Some(service.parent_file())
        } else {
            None
        }
    } else {
        None
    };
    let resolved = file
        .or_else(|| pool.get_message_by_name(symbol).map(|m| m.parent_file()))
        .or_else(|| pool.get_enum_by_name(symbol).map(|e| e.parent_file()))
        .or_else(|| pool.get_extension_by_name(symbol).map(|e| e.parent_file()))?;
    allowed_files
        .contains(resolved.name())
        .then_some(resolved)
}

fn file_descriptor_response(
    scope: &ReflectionScope,
    allowed_files: &HashSet<String>,
    valid_host: String,
    original: ServerReflectionRequest,
    file: FileDescriptor,
) -> Result<ServerReflectionResponse, String> {
    let file_descriptor_proto = collect_file_descriptor_protos(scope, allowed_files, &file)?;
    Ok(ServerReflectionResponse {
        valid_host,
        original_request: Some(original),
        message_response: Some(
            server_reflection_response::MessageResponse::FileDescriptorResponse(
                FileDescriptorResponse {
                    file_descriptor_proto,
                },
            ),
        ),
    })
}

/// Collects the requested file plus all transitive dependencies (depth-first, deduplicated),
/// restricting output to `allowed_files` and stripping non-enabled services/methods from each file proto.
fn collect_file_descriptor_protos(
    scope: &ReflectionScope,
    allowed_files: &HashSet<String>,
    root: &FileDescriptor,
) -> Result<Vec<Vec<u8>>, String> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    let mut out = Vec::new();
    queue.push_back(root.clone());
    while let Some(file) = queue.pop_front() {
        let name = file.name().to_owned();
        if !allowed_files.contains(&name) || !visited.insert(name) {
            continue;
        }
        for dependency in file.dependencies() {
            if allowed_files.contains(dependency.name()) && !visited.contains(dependency.name()) {
                queue.push_back(dependency);
            }
        }
        let mut proto: FileDescriptorProto = file.file_descriptor_proto().clone();
        let pkg = proto.package.as_deref().unwrap_or("");
        proto.service.retain_mut(|svc| {
            let svc_name = svc.name.as_deref().unwrap_or("");
            let full = if pkg.is_empty() {
                svc_name.to_owned()
            } else {
                format!("{pkg}.{svc_name}")
            };
            match scope.methods_for_service(&full) {
                None => false,
                Some(None) => true,
                Some(Some(allowed_methods)) => {
                    svc.method.retain(|m| {
                        m.name
                            .as_deref()
                            .is_some_and(|name| allowed_methods.contains(name))
                    });
                    !svc.method.is_empty()
                }
            }
        });
        let encoded = proto.encode_to_vec();
        out.push(encoded);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use simmock_runner::DynamicProtoRegistry;
    use std::collections::BTreeMap;

    fn registry() -> DynamicProtoRegistry {
        let mut sources = BTreeMap::new();
        sources.insert(
            "common.proto".to_owned(),
            "syntax = \"proto3\"; package common; message Meta { string tag = 1; }".to_owned(),
        );
        sources.insert(
            "greeter.proto".to_owned(),
            r#"syntax = "proto3";
package demo;
import "common.proto";
message HelloRequest { string name = 1; common.Meta meta = 2; }
message HelloReply { string message = 1; }
service Greeter {
  rpc SayHello (HelloRequest) returns (HelloReply);
  rpc StreamHello (HelloRequest) returns (stream HelloReply);
}
"#
            .to_owned(),
        );
        DynamicProtoRegistry::from_proto_sources(&["greeter.proto"], &sources)
            .expect("compile test protos")
    }

    fn scope_services(list: &[&str]) -> ReflectionScope {
        let mut scope = ReflectionScope::default();
        for svc in list {
            scope.insert_service_method((*svc).to_owned(), None);
        }
        scope
    }

    fn scope_methods(entries: &[(&str, &[&str])]) -> ReflectionScope {
        let mut scope = ReflectionScope::default();
        for (svc, methods) in entries {
            for method in *methods {
                scope.insert_service_method((*svc).to_owned(), Some((*method).to_owned()));
            }
        }
        scope
    }

    fn decode_response(bytes: &[u8]) -> ServerReflectionResponse {
        ServerReflectionResponse::decode(bytes).expect("decode reflection response")
    }

    fn request_bytes(request: ServerReflectionRequest) -> Vec<u8> {
        request.encode_to_vec()
    }

    #[test]
    fn list_services_only_returns_enabled_services() {
        let registry = registry();
        let req = ServerReflectionRequest {
            host: "localhost:8000".to_owned(),
            message_request: Some(
                server_reflection_request::MessageRequest::ListServices(String::new()),
            ),
        };
        let enabled = scope_services(&["demo.Greeter"]);
        let allowed = collect_allowed_files(registry.pool(), &enabled);
        let out = build_reflection_response(
            registry.pool(),
            &enabled,
            &allowed,
            &request_bytes(req),
        )
        .expect("list services");
        let resp = decode_response(&out);
        assert_eq!(resp.valid_host, "localhost:8000");
        match resp.message_response.expect("message_response") {
            server_reflection_response::MessageResponse::ListServicesResponse(list) => {
                let names: Vec<String> = list.service.into_iter().map(|s| s.name).collect();
                assert_eq!(names, vec!["demo.Greeter".to_owned()]);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn list_services_filters_out_disabled_services() {
        let registry = registry();
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::ListServices(String::new()),
            ),
        };
        let enabled = scope_services(&["other.Service"]);
        let allowed = collect_allowed_files(registry.pool(), &enabled);
        let out = build_reflection_response(
            registry.pool(),
            &enabled,
            &allowed,
            &request_bytes(req),
        )
        .expect("list services");
        let resp = decode_response(&out);
        match resp.message_response.expect("message_response") {
            server_reflection_response::MessageResponse::ListServicesResponse(list) => {
                assert!(list.service.is_empty());
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn file_containing_symbol_returns_file_and_transitive_dependencies() {
        let registry = registry();
        let req = ServerReflectionRequest {
            host: "localhost".to_owned(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileContainingSymbol(
                    "demo.Greeter.StreamHello".to_owned(),
                ),
            ),
        };
        let enabled = scope_services(&["demo.Greeter"]);
        let allowed = collect_allowed_files(registry.pool(), &enabled);
        let out = build_reflection_response(
            registry.pool(),
            &enabled,
            &allowed,
            &request_bytes(req),
        )
        .expect("file containing symbol");
        let resp = decode_response(&out);
        match resp.message_response.expect("message_response") {
            server_reflection_response::MessageResponse::FileDescriptorResponse(files) => {
                assert!(files.file_descriptor_proto.len() >= 2, "expected greeter + common");
                let all: Vec<u8> = files
                    .file_descriptor_proto
                    .iter()
                    .flat_map(|bytes| bytes.iter().copied())
                    .collect();
                let text = String::from_utf8_lossy(&all);
                assert!(text.contains("greeter.proto"));
                assert!(text.contains("common.proto"));
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn file_by_filename_returns_descriptor_and_missing_symbol_returns_error() {
        let registry = registry();
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileByFilename(
                    "greeter.proto".to_owned(),
                ),
            ),
        };
        let enabled = scope_services(&["demo.Greeter"]);
        let allowed = collect_allowed_files(registry.pool(), &enabled);
        let out = build_reflection_response(
            registry.pool(),
            &enabled,
            &allowed,
            &request_bytes(req),
        )
        .expect("file by filename");
        let resp = decode_response(&out);
        assert!(matches!(
            resp.message_response,
            Some(server_reflection_response::MessageResponse::FileDescriptorResponse(_))
        ));

        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileContainingSymbol(
                    "demo.Greeter.Missing".to_owned(),
                ),
            ),
        };
        let out = build_reflection_response(
            registry.pool(),
            &enabled,
            &allowed,
            &request_bytes(req),
        )
        .expect("missing symbol");
        let resp = decode_response(&out);
        match resp.message_response.expect("message_response") {
            server_reflection_response::MessageResponse::ErrorResponse(err) => {
                assert_eq!(err.error_code, 5);
                assert!(err.error_message.contains("demo.Greeter.Missing"));
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn malformed_request_payload_is_rejected() {
        let registry = registry();
        let enabled = scope_services(&["demo.Greeter"]);
        let allowed = collect_allowed_files(registry.pool(), &enabled);
        let err = build_reflection_response(
            registry.pool(),
            &enabled,
            &allowed,
            &[0xff, 0xff, 0xff],
        )
        .expect_err("malformed request");
        assert!(err.contains("invalid ServerReflectionRequest"));
    }

    #[test]
    fn disabled_services_and_files_are_not_leaked_via_reflection() {
        let mut sources = BTreeMap::new();
        sources.insert(
            "secret.proto".to_owned(),
            r#"syntax = "proto3";
package secret;
message AdminReq { string token = 1; }
service AdminSvc { rpc Reset (AdminReq) returns (AdminReq); }
"#
            .to_owned(),
        );
        sources.insert(
            "public.proto".to_owned(),
            r#"syntax = "proto3";
package pubdemo;
message Ping { string id = 1; }
service PublicSvc { rpc Check (Ping) returns (Ping); }
service HiddenSvc { rpc Dump (Ping) returns (Ping); }
"#
            .to_owned(),
        );
        let reg = DynamicProtoRegistry::from_proto_sources(
            &["public.proto", "secret.proto"],
            &sources,
        )
        .expect("compile multi-file protos");
        let enabled = scope_services(&["pubdemo.PublicSvc"]);
        let allowed = collect_allowed_files(reg.pool(), &enabled);

        assert!(!allowed.contains("secret.proto"));
        assert!(allowed.contains("public.proto"));

        // FileByFilename for secret.proto must fail with NotFound (5)
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileByFilename(
                    "secret.proto".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(reg.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("resp"),
        );
        assert!(matches!(
            resp.message_response,
            Some(server_reflection_response::MessageResponse::ErrorResponse(e)) if e.error_code == 5
        ));

        // FileContainingSymbol for HiddenSvc in the same file must fail with NotFound (5)
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileContainingSymbol(
                    "pubdemo.HiddenSvc".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(reg.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("resp"),
        );
        assert!(matches!(
            resp.message_response,
            Some(server_reflection_response::MessageResponse::ErrorResponse(e)) if e.error_code == 5
        ));

        // FileByFilename for public.proto must strip HiddenSvc from encoded FileDescriptorProto
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileByFilename(
                    "public.proto".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(reg.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("resp"),
        );
        match resp.message_response.expect("message_response") {
            server_reflection_response::MessageResponse::FileDescriptorResponse(files) => {
                assert_eq!(files.file_descriptor_proto.len(), 1);
                let decoded =
                    FileDescriptorProto::decode(&files.file_descriptor_proto[0][..]).unwrap();
                let svc_names: Vec<_> = decoded
                    .service
                    .iter()
                    .filter_map(|s| s.name.as_deref())
                    .collect();
                assert_eq!(svc_names, vec!["PublicSvc"]);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn method_level_filtering_hides_disabled_methods_in_same_service() {
        let registry = registry();
        let enabled = scope_methods(&[("demo.Greeter", &["SayHello"])]);
        let allowed = collect_allowed_files(registry.pool(), &enabled);

        let extract_greeter_methods = |resp: ServerReflectionResponse| -> Vec<String> {
            match resp.message_response.expect("message_response") {
                server_reflection_response::MessageResponse::FileDescriptorResponse(files) => {
                    let greeter_bytes = files
                        .file_descriptor_proto
                        .iter()
                        .find_map(|raw| {
                            let proto = FileDescriptorProto::decode(&raw[..]).ok()?;
                            (proto.name.as_deref() == Some("greeter.proto")).then_some(proto)
                        })
                        .expect("greeter.proto descriptor");
                    let svc = greeter_bytes
                        .service
                        .iter()
                        .find(|s| s.name.as_deref() == Some("Greeter"))
                        .expect("Greeter service");
                    svc.method
                        .iter()
                        .filter_map(|m| m.name.clone())
                        .collect()
                }
                other => panic!("unexpected response: {other:?}"),
            }
        };

        // ListServices still returns demo.Greeter because SayHello is enabled.
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::ListServices(String::new()),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(registry.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("list services"),
        );
        match resp.message_response.expect("message_response") {
            server_reflection_response::MessageResponse::ListServicesResponse(list) => {
                let names: Vec<String> = list.service.into_iter().map(|s| s.name).collect();
                assert_eq!(names, vec!["demo.Greeter".to_owned()]);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // FileContainingSymbol("demo.Greeter") only exposes SayHello.
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileContainingSymbol(
                    "demo.Greeter".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(registry.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("service symbol"),
        );
        assert_eq!(extract_greeter_methods(resp), vec!["SayHello".to_owned()]);

        // FileByFilename("greeter.proto") only exposes SayHello.
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileByFilename(
                    "greeter.proto".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(registry.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("file by filename"),
        );
        assert_eq!(extract_greeter_methods(resp), vec!["SayHello".to_owned()]);

        // FileContainingSymbol("demo.Greeter.SayHello") succeeds with only SayHello.
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileContainingSymbol(
                    "demo.Greeter.SayHello".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(registry.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("enabled method symbol"),
        );
        assert_eq!(extract_greeter_methods(resp), vec!["SayHello".to_owned()]);

        // FileContainingSymbol("demo.Greeter.StreamHello") is rejected with NotFound (5).
        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileContainingSymbol(
                    "demo.Greeter.StreamHello".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(registry.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("disabled method symbol"),
        );
        assert!(matches!(
            resp.message_response,
            Some(server_reflection_response::MessageResponse::ErrorResponse(e)) if e.error_code == 5
        ));
    }

    #[test]
    fn service_with_no_matching_enabled_methods_is_not_listed() {
        let registry = registry();
        let enabled = scope_methods(&[("demo.Greeter", &["NonExistent"])]);
        let allowed = collect_allowed_files(registry.pool(), &enabled);
        assert!(allowed.is_empty());

        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::ListServices(String::new()),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(registry.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("list services"),
        );
        match resp.message_response.expect("message_response") {
            server_reflection_response::MessageResponse::ListServicesResponse(list) => {
                assert!(list.service.is_empty());
            }
            other => panic!("unexpected response: {other:?}"),
        }

        let req = ServerReflectionRequest {
            host: String::new(),
            message_request: Some(
                server_reflection_request::MessageRequest::FileContainingSymbol(
                    "demo.Greeter".to_owned(),
                ),
            ),
        };
        let resp = decode_response(
            &build_reflection_response(registry.pool(), &enabled, &allowed, &request_bytes(req))
                .expect("service lookup"),
        );
        assert!(matches!(
            resp.message_response,
            Some(server_reflection_response::MessageResponse::ErrorResponse(e)) if e.error_code == 5
        ));
    }

    #[test]
    fn reflection_enabled_scope_collects_only_enabled_methods_and_falls_back_to_path() {
        use std::collections::HashMap;
        use chrono::Utc;
        use serde_json::json;
        use simmock_matcher::MatchType;
        use simmock_protocol::{ApiSpec, GrpcCallType, GrpcMethodSpec, ProtocolKind};
        use uuid::Uuid;

        use super::super::{CompiledProtocolTable, GatewayApiEntry};

        let mk_grpc_api = |path: &str, service: &str, method_name: &str, use_reflection: bool| {
            GatewayApiEntry {
                id: Uuid::new_v4(),
                spec: ApiSpec {
                    protocol: ProtocolKind::Grpc,
                    directory_path: String::new(),
                    method: "POST".to_owned(),
                    path: path.to_owned(),
                    match_type: MatchType::Exact,
                    priority: 0,
                    name: format!("{service}/{method_name}"),
                    description: String::new(),
                    sort_order: 0,
                    pre_steps: Vec::new(),
                    post_steps: Vec::new(),
                    grpc: Some(GrpcMethodSpec {
                        proto_asset_key: "greeter-proto".to_owned(),
                        service: service.to_owned(),
                        method_name: method_name.to_owned(),
                        call_type: GrpcCallType::Unary,
                        use_reflection,
                    }),
                    assertions: Vec::new(),
                    examples: Vec::new(),
                },
                examples: Vec::new(),
            }
        };

        let now = Utc::now();
        let apis = vec![
            mk_grpc_api("/demo.Greeter/SayHello", "demo.Greeter", "SayHello", true),
            mk_grpc_api(
                "/demo.Greeter/StreamHello",
                "demo.Greeter",
                "StreamHello",
                false,
            ),
            mk_grpc_api("/demo.Other/Ping", "demo.Other", "", true),
        ];
        let data = GatewayProjectData {
            project: crate::auth::ProjectRecord {
                id: Uuid::new_v4(),
                code: "demo".to_owned(),
                name: "Demo".to_owned(),
                description: String::new(),
                faker_locale: "zh_CN".to_owned(),
                base_path: String::new(),
                default_port: 80,
                global_headers: json!({}),
                cors_origins: None,
                upstream_proxy: None,
                default_datasource_id: None,
                owner_id: Uuid::new_v4(),
                is_public: false,
                is_disabled: false,
                record_misses: false,
                log_retention_days: None,
                created_at: now,
                updated_at: now,
            },
            apis,
            http_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Http),
            graphql_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Graphql),
            sse_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Sse),
            ws_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Websocket),
            grpc_apis: vec![0, 1, 2],
            normalized_base_path: String::new(),
            global_headers: BTreeMap::new(),
            vars: BTreeMap::new(),
            global_vars: BTreeMap::new(),
            api_vars: HashMap::new(),
            secret_values: Vec::new(),
            proto_sources: BTreeMap::new(),
            environments: Vec::new(),
        };

        let scope = reflection_enabled_scope(&data);
        assert!(scope.allows_method("demo.Greeter", "SayHello"));
        assert!(!scope.allows_method("demo.Greeter", "StreamHello"));
        assert!(scope.allows_method("demo.Other", "Ping"));
        assert!(!scope.allows_method("demo.Other", "OtherMethod"));
    }

    #[test]
    fn reflection_route_detection_handles_direct_and_mock_paths() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/grpc"));
        headers.insert("x-simmock-project", HeaderValue::from_static("ecommerce-demo"));
        let uri: http::Uri = REFLECTION_V1_PATH.parse().unwrap();
        let route = detect_reflection_route(&Method::POST, &uri, &headers)
            .expect("direct reflection path");
        assert_eq!(route.project_code.as_deref(), Some("ecommerce-demo"));
        assert!(route.mock_sub_path.is_none());

        let uri: http::Uri = "/mock/demo/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo"
            .parse()
            .unwrap();
        let route = detect_reflection_route(&Method::POST, &uri, &headers)
            .expect("mock reflection path");
        assert_eq!(route.project_code.as_deref(), Some("demo"));
        assert_eq!(
            route.mock_sub_path.as_deref(),
            Some("/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo")
        );

        let uri: http::Uri = "/demo.Greeter/StreamHello".parse().unwrap();
        assert!(detect_reflection_route(&Method::POST, &uri, &headers).is_none());

        assert!(reflection_path_suffix_matches(
            "/v1/grpc.reflection.v1.ServerReflection/ServerReflectionInfo"
        ));
        assert!(reflection_path_suffix_matches(
            "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo"
        ));
        assert!(!reflection_path_suffix_matches(
            "/v1/not-grpc.reflection.v1.ServerReflection/ServerReflectionInfo"
        ));
    }
}
