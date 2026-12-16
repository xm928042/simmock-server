use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use chrono::{Duration, Utc};
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tower::Service;
use url::Url;
use uuid::Uuid;

use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::logging::init_tracing;
use simmock_server::routers::ai_assistant::cleanup_expired_ai_images;
use simmock_server::state::AppState;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "e2e-settings-jwt-secret-key-2026-secure";
const TEST_MASTER_KEY: &str = "e2e-settings-master-encryption-key-2026";
const MINIMAL_PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
    b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
    0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
];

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
        let db_name = format!("simmock_set_{}", &suffix[..12]);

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

async fn send_raw(
    state: &AppState,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Bytes,
    peer_ip: [u8; 4],
) -> (StatusCode, http::HeaderMap, Bytes) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req = builder.body(Full::new(body)).expect("build request");
    let mut svc = SimMockHttpService::with_peer_addr(
        state.clone(),
        Some(SocketAddr::from((peer_ip, 40000))),
    );
    std::future::poll_fn(|cx| svc.poll_ready(cx))
        .await
        .expect("service ready");
    let resp: Response<Full<Bytes>> = svc.call(req).await.expect("infallible service");
    let status = resp.status();
    let resp_headers = resp.headers().clone();
    let raw_bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes();
    (status, resp_headers, raw_bytes)
}

async fn send_json(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, http::HeaderMap, Value) {
    let mut hdrs: Vec<(String, String)> = Vec::new();
    if let Some(tok) = token {
        hdrs.push((AUTHORIZATION.as_str().to_string(), format!("Bearer {tok}")));
    }
    let payload = match body {
        Some(v) => {
            hdrs.push((CONTENT_TYPE.as_str().to_string(), "application/json".to_string()));
            Bytes::from(serde_json::to_vec(&v).expect("serialize json"))
        }
        None => Bytes::new(),
    };
    let hdr_refs: Vec<(&str, &str)> = hdrs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (status, resp_headers, raw) =
        send_raw(state, method, uri, &hdr_refs, payload, [127, 0, 0, 1]).await;
    let json_val: Value = serde_json::from_slice(&raw).unwrap_or_else(|e| {
        panic!(
            "expected JSON response for {uri} ({status}), err={e}, body={}",
            String::from_utf8_lossy(&raw)
        )
    });
    (status, resp_headers, json_val)
}

async fn read_http_request(socket: &mut TcpStream) -> (String, String, String, Vec<u8>) {
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut content_len: usize = 0;

    while let Ok(n) = socket.read(&mut tmp).await {
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let end = pos + 4;
                header_end = Some(end);
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                for line in head.lines() {
                    if let Some(v) = line.strip_prefix("content-length:") {
                        content_len = v.trim().parse::<usize>().unwrap_or(0);
                    }
                }
            }
        }
        if let Some(end) = header_end {
            if buf.len() >= end + content_len {
                break;
            }
        }
    }

    let end = header_end.unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut first_line = head.lines().next().unwrap_or("").split_whitespace();
    let method = first_line.next().unwrap_or("").to_string();
    let path = first_line.next().unwrap_or("").to_string();
    let body = buf[end..].to_vec();
    (method, path, head, body)
}

