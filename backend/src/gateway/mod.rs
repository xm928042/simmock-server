pub mod grpc;
pub mod http_gql;
pub mod logs;
pub mod proxy;
pub mod reflection;
pub mod sse;
pub mod ws;

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::{
    ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
    ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE,
    CONTENT_TYPE, HOST, ORIGIN, VARY,
};
use http::request::Parts;
use http::{HeaderMap, HeaderName, HeaderValue, Method, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::upgrade::OnUpgrade;
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use simmock_matcher::{
    lookup_case_insensitive, match_stub_detailed, CompiledRoutes, DetailedStubMatchResult,
    MatchMode, MatchOperator, MatchRequest, MatchType, PredicateRule, RouteCandidate,
    RouteMissDiagnosis, RouteRequest, StubCandidate,
};
use simmock_protocol::{
    ApiSpec, BankOperationType, DataSourceSpec, ExampleStub, GrpcMethodSpec,
    ProtocolKind, ScenarioStepKind, ScenarioStepSpec,
};
use simmock_runner::{
    DynamicProtoRegistry, RunnerHttpClient, RunnerHttpTransport,
};
use simmock_template::{
    mock_error_json, mock_error_json_raw, parse_request_body, resolve_error_locale_from_headers,
    BilingualError, ErrorLocale, GuardedHttpClient, OutboundCaller, OutboundPolicy,
    ParsedRequestBody, TemplateEngine, SIMMOCK_ERROR_CODE_HEADER,
};
pub use simmock_template::{
    build_template_context, is_form_urlencoded_headers, is_multipart_form_headers,
    parse_multipart_form, parse_urlencoded_form, TemplateRequestContext,
};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{
    authenticate_request, authorize_project_access, resolve_project, AuthPrincipal, ProjectRecord,
    ProjectRole, TokenScope,
};
use crate::bank::{
    bank_variable_aad, decrypt_bank_secret, execute_http_bank_call, map_core_error,
    parse_capture_rules, scrub_text_with_secret_values, validate_and_normalize_connection_target,
    validate_db_type, validate_env_scope, DataSourceRow,
};
use crate::error::ServerError;
use crate::http_app::extract_client_ip;
use crate::routers::apis::ApiRecord;
use crate::routers::bank::BankOperationDto;
use crate::routers::examples::ExampleRecord;
use crate::state::AppState;

pub type BoxBody = http_body_util::combinators::BoxBody<Bytes, Infallible>;

/// Maximum per-stub / per-frame delay honored by the public mock gateway (30s).
pub const MAX_GATEWAY_DELAY_MS: u64 = 30_000;

static X_SIMMOCK_PROJECT_HEADER: HeaderName = HeaderName::from_static("x-simmock-project");
static X_REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

#[derive(Debug, Clone)]
pub struct GatewayExampleEntry {
    pub id: Uuid,
    pub stub: ExampleStub,
    pub asset_refs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GatewayApiEntry {
    pub id: Uuid,
    pub spec: ApiSpec,
    pub examples: Vec<GatewayExampleEntry>,
}

#[derive(Debug)]
pub struct CompiledProtocolTable {
    pub routes: CompiledRoutes,
    pub api_indices: BTreeMap<String, usize>,
    pub display_keys: BTreeMap<String, String>,
}

impl CompiledProtocolTable {
    #[must_use]
    pub fn from_apis(apis: &[GatewayApiEntry], protocol: ProtocolKind) -> Self {
        let mut candidates = Vec::new();
        let mut api_indices = BTreeMap::new();
        let mut display_keys = BTreeMap::new();

        for (idx, entry) in apis.iter().enumerate() {
            let api = &entry.spec;
            if api.protocol != protocol {
                continue;
            }
            let base_key = canonical_api_key(api);
            let route_key = if api_indices.contains_key(&base_key) {
                format!("{base_key}#{idx}")
            } else {
                base_key.clone()
            };
            let method = {
                let trimmed = api.method.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            };
            let trimmed_path = api.path.trim();
            let pattern = if protocol != ProtocolKind::Grpc
                && matches!(api.match_type, MatchType::Exact | MatchType::Template)
                && !trimmed_path.is_empty()
                && !trimmed_path.starts_with('/')
            {
                format!("/{trimmed_path}")
            } else {
                trimmed_path.to_owned()
            };
            candidates.push(RouteCandidate {
                api_key: route_key.clone(),
                match_type: api.match_type,
                priority: api.priority,
                sort_order: api.sort_order,
                method,
                pattern: Some(pattern),
            });
            api_indices.insert(route_key.clone(), idx);
            display_keys.insert(route_key, base_key);
        }

        Self {
            routes: CompiledRoutes::new(&candidates),
            api_indices,
            display_keys,
        }
    }
}

pub struct MatchedProtocolRoute {
    pub api_index: usize,
    pub display_api_key: String,
    pub path_params: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct GatewayProjectData {
    pub project: ProjectRecord,
    pub apis: Vec<GatewayApiEntry>,
    pub http_table: CompiledProtocolTable,
    pub graphql_table: CompiledProtocolTable,
    pub sse_table: CompiledProtocolTable,
    pub ws_table: CompiledProtocolTable,
    pub grpc_apis: Vec<usize>,
    pub normalized_base_path: String,
    pub global_headers: BTreeMap<String, String>,
    pub env_vars: serde_json::Map<String, Value>,
    pub server_env_vars_by_slug: HashMap<String, serde_json::Map<String, Value>>,
    pub vars: BTreeMap<String, Value>,
    pub secret_values: Vec<String>,
    pub proto_sources: BTreeMap<String, String>,
    pub environments: Vec<GatewayEnvRow>,
}

#[derive(Debug, Clone, FromRow)]
pub struct GatewayEnvRow {
    pub slug: String,
    pub scope: String,
    pub is_default: bool,
    pub variables_json: Value,
}

/// Resolves non-secret `env` map for a public Mock Gateway request.
/// Supports optional `x-simmock-env` header switching ONLY among `scope = 'server'` environments.
#[must_use]
pub fn resolve_request_env_vars<'a>(
    data: &'a GatewayProjectData,
    headers: &BTreeMap<String, String>,
) -> &'a serde_json::Map<String, Value> {
    if let Some(slug) = lookup_case_insensitive(headers, "x-simmock-env")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(env_map) = data.server_env_vars_by_slug.get(slug) {
            return env_map;
        }
    }
    &data.env_vars
}

#[derive(Debug, FromRow)]
struct GatewayBankVarRow {
    id: Uuid,
    set_slug: String,
    name: String,
    value: Option<String>,
    secrets_ciphertext: Option<String>,
    is_secret: bool,
}

#[derive(Debug, FromRow)]
struct GatewayProtoAssetRow {
    asset_key: String,
    relative_path: String,
    filename: String,
    source: Option<String>,
    storage_key: Option<String>,
    content_bytes: Option<Vec<u8>>,
}

/// Returns `true` if the incoming request targets `/mock/...` or is an HTTP/2 gRPC call `/{pkg}.{Service}/{Method}`.
#[must_use]
pub fn is_gateway_request(method: &Method, raw_path: &str, headers: &HeaderMap) -> bool {
    if raw_path == "/mock" || raw_path.starts_with("/mock/") {
        return true;
    }
    *method == Method::POST
        && is_grpc_headers(headers)
        && raw_path != "/api"
        && !raw_path.starts_with("/api/")
        && looks_like_grpc_path(raw_path)
}

#[must_use]
pub fn is_ws_upgrade_headers(headers: &HeaderMap) -> bool {
    let upgrade_ws = headers
        .get("upgrade")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("websocket"));
    let conn_upgrade = headers
        .get("connection")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
        });
    upgrade_ws && conn_upgrade
}

#[must_use]
pub fn is_grpc_headers(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            let lower = ct.trim().to_ascii_lowercase();
            lower
                .strip_prefix("application/grpc")
                .is_some_and(|rest| {
                    rest.is_empty()
                        || rest.starts_with(';')
                        || rest.starts_with('+')
                })
        })
}

#[must_use]
pub fn is_sse_accept(headers: &BTreeMap<String, String>) -> bool {
    lookup_case_insensitive(headers, "accept")
        .is_some_and(|accept| accept.to_ascii_lowercase().contains("text/event-stream"))
}

#[must_use]
pub fn looks_like_grpc_path(raw_path: &str) -> bool {
    let trimmed = raw_path.trim().trim_start_matches('/');
    let Some((service, method)) = trimmed.split_once('/') else {
        return false;
    };
    !service.is_empty()
        && service.contains('.')
        && !method.is_empty()
        && !method.contains('/')
        && !service.contains("..")
        && !method.contains("..")
}

fn decode_path_segment(raw_seg: &str) -> Result<String, ServerError> {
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
    Ok(decoded)
}

fn parse_mock_path(raw_path: &str) -> Result<(String, String), ServerError> {
    if raw_path == "/mock" || raw_path == "/mock/" {
        return Err(ServerError::not_found(
            "Mock 网关路径缺少项目编码",
            "Mock gateway path is missing a project code",
        ));
    }
    let Some(rest) = raw_path.strip_prefix("/mock/") else {
        return Err(ServerError::not_found("路由不存在", "Route not found"));
    };
    let (raw_code, raw_tail) = match rest.split_once('/') {
        Some((c, t)) => (c, Some(t)),
        None => (rest, None),
    };
    let project_code = decode_path_segment(raw_code)?;

    let sub_path = match raw_tail {
        None | Some("") => "/".to_string(),
        Some(tail) => {
            let has_trailing_slash = tail.ends_with('/');
            let trimmed_tail = if has_trailing_slash {
                &tail[..tail.len() - 1]
            } else {
                tail
            };
            if trimmed_tail.is_empty() {
                "/".to_string()
            } else {
                let mut segs = Vec::new();
                for raw_seg in trimmed_tail.split('/') {
                    segs.push(decode_path_segment(raw_seg)?);
                }
                let mut out = format!("/{}", segs.join("/"));
                if has_trailing_slash && out != "/" {
                    out.push('/');
                }
                out
            }
        }
    };

    Ok((project_code, sub_path))
}

fn extract_grpc_project_code(parts: &Parts) -> Option<String> {
    extract_grpc_project_code_from_headers_uri(&parts.headers, &parts.uri)
}

