use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use chrono::{Datelike, Utc};
use futures_util::{SinkExt, StreamExt};
use http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    AUTHORIZATION, CONTENT_DISPOSITION, CONTENT_TYPE, HOST, ORIGIN,
};
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use serde_json::{json, Value};
use simmock_runner::{decode_grpc_frames, encode_grpc_frame, DynamicProtoRegistry};
use simmock_template::{IpCidr, ServerStrictPolicy};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tower::Service;
use url::Url;
use uuid::Uuid;

use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::db::run_migrations;
use simmock_server::http_app::{handle_incoming_request, SimMockHttpService};
use simmock_server::logging::init_tracing;
use simmock_server::state::AppState;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-mock-gateway-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-gw-2026";

const DEMO_PROTO: &str = r#"
syntax = "proto3";
package demo;

message HelloRequest {
  string name = 1;
}

message HelloReply {
  string message = 1;
}

service Greeter {
  rpc SayHello (HelloRequest) returns (HelloReply);
  rpc StreamHello (HelloRequest) returns (stream HelloReply);
}
"#;

fn replace_db_name(base_url: &Url, db_name: &str) -> String {
    let mut u = base_url.clone();
    u.set_path(&format!("/{db_name}"));
    u.to_string()
}

struct TempPgDb {
    admin_pool: PgPool,
    pool: PgPool,
    db_url: String,
    db_name: String,
}

impl TempPgDb {
    async fn create() -> Self {
        let base_url_str = std::env::var("SIMMOCK_TEST_DB_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_TEST_DB_URL.to_string());
        let base_url = validate_postgres_url(&base_url_str).expect("valid PostgreSQL test URL");

        let admin_pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&base_url_str)
            .await
            .expect("connect to base PostgreSQL test database");

        let suffix = Uuid::new_v4().simple().to_string();
        let db_name = format!("simmock_e2e_gw_{}", &suffix[..10]);

        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&admin_pool)
            .await
            .expect("create temp E2E database");

        let db_url = replace_db_name(&base_url, &db_name);
        let pool = match PgPoolOptions::new().max_connections(16).connect(&db_url).await {
            Ok(pool) => pool,
            Err(err) => {
                let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
                    .execute(&admin_pool)
                    .await;
                panic!("connect to temp E2E database failed: {err}");
            }
        };

        if let Err(err) = run_migrations(&pool).await {
            pool.close().await;
            let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
                .execute(&admin_pool)
                .await;
            panic!("run migrations on temp E2E database failed: {err}");
        }

        Self {
            admin_pool,
            pool,
            db_url,
            db_name,
        }
    }

    async fn cleanup(self) {
        self.pool.close().await;
        let _ = sqlx::query(&format!(
            "DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)",
            self.db_name
        ))
        .execute(&self.admin_pool)
        .await;
        self.admin_pool.close().await;
    }
}

fn build_strict_state(db: &TempPgDb) -> AppState {
    let cfg = ServerConfig::new(
        &db.db_url,
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        16,
    )
    .expect("valid test ServerConfig");
    AppState::new(db.pool.clone(), cfg)
}

fn build_loopback_allowed_state(db: &TempPgDb) -> AppState {
    let cfg = ServerConfig::new(
        &db.db_url,
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        16,
    )
    .expect("valid test ServerConfig");
    let loopback_cidr = IpCidr::parse("127.0.0.1/32").expect("valid loopback CIDR");
    let policy = Arc::new(ServerStrictPolicy::new().with_allow_cidrs(vec![loopback_cidr]));
    AppState::with_outbound_policy(db.pool.clone(), cfg, policy)
}

async fn start_live_server(state: AppState) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind live server");
    let addr = listener.local_addr().expect("local addr");
    let join = tokio::spawn(async move {
        loop {
            let Ok((stream, peer_addr)) = listener.accept().await else {
                break;
            };
            let st = state.clone();
            tokio::spawn(async move {
                let io = TokioIo::new(stream);
                let svc = service_fn(move |req| {
                    let s = st.clone();
                    async move { handle_incoming_request(s, Some(peer_addr), req).await }
                });
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection_with_upgrades(io, svc)
                    .await;
            });
        }
    });
    (addr, join)
}

async fn api_call(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    let payload_bytes = match body {
        Some(v) => {
            builder = builder.header(CONTENT_TYPE, "application/json");
            Bytes::from(serde_json::to_vec(&v).expect("serialize request json"))
        }
        None => Bytes::new(),
    };
    let req = builder.body(Full::new(payload_bytes)).expect("build request");
    let mut svc = SimMockHttpService::with_peer_addr(
        state.clone(),
        Some(SocketAddr::from(([127, 0, 0, 1], 45454))),
    );
    std::future::poll_fn(|cx| svc.poll_ready(cx))
        .await
        .expect("ready");
    let resp = svc.call(req).await.expect("infallible");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("collect").to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes).to_string() }));
    (status, val)
}