async fn spawn_mock_s3_and_upstream() -> (
    u16,
    Arc<Mutex<HashMap<String, Vec<u8>>>>,
    Arc<Mutex<Vec<String>>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock s3/upstream listener");
    let port = listener.local_addr().unwrap().port();
    let objects = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
    let auth_headers = Arc::new(Mutex::new(Vec::<String>::new()));

    let objs_bg = Arc::clone(&objects);
    let auths_bg = Arc::clone(&auth_headers);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let objs = Arc::clone(&objs_bg);
            let auths = Arc::clone(&auths_bg);
            tokio::spawn(async move {
                let (method, path, head, body) = read_http_request(&mut socket).await;
                if path == "/upstream-ping" {
                    let resp_body = br#"{"upstream":"ok"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.write_all(resp_body).await;
                    let _ = socket.shutdown().await;
                    return;
                }

                for line in head.lines() {
                    if line.to_ascii_lowercase().starts_with("authorization:") {
                        auths.lock().unwrap().push(line.trim().to_string());
                    }
                }

                match method.as_str() {
                    "PUT" => {
                        objs.lock().unwrap().insert(path, body);
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    }
                    "GET" => {
                        let found = objs.lock().unwrap().get(&path).cloned();
                        match found {
                            Some(data) => {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    data.len()
                                );
                                let _ = socket.write_all(hdr.as_bytes()).await;
                                let _ = socket.write_all(&data).await;
                            }
                            None => {
                                let _ = socket
                                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                    .await;
                            }
                        }
                    }
                    "DELETE" => {
                        objs.lock().unwrap().remove(&path);
                        let _ = socket
                            .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    }
                    _ => {
                        let _ = socket
                            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    }
                }
                let _ = socket.shutdown().await;
            });
        }
    });

    (port, objects, auth_headers)
}