/// Resolves the gRPC project code from `x-simmock-project` metadata or the
/// `<project_code>.grpc.<domain>` authority/Host form.
#[must_use]
pub(crate) fn extract_grpc_project_code_from_headers_uri(
    headers: &HeaderMap,
    uri: &http::Uri,
) -> Option<String> {
    if let Some(raw) = headers
        .get(&X_SIMMOCK_PROJECT_HEADER)
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    let authority_str = uri
        .authority()
        .map(|a| a.as_str())
        .or_else(|| headers.get(HOST).and_then(|v| v.to_str().ok()));

    if let Some(raw_host) = authority_str {
        let trimmed = raw_host.trim();
        if !trimmed.starts_with('[') {
            let host_only = trimmed.split(':').next().unwrap_or_default().trim();
            let labels: Vec<&str> = host_only.split('.').collect();
            if labels.len() >= 3
                && labels[1].eq_ignore_ascii_case("grpc")
                && !labels[0].trim().is_empty()
            {
                return Some(labels[0].trim().to_ascii_lowercase());
            }
        }
    }

    None
}

/// Attribution metadata attached to in-process gateway calls initiated by AI workflow steps.
#[derive(Debug, Clone)]
pub struct AiGatewayAttribution {
    pub step_id: Uuid,
    pub actor: String,
}

/// Top-level public Mock Gateway entrypoint (no user JWT required).
pub async fn handle_gateway_request(
    state: AppState,
    peer_addr: Option<SocketAddr>,
    parts: Parts,
    body_bytes: Bytes,
    on_upgrade: Option<OnUpgrade>,
    request_id: String,
) -> Response<BoxBody> {
    handle_gateway_request_with_attribution(
        state, peer_addr, parts, body_bytes, on_upgrade, request_id, None,
    )
    .await
}

/// Top-level Mock Gateway entrypoint with optional internal AI workflow attribution.
///
/// External callers must use [`handle_gateway_request`]; attribution is never derived from
/// untrusted request headers.
pub async fn handle_gateway_request_with_attribution(
    state: AppState,
    peer_addr: Option<SocketAddr>,
    parts: Parts,
    body_bytes: Bytes,
    on_upgrade: Option<OnUpgrade>,
    request_id: String,
    ai_attribution: Option<AiGatewayAttribution>,
) -> Response<BoxBody> {
    let ai_attribution = ai_attribution.as_ref();
    let started_at = Instant::now();
    let raw_path = parts.uri.path().to_string();
    let raw_query = parts.uri.query().map(str::to_owned);
    let client_ip = extract_client_ip(&parts.headers, peer_addr, &state.config.trusted_proxies);
    let headers_map = collect_headers_map(&parts.headers);
    let query_map = parse_query_params(raw_query.as_deref());

    let is_grpc_direct = parts.method == Method::POST
        && is_grpc_headers(&parts.headers)
        && !raw_path.starts_with("/mock/")
        && raw_path != "/mock"
        && looks_like_grpc_path(&raw_path);

    if is_grpc_direct {
        let Some(project_code) = extract_grpc_project_code(&parts) else {
            return grpc::grpc_error_response(
                5,
                "Missing x-simmock-project header or <project_code>.grpc.<domain> authority",
                &request_id,
            );
        };
        let entry = match load_cached_gateway_project(&state, &project_code).await {
            Ok(Some(e)) => e,
            Ok(None) => {
                return grpc::grpc_error_response(
                    5,
                    "Mock project not found or disabled",
                    &request_id,
                );
            }
            Err(_) => {
                return grpc::grpc_error_response(13, "Internal server error", &request_id);
            }
        };
        return grpc::handle_grpc_request(
            state,
            Arc::clone(&entry.data),
            parts.method.as_str().to_string(),
            raw_path,
            headers_map,
            query_map,
            body_bytes,
            client_ip,
            request_id,
            started_at,
            ai_attribution,
        )
        .await;
    }

    // `/mock/{project_code}/{*sub_path}`
    let err_locale = resolve_error_locale_from_headers(&headers_map);
    let (project_code, sub_path) = match parse_mock_path(&raw_path) {
        Ok(pair) => pair,
        Err(err) => return gateway_server_error_response(err, &request_id, None, err_locale),
    };

    let entry = match load_cached_gateway_project(&state, &project_code).await {
        Ok(Some(e)) => e,
        Ok(None) => {
            return gateway_server_error_response(
                ServerError::not_found(
                    "Mock 项目不存在或已禁用",
                    "Mock project not found or disabled",
                ),
                &request_id,
                None,
                err_locale,
            );
        }
        Err(err) => return gateway_server_error_response(err, &request_id, None, err_locale),
    };

    let cors_origin = resolve_cors_origin(&parts.headers, entry.data.project.cors_origins.as_ref());

    if parts.method == Method::OPTIONS {
        let mut resp = Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Full::new(Bytes::new()).boxed())
            .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()));
        apply_cors_headers(resp.headers_mut(), cors_origin.as_deref());
        attach_request_id_box(&mut resp, &request_id);
        return resp;
    }

    let data = Arc::clone(&entry.data);
    let stripped_path = strip_base_path(&data.normalized_base_path, &sub_path);

    if parts.method == Method::POST && is_grpc_headers(&parts.headers) {
        if let Some(effective_path) = stripped_path.as_deref().filter(|p| looks_like_grpc_path(p)) {
            let mut resp = grpc::handle_grpc_request(
                state,
                data,
                parts.method.as_str().to_string(),
                effective_path.to_string(),
                headers_map,
                query_map,
                body_bytes,
                client_ip,
                request_id,
                started_at,
                ai_attribution,
            )
            .await;
            apply_cors_headers(resp.headers_mut(), cors_origin.as_deref());
            return resp;
        }
        if stripped_path.is_none() && looks_like_grpc_path(&sub_path) {
            let mut resp = grpc::grpc_error_response(
                5,
                "gRPC method not found (outside base_path)",
                &request_id,
            );
            apply_cors_headers(resp.headers_mut(), cors_origin.as_deref());
            return resp;
        }
    }

    let method_str = parts.method.as_str().to_string();

    let mut resp = if is_ws_upgrade_headers(&parts.headers) {
        ws::handle_ws_request(
            state,
            data,
            method_str,
            sub_path,
            stripped_path,
            headers_map,
            query_map,
            on_upgrade,
            client_ip,
            started_at,
            ai_attribution,
        )
        .await
    } else if is_sse_accept(&headers_map)
        && match_protocol_table(&data.sse_table, &method_str, stripped_path.as_deref()).is_some()
    {
        sse::handle_sse_request(
            state,
            data,
            method_str,
            sub_path,
            stripped_path,
            headers_map,
            query_map,
            body_bytes,
            client_ip,
            started_at,
            ai_attribution,
        )
        .await
    } else {
        http_gql::handle_http_or_graphql_request(
            state,
            data,
            method_str,
            sub_path,
            raw_query,
            stripped_path,
            headers_map,
            query_map,
            body_bytes,
            client_ip,
            started_at,
            ai_attribution,
        )
        .await
    };

    apply_cors_headers(resp.headers_mut(), cors_origin.as_deref());
    attach_request_id_box(&mut resp, &request_id);
    resp
}

async fn load_active_project_by_code(
    state: &AppState,
    code: &str,
) -> Result<Option<ProjectRecord>, ServerError> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let project = sqlx::query_as::<_, ProjectRecord>(
        r#"
        SELECT
            id, code, name, description, faker_locale, base_path, default_port,
            global_headers, cors_origins, upstream_proxy, default_datasource_id,
            owner_id, is_public, is_disabled, record_misses, log_retention_days,
            created_at, updated_at
        FROM simmock_projects
        WHERE code = $1 AND is_disabled = FALSE
        "#,
    )
    .bind(trimmed)
    .fetch_optional(&state.pool)
    .await?;
    Ok(project)
}

pub async fn load_cached_gateway_project(
    state: &AppState,
    code: &str,
) -> Result<Option<Arc<crate::state::CachedGatewayProject>>, ServerError> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Some(pid) = state.gateway_cache.get_project_id_by_code(trimmed).await {
        if let Some(entry) = state.gateway_cache.get_by_id(pid).await {
            if !entry.data.project.is_disabled && entry.data.project.code == trimmed {
                return Ok(Some(entry));
            }
        }
    }
    let Some(project) = load_active_project_by_code(state, trimmed).await? else {
        return Ok(None);
    };
    let data = Arc::new(load_gateway_project_data(state, project).await?);
    let entry = state.gateway_cache.put(trimmed.to_owned(), data).await;
    Ok(Some(entry))
}

pub async fn get_or_compile_proto_registry(
    state: &AppState,
    data: &GatewayProjectData,
) -> Result<Option<Arc<DynamicProtoRegistry>>, BilingualError> {
    if data.proto_sources.is_empty() {
        return Ok(None);
    }
    if let Some(entry) = state.gateway_cache.get_by_id(data.project.id).await {
        let cell = entry
            .proto_registry
            .get_or_try_init(|| compile_proto_registry(data.proto_sources.clone()))
            .await?;
        return Ok(cell.clone());
    }
    compile_proto_registry(data.proto_sources.clone()).await
}

