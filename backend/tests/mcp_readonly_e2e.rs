use std::path::PathBuf;

use bytes::Bytes;
use chrono::{Duration, Utc};
use http::header::{ALLOW, AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use simmock_protocol::mcp::{
    parse_jsonrpc_body, JsonRpcResponse, McpChannel, McpDomainProfile, DEFAULT_MCP_PROTOCOL_VERSION,
    JSONRPC_INVALID_REQUEST, JSONRPC_PAYLOAD_TOO_LARGE,
};
use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::crypto;
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::mcp::McpCapabilityEngine;
use simmock_server::state::AppState;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::Service;
use url::Url;
use uuid::Uuid;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "mcp-readonly-e2e-jwt-secret-key-2026";
const TEST_MASTER_KEY: &str = "mcp-readonly-e2e-master-enc-key-2026";

fn lazy_test_service(mcp_enabled: bool, static_dir: Option<PathBuf>) -> SimMockHttpService {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(50))
        .connect_lazy("postgres://simmock:simmock@127.0.0.1:1/simmock_unused")
        .expect("lazy pool");
    let cfg = ServerConfig::new(
        "postgres://simmock:simmock@127.0.0.1:1/simmock_unused",
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        2,
    )
    .expect("config")
    .with_mcp_enabled(mcp_enabled)
    .with_static_dir(static_dir);
    SimMockHttpService::new(AppState::new(pool, cfg))
}

async fn send_raw(
    svc: &mut SimMockHttpService,
    method: Method,
    uri: &str,
    headers: Vec<(&str, &str)>,
    body: Bytes,
) -> (StatusCode, http::HeaderMap, Bytes) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(k, v);
    }
    let req = builder.body(Full::new(body)).expect("build request");
    let resp: Response<Full<Bytes>> = svc.call(req).await.expect("service call");
    let status = resp.status();
    let hdrs = resp.headers().clone();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    (status, hdrs, bytes)
}