async fn http1_call(
    addr: SocketAddr,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> (StatusCode, http::HeaderMap, Bytes) {
    let stream = TcpStream::connect(addr).await.expect("connect tcp");
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .expect("http1 handshake");
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(HOST, addr.to_string());
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req_bytes = body.map(Bytes::copy_from_slice).unwrap_or_default();
    let req = builder.body(Full::new(req_bytes)).expect("build http1 req");
    let resp = sender.send_request(req).await.expect("send http1 req");
    let status = resp.status();
    let resp_headers = resp.headers().clone();
    let collected = resp.into_body().collect().await.expect("collect http1").to_bytes();
    (status, resp_headers, collected)
}

async fn http2_grpc_call(
    addr: SocketAddr,
    authority: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Bytes,
) -> (StatusCode, http::HeaderMap, Bytes, http::HeaderMap) {
    let stream = TcpStream::connect(addr).await.expect("connect tcp h2");
    let (mut sender, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
            .await
            .expect("http2 handshake");
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let uri = format!("http://{authority}{path}");
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(CONTENT_TYPE, "application/grpc")
        .header("te", "trailers");
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req = builder.body(Full::new(body)).expect("build h2 req");
    let resp = sender.send_request(req).await.expect("send h2 req");
    let status = resp.status();
    let resp_headers = resp.headers().clone();
    let collected = resp.into_body().collect().await.expect("collect h2");
    let trailers = collected.trailers().cloned().unwrap_or_default();
    let data = collected.to_bytes();
    (status, resp_headers, data, trailers)
}

async fn bootstrap_admin_and_project(
    state: &AppState,
    code: &str,
    extra_project_fields: Value,
) -> (String, String) {
    let (st, setup_res) = api_call(
        state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({
            "username": "admin_gw",
            "password": "AdminPassword!2026",
            "display_name": "Gateway Admin"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup failed: {setup_res}");
    let jwt = setup_res["access_token"].as_str().expect("access_token").to_string();

    let mut proj_body = json!({
        "code": code,
        "name": format!("Project {code}"),
        "faker_locale": "zh_CN",
        "global_headers": { "X-Global-Mock": "simmock-gw" },
        "cors_origins": ["https://app.example.com"]
    });
    if let (Some(dst), Some(src)) = (proj_body.as_object_mut(), extra_project_fields.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }

    let (st, proj_res) = api_call(
        state,
        Method::POST,
        "/api/projects",
        Some(&jwt),
        Some(proj_body),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create project failed: {proj_res}");
    let project_id = proj_res["project"]["id"].as_str().expect("proj id").to_string();
    (jwt, project_id)
}

#[tokio::test]
async fn e2e_full_protocol_gateway_cors_and_ssrf() {
    init_tracing();
    let db = TempPgDb::create().await;
    let strict_state = build_strict_state(&db);
    let (strict_addr, strict_handle) = start_live_server(strict_state.clone()).await;

    let project_code = "gw-demo";
    let (jwt, project_id) = bootstrap_admin_and_project(
        &strict_state,
        project_code,
        json!({ "base_path": "/v1" }),
    )
    .await;

    // ------------------------------------------------------------------------
    // 1. CORS wildcard rejection + preflight + exact origin match
    // ------------------------------------------------------------------------
    let (st, bad_cors_res) = api_call(
        &strict_state,
        Method::PATCH,
        &format!("/api/projects/{project_code}"),
        Some(&jwt),
        Some(json!({ "cors_origins": ["*"] })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "wildcard CORS must be rejected: {bad_cors_res}");

    let (st, opt_hdrs, _) = http1_call(
        strict_addr,
        Method::OPTIONS,
        "/mock/gw-demo/v1/anything",
        &[(ORIGIN.as_str(), "https://app.example.com")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(
        opt_hdrs.get(ACCESS_CONTROL_ALLOW_ORIGIN).and_then(|v| v.to_str().ok()),
        Some("https://app.example.com")
    );
    assert!(opt_hdrs.contains_key(ACCESS_CONTROL_ALLOW_METHODS));
    assert!(opt_hdrs.contains_key(ACCESS_CONTROL_ALLOW_HEADERS));

    let (st, evil_opt_hdrs, _) = http1_call(
        strict_addr,
        Method::OPTIONS,
        "/mock/gw-demo/v1/anything",
        &[(ORIGIN.as_str(), "https://evil.example.com")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(
        !evil_opt_hdrs.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN),
        "mismatched origin must not receive Access-Control-Allow-Origin"
    );

    // Path traversal blocked cleanly
    let (st, _, _) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/%2e%2e/etc/passwd",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // ------------------------------------------------------------------------
    // 2. HTTP Dynamic Mock (template path, $set/$if, Faker zh_CN, delay, pre_steps, secret scrubbing)
    // ------------------------------------------------------------------------
    let (st, var_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/bank-variables"),
        Some(&jwt),
        Some(json!({
            "key": "secret_api_token",
            "name": "SECRET_API_TOKEN",
            "scope": "global",
            "is_secret": true,
            "value": "super-secret-bank-val-999"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create secret var failed: {var_res}");

    let (st, ord_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "POST",
            "path": "/orders/{id}",
            "match_type": "template",
            "priority": 10,
            "name": "Create Order",
            "pre_steps": [
                {
                    "id": "set-tag",
                    "kind": "set_var",
                    "var_name": "computed_tag",
                    "value": "tag-${req.path_params.id}"
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create http api: {ord_api_res}");
    let ord_api_id = ord_api_res["api"]["id"].as_str().expect("ord api id");

    let (st, ord_ex_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{ord_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "vip-order",
            "is_default": true,
            "status_code": 201,
            "response_delay": 25,
            "delay_strategy": "fixed",
            "response_format": "json",
            "response_body": r#"{"$set":{"tier":{"$if":"${req.body.vip}","$then":"gold","$else":"silver"}},"order_id":"${request.path_params.id}","tag":"${vars.computed_tag}","customer":"${faker.name()}","tier":"${tier}","raw_len":"${len(request.raw_body)}","ip":"${request.client_ip}"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create http example: {ord_ex_res}");

    let t0 = std::time::Instant::now();
    let (st, resp_hdrs, resp_bytes) = http1_call(
        strict_addr,
        Method::POST,
        "/mock/gw-demo/v1/orders/ord-88",
        &[
            (CONTENT_TYPE.as_str(), "application/json"),
            (ORIGIN.as_str(), "https://app.example.com"),
            (AUTHORIZATION.as_str(), "Bearer my-live-secret-jwt"),
            ("x-api-key", "live-api-key-123"),
        ],
        Some(br#"{"vip":true,"echo":"super-secret-bank-val-999"}"#),
    )
    .await;
    assert!(t0.elapsed().as_millis() >= 20, "response_delay must be honored");
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        resp_hdrs.get("x-global-mock").and_then(|v| v.to_str().ok()),
        Some("simmock-gw")
    );
    assert_eq!(
        resp_hdrs.get(ACCESS_CONTROL_ALLOW_ORIGIN).and_then(|v| v.to_str().ok()),
        Some("https://app.example.com")
    );
    let ord_json: Value = serde_json::from_slice(&resp_bytes).expect("parse order json");
    assert_eq!(ord_json["order_id"], json!("ord-88"));
    assert_eq!(ord_json["tag"], json!("tag-ord-88"));
    assert_eq!(ord_json["tier"], json!("gold"));
    assert_eq!(ord_json["raw_len"], json!(br#"{"vip":true,"echo":"super-secret-bank-val-999"}"#.len()));
    assert!(!ord_json["ip"].as_str().unwrap_or_default().is_empty());
    assert!(!ord_json["customer"].as_str().unwrap_or_default().is_empty());

    // Non-JSON text body & application/x-www-form-urlencoded form context checks
    let (st, echo_ctx_api) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "POST",
            "path": "/ctx-echo",
            "match_type": "exact",
            "name": "Echo Context"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create ctx-echo api: {echo_ctx_api}");
    let echo_ctx_id = echo_ctx_api["api"]["id"].as_str().expect("echo ctx id");
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{echo_ctx_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "echo-ctx",
            "is_default": true,
            "status_code": 200,
            "response_format": "json",
            "response_body": r#"{"body":"${request.body}","raw":"${request.raw_body}","form_a":"${default(request.form.a, '')}","ip":"${request.client_ip}"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, form_bytes) = http1_call(
        strict_addr,
        Method::POST,
        "/mock/gw-demo/v1/ctx-echo",
        &[
            (CONTENT_TYPE.as_str(), "application/x-www-form-urlencoded"),
            ("x-forwarded-for", "198.51.100.77, 10.0.0.2"),
        ],
        Some(b"a=hello+simmock"),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let form_json: Value = serde_json::from_slice(&form_bytes).expect("parse form echo");
    assert_eq!(
        form_json,
        json!({
            "body": "a=hello+simmock",
            "raw": "a=hello+simmock",
            "form_a": "hello simmock",
            "ip": "127.0.0.1"
        })
    );

    // ------------------------------------------------------------------------
    // 3. GraphQL Mock (`operationName` + `variables` matching)
    // ------------------------------------------------------------------------
    let (st, gql_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "graphql",
            "method": "POST",
            "path": "/graphql",
            "match_type": "exact",
            "name": "GraphQL Endpoint"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create gql api: {gql_api_res}");
    let gql_api_id = gql_api_res["api"]["id"].as_str().expect("gql api id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{gql_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "get-user-42",
            "match_body": {
                "operationName": "GetUser",
                "jsonpath:$.variables.id": "42"
            },
            "status_code": 200,
            "response_body": r#"{"data":{"user":{"id":"42","op":"${graphql.operationName}"}}}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, gql_bytes) = http1_call(
        strict_addr,
        Method::POST,
        "/mock/gw-demo/v1/graphql",
        &[(CONTENT_TYPE.as_str(), "application/json")],
        Some(br#"{"operationName":"GetUser","query":"query GetUser($id: ID!) { user(id: $id) { id } }","variables":{"id":"42"}}"#),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let gql_json: Value = serde_json::from_slice(&gql_bytes).expect("gql json");
    assert_eq!(gql_json["data"]["user"]["id"], json!("42"));
    assert_eq!(gql_json["data"]["user"]["op"], json!("GetUser"));

    // 3b. GraphQL over GET (`query`, `operationName`, JSON-encoded `variables` in query string)
    let (st, gql_get_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "graphql",
            "method": "GET",
            "path": "/graphql-get",
            "match_type": "exact",
            "name": "GraphQL GET Endpoint"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create gql get api: {gql_get_api_res}");
    let gql_get_api_id = gql_get_api_res["api"]["id"].as_str().expect("gql get api id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{gql_get_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "get-user-query-param",
            "match_body": {
                "operationName": "GetUser",
                "jsonpath:$.variables.id": "88"
            },
            "status_code": 200,
            "response_body": r#"{"data":{"user":{"id":"${graphql.variables.id}","op":"${graphql.operationName}"}}}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, gql_get_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/graphql-get?operationName=GetUser&query=query%20GetUser(%24id%3AID!)%7Buser(id%3A%24id)%7Bid%7D%7D&variables=%7B%22id%22%3A%2288%22%7D",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "graphql GET should match stub");
    let gql_get_json: Value = serde_json::from_slice(&gql_get_bytes).expect("gql get json");
    assert_eq!(gql_get_json["data"]["user"]["id"], json!("88"));
    assert_eq!(gql_get_json["data"]["user"]["op"], json!("GetUser"));

    // ------------------------------------------------------------------------
    // 4. SSE Mock (real streaming multiple event/data chunks)
    // ------------------------------------------------------------------------
    let (st, sse_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "sse",
            "method": "GET",
            "path": "/events",
            "match_type": "exact",
            "name": "SSE Events"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sse_api_id = sse_api_res["api"]["id"].as_str().expect("sse api id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{sse_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "stream-ticks",
            "is_default": true,
            "status_code": 200,
            "sse_events": [
                { "event": "tick", "id": "1", "delay_ms": 0, "data": "hello ${query.topic}" },
                { "event": "done", "id": "2", "delay_ms": 10, "data": "finished" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, sse_hdrs, sse_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/events?topic=orders",
        &[("accept", "text/event-stream")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        sse_hdrs
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.contains("text/event-stream"))
    );
    let sse_text = String::from_utf8_lossy(&sse_bytes);
    assert!(sse_text.contains("event: tick\nid: 1\ndata: hello orders\n\n"));
    assert!(sse_text.contains("event: done\nid: 2\ndata: finished\n\n"));

    // Last-Event-ID resume (match frame 1 -> emit only frame 2)
    let (st, _, resume_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/events?topic=orders",
        &[("accept", "text/event-stream"), ("Last-Event-ID", "1")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let resume_text = String::from_utf8_lossy(&resume_bytes);
    assert!(!resume_text.contains("event: tick"));
    assert!(resume_text.contains("event: done\nid: 2\ndata: finished\n\n"));

    // Last-Event-ID matching final frame returns 200 empty stream
    let (st, tail_hdrs, tail_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/events?topic=orders",
        &[("accept", "text/event-stream"), ("last-event-id", "2")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        tail_hdrs
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.contains("text/event-stream"))
    );
    assert!(tail_bytes.is_empty(), "tail Last-Event-ID must return empty stream");

    // Unknown Last-Event-ID gracefully falls back to full stream
    let (st, _, fallback_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/events?topic=orders",
        &[("accept", "text/event-stream"), ("Last-Event-ID", "999")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let fallback_text = String::from_utf8_lossy(&fallback_bytes);
    assert!(fallback_text.contains("event: tick\nid: 1\ndata: hello orders\n\n"));
    assert!(fallback_text.contains("event: done\nid: 2\ndata: finished\n\n"));

    // POST SSE endpoint also supports Last-Event-ID resume
    let (st, sse_post_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "sse",
            "method": "POST",
            "path": "/events/post",
            "match_type": "exact",
            "name": "SSE Post Events"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sse_post_api_id = sse_post_api_res["api"]["id"]
        .as_str()
        .expect("sse post api id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{sse_post_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "post-stream",
            "is_default": true,
            "status_code": 200,
            "sse_events": [
                { "event": "chunk", "id": "p1", "delay_ms": 5000, "data": "first" },
                { "event": "done", "id": "p2", "delay_ms": 0, "data": "second" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let t_post = std::time::Instant::now();
    let (st, _, post_resume_bytes) = http1_call(
        strict_addr,
        Method::POST,
        "/mock/gw-demo/v1/events/post",
        &[
            ("accept", "text/event-stream"),
            ("content-type", "application/json"),
            ("Last-Event-ID", "p1"),
        ],
        Some(br#"{"prompt":"hi"}"#),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        t_post.elapsed() < std::time::Duration::from_secs(2),
        "skipped POST SSE frame delay must not be awaited"
    );
    let post_resume_text = String::from_utf8_lossy(&post_resume_bytes);
    assert!(!post_resume_text.contains("first"));
    assert!(post_resume_text.contains("event: done\nid: p2\ndata: second\n\n"));

    // ------------------------------------------------------------------------
    // 5. WebSocket Mock (`tokio_tungstenite` 101 handshake + on_connect + on_message)
    // ------------------------------------------------------------------------
    let (st, ws_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "websocket",
            "method": "GET",
            "path": "/ws/chat",
            "match_type": "exact",
            "name": "WS Chat"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_api_id = ws_api_res["api"]["id"].as_str().expect("ws api id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{ws_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "ws-chat-default",
            "is_default": true,
            "status_code": 101,
            "ws_rules": {
                "on_connect": [
                    { "frame_type": "text", "payload": "welcome ${query.user}" }
                ],
                "on_message": [
                    {
                        "match_operator": "contains",
                        "match_value": "ping",
                        "reply_delay_ms": 0,
                        "replies": [
                            { "frame_type": "text", "payload": "pong:${message.payload}" }
                        ]
                    }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let ws_url = format!("ws://{strict_addr}/mock/gw-demo/v1/ws/chat?user=alice");
    let (mut ws_stream, ws_resp) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("connect websocket");
    assert_eq!(ws_resp.status(), StatusCode::SWITCHING_PROTOCOLS);

    let first_frame = ws_stream
        .next()
        .await
        .expect("on_connect frame")
        .expect("ws ok");
    assert_eq!(first_frame.into_text().unwrap(), "welcome alice");

    ws_stream
        .send(Message::Text("ping-123".into()))
        .await
        .expect("send ping");
    let reply_frame = ws_stream
        .next()
        .await
        .expect("on_message reply")
        .expect("ws ok");
    assert_eq!(reply_frame.into_text().unwrap(), "pong:ping-123");
    let _ = ws_stream.close(None).await;

    let (st, ws_bin_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "websocket",
            "method": "GET",
            "path": "/ws/bin-interval",
            "match_type": "exact",
            "name": "WS Binary Interval"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_bin_api_id = ws_bin_api_res["api"]["id"].as_str().expect("ws bin api id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{ws_bin_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "ws-bin-interval-default",
            "is_default": true,
            "status_code": 101,
            "ws_rules": {
                "on_connect": [],
                "on_message": [],
                "interval_push": {
                    "enabled": true,
                    "interval_ms": 40,
                    "frame_type": "binary",
                    "payload": "base64:AQID"
                }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let ws_bin_url = format!("ws://{strict_addr}/mock/gw-demo/v1/ws/bin-interval");
    let (mut ws_bin_stream, ws_bin_resp) = tokio_tungstenite::connect_async(&ws_bin_url)
        .await
        .expect("connect binary interval websocket");
    assert_eq!(ws_bin_resp.status(), StatusCode::SWITCHING_PROTOCOLS);

    let hb_frame = tokio::time::timeout(
        std::time::Duration::from_millis(800),
        ws_bin_stream.next(),
    )
    .await
    .expect("receive binary interval push within 800ms")
    .expect("binary interval frame")
    .expect("ws ok");
    match hb_frame {
        Message::Binary(bytes) => assert_eq!(bytes.as_ref(), &[1, 2, 3]),
        other => panic!("expected binary interval_push frame, got {other:?}"),
    }
    let _ = ws_bin_stream.close(None).await;

    // ------------------------------------------------------------------------
    // 6. gRPC HTTP/2 Mock (`.proto` upload + unary + server streaming + metadata + Authority)
    // ------------------------------------------------------------------------
    let (st, asset_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/assets"),
        Some(&jwt),
        Some(json!({
            "asset_key": "greeter-proto",
            "kind": "proto",
            "name": "Greeter Proto",
            "relative_path": "demo/greeter.proto",
            "filename": "greeter.proto",
            "content_text": DEMO_PROTO
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "upload proto asset: {asset_res}");

    let (st, grpc_unary_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "grpc",
            "method": "POST",
            "path": "/demo.Greeter/SayHello",
            "match_type": "exact",
            "name": "Greeter SayHello",
            "grpc_spec": {
                "proto_asset_key": "greeter-proto",
                "service": "demo.Greeter",
                "method_name": "SayHello",
                "call_type": "unary"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create grpc unary api: {grpc_unary_res}");
    let grpc_unary_id = grpc_unary_res["api"]["id"].as_str().expect("grpc unary id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{grpc_unary_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "hello-reply",
            "is_default": true,
            "status_code": 200,
            "response_body": r#"{"message":"Hello ${request.body.name} via ${request.metadata['x-caller']}"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, grpc_stream_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "grpc",
            "method": "POST",
            "path": "/demo.Greeter/StreamHello",
            "match_type": "exact",
            "name": "Greeter StreamHello",
            "grpc_spec": {
                "proto_asset_key": "greeter-proto",
                "service": "demo.Greeter",
                "method_name": "StreamHello",
                "call_type": "server_streaming"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let grpc_stream_id = grpc_stream_res["api"]["id"].as_str().expect("grpc stream id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{grpc_stream_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "stream-replies",
            "is_default": true,
            "status_code": 200,
            "response_body": r#"[{"message":"Part1 ${request.body.name}"},{"message":"Part2 ${request.body.name}"}]"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let proto_map = BTreeMap::from([("demo/greeter.proto".to_string(), DEMO_PROTO.to_string())]);
    let registry = DynamicProtoRegistry::from_proto_sources(&["demo/greeter.proto"], &proto_map)
        .expect("compile test proto");
    let say_desc = registry
        .resolve_method("/demo.Greeter/SayHello", None)
        .expect("SayHello desc");
    let req_pb = registry
        .encode_json_to_protobuf(&say_desc.input(), &json!({ "name": "Alice" }))
        .expect("encode proto req");
    let req_frame = Bytes::from(encode_grpc_frame(&req_pb));

    // gRPC unary via x-simmock-project header
    let (st, hdrs, data, trailers) = http2_grpc_call(
        strict_addr,
        &strict_addr.to_string(),
        "/demo.Greeter/SayHello",
        &[("x-simmock-project", project_code), ("x-caller", "ci-test")],
        req_frame.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        hdrs.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/grpc")
    );
    assert_eq!(
        trailers.get("grpc-status").and_then(|v| v.to_str().ok()),
        Some("0"),
        "unexpected unary grpc trailers: {trailers:?}"
    );
    let resp_frames = decode_grpc_frames(&data).expect("decode grpc unary resp");
    assert_eq!(resp_frames.len(), 1);
    let decoded_unary = registry
        .decode_protobuf_to_json(&say_desc.output(), &resp_frames[0])
        .expect("decode unary protobuf");
    assert_eq!(decoded_unary["message"], json!("Hello Alice via ci-test"));

    // gRPC server streaming via `<project_code>.grpc.<domain>` Authority
    let (st, _, stream_data, stream_trailers) = http2_grpc_call(
        strict_addr,
        &format!("{project_code}.grpc.simmock.local"),
        "/demo.Greeter/StreamHello",
        &[],
        req_frame.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        stream_trailers.get("grpc-status").and_then(|v| v.to_str().ok()),
        Some("0"),
        "unexpected stream grpc trailers: {stream_trailers:?}"
    );
    let stream_frames = decode_grpc_frames(&stream_data).expect("decode grpc stream resp");
    assert_eq!(stream_frames.len(), 2);
    let part1 = registry
        .decode_protobuf_to_json(&say_desc.output(), &stream_frames[0])
        .expect("part1");
    let part2 = registry
        .decode_protobuf_to_json(&say_desc.output(), &stream_frames[1])
        .expect("part2");
    assert_eq!(part1["message"], json!("Part1 Alice"));
    assert_eq!(part2["message"], json!("Part2 Alice"));

    // Missing / unknown project returns canonical gRPC NOT_FOUND (status 5)
    let (st, _, _, missing_trailers) = http2_grpc_call(
        strict_addr,
        &strict_addr.to_string(),
        "/demo.Greeter/SayHello",
        &[],
        req_frame.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        missing_trailers.get("grpc-status").and_then(|v| v.to_str().ok()),
        Some("5")
    );

    let (st, _, _, unknown_trailers) = http2_grpc_call(
        strict_addr,
        &strict_addr.to_string(),
        "/demo.Greeter/SayHello",
        &[("x-simmock-project", "no-such-proj")],
        req_frame.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        unknown_trailers.get("grpc-status").and_then(|v| v.to_str().ok()),
        Some("5")
    );

    // ------------------------------------------------------------------------
    // 7. SSRF Safety under strict `AppState::new` (template http_get & upstream_proxy -> 127.0.0.1)
    // ------------------------------------------------------------------------
    let (st, ssrf_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/ssrf-tpl",
            "match_type": "exact",
            "name": "SSRF Template"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ssrf_api_id = ssrf_api_res["api"]["id"].as_str().expect("ssrf api id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{ssrf_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "ssrf-tpl",
            "is_default": true,
            "status_code": 200,
            "response_body": r#"{"fetched":"${http_get('http://127.0.0.1:80/secret')}"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, ssrf_tpl_hdrs, ssrf_tpl_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/ssrf-tpl",
        &[],
        None,
    )
    .await;
    assert!(st.is_server_error() || st == StatusCode::FORBIDDEN, "template SSRF must be blocked, got {st}");
    let ssrf_tpl_json: Value = serde_json::from_slice(&ssrf_tpl_bytes).expect("ssrf json");
    let ssrf_err_obj = ssrf_tpl_json["error"].as_object().expect("error object");
    assert_eq!(ssrf_err_obj.len(), 2, "error envelope must only contain code and message: {ssrf_tpl_json}");
    assert_eq!(ssrf_err_obj["code"], json!(st.as_u16()));
    assert!(ssrf_err_obj["message"].as_str().is_some_and(|m| !m.trim().is_empty()));
    assert!(
        ssrf_tpl_hdrs.get("x-simmock-error-code").and_then(|v| v.to_str().ok()).is_some_and(|s| !s.is_empty()),
        "expected x-simmock-error-code header"
    );

    // Configure upstream_proxy targeting 127.0.0.1 under strict policy -> 502 + server.proxy_blocked
    let (st, _) = api_call(
        &strict_state,
        Method::PATCH,
        &format!("/api/projects/{project_code}"),
        Some(&jwt),
        Some(json!({
            "upstream_proxy": {
                "enabled": true,
                "base_url": "http://127.0.0.1:18999",
                "record_misses": true
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, proxy_blk_hdrs, proxy_blk_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/unmatched-ssrf",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_GATEWAY);
    let proxy_blk_json: Value = serde_json::from_slice(&proxy_blk_bytes).expect("proxy blocked json");
    let proxy_err = proxy_blk_json["error"].as_object().expect("error object");
    assert_eq!(proxy_err.len(), 2);
    assert_eq!(proxy_err["code"], json!(502));
    assert!(proxy_err["message"].as_str().is_some_and(|m| !m.trim().is_empty()));
    assert_eq!(
        proxy_blk_hdrs.get("x-simmock-error-code").and_then(|v| v.to_str().ok()),
        Some("server.proxy_blocked")
    );

    // upstream_proxy.base_url with userinfo/query/fragment must be rejected
    for bad_url in [
        "http://user:pass@example.com",
        "http://example.com?foo=bar",
        "http://example.com#frag",
    ] {
        let (st, _) = api_call(
            &strict_state,
            Method::PATCH,
            &format!("/api/projects/{project_code}"),
            Some(&jwt),
            Some(json!({
                "upstream_proxy": {
                    "enabled": true,
                    "base_url": bad_url
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "base_url {bad_url} must be rejected");
    }

    // ------------------------------------------------------------------------
    // 8. Upstream Proxy Passthrough + record_misses = true + CORS stripping (with loopback CIDR allowlist)
    // ------------------------------------------------------------------------
    let upstream_hits = Arc::new(AtomicUsize::new(0));
    let upstream_hits_clone = Arc::clone(&upstream_hits);
    let upstream_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock upstream");
    let upstream_addr = upstream_listener.local_addr().expect("upstream addr");
    let upstream_task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = upstream_listener.accept().await {
            let hits = Arc::clone(&upstream_hits_clone);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let raw_req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let had_sensitive_hdrs = raw_req.contains("\nauthorization:")
                    || raw_req.contains("\ncookie:")
                    || raw_req.contains("\nx-mock-token:")
                    || raw_req.contains("\nproxy-authorization:");
                let count = hits.fetch_add(1, Ordering::SeqCst) + 1;
                let payload = json!({
                    "upstream": "real-backend",
                    "hit_count": count,
                    "token": "secret-upstream-token",
                    "had_sensitive_hdrs": had_sensitive_hdrs
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let loopback_state = build_loopback_allowed_state(&db);
    let (lb_addr, lb_handle) = start_live_server(loopback_state.clone()).await;

    let (st, _) = api_call(
        &loopback_state,
        Method::PATCH,
        &format!("/api/projects/{project_code}"),
        Some(&jwt),
        Some(json!({
            "record_misses": true,
            "upstream_proxy": {
                "enabled": true,
                "base_url": format!("http://{upstream_addr}"),
                "record_misses": true
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // First call with mismatched Origin: miss -> forwarded upstream -> upstream's `Access-Control-Allow-Origin: *` MUST be stripped!
    let (st, first_proxy_hdrs, first_proxy_bytes) = http1_call(
        lb_addr,
        Method::GET,
        "/mock/gw-demo/v1/upstream-items",
        &[(ORIGIN.as_str(), "https://evil.example.com")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        first_proxy_hdrs
            .get("x-mock-fallback")
            .and_then(|v| v.to_str().ok()),
        Some("upstream")
    );
    assert!(
        !first_proxy_hdrs.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN),
        "upstream Access-Control-Allow-Origin: * must be stripped when Origin is not allowlisted"
    );
    let first_proxy_json: Value = serde_json::from_slice(&first_proxy_bytes).expect("first proxy json");
    assert_eq!(first_proxy_json["upstream"], json!("real-backend"));
    assert_eq!(upstream_hits.load(Ordering::SeqCst), 1);

    // Second identical call: hits recorded local stub directly (upstream_hits stays 1!) and recorded `"token"` is `[REDACTED]`!
    let (st, second_proxy_hdrs, second_proxy_bytes) = http1_call(
        lb_addr,
        Method::GET,
        "/mock/gw-demo/v1/upstream-items",
        &[(ORIGIN.as_str(), "https://app.example.com")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        second_proxy_hdrs
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://app.example.com")
    );
    let second_proxy_json: Value = serde_json::from_slice(&second_proxy_bytes).expect("second proxy json");
    assert_eq!(second_proxy_json["upstream"], json!("real-backend"));
    assert_eq!(second_proxy_json["token"], json!("[REDACTED]"));
    assert_eq!(
        upstream_hits.load(Ordering::SeqCst),
        1,
        "second request must hit the recorded stub instead of forwarding upstream"
    );

    // Verify recorded example & version in DB (`is_recorded = true`, `source = 'recorded'`, secrets scrubbed)
    let recorded_body_db: String = sqlx::query_scalar(
        r#"
        SELECT e.response_body
        FROM simmock_api_examples e
        INNER JOIN simmock_apis a ON a.id = e.api_id
        INNER JOIN simmock_example_versions v ON v.example_id = e.id
        WHERE a.project_id = $1::uuid
          AND a.path = '/upstream-items'
          AND e.is_recorded = TRUE
          AND v.source = 'recorded'
        LIMIT 1
        "#,
    )
    .bind(&project_id)
    .fetch_one(&db.pool)
    .await
    .expect("query recorded example");
    let recorded_db_json: Value = serde_json::from_str(&recorded_body_db).expect("recorded db json");
    assert_eq!(recorded_db_json["token"], json!("[REDACTED]"));

    // ------------------------------------------------------------------------
    // 8b. P0 & P3 Regression: Gateway `bank_op` is_write/preset 403, Unauthorized Member preset bind 403, Static Asset delivery
    // ------------------------------------------------------------------------
    // Static asset delivery via `asset_refs`
    let (st, bin_asset_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/assets"),
        Some(&jwt),
        Some(json!({
            "asset_key": "invoice-txt",
            "kind": "mock_attachment",
            "name": "Invoice TXT",
            "relative_path": "files/invoice.txt",
            "filename": "invoice.txt",
            "mime_type": "text/plain; charset=utf-8",
            "content_text": "invoice-content-2026"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create mock attachment: {bin_asset_res}");

    let (st, asset_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/download-invoice",
            "match_type": "exact",
            "name": "Download Invoice"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let asset_api_id = asset_api_res["api"]["id"].as_str().expect("asset api id");
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{asset_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "invoice-attachment",
            "is_default": true,
            "status_code": 200,
            "asset_delivery": "attachment",
            "asset_refs": ["invoice-txt"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, asset_hdrs, asset_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/download-invoice",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        asset_hdrs.get(CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()),
        Some("attachment; filename=\"invoice.txt\"")
    );
    assert_eq!(
        asset_hdrs.get("x-content-type-options").and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(asset_bytes.as_ref(), b"invoice-content-2026");

    // Local sqlite datasource + write bank_op -> 403 on public gateway
    let (st, local_ds_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/datasources"),
        Some(&jwt),
        Some(json!({
            "key": "local_mem_db",
            "name": "Local Mem SQLite",
            "db_type": "sqlite",
            "database_name": ":memory:"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create local sqlite ds: {local_ds_res}");
    let local_ds_id = local_ds_res["datasource"]["id"].as_str().expect("local ds id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/bank-operations"),
        Some(&jwt),
        Some(json!({
            "key": "write_sqlite_op",
            "name": "Write SQLite Op",
            "op_type": "db_query",
            "datasource_id": local_ds_id,
            "sql_text": "CREATE TABLE t (id INT)",
            "is_write": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, write_op_api) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "POST",
            "path": "/gw-write-bank",
            "match_type": "exact",
            "name": "GW Write Bank",
            "pre_steps": [
                { "id": "w1", "kind": "bank_op", "operation_key": "write_sqlite_op" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let write_op_api_id = write_op_api["api"]["id"].as_str().expect("write op api id");
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{write_op_api_id}/examples"),
        Some(&jwt),
        Some(json!({ "name": "ok", "is_default": true, "status_code": 200, "response_body": "{}" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, write_op_hdrs, write_op_bytes) = http1_call(
        strict_addr,
        Method::POST,
        "/mock/gw-demo/v1/gw-write-bank",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let write_op_json: Value = serde_json::from_slice(&write_op_bytes).expect("write op err json");
    assert_eq!(write_op_json["error"]["code"], json!(403));
    assert!(write_op_json["error"]["message"].as_str().is_some_and(|m| !m.trim().is_empty()));
    assert_eq!(
        write_op_hdrs.get("x-simmock-error-code").and_then(|v| v.to_str().ok()),
        Some("server.gateway_write_bank_op_forbidden")
    );

    // Preset datasource + non-write bank_op -> 403 on public gateway, and unauthorized member cannot bind operation to preset
    let (st, preset_res) = api_call(
        &strict_state,
        Method::POST,
        "/api/datasource-presets",
        Some(&jwt),
        Some(json!({
            "name": "gw-sqlite-preset",
            "db_type": "sqlite",
            "database_name": ":memory:"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create preset: {preset_res}");
    let preset_id = preset_res["preset"]["id"].as_str().expect("preset id");

    let (st, grant_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/datasource-presets/{preset_id}/grants"),
        Some(&jwt),
        Some(json!({ "project_id": project_id, "is_enabled": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "grant preset: {grant_res}");
    let placeholder_ds_id = grant_res["datasource_id"]
        .as_str()
        .expect("placeholder ds id");

    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/bank-operations"),
        Some(&jwt),
        Some(json!({
            "key": "read_preset_op",
            "name": "Read Preset Op",
            "op_type": "db_query",
            "datasource_id": placeholder_ds_id,
            "sql_text": "SELECT 1",
            "is_write": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, preset_op_api) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/gw-preset-bank",
            "match_type": "exact",
            "name": "GW Preset Bank",
            "pre_steps": [
                { "id": "p1", "kind": "bank_op", "operation_key": "read_preset_op" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let preset_op_api_id = preset_op_api["api"]["id"].as_str().expect("preset op api id");
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{preset_op_api_id}/examples"),
        Some(&jwt),
        Some(json!({ "name": "ok", "is_default": true, "status_code": 200, "response_body": "{}" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, preset_op_hdrs, preset_op_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/gw-preset-bank",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let preset_op_json: Value = serde_json::from_slice(&preset_op_bytes).expect("preset op err json");
    assert_eq!(preset_op_json["error"]["code"], json!(403));
    assert!(preset_op_json["error"]["message"].as_str().is_some_and(|m| !m.trim().is_empty()));
    assert_eq!(
        preset_op_hdrs.get("x-simmock-error-code").and_then(|v| v.to_str().ok()),
        Some("server.gateway_preset_bank_op_forbidden")
    );

    // Create a Member (without user_grant) and a Viewer user for RBAC regression checks
    let (st, member_user_res) = api_call(
        &strict_state,
        Method::POST,
        "/api/users",
        Some(&jwt),
        Some(json!({ "username": "member_gw", "password": "MemberPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let member_uid = member_user_res["user"]["id"].as_str().expect("member uid");
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/members"),
        Some(&jwt),
        Some(json!({ "user_id": member_uid, "role": "member" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, member_login) = api_call(
        &strict_state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "member_gw", "password": "MemberPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let member_jwt = member_login["access_token"].as_str().expect("member jwt");

    // Unauthorized Member attempting to bind a bank_operation to a preset datasource -> 403
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/bank-operations"),
        Some(member_jwt),
        Some(json!({
            "key": "unauth_member_preset_op",
            "name": "Unauthorized Member Op",
            "op_type": "db_query",
            "datasource_id": placeholder_ds_id,
            "sql_text": "SELECT 1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, viewer_user_res) = api_call(
        &strict_state,
        Method::POST,
        "/api/users",
        Some(&jwt),
        Some(json!({ "username": "viewer_gw", "password": "ViewerPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let viewer_uid = viewer_user_res["user"]["id"].as_str().expect("viewer uid");
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/members"),
        Some(&jwt),
        Some(json!({ "user_id": viewer_uid, "role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, viewer_login) = api_call(
        &strict_state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "viewer_gw", "password": "ViewerPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let viewer_jwt = viewer_login["access_token"].as_str().expect("viewer jwt").to_string();

    // ------------------------------------------------------------------------
    // 9. Verify Monthly Partition & Scrubbed `simmock_request_logs`
    // ------------------------------------------------------------------------
    let today = Utc::now().date_naive();
    let expected_part = format!("simmock_request_logs_p{:04}{:02}", today.year(), today.month());
    let part_exists: Option<String> =
        sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(&expected_part)
            .fetch_one(&db.pool)
            .await
            .expect("check partition");
    assert!(
        part_exists.is_some(),
        "monthly partition {expected_part} should exist"
    );

    let (st, logs_list) = api_call(
        &strict_state,
        Method::GET,
        &format!("/api/projects/{project_code}/logs?page=1&page_size=50"),
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let log_items = logs_list["items"].as_array().expect("log items");
    assert!(log_items.len() >= 6, "expected logs across protocols, got {}", log_items.len());

    // Fetch order log detail and verify Authorization, x-api-key, and secret bank value are scrubbed!
    let order_log_id = log_items
        .iter()
        .find(|item| item["request_path"] == "/v1/orders/ord-88")
        .and_then(|item| item["id"].as_str())
        .expect("order log id");
    let (st, order_log_detail) = api_call(
        &strict_state,
        Method::GET,
        &format!("/api/projects/{project_code}/logs/{order_log_id}"),
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let log_obj = &order_log_detail["log"];
    assert_eq!(log_obj["request_headers"]["authorization"], json!("[REDACTED]"));
    assert_eq!(log_obj["request_headers"]["x-api-key"], json!("[REDACTED]"));
    let logged_req_body = log_obj["request_body"].as_str().unwrap_or_default();
    assert!(!logged_req_body.contains("super-secret-bank-val-999"));
    assert!(logged_req_body.contains("[REDACTED]"));

    // Verify disabled project returns 404 on `/mock` and `grpc-status: 5` on gRPC
    let (st, _) = api_call(
        &strict_state,
        Method::PATCH,
        &format!("/api/projects/{project_code}"),
        Some(&jwt),
        Some(json!({ "is_disabled": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/orders/ord-88",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, _, disabled_trailers) = http2_grpc_call(
        strict_addr,
        &strict_addr.to_string(),
        "/demo.Greeter/SayHello",
        &[("x-simmock-project", project_code)],
        req_frame.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        disabled_trailers.get("grpc-status").and_then(|v| v.to_str().ok()),
        Some("5")
    );

    // ------------------------------------------------------------------------
    // 10. Decommissioned Scenarios, LoadPlans & LoadReports endpoints return 404
    // ------------------------------------------------------------------------
    // Re-enable project for remaining gateway regression tests
    let (st, _) = api_call(
        &strict_state,
        Method::PATCH,
        &format!("/api/projects/{project_code}"),
        Some(&jwt),
        Some(json!({ "is_disabled": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    for (method, path) in [
        (Method::GET, format!("/api/projects/{project_code}/scenarios")),
        (Method::POST, format!("/api/projects/{project_code}/scenarios")),
        (Method::GET, format!("/api/projects/{project_code}/load-plans")),
        (Method::POST, format!("/api/projects/{project_code}/load-plans")),
        (Method::GET, format!("/api/projects/{project_code}/load-reports")),
        (Method::POST, format!("/api/projects/{project_code}/load-reports")),
        (Method::GET, format!("/api/projects/{project_code}/load-reports/trends")),
    ] {
        let (st, _) = api_call(&strict_state, method.clone(), &path, Some(&jwt), None).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "expected 404 for {path}");
        let (st_v, _) = api_call(&strict_state, method, &path, Some(&viewer_jwt), None).await;
        assert_eq!(st_v, StatusCode::NOT_FOUND, "expected 404 for viewer on {path}");
    }

    // T2 Regression: gRPC trailer/body secret scrubbing & long path log/recording truncation
    let (st, grpc_scrub_ex) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{grpc_unary_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "grpc-scrub-check",
            "match_headers": { "x-scrub-test": "1" },
            "status_code": 200,
            "response_headers": {
                "grpc-status": "0",
                "grpc-message": "ok smp_trailer_leak_987654321"
            },
            "response_body": r#"{"message":"resp smp_body_leak_123456789"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create grpc scrub example: {grpc_scrub_ex}");

    let (st, _, scrub_data, scrub_trailers) = http2_grpc_call(
        strict_addr,
        &strict_addr.to_string(),
        "/demo.Greeter/SayHello",
        &[("x-simmock-project", project_code), ("x-scrub-test", "1")],
        req_frame.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let grpc_msg_trailer = scrub_trailers
        .get("grpc-message")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        !grpc_msg_trailer.contains("smp_trailer_leak_987654321"),
        "grpc-message trailer must scrub smp_ tokens: {grpc_msg_trailer}"
    );
    let scrub_frames = decode_grpc_frames(&scrub_data).expect("decode scrubbed grpc resp");
    let scrub_decoded = registry
        .decode_protobuf_to_json(&say_desc.output(), &scrub_frames[0])
        .expect("decode scrubbed protobuf");
    let scrub_msg = scrub_decoded["message"].as_str().unwrap_or("");
    assert!(
        !scrub_msg.contains("smp_body_leak_123456789") && scrub_msg.contains("[REDACTED]"),
        "gRPC response body must unconditionally scrub smp_ tokens: {scrub_msg}"
    );

    // Long >512-char path containing an `smp_` token must scrub and truncate without failing log INSERT
    let long_seg = "a".repeat(520);
    let long_path = format!("/mock/gw-demo/v1/smp_path_secret_998877/{long_seg}");
    let (st, _, _) = http1_call(strict_addr, Method::GET, &long_path, &[], None).await;
    // Project has `upstream_proxy` enabled pointing at localhost, so `strict_addr` blocks proxy with 502
    assert_eq!(st, StatusCode::BAD_GATEWAY);
    let logged_long_path: String = sqlx::query_scalar(
        "SELECT request_path FROM simmock_request_logs WHERE project_id = $1::uuid ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&project_id)
    .fetch_one(&db.pool)
    .await
    .expect("long path log must be persisted");
    assert!(logged_long_path.chars().count() <= 512);
    assert!(
        !logged_long_path.contains("smp_path_secret_998877"),
        "logged request_path must scrub smp_ secrets: {logged_long_path}"
    );

    // Long >120-char missed path under record_misses=true must safely truncate `api_name` to <=120 chars
    let long_rec_path = format!("/v1/rec-long-{}", "x".repeat(130));
    let (st, _, _) = http1_call(
        lb_addr,
        Method::GET,
        &format!("/mock/gw-demo{long_rec_path}"),
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rec_api_name: String = sqlx::query_scalar(
        "SELECT name FROM simmock_apis WHERE project_id = $1::uuid AND path = $2",
    )
    .bind(&project_id)
    .bind(format!("/rec-long-{}", "x".repeat(130)))
    .fetch_one(&db.pool)
    .await
    .expect("long missed route should be recorded with truncated api_name");
    assert!(rec_api_name.chars().count() <= 120);

    // Batch 7 regressions: P1-14 hop >= 5 block (502), P1-24 sensitive header strip, P2-31 framing header strip
    let (st, hop_err_hdrs, hop_err_bytes) = http1_call(
        lb_addr,
        Method::GET,
        "/mock/gw-demo/v1/hop-limit-check",
        &[("x-simmock-hop", "5")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_GATEWAY);
    let hop_err_json: Value = serde_json::from_slice(&hop_err_bytes).expect("hop err json");
    let hop_err_obj = hop_err_json["error"].as_object().expect("error object");
    assert_eq!(hop_err_obj.len(), 2);
    assert_eq!(hop_err_obj["code"], json!(502));
    assert!(hop_err_obj["message"].as_str().is_some_and(|m| !m.trim().is_empty()));
    assert_eq!(
        hop_err_hdrs.get("x-simmock-error-code").and_then(|v| v.to_str().ok()),
        Some("server.proxy_hop_limit_exceeded")
    );

    // Timezone-driven single-language error responses (including unknown project 404).
    for (hdr_name, hdr_val, expect_zh) in [
        ("x-timezone", "Asia/Shanghai", true),
        ("x-timezone", "+08:00", true),
        ("x-timezone", "America/New_York", false),
        ("time-zone", "Asia/Singapore", false),
    ] {
        let (st, tz_hdrs, tz_bytes) = http1_call(
            lb_addr,
            Method::GET,
            "/mock/nonexistent-project-tz/check",
            &[(hdr_name, hdr_val)],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let tz_json: Value = serde_json::from_slice(&tz_bytes).expect("tz err json");
        let tz_obj = tz_json["error"].as_object().expect("error object");
        assert_eq!(tz_obj.len(), 2);
        assert_eq!(tz_obj["code"], json!(404));
        let msg = tz_obj["message"].as_str().expect("error.message string");
        let has_cjk = msg.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
        assert_eq!(has_cjk, expect_zh, "{hdr_name}={hdr_val} msg={msg}");
        assert_eq!(
            tz_hdrs.get("x-simmock-error-code").and_then(|v| v.to_str().ok()),
            Some("server.not_found")
        );
    }

    let (st, strip_hdrs, strip_bytes) = http1_call(
        lb_addr,
        Method::GET,
        "/mock/gw-demo/v1/strip-sensitive-headers",
        &[
            ("authorization", "Bearer leak-me-not"),
            ("cookie", "sid=secret-cookie"),
            ("x-mock-token", "secret-mock-tok"),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        strip_hdrs.get("x-mock-fallback").and_then(|v| v.to_str().ok()),
        Some("upstream")
    );
    let strip_json: Value = serde_json::from_slice(&strip_bytes).expect("strip upstream json");
    assert_eq!(strip_json["had_sensitive_hdrs"], json!(false));

    // P2-31: Framing & hop-by-hop headers configured on stub response must be stripped cleanly
    let (st, framing_api_res) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis"),
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/framing-safe",
            "match_type": "exact",
            "name": "Framing Header Safe"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let framing_api_id = framing_api_res["api"]["id"].as_str().unwrap();
    let (st, _) = api_call(
        &strict_state,
        Method::POST,
        &format!("/api/projects/{project_code}/apis/{framing_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "framing-default",
            "is_default": true,
            "status_code": 200,
            "response_headers": {
                "transfer-encoding": "chunked",
                "content-length": "99999",
                "connection": "close",
                "x-safe-custom": "kept"
            },
            "response_body": r#"{"ok":true}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, framing_hdrs, framing_bytes) = http1_call(
        strict_addr,
        Method::GET,
        "/mock/gw-demo/v1/framing-safe",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        framing_hdrs.get("x-safe-custom").and_then(|v| v.to_str().ok()),
        Some("kept")
    );
    assert!(!framing_hdrs.contains_key("transfer-encoding"));
    assert_eq!(
        framing_hdrs.get("content-length").and_then(|v| v.to_str().ok()),
        Some("11")
    );
    assert_eq!(framing_bytes.as_ref(), br#"{"ok":true}"#);

    strict_handle.abort();
    lb_handle.abort();
    upstream_task.abort();
    db.cleanup().await;
}

#[tokio::test]
async fn w13_gateway_steps_legacy_op_id_post_steps_and_http_config_sync() {
    let db = TempPgDb::create().await;
    let state = build_loopback_allowed_state(&db);
    let (addr, handle) = start_live_server(state.clone()).await;

    let hit_count = Arc::new(AtomicUsize::new(0));
    let hit_count_srv = Arc::clone(&hit_count);
    let cb_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind callback");
    let cb_addr = cb_listener.local_addr().expect("callback addr");
    let cb_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = cb_listener.accept().await else {
                break;
            };
            let cnt = hit_count_srv.fetch_add(1, Ordering::SeqCst) + 1;
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = format!(r#"{{"cb_count":{cnt}}}"#);
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // Bootstrap admin and project
    let (st, setup) = api_call(
        &state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({ "username": "w13admin", "password": "AdminPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {setup}");
    let jwt = setup["access_token"].as_str().unwrap().to_string();

    let (st, proj) = api_call(
        &state,
        Method::POST,
        "/api/projects",
        Some(&jwt),
        Some(json!({ "code": "w13-gw", "name": "W13 Gateway" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create project: {proj}");

    // Create custom variable set `hooks`
    let (st, set_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/w13-gw/bank/sets",
        Some(&jwt),
        Some(json!({ "slug": "hooks", "name": "Hooks Set" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create set: {set_res}");

    // 1. Create http_call op with extended fields (query, body_format, form_data, urlencoded) and verify sync round-trip
    let (st, op_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/w13-gw/bank-operations",
        Some(&jwt),
        Some(json!({
            "set_slug": "hooks",
            "key": "cb_ping",
            "name": "Callback Ping",
            "op_type": "http_call",
            "http_config": {
                "method": "GET",
                "url": format!("http://127.0.0.1:{}/hook", cb_addr.port()),
                "query": { "from": "gateway" },
                "headers": { "x-cb": "yes" },
                "body_format": "urlencoded",
                "urlencoded": { "a": "1", "b": "2" },
                "form_data": [{ "key": "f1", "value": "v1", "is_file": false }]
            },
            "capture_rules": [{ "var": "cb_count_regex", "regex": "\"cb_count\":([0-9]+)" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create http_call op: {op_res}");
    let op_id = op_res["operation"]["id"].as_str().unwrap().to_string();

    // Verify sync export keeps extended http_config fields and regex-only capture_rule
    let (st, synced) = api_call(
        &state,
        Method::GET,
        "/api/projects/w13-gw/sync/pull",
        Some(&jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "sync pull: {synced}");
    let auth_set_sync = synced["project"]["bank"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slug"] == "hooks")
        .expect("hooks set in sync");
    let op_sync = auth_set_sync["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["key"] == "cb_ping")
        .expect("cb_ping op in sync");
    assert_eq!(op_sync["http_config"]["query"]["from"], "gateway");
    assert_eq!(op_sync["http_config"]["body_format"], "urlencoded");
    assert_eq!(op_sync["http_config"]["urlencoded"]["a"], "1");
    assert_eq!(op_sync["http_config"]["form_data"][0]["key"], "f1");
    assert_eq!(op_sync["capture_rules"][0]["var"], "cb_count_regex");
    assert_eq!(op_sync["capture_rules"][0]["regex"], "\"cb_count\":([0-9]+)");

    // 2. Legacy `{ op_id: "<uuid>", timeout_ms }` normalizes into ScenarioStepSpec; invalid op_id -> 400
    let (st, legacy_api) = api_call(
        &state,
        Method::POST,
        "/api/projects/w13-gw/apis",
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/legacy",
            "name": "Legacy Step API",
            "pre_steps": [{ "op_id": op_id, "timeout_ms": 2000 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "legacy op_id API: {legacy_api}");
    let norm_step = &legacy_api["api"]["pre_steps"][0];
    assert_eq!(norm_step["kind"], "bank_op");
    assert_eq!(norm_step["operation_key"], "cb_ping");
    assert_eq!(norm_step["operation_set_slug"], "hooks");

    for bad_step in [
        json!([{ "op_id": "not-a-uuid", "timeout_ms": 1000 }]),
        json!([{ "op_id": Uuid::new_v4().to_string(), "timeout_ms": 1000 }]),
        json!([{ "kind": "unknown_kind", "id": "bad" }]),
    ] {
        let (st, bad_res) = api_call(
            &state,
            Method::POST,
            "/api/projects/w13-gw/apis",
            Some(&jwt),
            Some(json!({
                "protocol": "http",
                "method": "GET",
                "path": format!("/bad-{}", Uuid::new_v4().simple()),
                "name": "Bad Step API",
                "pre_steps": bad_step
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "bad step must return 400: {bad_res}");
        assert_eq!(bad_res["error"]["code"], "server.invalid_step_spec");
    }

    // 3. SetVar `target_set_slug` + `post_steps` execution & per-request isolation
    let (st, iso_api) = api_call(
        &state,
        Method::POST,
        "/api/projects/w13-gw/apis",
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/isolated",
            "name": "Isolated Steps API",
            "pre_steps": [
                {
                    "id": "set-tag",
                    "kind": "set_var",
                    "var_name": "req_tag",
                    "target_set_slug": "hooks",
                    "value": "${req.headers['x-tag'] | default('')}"
                }
            ],
            "post_steps": [
                {
                    "id": "pollute-tag",
                    "kind": "set_var",
                    "var_name": "req_tag",
                    "target_set_slug": "hooks",
                    "value": "polluted"
                },
                {
                    "id": "fire-cb",
                    "kind": "bank_op",
                    "operation_key": "cb_ping",
                    "operation_set_slug": "hooks"
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "iso API: {iso_api}");
    let iso_api_id = iso_api["api"]["id"].as_str().unwrap();

    let (st, _) = api_call(
        &state,
        Method::POST,
        &format!("/api/projects/w13-gw/apis/{iso_api_id}/examples"),
        Some(&jwt),
        Some(json!({
            "name": "default",
            "is_default": true,
            "status_code": 200,
            "response_body": r#"{"tag":"${vars.hooks.req_tag}"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, body1) = http1_call(
        addr,
        Method::GET,
        "/mock/w13-gw/isolated",
        &[("x-tag", "alpha")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let j1: Value = serde_json::from_slice(&body1).expect("json 1");
    assert_eq!(j1["tag"], "alpha");
    assert_eq!(hit_count.load(Ordering::SeqCst), 1);

    let (st, _, body2) = http1_call(addr, Method::GET, "/mock/w13-gw/isolated", &[], None).await;
    assert_eq!(st, StatusCode::OK, "body2: {}", String::from_utf8_lossy(&body2));
    let j2: Value = serde_json::from_slice(&body2).expect("json 2");
    assert_eq!(j2["tag"], "");
    assert_eq!(hit_count.load(Ordering::SeqCst), 2);

    // 4. Non-idempotent POST http_call in public gateway is blocked when mock_allow_write_steps is false
    let (st, post_op) = api_call(
        &state,
        Method::POST,
        "/api/projects/w13-gw/bank-operations",
        Some(&jwt),
        Some(json!({
            "set_slug": "hooks",
            "key": "cb_write_post",
            "name": "Write POST Hook",
            "op_type": "http_call",
            "http_config": {
                "method": "POST",
                "url": format!("http://127.0.0.1:{}/hook", cb_addr.port())
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create post op: {post_op}");

    let (st, write_api) = api_call(
        &state,
        Method::POST,
        "/api/projects/w13-gw/apis",
        Some(&jwt),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/blocked-post-step",
            "name": "Blocked Write Step",
            "pre_steps": [{
                "id": "w1",
                "kind": "bank_op",
                "operation_key": "cb_write_post",
                "operation_set_slug": "hooks"
            }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "write api: {write_api}");
    let write_api_id = write_api["api"]["id"].as_str().unwrap();
    let (st, _) = api_call(
        &state,
        Method::POST,
        &format!("/api/projects/w13-gw/apis/{write_api_id}/examples"),
        Some(&jwt),
        Some(json!({ "name": "default", "is_default": true, "status_code": 200, "response_body": "{}" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, blocked_body) = http1_call(
        addr,
        Method::GET,
        "/mock/w13-gw/blocked-post-step",
        &[],
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "non-idempotent http_call must be blocked when mock_allow_write_steps=false: {}",
        String::from_utf8_lossy(&blocked_body)
    );
    assert_eq!(hit_count.load(Ordering::SeqCst), 2, "blocked POST hook must not fire");

    cb_task.abort();
    handle.abort();
    db.cleanup().await;
}