pub async fn load_gateway_project_data(
    state: &AppState,
    project: ProjectRecord,
) -> Result<GatewayProjectData, ServerError> {
    let api_rows = sqlx::query_as::<_, ApiRecord>(
        r#"
        SELECT
            id, project_id, directory_id, protocol, method, path, match_type,
            priority, sort_order, name, description, pre_steps, post_steps,
            grpc_spec, assertions, canonical_hash, created_at, updated_at
        FROM simmock_apis
        WHERE project_id = $1
        ORDER BY sort_order ASC, priority DESC, created_at ASC, id ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let example_rows = sqlx::query_as::<_, ExampleRecord>(
        r#"
        SELECT
            e.id, e.api_id, e.name, e.match_headers, e.match_query, e.match_body, e.match_mode,
            e.match_path_params, e.pre_steps, e.status_code, e.response_headers, e.response_body,
            e.response_format, e.asset_refs, e.response_delay, e.delay_strategy, e.delay_min,
            e.delay_max, e.asset_delivery, e.is_recorded, e.is_default, e.sort_order,
            e.sse_events, e.ws_rules, e.latest_version_no, e.created_at, e.updated_at
        FROM simmock_api_examples e
        INNER JOIN simmock_apis a ON a.id = e.api_id
        WHERE a.project_id = $1
        ORDER BY e.sort_order ASC, e.created_at ASC, e.id ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let bank_op_id_rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        r#"
        SELECT o.id, o.key, s.slug
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.project_id = $1 AND s.owner_user_id IS NULL
        "#,
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;
    let ops_by_id: HashMap<Uuid, (String, String)> = bank_op_id_rows
        .into_iter()
        .map(|(id, k, slug)| (id, (k, slug)))
        .collect();

    let mut examples_by_api: HashMap<Uuid, Vec<GatewayExampleEntry>> = HashMap::new();
    for ex in example_rows {
        let entry = example_record_to_entry(ex, &ops_by_id);
        examples_by_api.entry(entry.1).or_default().push(entry.0);
    }

    let mut apis = Vec::with_capacity(api_rows.len());
    for row in api_rows {
        let api_id = row.id;
        let examples = examples_by_api.remove(&api_id).unwrap_or_default();
        let spec = api_record_to_spec(row, &examples, &ops_by_id);
        apis.push(GatewayApiEntry {
            id: api_id,
            spec,
            examples,
        });
    }

    let env_rows = sqlx::query_as::<_, GatewayEnvRow>(
        r#"
        SELECT slug, scope, is_default, variables_json
        FROM simmock_environments
        WHERE project_id = $1
        ORDER BY is_default DESC, CASE WHEN scope = 'server' THEN 0 ELSE 1 END ASC, created_at ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let set_slugs: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT slug
        FROM simmock_bank_variable_sets
        WHERE project_id = $1 AND owner_user_id IS NULL
        ORDER BY is_builtin DESC, sort_order ASC, slug ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;
    let set_slug_set: std::collections::HashSet<String> = set_slugs.iter().cloned().collect();

    let bank_vars = sqlx::query_as::<_, GatewayBankVarRow>(
        r#"
        SELECT v.id, s.slug AS set_slug, v.name, v.value, v.secrets_ciphertext, v.is_secret
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE v.project_id = $1 AND s.owner_user_id IS NULL
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC, v.created_at ASC, v.name ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let mut vars = BTreeMap::new();
    for slug in &set_slugs {
        vars.insert(slug.clone(), Value::Object(serde_json::Map::new()));
    }
    vars.entry("global".to_string())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));

    let mut secret_values = Vec::new();

    // 1. Populate non-secret bank variables per named set (`vars.<set_slug>.<name>`);
    //    decrypt secrets ONLY into `secret_values` for response/log scrubbing.
    for bv in bank_vars {
        if bv.is_secret {
            if let Some(ct) = bv.secrets_ciphertext.as_deref().filter(|s| !s.is_empty()) {
                if let Ok(pt) = decrypt_bank_secret(
                    &state.config.master_key,
                    &bank_variable_aad(project.id, bv.id),
                    ct,
                ) {
                    secret_values.push(pt);
                }
            }
            continue;
        }
        if let Some(val) = bv.value {
            let jval = Value::String(val);
            if let Some(Value::Object(set_map)) = vars.get_mut(&bv.set_slug) {
                set_map.insert(bv.name.clone(), jval.clone());
            }
            if bv.set_slug == "global" && !set_slug_set.contains(&bv.name) {
                vars.insert(bv.name, jval);
            }
        }
    }

    // 2. Populate strictly non-secret variables from the active/default environment
    //    into the isolated top-level `env` namespace (never mixed into `vars`).
    let mut env_btree = BTreeMap::new();
    if let Some(default_env) = env_rows.iter().find(|e| e.is_default).or_else(|| env_rows.first()) {
        extract_non_secret_env_vars(&default_env.variables_json, &mut env_btree);
    }
    let env_vars: serde_json::Map<String, Value> = env_btree.into_iter().collect();
    let mut server_env_vars_by_slug: HashMap<String, serde_json::Map<String, Value>> = HashMap::new();
    for erow in &env_rows {
        if erow.scope.eq_ignore_ascii_case("server") {
            let mut m = BTreeMap::new();
            extract_non_secret_env_vars(&erow.variables_json, &mut m);
            server_env_vars_by_slug.insert(erow.slug.clone(), m.into_iter().collect());
        }
    }

    // 3. Load `.proto` sources for gRPC dynamic descriptor compilation.
    let proto_rows = sqlx::query_as::<_, GatewayProtoAssetRow>(
        r#"
        SELECT a.asset_key, a.relative_path, a.filename, o.source, o.storage_key, o.content_bytes
        FROM simmock_assets a
        LEFT JOIN simmock_storage_objects o ON o.id = a.object_id
        WHERE a.project_id = $1 AND a.kind = 'proto'
        ORDER BY a.created_at ASC, a.id ASC
        "#,
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let mut proto_sources = BTreeMap::new();
    for prow in proto_rows {
        let resolved_bytes = if let Some(ref src) = prow.source {
            crate::storage::read_storage_object(
                state,
                src,
                prow.storage_key.as_deref(),
                prow.content_bytes,
            )
            .await?
        } else {
            prow.content_bytes
        };
        if let Some(bytes) = resolved_bytes {
            if let Ok(text) = std::str::from_utf8(&bytes) {
                let key = if !prow.relative_path.trim().is_empty() {
                    prow.relative_path.trim().to_string()
                } else if !prow.filename.trim().is_empty() {
                    prow.filename.trim().to_string()
                } else {
                    prow.asset_key
                };
                proto_sources.insert(key, text.to_string());
            }
        }
    }

    let http_table = CompiledProtocolTable::from_apis(&apis, ProtocolKind::Http);
    let graphql_table = CompiledProtocolTable::from_apis(&apis, ProtocolKind::Graphql);
    let sse_table = CompiledProtocolTable::from_apis(&apis, ProtocolKind::Sse);
    let ws_table = CompiledProtocolTable::from_apis(&apis, ProtocolKind::Websocket);
    let grpc_apis = apis
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| (entry.spec.protocol == ProtocolKind::Grpc).then_some(idx))
        .collect();
    let normalized_base_path = normalize_base_path(&project.base_path);
    let global_headers = json_object_to_string_map(&project.global_headers);

    Ok(GatewayProjectData {
        project,
        apis,
        http_table,
        graphql_table,
        sse_table,
        ws_table,
        grpc_apis,
        normalized_base_path,
        global_headers,
        env_vars,
        server_env_vars_by_slug,
        vars,
        secret_values,
        proto_sources,
        environments: env_rows,
    })
}

pub fn extract_non_secret_env_vars(raw: &Value, out: &mut BTreeMap<String, Value>) {
    if let Value::Array(items) = raw {
        for item in items {
            let is_secret = item
                .get("is_secret")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if is_secret {
                continue;
            }
            if let Some(key) = item.get("key").and_then(Value::as_str).map(str::trim) {
                if !key.is_empty() {
                    if let Some(val) = item.get("default_value").or_else(|| item.get("value")) {
                        if !val.is_null() {
                            out.insert(key.to_string(), val.clone());
                        }
                    }
                }
            }
        }
    }
}

fn json_object_to_string_map(val: &Value) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Null => continue,
                other => other.to_string(),
            };
            map.insert(k.clone(), s);
        }
    }
    map
}

fn json_object_to_value_map(val: &Value) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            map.insert(k.clone(), v.clone());
        }
    }
    map
}