#[tokio::test]
async fn system_settings_registry_runtime_controls_and_storage_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let temp_storage_dir = std::env::temp_dir().join(format!(
        "simmock-e2e-storage-{}",
        Uuid::new_v4().simple()
    ));
    let (mock_port, s3_objects, s3_auths) = spawn_mock_s3_and_upstream().await;

    let cfg = ServerConfig::new(
        &db.db_url,
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        16,
    )
    .unwrap()
    .with_storage_dir(temp_storage_dir.clone());
    let state = AppState::new(db.pool.clone(), cfg);
    state.reload_settings().await.expect("initial reload");

    // 1. Setup super_admin & create member user
    let (st, _, setup_res) = send_json(
        &state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({
            "username": "rootadmin",
            "password": "RootPassword#123",
            "display_name": "Root Admin"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();

    let (st, _, member_res) = send_json(
        &state,
        Method::POST,
        "/api/users",
        Some(&super_jwt),
        Some(json!({
            "username": "bob_member",
            "password": "BobPassword#123",
            "display_name": "Bob Member"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_id = member_res["user"]["id"].as_str().unwrap().to_string();

    // 2. GET /api/system/settings returns all 30 registered settings across 4 groups
    let (st, _, list_res) = send_json(
        &state,
        Method::GET,
        "/api/system/settings",
        Some(&super_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let settings_arr = list_res["settings"].as_array().unwrap();
    assert_eq!(settings_arr.len(), 30);
    let groups: Vec<&str> = settings_arr
        .iter()
        .map(|s| s["group"].as_str().unwrap())
        .collect();
    assert!(groups.contains(&"出站安全"));
    assert!(groups.contains(&"登录安全"));
    assert!(groups.contains(&"日志清理"));
    assert!(groups.contains(&"存储"));
    assert!(!groups.contains(&"资源限制"));
    assert!(!groups.contains(&"AI 图片"));

    // 3. Validation rejections (400, zero 500s)
    for (key, bad_val) in [
        ("outbound_allowlist", "0.0.0.0/0"),
        ("outbound_denylist", "::/0"),
        ("login_rate_limit", "0/minute"),
        ("asset_max_file_mb", "99"),
        ("sqlite_data_dir", "/definitely/nonexistent/simmock/sqlite/dir"),
        ("storage_s3_bucket", "Invalid_Bucket"),
        ("ai_default_proxy", "ftp://127.0.0.1:7890"),
    ] {
        let (st, _, _) = send_json(
            &state,
            Method::PUT,
            &format!("/api/system/settings/{key}"),
            Some(&super_jwt),
            Some(json!({ "value": bad_val })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{key}={bad_val} must be 400");
    }

    // Internal S3 secret keys blocked from direct PUT /api/system/settings
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/storage.s3.access_key",
        Some(&super_jwt),
        Some(json!({ "value": "leak-attempt", "is_secret": true })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Env-locked jwt_expires_min rejects UI overwrite
    let env_cfg = ServerConfig::new(
        &db.db_url,
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        1800,
        16,
    )
    .unwrap()
    .with_jwt_ttl_from_env(true);
    let env_state = AppState::new(db.pool.clone(), env_cfg);
    env_state.reload_settings().await.unwrap();
    let (st, _, env_list) = send_json(
        &env_state,
        Method::GET,
        "/api/system/settings",
        Some(&super_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let jwt_item = env_list["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "jwt_expires_min")
        .unwrap();
    assert_eq!(jwt_item["source"], "env");
    assert_eq!(jwt_item["effective"], 30);
    let (st, _, _) = send_json(
        &env_state,
        Method::PUT,
        "/api/system/settings/jwt_expires_min",
        Some(&super_jwt),
        Some(json!({ "value": "60" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 4. Outbound security hot reload (allow_private + allowlist + denylist)
    let upstream_url = format!("http://127.0.0.1:{mock_port}/upstream-ping");
    let parsed_upstream = Url::parse(&upstream_url).unwrap();
    assert!(
        state
            .outbound_policy
            .check_url(&parsed_upstream, &Default::default())
            .await
            .is_err(),
        "private loopback must be blocked initially"
    );

    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/outbound_allow_private",
        Some(&super_jwt),
        Some(json!({ "value": "true" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/outbound_allowlist",
        Some(&super_jwt),
        Some(json!({ "value": format!("127.0.0.1:{mock_port}") })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        state
            .outbound_policy
            .check_url(&parsed_upstream, &Default::default())
            .await
            .is_ok(),
        "loopback port must be allowed after hot reload"
    );

    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/outbound_denylist",
        Some(&super_jwt),
        Some(json!({ "value": format!("127.0.0.1:{mock_port}") })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        state
            .outbound_policy
            .check_url(&parsed_upstream, &Default::default())
            .await
            .is_err(),
        "denylist must override allowlist immediately"
    );
    // Clear denylist so S3 mock tests can use 127.0.0.1:mock_port
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/outbound_denylist",
        Some(&super_jwt),
        Some(json!({ "value": "" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5. Login security: rate limit (429 + Retry-After) + single_session
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/login_rate_limit",
        Some(&super_jwt),
        Some(json!({ "value": "2/minute" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/single_session",
        Some(&super_jwt),
        Some(json!({ "value": "true" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st1, _, login1) = send_json(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob_member", "password": "BobPassword#123" })),
    )
    .await;
    assert_eq!(st1, StatusCode::OK);
    let bob_jwt_1 = login1["access_token"].as_str().unwrap().to_string();

    let (st2, _, login2) = send_json(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob_member", "password": "BobPassword#123" })),
    )
    .await;
    assert_eq!(st2, StatusCode::OK);
    let bob_jwt_2 = login2["access_token"].as_str().unwrap().to_string();

    // First session must be revoked by single_session
    let (st_old, _, _) = send_json(&state, Method::GET, "/api/auth/me", Some(&bob_jwt_1), None).await;
    assert_eq!(st_old, StatusCode::UNAUTHORIZED);
    let (st_new, _, _) = send_json(&state, Method::GET, "/api/auth/me", Some(&bob_jwt_2), None).await;
    assert_eq!(st_new, StatusCode::OK);

    // 3rd login from same IP hits 2/minute limit -> 429 + Retry-After
    let (st3, hdrs3, _) = send_json(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob_member", "password": "BobPassword#123" })),
    )
    .await;
    assert_eq!(st3, StatusCode::TOO_MANY_REQUESTS);
    assert!(hdrs3.get("retry-after").is_some());

    // Restore higher login_rate_limit
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/login_rate_limit",
        Some(&super_jwt),
        Some(json!({ "value": "100/minute" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Create project + write/read tokens + Mock write-step dual gate
    let (st, _, proj_res) = send_json(
        &state,
        Method::POST,
        "/api/projects",
        Some(&super_jwt),
        Some(json!({
            "code": "settings-proj",
            "name": "Settings E2E Project",
            "log_retention_days": 7
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let project_id = Uuid::parse_str(proj_res["project"]["id"].as_str().unwrap()).unwrap();

    let (st, _, _) = send_json(
        &state,
        Method::POST,
        "/api/projects/settings-proj/members",
        Some(&super_jwt),
        Some(json!({ "user_id": bob_id, "role": "member" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, read_tok_res) = send_json(
        &state,
        Method::POST,
        "/api/projects/settings-proj/tokens",
        Some(&super_jwt),
        Some(json!({ "name": "ro", "scopes": "read" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let read_token = read_tok_res["plaintext_token"].as_str().unwrap().to_string();

    let (st, _, write_tok_res) = send_json(
        &state,
        Method::POST,
        "/api/projects/settings-proj/tokens",
        Some(&super_jwt),
        Some(json!({ "name": "rw", "scopes": "write" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let write_token = write_tok_res["plaintext_token"].as_str().unwrap().to_string();

    // Create memory SQLite datasource, write bank_op, API + Example with pre_step
    let (st, _, ds_res) = send_json(
        &state,
        Method::POST,
        "/api/projects/settings-proj/datasources",
        Some(&super_jwt),
        Some(json!({
            "key": "mem_sqlite",
            "name": "Mem SQLite",
            "scope": "local",
            "db_type": "sqlite",
            "database_name": ":memory:"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ds_id = ds_res["datasource"]["id"].as_str().unwrap().to_string();

    let (st, _, _) = send_json(
        &state,
        Method::POST,
        "/api/projects/settings-proj/bank-operations",
        Some(&super_jwt),
        Some(json!({
            "key": "write_tbl",
            "name": "Write Table",
            "op_type": "db_query",
            "datasource_id": ds_id,
            "sql_text": "SELECT 1",
            "is_write": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, create_api_res) = send_json(
        &state,
        Method::POST,
        "/api/projects/settings-proj/apis",
        Some(&super_jwt),
        Some(json!({
            "name": "Write Gate API",
            "protocol": "http",
            "method": "POST",
            "path": "/write-gate",
            "match_type": "exact",
            "pre_steps": [{
                "id": "step_write",
                "kind": "bank_op",
                "operation_key": "write_tbl"
            }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let api_id = create_api_res["api"]["id"].as_str().unwrap().to_string();
    let (st, _, _) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/settings-proj/apis/{api_id}/examples"),
        Some(&super_jwt),
        Some(json!({
            "name": "ok",
            "is_default": true,
            "status_code": 200,
            "response_body": "{\"written\":true}"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Case A: mock_allow_write_steps = false -> 403 even with write token
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/mock/settings-proj/write-gate",
        &[("x-mock-token", &write_token)],
        Bytes::new(),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Enable mock_allow_write_steps = true
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/mock_allow_write_steps",
        Some(&super_jwt),
        Some(json!({ "value": "true" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Case B: anonymous or read token -> still 403
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/mock/settings-proj/write-gate",
        &[],
        Bytes::new(),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/mock/settings-proj/write-gate",
        &[("x-mock-token", &read_token)],
        Bytes::new(),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Case C: write token -> 200
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/mock/settings-proj/write-gate",
        &[("x-mock-token", &write_token)],
        Bytes::new(),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 7. Request log cleanup (expired vs fresh)
    let old_ts = Utc::now() - Duration::days(30);
    let fresh_ts = Utc::now() - Duration::hours(1);
    sqlx::query(
        "INSERT INTO simmock_request_logs (id, project_id, protocol, request_method, request_path, response_status, created_at)
         VALUES ($1, $2, 'http', 'GET', '/old', 200, $3), ($4, $2, 'http', 'GET', '/fresh', 200, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(project_id)
    .bind(old_ts)
    .bind(Uuid::new_v4())
    .bind(fresh_ts)
    .execute(&db.pool)
    .await
    .unwrap();

    let (st, _, cleanup_res) = send_json(
        &state,
        Method::POST,
        "/api/projects/settings-proj/logs/cleanup",
        Some(&super_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cleanup_res["deleted_count"], 1);
    let old_remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_request_logs WHERE project_id = $1 AND request_path = '/old'",
    )
    .bind(project_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let fresh_remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_request_logs WHERE project_id = $1 AND request_path = '/fresh'",
    )
    .bind(project_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(old_remaining, 0);
    assert_eq!(fresh_remaining, 1);

    // 8. S3 credentials + Local avatar + S3 asset + Asset quotas + AI image quotas/cleanup
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/admin/storage-credentials",
        Some(&super_jwt),
        Some(json!({ "access_key": "ONLY_AK", "secret_key": "" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, cred_res) = send_json(
        &state,
        Method::PUT,
        "/api/admin/storage-credentials",
        Some(&super_jwt),
        Some(json!({ "access_key": "AKIA_E2E_KEY", "secret_key": "SECRET_E2E_VAL" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cred_res["has_credentials"], true);

    let (st, _, get_cred_res) = send_json(
        &state,
        Method::GET,
        "/api/admin/storage-credentials",
        Some(&super_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(get_cred_res["has_credentials"], true);
    assert!(!get_cred_res.to_string().contains("SECRET_E2E_VAL"));

    // GET /api/system/settings never leaks internal S3 keys
    let (st, _, set_dump) = send_json(
        &state,
        Method::GET,
        "/api/system/settings",
        Some(&super_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!set_dump.to_string().contains("AKIA_E2E_KEY"));
    assert!(!set_dump.to_string().contains("SECRET_E2E_VAL"));

    // Avatar stored on local disk
    send_json(
        &state,
        Method::PUT,
        "/api/system/settings/avatar_storage_backend",
        Some(&super_jwt),
        Some(json!({ "value": "local" })),
    )
    .await;
    let (st, _, avatar_up) = send_raw(
        &state,
        Method::POST,
        "/api/auth/me/avatar",
        &[("authorization", &format!("Bearer {bob_jwt_2}"))],
        Bytes::from_static(MINIMAL_PNG),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let avatar_json: Value = serde_json::from_slice(&avatar_up).unwrap();
    let avatar_url = avatar_json["avatar_url"].as_str().unwrap();
    let (st, _, avatar_dl) = send_raw(
        &state,
        Method::GET,
        avatar_url,
        &[("authorization", &format!("Bearer {bob_jwt_2}"))],
        Bytes::new(),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(avatar_dl.as_ref(), MINIMAL_PNG);

    // Configure S3 backend + upload/download/delete asset via SigV4 mock S3 server
    for (k, v) in [
        ("asset_storage_backend", "s3"),
        ("storage_s3_endpoint", &format!("http://127.0.0.1:{mock_port}")),
        ("storage_s3_bucket", "simmock-e2e"),
        ("storage_s3_region", "cn-hangzhou"),
        ("storage_s3_path_prefix", "team-a"),
    ] {
        let (st, _, _) = send_json(
            &state,
            Method::PUT,
            &format!("/api/system/settings/{k}"),
            Some(&super_jwt),
            Some(json!({ "value": v })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let payload = b"hello-s3-sigv4-asset-body";
    let (st, _, up_asset_bytes) = send_raw(
        &state,
        Method::POST,
        "/api/projects/settings-proj/assets/upload?filename=demo.txt",
        &[("authorization", &format!("Bearer {super_jwt}"))],
        Bytes::from_static(payload),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let up_asset_json: Value = serde_json::from_slice(&up_asset_bytes).unwrap();
    let asset_id = up_asset_json["asset"]["id"].as_str().unwrap();

    assert_eq!(s3_objects.lock().unwrap().len(), 1);
    assert!(s3_auths
        .lock()
        .unwrap()
        .iter()
        .any(|h| h.contains("AWS4-HMAC-SHA256")));

    let (st, _, dl_bytes) = send_raw(
        &state,
        Method::GET,
        &format!("/api/projects/settings-proj/assets/{asset_id}?download=true"),
        &[("authorization", &format!("Bearer {super_jwt}"))],
        Bytes::new(),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dl_bytes.as_ref(), payload);

    // Delete asset -> physical S3 object is also cleaned up
    let (st, _, _) = send_json(
        &state,
        Method::DELETE,
        &format!("/api/projects/settings-proj/assets/{asset_id}"),
        Some(&super_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s3_objects.lock().unwrap().len(), 0);

    // Test asset_max_file_mb = 1 -> 2 MiB upload returns 413
    send_json(
        &state,
        Method::PUT,
        "/api/system/settings/asset_max_file_mb",
        Some(&super_jwt),
        Some(json!({ "value": "1" })),
    )
    .await;
    send_json(
        &state,
        Method::PUT,
        "/api/system/settings/asset_storage_backend",
        Some(&super_jwt),
        Some(json!({ "value": "local" })),
    )
    .await;
    let two_mib = vec![b'a'; 2 * 1024 * 1024];
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/api/projects/settings-proj/assets/upload?filename=big.bin",
        &[("authorization", &format!("Bearer {super_jwt}"))],
        Bytes::from(two_mib),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // AI image upload on local backend + expiry cleanup
    let (st, _, ai_img_raw) = send_raw(
        &state,
        Method::POST,
        "/api/ai/assistant/images",
        &[("authorization", &format!("Bearer {bob_jwt_2}"))],
        Bytes::from_static(MINIMAL_PNG),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ai_img_json: Value = serde_json::from_slice(&ai_img_raw).unwrap();
    let ai_img_id = Uuid::parse_str(ai_img_json["id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE simmock_ai_images SET expires_at = NOW() - INTERVAL '1 hour' WHERE id = $1")
        .bind(ai_img_id)
        .execute(&db.pool)
        .await
        .unwrap();

    let cleaned = cleanup_expired_ai_images(&state, 50).await.unwrap();
    assert_eq!(cleaned, 1);

    // Asset project quota enforcement & quota summary in GET /assets
    send_json(
        &state,
        Method::PUT,
        "/api/system/settings/asset_max_file_mb",
        Some(&super_jwt),
        Some(json!({ "value": "2" })),
    )
    .await;
    send_json(
        &state,
        Method::PUT,
        "/api/system/settings/asset_quota_mb",
        Some(&super_jwt),
        Some(json!({ "value": "1" })),
    )
    .await;
    let chunk_600k = vec![b'q'; 600 * 1024];
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/api/projects/settings-proj/assets/upload?filename=q1.bin",
        &[("authorization", &format!("Bearer {super_jwt}"))],
        Bytes::from(chunk_600k.clone()),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/api/projects/settings-proj/assets/upload?filename=q2.bin",
        &[("authorization", &format!("Bearer {super_jwt}"))],
        Bytes::from(chunk_600k),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _, assets_list) = send_json(
        &state,
        Method::GET,
        "/api/projects/settings-proj/assets",
        Some(&super_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(assets_list["quota"]["quota_mb"], 1);
    assert_eq!(assets_list["quota"]["max_file_mb"], 2);
    assert!(assets_list["quota"].get("batch_files").is_none());

    // ai_image_enabled = false blocks AI image upload with 403
    let (st, _, _) = send_json(
        &state,
        Method::PUT,
        "/api/system/settings/ai_image_enabled",
        Some(&super_jwt),
        Some(json!({ "value": "false" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_raw(
        &state,
        Method::POST,
        "/api/ai/assistant/images",
        &[("authorization", &format!("Bearer {bob_jwt_2}"))],
        Bytes::from_static(MINIMAL_PNG),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let _ = tokio::fs::remove_dir_all(&temp_storage_dir).await;
    db.cleanup().await;
}
