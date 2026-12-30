use std::net::SocketAddr;

use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use serde_json::{json, Value};
use simmock_runner::{decode_grpc_frames, encode_grpc_frame, DynamicProtoRegistry};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tokio::net::{TcpListener, TcpStream};
use url::Url;
use uuid::Uuid;

use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::db::run_migrations;
use simmock_server::http_app::{handle_incoming_request, SimMockHttpService};
use simmock_server::state::AppState;
use tower::Service;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-bank-sets-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-bank-sets-2026";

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
        let db_name = format!("simmock_e2e_bs_{}", &suffix[..10]);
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

fn build_state(db: &TempPgDb) -> AppState {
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
    let bytes = if let Some(val) = body {
        builder = builder.header(CONTENT_TYPE, "application/json");
        Bytes::from(serde_json::to_vec(&val).expect("serialize body"))
    } else {
        Bytes::new()
    };
    let req = builder.body(Full::new(bytes)).expect("build req");
    let mut svc = SimMockHttpService::new(state.clone());
    let resp = svc.call(req).await.expect("call service");
    let status = resp.status();
    let collected = resp
        .into_body()
        .collect()
        .await
        .expect("collect resp")
        .to_bytes();
    let parsed = if collected.is_empty() {
        json!(null)
    } else {
        serde_json::from_slice(&collected)
            .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&collected) }))
    };
    (status, parsed)
}

async fn spawn_server(state: AppState) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind tcp listener");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        loop {
            let Ok((stream, peer_addr)) = listener.accept().await else {
                break;
            };
            let st = state.clone();
            tokio::spawn(async move {
                let io = TokioIo::new(stream);
                let builder = Builder::new(TokioExecutor::new());
                let svc = service_fn(move |req| {
                    let st_inner = st.clone();
                    async move { handle_incoming_request(st_inner, Some(peer_addr), req).await }
                });
                let _ = builder.serve_connection_with_upgrades(io, svc).await;
            });
        }
    });
    addr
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
    let collected = resp
        .into_body()
        .collect()
        .await
        .expect("collect http1")
        .to_bytes();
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