fn example_record_to_entry(
    ex: ExampleRecord,
    ops_by_id: &HashMap<Uuid, (String, String)>,
) -> (GatewayExampleEntry, Uuid) {
    let asset_refs: Vec<String> = ex
        .asset_refs
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .or_else(|| {
                            item.get("asset_key")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                })
                .filter(|s| !s.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();

    let match_mode = if ex.match_mode.eq_ignore_ascii_case("any") {
        MatchMode::Any
    } else {
        MatchMode::All
    };

    let stub = ExampleStub {
        name: ex.name,
        match_headers: json_object_to_value_map(&ex.match_headers),
        match_query: json_object_to_value_map(&ex.match_query),
        match_body: json_object_to_value_map(&ex.match_body),
        match_mode,
        match_path_params: json_object_to_value_map(&ex.match_path_params),
        pre_steps: crate::bank::normalize_step_list_with_ops(&ex.pre_steps, ops_by_id)
            .unwrap_or_else(|err| {
                tracing::warn!(
                    example_id = %ex.id,
                    code = %err.code,
                    "Ignoring invalid example pre_steps while loading gateway cache"
                );
                Vec::new()
            }),
        status_code: u16::try_from(ex.status_code).unwrap_or(200),
        response_headers: json_object_to_string_map(&ex.response_headers),
        response_body: ex.response_body,
        response_format: ex.response_format,
        response_delay: u64::try_from(ex.response_delay.max(0)).unwrap_or(0),
        delay_strategy: ex.delay_strategy,
        delay_min: u64::try_from(ex.delay_min.unwrap_or(0).max(0)).unwrap_or(0),
        delay_max: u64::try_from(ex.delay_max.unwrap_or(0).max(0)).unwrap_or(0),
        asset_delivery: ex.asset_delivery.unwrap_or_else(|| "inline".to_string()),
        is_recorded: ex.is_recorded,
        sort_order: ex.sort_order,
        is_default: ex.is_default,
        sse_events: ex.sse_events.and_then(|v| serde_json::from_value(v).ok()),
        ws_rules: ex.ws_rules.and_then(|v| serde_json::from_value(v).ok()),
    };

    (
        GatewayExampleEntry {
            id: ex.id,
            stub,
            asset_refs,
        },
        ex.api_id,
    )
}

fn api_record_to_spec(
    row: ApiRecord,
    examples: &[GatewayExampleEntry],
    ops_by_id: &HashMap<Uuid, (String, String)>,
) -> ApiSpec {
    let protocol = match row.protocol.trim().to_ascii_lowercase().as_str() {
        "graphql" => ProtocolKind::Graphql,
        "sse" => ProtocolKind::Sse,
        "websocket" => ProtocolKind::Websocket,
        "grpc" => ProtocolKind::Grpc,
        _ => ProtocolKind::Http,
    };
    let match_type = match row.match_type.trim().to_ascii_lowercase().as_str() {
        "template" => MatchType::Template,
        "contains" => MatchType::Contains,
        "regex" => MatchType::Regex,
        _ => MatchType::Exact,
    };
    let grpc: Option<GrpcMethodSpec> = row
        .grpc_spec
        .and_then(|v| serde_json::from_value(v).ok());

    ApiSpec {
        protocol,
        directory_path: String::new(),
        method: row.method,
        path: row.path,
        match_type,
        priority: row.priority,
        name: row.name,
        description: row.description,
        sort_order: row.sort_order,
        pre_steps: crate::bank::normalize_step_list_with_ops(&row.pre_steps, ops_by_id)
            .unwrap_or_else(|err| {
                tracing::warn!(
                    api_id = %row.id,
                    code = %err.code,
                    "Ignoring invalid API pre_steps while loading gateway cache"
                );
                Vec::new()
            }),
        post_steps: crate::bank::normalize_step_list_with_ops(&row.post_steps, ops_by_id)
            .unwrap_or_else(|err| {
                tracing::warn!(
                    api_id = %row.id,
                    code = %err.code,
                    "Ignoring invalid API post_steps while loading gateway cache"
                );
                Vec::new()
            }),
        grpc,
        assertions: serde_json::from_value(row.assertions).unwrap_or_default(),
        examples: examples.iter().map(|e| e.stub.clone()).collect(),
    }
}

pub async fn compile_proto_registry(
    proto_sources: BTreeMap<String, String>,
) -> Result<Option<Arc<DynamicProtoRegistry>>, BilingualError> {
    if proto_sources.is_empty() {
        return Ok(None);
    }
    tokio::task::spawn_blocking(move || {
        let entry_keys: Vec<&str> = proto_sources.keys().map(String::as_str).collect();
        DynamicProtoRegistry::from_proto_sources(&entry_keys, &proto_sources).map(Arc::new)
    })
    .await
    .map_err(|e| {
        BilingualError::new(
            "gateway.proto_compile_failed",
            format!("编译 .proto 描述符失败: {e}"),
            format!("Failed to compile .proto descriptor set: {e}"),
        )
    })?
    .map(Some)
}

async fn verify_mock_write_step_authorization(
    state: &AppState,
    project_id: Uuid,
    request_headers: Option<&BTreeMap<String, String>>,
) -> Result<(), BilingualError> {
    if !state.settings_snapshot().mock_allow_write_steps {
        return Err(BilingualError::new(
            "server.gateway_write_bank_op_forbidden",
            "公开 Mock 网关禁止执行写操作类型的数据银行步骤",
            "Public Mock Gateway forbids executing write-mode data bank operations",
        ));
    }

    let raw_cred = request_headers
        .and_then(|h| {
            lookup_case_insensitive(h, "x-mock-token")
                .or_else(|| lookup_case_insensitive(h, "authorization"))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            BilingualError::new(
                "server.gateway_write_bank_op_forbidden",
                "执行写入型数据银行步骤需在 X-Mock-Token 或 Authorization 携带具备 write 权限的凭据",
                "Write-mode data bank steps require a write-scoped X-Mock-Token or Authorization credential",
            )
        })?;

    let mut auth_headers = HeaderMap::new();
    let header_str = if raw_cred
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("bearer "))
    {
        raw_cred.to_string()
    } else {
        format!("Bearer {raw_cred}")
    };
    let header_val = HeaderValue::from_str(&header_str).map_err(|_| {
        BilingualError::new(
            "server.gateway_write_bank_op_forbidden",
            "Mock 写步骤授权头格式无效",
            "Invalid authorization header for mock write step",
        )
    })?;
    auth_headers.insert(http::header::AUTHORIZATION, header_val);

    let principal = authenticate_request(&state.pool, &state.config.jwt_secret, &auth_headers)
        .await
        .map_err(|_| {
            BilingualError::new(
                "server.gateway_write_bank_op_forbidden",
                "Mock 写步骤凭据无效或已过期",
                "Invalid or expired credential for mock write step",
            )
        })?;

    match principal {
        AuthPrincipal::ProjectToken(tok) => {
            if tok.project_id != project_id || tok.scope != TokenScope::Write {
                return Err(BilingualError::new(
                    "server.gateway_write_bank_op_forbidden",
                    "项目 API Token 不属于当前项目或缺少 write 权限",
                    "Project API token does not match this project or lacks write scope",
                ));
            }
            Ok(())
        }
        AuthPrincipal::UserJwt(_) | AuthPrincipal::UserToken { .. } => {
            let project = resolve_project(&state.pool, &project_id.to_string())
                .await
                .map_err(|_| {
                    BilingualError::new(
                        "server.gateway_write_bank_op_forbidden",
                        "项目写权限校验失败",
                        "Failed to verify project write permission",
                    )
                })?;
            authorize_project_access(&state.pool, &principal, &project, ProjectRole::Member)
                .await
                .map_err(|_| {
                    BilingualError::new(
                        "server.gateway_write_bank_op_forbidden",
                        "当前用户缺少执行数据银行写步骤的项目 Member+ 权限",
                        "User lacks project Member+ permission for write-mode data bank step",
                    )
                })?;
            Ok(())
        }
    }
}

