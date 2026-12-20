use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use simmock_template::DesktopLocalPolicy;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::Service;
use url::Url;
use uuid::Uuid;

use simmock_server::ai::{ai_config_aad, decrypt_ai_api_key};
use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::logging::init_tracing;
use simmock_server::state::AppState;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-ai-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-ai-2026";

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
        let db_name = format!("simmock_e2e_ai_{}", &suffix[..10]);

        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&admin_pool)
            .await
            .expect("create temp E2E database");

        let db_url = replace_db_name(&base_url, &db_name);
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect(&db_url)
            .await
            .expect("connect to temp E2E database");

        run_migrations(&pool)
            .await
            .expect("run migrations on temp E2E database");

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

fn build_local_ai_state(db: &TempPgDb) -> AppState {
    let cfg = ServerConfig::new(
        &db.db_url,
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        16,
    )
    .expect("valid test ServerConfig");
    AppState::with_outbound_policy(db.pool.clone(), cfg, Arc::new(DesktopLocalPolicy::default()))
}

async fn send_bytes(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    extra_headers: &[(&str, &str)],
    payload_bytes: Bytes,
) -> (StatusCode, HeaderMap, Bytes) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }

    let req = builder
        .body(Full::new(payload_bytes))
        .expect("build HTTP request");
    let mut svc = SimMockHttpService::with_peer_addr(
        state.clone(),
        Some(SocketAddr::from(([127, 0, 0, 1], 45454))),
    );
    std::future::poll_fn(|cx| svc.poll_ready(cx))
        .await
        .expect("service ready");
    let resp: Response<Full<Bytes>> = svc.call(req).await.expect("infallible service");
    let status = resp.status();
    let headers = resp.headers().clone();
    let raw_bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes();
    (status, headers, raw_bytes)
}

async fn send_req(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut headers_vec = extra_headers.to_vec();
    let payload_bytes = match body {
        Some(v) => {
            headers_vec.push(("content-type", "application/json"));
            Bytes::from(serde_json::to_vec(&v).expect("serialize request json"))
        }
        None => Bytes::new(),
    };
    let (status, headers, raw_bytes) =
        send_bytes(state, method, uri, token, &headers_vec, payload_bytes).await;
    let json_val: Value =
        serde_json::from_slice(&raw_bytes).expect("response body must be valid JSON");
    (status, headers, json_val)
}

#[derive(Debug, Default)]
struct MockOpenAiCapture {
    last_chat_messages: Option<Value>,
    last_responses_input: Option<Value>,
    call_count: usize,
    force_fail_with_echo: bool,
    scripted_chat_contents: Vec<String>,
    scripted_index: usize,
    chat_requests: Vec<Value>,
}

async fn spawn_mock_openai_server(capture: Arc<Mutex<MockOpenAiCapture>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock OpenAI TCP listener");
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let cap = Arc::clone(&capture);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                while header_end.is_none() {
                    let n = match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                    header_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
                }
                let Some(hend) = header_end else {
                    return;
                };
                let head_str = String::from_utf8_lossy(&buf[..hend]).into_owned();
                let mut content_len = 0usize;
                let mut auth_val = String::new();
                for line in head_str.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse::<usize>().unwrap_or(0);
                        } else if k.trim().eq_ignore_ascii_case("authorization") {
                            auth_val = v.trim().to_string();
                        }
                    }
                }
                let body_start = hend + 4;
                while buf.len() < body_start + content_len {
                    let n = match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                }
                let req_line = head_str.lines().next().unwrap_or("");
                let body_slice = &buf[body_start..(body_start + content_len).min(buf.len())];
                let req_json: Value = serde_json::from_slice(body_slice).unwrap_or(Value::Null);

                let (status_line, resp_body) = {
                    let mut guard = cap.lock().unwrap();
                    guard.call_count += 1;
                    if guard.force_fail_with_echo {
                        (
                            "HTTP/1.1 500 Internal Server Error",
                            json!({ "error": format!("upstream failed for credential {auth_val}") }).to_string(),
                        )
                    } else if req_line.contains("GET /v1/models") {
                        (
                            "HTTP/1.1 200 OK",
                            json!({
                                "data": [
                                    { "id": "gpt-4o-mini" },
                                    { "id": "gpt-4.1" }
                                ]
                            })
                            .to_string(),
                        )
                    } else if req_line.contains("POST /v1/responses") {
                        guard.last_responses_input = req_json.get("input").cloned();
                        (
                            "HTTP/1.1 200 OK",
                            json!({
                                "output_text": "Response from OpenAI Responses API",
                                "usage": { "input_tokens": 120, "output_tokens": 30, "total_tokens": 150 }
                            })
                            .to_string(),
                        )
                    } else {
                        guard.last_chat_messages = req_json.get("messages").cloned();
                        guard.chat_requests.push(req_json.clone());
                        let content = if guard.scripted_index < guard.scripted_chat_contents.len() {
                            let next = guard.scripted_chat_contents[guard.scripted_index].clone();
                            guard.scripted_index += 1;
                            next
                        } else {
                            "Mock assistant answer with verified schema.".to_string()
                        };
                        (
                            "HTTP/1.1 200 OK",
                            json!({
                                "choices": [{
                                    "message": { "role": "assistant", "content": content }
                                }],
                                "usage": { "prompt_tokens": 200, "completion_tokens": 50, "total_tokens": 250 }
                            })
                            .to_string(),
                        )
                    }
                };

                let raw_resp = format!(
                    "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(raw_resp.as_bytes()).await;
            });
        }
    });

    format!("http://{addr}/v1")
}