#[tokio::test]
async fn mcp_transport_method_version_size_and_auth_guards() {
    let temp_dir = std::env::temp_dir().join(format!("simmock_mcp_static_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp_dir).expect("mkdir static");
    std::fs::write(temp_dir.join("index.html"), "<html>SPA</html>").expect("write index");

    let mut svc = lazy_test_service(true, Some(temp_dir.clone()));

    // GET /mcp -> 405 Allow: POST, DELETE
    let (status, hdrs, _) = send_raw(&mut svc, Method::GET, "/mcp", vec![], Bytes::new()).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        hdrs.get(ALLOW).and_then(|v| v.to_str().ok()),
        Some("POST, DELETE")
    );

    // PUT /mcp -> 405 Allow: POST, DELETE
    let (status, hdrs, _) = send_raw(&mut svc, Method::PUT, "/mcp", vec![], Bytes::new()).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        hdrs.get(ALLOW).and_then(|v| v.to_str().ok()),
        Some("POST, DELETE")
    );

    // Versioned paths (including subpaths) MUST return 404 even when SPA static_dir is configured
    for bad_path in ["/v1/mcp", "/v2/mcp", "/v99/mcp", "/v1/mcp/sub"] {
        let (status, _, body) = send_raw(&mut svc, Method::GET, bad_path, vec![], Bytes::new()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "path {bad_path} must be 404");
        let text = String::from_utf8_lossy(&body);
        assert!(!text.contains("SPA"), "must not fall through to SPA for {bad_path}");
    }

    // Unknown MCP-Protocol-Version -> 400
    let (status, _, body) = send_raw(
        &mut svc,
        Method::POST,
        "/mcp",
        vec![
            (CONTENT_TYPE.as_str(), "application/json"),
            ("MCP-Protocol-Version", "2099-01-01"),
        ],
        Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let parsed: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(parsed["error"]["data"]["code"], "mcp.invalid_request");
    assert!(
        parsed["error"]["data"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("2099-01-01")
    );

    // Missing Authorization -> 401
    let (status, _, body) = send_raw(
        &mut svc,
        Method::POST,
        "/mcp",
        vec![(CONTENT_TYPE.as_str(), "application/json")],
        Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let parsed: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(parsed["error"]["data"]["code"], "mcp.unauthorized");

    // Interactive Web JWT MUST be rejected on /mcp (401)
    let jwt = crypto::issue_jwt(TEST_JWT_SECRET, Uuid::new_v4(), "alice", false, 1, 3600).unwrap();
    let jwt_hdr = format!("Bearer {jwt}");
    let (status, _, body) = send_raw(
        &mut svc,
        Method::POST,
        "/mcp",
        vec![
            (CONTENT_TYPE.as_str(), "application/json"),
            (AUTHORIZATION.as_str(), jwt_hdr.as_str()),
        ],
        Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let parsed: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(parsed["error"]["data"]["code"], "mcp.unauthorized");

    // Oversized body (> 1 MiB) -> 413
    let oversized = vec![b' '; 1_048_577];
    let (status, _, _) = send_raw(
        &mut svc,
        Method::POST,
        "/mcp",
        vec![(CONTENT_TYPE.as_str(), "application/json")],
        Bytes::from(oversized),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // Disabled /mcp -> 404
    let mut disabled_svc = lazy_test_service(false, None);
    let (status, _, body) = send_raw(
        &mut disabled_svc,
        Method::POST,
        "/mcp",
        vec![(CONTENT_TYPE.as_str(), "application/json")],
        Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let parsed: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(parsed["error"]["data"]["code"], "mcp.disabled");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn mcp_wire_limits_and_compute_tools_contract() {
    // >1 MiB rejected at JSON-RPC parser layer
    let huge = vec![b'x'; 1_048_577];
    assert_eq!(parse_jsonrpc_body(&huge).unwrap_err().code, JSONRPC_PAYLOAD_TOO_LARGE);

    // Nesting depth 65 rejected
    let mut deep = String::new();
    for _ in 0..65 {
        deep.push('[');
    }
    for _ in 0..65 {
        deep.push(']');
    }
    let deep_body = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"ping","params":{deep}}}"#);
    assert_eq!(
        parse_jsonrpc_body(deep_body.as_bytes()).unwrap_err().code,
        JSONRPC_INVALID_REQUEST
    );

    // Explicit `"id": null` rejected and serialized back with `"id": null`
    let null_id = br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#;
    let err = parse_jsonrpc_body(null_id).unwrap_err();
    assert_eq!(err.code, JSONRPC_INVALID_REQUEST);
    let resp_json = serde_json::to_value(JsonRpcResponse::err(None, err)).unwrap();
    assert!(resp_json.get("id").is_some_and(Value::is_null));

    // Resources & Prompts
    let resources = McpCapabilityEngine::list_resources();
    assert!(resources.len() >= 10);
    assert!(McpCapabilityEngine::read_resource("simmock://guides/llms").is_ok());
    assert!(McpCapabilityEngine::read_resource("simmock://catalog/faker-methods").is_ok());
    assert!(McpCapabilityEngine::read_resource("simmock://guides/protocol/grpc").is_ok());
    assert!(McpCapabilityEngine::read_resource("simmock://missing").is_err());

    let prompts = McpCapabilityEngine::list_prompts();
    assert_eq!(prompts.len(), 4);
    assert!(McpCapabilityEngine::get_prompt("diagnose-mock-miss", &json!({"project_ref": "demo"})).is_ok());

    // Profile filtering in Wave 2A (read-only)
    let ro = McpCapabilityEngine::list_tools(&McpDomainProfile::Readonly, McpChannel::McpHttp, false);
    assert_eq!(ro.len(), 18);
    assert!(ro.iter().all(|t| t.name != "get_session_created_resources"));
    assert!(ro.iter().all(|t| t.name != "delete_project"));

    // Pure compute domain handlers via McpCapabilityEngine
    let rendered = simmock_server::mcp::domains::template::handle_template_preview(&json!({
        "template": {"msg": "hi ${request.path}"},
        "context": {"request": {"path": "/orders"}}
    }))
    .expect("template_preview");
    assert_eq!(rendered["rendered"]["msg"], "hi /orders");

    let explained = simmock_server::mcp::domains::template::handle_template_explain_match(&json!({
        "method": "GET",
        "path": "/orders",
        "predicates": [{"target": "header.x-env", "operator": "equalTo", "expected": "staging"}],
        "request": {"headers": {"x-env": "prod"}}
    }))
    .expect("template_explain_match");
    assert!(explained.is_object());
    assert!(explained["matched_example_id"].is_null());

    let bad_pred_err = simmock_server::mcp::domains::template::handle_template_explain_match(&json!({
        "method": "GET",
        "path": "/orders",
        "predicates": [{"target": "header.x-env", "operator": "eq", "expected": "staging"}],
        "request": {"headers": {"x-env": "prod"}}
    }))
    .expect_err("invalid predicate operator must error");
    assert_eq!(bad_pred_err.code, "mcp.invalid_request");

    // Verify JSON-encoded response_body secret & x-mock-token redaction helper
    let api_sample = json!({
        "headers": {"x-mock-token": "custom-raw-mock-token"},
        "response_body": r#"{"password":"my-db-password","ok":true}"#
    });
    let scrubbed_api = simmock_server::mcp::domains::redact_mcp_payload(
        &api_sample,
        &simmock_protocol::mcp::RedactOptions {
            max_text_bytes: 16_384,
            include_bodies: true,
        },
    );
    let scrubbed_text = scrubbed_api.to_string();
    assert!(!scrubbed_text.contains("custom-raw-mock-token"));
    assert!(!scrubbed_text.contains("my-db-password"));

    let diff = simmock_server::mcp::domains::template::handle_template_schema_diff(&json!({
        "baseline": {"id": 1, "name": "a"},
        "candidate": {"id": "1", "name": "a", "extra": true}
    }))
    .expect("schema_diff");
    assert!(diff.is_object());

    let tpl = simmock_server::mcp::domains::template::handle_template_templatize(&json!({
        "sample": {"email": "alice@example.com", "count": 42}
    }))
    .expect("templatize");
    assert!(tpl["template"].is_object());

    let import_prev = simmock_server::mcp::domains::api::handle_api_import_preview(&json!({
        "content": "curl -X POST https://api.example.com/v1/orders -H 'Content-Type: application/json' -d '{\"sku\":\"A1\"}'"
    }))
    .expect("api_import_preview");
    assert_eq!(import_prev["api_count"], 1);

    let manual = simmock_server::mcp::domains::docs::handle_manual_search(&json!({
        "query": "Faker",
        "locale": "zh",
        "top_k": 3
    }))
    .expect("manual_search");
    assert!(manual["hits"].is_array());
}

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
        let base_url_str = std::env::var("DATABASE_URL")
            .ok()
            .or_else(|| std::env::var("SIMMOCK_TEST_DB_URL").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_TEST_DB_URL.to_string());
        let base_url = validate_postgres_url(&base_url_str).expect("valid PostgreSQL test URL");
        let admin_pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&base_url_str)
            .await
            .expect("connect base PG");
        let suffix = Uuid::new_v4().simple().to_string();
        let db_name = format!("simmock_mcp_{}", &suffix[..12]);
        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&admin_pool)
            .await
            .expect("create temp db");
        let db_url = replace_db_name(&base_url, &db_name);
        let pool = PgPoolOptions::new()
            .max_connections(12)
            .connect(&db_url)
            .await
            .expect("connect temp db");
        run_migrations(&pool).await.expect("migrations");
        Self {
            admin_pool,
            pool,
            db_url,
            db_name,
        }
    }

    async fn cleanup(self) {
        self.pool.close().await;
        let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)", self.db_name))
            .execute(&self.admin_pool)
            .await;
        self.admin_pool.close().await;
    }
}

