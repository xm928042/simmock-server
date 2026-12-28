use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use serde_json::{json, Value};
use simmock_template::{IpCidr, ServerStrictPolicy};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tokio::net::TcpListener;
use tower::Service;
use url::Url;
use uuid::Uuid;

use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::logging::init_tracing;
use simmock_server::state::AppState;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-data-bank-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-bank-2026";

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
    parsed_url: Url,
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
        let db_name = format!("simmock_e2e_bank_{}", &suffix[..10]);

        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&admin_pool)
            .await
            .expect("create temp E2E database");

        let db_url = replace_db_name(&base_url, &db_name);
        let parsed_url = Url::parse(&db_url).expect("valid temp db url");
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
            parsed_url,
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

async fn send_req(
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

    let req = builder
        .body(Full::new(payload_bytes))
        .expect("build HTTP request");
    let mut svc = SimMockHttpService::with_peer_addr(
        state.clone(),
        Some(SocketAddr::from(([127, 0, 0, 1], 42424))),
    );
    std::future::poll_fn(|cx| svc.poll_ready(cx))
        .await
        .expect("service ready");
    let resp: Response<Full<Bytes>> = svc.call(req).await.expect("infallible service");
    let status = resp.status();
    let raw_bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes();
    let json_val: Value =
        serde_json::from_slice(&raw_bytes).expect("response body must be valid JSON");
    (status, json_val)
}

#[derive(Debug, Clone)]
struct RecordedHttpRequest {
    path: String,
    query: String,
    authorization: String,
    x_api_token: String,
}

async fn spawn_echo_http_server(
) -> (
    u16,
    Arc<Mutex<Vec<RecordedHttpRequest>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local echo server");
    let port = listener.local_addr().expect("local addr").port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);

    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let rec_conn = Arc::clone(&recorded_clone);
            tokio::spawn(async move {
                let io = TokioIo::new(stream);
                let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                    let rec_req = Arc::clone(&rec_conn);
                    async move {
                        let (parts, body) = req.into_parts();
                        let path = parts.uri.path().to_string();
                        let query = parts.uri.query().unwrap_or_default().to_string();
                        let authorization = parts
                            .headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_string();
                        let received_token = parts
                            .headers
                            .get("x-api-token")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_string();
                        if let Ok(mut guard) = rec_req.lock() {
                            guard.push(RecordedHttpRequest {
                                path: path.clone(),
                                query: query.clone(),
                                authorization: authorization.clone(),
                                x_api_token: received_token.clone(),
                            });
                        }
                        let raw_body = body
                            .collect()
                            .await
                            .map(|c| c.to_bytes())
                            .unwrap_or_default();
                        let body_json: Value =
                            serde_json::from_slice(&raw_body).unwrap_or(Value::Null);

                        let payload = json!({
                            "ok": true,
                            "method": parts.method.as_str(),
                            "path": path,
                            "query": query,
                            "received_auth": authorization,
                            "received_header": received_token,
                            "echo_body": body_json
                        });
                        let bytes = serde_json::to_vec(&payload).unwrap_or_default();
                        let mut resp = Response::new(Full::new(Bytes::from(bytes)));
                        resp.headers_mut().insert(
                            CONTENT_TYPE,
                            http::HeaderValue::from_static("application/json"),
                        );
                        Ok::<_, Infallible>(resp)
                    }
                });
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection(io, svc)
                    .await;
            });
        }
    });

    (port, recorded, handle)
}