async fn lookup_gateway_bank_op(
    pool: &sqlx::PgPool,
    project_id: Uuid,
    op_key: &str,
    explicit_set_slug: Option<&str>,
) -> Result<BankOperationDto, BilingualError> {
    if let Some(slug) = explicit_set_slug.map(str::trim).filter(|s| !s.is_empty()) {
        return sqlx::query_as::<_, BankOperationDto>(
            r#"
            SELECT
                o.id, o.project_id, o.set_id, s.slug AS set_slug, o.key, o.name, o.op_type, o.datasource_id,
                o.sql_text, o.redis_command, o.redis_args, o.http_config, o.capture_rules,
                o.timeout_ms, o.max_rows, o.is_write, o.description, o.created_at, o.updated_at
            FROM simmock_bank_operations o
            INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
            WHERE o.project_id = $1 AND s.slug = $2 AND o.key = $3 AND s.owner_user_id IS NULL
            "#,
        )
        .bind(project_id)
        .bind(slug)
        .bind(op_key)
        .fetch_optional(pool)
        .await
        .map_err(|_| {
            BilingualError::new(
                "gateway.bank_op_error",
                "查询数据银行操作失败",
                "Failed to load data bank operation",
            )
        })?
        .ok_or_else(|| {
            BilingualError::new(
                "gateway.bank_op_not_found",
                format!("变量集 `{slug}` 中未找到数据银行操作 `{op_key}`"),
                format!("Data bank operation `{op_key}` not found in variable set `{slug}`"),
            )
        });
    }

    // Priority: `global` set first, then unique match across project sets.
    if let Some(global_op) = sqlx::query_as::<_, BankOperationDto>(
        r#"
        SELECT
            o.id, o.project_id, o.set_id, s.slug AS set_slug, o.key, o.name, o.op_type, o.datasource_id,
            o.sql_text, o.redis_command, o.redis_args, o.http_config, o.capture_rules,
            o.timeout_ms, o.max_rows, o.is_write, o.description, o.created_at, o.updated_at
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.project_id = $1 AND s.slug = 'global' AND o.key = $2 AND s.owner_user_id IS NULL
        "#,
    )
    .bind(project_id)
    .bind(op_key)
    .fetch_optional(pool)
    .await
    .map_err(|_| {
        BilingualError::new(
            "gateway.bank_op_error",
            "查询数据银行操作失败",
            "Failed to load data bank operation",
        )
    })? {
        return Ok(global_op);
    }

    let matches = sqlx::query_as::<_, BankOperationDto>(
        r#"
        SELECT
            o.id, o.project_id, o.set_id, s.slug AS set_slug, o.key, o.name, o.op_type, o.datasource_id,
            o.sql_text, o.redis_command, o.redis_args, o.http_config, o.capture_rules,
            o.timeout_ms, o.max_rows, o.is_write, o.description, o.created_at, o.updated_at
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE o.project_id = $1 AND o.key = $2 AND s.owner_user_id IS NULL
        ORDER BY s.is_builtin DESC, s.sort_order ASC, s.slug ASC
        "#,
    )
    .bind(project_id)
    .bind(op_key)
    .fetch_all(pool)
    .await
    .map_err(|_| {
        BilingualError::new(
            "gateway.bank_op_error",
            "查询数据银行操作失败",
            "Failed to load data bank operation",
        )
    })?;

    match matches.len() {
        0 => Err(BilingualError::new(
            "gateway.bank_op_not_found",
            format!("未找到数据银行操作 `{op_key}`"),
            format!("Data bank operation `{op_key}` not found"),
        )),
        1 => Ok(matches.into_iter().next().unwrap()),
        _ => {
            let sets = matches
                .iter()
                .map(|m| m.set_slug.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Err(BilingualError::new(
                "gateway.bank_op_ambiguous",
                format!("多个变量集 ({sets}) 均包含操作 `{op_key}`，请在步骤中显式指定 operation_set_slug"),
                format!("Multiple variable sets ({sets}) contain operation `{op_key}`; specify `operation_set_slug` on the step"),
            ))
        }
    }
}

/// Executes API and stub steps (`set_var`, `bank_op`, `delay`) for a matched mock request.
#[allow(clippy::too_many_arguments)]
pub async fn execute_gateway_steps(
    state: &AppState,
    project_id: Uuid,
    api_steps: &[ScenarioStepSpec],
    stub_steps: &[ScenarioStepSpec],
    vars: &mut BTreeMap<String, Value>,
    base_request_ctx: &Value,
    faker_locale: Option<&str>,
    request_headers: Option<&BTreeMap<String, String>>,
) -> Result<Vec<Value>, BilingualError> {
    let mut trace = Vec::new();
    let all_steps: Vec<&ScenarioStepSpec> = api_steps.iter().chain(stub_steps.iter()).collect();

    for step in all_steps {
        match step.kind {
            ScenarioStepKind::SetVar => {
                let var_name = step
                    .var_name
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default();
                if var_name.is_empty() {
                    return Err(BilingualError::new(
                        "gateway.pre_step_invalid",
                        format!("步骤 `{}` 缺少 var_name", step.id),
                        format!("Step `{}` requires non-empty var_name", step.id),
                    ));
                }
                let mut ctx = base_request_ctx.clone();
                if let Value::Object(map) = &mut ctx {
                    map.insert(
                        "vars".to_string(),
                        serde_json::to_value(&*vars).unwrap_or_else(|_| json!({})),
                    );
                }
                let tpl_val = step.value.clone().unwrap_or(Value::Null);
                let locale_owned = faker_locale.map(str::to_owned);
                let policy = Arc::clone(&state.outbound_policy);
                let _permit = state
                    .acquire_template_render_permit()
                    .await
                    .map_err(|e| BilingualError::new(e.code, e.message_zh, e.message_en))?;
                let rendered = tokio::task::spawn_blocking(move || {
                    let mut engine = build_template_engine(locale_owned.as_deref(), policy);
                    let expanded = engine.expand_context_vars(
                        &ctx,
                        simmock_template::VarExpandOptions::default(),
                    )?;
                    engine.render_json(&tpl_val, &expanded)
                })
                .await
                .map_err(|e| {
                    BilingualError::new(
                        "gateway.pre_step_failed",
                        format!("步骤模板任务异常: {e}"),
                        format!("Step template task failed: {e}"),
                    )
                })??;

                let dest_slug = step
                    .target_set_slug
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("global");
                insert_captured_var_in_memory(vars, dest_slug, var_name, rendered);
                trace.push(json!({
                    "step_id": step.id,
                    "kind": "set_var",
                    "var_name": var_name,
                    "target_set_slug": dest_slug,
                    "ok": true
                }));
            }
            ScenarioStepKind::Delay => {
                let delay = step.delay_ms.unwrap_or(0).min(MAX_GATEWAY_DELAY_MS);
                if delay > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                }
                trace.push(json!({
                    "step_id": step.id,
                    "kind": "delay",
                    "delay_ms": delay,
                    "ok": true
                }));
            }
            ScenarioStepKind::BankOp => {
                let op_key = step
                    .operation_key
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default();
                if op_key.is_empty() {
                    return Err(BilingualError::new(
                        "gateway.pre_step_invalid",
                        format!("步骤 `{}` 缺少 operation_key", step.id),
                        format!("Step `{}` requires non-empty operation_key", step.id),
                    ));
                }

                let explicit_set = step
                    .operation_set_slug
                    .as_deref()
                    .or(step.target_set_slug.as_deref());
                let op = lookup_gateway_bank_op(&state.pool, project_id, op_key, explicit_set)
                    .await?;

                let is_non_idempotent_http = op.op_type == "http_call"
                    && op
                        .http_config
                        .as_ref()
                        .and_then(|c| c.get("method"))
                        .and_then(Value::as_str)
                        .is_some_and(|m| {
                            !matches!(
                                m.trim().to_ascii_uppercase().as_str(),
                                "GET" | "HEAD" | "OPTIONS"
                            )
                        });
                if op.is_write || is_non_idempotent_http {
                    verify_mock_write_step_authorization(state, project_id, request_headers)
                        .await?;
                }

                let capture_rules = parse_capture_rules(&op.capture_rules)
                    .map_err(|e| BilingualError::new(e.code, e.message_zh, e.message_en))?;

                let mut ctx = base_request_ctx.clone();
                if let Value::Object(map) = &mut ctx {
                    map.insert(
                        "vars".to_string(),
                        serde_json::to_value(&*vars).unwrap_or_else(|_| json!({})),
                    );
                }

                // Public Mock Gateway strictly runs with allow_persistent_writeback = false (memory-only).
                let capture_targets: HashMap<String, String> = capture_rules
                    .iter()
                    .map(|r| {
                        let dest = r
                            .target_set_slug
                            .as_deref()
                            .unwrap_or(&op.set_slug)
                            .to_string();
                        (r.var.clone(), dest)
                    })
                    .collect();

                let mut response_view = simmock_runner::StepResponseView::default();
                match op.op_type.as_str() {
                    "http_call" => {
                        let http_cfg = op.http_config.as_ref().ok_or_else(|| {
                            BilingualError::new(
                                "gateway.bank_op_invalid",
                                "http_call 操作缺少 http_config",
                                "`http_call` operation is missing `http_config`",
                            )
                        })?;
                        let timeout_ms = u64::try_from(op.timeout_ms).unwrap_or(5_000);
                        let res = execute_http_bank_call(
                            Arc::clone(&state.outbound_policy),
                            &op.key,
                            http_cfg,
                            &capture_rules,
                            timeout_ms,
                            &ctx,
                        )
                        .await
                        .map_err(|e| BilingualError::new(e.code, e.message_zh, e.message_en))?;
                        if let Some(captured) = res.get("captured_vars").and_then(Value::as_object)
                        {
                            for (k, v) in captured {
                                let dest_slug = capture_targets
                                    .get(k)
                                    .map(String::as_str)
                                    .unwrap_or(&op.set_slug);
                                insert_captured_var_in_memory(vars, dest_slug, k, v.clone());
                            }
                        }
                        response_view.status_code = res
                            .get("status_code")
                            .and_then(Value::as_u64)
                            .and_then(|s| u16::try_from(s).ok());
                        response_view.latency_ms = res
                            .get("duration_ms")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0);
                        if let Some(hdrs) = res.get("headers").and_then(Value::as_object) {
                            for (hk, hv) in hdrs {
                                if let Some(s) = hv.as_str() {
                                    response_view.headers.insert(hk.clone(), s.to_string());
                                }
                            }
                        }
                        if let Some(body) = res.get("body") {
                            response_view.body_text = match body {
                                Value::String(s) => s.clone(),
                                Value::Null => String::new(),
                                other => serde_json::to_string(other).unwrap_or_default(),
                            };
                            response_view.body_json = Some(body.clone());
                        }
                    }
                    "db_query" | "redis_cmd" => {
                        let ds_id = op.datasource_id.ok_or_else(|| {
                            BilingualError::new(
                                "gateway.bank_op_invalid",
                                "数据银行操作未绑定数据源",
                                "Bank operation is missing bound datasource_id",
                            )
                        })?;
                        let ds_row = sqlx::query_as::<_, DataSourceRow>(
                            r#"
                            SELECT
                                id, project_id, key, name, scope, managed_by_server,
                                db_type, host, port, database_name, username,
                                secrets_ciphertext, description, preset_id, is_enabled
                            FROM simmock_data_sources
                            WHERE id = $1 AND project_id = $2
                            "#,
                        )
                        .bind(ds_id)
                        .bind(project_id)
                        .fetch_optional(&state.pool)
                        .await
                        .map_err(|_| {
                            BilingualError::new(
                                "gateway.bank_op_error",
                                "查询数据源失败",
                                "Failed to load datasource",
                            )
                        })?
                        .ok_or_else(|| {
                            BilingualError::new(
                                "gateway.datasource_not_found",
                                "绑定的数据源不存在",
                                "Bound datasource not found",
                            )
                        })?;

                        if ds_row.managed_by_server || ds_row.preset_id.is_some() {
                            return Err(BilingualError::new(
                                "server.gateway_preset_bank_op_forbidden",
                                "公开 Mock 网关禁止执行系统预设数据源操作",
                                "Public Mock Gateway forbids executing server-managed preset datasource operations",
                            ));
                        }

                        if !ds_row.is_enabled {
                            return Err(BilingualError::new(
                                "runner.datasource_disabled",
                                "数据源已禁用",
                                "Datasource is disabled",
                            ));
                        }

                        let db_type = validate_db_type(&ds_row.db_type).map_err(|e| {
                            BilingualError::new(e.code, e.message_zh, e.message_en)
                        })?;
                        let scope = validate_env_scope(&ds_row.scope).map_err(|e| {
                            BilingualError::new(e.code, e.message_zh, e.message_en)
                        })?;
                        let (norm_host, norm_db) = validate_and_normalize_connection_target(
                            db_type,
                            &ds_row.host,
                            &ds_row.database_name,
                        )
                        .map_err(|e| BilingualError::new(e.code, e.message_zh, e.message_en))?;
                        let port = ds_row.port.and_then(|p| u16::try_from(p).ok());
                        let has_secret = ds_row
                            .secrets_ciphertext
                            .as_deref()
                            .is_some_and(|s| !s.is_empty());
                        let ds_spec = DataSourceSpec {
                            key: ds_row.key.clone(),
                            name: ds_row.name.clone(),
                            scope,
                            managed_by_server: false,
                            db_type,
                            host: norm_host,
                            port,
                            database_name: norm_db,
                            username: ds_row.username,
                            secret_ref: has_secret
                                .then(|| format!("server-ds://{}/{}", ds_row.project_id, ds_row.id)),
                            is_enabled: true,
                        };

                        let op_type = if op.op_type == "db_query" {
                            BankOperationType::DbQuery
                        } else {
                            BankOperationType::RedisCmd
                        };
                        let redis_args = op.redis_args.as_ref().and_then(|v| {
                            v.as_array().map(|arr| {
                                arr.iter()
                                    .filter_map(|item| item.as_str().map(str::to_owned))
                                    .collect::<Vec<_>>()
                            })
                        });
                        let op_spec = simmock_protocol::BankOperationSpec {
                            key: op.key.clone(),
                            name: op.name.clone(),
                            op_type,
                            datasource_key: ds_spec.key.clone(),
                            sql_text: op.sql_text.clone(),
                            redis_command: op.redis_command.clone(),
                            redis_args,
                            http_config: None,
                            timeout_ms: u64::try_from(op.timeout_ms).unwrap_or(5_000),
                            max_rows: u32::try_from(op.max_rows).ok(),
                            is_write: op.is_write,
                            capture_rules,
                        };
                        let res = state
                            .bank_manager
                            .execute_operation(&ds_spec, &op_spec, &ctx, &[])
                            .await
                            .map_err(|err| {
                                let mapped = map_core_error(err, None);
                                BilingualError::new(mapped.code, mapped.message_zh, mapped.message_en)
                            })?;
                        for (k, v) in res.captured_vars {
                            let dest_slug = capture_targets
                                .get(&k)
                                .map(String::as_str)
                                .unwrap_or(&op.set_slug);
                            insert_captured_var_in_memory(vars, dest_slug, &k, v);
                        }
                        response_view.latency_ms = res.duration_ms as f64;
                        response_view.body_text =
                            serde_json::to_string(&res.result_json).unwrap_or_default();
                        response_view.body_json = Some(res.result_json);
                    }
                    other => {
                        return Err(BilingualError::new(
                            "gateway.bank_op_invalid",
                            format!("不支持的银行操作类型 `{other}`"),
                            format!("Unsupported bank operation type `{other}`"),
                        ));
                    }
                }

                if !step.extract.is_empty() {
                    let extracted = simmock_runner::evaluate_extract_rules(
                        &step.extract,
                        &response_view,
                    )
                    .map_err(|e| BilingualError::new(e.code, e.zh, e.en))?;
                    for rule in &step.extract {
                        let var_name = rule.var.trim();
                        if let Some(val) = extracted.get(var_name) {
                            let dest_slug = rule
                                .target_set_slug
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&op.set_slug);
                            insert_captured_var_in_memory(vars, dest_slug, var_name, val.clone());
                        }
                    }
                }

                trace.push(json!({
                    "step_id": step.id,
                    "kind": "bank_op",
                    "operation_key": op_key,
                    "operation_set_slug": op.set_slug,
                    "db_type": db_type_str_opt(op.op_type.as_str()),
                    "ok": true
                }));
            }
            ScenarioStepKind::ApiCall => {
                trace.push(json!({
                    "step_id": step.id,
                    "kind": "api_call",
                    "skipped": true
                }));
            }
        }
    }

    Ok(trace)
}