async fn send_mcp(
    svc: &mut SimMockHttpService,
    method: Method,
    bearer: Option<&str>,
    session_id: Option<&str>,
    domains_header: Option<&str>,
    payload: Option<Value>,
) -> (StatusCode, http::HeaderMap, Value) {
    let mut headers = vec![
        (CONTENT_TYPE.as_str(), "application/json"),
        ("MCP-Protocol-Version", DEFAULT_MCP_PROTOCOL_VERSION),
    ];
    let auth_val = bearer.map(|t| format!("Bearer {t}"));
    if let Some(ref a) = auth_val {
        headers.push((AUTHORIZATION.as_str(), a.as_str()));
    }
    if let Some(sid) = session_id {
        headers.push(("MCP-Session-Id", sid));
    }
    if let Some(dom) = domains_header {
        headers.push(("X-SimMock-MCP-Domains", dom));
    }
    let body = payload
        .map(|v| Bytes::from(serde_json::to_vec(&v).unwrap()))
        .unwrap_or_default();
    let (status, hdrs, bytes) = send_raw(svc, method, "/mcp", headers, body).await;
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, hdrs, json)
}

#[tokio::test]
async fn mcp_readonly_pg_e2e_and_smp_isolation() {
    let db = TempPgDb::create().await;
    let cfg = ServerConfig::new(
        &db.db_url,
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        10,
    )
    .expect("cfg");
    let mut svc = SimMockHttpService::new(AppState::new(db.pool.clone(), cfg));

    // Seed user A, Project A, Project B
    let user_a = Uuid::new_v4();
    let pw_hash = crypto::hash_password("StrongPass1!").unwrap();
    sqlx::query(
        "INSERT INTO simmock_users (id, username, display_name, password_hash, is_super_admin, must_change_password)
         VALUES ($1, 'alice', 'Alice', $2, FALSE, FALSE)",
    )
    .bind(user_a)
    .bind(&pw_hash)
    .execute(&db.pool)
    .await
    .unwrap();

    // JWT MUST be rejected on /mcp
    let jwt = crypto::issue_jwt(TEST_JWT_SECRET, user_a, "alice", false, 1, 3600).unwrap();
    let (status, _, _) = send_mcp(
        &mut svc,
        Method::POST,
        Some(&jwt),
        None,
        None,
        Some(json!({"jsonrpc":"2.0","id":1,"method":"ping"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Create Project A and Project B (Alice is Owner of A, NOT member of B)
    let proj_a = Uuid::new_v4();
    let proj_b = Uuid::new_v4();
    for (id, code, name) in [(proj_a, "proj-a", "Project A"), (proj_b, "proj-b", "Project B")] {
        sqlx::query(
            "INSERT INTO simmock_projects (id, code, name, faker_locale, owner_id)
             VALUES ($1, $2, $3, 'zh_CN', $4)",
        )
        .bind(id)
        .bind(code)
        .bind(name)
        .bind(user_a)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO simmock_project_members (project_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(proj_a)
    .bind(user_a)
    .execute(&db.pool)
    .await
    .unwrap();

    // Seed smu_ user token for Alice
    let smu_raw = "smu_test_alice_token_0123456789abcdef";
    let smu_hash = crypto::hash_token_sha256(smu_raw);
    sqlx::query(
        "INSERT INTO simmock_user_tokens (id, user_id, name, token_prefix, token_hash, expires_at)
         VALUES ($1, $2, 'dev-agent', 'smu_test_a', $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(user_a)
    .bind(&smu_hash)
    .bind(Utc::now() + Duration::days(30))
    .execute(&db.pool)
    .await
    .unwrap();

    // Seed smp_ read token strictly bound to Project A
    let smp_raw = "smp_test_proja_token_0123456789abcdef";
    let smp_hash = crypto::hash_token_sha256(smp_raw);
    sqlx::query(
        "INSERT INTO simmock_project_tokens (id, project_id, name, token_prefix, token_hash, scopes, created_by)
         VALUES ($1, $2, 'ci-reader', 'smp_test_p', $3, 'read', $4)",
    )
    .bind(Uuid::new_v4())
    .bind(proj_a)
    .bind(&smp_hash)
    .bind(user_a)
    .execute(&db.pool)
    .await
    .unwrap();

    // Seed a request log in Project A with a fake sensitive header AND query token in path
    sqlx::query(
        "INSERT INTO simmock_request_logs (id, project_id, protocol, request_method, request_path, request_headers, response_status, latency_ms)
         VALUES ($1, $2, 'http', 'GET', '/secret-check?token=secret_query_tok_98765', $3, 200, 12)",
    )
    .bind(Uuid::new_v4())
    .bind(proj_a)
    .bind(json!({"authorization": "Bearer sk_live_top_secret_1234567890", "x-mock-token": "raw_mock_tok_456"}))
    .execute(&db.pool)
    .await
    .unwrap();

    // 1. initialize + notifications/initialized (202)
    let (status, hdrs, init_body) = send_mcp(
        &mut svc,
        Method::POST,
        Some(smu_raw),
        None,
        None,
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": DEFAULT_MCP_PROTOCOL_VERSION, "clientInfo": {"name": "test-agent"}}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(init_body["result"]["protocolVersion"], DEFAULT_MCP_PROTOCOL_VERSION);
    let sid = hdrs
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("MCP-Session-Id header")
        .to_owned();

    let (status, _, _) = send_mcp(
        &mut svc,
        Method::POST,
        Some(smu_raw),
        Some(&sid),
        None,
        Some(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    // 2. Default profile (assistant-core) returns 19 tools; explicit readonly returns 18 tools
    let (_, _, default_tools_body) = send_mcp(
        &mut svc,
        Method::POST,
        Some(smu_raw),
        Some(&sid),
        None,
        Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
    )
    .await;
    assert_eq!(default_tools_body["result"]["tools"].as_array().unwrap().len(), 19);

    let (_, _, tools_body) = send_mcp(
        &mut svc,
        Method::POST,
        Some(smu_raw),
        Some(&sid),
        Some("readonly"),
        Some(json!({"jsonrpc": "2.0", "id": 20, "method": "tools/list"})),
    )
    .await;
    assert_eq!(tools_body["result"]["tools"].as_array().unwrap().len(), 18);

    let (_, _, cap_body) = send_mcp(
        &mut svc,
        Method::POST,
        Some(smu_raw),
        Some(&sid),
        Some("readonly"),
        Some(json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "tools/call",
            "params": {"name": "simmock_capabilities", "arguments": {}}
        })),
    )
    .await;
    assert_eq!(cap_body["result"]["isError"], false);
    let domains: Vec<&str> = cap_body["result"]["structuredContent"]["data"]["supported_domains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(!domains.contains(&"team"));
    assert!(!domains.contains(&"change"));
    assert!(!domains.contains(&"debug"));

    // 3. smp_ can read Project A logs (redacted + untrusted_content wrapped)
    let (_, _, logs_body) = send_mcp(
        &mut svc,
        Method::POST,
        Some(smp_raw),
        None,
        None,
        Some(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "logs_query", "arguments": {"project_ref": "proj-a"}}
        })),
    )
    .await;
    assert_eq!(logs_body["result"]["isError"], false);
    let logs_text = logs_body["result"]["structuredContent"]["data"].to_string();
    assert!(logs_text.contains("untrusted_content"));
    assert!(!logs_text.contains("sk_live_top_secret_1234567890"));
    assert!(!logs_text.contains("raw_mock_tok_456"));
    assert!(!logs_text.contains("secret_query_tok_98765"));

    // 4. smp_ bound to Project A calling Project B OR nonexistent code MUST both return forbidden_scope (no oracle)
    for bad_ref in ["proj-b", "no-such-project-xyz"] {
        let (_, _, cross_body) = send_mcp(
            &mut svc,
            Method::POST,
            Some(smp_raw),
            None,
            None,
            Some(json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {"name": "project_overview", "arguments": {"project_ref": bad_ref}}
            })),
        )
        .await;
        assert_eq!(cross_body["result"]["isError"], true);
        assert_eq!(
            cross_body["result"]["structuredContent"]["code"],
            "mcp.forbidden_scope"
        );
    }

    let denied_scope_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_audit_logs WHERE action = 'mcp.security_denied' AND detail->>'outcome' = 'denied_scope'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(denied_scope_count >= 1);

    let denied_auth_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_audit_logs WHERE action = 'mcp.security_denied' AND detail->>'outcome' = 'denied_auth'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(denied_auth_count >= 1);

    // 5. DELETE /mcp closes session (204)
    let (status, _, _) = send_mcp(&mut svc, Method::DELETE, Some(smu_raw), Some(&sid), None, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    db.cleanup().await;
}