#[tokio::test]
async fn data_bank_presets_grants_ssrf_sql_sqlite_variables_and_http_e2e() {
    init_tracing();

    let db = TempPgDb::create().await;
    let strict_state = build_strict_state(&db);
    let test_state = build_loopback_allowed_state(&db);
    let pool = db.pool.clone();

    let pg_host = db
        .parsed_url
        .host_str()
        .unwrap_or("127.0.0.1")
        .to_string();
    let pg_port = db.parsed_url.port_or_known_default().unwrap_or(5432);
    let pg_user = db.parsed_url.username().to_string();
    let pg_pass = db.parsed_url.password().unwrap_or("").to_string();
    let pg_db_name = db.db_name.clone();

    let (echo_port, recorded_http_reqs, echo_handle) = spawn_echo_http_server().await;

    let test_res = tokio::spawn(async move {
        // ====================================================================
        // 1. Setup super_admin, project owner (bob), member (alice), and tokens
        // ====================================================================
        let (st, setup_body) = send_req(
            &strict_state,
            Method::POST,
            "/api/auth/setup",
            None,
            Some(json!({
                "username": "rootadmin",
                "password": "RootPassword!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_token = setup_body["access_token"]
            .as_str()
            .expect("super_admin access_token")
            .to_string();

        let (st, bob_body) = send_req(
            &strict_state,
            Method::POST,
            "/api/users",
            Some(&super_token),
            Some(json!({
                "username": "bob",
                "password": "BobPassword!2026",
                "is_super_admin": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let bob_id = bob_body["user"]["id"].as_str().unwrap().to_string();

        let (st, alice_body) = send_req(
            &strict_state,
            Method::POST,
            "/api/users",
            Some(&super_token),
            Some(json!({
                "username": "alice",
                "password": "AlicePassword!2026",
                "is_super_admin": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let alice_id = alice_body["user"]["id"].as_str().unwrap().to_string();

        let (st, bob_login) = send_req(
            &strict_state,
            Method::POST,
            "/api/auth/login",
            None,
            Some(json!({ "username": "bob", "password": "BobPassword!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let bob_token = bob_login["access_token"].as_str().unwrap().to_string();

        let (st, alice_login) = send_req(
            &strict_state,
            Method::POST,
            "/api/auth/login",
            None,
            Some(json!({ "username": "alice", "password": "AlicePassword!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let alice_token = alice_login["access_token"].as_str().unwrap().to_string();

        let (st, proj_body) = send_req(
            &strict_state,
            Method::POST,
            "/api/projects",
            Some(&bob_token),
            Some(json!({
                "code": "bank-demo",
                "name": "Bank Demo Project"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let project_id = Uuid::parse_str(proj_body["project"]["id"].as_str().unwrap()).unwrap();

        let (st, _) = send_req(
            &strict_state,
            Method::POST,
            "/api/projects/bank-demo/members",
            Some(&bob_token),
            Some(json!({
                "user_id": alice_id,
                "role": "member"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, read_tok_body) = send_req(
            &strict_state,
            Method::POST,
            "/api/projects/bank-demo/tokens",
            Some(&bob_token),
            Some(json!({ "name": "ci-read", "scopes": "read" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_read = read_tok_body["plaintext_token"].as_str().unwrap().to_string();

        let (st, write_tok_body) = send_req(
            &strict_state,
            Method::POST,
            "/api/projects/bank-demo/tokens",
            Some(&bob_token),
            Some(json!({ "name": "ci-write", "scopes": "write" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_write = write_tok_body["plaintext_token"]
            .as_str()
            .unwrap()
            .to_string();

        // ====================================================================
        // 2. Preset RBAC: super_admin only; normal user & smp_ get 403
        // ====================================================================
        for tok in [&bob_token, &alice_token, &smp_read, &smp_write] {
            let (st, err) = send_req(
                &strict_state,
                Method::GET,
                "/api/datasource-presets",
                Some(tok),
                None,
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
            assert_eq!(err["error"]["code"], "server.forbidden");

            let (st, _) = send_req(
                &strict_state,
                Method::POST,
                "/api/datasource-presets",
                Some(tok),
                Some(json!({ "name": "forbidden-preset", "db_type": "postgres", "host": "8.8.8.8" })),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
        }

        // super_admin creates real PG preset
        let (st, preset_body) = send_req(
            &strict_state,
            Method::POST,
            "/api/datasource-presets",
            Some(&super_token),
            Some(json!({
                "name": "Shared PG Test",
                "db_type": "postgres",
                "host": pg_host,
                "port": pg_port,
                "database_name": pg_db_name,
                "username": pg_user,
                "password": pg_pass,
                "remark": "shared test pg"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let preset_id = preset_body["preset"]["id"].as_str().unwrap().to_string();
        assert_eq!(preset_body["preset"]["has_secret"], true);
        assert!(preset_body["preset"].get("secrets_ciphertext").is_none());
        assert!(preset_body["preset"].get("password").is_none());

        // Duplicate preset name -> 409 Conflict
        let (st, _) = send_req(
            &strict_state,
            Method::POST,
            "/api/datasource-presets",
            Some(&super_token),
            Some(json!({
                "name": "Shared PG Test",
                "db_type": "postgres",
                "host": "8.8.8.8",
                "port": 5432
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Verify stored DB row uses smenc: and never plaintext
        let stored_ct: Option<String> = sqlx::query_scalar(
            "SELECT secrets_ciphertext FROM simmock_datasource_presets WHERE id = $1",
        )
        .bind(Uuid::parse_str(&preset_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        let ct_str = stored_ct.expect("preset ciphertext must exist");
        assert!(ct_str.starts_with("smenc:"));
        assert!(!ct_str.contains(&pg_pass));

        // Preset /test blocked under production strict AppState::new (127.0.0.1 SSRF)
        let (st, ssrf_body) = send_req(
            &strict_state,
            Method::POST,
            &format!("/api/datasource-presets/{preset_id}/test"),
            Some(&super_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(ssrf_body["error"]["code"], "outbound.ssrf_blocked");

        // Preset /test succeeds under test_state (127.0.0.1/32 allowed)
        let (st, test_rep) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/datasource-presets/{preset_id}/test"),
            Some(&super_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(test_rep["ok"], true);
        assert_eq!(test_rep["db_type"], "postgres");

        let (st, fetched_preset) = send_req(
            &test_state,
            Method::GET,
            &format!("/api/datasource-presets/{preset_id}"),
            Some(&super_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(fetched_preset["preset"]["last_test_ok"], true);
        assert!(fetched_preset["preset"]["last_test_at"].is_string());

        // ====================================================================
        // 3. Preset Grant -> Project Redacted Placeholder & Read-Only Protection
        // ====================================================================
        let (st, grant_body) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/datasource-presets/{preset_id}/grants"),
            Some(&super_token),
            Some(json!({ "project_ref": "bank-demo" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let placeholder_ds_id = grant_body["datasource_id"].as_str().unwrap().to_string();

        let (st, grants_list) = send_req(
            &test_state,
            Method::GET,
            &format!("/api/datasource-presets/{preset_id}/grants"),
            Some(&super_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(grants_list["items"].as_array().unwrap().len(), 1);
        assert_eq!(grants_list["items"][0]["project_code"], "bank-demo");

        // Verify project datasource list exposes strictly redacted placeholder
        let (st, ds_list) = send_req(
            &test_state,
            Method::GET,
            "/api/projects/bank-demo/datasources",
            Some(&alice_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let items = ds_list["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        let ph = &items[0];
        assert_eq!(ph["id"], placeholder_ds_id);
        assert_eq!(ph["managed_by_server"], true);
        assert_eq!(ph["host"], "<server-managed>");
        assert!(ph["port"].is_null());
        assert_eq!(ph["username"], "");
        assert_eq!(ph["database_name"], "<server-managed>");
        assert_eq!(ph["has_secret"], true);
        assert!(ph.get("secrets_ciphertext").is_none());

        // Project PATCH/DELETE on server-managed preset row -> 403 Forbidden
        let (st, ro_err) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}"),
            Some(&bob_token),
            Some(json!({ "name": "Hacked" })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(ro_err["error"]["code"], "server.preset_datasource_readonly");

        let (st, del_ro_err) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(
            del_ro_err["error"]["code"],
            "server.preset_datasource_readonly"
        );

        // Preset PATCH syncs name while keeping placeholder redacted
        let (st, _) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/datasource-presets/{preset_id}"),
            Some(&super_token),
            Some(json!({ "name": "Shared PG Renamed" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, ds_one) = send_req(
            &test_state,
            Method::GET,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}"),
            Some(&alice_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ds_one["datasource"]["name"], "Shared PG Renamed");
        assert_eq!(ds_one["datasource"]["host"], "<server-managed>");

        // ====================================================================
        // 4. Preset User Grants & Execution Authorization
        // ====================================================================
        // Member alice without user-grant gets 403 on /test
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/test"),
            Some(&alice_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Create a db_query bank operation bound to the preset placeholder
        let (st, preset_op_body) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "preset_ping_select",
                "name": "Preset Ping Select",
                "op_type": "db_query",
                "datasource_id": placeholder_ds_id,
                "sql_text": "SELECT 42 AS answer",
                "capture_rules": [{ "var": "ans", "path": "$.rows[0].answer" }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let preset_op_id = preset_op_body["operation"]["id"].as_str().unwrap().to_string();

        // P0-4: Server preset datasource strictly forbids is_write=true creation & PATCH escalation
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "preset_write_forbidden",
                "name": "Preset Write Forbidden",
                "op_type": "db_query",
                "datasource_id": placeholder_ds_id,
                "sql_text": "SELECT 1",
                "is_write": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/bank-operations/{preset_op_id}"),
            Some(&bob_token),
            Some(json!({ "is_write": true })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // P1-3: Preview http_call restricts unsafe methods (POST/PUT/DELETE/PATCH -> 400)
        // and records `bank_operation.preview` audit log on valid GET preview.
        let echo_url = format!("http://127.0.0.1:{echo_port}/preview-check");
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations/preview",
            Some(&bob_token),
            Some(json!({
                "op_type": "http_call",
                "http_method": "POST",
                "http_url": &echo_url,
                "http_body": { "x": 1 }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, preview_ok) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations/preview",
            Some(&bob_token),
            Some(json!({
                "op_type": "http_call",
                "op_name": "safe-preview-get",
                "http_method": "GET",
                "http_url": &echo_url
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "safe GET preview failed: {preview_ok}");

        let preview_audit_cnt: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_audit_logs WHERE project_id = $1 AND action = 'bank_operation.preview'",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(preview_audit_cnt >= 1, "bank preview must record audit log");

        // Member alice without user-grant gets 403 on /execute
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{preset_op_id}/execute"),
            Some(&alice_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Error redaction check: under strict_state, project /test on preset MUST NOT leak host/port/password
        let (st, strict_preset_err) = send_req(
            &strict_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/test"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let strict_err_str = strict_preset_err.to_string();
        assert!(!strict_err_str.contains(&pg_host));
        assert!(!strict_err_str.contains(&pg_pass));

        // smp_ tokens & member alice cannot manage user-grants (403)
        for tok in [&smp_write, &smp_read, &alice_token] {
            let (st, _) = send_req(
                &test_state,
                Method::POST,
                &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/user-grants"),
                Some(tok),
                Some(json!({ "user_id": alice_id })),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
        }

        // Admin bob grants alice access -> alice can /test and /execute
        let (st, ug_body) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/user-grants"),
            Some(&bob_token),
            Some(json!({ "user_id": alice_id })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(ug_body["user_grant"]["username"], "alice");

        // P1-2: Authorized user previewing read-only SQL rejects dangerous functions,
        // system catalogs, and write statements (400 / 403 -> never 200).
        for bad_sql in [
            "SELECT pg_sleep(1)",
            "SELECT * FROM information_schema.tables LIMIT 1",
            "SELECT * FROM pg_catalog.pg_tables LIMIT 1",
            "SELECT set_config('work_mem', '4MB', false)",
            "SELECT pg_terminate_backend(1)",
        ] {
            let (st, err) = send_req(
                &test_state,
                Method::POST,
                "/api/projects/bank-demo/bank-operations/preview",
                Some(&alice_token),
                Some(json!({
                    "op_type": "db_query",
                    "datasource_id": placeholder_ds_id,
                    "sql_text": bad_sql
                })),
            )
            .await;
            assert_eq!(
                st, StatusCode::FORBIDDEN,
                "dangerous read-only SQL `{bad_sql}` must return 403 runner.write_not_allowed: {err}"
            );
            assert_eq!(err["error"]["code"], "runner.write_not_allowed");
        }

        let (st, ug_list) = send_req(
            &test_state,
            Method::GET,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/user-grants"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ug_list["items"].as_array().unwrap().len(), 1);

        let (st, alice_test_ok) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/test"),
            Some(&alice_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(alice_test_ok["ok"], true);

        let (st, alice_exec_ok) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{preset_op_id}/execute"),
            Some(&alice_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(alice_exec_ok["captured_vars"]["ans"], 42);

        // smp_ read token denied (403); smp_ write token allowed (200)
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{preset_op_id}/execute"),
            Some(&smp_read),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, write_exec_ok) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{preset_op_id}/execute"),
            Some(&smp_write),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(write_exec_ok["captured_vars"]["ans"], 42);

        // If the write token's creator is demoted from Admin to Member without a user grant, preset access is denied (403)
        // Create an extra user `carol` as admin, issue a write token as carol, then demote carol to member
        let (st, carol_body) = send_req(
            &test_state,
            Method::POST,
            "/api/users",
            Some(&super_token),
            Some(json!({
                "username": "carol",
                "password": "CarolPassword!2026",
                "is_super_admin": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let carol_id = carol_body["user"]["id"].as_str().unwrap().to_string();

        let (st, _) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/members",
            Some(&bob_token),
            Some(json!({ "user_id": carol_id, "role": "admin" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, carol_login) = send_req(
            &test_state,
            Method::POST,
            "/api/auth/login",
            None,
            Some(json!({ "username": "carol", "password": "CarolPassword!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let carol_jwt = carol_login["access_token"].as_str().unwrap().to_string();

        let (st, carol_tok_res) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/tokens",
            Some(&carol_jwt),
            Some(json!({ "name": "carol-ci", "scopes": "write" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let carol_smp_write = carol_tok_res["plaintext_token"]
            .as_str()
            .unwrap()
            .to_string();

        // Works while carol is admin
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/test"),
            Some(&carol_smp_write),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Demote carol to member (no user grant) -> token rejected 403
        let (st, _) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/members/{carol_id}"),
            Some(&bob_token),
            Some(json!({ "role": "member" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/test"),
            Some(&carol_smp_write),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Grant carol user access, then disable carol -> still rejected 403
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/user-grants"),
            Some(&bob_token),
            Some(json!({ "user_id": carol_id })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/users/{carol_id}"),
            Some(&super_token),
            Some(json!({ "is_disabled": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{preset_op_id}/execute"),
            Some(&carol_smp_write),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Reject manual datasource creation/patch attempting to set managed_by_server or preset_id
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/datasources",
            Some(&bob_token),
            Some(json!({
                "key": "forged-managed",
                "name": "Forged Managed",
                "managed_by_server": true,
                "db_type": "sqlite",
                "database_name": ":memory:"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/datasources",
            Some(&bob_token),
            Some(json!({
                "key": "forged-preset-ref",
                "name": "Forged Preset Ref",
                "preset_id": preset_id,
                "db_type": "sqlite",
                "database_name": ":memory:"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Admin bob removes alice's user grant -> alice gets 403 again
        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!(
                "/api/projects/bank-demo/datasources/{placeholder_ds_id}/user-grants/{alice_id}"
            ),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{placeholder_ds_id}/test"),
            Some(&alice_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // ====================================================================
        // 5. Preset Revoke & Delete Cascade Cleanup (including default_datasource_id!)
        // ====================================================================
        let ds_uuid = Uuid::parse_str(&placeholder_ds_id).unwrap();
        sqlx::query("UPDATE simmock_projects SET default_datasource_id = $1 WHERE id = $2")
            .bind(ds_uuid)
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();

        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/datasource-presets/{preset_id}/grants/bank-demo"),
            Some(&super_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let cleared_default: Option<Uuid> = sqlx::query_scalar(
            "SELECT default_datasource_id FROM simmock_projects WHERE id = $1",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cleared_default, None);

        let (st, ds_after_revoke) = send_req(
            &test_state,
            Method::GET,
            "/api/projects/bank-demo/datasources",
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(ds_after_revoke["items"].as_array().unwrap().is_empty());

        // Re-grant, bind default_datasource_id, then delete entire preset -> clean cascade!
        let (st, regrant_body) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/datasource-presets/{preset_id}/grants"),
            Some(&super_token),
            Some(json!({ "project_ref": "bank-demo" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let regrant_ds_id =
            Uuid::parse_str(regrant_body["datasource_id"].as_str().unwrap()).unwrap();
        sqlx::query("UPDATE simmock_projects SET default_datasource_id = $1 WHERE id = $2")
            .bind(regrant_ds_id)
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();

        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/datasource-presets/{preset_id}"),
            Some(&super_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let cleared_default2: Option<Uuid> = sqlx::query_scalar(
            "SELECT default_datasource_id FROM simmock_projects WHERE id = $1",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cleared_default2, None);

        // ====================================================================
        // 6. Production Strict SSRF (AppState::new) on Manual Datasources
        // ====================================================================
        let mut ssrf_ds_ids = Vec::new();
        for (key, host, port) in [
            ("ssrf-loopback", pg_host.as_str(), pg_port as i32),
            ("ssrf-metadata", "169.254.169.254", 80),
            ("ssrf-private", "10.0.0.1", 5432),
        ] {
            let (st, created) = send_req(
                &strict_state,
                Method::POST,
                "/api/projects/bank-demo/datasources",
                Some(&bob_token),
                Some(json!({
                    "key": key,
                    "name": key,
                    "scope": "server",
                    "db_type": "postgres",
                    "host": host,
                    "port": port,
                    "database_name": pg_db_name,
                    "username": pg_user,
                    "password": pg_pass
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            let id = created["datasource"]["id"].as_str().unwrap().to_string();
            ssrf_ds_ids.push(id.clone());

            let (st, err) = send_req(
                &strict_state,
                Method::POST,
                &format!("/api/projects/bank-demo/datasources/{id}/test"),
                Some(&bob_token),
                None,
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
            assert_eq!(err["error"]["code"], "outbound.ssrf_blocked");
        }

        let loopback_ds_id = ssrf_ds_ids[0].clone();

        // Also block SSRF on `db_query` /execute under AppState::new
        let (st, ssrf_op) = send_req(
            &strict_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "ssrf_sql_op",
                "name": "SSRF SQL Op",
                "op_type": "db_query",
                "datasource_id": loopback_ds_id,
                "sql_text": "SELECT 1 AS one"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ssrf_op_id = ssrf_op["operation"]["id"].as_str().unwrap().to_string();

        let (st, err) = send_req(
            &strict_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{ssrf_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(err["error"]["code"], "outbound.ssrf_blocked");

        // ====================================================================
        // 7. Real PG Query, Parameterized SQL, Capture Rules & Write Gate
        // ====================================================================
        sqlx::query(
            r#"
            CREATE TABLE bank_test_items (
                id SERIAL PRIMARY KEY,
                name TEXT NOT NULL,
                amount INTEGER NOT NULL
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO bank_test_items (name, amount) VALUES ('widget', 250)")
            .execute(&pool)
            .await
            .unwrap();

        // Under test_state (127.0.0.1/32 allowed), /test succeeds
        let (st, pg_test_res) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{loopback_ds_id}/test"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(pg_test_res["ok"], true);
        assert_eq!(pg_test_res["db_type"], "postgres");

        // Create Bank Variables (3 scopes + secret test + conflict 409)
        let (st, var_global) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "name": "item_name",
                "scope": "global",
                "value": "widget",
                "is_secret": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(var_global["variable"]["value"], "widget");
        assert_eq!(var_global["variable"]["has_secret"], false);

        // Duplicate global variable name -> 409 Conflict
        let (st, _) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "key": "item_name_dup",
                "name": "item_name",
                "scope": "global",
                "value": "other"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Secret variable: value MUST NEVER be returned
        let (st, var_secret) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "name": "secret_token",
                "scope": "global",
                "value": "super-secret-api-tok-999",
                "is_secret": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert!(var_secret["variable"]["value"].is_null());
        assert_eq!(var_secret["variable"]["is_secret"], true);
        assert_eq!(var_secret["variable"]["has_secret"], true);
        let secret_var_id = var_secret["variable"]["id"].as_str().unwrap().to_string();

        // Bank variable where `key != name` (human-readable name, ASCII key)
        let (st, var_keyed) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "key": "custom_region_key",
                "name": "所属地区名称",
                "scope": "global",
                "value": "widget"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let keyed_var_id = var_keyed["variable"]["id"].as_str().unwrap().to_string();

        // Bank variable PATCH transitions: plain -> secret -> clear_secret -> non-secret (never leaks old secret!)
        let (st, var_plain_to_sec) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "key": "patch_var_test",
                "name": "patch_var_test",
                "scope": "global",
                "value": "temp-plain-to-encrypt",
                "is_secret": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let patch_var_id = var_plain_to_sec["variable"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let (st, var_upgraded) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/bank-variables/{patch_var_id}"),
            Some(&bob_token),
            Some(json!({ "is_secret": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(var_upgraded["variable"]["is_secret"], true);
        assert_eq!(var_upgraded["variable"]["has_secret"], true);
        assert!(var_upgraded["variable"]["value"].is_null());

        let (st, var_downgraded) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/bank-variables/{patch_var_id}"),
            Some(&bob_token),
            Some(json!({ "is_secret": false })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(var_downgraded["variable"]["is_secret"], false);
        assert!(var_downgraded["variable"]["value"].is_null());

        let (st, var_re_sec) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/bank-variables/{patch_var_id}"),
            Some(&bob_token),
            Some(json!({ "is_secret": true, "value": "new-secret-val" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(var_re_sec["variable"]["has_secret"], true);

        let (st, var_cleared) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/bank-variables/{patch_var_id}"),
            Some(&bob_token),
            Some(json!({ "clear_secret": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(var_cleared["variable"]["has_secret"], false);

        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/projects/bank-demo/bank-variables/{patch_var_id}"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Check named variable set isolation & legacy `api`/`scenario` scope rejection
        let (st, set_res) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank/sets",
            Some(&bob_token),
            Some(json!({
                "slug": "custom_set",
                "name": "Custom Set"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create custom_set: {set_res}");
        let custom_set_id = set_res["set"]["id"].as_str().unwrap().to_string();

        let (st, var_set) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "name": "scoped_var",
                "set_id": custom_set_id,
                "value": "set-v1"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create set var: {var_set}");
        assert_eq!(var_set["variable"]["set_slug"], "custom_set");

        let (st, var_api_err) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "name": "api_var",
                "scope": "api",
                "value": "api-v1"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "legacy api scope rejected: {var_api_err}");

        let (st, var_sc_err) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            Some(json!({
                "name": "sc_var",
                "scope": "scenario",
                "value": "sc-v1"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "scenario scope rejected: {var_sc_err}");

        // GET bank-variables must redact secret_token
        let (st, vars_list) = send_req(
            &test_state,
            Method::GET,
            "/api/projects/bank-demo/bank-variables",
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let vars_str = vars_list.to_string();
        assert!(!vars_str.contains("super-secret-api-tok-999"));
        assert!(!vars_str.contains("smenc:"));

        // Parameterized SELECT with capture_rules
        let (st, sel_op) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "find_widget",
                "name": "Find Widget",
                "op_type": "db_query",
                "datasource_id": loopback_ds_id,
                "sql_text": "SELECT id, name, amount FROM bank_test_items WHERE name = ${vars.item_name}",
                "capture_rules": [
                    { "var": "found_id", "path": "$.rows[0].id" },
                    { "var": "found_amount", "path": "$.rows[0].amount" }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let sel_op_id = sel_op["operation"]["id"].as_str().unwrap().to_string();

        let (st, sel_exec) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{sel_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(sel_exec["captured_vars"]["found_amount"], 250);
        assert_eq!(sel_exec["result_json"]["rows"][0]["name"], "widget");

        // Verify `${vars.<key>}` works when `key != name` (`custom_region_key`) + bank-operation PATCH + timeout_ms ceiling
        let (st, err) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/bank-operations/{sel_op_id}"),
            Some(&bob_token),
            Some(json!({ "timeout_ms": 120_001 })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err["error"]["code"], "server.validation_failed");

        let (st, patched_op) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/bank-operations/{sel_op_id}"),
            Some(&bob_token),
            Some(json!({
                "sql_text": "SELECT id, name, amount FROM bank_test_items WHERE name = ${vars.custom_region_key}",
                "timeout_ms": 15_000
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(patched_op["operation"]["timeout_ms"], 15_000);

        let (st, sel_key_exec) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{sel_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(sel_key_exec["result_json"]["rows"][0]["name"], "widget");

        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/projects/bank-demo/bank-variables/{keyed_var_id}"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Lexical read-only gate (`is_write = false`) blocks INSERT/DELETE/DROP
        for (idx, bad_sql) in [
            "INSERT INTO bank_test_items (name, amount) VALUES ('evil', 1)",
            "DELETE FROM bank_test_items",
            "DROP TABLE bank_test_items",
        ]
        .iter()
        .enumerate()
        {
            let (st, bad_op) = send_req(
                &test_state,
                Method::POST,
                "/api/projects/bank-demo/bank-operations",
                Some(&bob_token),
                Some(json!({
                    "key": format!("blocked_write_{idx}"),
                    "name": format!("Blocked Write {idx}"),
                    "op_type": "db_query",
                    "datasource_id": loopback_ds_id,
                    "sql_text": bad_sql,
                    "is_write": false
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            let bad_op_id = bad_op["operation"]["id"].as_str().unwrap().to_string();

            let (st, err) = send_req(
                &test_state,
                Method::POST,
                &format!("/api/projects/bank-demo/bank-operations/{bad_op_id}/execute"),
                Some(&bob_token),
                None,
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
            assert_eq!(err["error"]["code"], "runner.write_not_allowed");
        }

        // Controlled write (`is_write = true`) succeeds on scratch table
        let (st, ins_op) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "insert_item",
                "name": "Insert Item",
                "op_type": "db_query",
                "datasource_id": loopback_ds_id,
                "sql_text": "INSERT INTO bank_test_items (name, amount) VALUES (${vars.new_name}, ${vars.new_amount}) RETURNING id, name, amount",
                "is_write": true,
                "capture_rules": [
                    { "var": "inserted_name", "path": "$.rows[0].name" }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ins_op_id = ins_op["operation"]["id"].as_str().unwrap().to_string();

        // First call without confirm_token returns two-hop write_preview and does NOT mutate DB.
        let (st, ins_preview) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{ins_op_id}/execute"),
            Some(&bob_token),
            Some(json!({
                "variables": {
                    "new_name": "gadget",
                    "new_amount": 999
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "write preview: {ins_preview}");
        assert_eq!(ins_preview["preview_only"], true);
        assert_eq!(ins_preview["needs_confirmation"], true);
        assert_eq!(ins_preview["write_preview"]["needs_confirmation"], true);
        let confirm_tok = ins_preview["confirm_token"]
            .as_str()
            .expect("confirm_token")
            .to_string();
        let pre_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bank_test_items WHERE name = 'gadget'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(pre_count, 0, "first hop must NOT execute write");

        // Second hop with valid confirm_token executes and returns normalized fields.
        let (st, ins_exec) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{ins_op_id}/execute"),
            Some(&bob_token),
            Some(json!({
                "variables": {
                    "new_name": "gadget",
                    "new_amount": 999
                },
                "confirm_token": confirm_tok
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "confirmed write exec: {ins_exec}");
        assert_eq!(ins_exec["captured_vars"]["inserted_name"], "gadget");
        assert_eq!(ins_exec["capture"]["inserted_name"], "gadget");
        assert!(ins_exec.get("result").is_some());
        assert_eq!(ins_exec["write_preview"]["needs_confirmation"], false);

        // Replaying the same confirm_token MUST fail with 4xx.
        let (st, replay_err) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{ins_op_id}/execute"),
            Some(&bob_token),
            Some(json!({
                "variables": {
                    "new_name": "gadget",
                    "new_amount": 999
                },
                "confirm_token": confirm_tok
            })),
        )
        .await;
        assert!(st.is_client_error(), "replayed confirm_token must fail 4xx: {st} {replay_err}");

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bank_test_items WHERE name = 'gadget'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);

        // ====================================================================
        // 8. SQLite Arbitrary Host Path Rejection & `:memory:` Allowed
        // ====================================================================
        for bad_path in ["/etc/passwd", "../leak.db", "file:///tmp/x.db", "local.sqlite"] {
            let (st, err) = send_req(
                &test_state,
                Method::POST,
                "/api/projects/bank-demo/datasources",
                Some(&bob_token),
                Some(json!({
                    "key": "bad-sqlite",
                    "name": "Bad SQLite",
                    "db_type": "sqlite",
                    "database_name": bad_path
                })),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "path `{bad_path}` must fail");
            assert_eq!(err["error"]["code"], "server.validation_failed");
        }

        let (st, mem_sqlite) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/datasources",
            Some(&bob_token),
            Some(json!({
                "key": "mem-sqlite",
                "name": "Memory SQLite",
                "db_type": "sqlite",
                "database_name": ":memory:"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let mem_sqlite_id = mem_sqlite["datasource"]["id"].as_str().unwrap().to_string();

        let (st, mem_test) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/datasources/{mem_sqlite_id}/test"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(mem_test["ok"], true);

        let (st, mem_op) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "sqlite_mem_math",
                "name": "SQLite Memory Math",
                "op_type": "db_query",
                "datasource_id": mem_sqlite_id,
                "sql_text": "SELECT 7 * 6 AS product",
                "capture_rules": [{ "var": "prod", "path": "$.rows[0].product" }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let mem_op_id = mem_op["operation"]["id"].as_str().unwrap().to_string();

        let (st, mem_exec) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{mem_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(mem_exec["captured_vars"]["prod"], 42);

        // Prevent secret exfiltration via `:memory:` SQLite `SELECT ${vars.secret_token}`
        let (st, leak_sql_op) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "sqlite_secret_leak_attempt",
                "name": "SQLite Secret Leak Attempt",
                "op_type": "db_query",
                "datasource_id": mem_sqlite_id,
                "sql_text": "SELECT ${vars.secret_token} AS leaked",
                "capture_rules": [{ "var": "leaked_val", "path": "$.rows[0].leaked" }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let leak_sql_op_id = leak_sql_op["operation"]["id"].as_str().unwrap().to_string();

        let (st, leak_sql_exec) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{leak_sql_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(leak_sql_exec["result_json"]["rows"][0]["leaked"], "[REDACTED]");
        assert_eq!(leak_sql_exec["captured_vars"]["leaked_val"], "[REDACTED]");
        assert!(!leak_sql_exec.to_string().contains("super-secret-api-tok-999"));

        // Reject PATCH attempting to set managed_by_server=true or preset_id on normal datasource
        let (st, _) = send_req(
            &test_state,
            Method::PATCH,
            &format!("/api/projects/bank-demo/datasources/{mem_sqlite_id}"),
            Some(&bob_token),
            Some(json!({ "managed_by_server": true })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Redis `redis_cmd` CRUD + lexical read-only gate (`is_write = false` rejects SET/DEL/FLUSHALL before network)
        let (st, redis_ds) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/datasources",
            Some(&bob_token),
            Some(json!({
                "key": "redis-gate-ds",
                "name": "Redis Gate DS",
                "db_type": "redis",
                "host": "127.0.0.1",
                "port": 6379
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let redis_ds_id = redis_ds["datasource"]["id"].as_str().unwrap().to_string();

        for (idx, cmd) in ["SET", "DEL", "FLUSHALL"].iter().enumerate() {
            let (st, rop) = send_req(
                &test_state,
                Method::POST,
                "/api/projects/bank-demo/bank-operations",
                Some(&bob_token),
                Some(json!({
                    "key": format!("redis_blocked_{idx}"),
                    "name": format!("Redis Blocked {cmd}"),
                    "op_type": "redis_cmd",
                    "datasource_id": redis_ds_id,
                    "redis_command": cmd,
                    "redis_args": ["k1", "v1"],
                    "is_write": false
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            let rop_id = rop["operation"]["id"].as_str().unwrap().to_string();

            let (st, err) = send_req(
                &test_state,
                Method::POST,
                &format!("/api/projects/bank-demo/bank-operations/{rop_id}/execute"),
                Some(&bob_token),
                None,
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
            assert_eq!(err["error"]["code"], "runner.write_not_allowed");
        }

        // ====================================================================
        // 9. HTTP `http_call` Bank Operation + Secret Bank Var + Strict SSRF
        // ====================================================================
        let (st, http_op) = send_req(
            &test_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "local_http_echo",
                "name": "Local HTTP Echo",
                "op_type": "http_call",
                "http_config": {
                    "method": "POST",
                    "url": format!("http://127.0.0.1:{echo_port}/items/${{vars.item_name}}"),
                    "query": { "mode": "live", "tok": "${vars.secret_token}" },
                    "headers": {
                        "authorization": "Bearer ${vars.secret_token}",
                        "x-api-token": "${vars.secret_token}"
                    },
                    "body": { "count": 3, "label": "${vars.item_name}" }
                },
                "capture_rules": [
                    { "var": "echo_path", "path": "$.body.path" },
                    { "var": "echo_header", "path": "$.body.received_header" },
                    { "var": "echo_count", "path": "$.body.echo_body.count" }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let http_op_id = http_op["operation"]["id"].as_str().unwrap().to_string();

        // First hop without confirm_token returns write_preview; second hop under strict_state hits SSRF 403.
        let (st, strict_prev) = send_req(
            &strict_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{http_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "http write preview: {strict_prev}");
        assert_eq!(strict_prev["needs_confirmation"], true);
        let strict_tok = strict_prev["confirm_token"].as_str().unwrap().to_string();
        let (st, err) = send_req(
            &strict_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{http_op_id}/execute"),
            Some(&bob_token),
            Some(json!({ "confirm_token": strict_tok })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(err["error"]["code"], "outbound.ssrf_blocked");

        // Allowed under test_state (127.0.0.1/32 allowed) after two-hop confirmation
        let (st, http_prev) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{http_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let http_tok = http_prev["confirm_token"].as_str().unwrap().to_string();
        let (st, http_exec) = send_req(
            &test_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{http_op_id}/execute"),
            Some(&bob_token),
            Some(json!({ "confirm_token": http_tok })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(http_exec["status_code"], 200);
        assert_eq!(http_exec["captured_vars"]["echo_path"], "/items/widget");
        assert_eq!(http_exec["captured_vars"]["echo_header"], "[REDACTED]");
        assert_eq!(http_exec["captured_vars"]["echo_count"], 3);
        assert!(http_exec["duration_ms"].as_f64().unwrap() >= 0.0);

        // Verify outbound HTTP server actually received the real secret header & query,
        // while the `/execute` HTTP JSON response scrubbed all occurrences of the secret!
        {
            let recorded = recorded_http_reqs.lock().unwrap();
            assert_eq!(recorded.len(), 2);
            assert_eq!(recorded[0].path, "/preview-check");
            assert_eq!(recorded[1].path, "/items/widget");
            assert_eq!(
                recorded[1].authorization,
                "Bearer super-secret-api-tok-999"
            );
            assert_eq!(recorded[1].x_api_token, "super-secret-api-tok-999");
            assert!(recorded[1].query.contains("super-secret-api-tok-999"));
        }
        let http_exec_str = http_exec.to_string();
        assert!(!http_exec_str.contains("super-secret-api-tok-999"));
        assert!(http_exec_str.contains("[REDACTED]"));

        // Also verify metadata SSRF blocked on http_call
        let (st, meta_op) = send_req(
            &strict_state,
            Method::POST,
            "/api/projects/bank-demo/bank-operations",
            Some(&bob_token),
            Some(json!({
                "key": "meta_ssrf",
                "name": "Metadata SSRF",
                "op_type": "http_call",
                "http_config": {
                    "method": "GET",
                    "url": "http://169.254.169.254/latest/meta-data/"
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let meta_op_id = meta_op["operation"]["id"].as_str().unwrap().to_string();

        let (st, err) = send_req(
            &strict_state,
            Method::POST,
            &format!("/api/projects/bank-demo/bank-operations/{meta_op_id}/execute"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(err["error"]["code"], "outbound.ssrf_blocked");

        // Cleanup secret variable & operation delete checks
        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/projects/bank-demo/bank-variables/{secret_var_id}"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/projects/bank-demo/bank-operations/{meta_op_id}"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Manual datasource delete clears default_datasource_id cleanly
        let loop_uuid = Uuid::parse_str(&loopback_ds_id).unwrap();
        sqlx::query("UPDATE simmock_projects SET default_datasource_id = $1 WHERE id = $2")
            .bind(loop_uuid)
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();

        let (st, _) = send_req(
            &test_state,
            Method::DELETE,
            &format!("/api/projects/bank-demo/datasources/{loopback_ds_id}"),
            Some(&bob_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let cleared_default3: Option<Uuid> = sqlx::query_scalar(
            "SELECT default_datasource_id FROM simmock_projects WHERE id = $1",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cleared_default3, None);

        let _ = bob_id;
    })
    .await;

    echo_handle.abort();
    db.cleanup().await;
    test_res.expect("E2E test task must not panic");
}

#[tokio::test]
async fn w14_bank_contract_secret_preservation_limits_and_template_preview() {
    let db = TempPgDb::create().await;
    let state = build_strict_state(&db);

    let (st, setup) = send_req(
        &state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({ "username": "w14admin", "password": "AdminPassword!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {setup}");
    let jwt = setup["access_token"].as_str().unwrap().to_string();

    let (st, proj) = send_req(
        &state,
        Method::POST,
        "/api/projects",
        Some(&jwt),
        Some(json!({ "code": "w14-bank", "name": "W14 Bank" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "proj: {proj}");
    let project_id = proj["project"]["id"].as_str().unwrap().to_string();

    // 1. Oversized value (> 65535 bytes) returns 400 (not 500) on create & patch
    let big_val = "x".repeat(65_536);
    let (st, big_err) = send_req(
        &state,
        Method::POST,
        "/api/projects/w14-bank/bank-variables",
        Some(&jwt),
        Some(json!({ "name": "too_big", "value": big_val })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "oversized create must be 400: {big_err}");

    // 2. Secret PATCH preserves ciphertext on "", null, and omitted value; clears only on clear_secret=true
    let secret_pt = "w14_super_secret_env_bank_value_2026";
    let (st, sec_var) = send_req(
        &state,
        Method::POST,
        "/api/projects/w14-bank/bank-variables",
        Some(&jwt),
        Some(json!({ "name": "api_secret", "is_secret": true, "value": secret_pt })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create secret var: {sec_var}");
    let sec_var_id = sec_var["variable"]["id"].as_str().unwrap().to_string();
    let orig_ct: Option<String> = sqlx::query_scalar(
        "SELECT secrets_ciphertext FROM simmock_bank_variables WHERE id = $1",
    )
    .bind(Uuid::parse_str(&sec_var_id).unwrap())
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(orig_ct.is_some());

    for patch_body in [
        json!({ "value": "" }),
        json!({ "value": null }),
        json!({ "description": "updated note" }),
    ] {
        let (st, patched) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/w14-bank/bank-variables/{sec_var_id}"),
            Some(&jwt),
            Some(patch_body),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "patch secret var: {patched}");
        let ct_now: Option<String> = sqlx::query_scalar(
            "SELECT secrets_ciphertext FROM simmock_bank_variables WHERE id = $1",
        )
        .bind(Uuid::parse_str(&sec_var_id).unwrap())
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(ct_now, orig_ct, "ciphertext must be preserved");
    }

    // Check oversized PATCH -> 400
    let (st, _) = send_req(
        &state,
        Method::PATCH,
        &format!("/api/projects/w14-bank/bank-variables/{sec_var_id}"),
        Some(&jwt),
        Some(json!({ "value": big_val })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 3. Authenticated Member+ /api/template/preview injects decrypted secret for internal eval, scrubs output
    let env_secret_pt = "w14_env_secret_value_99887766";
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/projects/w14-bank/environments",
        Some(&jwt),
        Some(json!({
            "slug": "prod",
            "name": "Prod",
            "scope": "server",
            "is_default": true,
            "variables": [
                { "key": "ENV_SEC", "is_secret": true, "default_value": null, "description": "" },
                { "key": "PUBLIC_TAG", "is_secret": false, "default_value": "v1", "description": "" }
            ],
            "secret_values": { "ENV_SEC": env_secret_pt }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, tpl_prev) = send_req(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&jwt),
        Some(json!({
            "project_id": project_id,
            "mode": "json",
            "template": r#"{"bank_len":"${vars.global.api_secret | length}","env_len":"${env.ENV_SEC | length}","echo":"${vars.global.api_secret}|${env.ENV_SEC}"}"#
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template preview: {tpl_prev}");
    assert_eq!(tpl_prev["rendered"]["bank_len"], secret_pt.len(), "tpl_prev={tpl_prev}");
    assert_eq!(tpl_prev["rendered"]["env_len"], env_secret_pt.len(), "tpl_prev={tpl_prev}");
    let rendered_str = tpl_prev.to_string();
    assert!(!rendered_str.contains(secret_pt), "bank secret leaked in preview: {rendered_str}");
    assert!(!rendered_str.contains(env_secret_pt), "env secret leaked in preview: {rendered_str}");
    assert!(rendered_str.contains("[REDACTED]"));

    // Now explicit clear_secret=true clears ciphertext
    let (st, cleared) = send_req(
        &state,
        Method::PATCH,
        &format!("/api/projects/w14-bank/bank-variables/{sec_var_id}"),
        Some(&jwt),
        Some(json!({ "clear_secret": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "clear_secret: {cleared}");
    let ct_cleared: Option<String> = sqlx::query_scalar(
        "SELECT secrets_ciphertext FROM simmock_bank_variables WHERE id = $1",
    )
    .bind(Uuid::parse_str(&sec_var_id).unwrap())
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(ct_cleared.is_none());

    // 4. datasource_key resolution + preview timeout_ms > 120000 -> 400 + normalized preview fields
    let (st, ds_res) = send_req(
        &state,
        Method::POST,
        "/api/projects/w14-bank/datasources",
        Some(&jwt),
        Some(json!({
            "key": "mem_ds",
            "name": "Mem SQLite",
            "db_type": "sqlite",
            "database_name": ":memory:"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create ds: {ds_res}");

    let (st, op_by_key) = send_req(
        &state,
        Method::POST,
        "/api/projects/w14-bank/bank-operations",
        Some(&jwt),
        Some(json!({
            "key": "op_via_key",
            "name": "Op Via Key",
            "op_type": "db_query",
            "datasource_key": "mem_ds",
            "sql_text": "SELECT 1 AS one"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create op via datasource_key: {op_by_key}");
    assert_eq!(op_by_key["operation"]["datasource_id"], ds_res["datasource"]["id"]);

    let (st, bad_timeout) = send_req(
        &state,
        Method::POST,
        "/api/projects/w14-bank/bank-operations/preview",
        Some(&jwt),
        Some(json!({
            "op_type": "db_query",
            "datasource_key": "mem_ds",
            "sql_text": "SELECT 1 AS one",
            "timeout_ms": 120_001
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "timeout > 120000 must return 400: {bad_timeout}");

    let (st, prev_ok) = send_req(
        &state,
        Method::POST,
        "/api/projects/w14-bank/bank-operations/preview",
        Some(&jwt),
        Some(json!({
            "op_type": "db_query",
            "datasource_key": "mem_ds",
            "sql_text": "SELECT 42 AS answer"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "preview ok: {prev_ok}");
    assert_eq!(prev_ok["op_type"], "db_query");
    assert!(prev_ok.get("result").is_some());
    assert!(prev_ok.get("capture").is_some());
    assert_eq!(prev_ok["captured_mutations"], json!([]));
    assert_eq!(prev_ok["write_preview"]["needs_confirmation"], false);

    db.cleanup().await;
}