/// Executes API `post_steps` on an isolated per-request clone of `vars`.
/// Errors are logged as warnings and appended to `steps_detail` without affecting the mock response.
#[allow(clippy::too_many_arguments)]
pub async fn execute_post_steps_isolated(
    state: &AppState,
    project_id: Uuid,
    api_post_steps: &[ScenarioStepSpec],
    vars: &BTreeMap<String, Value>,
    base_request_ctx: &Value,
    faker_locale: Option<&str>,
    request_headers: Option<&BTreeMap<String, String>>,
    steps_detail: &mut Option<Value>,
) {
    if api_post_steps.is_empty() {
        return;
    }
    let mut isolated_vars = vars.clone();
    let entry = match execute_gateway_steps(
        state,
        project_id,
        api_post_steps,
        &[],
        &mut isolated_vars,
        base_request_ctx,
        faker_locale,
        request_headers,
    )
    .await
    {
        Ok(trace) => trace,
        Err(err) => {
            tracing::warn!(
                project_id = %project_id,
                error_code = %err.code,
                error_en = %err.en,
                "Gateway post_steps failed (ignored so response is unaffected)"
            );
            vec![json!({
                "phase": "post_steps",
                "ok": false,
                "code": err.code,
                "message_en": err.en
            })]
        }
    };
    match steps_detail {
        Some(Value::Array(arr)) => {
            for item in entry {
                let mut tagged = item;
                if let Value::Object(ref mut m) = tagged {
                    m.entry("phase".to_string())
                        .or_insert_with(|| Value::String("post_steps".to_string()));
                }
                arr.push(tagged);
            }
        }
        _ => {
            let tagged: Vec<Value> = entry
                .into_iter()
                .map(|mut item| {
                    if let Value::Object(ref mut m) = item {
                        m.entry("phase".to_string())
                            .or_insert_with(|| Value::String("post_steps".to_string()));
                    }
                    item
                })
                .collect();
            *steps_detail = Some(Value::Array(tagged));
        }
    }
}

fn db_type_str_opt(op_type: &str) -> &str {
    match op_type {
        "db_query" => "sql",
        "redis_cmd" => "redis",
        "http_call" => "http",
        other => other,
    }
}

// ============================================================================
// CORS & Response Helpers
// ============================================================================

#[must_use]
pub fn resolve_cors_origin(headers: &HeaderMap, cors_origins: Option<&Value>) -> Option<String> {
    let origin = headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let allowlist = cors_origins?.as_array()?;
    for item in allowlist {
        if let Some(allowed) = item.as_str().map(str::trim) {
            if !allowed.is_empty() && allowed != "*" && allowed == origin {
                return Some(origin.to_string());
            }
        }
    }
    None
}

pub fn apply_cors_headers(headers: &mut HeaderMap, matched_origin: Option<&str>) {
    for hdr in [
        ACCESS_CONTROL_ALLOW_ORIGIN,
        ACCESS_CONTROL_ALLOW_CREDENTIALS,
        ACCESS_CONTROL_ALLOW_METHODS,
        ACCESS_CONTROL_ALLOW_HEADERS,
        ACCESS_CONTROL_EXPOSE_HEADERS,
        ACCESS_CONTROL_MAX_AGE,
    ] {
        headers.remove(&hdr);
    }

    if let Some(origin) = matched_origin {
        if let Ok(origin_val) = HeaderValue::from_str(origin) {
            headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin_val);
            headers.insert(VARY, HeaderValue::from_static("Origin"));
            headers.insert(
                ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS, HEAD"),
            );
            headers.insert(
                ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(
                    "Content-Type, Authorization, X-Request-Id, X-SimMock-Project, X-Timezone, Time-Zone",
                ),
            );
            headers.insert(
                ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static("X-SimMock-Error-Code, X-Request-Id"),
            );
        }
    }
}

#[must_use]
pub fn scrub_bilingual_error(mut err: BilingualError, secret_values: &[String]) -> BilingualError {
    err.zh = scrub_text_with_secret_values(&err.zh, secret_values);
    err.en = scrub_text_with_secret_values(&err.en, secret_values);
    err
}

pub fn scrub_headers_map(headers: &mut BTreeMap<String, String>, secret_values: &[String]) {
    for val in headers.values_mut() {
        *val = scrub_text_with_secret_values(val, secret_values);
    }
}

#[must_use]
pub fn gateway_error_status(err: &BilingualError) -> u16 {
    if matches!(
        err.code.as_str(),
        "server.gateway_write_bank_op_forbidden"
            | "server.gateway_preset_bank_op_forbidden"
            | "runner.write_not_allowed"
    ) {
        return 403;
    }
    if err.code.starts_with("outbound.")
        || err.en.to_ascii_lowercase().contains("outbound")
        || err.en.to_ascii_lowercase().contains("ssrf")
    {
        return 502;
    }
    500
}

pub fn attach_request_id_box(resp: &mut Response<BoxBody>, request_id: &str) {
    if let Ok(val) = HeaderValue::from_str(request_id) {
        resp.headers_mut().insert(X_REQUEST_ID_HEADER.clone(), val);
    }
}

#[must_use]
pub fn gateway_error_headers(err_code: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "content-type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        ),
        (SIMMOCK_ERROR_CODE_HEADER.to_owned(), err_code.to_owned()),
    ])
}

#[must_use]
pub fn gateway_server_error_response(
    err: ServerError,
    request_id: &str,
    cors_origin: Option<&str>,
    locale: ErrorLocale,
) -> Response<BoxBody> {
    let status = err.status;
    let body = mock_error_json_raw(status.as_u16(), &err.message_zh, &err.message_en, locale);
    let mut resp = Response::new(Full::new(Bytes::from(body)).boxed());
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(code_val) = HeaderValue::from_str(err.code) {
        resp.headers_mut().insert(
            HeaderName::from_static(SIMMOCK_ERROR_CODE_HEADER),
            code_val,
        );
    }
    apply_cors_headers(resp.headers_mut(), cors_origin);
    attach_request_id_box(&mut resp, request_id);
    resp
}

#[must_use]
pub fn gateway_error_json(status_code: u16, err: &BilingualError, locale: ErrorLocale) -> String {
    mock_error_json(status_code, err, locale)
}

fn should_strip_gateway_response_header(status_code: u16, name: &str) -> bool {
    if name.eq_ignore_ascii_case("content-length") {
        return true;
    }
    if !is_hop_by_hop_header(name) {
        return false;
    }
    if status_code == 101
        && (name.eq_ignore_ascii_case("connection") || name.eq_ignore_ascii_case("upgrade"))
    {
        return false;
    }
    true
}

#[must_use]
pub fn build_full_response(
    status_code: u16,
    headers: &BTreeMap<String, String>,
    body: Bytes,
) -> Response<BoxBody> {
    let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(status);
    for (k, v) in headers {
        if should_strip_gateway_response_header(status_code, k) {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }
    builder
        .body(Full::new(body).boxed())
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
}

#[must_use]
pub fn build_streaming_response(
    status_code: u16,
    headers: &BTreeMap<String, String>,
    body: BoxBody,
) -> Response<BoxBody> {
    let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(status);
    for (k, v) in headers {
        if should_strip_gateway_response_header(status_code, k) {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }
    builder
        .body(body)
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
}

#[must_use]
pub fn json_content_type_headers() -> BTreeMap<String, String> {
    BTreeMap::from([(
        "content-type".to_owned(),
        "application/json; charset=utf-8".to_owned(),
    )])
}

// ============================================================================
// Shared Matching, Delay, Header & Template Helpers
// ============================================================================

#[must_use]
pub fn match_protocol_table(
    table: &CompiledProtocolTable,
    method: &str,
    effective_path: Option<&str>,
) -> Option<(String, MatchedProtocolRoute)> {
    let path = effective_path?;
    let res = table.routes.match_route(&RouteRequest {
        method: method.to_owned(),
        path: path.to_owned(),
    });
    if !res.matched {
        return None;
    }
    let route_key = res.api_key?;
    let &api_index = table.api_indices.get(&route_key)?;
    let display_api_key = table
        .display_keys
        .get(&route_key)
        .cloned()
        .unwrap_or(route_key);
    Some((
        path.to_owned(),
        MatchedProtocolRoute {
            api_index,
            display_api_key,
            path_params: res.path_params,
        },
    ))
}

#[must_use]
pub fn select_stub_example_detailed<'a>(
    api: &'a GatewayApiEntry,
    match_req: &MatchRequest,
) -> (Option<&'a GatewayExampleEntry>, DetailedStubMatchResult) {
    if api.examples.is_empty() {
        return (None, DetailedStubMatchResult::default());
    }
    let candidate_keys: Vec<String> = api
        .examples
        .iter()
        .enumerate()
        .map(|(idx, ex)| format!("{}\0{idx:08}", ex.stub.name))
        .collect();
    let candidates: Vec<StubCandidate> = api
        .examples
        .iter()
        .zip(candidate_keys.iter())
        .map(|(entry, key)| {
            let ex = &entry.stub;
            StubCandidate::from_maps(
                key,
                ex.match_mode,
                ex.is_default,
                ex.sort_order,
                (!ex.match_headers.is_empty()).then_some(&ex.match_headers),
                (!ex.match_query.is_empty()).then_some(&ex.match_query),
                (!ex.match_path_params.is_empty()).then_some(&ex.match_path_params),
                (!ex.match_body.is_empty()).then_some(&ex.match_body),
            )
            .with_example_id(entry.id.to_string())
        })
        .collect();
    let res = match_stub_detailed(&candidates, match_req);
    let selected = res
        .stub_name
        .as_deref()
        .and_then(|winning_key| winning_key.rsplit_once('\0'))
        .and_then(|(_, idx_str)| idx_str.parse::<usize>().ok())
        .and_then(|idx| api.examples.get(idx));
    (selected, res)
}

#[must_use]
pub fn select_stub_example<'a>(
    api: &'a GatewayApiEntry,
    match_req: &MatchRequest,
) -> Option<&'a GatewayExampleEntry> {
    select_stub_example_detailed(api, match_req).0
}

/// Builds a zero-value-leak `match_diagnostics` JSON payload for HTTP 406 stub misses.
#[must_use]
pub fn build_stub_miss_diagnostics_json(
    api_has_examples: bool,
    detailed: &DetailedStubMatchResult,
    parsed_body: &ParsedRequestBody,
) -> Value {
    let reason = if !api_has_examples || detailed.failed_examples.is_empty() {
        "no_response_templates"
    } else {
        "conditions_failed"
    };
    let examples: Vec<Value> = detailed
        .failed_examples
        .iter()
        .map(|ex| {
            let clean_name = ex
                .name
                .split('\0')
                .next()
                .unwrap_or(&ex.name)
                .to_owned();
            json!({
                "example_id": ex.example_id,
                "name": clean_name,
                "is_default": ex.is_default,
                "mode": ex.mode,
                "reason": ex.reason,
                "failed": ex.failed,
                "failed_truncated": ex.failed_truncated,
            })
        })
        .collect();
    let mut payload = json!({
        "source": "stub_miss",
        "reason": reason,
        "body_format": parsed_body.format.as_str(),
        "examples": examples,
        "truncated": detailed.truncated,
    });
    if let Some(ref ct) = parsed_body.content_type {
        payload["content_type"] = Value::String(ct.clone());
    }
    if let Some(ref note) = parsed_body.parse_note {
        payload["parse_note"] = Value::String(note.clone());
    }
    payload
}

