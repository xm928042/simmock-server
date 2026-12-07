use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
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
                        (
                            "HTTP/1.1 200 OK",
                            json!({
                                "choices": [{
                                    "message": { "role": "assistant", "content": "Mock assistant answer with verified schema." }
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
        assert_eq!(st, StatusCode::FORBIDDEN);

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