#[tokio::test]
async fn ai_providers_grants_budget_images_and_sse_chat_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let strict_state = build_strict_state(&db);
    let local_state = build_local_ai_state(&db);
    let pool = db.pool.clone();

    let capture = Arc::new(Mutex::new(MockOpenAiCapture::default()));
    let mock_base_url = spawn_mock_openai_server(Arc::clone(&capture)).await;

    let handle = tokio::spawn(async move {
        // 1. Setup superadmin + normal member user + project + smp_ token
        let (st, _, setup_res) = send_req(
            &local_state,
            Method::POST,
            "/api/auth/setup",
            None,
            &[],
            Some(json!({ "username": "superadmin", "password": "SuperAdmin!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();
        let super_id = setup_res["user"]["id"].as_str().unwrap().to_string();

        let mut user_tokens = HashMap::new();
        let mut user_ids = HashMap::new();
        for (uname, pwd) in [("alice", "AlicePass!2026"), ("bob", "BobPass!2026")] {
            let (st, _, ures) = send_req(
                &local_state,
                Method::POST,
                "/api/users",
                Some(&super_jwt),
                &[],
                Some(json!({ "username": uname, "password": pwd })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            user_ids.insert(uname, ures["user"]["id"].as_str().unwrap().to_string());

            let (st, _, lres) = send_req(
                &local_state,
                Method::POST,
                "/api/auth/login",
                None,
                &[],
                Some(json!({ "username": uname, "password": pwd })),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            user_tokens.insert(uname, lres["access_token"].as_str().unwrap().to_string());
        }
        let alice_jwt = user_tokens["alice"].as_str();
        let bob_jwt = user_tokens["bob"].as_str();
        let alice_id = user_ids["alice"].as_str();

        let (st, _, proj_res) = send_req(
            &local_state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({ "code": "ai-alpha", "name": "AI Alpha" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_id = proj_res["project"]["id"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &local_state,
            Method::POST,
            "/api/projects/ai-alpha/members",
            Some(&super_jwt),
            &[],
            Some(json!({ "user_id": alice_id, "role": "member" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, tok_res) = send_req(
            &local_state,
            Method::POST,
            "/api/projects/ai-alpha/tokens",
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "ci-write", "scopes": "write" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_token = tok_res["plaintext_token"].as_str().unwrap().to_string();

        // 2. Reject `smp_` project token on AI endpoints & reject non-superadmin on `/api/ai/providers`
        let (st, _, _) = send_req(
            &local_state,
            Method::GET,
            "/api/users/me/available-ai-configs",
            Some(&smp_token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _, _) = send_req(
            &local_state,
            Method::GET,
            "/api/ai/providers",
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Fail-closed AI permissions default to all false
        let (st, _, perm_def) = send_req(
            &local_state,
            Method::GET,
            "/api/ai/assistant/permissions",
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            perm_def,
            json!({
                "allow_create": false,
                "allow_update": false,
                "allow_delete": false,
                "allow_datasource_query": false
            })
        );

        // 3. Create System Provider (encrypted with AAD, never exposes plaintext/ciphertext)
        let (st, _, sys_prov) = send_req(
            &local_state,
            Method::POST,
            "/api/ai/providers",
            Some(&super_jwt),
            &[],
            Some(json!({
                "name": "System OpenAI",
                "base_url": mock_base_url,
                "model": "gpt-4o-mini",
                "api_key": "sk-super-secret-system-key-999",
                "api_format": "openai_chat",
                "context_window": 1024,
                "max_tokens": 256,
                "input_price_per_1m": 1.5,
                "output_price_per_1m": 6.0,
                "is_default": true,
                "default_all": false,
                "supports_vision": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let sys_id = sys_prov["id"].as_str().unwrap().to_string();
        assert_eq!(sys_prov["has_key"], true);
        assert!(sys_prov.get("api_key_ciphertext").is_none());
        assert!(!sys_prov.to_string().contains("sk-super-secret"));

        let sys_uuid = Uuid::parse_str(&sys_id).unwrap();
        let stored_ct: String =
            sqlx::query_scalar("SELECT api_key_ciphertext FROM simmock_ai_configs WHERE id = $1")
                .bind(sys_uuid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(stored_ct.starts_with("smenc:"));
        let decrypted = decrypt_ai_api_key(
            TEST_MASTER_KEY,
            sys_uuid,
            "system",
            None,
            &stored_ct,
        )
        .unwrap();
        assert_eq!(decrypted, "sk-super-secret-system-key-999");
        assert_eq!(
            ai_config_aad(sys_uuid, "system", None),
            format!("simmock:ai_config:{sys_uuid}:system:system")
        );

        // 4. SSRF protection under strict policy rejects loopback provider URL
        let (st, _, ssrf_err) = send_req(
            &strict_state,
            Method::POST,
            &format!("/api/ai/providers/{sys_id}/test"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert!(!ssrf_err.to_string().contains("sk-super-secret"));

        // Local policy reaches mock OpenAI server cleanly
        let (st, _, probe_ok) = send_req(
            &local_state,
            Method::POST,
            &format!("/api/ai/providers/{sys_id}/test"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(probe_ok["ok"], true);
        assert_eq!(probe_ok["models"], json!(["gpt-4o-mini", "gpt-4.1"]));

        // 5. Grant candidate listing + grant Alice + Alice user pref toggle
        let (st, _, cands) = send_req(
            &local_state,
            Method::GET,
            &format!("/api/ai/providers/{sys_id}/grant-candidates?project_ref=ai-alpha&granted=false"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(cands["total"], 2);
        let cand_names: Vec<&str> = cands["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap())
            .collect();
        assert!(cand_names.contains(&"alice"));
        assert!(cand_names.contains(&"superadmin"));

        let (st, _, granted) = send_req(
            &local_state,
            Method::POST,
            &format!("/api/ai/providers/{sys_id}/user-grants"),
            Some(&super_jwt),
            &[],
            Some(json!({ "user_ids": [alice_id] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(granted.as_array().unwrap().len(), 1);

        // Bob cannot access non-default_all system provider
        let (st, _, bob_avail) = send_req(
            &local_state,
            Method::GET,
            "/api/users/me/available-ai-configs",
            Some(bob_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(bob_avail.as_array().unwrap().is_empty());

        // Alice toggles pref off -> assistant config becomes unconfigured; toggle back on -> configured
        let (st, _, _) = send_req(
            &local_state,
            Method::PUT,
            &format!("/api/users/me/granted-ai-configs/{sys_id}"),
            Some(alice_jwt),
            &[],
            Some(json!({ "user_enabled": false })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, cfg_off) = send_req(
            &local_state,
            Method::GET,
            "/api/ai/assistant/config?project_ref=ai-alpha",
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(cfg_off["configured"], false);

        let (st, _, _) = send_req(
            &local_state,
            Method::PUT,
            &format!("/api/users/me/granted-ai-configs/{sys_id}"),
            Some(alice_jwt),
            &[],
            Some(json!({ "user_enabled": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 6. Personal config + Responses API + default selection (`default_ai_config_id`)
        let (st, _, pers_cfg) = send_req(
            &local_state,
            Method::POST,
            "/api/users/me/ai-configs",
            Some(alice_jwt),
            &[],
            Some(json!({
                "name": "Alice Responses",
                "base_url": mock_base_url,
                "model": "gpt-4.1",
                "api_key": "sk-alice-personal-key-123",
                "api_format": "openai_responses",
                "supports_vision": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let pers_id = pers_cfg["id"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &local_state,
            Method::PUT,
            "/api/users/me/ai-config",
            Some(alice_jwt),
            &[],
            Some(json!({ "config_id": sys_id })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 7. Image upload validation: reject SVG, accept valid PNG, enforce owner IDOR & nosniff
        let (st, _, _) = send_bytes(
            &local_state,
            Method::POST,
            "/api/ai/assistant/images",
            Some(alice_jwt),
            &[("content-type", "image/svg+xml")],
            Bytes::from_static(b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>"),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15c4";
        let (st, _, img_raw) = send_bytes(
            &local_state,
            Method::POST,
            "/api/ai/assistant/images",
            Some(alice_jwt),
            &[],
            Bytes::from_static(png_bytes),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let img_res: Value = serde_json::from_slice(&img_raw).unwrap();
        assert_eq!(img_res["mime"], "image/png");
        let img_id = img_res["id"].as_str().unwrap().to_string();

        // Bob cannot read or delete Alice's image
        let (st, _, _) = send_bytes(
            &local_state,
            Method::GET,
            &format!("/api/ai/assistant/images/{img_id}"),
            Some(bob_jwt),
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, img_headers, fetched_png) = send_bytes(
            &local_state,
            Method::GET,
            &format!("/api/ai/assistant/images/{img_id}"),
            Some(alice_jwt),
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(img_headers.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(fetched_png.as_ref(), png_bytes);

        // Non-empty proxy_url is explicitly rejected (not silently ignored)
        let (st, _, _) = send_req(
            &local_state,
            Method::POST,
            "/api/users/me/ai-configs",
            Some(alice_jwt),
            &[],
            Some(json!({
                "name": "Bad Proxy",
                "base_url": mock_base_url,
                "model": "gpt-4.1",
                "proxy_url": "http://127.0.0.1:8888"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Non-vision personal config rejects image attachment cleanly WITHOUT creating an orphan conversation
        let (st, _, _) = send_req(
            &local_state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(alice_jwt),
            &[],
            Some(json!({
                "project_ref": "ai-alpha",
                "selected_config_id": pers_id,
                "message": "Inspect this image",
                "image_ids": [img_id]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let orphan_convs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_ai_conversations",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(orphan_convs, 0);

        // 8. Multimodal SSE stream with vision-enabled system config (`sys_id`)
        let body_json = serde_json::to_vec(&json!({
            "project_ref": "ai-alpha",
            "selected_config_id": sys_id,
            "message": "Describe attached PNG schema diagram",
            "image_ids": [img_id],
            "locale": "en"
        }))
        .unwrap();
        let (st, sse_headers, sse_bytes) = send_bytes(
            &local_state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(alice_jwt),
            &[("content-type", "application/json")],
            Bytes::from(body_json),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(sse_headers
            .get(CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream"));
        let sse_text = String::from_utf8(sse_bytes.to_vec()).unwrap();
        assert!(sse_text.contains("event: open"));
        assert!(sse_text.contains("event: delta"));
        assert!(sse_text.contains("event: done"));
        assert!(sse_text.contains("Mock assistant answer with verified schema."));

        // Verify mock OpenAI received `image_url` data URI
        {
            let guard = capture.lock().unwrap();
            let msgs = guard.last_chat_messages.as_ref().unwrap().as_array().unwrap();
            let last_content = &msgs.last().unwrap()["content"];
            assert!(last_content.as_array().unwrap().iter().any(|part| {
                part["type"] == "image_url"
                    && part["image_url"]["url"]
                        .as_str()
                        .unwrap()
                        .starts_with("data:image/png;base64,")
            }));
        }

        // Retrieve conversation id & verify history trimming under tiny context window (`1024`)
        let (st, _, convs) = send_req(
            &local_state,
            Method::GET,
            "/api/ai/assistant/conversations?project_ref=ai-alpha",
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let conv_id = convs[0]["id"].as_str().unwrap().to_string();

        // Insert a large old message directly in DB to force budget trimming
        let conv_uuid = Uuid::parse_str(&conv_id).unwrap();
        sqlx::query(
            "INSERT INTO simmock_ai_messages (id, conversation_id, role, content, created_at)
             VALUES (gen_random_uuid(), $1, 'user', $2, NOW() - INTERVAL '1 hour')",
        )
        .bind(conv_uuid)
        .bind("X".repeat(6000))
        .execute(&pool)
        .await
        .unwrap();

        let trim_req = serde_json::to_vec(&json!({
            "conversation_id": conv_id,
            "selected_config_id": sys_id,
            "message": "Short follow-up after large history"
        }))
        .unwrap();
        let (st, _, trim_sse) = send_bytes(
            &local_state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(alice_jwt),
            &[("content-type", "application/json")],
            Bytes::from(trim_req),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let trim_str = String::from_utf8(trim_sse.to_vec()).unwrap();
        assert!(trim_str.contains("\"trimmed_messages\":1"));

        // 9. Responses API (`pers_id`) & secret scrubbing when upstream returns error
        let resp_req = serde_json::to_vec(&json!({
            "conversation_id": conv_id,
            "selected_config_id": pers_id,
            "message": "Ping responses API"
        }))
        .unwrap();
        let (st, _, resp_sse) = send_bytes(
            &local_state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(alice_jwt),
            &[("content-type", "application/json")],
            Bytes::from(resp_req),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(String::from_utf8(resp_sse.to_vec())
            .unwrap()
            .contains("Response from OpenAI Responses API"));

        {
            capture.lock().unwrap().force_fail_with_echo = true;
        }
        let err_req = serde_json::to_vec(&json!({
            "conversation_id": conv_id,
            "selected_config_id": sys_id,
            "message": "Should scrub secret from upstream error"
        }))
        .unwrap();
        let (st, _, err_sse) = send_bytes(
            &local_state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(alice_jwt),
            &[("content-type", "application/json")],
            Bytes::from(err_req),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let err_str = String::from_utf8(err_sse.to_vec()).unwrap();
        assert!(err_str.contains("event: error"));
        assert!(!err_str.contains("sk-super-secret-system-key-999"));
        assert!(err_str.contains("[REDACTED]"));

        // 10. Usage isolation (project_ref isolates member vs superadmin), image deletion & delete provider
        {
            capture.lock().unwrap().force_fail_with_echo = false;
        }
        let (st, _, _) = send_req(
            &local_state,
            Method::POST,
            &format!("/api/ai/providers/{sys_id}/user-grants"),
            Some(&super_jwt),
            &[],
            Some(json!({ "user_ids": [super_id] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let super_stream_req = serde_json::to_vec(&json!({
            "project_ref": "ai-alpha",
            "selected_config_id": sys_id,
            "message": "Superadmin usage row for project isolation test"
        }))
        .unwrap();
        let (st, _, _) = send_bytes(
            &local_state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(&super_jwt),
            &[("content-type", "application/json")],
            Bytes::from(super_stream_req),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Alice (Member) querying ?project_ref=... sees ONLY her own 650 tokens, NOT superadmin's 250 tokens
        let (st, _, alice_usage) = send_req(
            &local_state,
            Method::GET,
            &format!("/api/ai/usage?project_ref={proj_id}"),
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(alice_usage["summary"]["total_tokens"], 650);
        assert!(alice_usage["summary"]["total_cost_usd"].as_f64().unwrap() > 0.0);

        // Superadmin / project Admin+ sees combined project total (650 + 250 = 900)
        let (st, _, admin_usage) = send_req(
            &local_state,
            Method::GET,
            &format!("/api/ai/usage?project_ref={proj_id}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(admin_usage["summary"]["total_tokens"], 900);

        // Removing Alice from project blocks accessing her existing project-scoped conversation
        let (st, _, _) = send_req(
            &local_state,
            Method::DELETE,
            &format!("/api/projects/ai-alpha/members/{alice_id}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_req(
            &local_state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{conv_id}"),
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let (st, _, _) = send_req(
            &local_state,
            Method::DELETE,
            &format!("/api/ai/assistant/images/{img_id}"),
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let remaining_objs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_storage_objects WHERE storage_key LIKE 'ai_image/%'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining_objs, 0);

        let (st, _, del_pers) = send_req(
            &local_state,
            Method::DELETE,
            &format!("/api/users/me/ai-configs/{pers_id}"),
            Some(alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(del_pers["deleted"], true);

        let (st, _, del_prov) = send_req(
            &local_state,
            Method::DELETE,
            &format!("/api/ai/providers/{sys_id}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(del_prov["deleted"], true);
        assert_eq!(del_prov["revoked_users"], 2);
        assert_eq!(del_prov["was_default"], true);
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("AI providers & assistant E2E test panicked");
}

const USER_MANUAL_ZH: &str = include_str!("../../docs/user-manual.md");
const USER_MANUAL_EN: &str = include_str!("../../docs/user-manual.en.md");

fn parse_sse_events(raw: &Bytes) -> Vec<(String, Value)> {
    let text = String::from_utf8_lossy(raw);
    let mut events = Vec::new();
    for block in text.split("\n\n") {
        let mut name: Option<String> = None;
        let mut data_lines = Vec::new();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("event:") {
                name = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.trim_start().to_string());
            }
        }
        if let (Some(event_name), false) = (name, data_lines.is_empty()) {
            if let Ok(value) = serde_json::from_str::<Value>(&data_lines.join("\n")) {
                events.push((event_name, value));
            }
        }
    }
    events
}

fn done_event(events: &[(String, Value)]) -> Value {
    events
        .iter()
        .rev()
        .find(|(name, _)| name == "done")
        .map(|(_, value)| value.clone())
        .expect("SSE stream must include a done event")
}

fn stream_deltas(events: &[(String, Value)]) -> String {
    events
        .iter()
        .filter(|(name, _)| name == "delta")
        .filter_map(|(_, value)| value.get("delta").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

async fn setup_superadmin_token(state: &AppState) -> String {
    let (st, _, res) = send_req(
        state,
        Method::POST,
        "/api/auth/setup",
        None,
        &[],
        Some(json!({ "username": "superadmin", "password": "SuperAdmin!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    res["access_token"].as_str().unwrap().to_string()
}

async fn create_personal_ai_config(
    state: &AppState,
    token: &str,
    mock_base_url: String,
) -> String {
    let (st, _, res) = send_req(
        state,
        Method::POST,
        "/api/users/me/ai-configs",
        Some(token),
        &[],
        Some(json!({
            "name": "E2E Assistant Config",
            "base_url": mock_base_url,
            "model": "gpt-4o-mini",
            "api_key": "sk-e2e-assistant-key",
            "api_format": "openai_chat",
            "max_tokens": 512,
            "context_window": 8192
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create personal AI config: {res}");
    res["id"].as_str().unwrap().to_string()
}

async fn send_assistant_stream(
    state: &AppState,
    token: &str,
    body: Value,
) -> (StatusCode, Bytes) {
    let (st, _headers, raw) = send_bytes(
        state,
        Method::POST,
        "/api/ai/assistant/stream",
        Some(token),
        &[("content-type", "application/json")],
        Bytes::from(serde_json::to_vec(&body).expect("serialize chat body")),
    )
    .await;
    (st, raw)
}

fn anchor_exists_in_manual(manual: &str, anchor: &str) -> bool {
    manual.contains(&format!("({anchor})")) || manual.contains(&format!("（{anchor}）"))
}

#[tokio::test]
async fn assistant_fast_path_manual_citations_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let capture = Arc::new(Mutex::new(MockOpenAiCapture::default()));
    let mock_base_url = spawn_mock_openai_server(Arc::clone(&capture)).await;

    let handle = tokio::spawn(async move {
        let token = setup_superadmin_token(&state).await;

        // 1. Model-free navigation fast path (no AI config configured).
        let (st, raw) = send_assistant_stream(
            &state,
            &token,
            json!({ "message": "打开审计", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let events = parse_sse_events(&raw);
        assert!(events.iter().any(|(name, _)| name == "open"));
        let done = done_event(&events);
        assert_eq!(done["navigate"], json!({ "route": "audit" }));
        assert_eq!(done["citations"], json!([]));
        assert!(done["ai_config_id"].is_null());
        assert!(done["model"].is_null());
        assert!(done["error"].is_null());
        assert!(done["action"].is_null());
        assert!(stream_deltas(&events).contains("审计"));
        let nav_conv_id = done["conversation_id"].as_str().unwrap().to_string();

        let (st, _, nav_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{nav_conv_id}/messages"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let nav_arr = nav_msgs.as_array().unwrap();
        assert_eq!(nav_arr.len(), 2);
        assert!(nav_arr
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == "打开审计"));
        assert!(nav_arr
            .iter()
            .any(|m| m["role"] == "assistant" && m["meta"]["navigate"]["route"] == "audit"));

        // Navigation commands reject attached images with 400 and create no conversation.
        let (st, _, nav_img_err) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(&token),
            &[],
            Some(json!({
                "message": "打开审计",
                "locale": "zh-CN",
                "image_ids": [Uuid::new_v4()]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert!(nav_img_err
            .to_string()
            .contains("导航指令不支持附带图片"));
        let (st, _, convs_after_nav) = send_req(
            &state,
            Method::GET,
            "/api/ai/assistant/conversations",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(convs_after_nav.as_array().unwrap().len(), 1);

        // 2. Model-free capability overview fast path.
        let (st, raw) = send_assistant_stream(
            &state,
            &token,
            json!({ "message": "你都能帮我做些什么", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let cap_events = parse_sse_events(&raw);
        let cap_done = done_event(&cap_events);
        let cap_text = format!(
            "{}{}",
            stream_deltas(&cap_events),
            cap_done["answer"].as_str().unwrap_or("")
        );
        for expected in [
            "HTTP",
            "GraphQL",
            "SSE",
            "WebSocket",
            "gRPC",
            "手册",
            "日志",
            "工作流",
            "写回",
            "Manual Q&A",
            "Workflow planning",
            "write-back",
        ] {
            assert!(
                cap_text.contains(expected),
                "capability overview must mention {expected}: {cap_text}"
            );
        }
        assert!(cap_done["ai_config_id"].is_null());
        assert!(cap_done["model"].is_null());
        assert!(cap_done["navigate"].is_null());
        assert!(cap_done["action"].is_null());

        // 3. Manual Q&A returns non-empty citations with valid anchors and persists them.
        let config_id = create_personal_ai_config(&state, &token, mock_base_url).await;
        let (st, raw) = send_assistant_stream(
            &state,
            &token,
            json!({
                "message": "前置步骤怎么配",
                "locale": "zh-CN",
                "selected_config_id": config_id
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let qa_events = parse_sse_events(&raw);
        let qa_done = done_event(&qa_events);
        let citations = qa_done["citations"]
            .as_array()
            .expect("done.citations must be an array");
        assert!(!citations.is_empty(), "manual Q&A must return citations");
        let first_anchor = citations[0]["anchor"].as_str().unwrap().to_string();
        for hit in citations {
            let anchor = hit["anchor"].as_str().unwrap();
            assert!(!anchor.is_empty());
            assert!(hit["title"].as_str().is_some_and(|s| !s.is_empty()));
            assert!(anchor_exists_in_manual(USER_MANUAL_ZH, anchor));
        }
        assert!(anchor_exists_in_manual(USER_MANUAL_EN, &first_anchor));
        let qa_conv_id = qa_done["conversation_id"].as_str().unwrap().to_string();
        let (st, _, qa_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{qa_conv_id}/messages"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let last_assistant = qa_msgs
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .expect("assistant message persisted");
        let persisted_citations = last_assistant["meta"]["citations"]
            .as_array()
            .expect("meta.citations must be persisted");
        assert!(!persisted_citations.is_empty());
        assert_eq!(persisted_citations[0]["anchor"], first_anchor.as_str());

        {
            let guard = capture.lock().unwrap();
            let injected = guard.chat_requests.iter().any(|req| {
                req.get("messages")
                    .and_then(Value::as_array)
                    .is_some_and(|msgs| {
                        msgs.iter().any(|m| {
                            m.get("role").and_then(Value::as_str) == Some("system")
                                && m.get("content").and_then(Value::as_str).is_some_and(
                                    |content| {
                                        content.contains("手册检索结果")
                                            && content.contains(&first_anchor)
                                    },
                                )
                        })
                    })
            });
            assert!(
                injected,
                "system prompt must inject top manual sections with anchors"
            );
        }
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("assistant fast path & manual citations E2E test panicked");
}

#[tokio::test]
async fn assistant_template_and_sql_generation_action_cards_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let capture = Arc::new(Mutex::new(MockOpenAiCapture::default()));

    let invalid_template = json!({
        "template": json!([{
            "event": "message",
            "id": "1",
            "delay_ms": 500,
            "data": "hello ${now_iso("
        }])
        .to_string(),
        "explain": "first attempt",
        "syntax_notes": []
    })
    .to_string();
    let valid_template = json!({
        "template": json!([
            {
                "event": "message",
                "id": "1",
                "delay_ms": 100,
                "data": "{\"orderId\":\"${faker.name()}\"}"
            },
            {
                "event": "message",
                "id": "2",
                "delay_ms": 200,
                "data": "{\"status\":\"paid\"}"
            }
        ])
        .to_string(),
        "explain": "生成两帧 SSE 事件流",
        "syntax_notes": ["使用 faker.name() 生成订单名"]
    })
    .to_string();
    let invalid_sql = json!({
        "sql": "DELETE FROM orders",
        "explain": "write query rejected",
        "capture_suggestions": []
    })
    .to_string();
    let valid_sql = json!({
        "sql": "SELECT id, name FROM orders WHERE status = 'paid'",
        "explain": "仅查询已支付订单",
        "capture_suggestions": [
            { "var": "order_id", "path": "$.rows[0].id" },
            { "var": "customer", "path": "$.rows[0].name" }
        ]
    })
    .to_string();
    {
        let mut guard = capture.lock().unwrap();
        guard.scripted_chat_contents = vec![
            invalid_template,
            valid_template,
            invalid_sql,
            valid_sql,
        ];
    }

    let mock_base_url = spawn_mock_openai_server(Arc::clone(&capture)).await;
    let handle = tokio::spawn(async move {
        let token = setup_superadmin_token(&state).await;
        let (st, _, proj_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&token),
            &[],
            Some(json!({ "code": "gen-alpha", "name": "Gen Alpha" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_id = proj_res["project"]["id"].as_str().unwrap().to_string();
        let (st, _, api_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/gen-alpha/apis",
            Some(&token),
            &[],
            Some(json!({
                "name": "Events API",
                "protocol": "sse",
                "method": "GET",
                "path": "/events"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create API: {api_res}");
        let api_id = api_res["api"]["id"].as_str().unwrap().to_string();
        let (st, _, example_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/gen-alpha/apis/{api_id}/examples"),
            Some(&token),
            &[],
            Some(json!({
                "name": "Events Demo",
                "status_code": 200,
                "response_body": "[]",
                "response_format": "json"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let example_id = example_res["example"]["id"].as_str().unwrap().to_string();
        let config_id = create_personal_ai_config(&state, &token, mock_base_url).await;
        let (st, _, conv_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&token),
            &[],
            Some(json!({ "project_ref": "gen-alpha", "title": "Generation" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let conv_id = conv_res["id"].as_str().unwrap().to_string();

        let context = json!({
            "route": "/workbench",
            "project_id": proj_id,
            "api_id": api_id,
            "items": [{
                "client_id": "ctx-1",
                "kind": "api",
                "id": api_id,
                "label": "订单事件流接口"
            }]
        });
        let page_state = json!({
            "kind": "example_editor",
            "page_token": "tok-example-1",
            "project_id": proj_id,
            "api_id": api_id,
            "example_id": example_id,
            "protocol": "sse",
            "method": "GET",
            "path": "/events",
            "response_format": "json",
            "current_body": "[]",
            "selection": { "text": "${faker.name()}" }
        });
        let generation_hint = "示例请求：\n{\"orderId\":\"A-1\"}";

        // 4. Planner generation pre-route.
        let (st, _, plan_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&token),
            &[],
            Some(json!({
                "message": "生成 3 帧带 faker 的 SSE 事件流模板",
                "conversation_id": conv_id,
                "project_ref": "gen-alpha",
                "selected_config_id": config_id,
                "locale": "zh-CN",
                "context": context,
                "page_state": page_state,
                "target_client_id": "ctx-1",
                "target_example_id": example_id
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(plan_res["task"].is_null());
        assert_eq!(plan_res["kind"], "generate");
        assert_eq!(plan_res["generation"]["capability"], "generate_template");
        assert_eq!(plan_res["generation"]["page_kind"], "example_editor");

        let (st, raw) = send_assistant_stream(
            &state,
            &token,
            json!({
                "message": "生成 3 帧带 faker 的 SSE 事件流模板",
                "conversation_id": conv_id,
                "project_ref": "gen-alpha",
                "selected_config_id": config_id,
                "locale": "zh-CN",
                "context": context,
                "page_state": page_state,
                "generation_hint": generation_hint,
                "target_client_id": "ctx-1",
                "target_example_id": example_id
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let template_events = parse_sse_events(&raw);
        let template_done = done_event(&template_events);
        let template_action = &template_done["action"];
        assert_eq!(template_action["kind"], "diff");
        assert_eq!(template_action["capability"], "response_template");
        assert_eq!(template_action["payload_kind"], "response_body");
        assert_eq!(template_action["apply_target"], "example_editor");
        assert_eq!(template_action["page_token"], "tok-example-1");
        assert_eq!(template_action["project_id"], proj_id.as_str());
        assert_eq!(template_action["api_id"], api_id.as_str());
        assert_eq!(template_action["example_id"], example_id.as_str());
        assert_eq!(template_action["before"], "[]");
        assert_eq!(template_action["render_ok"].as_bool(), Some(true));
        assert_eq!(template_action["attempts"], 2);
        assert!(template_action["after"]
            .as_str()
            .unwrap()
            .contains("faker.name()"));
        assert!(!template_action["syntax_notes"].as_array().unwrap().is_empty());
        assert!(template_action["sample_output"].as_str().is_some());
        assert_eq!(template_action["explain"], "生成两帧 SSE 事件流");

        {
            let guard = capture.lock().unwrap();
            let has_prompt = guard.chat_requests.iter().any(|req| {
                req.get("messages")
                    .and_then(Value::as_array)
                    .is_some_and(|msgs| {
                        msgs.iter().any(|message| {
                            message.get("role").and_then(Value::as_str) == Some("system")
                                && message
                                    .get("content")
                                    .and_then(Value::as_str)
                                    .is_some_and(|content| {
                                        content.contains("本次修改尽量只改选中区域")
                                            && content.contains("示例请求")
                                            && content.contains("订单事件流接口")
                                            && content.contains("${faker.name()}")
                                    })
                        })
                    })
            });
            assert!(
                has_prompt,
                "template generation prompt must include selection constraint, generation hint, context labels and page state"
            );
            let has_repair = guard.chat_requests.iter().any(|req| {
                req.get("messages")
                    .and_then(Value::as_array)
                    .is_some_and(|msgs| {
                        msgs.iter().any(|message| {
                            message.get("role").and_then(Value::as_str) == Some("user")
                                && message
                                    .get("content")
                                    .and_then(Value::as_str)
                                    .is_some_and(|content| content.contains("未通过"))
                        })
                    })
            });
            assert!(has_repair, "template generation must feed validation errors back for repair");
        }

        let (st, _, template_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{conv_id}/messages"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let template_assistant = template_msgs
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .expect("template assistant message persisted");
        assert_eq!(template_assistant["meta"]["kind"], "action_card");
        assert!(template_assistant["meta"]["citations"].is_array());
        assert!(template_assistant["meta"].get("action").is_none());
        assert!(template_assistant["meta"].get("after").is_none());

        // 5. SQL generation with permission enabled + capture suggestions -> diff card.
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/ai/assistant/permissions",
            Some(&token),
            &[],
            Some(json!({
                "allow_create": false,
                "allow_update": false,
                "allow_delete": false,
                "allow_datasource_query": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, ds_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/gen-alpha/datasources",
            Some(&token),
            &[],
            Some(json!({
                "key": "demo-db",
                "name": "Demo DB",
                "db_type": "postgres",
                "host": "127.0.0.1",
                "port": 5432,
                "database_name": "demo",
                "username": "tester",
                "password": "pw"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create datasource: {ds_res}");
        let ds_id = ds_res["datasource"]["id"].as_str().unwrap().to_string();
        let (st, _, op_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/gen-alpha/bank-operations",
            Some(&token),
            &[],
            Some(json!({
                "key": "orders-query",
                "name": "订单查询",
                "op_type": "db_query",
                "datasource_id": ds_id,
                "sql_text": "SELECT id FROM orders",
                "timeout_ms": 3000,
                "max_rows": 20,
                "description": "旧查询"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create bank operation: {op_res}");
        let op_id = op_res["operation"]["id"].as_str().unwrap().to_string();
        let (st, _, bank_conv_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&token),
            &[],
            Some(json!({ "project_ref": "gen-alpha", "title": "Bank SQL" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let bank_conv_id = bank_conv_res["id"].as_str().unwrap().to_string();
        let bank_page_state = json!({
            "kind": "bank_op",
            "page_token": "tok-bank-1",
            "project_id": proj_id,
            "operation_id": op_id,
            "datasource_id": ds_id,
            "name": "订单查询",
            "current_sql": "SELECT id FROM orders",
            "readonly": false
        });
        let (st, _, sql_plan_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&token),
            &[],
            Some(json!({
                "message": "生成查询已支付订单的 SQL",
                "conversation_id": bank_conv_id,
                "project_ref": "gen-alpha",
                "selected_config_id": config_id,
                "locale": "zh-CN",
                "page_state": bank_page_state
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(sql_plan_res["task"].is_null());
        assert_eq!(sql_plan_res["kind"], "generate");
        assert_eq!(sql_plan_res["generation"]["capability"], "generate_sql");
        assert_eq!(sql_plan_res["generation"]["page_kind"], "bank_op");
        let (st, raw) = send_assistant_stream(
            &state,
            &token,
            json!({
                "message": "生成查询已支付订单的 SQL",
                "conversation_id": bank_conv_id,
                "project_ref": "gen-alpha",
                "selected_config_id": config_id,
                "locale": "zh-CN",
                "page_state": bank_page_state
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let sql_events = parse_sse_events(&raw);
        let sql_done = done_event(&sql_events);
        let sql_action = &sql_done["action"];
        assert_eq!(sql_action["kind"], "diff");
        assert_eq!(sql_action["capability"], "sql");
        assert_eq!(sql_action["payload_kind"], "sql");
        assert_eq!(sql_action["apply_target"], "bank_op");
        assert_eq!(sql_action["page_token"], "tok-bank-1");
        assert_eq!(sql_action["project_id"], proj_id.as_str());
        assert_eq!(sql_action["operation_id"], op_id.as_str());
        assert_eq!(sql_action["datasource_id"], ds_id.as_str());
        assert_eq!(sql_action["datasource_name"], "Demo DB");
        assert_eq!(sql_action["name"], "订单查询");
        assert_eq!(sql_action["before"], "SELECT id FROM orders");
        assert_eq!(
            sql_action["after"],
            "SELECT id, name FROM orders WHERE status = 'paid'"
        );
        assert_eq!(sql_action["run_ok"].as_bool(), Some(true));
        assert_eq!(sql_action["attempts"], 2);
        assert_eq!(
            sql_action["capture_suggestions"],
            json!([
                { "var": "order_id", "path": "$.rows[0].id" },
                { "var": "customer", "path": "$.rows[0].name" }
            ])
        );
        assert_eq!(sql_action["explain"], "仅查询已支付订单");

        let (st, _, sql_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{bank_conv_id}/messages"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let sql_assistant = sql_msgs
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .expect("sql assistant message persisted");
        assert_eq!(sql_assistant["meta"]["kind"], "action_card");
        assert!(sql_assistant["meta"].get("action").is_none());
        assert!(sql_assistant["meta"].get("after").is_none());

        // 6. SQL generation permission denied when allow_datasource_query=false.
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/ai/assistant/permissions",
            Some(&token),
            &[],
            Some(json!({
                "allow_create": false,
                "allow_update": false,
                "allow_delete": false,
                "allow_datasource_query": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let chat_calls_before_denial = capture.lock().unwrap().chat_requests.len();
        let (st, raw) = send_assistant_stream(
            &state,
            &token,
            json!({
                "message": "生成查询已支付订单的 SQL",
                "conversation_id": bank_conv_id,
                "project_ref": "gen-alpha",
                "selected_config_id": config_id,
                "locale": "zh-CN",
                "page_state": bank_page_state
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let denial_events = parse_sse_events(&raw);
        let denial_done = done_event(&denial_events);
        assert_eq!(
            denial_done["permission_denied"],
            json!(["datasource_query"])
        );
        assert!(denial_done["action"].is_null());
        let denial_text = format!(
            "{}{}",
            stream_deltas(&denial_events),
            denial_done["answer"].as_str().unwrap_or("")
        );
        assert!(
            denial_text.contains("数据源查询") || denial_text.contains("权限"),
            "denial must stream manual guidance: {denial_text}"
        );
        assert_eq!(
            capture.lock().unwrap().chat_requests.len(),
            chat_calls_before_denial,
            "permission denial must not invoke the LLM"
        );
        let (st, _, denial_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{bank_conv_id}/messages"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let denial_assistant = denial_msgs
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .expect("denial assistant message persisted");
        assert_eq!(
            denial_assistant["meta"]["permission_denied"],
            json!(["datasource_query"])
        );
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("assistant generation action cards E2E test panicked");
}

#[derive(Clone)]
struct CallLogSeed {
    project_id: Uuid,
    api_id: Option<Uuid>,
    example_id: Option<Uuid>,
    protocol: &'static str,
    api_name: Option<&'static str>,
    example_name: Option<&'static str>,
    request_method: &'static str,
    request_path: &'static str,
    response_status: i32,
    response_headers: Value,
    match_diagnostics: Value,
    latency_ms: Option<i32>,
    client_ip: Option<&'static str>,
    matched_rule: Option<&'static str>,
    created_at: DateTime<Utc>,
}

#[tokio::test]
async fn assistant_call_log_diagnostics_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let capture = Arc::new(Mutex::new(MockOpenAiCapture::default()));
    let mock_base_url = spawn_mock_openai_server(Arc::clone(&capture)).await;

    let handle = tokio::spawn(async move {
        let (st, _, setup_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/setup",
            None,
            &[],
            Some(json!({ "username": "superadmin", "password": "SuperAdmin!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();

        let (st, _, user_res) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            &[],
            Some(json!({ "username": "alice", "password": "AlicePass!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let alice_id = user_res["user"]["id"].as_str().unwrap().to_string();
        let (st, _, login_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            &[],
            Some(json!({ "username": "alice", "password": "AlicePass!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let alice_jwt = login_res["access_token"].as_str().unwrap().to_string();

        let (st, _, proj_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({ "code": "logs-alpha", "name": "Logs Alpha" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let accessible_project_id = proj_res["project"]["id"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/logs-alpha/members",
            Some(&super_jwt),
            &[],
            Some(json!({ "user_id": alice_id, "role": "member" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, private_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({
                "code": "logs-private",
                "name": "Logs Private",
                "is_public": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let private_project_id = private_res["project"]["id"].as_str().unwrap().to_string();

        let mut api_ids = HashMap::new();
        for (key, payload) in [
            (
                "http",
                json!({ "name": "Orders API", "protocol": "http", "method": "GET", "path": "/orders" }),
            ),
            (
                "sse",
                json!({ "name": "Events API", "protocol": "sse", "method": "GET", "path": "/events/stream" }),
            ),
            (
                "grpc",
                json!({
                    "name": "Orders RPC",
                    "protocol": "grpc",
                    "method": "POST",
                    "path": "orders.OrderService/GetOrder"
                }),
            ),
            (
                "graphql",
                json!({ "name": "GraphQL API", "protocol": "graphql", "method": "POST", "path": "/graphql" }),
            ),
        ] {
            let (st, _, res) = send_req(
                &state,
                Method::POST,
                "/api/projects/logs-alpha/apis",
                Some(&super_jwt),
                &[],
                Some(payload),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED, "create {key} API: {res}");
            api_ids.insert(key, res["api"]["id"].as_str().unwrap().to_string());
        }

        let http_api_uuid = Uuid::parse_str(api_ids.get("http").expect("http API id")).unwrap();
        let sse_api_uuid = Uuid::parse_str(api_ids.get("sse").expect("sse API id")).unwrap();
        let grpc_api_uuid = Uuid::parse_str(api_ids.get("grpc").expect("grpc API id")).unwrap();
        let graphql_api_uuid =
            Uuid::parse_str(api_ids.get("graphql").expect("graphql API id")).unwrap();
        let accessible_project_uuid = Uuid::parse_str(&accessible_project_id).unwrap();
        let private_project_uuid = Uuid::parse_str(&private_project_id).unwrap();

        let (st, _, example_res) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/logs-alpha/apis/{}/examples",
                api_ids.get("http").expect("http API id")
            ),
            Some(&super_jwt),
            &[],
            Some(json!({
                "name": "Unauthorized Example",
                "status_code": 401,
                "response_body": "{\"error\":\"unauthorized\"}",
                "response_format": "json"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create 401 example: {example_res}");
        let example_401_uuid =
            Uuid::parse_str(example_res["example"]["id"].as_str().unwrap()).unwrap();

        let now = Utc::now();
        let current_ts = now - ChronoDuration::hours(2);
        let previous_a_ts = now - ChronoDuration::hours(36);
        let previous_b_ts = now - ChronoDuration::hours(30);
        let base = CallLogSeed {
            project_id: accessible_project_uuid,
            api_id: Some(http_api_uuid),
            example_id: None,
            protocol: "http",
            api_name: Some("Orders API"),
            example_name: None,
            request_method: "GET",
            request_path: "/orders",
            response_status: 200,
            response_headers: json!({}),
            match_diagnostics: json!({ "source": "stub" }),
            latency_ms: None,
            client_ip: None,
            matched_rule: Some("stub"),
            created_at: current_ts,
        };
        let timeout_diag = json!({ "source": "proxy_error", "detail": "upstream.timeout" });
        let connect_diag = json!({ "source": "proxy_error", "detail": "upstream_unavailable" });
        let exec_diag = json!({
            "source": "template_error",
            "detail": "gateway.template_failed"
        });
        let timeout_headers = json!({ "x-mock-fallback": "timeout" });
        let connect_headers = json!({ "x-mock-fallback": "connect_failed" });
        let miss_diag = json!({ "source": "miss" });
        let sse_base = CallLogSeed {
            protocol: "sse",
            api_id: Some(sse_api_uuid),
            api_name: Some("Events API"),
            request_path: "/events/stream",
            ..base.clone()
        };
        let grpc_base = CallLogSeed {
            protocol: "grpc",
            api_id: Some(grpc_api_uuid),
            api_name: Some("Orders RPC"),
            request_method: "POST",
            request_path: "orders.OrderService/GetOrder",
            ..base.clone()
        };
        let graphql_base = CallLogSeed {
            protocol: "graphql",
            api_id: Some(graphql_api_uuid),
            api_name: Some("GraphQL API"),
            request_method: "POST",
            request_path: "/graphql",
            ..base.clone()
        };
        let mut rows = vec![
            CallLogSeed {
                latency_ms: Some(10),
                client_ip: Some("203.0.113.10"),
                ..base.clone()
            },
            CallLogSeed {
                latency_ms: Some(20),
                client_ip: Some("203.0.113.10"),
                ..base.clone()
            },
            CallLogSeed {
                latency_ms: Some(30),
                client_ip: Some("203.0.113.11"),
                ..base.clone()
            },
            CallLogSeed {
                response_status: 504,
                latency_ms: Some(70),
                client_ip: Some("203.0.113.12"),
                matched_rule: Some("proxy_timeout"),
                match_diagnostics: timeout_diag.clone(),
                response_headers: timeout_headers.clone(),
                ..base.clone()
            },
            CallLogSeed {
                response_status: 502,
                latency_ms: Some(80),
                client_ip: Some("203.0.113.12"),
                matched_rule: Some("proxy_error"),
                match_diagnostics: connect_diag.clone(),
                response_headers: connect_headers.clone(),
                ..base.clone()
            },
            CallLogSeed {
                response_status: 401,
                example_id: Some(example_401_uuid),
                latency_ms: Some(90),
                client_ip: Some("203.0.113.10"),
                ..base.clone()
            },
            CallLogSeed {
                api_id: None,
                request_path: "/missing",
                response_status: 404,
                latency_ms: Some(100),
                client_ip: Some("203.0.113.11"),
                matched_rule: Some("miss"),
                match_diagnostics: miss_diag.clone(),
                ..base.clone()
            },
            CallLogSeed {
                response_status: 500,
                latency_ms: Some(110),
                client_ip: Some("203.0.113.12"),
                ..base.clone()
            },
            CallLogSeed {
                response_status: 500,
                latency_ms: Some(120),
                client_ip: Some("203.0.113.10"),
                matched_rule: Some("stub_error"),
                match_diagnostics: exec_diag.clone(),
                ..base.clone()
            },
            CallLogSeed {
                latency_ms: Some(40),
                client_ip: Some("203.0.113.11"),
                ..base.clone()
            },
            CallLogSeed {
                latency_ms: Some(50),
                client_ip: Some("203.0.113.12"),
                ..base.clone()
            },
            CallLogSeed {
                latency_ms: Some(60),
                client_ip: Some("203.0.113.10"),
                ..base.clone()
            },
            CallLogSeed {
                latency_ms: Some(130),
                client_ip: Some("203.0.113.10"),
                ..sse_base.clone()
            },
            CallLogSeed {
                latency_ms: Some(140),
                client_ip: Some("203.0.113.11"),
                ..sse_base.clone()
            },
            CallLogSeed {
                latency_ms: Some(150),
                client_ip: Some("203.0.113.12"),
                ..sse_base.clone()
            },
            CallLogSeed {
                response_status: 504,
                latency_ms: Some(160),
                client_ip: Some("203.0.113.10"),
                matched_rule: Some("proxy_timeout"),
                match_diagnostics: timeout_diag.clone(),
                response_headers: timeout_headers.clone(),
                ..sse_base.clone()
            },
            CallLogSeed {
                latency_ms: Some(170),
                client_ip: Some("203.0.113.11"),
                ..sse_base.clone()
            },
            CallLogSeed {
                latency_ms: Some(180),
                client_ip: Some("203.0.113.12"),
                ..grpc_base.clone()
            },
            CallLogSeed {
                response_status: 502,
                latency_ms: Some(1500),
                client_ip: Some("203.0.113.10"),
                matched_rule: Some("proxy_error"),
                match_diagnostics: connect_diag.clone(),
                response_headers: connect_headers.clone(),
                ..grpc_base.clone()
            },
            CallLogSeed {
                latency_ms: Some(2000),
                client_ip: Some("203.0.113.11"),
                ..grpc_base.clone()
            },
            CallLogSeed {
                latency_ms: None,
                client_ip: Some("203.0.113.10"),
                ..graphql_base.clone()
            },
            CallLogSeed {
                latency_ms: None,
                client_ip: Some("203.0.113.10"),
                ..graphql_base.clone()
            },
            CallLogSeed {
                latency_ms: Some(30),
                client_ip: Some("203.0.113.10"),
                created_at: previous_a_ts,
                ..base.clone()
            },
            CallLogSeed {
                response_status: 503,
                latency_ms: Some(500),
                client_ip: Some("203.0.113.11"),
                created_at: previous_b_ts,
                ..base.clone()
            },
        ];
        for idx in 0..5 {
            rows.push(CallLogSeed {
                project_id: private_project_uuid,
                api_id: None,
                protocol: "http",
                api_name: Some("Private API"),
                request_path: "/private",
                response_status: 500,
                latency_ms: Some(9_999 + idx),
                client_ip: Some("198.51.100.99"),
                ..base.clone()
            });
        }
        for row in rows {
            sqlx::query(
                r#"
                INSERT INTO simmock_request_logs (
                    project_id, api_id, example_id, protocol, api_name, example_name,
                    request_method, request_path, response_status, response_headers,
                    match_diagnostics, latency_ms, delay_ms, total_ms, client_ip, matched_rule, created_at
                )
                VALUES (
                    $1, $2, $3, $4, $5, $6,
                    $7, $8, $9, $10,
                    $11, $12, 0, $13, $14, $15, $16
                )
                "#,
            )
            .bind(row.project_id)
            .bind(row.api_id)
            .bind(row.example_id)
            .bind(row.protocol)
            .bind(row.api_name)
            .bind(row.example_name)
            .bind(row.request_method)
            .bind(row.request_path)
            .bind(row.response_status)
            .bind(&row.response_headers)
            .bind(&row.match_diagnostics)
            .bind(row.latency_ms)
            .bind(row.latency_ms)
            .bind(row.client_ip)
            .bind(row.matched_rule)
            .bind(row.created_at)
            .execute(&state.pool)
            .await
            .expect("seed simmock_request_logs row");
        }

        // 1) Model-free deterministic report with RBAC isolation, exact P95/P99 and comparison.
        let (st, raw) = send_assistant_stream(
            &state,
            &alice_jwt,
            json!({ "message": "帮我排查最近24小时调用日志", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let events = parse_sse_events(&raw);
        assert!(events.iter().any(|(name, _)| name == "open"));
        let done = done_event(&events);
        assert!(done["ai_config_id"].is_null());
        assert!(done["model"].is_null());
        assert_eq!(done["citations"], json!([]));
        assert!(done["navigate"].is_null());
        assert!(done["error"].is_null());
        assert!(done["action"].is_null());
        let report_text = stream_deltas(&events);
        for expected in [
            "总调用量：22",
            "成功率：63.64%",
            "5xx 错误率：27.27%",
            "有效延迟样本数：20",
            "P95 延迟：1500 ms",
            "P99 延迟：2000 ms",
            "最大延迟：2000 ms",
            "相邻窗口对比",
            "上一窗口调用量：2；本窗口调用量：22；变化：+20",
            "调用量倍数：11.00x",
            "上游请求超时（HTTP 504）**（upstream_timeout）：2 次",
            "上游连接失败（HTTP 502）**（upstream_connect_failed）：2 次",
            "示例配置的状态码**（example_configured_status）：1 次",
            "未记录失败规则的状态码**（unrecorded_rule_status）：1 次",
            "未匹配到接口**（unmatched）：1 次",
            "执行失败**（execution_failed）：1 次",
            "慢请求（≥1000ms）**（slow_request）：2 次",
            "不同客户端 IP：3 个",
            "203.0.113.10 — 10 次",
            "X-Forwarded-For",
            "Orders API — 11 次",
        ] {
            assert!(
                report_text.contains(expected),
                "report must contain {expected}; report was:\n{report_text}"
            );
        }
        assert!(report_text.contains("可能是有意配置") || report_text.contains("有意配置"));
        assert!(report_text.contains("未匹配到接口"));
        assert!(!report_text.contains("Logs Private"));
        assert!(!report_text.contains(private_project_id.as_str()));
        assert!(!report_text.contains("198.51.100.99"));
        assert!(!report_text.contains("9999 ms"));
        assert!(!report_text.contains("9998 ms"));
        let log_conv_id = done["conversation_id"].as_str().unwrap().to_string();
        let (st, _, log_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{log_conv_id}/messages"),
            Some(&alice_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let log_msgs_arr = log_msgs.as_array().unwrap();
        assert_eq!(log_msgs_arr.len(), 2);
        let log_assistant = log_msgs_arr
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .expect("assistant report message persisted");
        assert_eq!(log_assistant["meta"]["intent_reason"], "call_log_diagnosis");
        assert!(log_assistant["content"]
            .as_str()
            .unwrap_or("")
            .contains("总调用量：22"));

        // 2) Zero latency samples: P95/P99 must be reported as unable to calculate, never 0.
        let (st, raw) = send_assistant_stream(
            &state,
            &alice_jwt,
            json!({ "message": "最近24小时 graphql 调用日志", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let zero_events = parse_sse_events(&raw);
        let zero_text = stream_deltas(&zero_events);
        assert!(zero_text.contains("总调用量：2"));
        assert!(zero_text.contains("有效延迟样本数：0"));
        assert!(zero_text.contains("P95 延迟：无法计算"));
        assert!(zero_text.contains("P99 延迟：无法计算"));
        assert!(!zero_text.contains("P95 延迟：0 ms"));
        assert!(!zero_text.contains("P99 延迟：0 ms"));

        // 3) Protocol-filtered and status-filtered queries return exact filtered counts.
        let (st, raw) = send_assistant_stream(
            &state,
            &alice_jwt,
            json!({ "message": "最近24小时 sse 接口调用日志", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let sse_text = stream_deltas(&parse_sse_events(&raw));
        assert!(sse_text.contains("总调用量：5"), "sse report: {sse_text}");
        assert!(sse_text.contains("协议 = sse"));
        assert!(sse_text.contains("有效延迟样本数：5"));
        assert!(sse_text.contains("P95 延迟：170 ms"));

        let (st, raw) = send_assistant_stream(
            &state,
            &alice_jwt,
            json!({ "message": "最近24小时 grpc 接口调用日志", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let grpc_text = stream_deltas(&parse_sse_events(&raw));
        assert!(grpc_text.contains("总调用量：3"), "grpc report: {grpc_text}");
        assert!(grpc_text.contains("协议 = grpc"));
        assert!(grpc_text.contains("P95 延迟：2000 ms"));

        let (st, raw) = send_assistant_stream(
            &state,
            &alice_jwt,
            json!({ "message": "最近24小时 504 错误日志", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let status_text = stream_deltas(&parse_sse_events(&raw));
        assert!(
            status_text.contains("总调用量：2"),
            "status report: {status_text}"
        );
        assert!(status_text.contains("状态码 = 504"));
        assert!(status_text.contains("有效延迟样本数：2"));
        assert!(status_text.contains("upstream_timeout）：2 次"));
        assert!(!status_text.contains("upstream_connect_failed"));

        // 4) Model-enabled query injects deterministic report facts into the system prompt.
        let config_id = create_personal_ai_config(&state, &alice_jwt, mock_base_url).await;
        let (st, raw) = send_assistant_stream(
            &state,
            &alice_jwt,
            json!({
                "message": "帮我分析最近24小时调用日志",
                "locale": "zh-CN",
                "selected_config_id": config_id
            }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let model_events = parse_sse_events(&raw);
        let model_done = done_event(&model_events);
        assert_eq!(
            model_done["ai_config_id"].as_str(),
            Some(config_id.as_str())
        );
        assert_eq!(model_done["model"].as_str(), Some("gpt-4o-mini"));
        assert!(model_done["error"].is_null());
        assert!(stream_deltas(&model_events).contains("Mock assistant answer"));

        {
            let guard = capture.lock().unwrap();
            let request = guard
                .chat_requests
                .last()
                .expect("model-enabled log query must call provider");
            let messages = request["messages"]
                .as_array()
                .expect("provider request has messages");
            let system_content = messages
                .iter()
                .find(|m| m["role"] == "system")
                .and_then(|m| m["content"].as_str())
                .unwrap_or("");
            for expected in [
                "调用日志确定性诊断报告",
                "禁止编造",
                "latency_sample_count = 0",
                "504",
                "502",
                "示例配置的状态码",
                "总调用量：22",
                "P95 延迟：1500 ms",
                "P99 延迟：2000 ms",
                "有效延迟样本数：20",
                "相邻窗口对比",
                "上一窗口调用量：2",
            ] {
                assert!(
                    system_content.contains(expected),
                    "system prompt must contain {expected}; prompt was:\n{system_content}"
                );
            }
            assert!(!system_content.contains(private_project_id.as_str()));
        }

        // 5) Example-configured 504 (example_id IS NOT NULL, no upstream fallback/error rule) must
        //    classify as `example_configured_status`, never `upstream_timeout`.
        let (st, _, ex504_res) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/logs-alpha/apis/{}/examples",
                api_ids.get("graphql").expect("graphql API id")
            ),
            Some(&super_jwt),
            &[],
            Some(json!({
                "name": "Example 504",
                "status_code": 504,
                "response_body": "{\"error\":\"configured gateway timeout\"}",
                "response_format": "json"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create 504 example: {ex504_res}");
        let example_504_uuid =
            Uuid::parse_str(ex504_res["example"]["id"].as_str().unwrap()).unwrap();
        sqlx::query(
            r#"
            INSERT INTO simmock_request_logs (
                project_id, api_id, example_id, protocol, api_name, example_name,
                request_method, request_path, response_status, response_headers,
                match_diagnostics, latency_ms, delay_ms, total_ms, client_ip, matched_rule, created_at
            )
            VALUES (
                $1, $2, $3, 'graphql', 'GraphQL API', 'Example 504',
                'POST', '/graphql', 504, '{}'::jsonb,
                '{"source":"stub"}'::jsonb, 15, 0, 15, '203.0.113.10', 'stub', $4
            )
            "#,
        )
        .bind(accessible_project_uuid)
        .bind(graphql_api_uuid)
        .bind(example_504_uuid)
        .bind(current_ts)
        .execute(&state.pool)
        .await
        .expect("seed example-configured 504 row");

        let (st, raw) = send_assistant_stream(
            &state,
            &alice_jwt,
            json!({ "message": "最近24小时 graphql 504 错误日志", "locale": "zh-CN" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let ex504_events = parse_sse_events(&raw);
        assert!(done_event(&ex504_events)["error"].is_null());
        {
            let guard = capture.lock().unwrap();
            let request = guard
                .chat_requests
                .last()
                .expect("step 5 log query must call provider");
            let system_content = request["messages"]
                .as_array()
                .expect("provider request has messages")
                .iter()
                .find(|m| m["role"] == "system")
                .and_then(|m| m["content"].as_str())
                .unwrap_or("");
            let report_idx = system_content
                .find("调用日志确定性诊断报告")
                .expect("deterministic report header present in system prompt");
            let report_slice = &system_content[report_idx..];
            assert!(
                report_slice.contains("示例配置的状态码**（example_configured_status）：1 次"),
                "example-configured 504 must classify under example_configured_status:\n{report_slice}"
            );
            assert!(
                !report_slice.contains("upstream_timeout"),
                "example-configured 504 must NOT misclassify as upstream_timeout:\n{report_slice}"
            );
        }
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("assistant call-log diagnostics E2E test panicked");
}


#[tokio::test]
async fn ai_provider_default_field_aliases_update_and_clear_max_tokens_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_strict_state(&db);
    let super_jwt = setup_superadmin_token(&state).await;

    let (st, _, created) = send_req(
        &state,
        Method::POST,
        "/api/ai/providers",
        Some(&super_jwt),
        &[],
        Some(json!({
            "name": "Alias Timeout Provider",
            "base_url": "http://127.0.0.1:9/v1",
            "model": "gpt-4o-mini",
            "api_key": "sk-alias-timeout-key",
            "api_format": "openai_chat",
            "default_timeout_s": 600,
            "default_max_tokens": 8192
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create provider: {created}");
    let provider_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["default_timeout_s"], 600);
    assert_eq!(created["timeout_s"], 600);
    assert_eq!(created["default_max_tokens"], 8192);
    assert_eq!(created["max_tokens"], 8192);
    assert_eq!(created["has_hosted_key"], true);
    assert_eq!(created["has_key"], true);

    let (st, _, updated) = send_req(
        &state,
        Method::PUT,
        &format!("/api/ai/providers/{provider_id}"),
        Some(&super_jwt),
        &[],
        Some(json!({
            "default_max_tokens": null,
            "default_timeout_s": 540
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "update provider: {updated}");
    assert_eq!(updated["default_timeout_s"], 540);
    assert_eq!(updated["timeout_s"], 540);
    assert!(updated["default_max_tokens"].is_null(), "default_max_tokens must clear to null: {updated}");
    assert!(updated["max_tokens"].is_null(), "max_tokens must clear to null: {updated}");
    assert_eq!(updated["has_hosted_key"], true);

    let (st, _, listed) = send_req(
        &state,
        Method::GET,
        "/api/ai/providers",
        Some(&super_jwt),
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let row = listed
        .as_array()
        .expect("provider list array")
        .iter()
        .find(|item| item["id"] == provider_id.as_str())
        .expect("created provider present in list");
    assert_eq!(row["default_timeout_s"], 540);
    assert_eq!(row["timeout_s"], 540);
    assert!(row["default_max_tokens"].is_null());
    assert!(row["max_tokens"].is_null());
    assert_eq!(row["has_hosted_key"], true);

    db.cleanup().await;
}

#[tokio::test]
async fn llms_txt_endpoints_serve_universal_guides_and_enforce_whitelist_and_toggle() {
    let db = TempPgDb::create().await;
    let state = build_strict_state(&db);

    let (st, headers, body) = send_bytes(&state, Method::GET, "/llms.txt", None, &[], Bytes::new()).await;
    assert_eq!(st, StatusCode::OK);
    let content_type = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        content_type.starts_with("text/markdown"),
        "expected text/markdown content-type, got {content_type}"
    );
    let llms_txt = String::from_utf8(body.to_vec()).expect("utf8 llms.txt");
    assert!(llms_txt.contains("/llms-full.txt"));
    assert!(llms_txt.contains("/llms/guides/protocol-grpc.md"));
    assert!(!llms_txt.contains("log-diagnosis"));
    assert!(!llms_txt.contains("workflow.manual_checkpoint"));

    let (st, _, full_bytes) =
        send_bytes(&state, Method::GET, "/llms-full.txt", None, &[], Bytes::new()).await;
    assert_eq!(st, StatusCode::OK);
    let full_txt = String::from_utf8(full_bytes.to_vec()).expect("utf8 llms-full.txt");
    assert!(full_txt.contains("now_iso"));
    assert!(full_txt.contains("zh_CN"));
    assert!(full_txt.contains("sse_events"));
    assert!(full_txt.contains("ws_rules"));
    assert!(full_txt.contains("grpc_spec"));
    assert!(!full_txt.contains("workflow.manual_checkpoint"));
    assert!(!full_txt.contains("create_bank_operation"));

    let (st, _, grpc_bytes) = send_bytes(
        &state,
        Method::GET,
        "/llms/guides/protocol-grpc.md",
        None,
        &[],
        Bytes::new(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let grpc_md = String::from_utf8(grpc_bytes.to_vec()).expect("utf8 grpc card");
    assert!(grpc_md.contains("proto_asset_key"));

    for blocked in [
        "/llms/guides/log-diagnosis.md",
        "/llms/guides/workflow-orchestration.md",
        "/llms/guides/data-bank-and-steps.md",
        "/llms/guides/user-manual.md",
        "/llms/guides/unknown.md",
    ] {
        let (st, _, _) = send_bytes(&state, Method::GET, blocked, None, &[], Bytes::new()).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{blocked} must return 404");
    }
    let (st, _, _) = send_bytes(
        &state,
        Method::GET,
        "/llms/guides/..%2Fuser-manual.md",
        None,
        &[],
        Bytes::new(),
    )
    .await;
    assert!(
        matches!(st, StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND),
        "encoded path traversal must be rejected (400/404), got {st}"
    );

    let disabled_cfg = ServerConfig::new(
        &db.db_url,
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        16,
    )
    .expect("valid test ServerConfig")
    .with_public_llms_txt(false);
    let disabled_state = AppState::new(db.pool.clone(), disabled_cfg);
    for endpoint in ["/llms.txt", "/llms-full.txt", "/llms/guides/protocol-grpc.md"] {
        let (st, _, _) =
            send_bytes(&disabled_state, Method::GET, endpoint, None, &[], Bytes::new()).await;
        assert_eq!(
            st, StatusCode::NOT_FOUND,
            "{endpoint} must return 404 when public_llms_txt is disabled"
        );
    }

    db.cleanup().await;
}