/// Builds a zero-value-leak `match_diagnostics` JSON payload for HTTP 404 route misses.
#[must_use]
pub fn build_route_miss_diagnostics_json(diag: &RouteMissDiagnosis) -> Value {
    json!({
        "source": "miss",
        "reason": diag.reason,
        "allowed_methods": diag.allowed_methods,
    })
}

/// Diagnoses a route miss across HTTP, GraphQL, SSE, and WebSocket compiled route tables.
#[must_use]
pub fn diagnose_project_route_miss(
    data: &GatewayProjectData,
    method: &str,
    effective_path: Option<&str>,
) -> RouteMissDiagnosis {
    let Some(path) = effective_path else {
        return RouteMissDiagnosis {
            reason: "path_not_matched".to_owned(),
            allowed_methods: Vec::new(),
        };
    };
    let req = RouteRequest {
        method: method.to_owned(),
        path: path.to_owned(),
    };
    let mut allowed: Vec<String> = Vec::new();
    let mut saw_method_miss = false;
    let mut saw_compile_error = false;
    for table in [
        &data.http_table,
        &data.graphql_table,
        &data.sse_table,
        &data.ws_table,
    ] {
        let d = table.routes.diagnose_miss(&req);
        if d.reason == "method_not_matched" {
            saw_method_miss = true;
            for m in d.allowed_methods {
                if !allowed.contains(&m) {
                    allowed.push(m);
                }
            }
        } else if d.reason == "path_match_failed" {
            saw_compile_error = true;
        }
    }
    if saw_method_miss {
        allowed.sort();
        allowed.truncate(simmock_matcher::MATCH_DIAG_MAX_METHODS);
        return RouteMissDiagnosis {
            reason: "method_not_matched".to_owned(),
            allowed_methods: allowed,
        };
    }
    if saw_compile_error {
        return RouteMissDiagnosis {
            reason: "path_match_failed".to_owned(),
            allowed_methods: Vec::new(),
        };
    }
    RouteMissDiagnosis {
        reason: "path_not_matched".to_owned(),
        allowed_methods: Vec::new(),
    }
}

/// Re-export `parse_request_body` for gateway handlers.
#[must_use]
pub fn parse_gateway_request_body(
    headers: &BTreeMap<String, String>,
    body_bytes: &[u8],
) -> ParsedRequestBody {
    parse_request_body(headers, body_bytes)
}

#[must_use]
pub fn compute_delay_ms_capped(stub: &ExampleStub) -> u64 {
    let strategy = stub.delay_strategy.trim().to_ascii_lowercase();
    let raw = match strategy.as_str() {
        "random" | "uniform" => {
            let low = stub.delay_min.min(stub.delay_max);
            let high = stub.delay_min.max(stub.delay_max);
            if low == high {
                low
            } else {
                use rand::Rng as _;
                rand::thread_rng().gen_range(low..=high)
            }
        }
        _ => stub.response_delay,
    };
    raw.min(MAX_GATEWAY_DELAY_MS)
}

#[must_use]
pub fn canonical_api_key(api: &ApiSpec) -> String {
    if api.protocol == ProtocolKind::Grpc {
        return format!("/{}", grpc_api_normalized_path(api));
    }
    let method = api.method.trim().to_ascii_uppercase();
    if method.is_empty() {
        api.path.clone()
    } else {
        format!("{method}:{}", api.path)
    }
}

#[must_use]
pub fn grpc_api_normalized_path(api: &ApiSpec) -> String {
    let trimmed = api.path.trim().trim_start_matches('/');
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    if let Some(grpc) = &api.grpc {
        return format!(
            "{}/{}",
            grpc.service.trim().trim_start_matches('/'),
            grpc.method_name.trim().trim_start_matches('/')
        );
    }
    String::new()
}

#[must_use]
pub fn normalize_base_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

#[must_use]
pub fn strip_base_path(normalized_base_path: &str, raw_path: &str) -> Option<String> {
    if normalized_base_path.is_empty() {
        return Some(raw_path.to_owned());
    }
    if raw_path == normalized_base_path {
        return Some("/".to_owned());
    }
    raw_path
        .strip_prefix(normalized_base_path)
        .filter(|rest| rest.starts_with('/'))
        .map(str::to_owned)
}

#[must_use]
pub fn collect_headers_map(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (name, val) in headers {
        if let Ok(s) = val.to_str() {
            let key = name.as_str().to_ascii_lowercase();
            map.entry(key)
                .and_modify(|existing: &mut String| {
                    existing.push_str(", ");
                    existing.push_str(s);
                })
                .or_insert_with(|| s.to_owned());
        }
    }
    map
}

#[must_use]
pub fn parse_query_params(raw_query: Option<&str>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(q) = raw_query {
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            map.insert(k.into_owned(), v.into_owned());
        }
    }
    map
}

#[must_use]
pub fn merge_headers(
    global_headers: &BTreeMap<String, String>,
    stub_headers: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut merged = BTreeMap::new();
    for (k, v) in global_headers {
        merged.insert(k.trim().to_ascii_lowercase(), v.clone());
    }
    for (k, v) in stub_headers {
        merged.insert(k.trim().to_ascii_lowercase(), v.clone());
    }
    merged
}

#[must_use]
pub fn extract_string_operator_and_value(spec: &Value) -> (MatchOperator, Option<String>) {
    let cand = StubCandidate::from_maps(
        "tmp",
        MatchMode::All,
        false,
        0,
        Some(&BTreeMap::from([("k".to_owned(), spec.clone())])),
        None,
        None,
        None,
    );
    let Some(PredicateRule {
        operator, expected, ..
    }) = cand.predicates.into_iter().next()
    else {
        return (MatchOperator::EqualTo, None);
    };
    let val = expected.and_then(|v| match v {
        Value::String(s) => Some(s),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    });
    (operator, val)
}

pub fn build_template_engine(
    faker_locale: Option<&str>,
    outbound_policy: Arc<dyn OutboundPolicy>,
) -> TemplateEngine {
    let runner_http =
        RunnerHttpClient::new(Arc::clone(&outbound_policy), OutboundCaller::TemplateHttpFn);
    let guarded_http = GuardedHttpClient::new(
        outbound_policy,
        Arc::new(RunnerHttpTransport::new(runner_http)),
        OutboundCaller::TemplateHttpFn,
    );

    TemplateEngine::new()
        .with_locale(faker_locale)
        .with_http_client(guarded_http)
}

async fn run_blocking_template<F, R>(
    render_semaphore: Arc<tokio::sync::Semaphore>,
    f: F,
) -> Result<R, BilingualError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let _permit = tokio::time::timeout(Duration::from_secs(5), render_semaphore.acquire_owned())
        .await
        .map_err(|_| {
            BilingualError::new(
                "gateway.template_busy",
                "模板渲染并发槽位已满，请稍后重试",
                "Template rendering concurrency limit reached; retry later",
            )
        })?
        .map_err(|_| {
            BilingualError::new(
                "gateway.template_failed",
                "模板渲染信号量已关闭",
                "Template rendering semaphore closed",
            )
        })?;
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        BilingualError::new(
            "gateway.template_failed",
            format!("模板渲染任务异常: {e}"),
            format!("Template rendering task failed: {e}"),
        )
    })
}

pub async fn render_text_async(
    template: String,
    ctx: Value,
    faker_locale: Option<String>,
    outbound_policy: Arc<dyn OutboundPolicy>,
    render_semaphore: Arc<tokio::sync::Semaphore>,
) -> Result<String, BilingualError> {
    if !template.contains("${") {
        return Ok(template);
    }
    run_blocking_template(render_semaphore, move || {
        let mut engine = build_template_engine(faker_locale.as_deref(), outbound_policy);
        let expanded = engine.expand_context_vars(
            &ctx,
            simmock_template::VarExpandOptions::default(),
        )?;
        engine.render_text(&template, &expanded)
    })
    .await?
}

pub async fn render_json_value_async(
    template: String,
    ctx: Value,
    faker_locale: Option<String>,
    outbound_policy: Arc<dyn OutboundPolicy>,
    render_semaphore: Arc<tokio::sync::Semaphore>,
) -> Result<Value, BilingualError> {
    run_blocking_template(render_semaphore, move || {
        let mut engine = build_template_engine(faker_locale.as_deref(), outbound_policy);
        let expanded = engine.expand_context_vars(
            &ctx,
            simmock_template::VarExpandOptions::default(),
        )?;
        if let Ok(parsed) = serde_json::from_str::<Value>(&template) {
            engine.render_json(&parsed, &expanded)
        } else {
            let rendered_text = engine.render_text(&template, &expanded)?;
            serde_json::from_str::<Value>(&rendered_text).map_err(|e| {
                BilingualError::new(
                    "gateway.invalid_json_output",
                    format!("渲染结果不是有效 JSON: {e}"),
                    format!("Rendered payload is not valid JSON: {e}"),
                )
            })
        }
    })
    .await?
}

pub async fn render_stub_body_async(
    response_body: String,
    response_format: String,
    ctx: Value,
    faker_locale: Option<String>,
    outbound_policy: Arc<dyn OutboundPolicy>,
    render_semaphore: Arc<tokio::sync::Semaphore>,
) -> Result<String, BilingualError> {
    if response_body.is_empty() {
        return Ok(String::new());
    }
    run_blocking_template(render_semaphore, move || {
        let mut engine = build_template_engine(faker_locale.as_deref(), outbound_policy);
        let expanded = engine.expand_context_vars(
            &ctx,
            simmock_template::VarExpandOptions::default(),
        )?;
        let prefer_json =
            response_format.is_empty() || response_format.eq_ignore_ascii_case("json");
        if prefer_json {
            if let Ok(parsed) = serde_json::from_str::<Value>(&response_body) {
                if matches!(parsed, Value::Object(_) | Value::Array(_))
                    || response_format.eq_ignore_ascii_case("json")
                {
                    let rendered = engine.render_json(&parsed, &expanded)?;
                    return serde_json::to_string(&rendered).map_err(|e| {
                        BilingualError::new(
                            "gateway.serialize_failed",
                            format!("序列化渲染 JSON 响应失败: {e}"),
                            format!("Failed to serialize rendered JSON response: {e}"),
                        )
                    });
                }
            }
        }
        engine.render_text(&response_body, &expanded)
    })
    .await?
}

