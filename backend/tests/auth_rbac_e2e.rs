use std::convert::Infallible;
use std::net::SocketAddr;

use bytes::Bytes;
use chrono::{Duration, Utc};
use http::header::{ALLOW, AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tower::Service;
use url::Url;
use uuid::Uuid;

use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::crypto;
use simmock_server::db::run_migrations;
use simmock_server::http_app::{handle_incoming_request, SimMockHttpService, MAX_JSON_BODY_BYTES};
use simmock_server::logging::init_tracing;
use simmock_server::state::AppState;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-2026-secure";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-2026";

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
        let db_name = format!("simmock_e2e_{}", &suffix[..12]);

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

async fn send_req(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    req_id: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, http::HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    if let Some(rid) = req_id {
        builder = builder.header("x-request-id", rid);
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
    let headers = resp.headers().clone();
    let raw_bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes();
    let json_val: Value =
        serde_json::from_slice(&raw_bytes).expect("response body must be valid JSON");
    (status, headers, json_val)
}

#[tokio::test]
async fn full_http_e2e_and_adversarial_boundaries() {
    init_tracing();
    // Calling init_tracing twice must remain idempotent.
    init_tracing();

    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        // ====================================================================
        // 1. Health probes, x-request-id propagation, 405 & versioned path 404
        // ====================================================================
        let (st, hdrs, body) =
            send_req(&state, Method::GET, "/api/health", None, None, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        let auto_rid = hdrs
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .expect("auto x-request-id header");
        assert!(Uuid::parse_str(auto_rid).is_ok());

        let (st, hdrs, body) = send_req(
            &state,
            Method::GET,
            "/api/health/ready",
            None,
            Some("e2e-req-001"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body["status"], "ready");
        assert_eq!(body["dialect"], "postgresql");
        assert_eq!(
            hdrs.get("x-request-id").and_then(|v| v.to_str().ok()),
            Some("e2e-req-001")
        );

        let (st, hdrs, body) = send_req(
            &state,
            Method::POST,
            "/api/health",
            None,
            Some("e2e-req-405"),
            Some(json!({})),
        )
        .await;
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(body["error"]["code"], "server.method_not_allowed");
        assert_eq!(body["error"]["request_id"], "e2e-req-405");
        assert_eq!(hdrs.get(ALLOW).and_then(|v| v.to_str().ok()), Some("GET"));

        let (st, _, body) =
            send_req(&state, Method::GET, "/api/v1/health", None, None, None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(body["error"]["code"], "server.not_found");

        // ====================================================================
        // 2. Concurrent 5-way `POST /api/auth/setup` race test (1x 201, 4x 409)
        // ====================================================================
        // Short password rejected upfront
        let (st, _, body) = send_req(
            &state,
            Method::POST,
            "/api/auth/setup",
            None,
            None,
            Some(json!({
                "username": "admin",
                "password": "short"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "server.validation_failed");

        let mut setup_tasks = Vec::with_capacity(5);
        for idx in 0..5 {
            let st_clone = state.clone();
            setup_tasks.push(tokio::spawn(async move {
                send_req(
                    &st_clone,
                    Method::POST,
                    "/api/auth/setup",
                    None,
                    None,
                    Some(json!({
                        "username": "superadmin",
                        "password": "SuperAdmin!2026",
                        "display_name": format!("Platform Root {idx}")
                    })),
                )
                .await
            }));
        }

        let mut created_count = 0usize;
        let mut conflict_count = 0usize;
        let mut super_jwt = String::new();
        let mut super_id = String::new();

        for task in setup_tasks {
            let (st, hdrs, body) = task.await.expect("join setup task");
            assert!(hdrs.contains_key("x-request-id"));
            if st == StatusCode::CREATED {
                created_count += 1;
                assert_eq!(body["token_type"], "Bearer");
                assert_eq!(body["user"]["username"], "superadmin");
                assert_eq!(body["user"]["is_super_admin"], true);
                assert!(body["user"].get("password_hash").is_none());
                super_jwt = body["access_token"]
                    .as_str()
                    .expect("access_token")
                    .to_string();
                super_id = body["user"]["id"].as_str().expect("user id").to_string();
            } else if st == StatusCode::CONFLICT {
                conflict_count += 1;
                assert_eq!(body["error"]["code"], "server.setup_already_completed");
            } else {
                panic!("unexpected status from concurrent setup: {st} -> {body}");
            }
        }
        assert_eq!(created_count, 1);
        assert_eq!(conflict_count, 4);

        // ====================================================================
        // 3. Users management, fuzzy search escaping, last super_admin guard
        // ====================================================================
        // Create users: alice (owner), bob (member), charlie (disabled), wild_user (for LIKE escape test)
        let (st, _, alice_res) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            None,
            Some(json!({
                "username": "alice_owner",
                "password": "AlicePass!2026",
                "display_name": "Alice Owner",
                "must_change_password": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert!(alice_res["user"].get("password_hash").is_none());
        let alice_id = alice_res["user"]["id"].as_str().expect("alice id").to_string();

        // Duplicate username (case-insensitive) -> 409
        let (st, _, dup_res) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            None,
            Some(json!({
                "username": "ALICE_OWNER",
                "password": "AlicePass!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(dup_res["error"]["code"], "server.username_exists");

        let (st, _, bob_res) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            None,
            Some(json!({
                "username": "bob_admin",
                "password": "BobPass!2026",
                "display_name": "Bob Admin"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let bob_id = bob_res["user"]["id"].as_str().expect("bob id").to_string();

        let (st, _, charlie_res) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            None,
            Some(json!({
                "username": "charlie_pct",
                "password": "CharliePass!2026",
                "display_name": "100% Match"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let charlie_id = charlie_res["user"]["id"]
            .as_str()
            .expect("charlie id")
            .to_string();

        // Search with literal `%` must match only `charlie_100%`, not everyone!
        let (st, _, search_res) = send_req(
            &state,
            Method::GET,
            "/api/users?q=100%25&is_super_admin=false&page=1&page_size=500",
            Some(&super_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(search_res["page_size"], 100); // clamped to 1..=100
        assert_eq!(search_res["total"], 1);
        assert_eq!(search_res["items"][0]["username"], "charlie_pct");

        // Cannot disable or demote the last active super_admin -> 409
        let (st, _, err_res) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/users/{super_id}"),
            Some(&super_jwt),
            None,
            Some(json!({ "is_disabled": true })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(err_res["error"]["code"], "server.conflict");

        let (st, _, err_res) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/users/{super_id}"),
            Some(&super_jwt),
            None,
            Some(json!({ "is_super_admin": false })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(err_res["error"]["code"], "server.conflict");

        // ====================================================================
        // 4. Login, change-password, logout -> old JWT immediately 401; disabled -> 403
        // ====================================================================
        // Wrong password returns 401 invalid_credentials
        let (st, _, bad_login) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({
                "username": "alice_owner",
                "password": "WrongPassword!"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        assert_eq!(bad_login["error"]["code"], "server.invalid_credentials");

        let (st, _, alice_login) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({
                "username": "alice_owner",
                "password": "AlicePass!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(alice_login["user"]["must_change_password"], true);
        let alice_jwt_1 = alice_login["access_token"]
            .as_str()
            .expect("alice jwt")
            .to_string();

        // Non-super-admin blocked from /api/users -> 403
        let (st, _, _) =
            send_req(&state, Method::GET, "/api/users", Some(&alice_jwt_1), None, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // /api/auth/me works
        let (st, _, me_res) =
            send_req(&state, Method::GET, "/api/auth/me", Some(&alice_jwt_1), None, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(me_res["user"]["username"], "alice_owner");
        assert!(me_res["user"].get("password_hash").is_none());

        // Change password -> bumps token_version, clears must_change_password, revokes alice_jwt_1
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/auth/change-password",
            Some(&alice_jwt_1),
            None,
            Some(json!({
                "old_password": "AlicePass!2026",
                "new_password": "AliceNewPass!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Old JWT immediately 401 server.session_revoked
        let (st, _, rev_res) =
            send_req(&state, Method::GET, "/api/auth/me", Some(&alice_jwt_1), None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        assert_eq!(rev_res["error"]["code"], "server.session_revoked");

        // Re-login with new password
        let (st, _, alice_login_2) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({
                "username": "alice_owner",
                "password": "AliceNewPass!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(alice_login_2["user"]["must_change_password"], false);
        let alice_jwt_2 = alice_login_2["access_token"]
            .as_str()
            .expect("alice jwt 2")
            .to_string();

        // Logout -> revokes alice_jwt_2 immediately
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/auth/logout",
            Some(&alice_jwt_2),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, rev_res_2) =
            send_req(&state, Method::GET, "/api/auth/me", Some(&alice_jwt_2), None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        assert_eq!(rev_res_2["error"]["code"], "server.session_revoked");

        // Login again as alice
        let (st, _, alice_login_3) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({
                "username": "alice_owner",
                "password": "AliceNewPass!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let alice_jwt = alice_login_3["access_token"]
            .as_str()
            .expect("alice jwt 3")
            .to_string();

        // Disable charlie -> wrong password still 401 (no enumeration), right password -> 403 user_disabled
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/users/{charlie_id}"),
            Some(&super_jwt),
            None,
            Some(json!({ "is_disabled": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({
                "username": "charlie_pct",
                "password": "WrongPassword!"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        let (st, _, dis_login) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({
                "username": "charlie_pct",
                "password": "CharliePass!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(dis_login["error"]["code"], "server.user_disabled");

        // ====================================================================
        // 5. Projects dual addressing, reserved prefix, cors `*`, member & owner protection
        // ====================================================================
        for reserved in ["api", "auth", "mock", "system"] {
            let (st, _, res) = send_req(
                &state,
                Method::POST,
                "/api/projects",
                Some(&alice_jwt),
                None,
                Some(json!({
                    "code": reserved,
                    "name": "Reserved"
                })),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
            assert_eq!(res["error"]["code"], "server.reserved_project_code");
        }

        // Wildcard cors_origins `*` rejected
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&alice_jwt),
            None,
            Some(json!({
                "code": "proj-bad-cors",
                "name": "Bad CORS",
                "cors_origins": ["*"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Create Project A (private) and Project B (public)
        let (st, _, proj_a_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&alice_jwt),
            None,
            Some(json!({
                "code": "proj-alpha",
                "name": "Project Alpha",
                "cors_origins": ["https://app.example.com"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(proj_a_res["my_role"], "owner");
        let proj_a_id = proj_a_res["project"]["id"]
            .as_str()
            .expect("proj_a id")
            .to_string();

        let (st, _, proj_b_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            None,
            Some(json!({
                "code": "proj-public",
                "name": "Project Public",
                "is_public": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_b_id = proj_b_res["project"]["id"]
            .as_str()
            .expect("proj_b id")
            .to_string();

        // Dual addressing: UUID & code return the same project
        let (st1, _, by_uuid) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/{proj_a_id}"),
            Some(&alice_jwt),
            None,
            None,
        )
        .await;
        let (st2, _, by_code) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha",
            Some(&alice_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st1, StatusCode::OK);
        assert_eq!(st2, StatusCode::OK);
        assert_eq!(by_uuid["project"]["id"], by_code["project"]["id"]);

        // Add bob as admin to proj-alpha
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/members",
            Some(&alice_jwt),
            None,
            Some(json!({
                "username": "bob_admin",
                "role": "admin"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        // Login as bob
        let (st, _, bob_login) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({
                "username": "bob_admin",
                "password": "BobPass!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let bob_jwt = bob_login["access_token"]
            .as_str()
            .expect("bob jwt")
            .to_string();

        // Admin (bob) CANNOT promote himself or anyone to owner -> 403
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/members/{bob_id}"),
            Some(&bob_jwt),
            None,
            Some(json!({ "role": "owner" })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Admin (bob) CANNOT demote or remove an existing owner (alice) -> 403
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/members/{alice_id}"),
            Some(&bob_jwt),
            None,
            Some(json!({ "role": "member" })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/members/{alice_id}"),
            Some(&bob_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Last owner (alice) CANNOT demote or remove herself -> 409 server.last_owner_protected
        let (st, _, last_owner_patch) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/members/{alice_id}"),
            Some(&alice_jwt),
            None,
            Some(json!({ "role": "admin" })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(last_owner_patch["error"]["code"], "server.last_owner_protected");

        let (st, _, last_owner_del) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/members/{alice_id}"),
            Some(&alice_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(last_owner_del["error"]["code"], "server.last_owner_protected");

        // Bob can update project settings as admin, except wildcard cors_origins
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            "/api/projects/proj-alpha",
            Some(&bob_jwt),
            None,
            Some(json!({ "default_port": 9090 })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Owner (alice) promotes bob to owner -> now alice can demote herself to admin (transfers owner_id)
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/members/{bob_id}"),
            Some(&alice_jwt),
            None,
            Some(json!({ "role": "owner" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/members/{alice_id}"),
            Some(&alice_jwt),
            None,
            Some(json!({ "role": "admin" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Promote alice back to owner so she can delete proj-alpha later, and restore bob to admin
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/members/{alice_id}"),
            Some(&bob_jwt),
            None,
            Some(json!({ "role": "owner" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/members/{bob_id}"),
            Some(&alice_jwt),
            None,
            Some(json!({ "role": "admin" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // GET /api/projects visibility & search: alice sees proj-alpha + proj-public
        let (st, _, list_proj_res) = send_req(
            &state,
            Method::GET,
            "/api/projects?q=alpha",
            Some(&alice_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(list_proj_res["total"], 1);
        assert_eq!(list_proj_res["items"][0]["code"], "proj-alpha");
        assert_eq!(list_proj_res["items"][0]["my_role"], "owner");

        // ====================================================================
        // 6. `smp_` token lifecycle: once-only plaintext, zero hash/plaintext on GET,
        //    cross-project 403, governance block 403, revocation -> 401
        // ====================================================================
        let future_exp = (Utc::now() + Duration::hours(12)).to_rfc3339();
        let (st, _, tok_create_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/tokens",
            Some(&bob_jwt),
            None,
            Some(json!({
                "name": "ci-read-token",
                "scopes": "read",
                "expires_at": future_exp
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_plaintext = tok_create_res["plaintext_token"]
            .as_str()
            .expect("plaintext_token")
            .to_string();
        assert!(smp_plaintext.starts_with("smp_"));
        let smp_id = tok_create_res["token"]["id"]
            .as_str()
            .expect("token id")
            .to_string();

        // Also issue a write token to test governance blocking even on `write` scope
        let (st, _, write_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/tokens",
            Some(&bob_jwt),
            None,
            Some(json!({
                "name": "ci-write-token",
                "scopes": "write"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_write = write_tok_res["plaintext_token"]
            .as_str()
            .expect("write plaintext")
            .to_string();

        // List tokens: must NOT contain plaintext_token or token_hash
        let (st, _, tok_list_res) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/tokens",
            Some(&bob_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let tok_list_raw = tok_list_res.to_string();
        assert!(!tok_list_raw.contains(&smp_plaintext));
        assert!(!tok_list_raw.contains(&smp_write));
        assert!(!tok_list_raw.contains("token_hash"));
        assert!(!tok_list_raw.contains("plaintext_token"));

        // `read` token can GET proj-alpha and GET proj-alpha/members
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha",
            Some(&smp_plaintext),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/members",
            Some(&smp_plaintext),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // `read` or `write` token CANNOT access another project (404 to prevent existence oracle)
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/{proj_b_id}"),
            Some(&smp_plaintext),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // `write` token CANNOT perform governance or JWT-only operations -> 403
        for (method, path, payload) in [
            (Method::GET, "/api/auth/me", None),
            (Method::GET, "/api/projects", None),
            (
                Method::PATCH,
                "/api/projects/proj-alpha",
                Some(json!({ "name": "Hijacked" })),
            ),
            (Method::DELETE, "/api/projects/proj-alpha", None),
            (
                Method::POST,
                "/api/projects/proj-alpha/members",
                Some(json!({ "username": "charlie_pct", "role": "viewer" })),
            ),
            (Method::GET, "/api/projects/proj-alpha/tokens", None),
            (
                Method::POST,
                "/api/projects/proj-alpha/tokens",
                Some(json!({ "name": "escalate", "scopes": "write" })),
            ),
            (Method::GET, "/api/projects/proj-alpha/audit-logs", None),
        ] {
            let (st, _, _) =
                send_req(&state, method, path, Some(&smp_write), None, payload).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "expected 403 on {path}");
        }

        // Revoke `smp_id` -> immediate 401 server.token_invalid
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/tokens/{smp_id}"),
            Some(&bob_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, rev_tok_err) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha",
            Some(&smp_plaintext),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        assert_eq!(rev_tok_err["error"]["code"], "server.token_invalid");

        // ====================================================================
        // 7. System encrypted settings: PUT stores `smenc:`, GET masks, non-super_admin 403
        // ====================================================================
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/system/settings",
            Some(&alice_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Invalid setting key rejected -> 400
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/system/settings/bad%20key",
            Some(&super_jwt),
            None,
            Some(json!({ "value": "x", "is_secret": false })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _, put_sec_res) = send_req(
            &state,
            Method::PUT,
            "/api/system/settings/ai.openai.api_key",
            Some(&super_jwt),
            None,
            Some(json!({
                "value": "sk-live-super-secret-9999",
                "is_secret": true,
                "description": "OpenAI key"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(put_sec_res["setting"]["is_secret"], true);
        assert_eq!(put_sec_res["setting"]["has_value"], true);
        assert!(put_sec_res["setting"]["value_text"].is_null());
        assert_eq!(put_sec_res["setting"]["masked_hint"], "sk****99");

        // Inspect PostgreSQL row directly: value_text is NULL and value_ciphertext is valid smenc:
        let (db_val_text, db_val_ct): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT value_text, value_ciphertext FROM simmock_system_settings WHERE key = 'ai.openai.api_key'",
        )
        .fetch_one(&pool)
        .await
        .expect("fetch setting row from PG");
        assert!(db_val_text.is_none());
        let ct_str = db_val_ct.expect("ciphertext stored");
        assert!(ct_str.starts_with("smenc:"));
        let decrypted = crypto::decrypt_with_aad(
            TEST_MASTER_KEY,
            "system_settings",
            "simmock_system_settings:global:ai.openai.api_key",
            &ct_str,
        )
        .expect("decrypt stored setting");
        assert_eq!(decrypted, "sk-live-super-secret-9999");

        // Secret setting CANNOT be downgraded to plaintext without supplying a replacement value -> 400 (P2-12)
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/system/settings/ai.openai.api_key",
            Some(&super_jwt),
            None,
            Some(json!({ "is_secret": false })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Also store a non-secret setting
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/system/settings/site.title",
            Some(&super_jwt),
            None,
            Some(json!({
                "value": "SimMock Team",
                "is_secret": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // GET /api/system/settings never leaks plaintext secret or smenc: ciphertext
        let (st, _, list_settings_res) = send_req(
            &state,
            Method::GET,
            "/api/system/settings",
            Some(&super_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let settings_dump = list_settings_res.to_string();
        assert!(!settings_dump.contains("sk-live-super-secret-9999"));
        assert!(!settings_dump.contains("smenc:"));
        assert!(settings_dump.contains("SimMock Team"));

        // ====================================================================
        // 8. Audit logs retrieval + zero plaintext secret leakage + DELETE project FK survival
        // ====================================================================
        // Non-super-admin blocked from global audit logs
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/audit-logs",
            Some(&alice_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Project audit logs accessible to bob (admin)
        let (st, _, proj_audit_res) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/audit-logs?action=token.create",
            Some(&bob_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(proj_audit_res["total"].as_i64().unwrap_or(0) >= 2);
        let proj_audit_dump = proj_audit_res.to_string();
        assert!(!proj_audit_dump.contains(&smp_plaintext));
        assert!(!proj_audit_dump.contains(&smp_write));

        // Delete proj-alpha as owner (alice) — audit trail must persist without FK conflict!
        let (st, _, del_proj_res) = send_req(
            &state,
            Method::DELETE,
            "/api/projects/proj-alpha",
            Some(&alice_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(del_proj_res["ok"], true);

        let (st, _, global_audit_res) = send_req(
            &state,
            Method::GET,
            "/api/audit-logs?page=1&page_size=50",
            Some(&super_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let global_dump = global_audit_res.to_string();
        assert!(global_dump.contains("project.delete"));
        assert!(global_dump.contains(&proj_a_id));
        assert!(!global_dump.contains("SuperAdmin!2026"));
        assert!(!global_dump.contains("AliceNewPass!2026"));
        assert!(!global_dump.contains("sk-live-super-secret-9999"));
        assert!(!global_dump.contains(&smp_plaintext));
        assert!(!global_dump.contains(&smp_write));
        assert!(!global_dump.contains("smenc:"));

        // ====================================================================
        // 9. Oversized request body (> 1 MiB) -> 413 server.payload_too_large
        //    Verified via BOTH SimMockHttpService AND real TCP Incoming stream!
        // ====================================================================
        let oversized_str = "A".repeat(MAX_JSON_BODY_BYTES + 128);
        let (st, hdrs, err_413) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            Some("req-oversized-svc"),
            Some(json!({ "username": oversized_str, "password": "x" })),
        )
        .await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(err_413["error"]["code"], "server.payload_too_large");
        assert_eq!(err_413["error"]["request_id"], "req-oversized-svc");
        assert_eq!(
            hdrs.get("x-request-id").and_then(|v| v.to_str().ok()),
            Some("req-oversized-svc")
        );

        // Also test via real TCP listener + `handle_incoming_request`
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral TCP port");
        let addr = listener.local_addr().expect("local_addr");
        let state_srv = state.clone();
        let srv_task = tokio::spawn(async move {
            if let Ok((stream, peer)) = listener.accept().await {
                let io = TokioIo::new(stream);
                let svc = service_fn(move |req| {
                    let st = state_srv.clone();
                    async move { handle_incoming_request(st, Some(peer), req).await }
                });
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection(io, svc)
                    .await;
            }
        });

        let mut tcp = TcpStream::connect(addr).await.expect("connect to test TCP");
        let huge_payload = format!(
            "{{\"username\":\"{}\",\"password\":\"x\"}}",
            "B".repeat(MAX_JSON_BODY_BYTES + 64)
        );
        let raw_http = format!(
            "POST /api/auth/login HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Request-Id: tcp-413-test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            huge_payload.len(),
            huge_payload
        );
        let _ = tcp.write_all(raw_http.as_bytes()).await;
        let _ = tcp.shutdown().await;
        let mut resp_bytes = Vec::new();
        let _ = tcp.read_to_end(&mut resp_bytes).await;
        let resp_text = String::from_utf8_lossy(&resp_bytes);
        assert!(
            resp_text.starts_with("HTTP/1.1 413"),
            "expected HTTP/1.1 413 response, got: {resp_text}"
        );
        assert!(resp_text.contains("server.payload_too_large"));
        assert!(resp_text.contains("tcp-413-test"));

        let _ = srv_task.await;

        // ====================================================================
        // 10. Concurrency & Governance Hardening Regressions:
        //     - Percent-encoded versioned API path rejected cleanly
        //     - Admin password reset bumps token_version -> old JWT 401
        //     - Concurrent PATCH /api/projects avoids lost updates
        //     - 3-owner concurrent removal transfers `owner_id` cleanly
        //     - Last 2 active super_admins concurrent disable (zero deadlock)
        // ====================================================================
        let (st, _, enc_v_res) =
            send_req(&state, Method::GET, "/api/%761/health", None, None, None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(enc_v_res["error"]["code"], "server.not_found");

        let (st, _, super_me) =
            send_req(&state, Method::GET, "/api/auth/me", Some(&super_jwt), None, None).await;
        assert_eq!(st, StatusCode::OK);
        let super_id = super_me["user"]["id"]
            .as_str()
            .expect("super_id")
            .to_string();

        // Admin password reset invalidates old user JWT immediately
        let (st, _, bob_relogin) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({ "username": "bob_admin", "password": "BobPass!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let bob_old_jwt = bob_relogin["access_token"]
            .as_str()
            .expect("bob_old_jwt")
            .to_string();

        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/users/{bob_id}"),
            Some(&super_jwt),
            None,
            Some(json!({ "password": "BobResetPass!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, bob_revoked) = send_req(
            &state,
            Method::GET,
            "/api/auth/me",
            Some(&bob_old_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        assert_eq!(bob_revoked["error"]["code"], "server.session_revoked");

        // Create fresh project `proj-conc` (owner #1 = super_id), add alice & bob as owners (#2, #3)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            None,
            Some(json!({
                "code": "proj-conc",
                "name": "Initial Concurrent Project",
                "default_port": 9000
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        for uid in [&alice_id, &bob_id] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/proj-conc/members",
                Some(&super_jwt),
                None,
                Some(json!({ "user_id": uid, "role": "owner" })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        // Concurrent PATCH /api/projects/proj-conc: one updates name, one updates default_port
        let (p_res1, p_res2) = tokio::join!(
            send_req(
                &state,
                Method::PATCH,
                "/api/projects/proj-conc",
                Some(&super_jwt),
                None,
                Some(json!({ "name": "Alpha Concurrent Name" })),
            ),
            send_req(
                &state,
                Method::PATCH,
                "/api/projects/proj-conc",
                Some(&super_jwt),
                None,
                Some(json!({ "default_port": 9191 })),
            ),
        );
        assert_eq!(p_res1.0, StatusCode::OK);
        assert_eq!(p_res2.0, StatusCode::OK);
        let (st, _, proj_after_conc) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-conc",
            Some(&super_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(proj_after_conc["project"]["name"], "Alpha Concurrent Name");
        assert_eq!(proj_after_conc["project"]["default_port"], 9191);

        // Concurrent removal of super_id & alice_id -> bob_id MUST become `simmock_projects.owner_id`
        let del_super_path = format!("/api/projects/proj-conc/members/{super_id}");
        let del_alice_path = format!("/api/projects/proj-conc/members/{alice_id}");
        let (rem_super, rem_alice) = tokio::join!(
            send_req(
                &state,
                Method::DELETE,
                &del_super_path,
                Some(&super_jwt),
                None,
                None,
            ),
            send_req(
                &state,
                Method::DELETE,
                &del_alice_path,
                Some(&super_jwt),
                None,
                None,
            ),
        );
        assert_eq!(rem_super.0, StatusCode::OK);
        assert_eq!(rem_alice.0, StatusCode::OK);

        let db_owner_id: Uuid = sqlx::query_scalar(
            "SELECT owner_id FROM simmock_projects WHERE code = 'proj-conc'",
        )
        .fetch_one(&state.pool)
        .await
        .expect("fetch owner_id after concurrent removal");
        assert_eq!(db_owner_id.to_string(), bob_id);

        // Concurrent disable of the only 2 active super_admins (super_admin & sa2):
        // zero 500 deadlock; one succeeds (200) and one is blocked (409)!
        let (st, _, sa2_res) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            None,
            Some(json!({
                "username": "sa2_admin",
                "password": "SecondSuper!2026",
                "is_super_admin": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let sa2_id = sa2_res["user"]["id"].as_str().expect("sa2_id").to_string();

        let (st, _, sa2_login) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(json!({ "username": "sa2_admin", "password": "SecondSuper!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let sa2_jwt = sa2_login["access_token"]
            .as_str()
            .expect("sa2_jwt")
            .to_string();

        let sa1_patch_path = format!("/api/users/{super_id}");
        let sa2_patch_path = format!("/api/users/{sa2_id}");
        let (sa_res1, sa_res2) = tokio::join!(
            send_req(
                &state,
                Method::PATCH,
                &sa1_patch_path,
                Some(&sa2_jwt),
                None,
                Some(json!({ "is_disabled": true })),
            ),
            send_req(
                &state,
                Method::PATCH,
                &sa2_patch_path,
                Some(&super_jwt),
                None,
                Some(json!({ "is_disabled": true })),
            ),
        );
        let mut statuses = [sa_res1.0, sa_res2.0];
        statuses.sort_by_key(|s| s.as_u16());
        assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);

        // Keep Infallible imported cleanly in case test inspects type
        let _: fn() -> Result<(), Infallible> = || Ok(());
    });

    let join_res = handle.await;
    db.cleanup().await;

    if let Err(err) = join_res {
        std::panic::resume_unwind(err.into_panic());
    }
}

#[tokio::test]
async fn rbac_visibility_email_masking_and_oracle_regressions_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);

    let handle = tokio::spawn(async move {
        let (st, _, setup_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/setup",
            None,
            None,
            Some(json!({
                "username": "superadmin",
                "password": "SuperAdmin!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();

        for (uname, pwd, email) in [
            ("alice_owner", "AlicePass!2026", "alice@example.com"),
            ("bob_admin", "BobPass!2026", "bob@example.com"),
            ("dave_viewer", "DavePass!2026", "dave@example.com"),
            ("frank_member", "FrankPass!2026", "frank@example.com"),
            ("eve_outsider", "EvePass!2026", "eve@example.com"),
        ] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/users",
                Some(&super_jwt),
                None,
                Some(json!({ "username": uname, "password": pwd, "email": email })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        let mut jwts = std::collections::HashMap::new();
        for (uname, pwd) in [
            ("alice_owner", "AlicePass!2026"),
            ("bob_admin", "BobPass!2026"),
            ("dave_viewer", "DavePass!2026"),
            ("eve_outsider", "EvePass!2026"),
        ] {
            let (st, _, login_res) = send_req(
                &state,
                Method::POST,
                "/api/auth/login",
                None,
                None,
                Some(json!({ "username": uname, "password": pwd })),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            jwts.insert(uname, login_res["access_token"].as_str().unwrap().to_string());
        }
        let alice_jwt = &jwts["alice_owner"];
        let bob_jwt = &jwts["bob_admin"];
        let dave_jwt = &jwts["dave_viewer"];
        let eve_jwt = &jwts["eve_outsider"];

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(alice_jwt),
            None,
            Some(json!({ "code": "priv-reg", "name": "Private Reg" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        for (uname, role) in [
            ("bob_admin", "admin"),
            ("dave_viewer", "viewer"),
            ("frank_member", "member"),
        ] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/priv-reg/members",
                Some(alice_jwt),
                None,
                Some(json!({ "username": uname, "role": role })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        // P2-20: Non-member user accessing private project returns 404 (not 403)
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/projects/priv-reg",
            Some(eve_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // P1-12: Admin CANNOT toggle is_public or is_disabled (403); Owner CAN (200)
        for payload in [json!({ "is_public": true }), json!({ "is_disabled": true })] {
            let (st, _, _) = send_req(
                &state,
                Method::PATCH,
                "/api/projects/priv-reg",
                Some(bob_jwt),
                None,
                Some(payload),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
        }
        // Admin CAN update non-privileged fields while echoing current is_public=false
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            "/api/projects/priv-reg",
            Some(bob_jwt),
            None,
            Some(json!({ "name": "Private Reg Updated", "is_public": false })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            "/api/projects/priv-reg",
            Some(alice_jwt),
            None,
            Some(json!({ "is_public": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // P1-13: Admin sees all emails; Viewer sees own email and null for others
        let (st, _, bob_members) = send_req(
            &state,
            Method::GET,
            "/api/projects/priv-reg/members",
            Some(bob_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let frank_as_admin = bob_members["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["username"] == "frank_member")
            .unwrap();
        assert_eq!(frank_as_admin["email"], json!("frank@example.com"));

        let (st, _, dave_members) = send_req(
            &state,
            Method::GET,
            "/api/projects/priv-reg/members",
            Some(dave_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let frank_as_viewer = dave_members["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["username"] == "frank_member")
            .unwrap();
        assert!(frank_as_viewer["email"].is_null());
        let dave_self = dave_members["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["username"] == "dave_viewer")
            .unwrap();
        assert_eq!(dave_self["email"], json!("dave@example.com"));

        // P2-3: Manual endpoint serves English when ?lang=en is passed
        let (st, _, manual_en) = send_req(
            &state,
            Method::GET,
            "/api/template/manual?lang=en",
            Some(dave_jwt),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(manual_en["lang"], json!("en"));
        assert!(!manual_en["content"].as_str().unwrap().is_empty());
    });

    let join_res = handle.await;
    db.cleanup().await;
    if let Err(err) = join_res {
        std::panic::resume_unwind(err.into_panic());
    }
}