async fn setup_admin(state: &AppState) -> String {
    let (st, res) = api_call(
        state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({
            "username": "admin",
            "password": "StrongAdminPassword!123",
            "display_name": "Admin"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup failed: {res}");
    res["access_token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn bank_sets_crud_immutable_global_env_isolation_grpc_prefix_and_split_sync() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let addr = spawn_server(state.clone()).await;

    let token = setup_admin(&state).await;

    // 1. Create two projects; each MUST auto-initialize built-in `global` variable set.
    let (st, proj_a) = api_call(
        &state,
        Method::POST,
        "/api/projects",
        Some(&token),
        Some(json!({
            "code": "proj-a",
            "name": "Project A",
            "base_path": "/v1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create proj-a: {proj_a}");

    let (st, proj_b) = api_call(
        &state,
        Method::POST,
        "/api/projects",
        Some(&token),
        Some(json!({
            "code": "proj-b",
            "name": "Project B"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create proj-b: {proj_b}");

    // 2. Bank sets CRUD & built-in `global` immutability
    let (st, sets_a) = api_call(
        &state,
        Method::GET,
        "/api/projects/proj-a/bank/sets",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "list sets: {sets_a}");
    let items_a = sets_a["items"].as_array().expect("items array");
    assert_eq!(items_a.len(), 1, "new project must have built-in global set");
    assert_eq!(items_a[0]["slug"], "global");
    assert_eq!(items_a[0]["is_builtin"], true);
    let global_set_id = items_a[0]["id"].as_str().unwrap().to_string();

    // Deleting built-in global set -> bank.builtin_set_immutable
    let (st, del_global) = api_call(
        &state,
        Method::DELETE,
        &format!("/api/projects/proj-a/bank/sets/{global_set_id}"),
        Some(&token),
        None,
    )
    .await;
    assert!(
        st == StatusCode::CONFLICT || st == StatusCode::BAD_REQUEST,
        "delete global must fail: {st} {del_global}"
    );
    assert_eq!(del_global["error"]["code"], "bank.builtin_set_immutable");

    // Renaming built-in global display name is allowed; changing slug remains forbidden
    let (st, ren_global) = api_call(
        &state,
        Method::PATCH,
        &format!("/api/projects/proj-a/bank/sets/{global_set_id}"),
        Some(&token),
        Some(json!({ "name": "Renamed Global" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rename global display name must succeed: {ren_global}");
    assert_eq!(ren_global["set"]["name"], "Renamed Global");
    assert_eq!(ren_global["set"]["slug"], "global");
    assert_eq!(ren_global["set"]["is_builtin"], true);

    // Restore original display name
    let (st, _) = api_call(
        &state,
        Method::PATCH,
        &format!("/api/projects/proj-a/bank/sets/{global_set_id}"),
        Some(&token),
        Some(json!({ "name": "Global" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, slug_global) = api_call(
        &state,
        Method::PATCH,
        &format!("/api/projects/proj-a/bank/sets/{global_set_id}"),
        Some(&token),
        Some(json!({ "slug": "custom_global" })),
    )
    .await;
    assert!(
        st == StatusCode::CONFLICT || st == StatusCode::BAD_REQUEST,
        "change global slug must fail: {st} {slug_global}"
    );
    assert_eq!(slug_global["error"]["code"], "bank.builtin_set_immutable");

    // Reserved and malformed slugs rejected
    for bad_slug in ["env", "interface", "scenario", "global", "BadSlug", "1abc", "a-b"] {
        let (st, bad_res) = api_call(
            &state,
            Method::POST,
            "/api/projects/proj-a/bank/sets",
            Some(&token),
            Some(json!({ "slug": bad_slug, "name": "Bad Set" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "slug `{bad_slug}` must be rejected: {bad_res}"
        );
    }

    // Create custom sets `test` and `uat`
    let (st, test_set_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank/sets",
        Some(&token),
        Some(json!({
            "slug": "test",
            "name": "Test Set",
            "description": "testing credentials",
            "is_builtin": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create test set: {test_set_res}");
    assert_eq!(test_set_res["set"]["is_builtin"], false);
    let test_set_id = test_set_res["set"]["id"].as_str().unwrap().to_string();

    let (st, uat_set_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank/sets",
        Some(&token),
        Some(json!({ "slug": "uat", "name": "UAT Set" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create uat set: {uat_set_res}");
    let uat_set_id = uat_set_res["set"]["id"].as_str().unwrap().to_string();

    // Cross-project set_id rejected
    let (st, sets_b) = api_call(
        &state,
        Method::GET,
        "/api/projects/proj-b/bank/sets",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let proj_b_global_id = sets_b["items"][0]["id"].as_str().unwrap().to_string();

    let (st, cross_err) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank-variables",
        Some(&token),
        Some(json!({
            "set_id": proj_b_global_id,
            "name": "cross_tok",
            "value": "nope"
        })),
    )
    .await;
    assert!(
        st == StatusCode::NOT_FOUND || st == StatusCode::BAD_REQUEST,
        "cross-project set_id must fail: {st} {cross_err}"
    );

    // Same variable name `token` allowed in distinct sets (`test` vs `uat`)
    let (st, v_test) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank-variables",
        Some(&token),
        Some(json!({
            "set_id": test_set_id,
            "name": "token",
            "value": "TEST_TOK_111"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create test.token: {v_test}");
    assert_eq!(v_test["variable"]["set_slug"], "test");

    let (st, v_uat) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank-variables",
        Some(&token),
        Some(json!({
            "set_slug": "uat",
            "name": "token",
            "value": "UAT_TOK_222"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create uat.token: {v_uat}");
    assert_eq!(v_uat["variable"]["set_slug"], "uat");

    // 3. `BankOperationType::HttpCall` respects `ServerStrictPolicy` (blocks loopback & metadata)
    let (st, http_op_loopback) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank-operations",
        Some(&token),
        Some(json!({
            "set_id": test_set_id,
            "key": "http_loopback",
            "name": "Loopback Call",
            "op_type": "http_call",
            "http_config": {
                "method": "GET",
                "url": "http://127.0.0.1:9/internal"
            },
            "capture_rules": [
                { "var": "tok", "path": "$.body.token", "target_set_slug": "test" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create http_call op: {http_op_loopback}");
    let http_op_id = http_op_loopback["operation"]["id"].as_str().unwrap().to_string();
    assert_eq!(http_op_loopback["operation"]["set_slug"], "test");

    let (st, exec_loopback) = api_call(
        &state,
        Method::POST,
        &format!("/api/projects/proj-a/bank-operations/{http_op_id}/execute"),
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "ServerStrictPolicy must block loopback http_call: {exec_loopback}"
    );

    let (st, exec_meta) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank-operations/preview",
        Some(&token),
        Some(json!({
            "op_type": "http_call",
            "http_config": {
                "method": "GET",
                "url": "http://169.254.169.254/latest/meta-data/"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "ServerStrictPolicy must block metadata http_call: {exec_meta}"
    );

    // 4. Environment secret isolation on public Mock gateway (`env.BASE_URL` works, `is_secret=true` NEVER renders)
    let (st, env_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/environments",
        Some(&token),
        Some(json!({
            "slug": "prod",
            "name": "Prod",
            "scope": "server",
            "is_default": true,
            "variables": [
                { "key": "BASE_URL", "default_value": "https://api.example.com", "is_secret": false },
                { "key": "API_KEY", "secret_value": "ULTRA_SECRET_ENV_VALUE_987", "is_secret": true }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create env: {env_res}");

    // Also store a secret bank variable in `global`
    let (st, sec_bv) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/bank-variables",
        Some(&token),
        Some(json!({
            "set_id": global_set_id,
            "name": "DB_PASS",
            "value": "ULTRA_SECRET_BANK_VALUE_654",
            "is_secret": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create secret bank var: {sec_bv}");

    // Create HTTP API rendering `${env.BASE_URL}`, `${vars.test.token}`, `${vars.uat.token}`
    let (st, api_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/apis",
        Some(&token),
        Some(json!({
            "protocol": "http",
            "method": "GET",
            "path": "/env-vars-check",
            "name": "Env Vars Check"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create api: {api_res}");
    let api_id = api_res["api"]["id"].as_str().unwrap().to_string();

    let (st, _) = api_call(
        &state,
        Method::POST,
        &format!("/api/projects/proj-a/apis/{api_id}/examples"),
        Some(&token),
        Some(json!({
            "name": "ok",
            "status_code": 200,
            "response_format": "json",
            "response_body": r#"{"base":"${env.BASE_URL}","test_tok":"${vars.test.token}","uat_tok":"${vars.uat.token}","secret_env":"${default(env.API_KEY, 'MISSING')}","secret_bank":"${default(vars.global.DB_PASS, 'MISSING')}","iface_missing":"${default(vars.interface, 'NO_INTERFACE')}"}"#,
            "is_default": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, body_bytes) = http1_call(
        addr,
        Method::GET,
        "/mock/proj-a/v1/env-vars-check",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "gateway call: {}", String::from_utf8_lossy(&body_bytes));
    let body_text = String::from_utf8_lossy(&body_bytes);
    assert!(
        !body_text.contains("ULTRA_SECRET_ENV_VALUE_987"),
        "secret env var leaked on public gateway: {body_text}"
    );
    assert!(
        !body_text.contains("ULTRA_SECRET_BANK_VALUE_654"),
        "secret bank var leaked on public gateway: {body_text}"
    );
    let body_json: Value = serde_json::from_slice(&body_bytes).expect("json body");
    assert_eq!(body_json["base"], "https://api.example.com");
    assert_eq!(body_json["test_tok"], "TEST_TOK_111");
    assert_eq!(body_json["uat_tok"], "UAT_TOK_222");
    assert_ne!(body_json["test_tok"], body_json["uat_tok"]);
    assert_eq!(body_json["secret_env"], "MISSING");
    assert_eq!(body_json["secret_bank"], "MISSING");
    assert_eq!(body_json["iface_missing"], "NO_INTERFACE");

    // 5. Prefixed gRPC routing: `/mock/{project_code}/{base_path}/{pkg}.{Service}/{Method}` + `application/grpc-web` as HTTP
    let (st, _) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/assets/text",
        Some(&token),
        Some(json!({
            "asset_key": "demo_proto",
            "kind": "proto",
            "name": "demo.proto",
            "relative_path": "protos/demo.proto",
            "content": DEMO_PROTO
        })),
    )
    .await;
    // Fallback to raw multipart or direct DB insert if assets/text route differs
    if st != StatusCode::CREATED && st != StatusCode::OK {
        let proj_a_id: Uuid = sqlx::query_scalar("SELECT id FROM simmock_projects WHERE code = 'proj-a'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        let obj_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_storage_objects (sha256, source, mime, content_bytes, size_bytes) VALUES ($1, 'db', 'text/plain', $2, $3) RETURNING id",
        )
        .bind("a".repeat(64))
        .bind(DEMO_PROTO.as_bytes())
        .bind(DEMO_PROTO.len() as i64)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO simmock_assets (project_id, asset_key, kind, name, relative_path, filename, mime_type, sha256, size_bytes, object_id, canonical_hash) VALUES ($1, 'demo_proto', 'proto', 'demo.proto', 'protos/demo.proto', 'demo.proto', 'text/plain', $2, $3, $4, $5)",
        )
        .bind(proj_a_id)
        .bind("a".repeat(64))
        .bind(DEMO_PROTO.len() as i64)
        .bind(obj_id)
        .bind("b".repeat(64))
        .execute(&db.pool)
        .await
        .unwrap();
        state.invalidate_gateway_cache(proj_a_id).await;
    }

    let (st, grpc_api) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/apis",
        Some(&token),
        Some(json!({
            "protocol": "grpc",
            "method": "POST",
            "path": "/demo.Greeter/SayHello",
            "name": "SayHello",
            "grpc_spec": {
                "service": "demo.Greeter",
                "method": "SayHello",
                "call_type": "unary",
                "request_type": "demo.HelloRequest",
                "response_type": "demo.HelloReply"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create grpc api: {grpc_api}");
    let grpc_api_id = grpc_api["api"]["id"].as_str().unwrap().to_string();

    let (st, _) = api_call(
        &state,
        Method::POST,
        &format!("/api/projects/proj-a/apis/{grpc_api_id}/examples"),
        Some(&token),
        Some(json!({
            "name": "hello",
            "response_format": "json",
            "response_body": r#"{"message":"hi ${default(request.body, {}).get('name', 'anon')} ${vars.test.token}"}"#,
            "is_default": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let mut proto_sources = std::collections::BTreeMap::new();
    proto_sources.insert("demo.proto".to_string(), DEMO_PROTO.to_string());
    let reg = DynamicProtoRegistry::from_proto_sources(&["demo.proto"], &proto_sources)
        .expect("compile demo.proto");
    let say_desc = reg
        .resolve_method("/demo.Greeter/SayHello", None)
        .expect("SayHello desc");
    let req_pb = reg
        .encode_json_to_protobuf(&say_desc.input(), &json!({ "name": "world" }))
        .expect("encode req");
    let req_frame = Bytes::from(encode_grpc_frame(&req_pb));

    let (st, _hdrs, data, trailers) = http2_grpc_call(
        addr,
        &addr.to_string(),
        "/mock/proj-a/v1/demo.Greeter/SayHello",
        &[],
        req_frame,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "prefixed gRPC must return 200");
    assert_eq!(
        trailers.get("grpc-status").and_then(|v| v.to_str().ok()),
        Some("0"),
        "prefixed gRPC trailers: {trailers:?}"
    );
    let frames = decode_grpc_frames(&data).expect("decode grpc frame");
    let decoded = reg
        .decode_protobuf_to_json(&say_desc.output(), &frames[0])
        .expect("decode pb");
    assert_eq!(decoded["message"], "hi world TEST_TOK_111");

    // `application/grpc-web` MUST be routed as HTTP (not gRPC -> returns HTTP 404 JSON, no grpc-status trailer)
    let (st, web_hdrs, web_body) = http1_call(
        addr,
        Method::POST,
        "/mock/proj-a/v1/demo.Greeter/SayHello",
        &[(CONTENT_TYPE.as_str(), "application/grpc-web")],
        Some(b""),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "grpc-web must route as HTTP: {}",
        String::from_utf8_lossy(&web_body)
    );
    assert!(web_hdrs.get("grpc-status").is_none());

    // 6. Split sync (`bank_ds:` and `bank_set:`) + `http_call` round-trip + unrelated set preservation
    let (st, ds_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/datasources",
        Some(&token),
        Some(json!({
            "key": "mem_sqlite",
            "name": "Mem SQLite",
            "scope": "server",
            "db_type": "sqlite",
            "host": "",
            "database_name": ":memory:",
            "is_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create datasource: {ds_res}");

    let (st, pull1) = api_call(
        &state,
        Method::GET,
        "/api/projects/proj-a/sync/pull",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "sync pull: {pull1}");
    let base_hashes = pull1["base_hashes"].as_object().expect("base_hashes");
    assert!(base_hashes.contains_key("bank_ds:mem_sqlite"), "missing bank_ds key: {base_hashes:?}");
    assert!(base_hashes.contains_key("bank_set:global"), "missing bank_set:global");
    assert!(base_hashes.contains_key("bank_set:test"), "missing bank_set:test");
    assert!(base_hashes.contains_key("bank_set:uat"), "missing bank_set:uat");

    let sets_pulled = pull1["project"]["bank"]["sets"].as_array().expect("bank.sets");
    let test_pulled = sets_pulled.iter().find(|s| s["slug"] == "test").expect("test set in pull");
    assert!(
        test_pulled["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["key"] == "http_loopback" && o["op_type"] == "http_call"),
        "http_call op must round-trip in sync pull: {test_pulled}"
    );

    // Push modifying only `bank_set:test` while omitting `global` MUST NOT delete `global` or `uat`!
    let mut push_proj = pull1["project"].clone();
    let push_sets = push_proj["bank"]["sets"].as_array_mut().unwrap();
    for s in push_sets.iter_mut() {
        if s["slug"] == "test" {
            s["variables"].as_array_mut().unwrap().push(json!({
                "key": "extra_test_var",
                "name": "extra_test_var",
                "value": "EXTRA_OK",
                "is_secret": false,
                "source": "manual"
            }));
        }
    }
    push_sets.retain(|s| s["slug"] != "global");

    let (st, push_res) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/sync/push",
        Some(&token),
        Some(json!({
            "project": push_proj,
            "base_hashes": pull1["base_hashes"],
            "conflict_strategy": "local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "sync push: {push_res}");

    let (st, pull2) = api_call(
        &state,
        Method::GET,
        "/api/projects/proj-a/sync/pull",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sets2 = pull2["project"]["bank"]["sets"].as_array().unwrap();
    let global2 = sets2.iter().find(|s| s["slug"] == "global").expect("global preserved");
    assert!(
        global2["variables"].as_array().unwrap().iter().any(|v| v["name"] == "DB_PASS"),
        "omitted global set variables must be preserved: {global2}"
    );
    let uat2 = sets2.iter().find(|s| s["slug"] == "uat").expect("uat preserved");
    assert!(
        uat2["variables"].as_array().unwrap().iter().any(|v| v["name"] == "token"),
        "unrelated uat set variables must be preserved: {uat2}"
    );
    let test2 = sets2.iter().find(|s| s["slug"] == "test").expect("test updated");
    assert!(
        test2["variables"].as_array().unwrap().iter().any(|v| v["name"] == "extra_test_var"),
        "test set variable must be added: {test2}"
    );
    assert!(
        test2["operations"].as_array().unwrap().iter().any(|o| o["key"] == "http_loopback" && o["op_type"] == "http_call"),
        "http_call op must survive sync push round-trip: {test2}"
    );

    // Custom set PATCH & DELETE succeed (and cascade variables)
    let (st, patch_uat) = api_call(
        &state,
        Method::PATCH,
        &format!("/api/projects/proj-a/bank/sets/{uat_set_id}"),
        Some(&token),
        Some(json!({ "name": "UAT Renamed", "description": "updated" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch uat set: {patch_uat}");
    assert_eq!(patch_uat["set"]["name"], "UAT Renamed");

    let (st, del_uat) = api_call(
        &state,
        Method::DELETE,
        &format!("/api/projects/proj-a/bank/sets/{uat_set_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete uat set: {del_uat}");
    assert_eq!(del_uat["ok"], true);

    // W14: x-simmock-env switches non-secret scope='server' environments and ignores scope='local'
    let (st, _) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/environments",
        Some(&token),
        Some(json!({
            "slug": "staging-srv",
            "name": "Staging Server",
            "scope": "server",
            "is_default": false,
            "variables": [{ "key": "ENV_LABEL", "is_secret": false, "default_value": "staging-ok", "description": "" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/environments",
        Some(&token),
        Some(json!({
            "slug": "local-only",
            "name": "Local Only",
            "scope": "local",
            "is_default": false,
            "variables": [{ "key": "ENV_LABEL", "is_secret": false, "default_value": "local-leak", "description": "" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, env_api) = api_call(
        &state,
        Method::POST,
        "/api/projects/proj-a/apis",
        Some(&token),
        Some(json!({ "protocol": "http", "method": "GET", "path": "/w14-env-switch", "name": "Env Switch" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let env_api_id = env_api["api"]["id"].as_str().unwrap();
    let (st, _) = api_call(
        &state,
        Method::POST,
        &format!("/api/projects/proj-a/apis/{env_api_id}/examples"),
        Some(&token),
        Some(json!({
            "name": "default",
            "is_default": true,
            "status_code": 200,
            "response_body": r#"{"env":"${env.ENV_LABEL | default('default-env')}"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let mut svc = SimMockHttpService::new(state.clone());
    let req_srv = Request::builder()
        .method(Method::GET)
        .uri("/mock/proj-a/v1/w14-env-switch")
        .header("x-simmock-env", "staging-srv")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp_srv = svc.call(req_srv).await.unwrap();
    assert_eq!(resp_srv.status(), StatusCode::OK);
    let body_srv = resp_srv.into_body().collect().await.unwrap().to_bytes();
    let json_srv: Value = serde_json::from_slice(&body_srv).unwrap();
    assert_eq!(json_srv["env"], "staging-ok");

    let req_loc = Request::builder()
        .method(Method::GET)
        .uri("/mock/proj-a/v1/w14-env-switch")
        .header("x-simmock-env", "local-only")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp_loc = svc.call(req_loc).await.unwrap();
    assert_eq!(resp_loc.status(), StatusCode::OK);
    let body_loc = resp_loc.into_body().collect().await.unwrap().to_bytes();
    let json_loc: Value = serde_json::from_slice(&body_loc).unwrap();
    assert_ne!(json_loc["env"], "local-leak", "x-simmock-env must ignore scope='local' envs");

    db.cleanup().await;
}