pub async fn render_response_headers_async(
    headers: BTreeMap<String, String>,
    ctx: Value,
    faker_locale: Option<String>,
    outbound_policy: Arc<dyn OutboundPolicy>,
    render_semaphore: Arc<tokio::sync::Semaphore>,
) -> BTreeMap<String, String> {
    let filtered: BTreeMap<String, String> = headers
        .into_iter()
        .filter(|(k, _)| !is_hop_by_hop_header(k) && !k.eq_ignore_ascii_case("content-length"))
        .collect();
    let has_templates = filtered
        .iter()
        .any(|(k, v)| k.contains("${") || v.contains("${"));
    if !has_templates {
        return filtered;
    }
    run_blocking_template(render_semaphore, move || {
        let mut engine = build_template_engine(faker_locale.as_deref(), outbound_policy);
        let expanded = engine
            .expand_context_vars(&ctx, simmock_template::VarExpandOptions::default())
            .unwrap_or(ctx);
        let mut out = BTreeMap::new();
        for (k, v) in filtered {
            let rendered_k = if k.contains("${") {
                engine.render_text(&k, &expanded).unwrap_or(k)
            } else {
                k
            };
            let rendered_v = if v.contains("${") {
                engine.render_text(&v, &expanded).unwrap_or(v)
            } else {
                v
            };
            out.insert(rendered_k, rendered_v);
        }
        out
    })
    .await
    .unwrap_or_default()
}

#[must_use]
pub fn non_empty_owned(s: &str) -> Option<String> {
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[must_use]
pub fn elapsed_ms_i32(started_at: Instant) -> i32 {
    i32::try_from(started_at.elapsed().as_millis()).unwrap_or(i32::MAX)
}

fn insert_captured_var_in_memory(
    vars: &mut BTreeMap<String, Value>,
    dest_set_slug: &str,
    name: &str,
    value: Value,
) {
    if !dest_set_slug.is_empty() {
        let entry = vars
            .entry(dest_set_slug.to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Value::Object(set_map) = entry {
            set_map.insert(name.to_string(), value.clone());
        }
    }
    if dest_set_slug == "global"
        && name != "global"
        && !matches!(vars.get(name), Some(Value::Object(_)))
    {
        vars.insert(name.to_string(), value);
    }
}

pub fn clone_project_vars(data: &GatewayProjectData) -> BTreeMap<String, Value> {
    data.vars.clone()
}

#[must_use]
pub fn looks_like_graphql_payload(
    method: &str,
    body_json: Option<&Value>,
    query: &BTreeMap<String, String>,
) -> bool {
    let query_has_gql = ["query", "operationName", "operation_name"]
        .iter()
        .any(|key| query.get(*key).is_some_and(|v| !v.trim().is_empty()));
    if method.eq_ignore_ascii_case("GET") {
        return query_has_gql;
    }
    if !method.eq_ignore_ascii_case("POST") {
        return false;
    }
    if let Some(Value::Object(obj)) = body_json {
        if obj.contains_key("query")
            || obj.contains_key("operationName")
            || obj.contains_key("operation_name")
        {
            return true;
        }
    }
    query_has_gql
}

#[must_use]
pub fn is_hop_by_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailers"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entry(method: &str, path: &str, match_type: MatchType) -> GatewayApiEntry {
        GatewayApiEntry {
            id: Uuid::new_v4(),
            spec: ApiSpec {
                protocol: ProtocolKind::Http,
                directory_path: String::new(),
                method: method.to_owned(),
                path: path.to_owned(),
                match_type,
                priority: 0,
                name: path.to_owned(),
                description: String::new(),
                sort_order: 0,
                pre_steps: Vec::new(),
                post_steps: Vec::new(),
                grpc: None,
                assertions: Vec::new(),
                examples: Vec::new(),
            },
            examples: Vec::new(),
        }
    }

    #[test]
    fn protocol_table_normalizes_missing_leading_slash_for_exact_and_template() {
        let apis = vec![
            make_entry("GET", "a", MatchType::Exact),
            make_entry("GET", "/b", MatchType::Exact),
            make_entry("GET", "users/{id}", MatchType::Template),
            make_entry("GET", "users", MatchType::Contains),
            make_entry("GET", "^/orders/[0-9]+$", MatchType::Regex),
        ];
        let table = CompiledProtocolTable::from_apis(&apis, ProtocolKind::Http);

        let hit_a = match_protocol_table(&table, "GET", Some("/a")).expect("exact without slash");
        assert_eq!(hit_a.1.api_index, 0);

        let hit_b = match_protocol_table(&table, "GET", Some("/b")).expect("exact with slash");
        assert_eq!(hit_b.1.api_index, 1);

        let hit_tpl =
            match_protocol_table(&table, "GET", Some("/users/42")).expect("template without slash");
        assert_eq!(hit_tpl.1.api_index, 2);
        assert_eq!(hit_tpl.1.path_params.get("id").map(String::as_str), Some("42"));

        let hit_contains =
            match_protocol_table(&table, "GET", Some("/api/users/42")).expect("contains route");
        assert_eq!(hit_contains.1.api_index, 3);

        let hit_regex =
            match_protocol_table(&table, "GET", Some("/orders/123")).expect("regex route");
        assert_eq!(hit_regex.1.api_index, 4);
    }

    #[test]
    fn project_vars_and_env_isolate_sets_and_remove_interface_namespace() {
        let now = chrono::Utc::now();
        let mut vars = BTreeMap::new();
        vars.insert("阿萨德阿萨德".to_string(), json!("全局中文值"));
        vars.insert("global".to_string(), json!({ "阿萨德阿萨德": "全局中文值" }));
        vars.insert("test".to_string(), json!({ "token": "TEST_TOK" }));
        vars.insert("uat".to_string(), json!({ "token": "UAT_TOK" }));

        let mut env_vars = serde_json::Map::new();
        env_vars.insert("BASE_URL".to_string(), json!("https://api.example.com"));

        let data = GatewayProjectData {
            project: ProjectRecord {
                id: Uuid::new_v4(),
                code: "demo".to_string(),
                name: "Demo".to_string(),
                description: String::new(),
                faker_locale: "zh_CN".to_string(),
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
            apis: Vec::new(),
            http_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Http),
            graphql_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Graphql),
            sse_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Sse),
            ws_table: CompiledProtocolTable::from_apis(&[], ProtocolKind::Websocket),
            grpc_apis: Vec::new(),
            normalized_base_path: String::new(),
            global_headers: BTreeMap::new(),
            env_vars: env_vars.clone(),
            server_env_vars_by_slug: HashMap::new(),
            vars,
            secret_values: Vec::new(),
            proto_sources: BTreeMap::new(),
            environments: Vec::new(),
        };

        let merged = clone_project_vars(&data);
        let ctx = build_template_context(&TemplateRequestContext {
            method: "GET".to_owned(),
            path: "/".to_owned(),
            env: data.env_vars.clone(),
            vars: merged.clone(),
            ..TemplateRequestContext::default()
        });
        let mut engine = simmock_template::TemplateEngine::new();
        assert!(!merged.contains_key("interface"));
        assert!(!ctx["vars"].as_object().unwrap().contains_key("interface"));
        let absent_iface_expr = format!("${{default(vars.{}, 'ABSENT')}}", "interface");
        let rendered = engine
            .render_json(
                &json!({
                    "g": "${vars.global.阿萨德阿萨德}",
                    "test_tok": "${vars.test.token}",
                    "uat_tok": "${vars.uat.token}",
                    "flat": "${vars.阿萨德阿萨德}",
                    "base": "${env.BASE_URL}",
                    "no_iface": absent_iface_expr
                }),
                &ctx,
            )
            .expect("gateway vars and env render isolated sets without interface");
        assert_eq!(
            rendered,
            json!({
                "g": "全局中文值",
                "test_tok": "TEST_TOK",
                "uat_tok": "UAT_TOK",
                "flat": "全局中文值",
                "base": "https://api.example.com",
                "no_iface": "ABSENT"
            })
        );

        let ns_json_err = engine
            .render_json(&json!({ "ok": "${vars.global}" }), &ctx)
            .expect_err("rendering vars.global namespace directly must fail");
        assert_eq!(ns_json_err.code, "template.namespace_not_renderable");

        let ns_root_err = engine
            .render_text("${vars}", &ctx)
            .expect_err("rendering vars namespace directly must fail");
        assert_eq!(ns_root_err.code, "template.namespace_not_renderable");

        // Verify unified request.body / request.raw_body / request.form / request.client_ip fields.
        let mut form_headers = BTreeMap::new();
        form_headers.insert(
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        );
        let form_ctx = build_template_context(&TemplateRequestContext {
            method: "POST".to_owned(),
            path: "/submit".to_owned(),
            headers: form_headers,
            raw_body: Some("sku=S1&qty=2".to_owned()),
            client_ip: Some("203.0.113.9".to_owned()),
            vars: merged.clone(),
            ..TemplateRequestContext::default()
        });
        let rendered_form = engine
            .render_json(
                &json!({
                    "body": "${request.body}",
                    "raw": "${request.raw_body}",
                    "sku": "${request.form.sku}",
                    "ip": "${request.client_ip}"
                }),
                &form_ctx,
            )
            .expect("gateway unified context renders non-json body, raw_body, form, and client_ip");
        assert_eq!(
            rendered_form,
            json!({
                "body": "sku=S1&qty=2",
                "raw": "sku=S1&qty=2",
                "sku": "S1",
                "ip": "203.0.113.9"
            })
        );
    }

    #[test]
    fn is_grpc_headers_rejects_grpc_web_and_accepts_standard_variants() {
        let mut h = HeaderMap::new();
        h.insert(CONTENT_TYPE, "application/grpc".parse().unwrap());
        assert!(is_grpc_headers(&h));
        h.insert(CONTENT_TYPE, "application/grpc+proto".parse().unwrap());
        assert!(is_grpc_headers(&h));
        h.insert(CONTENT_TYPE, "application/grpc; charset=utf-8".parse().unwrap());
        assert!(is_grpc_headers(&h));
        h.insert(CONTENT_TYPE, "application/grpc-web".parse().unwrap());
        assert!(!is_grpc_headers(&h));
        h.insert(CONTENT_TYPE, "application/grpc-web-text".parse().unwrap());
        assert!(!is_grpc_headers(&h));
    }
}
