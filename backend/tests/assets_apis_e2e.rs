use std::net::SocketAddr;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use bytes::Bytes;
use http::header::{ALLOW, AUTHORIZATION, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, ETAG, IF_MATCH};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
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
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-assets-apis-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-assets-2026";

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
        let db_name = format!("simmock_e2e_aa_{}", &suffix[..10]);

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

async fn send_raw(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Bytes) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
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
    let (status, headers, raw_bytes) =
        send_raw(state, method, uri, token, extra_headers, body).await;
    let json_val: Value =
        serde_json::from_slice(&raw_bytes).expect("response body must be valid JSON");
    (status, headers, json_val)
}

#[tokio::test]
async fn directories_apis_examples_assets_and_logs_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        // ====================================================================
        // 0. Bootstrap super_admin, users (member, viewer, admin), two projects, tokens
        // ====================================================================
        let (st, _, setup_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/setup",
            None,
            &[],
            Some(json!({
                "username": "superadmin",
                "password": "SuperAdmin!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();

        let mut user_tokens = std::collections::HashMap::new();
        let mut user_ids = std::collections::HashMap::new();
        for uname in ["alice_admin", "bob_member", "carol_viewer"] {
            let (st, _, res) = send_req(
                &state,
                Method::POST,
                "/api/users",
                Some(&super_jwt),
                &[],
                Some(json!({
                    "username": uname,
                    "password": "Password!2026"
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            user_ids.insert(uname, res["user"]["id"].as_str().unwrap().to_string());

            let (st, _, login_res) = send_req(
                &state,
                Method::POST,
                "/api/auth/login",
                None,
                &[],
                Some(json!({
                    "username": uname,
                    "password": "Password!2026"
                })),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            user_tokens.insert(uname, login_res["access_token"].as_str().unwrap().to_string());
        }

        let admin_jwt = &user_tokens["alice_admin"];
        let member_jwt = &user_tokens["bob_member"];
        let viewer_jwt = &user_tokens["carol_viewer"];

        // Create Project A (owned by alice_admin) and Project B (owned by superadmin)
        let (st, _, proj_a_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(admin_jwt),
            &[],
            Some(json!({
                "code": "proj-alpha",
                "name": "Alpha Mock Project"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_a_id = proj_a_res["project"]["id"].as_str().unwrap().to_string();

        let (st, _, proj_b_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({
                "code": "proj-beta",
                "name": "Beta Isolated Project"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_b_id = proj_b_res["project"]["id"].as_str().unwrap().to_string();

        // Add bob_member (member) and carol_viewer (viewer) to Project A
        for (uname, role) in [("bob_member", "member"), ("carol_viewer", "viewer")] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/proj-alpha/members",
                Some(admin_jwt),
                &[],
                Some(json!({
                    "user_id": user_ids[uname],
                    "role": role
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        // Issue smp_ read & write tokens for Project A
        let (st, _, read_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/tokens",
            Some(admin_jwt),
            &[],
            Some(json!({ "name": "ci-read", "scope": "read" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_read = read_tok_res["plaintext_token"].as_str().unwrap().to_string();

        let (st, _, write_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/tokens",
            Some(admin_jwt),
            &[],
            Some(json!({ "name": "ci-write", "scope": "write" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_write = write_tok_res["plaintext_token"].as_str().unwrap().to_string();

        // ====================================================================
        // 1. Directory Hierarchy + Normalization + Cycle Detection + Isolation
        // ====================================================================
        // Viewer & read token cannot create directory
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(viewer_jwt),
            &[],
            Some(json!({ "name": "Orders" })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(&smp_read),
            &[],
            Some(json!({ "name": "Orders" })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Traversal rejected
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(member_jwt),
            &[],
            Some(json!({ "name": "Bad", "path": "/orders/../secrets" })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Create root dir with messy slashes -> normalized to `/orders`
        let (st, _, dir_root) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(member_jwt),
            &[],
            Some(json!({
                "name": "Orders",
                "path": "//orders///",
                "sort_order": 1
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(dir_root["directory"]["path"], "/orders");
        let dir_root_id = dir_root["directory"]["id"].as_str().unwrap().to_string();
        let dir_root_hash = dir_root["directory"]["canonical_hash"].as_str().unwrap().to_string();
        assert_eq!(dir_root_hash.len(), 64);

        // Duplicate path -> 409
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(member_jwt),
            &[],
            Some(json!({ "name": "Orders Dup", "path": "/orders" })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Create child dir (omitted path -> derived `/orders/Items`) and grandchild
        let (st, _, dir_child) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(member_jwt),
            &[],
            Some(json!({
                "name": "Items",
                "parent_id": dir_root_id,
                "sort_order": 2
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(dir_child["directory"]["path"], "/orders/Items");
        let dir_child_id = dir_child["directory"]["id"].as_str().unwrap().to_string();

        let (st, _, dir_grand) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(&smp_write),
            &[],
            Some(json!({
                "name": "SubItems",
                "parent_id": dir_child_id,
                "path": "/orders/items/sub"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dir_grand_id = dir_grand["directory"]["id"].as_str().unwrap().to_string();

        // Cycle detection: self-parent -> 422
        let (st, _, err_self) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/directories/{dir_root_id}"),
            Some(member_jwt),
            &[],
            Some(json!({ "parent_id": dir_root_id })),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err_self["error"]["code"], "server.directory_cycle");

        // Cycle detection: descendant (grandchild) as parent of root -> 422
        let (st, _, err_desc) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/directories/{dir_root_id}"),
            Some(member_jwt),
            &[],
            Some(json!({ "parent_id": dir_grand_id })),
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err_desc["error"]["code"], "server.directory_cycle");

        // Cross-project directory isolation -> 404
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/{proj_b_id}/directories/{dir_root_id}"),
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "Hijack" })),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let (st, _, dirs_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/directories",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(dirs_list["items"].as_array().unwrap().len(), 3);

        // ====================================================================
        // 2. Multi-Protocol APIs CRUD + Fuzzy Search + Deterministic Hash
        // ====================================================================
        let protocols_to_create = [
            ("http", "get", "/api/orders/100%_off", "Get Order 100%_off", Some(dir_root_id.as_str()), None),
            ("graphql", "post", "/graphql", "GraphQL Gateway", Some(dir_child_id.as_str()), None),
            ("sse", "get", "/events/orders", "Order Stream SSE", None, None),
            ("websocket", "get", "/ws/chat", "Realtime Chat WS", None, None),
            (
                "grpc",
                "post",
                "/orders.OrderService/CreateOrder",
                "CreateOrder RPC",
                Some(dir_root_id.as_str()),
                Some(json!({
                    "proto_asset_key": "orders_proto",
                    "service": "orders.OrderService",
                    "method_name": "CreateOrder",
                    "call_type": "unary"
                })),
            ),
        ];

        let mut api_ids = Vec::new();
        for (proto, method, path, name, dir_id, grpc_spec) in protocols_to_create {
            let mut payload = json!({
                "protocol": proto,
                "method": method,
                "path": path,
                "name": name,
                "match_type": "exact",
                "pre_steps": [],
                "post_steps": [],
                "assertions": []
            });
            if let Some(did) = dir_id {
                payload["directory_id"] = json!(did);
            }
            if let Some(gs) = grpc_spec {
                payload["grpc_spec"] = gs;
            }
            let (st, _, res) = send_req(
                &state,
                Method::POST,
                "/api/projects/proj-alpha/apis",
                Some(member_jwt),
                &[],
                Some(payload),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED, "create {proto} api failed: {res}");
            assert_eq!(res["api"]["method"], method.to_ascii_uppercase());
            assert_eq!(res["api"]["canonical_hash"].as_str().unwrap().len(), 64);
            api_ids.push(res["api"]["id"].as_str().unwrap().to_string());
        }

        let http_api_id = api_ids[0].clone();
        let grpc_api_id = api_ids[4].clone();

        // Duplicate route -> 409
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/apis",
            Some(member_jwt),
            &[],
            Some(json!({
                "protocol": "http",
                "method": "GET",
                "path": "/api/orders/100%_off",
                "name": "Duplicate Route"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Fuzzy search `q=100%_off` properly escapes `%` and `_`
        let (st, _, q_res) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/apis?q=100%25_off",
            Some(&smp_read),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(q_res["total"], 1);
        assert_eq!(q_res["items"][0]["id"], http_api_id);

        // Filter by protocol=grpc & directory_id
        let (st, _, grpc_list) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis?protocol=grpc&directory_id={dir_root_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(grpc_list["total"], 1);
        assert_eq!(grpc_list["items"][0]["id"], grpc_api_id);

        // Deterministic canonical_hash check on PATCH no-op vs change
        let (st, _, get_before) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let hash_before = get_before["api"]["canonical_hash"].as_str().unwrap().to_string();

        let (st, _, patch_noop) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}"),
            Some(member_jwt),
            &[],
            Some(json!({ "name": "Get Order 100%_off" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(patch_noop["api"]["canonical_hash"], hash_before);

        let (st, _, patch_changed) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}"),
            Some(member_jwt),
            &[],
            Some(json!({ "priority": 42 })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_ne!(patch_changed["api"]["canonical_hash"], hash_before);

        // ====================================================================
        // 3. Examples Optimistic Lock, is_default Exclusivity, >50 Trim & Rollback
        // ====================================================================
        let (st, hdrs, ex1_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples"),
            Some(member_jwt),
            &[],
            Some(json!({
                "name": "Example One",
                "status_code": 200,
                "response_body": "{\"ok\":true,\"v\":1}",
                "is_default": true,
                "sort_order": 1
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(hdrs.get(ETAG).and_then(|v| v.to_str().ok()), Some("\"1\""));
        assert_eq!(ex1_res["example"]["latest_version_no"], 1);
        assert_eq!(ex1_res["example"]["is_default"], true);
        let ex1_id = ex1_res["example"]["id"].as_str().unwrap().to_string();

        // Create Example Two with is_default=true -> Example One's is_default becomes false
        let (st, _, ex2_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples"),
            Some(&smp_write),
            &[],
            Some(json!({
                "name": "Example Two",
                "status_code": 201,
                "response_body": "{\"created\":true}",
                "is_default": true,
                "sort_order": 2
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ex2_id = ex2_res["example"]["id"].as_str().unwrap().to_string();

        let (st, hdrs, ex1_after_default) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hdrs.get(ETAG).and_then(|v| v.to_str().ok()), Some("\"1\""));
        assert_eq!(ex1_after_default["example"]["is_default"], false);

        // Malformed If-Match -> 400
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}"),
            Some(member_jwt),
            &[("if-match", "not-an-integer")],
            Some(json!({ "status_code": 202 })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Stale If-Match -> 409 server.version_conflict
        let (st, _, conflict_res) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}"),
            Some(member_jwt),
            &[("if-match", "\"99\"")],
            Some(json!({ "status_code": 202 })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(conflict_res["error"]["code"], "server.version_conflict");

        // Stale body expected_version_no -> 409
        let (st, _, conflict_body_res) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}"),
            Some(member_jwt),
            &[],
            Some(json!({ "expected_version_no": 0, "status_code": 202 })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(conflict_body_res["error"]["code"], "server.version_conflict");

        // Valid PATCH with weak ETag W/"1" -> increments to 2
        let (st, hdrs, patch_ex1) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}"),
            Some(member_jwt),
            &[("if-match", "W/\"1\"")],
            Some(json!({
                "status_code": 202,
                "response_body": "{\"ok\":true,\"v\":2}",
                "is_default": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hdrs.get(ETAG).and_then(|v| v.to_str().ok()), Some("\"2\""));
        assert_eq!(patch_ex1["example"]["latest_version_no"], 2);
        assert_eq!(patch_ex1["example"]["is_default"], true);

        // Verify ex2 is_default was cleared
        let (st, _, ex2_check) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex2_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ex2_check["example"]["is_default"], false);

        // Perform 54 more updates (versions 3..=56) -> rolling trim must keep max 50 versions (7..=56)
        for v in 3..=56 {
            let expected = v - 1;
            let etag_hdr = format!("\"{expected}\"");
            let (st, hdrs, upd) = send_req(
                &state,
                Method::PATCH,
                &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}"),
                Some(member_jwt),
                &[("if-match", &etag_hdr)],
                Some(json!({
                    "expected_version_no": expected,
                    "response_body": format!("{{\"ok\":true,\"v\":{v}}}")
                })),
            )
            .await;
            assert_eq!(st, StatusCode::OK, "update v{v} failed: {upd}");
            assert_eq!(
                hdrs.get(ETAG).and_then(|val| val.to_str().ok()),
                Some(format!("\"{v}\"").as_str())
            );
        }

        let (st, _, vers_list) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}/versions"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let vers_arr = vers_list["items"].as_array().unwrap();
        assert_eq!(vers_arr.len(), 50, "rolling trim must retain at most 50 versions");
        assert_eq!(vers_arr[0]["version_no"], 56);
        assert_eq!(vers_arr[49]["version_no"], 7);

        // Rollback to version 50 -> creates version 57 with source='rollback' & restores v50 body
        let (st, hdrs, rb_res) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}/versions/50/rollback"
            ),
            Some(member_jwt),
            &[(IF_MATCH.as_str(), "\"56\"")],
            Some(json!({})),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hdrs.get(ETAG).and_then(|v| v.to_str().ok()), Some("\"57\""));
        assert_eq!(rb_res["example"]["latest_version_no"], 57);
        assert_eq!(rb_res["example"]["response_body"], "{\"ok\":true,\"v\":50}");

        let (st, _, vers_after_rb) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}/versions"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let vers_after_arr = vers_after_rb["items"].as_array().unwrap();
        assert_eq!(vers_after_arr.len(), 50);
        assert_eq!(vers_after_arr[0]["version_no"], 57);
        assert_eq!(vers_after_arr[0]["source"], "rollback");

        // ====================================================================
        // 4. Content-Addressed Assets + Deduplication + Binary Download
        // ====================================================================
        let proto_text = "syntax = \"proto3\";\npackage orders;\nmessage Order { string id = 1; }\n";
        let (st, _, proto_asset) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/assets",
            Some(member_jwt),
            &[],
            Some(json!({
                "asset_key": "orders_proto",
                "kind": "proto",
                "name": "Orders Proto",
                "relative_path": "protos/orders.proto",
                "filename": "orders.proto",
                "content_text": proto_text
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proto_asset_id = proto_asset["asset"]["id"].as_str().unwrap().to_string();
        let proto_object_id = proto_asset["asset"]["object_id"].as_str().unwrap().to_string();

        // Duplicate asset_key -> 409
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/assets",
            Some(member_jwt),
            &[],
            Some(json!({
                "asset_key": "orders_proto",
                "kind": "proto",
                "name": "Orders Proto Duplicate Key",
                "filename": "orders2.proto",
                "content_text": proto_text
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Upload binary asset via base64 + second asset with IDENTICAL bytes -> must share same object_id!
        let raw_bin: Vec<u8> = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x01, 0x02];
        let b64_bin = BASE64_STANDARD.encode(&raw_bin);

        let (st, _, bin1) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/assets",
            Some(&smp_write),
            &[],
            Some(json!({
                "asset_key": "logo_a",
                "kind": "mock_attachment",
                "name": "Logo A",
                "filename": "logo-a.png",
                "mime_type": "image/png",
                "delivery": "inline",
                "content_b64": b64_bin
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let bin1_id = bin1["asset"]["id"].as_str().unwrap().to_string();
        let bin1_obj_id = bin1["asset"]["object_id"].as_str().unwrap().to_string();

        let (st, _, bin2) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/assets",
            Some(member_jwt),
            &[],
            Some(json!({
                "asset_key": "logo_b",
                "kind": "mock_attachment",
                "name": "Logo B",
                "filename": "logo-b.png",
                "mime_type": "image/png",
                "content_b64": BASE64_STANDARD.encode(&raw_bin)
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(
            bin2["asset"]["object_id"].as_str().unwrap(),
            bin1_obj_id,
            "identical bytes must deduplicate to the same simmock_storage_objects row"
        );
        assert_ne!(proto_object_id, bin1_obj_id);

        // Download raw bytes with ?download=true
        let (st, hdrs, downloaded_bytes) = send_raw(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/assets/{bin1_id}?download=true"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(downloaded_bytes.as_ref(), raw_bin.as_slice());
        assert_eq!(
            hdrs.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("image/png")
        );
        let disp = hdrs
            .get(CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(disp.starts_with("inline; filename=\"logo-a.png\""));
        assert_eq!(
            hdrs.get("x-content-type-options").and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );

        // Proto ?include_content=true
        let (st, _, proto_with_content) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/assets/{proto_asset_id}?include_content=true"),
            Some(&smp_read),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(proto_with_content["content_text"], proto_text);

        // Register URL asset
        let (st, _, url_asset) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/assets",
            Some(member_jwt),
            &[],
            Some(json!({
                "asset_key": "ext_avatar",
                "kind": "url",
                "name": "External Avatar",
                "filename": "avatar.png",
                "url": "https://cdn.example.com/avatar.png"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert!(url_asset["asset"]["object_id"].is_null());

        // URL asset ?download=true -> 404
        let url_asset_id = url_asset["asset"]["id"].as_str().unwrap().to_string();
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/assets/{url_asset_id}?download=true"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // List assets with ?kind=mock_attachment
        let (st, _, att_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/assets?kind=mock_attachment",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(att_list["items"].as_array().unwrap().len(), 2);

        // ====================================================================
        // 5. Partitioned Request Logs Query / Detail / RBAC Clear + Audit
        // ====================================================================
        let proj_a_uuid = Uuid::parse_str(&proj_a_id).unwrap();
        let proj_b_uuid = Uuid::parse_str(&proj_b_id).unwrap();
        let http_api_uuid = Uuid::parse_str(&http_api_id).unwrap();
        let ex1_uuid = Uuid::parse_str(&ex1_id).unwrap();

        let log1_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_request_logs (
                project_id, api_id, example_id, protocol, api_name, example_name,
                request_method, request_path, request_headers, request_query, request_body,
                response_status, response_headers, response_body, latency_ms, delay_ms, total_ms,
                client_ip, matched_rule
            )
            VALUES (
                $1, $2, $3, 'http', 'Get Order 100%_off', 'Example One',
                'GET', '/api/orders/100%_off', '{"accept":"application/json"}'::jsonb, '{}'::jsonb, '',
                200, '{"content-type":"application/json"}'::jsonb, '{"ok":true}', 3, 0, 3,
                '127.0.0.1', 'exact'
            )
            RETURNING id
            "#,
        )
        .bind(proj_a_uuid)
        .bind(http_api_uuid)
        .bind(ex1_uuid)
        .fetch_one(&pool)
        .await
        .expect("insert log 1");

        // Second log in Project A (status 404, grpc) and third in Project B (isolation)
        sqlx::query(
            r#"
            INSERT INTO simmock_request_logs (
                project_id, protocol, api_name, request_method, request_path, response_status
            )
            VALUES
                ($1, 'grpc', 'CreateOrder RPC', 'POST', '/orders.OrderService/CreateOrder', 404),
                ($2, 'http', 'Other Project API', 'GET', '/beta/ping', 200)
            "#,
        )
        .bind(proj_a_uuid)
        .bind(proj_b_uuid)
        .execute(&pool)
        .await
        .expect("insert additional logs");

        // Viewer can list & filter logs
        let (st, _, logs_all) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/logs",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(logs_all["total"], 2);

        let (st, _, logs_filtered) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/logs?protocol=http&status=200&api_id={http_api_id}&q=100%25_off"),
            Some(&smp_read),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(logs_filtered["total"], 1);
        assert_eq!(logs_filtered["items"][0]["id"], log1_id.to_string());

        // Detail endpoint
        let (st, _, log_detail) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/logs/{log1_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(log_detail["log"]["response_body"], "{\"ok\":true}");

        // RBAC on DELETE /logs: viewer, member, and smp_write MUST be rejected with 403
        for tok in [viewer_jwt.as_str(), member_jwt.as_str(), smp_write.as_str()] {
            let (st, _, _) = send_req(
                &state,
                Method::DELETE,
                "/api/projects/proj-alpha/logs",
                Some(tok),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
        }

        // Admin can DELETE /logs and audit log is recorded
        let (st, _, clear_res) = send_req(
            &state,
            Method::DELETE,
            "/api/projects/proj-alpha/logs",
            Some(admin_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(clear_res["deleted_count"], 2);

        // Verify Project B's log is untouched
        let (st, _, proj_b_logs) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-beta/logs",
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(proj_b_logs["total"], 1);

        // Verify audit log recorded `request_logs.clear`
        let (st, _, audit_res) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/audit-logs?action=request_logs.clear",
            Some(admin_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(audit_res["total"], 1);
        assert_eq!(audit_res["items"][0]["detail"]["deleted_count"], 2);

        // ====================================================================
        // 6. Concurrency, 405 Method Not Allowed, IDOR & Edge-Case Hardening
        // ====================================================================
        // 6a. Concurrent directory move cycle race (dir_a <-> dir_b)
        let (st, _, dir_a_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(member_jwt),
            &[],
            Some(json!({ "name": "ConcA", "path": "/conc-a" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dir_a_id = dir_a_res["directory"]["id"].as_str().unwrap().to_string();

        let (st, _, dir_b_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(member_jwt),
            &[],
            Some(json!({ "name": "ConcB", "path": "/conc-b" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dir_b_id = dir_b_res["directory"]["id"].as_str().unwrap().to_string();

        let patch_a_uri = format!("/api/projects/proj-alpha/directories/{dir_a_id}");
        let patch_b_uri = format!("/api/projects/proj-alpha/directories/{dir_b_id}");
        let ((st_a, _, _), (st_b, _, _)) = tokio::join!(
            send_req(
                &state,
                Method::PATCH,
                &patch_a_uri,
                Some(member_jwt),
                &[],
                Some(json!({ "parent_id": dir_b_id })),
            ),
            send_req(
                &state,
                Method::PATCH,
                &patch_b_uri,
                Some(member_jwt),
                &[],
                Some(json!({ "parent_id": dir_a_id })),
            ),
        );
        let statuses = [st_a, st_b];
        assert!(
            statuses.contains(&StatusCode::OK) && statuses.contains(&StatusCode::UNPROCESSABLE_ENTITY),
            "expected one 200 and one 422 on concurrent directory cycle race, got {statuses:?}"
        );
        // Verify acyclic state in DB
        let a_parent: Option<Uuid> =
            sqlx::query_scalar("SELECT parent_id FROM simmock_directories WHERE id = $1")
                .bind(Uuid::parse_str(&dir_a_id).unwrap())
                .fetch_one(&pool)
                .await
                .unwrap();
        let b_parent: Option<Uuid> =
            sqlx::query_scalar("SELECT parent_id FROM simmock_directories WHERE id = $1")
                .bind(Uuid::parse_str(&dir_b_id).unwrap())
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            !(a_parent == Some(Uuid::parse_str(&dir_b_id).unwrap())
                && b_parent == Some(Uuid::parse_str(&dir_a_id).unwrap())),
            "directory tree must remain acyclic"
        );

        // 6b. Concurrent Example PATCH optimistic lock (same If-Match -> 1x 200, 1x 409)
        let conc_patch_uri =
            format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex1_id}");
        let ((st_p1, _, body_p1), (st_p2, _, body_p2)) = tokio::join!(
            send_req(
                &state,
                Method::PATCH,
                &conc_patch_uri,
                Some(member_jwt),
                &[("if-match", "\"57\"")],
                Some(json!({ "response_body": "{\"race\":1}" })),
            ),
            send_req(
                &state,
                Method::PATCH,
                &conc_patch_uri,
                Some(member_jwt),
                &[("if-match", "\"57\"")],
                Some(json!({ "response_body": "{\"race\":2}" })),
            ),
        );
        match (st_p1, st_p2) {
            (StatusCode::OK, StatusCode::CONFLICT) => {
                assert_eq!(body_p2["error"]["code"], "server.version_conflict");
            }
            (StatusCode::CONFLICT, StatusCode::OK) => {
                assert_eq!(body_p1["error"]["code"], "server.version_conflict");
            }
            other => panic!("expected one 200 and one 409 on concurrent PATCH, got {other:?}"),
        }

        // 6c. Concurrent is_default = true -> strictly 1 default example per API
        let (st, _, ex_def_a) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/apis/{grpc_api_id}/examples"),
            Some(member_jwt),
            &[],
            Some(json!({ "name": "DefA", "is_default": false })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ex_def_a_id = ex_def_a["example"]["id"].as_str().unwrap().to_string();

        let (st, _, ex_def_b) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/apis/{grpc_api_id}/examples"),
            Some(member_jwt),
            &[],
            Some(json!({ "name": "DefB", "is_default": false })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ex_def_b_id = ex_def_b["example"]["id"].as_str().unwrap().to_string();

        let uri_da = format!("/api/projects/proj-alpha/apis/{grpc_api_id}/examples/{ex_def_a_id}");
        let uri_db = format!("/api/projects/proj-alpha/apis/{grpc_api_id}/examples/{ex_def_b_id}");
        let ((st_da, _, _), (st_db, _, _)) = tokio::join!(
            send_req(
                &state,
                Method::PATCH,
                &uri_da,
                Some(member_jwt),
                &[],
                Some(json!({ "is_default": true })),
            ),
            send_req(
                &state,
                Method::PATCH,
                &uri_db,
                Some(member_jwt),
                &[],
                Some(json!({ "is_default": true })),
            ),
        );
        assert_eq!(st_da, StatusCode::OK);
        assert_eq!(st_db, StatusCode::OK);

        let default_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_api_examples WHERE api_id = $1 AND is_default = TRUE",
        )
        .bind(Uuid::parse_str(&grpc_api_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            default_count, 1,
            "concurrent is_default=true updates must leave strictly 1 default example"
        );

        // 6d. 405 Method Not Allowed + Allow header checks
        for (method, path, expected_allow) in [
            (Method::PUT, "/api/projects/proj-alpha/directories".to_string(), "GET, POST"),
            (Method::POST, "/api/projects/proj-alpha/logs".to_string(), "GET, DELETE"),
            (
                Method::PUT,
                format!("/api/projects/proj-alpha/apis/{http_api_id}"),
                "GET, PATCH, DELETE",
            ),
            (
                Method::POST,
                format!("/api/projects/proj-alpha/assets/{proto_asset_id}"),
                "GET, DELETE",
            ),
        ] {
            let (st, hdrs, err_body) =
                send_req(&state, method, &path, Some(member_jwt), &[], None).await;
            assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
            assert_eq!(err_body["error"]["code"], "server.method_not_allowed");
            assert_eq!(
                hdrs.get(ALLOW).and_then(|v| v.to_str().ok()),
                Some(expected_allow)
            );
        }

        // 6e. Assets security validation (relative_path & filename)
        for bad_rel in ["../etc/passwd", "protos\\orders.proto", "/leading/slash"] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/proj-alpha/assets",
                Some(member_jwt),
                &[],
                Some(json!({
                    "asset_key": "bad_rel_key",
                    "kind": "proto",
                    "name": "Bad Rel",
                    "relative_path": bad_rel,
                    "filename": "ok.proto",
                    "content_text": "syntax = \"proto3\";"
                })),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for relative_path={bad_rel}");
        }

        for bad_fname in ["bad\"quote.bin", "bad/slash.bin", "bad\r\ncrlf.bin"] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/proj-alpha/assets",
                Some(member_jwt),
                &[],
                Some(json!({
                    "asset_key": "bad_fname_key",
                    "kind": "proto",
                    "name": "Bad Filename",
                    "filename": bad_fname,
                    "content_text": "syntax = \"proto3\";"
                })),
            )
            .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for filename={bad_fname}");
        }

        // 6f. Cross-project IDOR -> 404 (apis, examples, assets, logs)
        for idor_path in [
            format!("/api/projects/{proj_b_id}/apis/{http_api_id}"),
            format!("/api/projects/{proj_b_id}/apis/{http_api_id}/examples/{ex1_id}"),
            format!("/api/projects/{proj_b_id}/assets/{proto_asset_id}"),
            format!("/api/projects/{proj_b_id}/logs/{log1_id}"),
        ] {
            let (st, _, _) =
                send_req(&state, Method::GET, &idor_path, Some(&super_jwt), &[], None).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "expected 404 IDOR for {idor_path}");
        }

        // 6g. Validation: API path control char rejected (while regex backslash allowed), delay_min > delay_max -> 400, double-option explicit null clears sse_events & delay_min
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/apis",
            Some(member_jwt),
            &[],
            Some(json!({
                "protocol": "http",
                "method": "GET",
                "path": "/bad\nctrl",
                "name": "Bad Ctrl Path"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/apis",
            Some(member_jwt),
            &[],
            Some(json!({
                "protocol": "http",
                "method": "GET",
                "path": "^/orders/\\d+$",
                "match_type": "regex",
                "name": "Regex Orders"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples"),
            Some(member_jwt),
            &[],
            Some(json!({
                "name": "Invalid Delay Range",
                "delay_min": 500,
                "delay_max": 100
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _, dbl_ex) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples"),
            Some(member_jwt),
            &[],
            Some(json!({
                "name": "Nullable Fields Example",
                "delay_min": 50,
                "delay_max": 200,
                "sse_events": [{ "event": "ping", "data": "1", "delay_ms": 0 }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dbl_ex_id = dbl_ex["example"]["id"].as_str().unwrap().to_string();
        assert_eq!(dbl_ex["example"]["delay_min"], 50);
        assert!(dbl_ex["example"]["sse_events"].is_array());

        let (st, _, dbl_cleared) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{dbl_ex_id}"),
            Some(member_jwt),
            &[],
            Some(json!({
                "delay_min": null,
                "sse_events": null
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(dbl_cleared["example"]["delay_min"].is_null());
        assert!(dbl_cleared["example"]["sse_events"].is_null());

        // Clean up DELETE endpoints smoke check
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/assets/{proto_asset_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/apis/{http_api_id}/examples/{ex2_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/apis/{grpc_api_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/directories/{dir_root_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    });

    let test_result = handle.await;
    db.cleanup().await;
    test_result.expect("E2E test task panicked");
}

async fn send_raw_bytes(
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
        Some(SocketAddr::from(([127, 0, 0, 1], 42425))),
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

#[tokio::test]
async fn binary_asset_upload_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);

    let handle = tokio::spawn(async move {
        let (st, _, setup_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/setup",
            None,
            &[],
            Some(json!({
                "username": "superadmin",
                "password": "SuperAdmin!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();

        let (st, _, viewer_user) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            &[],
            Some(json!({
                "username": "viewer_u",
                "password": "Password!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let viewer_id = viewer_user["user"]["id"].as_str().unwrap().to_string();

        let (st, _, viewer_login) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            &[],
            Some(json!({
                "username": "viewer_u",
                "password": "Password!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let viewer_jwt = viewer_login["access_token"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({
                "code": "proj-upload",
                "name": "Binary Upload Project"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-upload/members",
            Some(&super_jwt),
            &[],
            Some(json!({
                "user_id": viewer_id,
                "role": "viewer"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, read_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-upload/tokens",
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "ci-read", "scope": "read" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let smp_read = read_tok_res["plaintext_token"].as_str().unwrap().to_string();

        // 1. Upload 2 MiB binary `.doc` with Chinese filename and full-width parentheses (> 1 MiB JSON limit)
        let doc_filename = "3岁以下婴幼儿健康养育照护指南（试行）.doc";
        let doc_stem = "3岁以下婴幼儿健康养育照护指南（试行）";
        let mut binary_doc = vec![0xD0u8, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        binary_doc.resize(2 * 1024 * 1024, 0x5Au8);
        let expected_sha = hex::encode(Sha256::digest(&binary_doc));

        let encoded_query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("asset_key", "care_guide_doc_1")
            .append_pair("kind", "mock_attachment")
            .append_pair("name", doc_stem)
            .append_pair("filename", doc_filename)
            .append_pair("mime_type", "application/msword")
            .append_pair("delivery", "inline")
            .finish();

        let (st, _, resp_bytes) = send_raw_bytes(
            &state,
            Method::POST,
            &format!("/api/projects/proj-upload/assets/upload?{encoded_query}"),
            Some(&super_jwt),
            &[(CONTENT_TYPE.as_str(), "application/octet-stream")],
            Bytes::from(binary_doc.clone()),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::CREATED,
            "binary upload failed: {}",
            String::from_utf8_lossy(&resp_bytes)
        );
        let created: Value = serde_json::from_slice(&resp_bytes).unwrap();
        let asset_id = created["asset"]["id"].as_str().unwrap().to_string();
        let object_id = created["asset"]["object_id"].as_str().unwrap().to_string();
        assert_eq!(created["asset"]["filename"], doc_filename);
        assert_eq!(created["asset"]["name"], doc_stem);
        assert_eq!(created["asset"]["size_bytes"], 2 * 1024 * 1024);
        assert_eq!(created["asset"]["sha256"], expected_sha);
        assert_eq!(created["asset"]["mime_type"], "application/msword");

        // Download back and verify exact bytes + RFC5987 Content-Disposition
        let (st, hdrs, downloaded) = send_raw(
            &state,
            Method::GET,
            &format!("/api/projects/proj-upload/assets/{asset_id}?download=true"),
            Some(&viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(downloaded.as_ref(), binary_doc.as_slice());
        let disp = hdrs
            .get(CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(disp.contains("filename*=UTF-8''"));
        assert!(disp.contains(".doc"));

        // 2. Deduplication: upload identical bytes with different name/key -> shares object_id
        let dedup_query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("asset_key", "care_guide_doc_2")
            .append_pair("name", "照护指南副本")
            .append_pair("filename", "copy.doc")
            .finish();
        let (st, _, dedup_bytes) = send_raw_bytes(
            &state,
            Method::POST,
            &format!("/api/projects/proj-upload/assets/upload?{dedup_query}"),
            Some(&super_jwt),
            &[(CONTENT_TYPE.as_str(), "application/msword")],
            Bytes::from(binary_doc.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dedup_json: Value = serde_json::from_slice(&dedup_bytes).unwrap();
        assert_eq!(dedup_json["asset"]["object_id"], object_id);

        // 3. Duplicate name in same project -> 409 Conflict
        let dup_name_query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("asset_key", "care_guide_doc_dup_name")
            .append_pair("name", doc_stem)
            .append_pair("filename", doc_filename)
            .finish();
        let (st, _, _) = send_raw_bytes(
            &state,
            Method::POST,
            &format!("/api/projects/proj-upload/assets/upload?{dup_name_query}"),
            Some(&super_jwt),
            &[],
            Bytes::from_static(b"hello"),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // 4. Filename with `+` and space (`%2B`, `%20`) preserved accurately
        let plus_query = "filename=report%2Bv1%20final.doc&asset_key=plus_doc";
        let (st, _, plus_bytes) = send_raw_bytes(
            &state,
            Method::POST,
            &format!("/api/projects/proj-upload/assets/upload?{plus_query}"),
            Some(&super_jwt),
            &[],
            Bytes::from_static(b"plus-space-bytes"),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let plus_json: Value = serde_json::from_slice(&plus_bytes).unwrap();
        assert_eq!(plus_json["asset"]["filename"], "report+v1 final.doc");
        assert_eq!(plus_json["asset"]["name"], "report+v1 final");

        // 5. Security & validation gates
        // 5a. Unauthenticated -> 401
        let (st, _, _) = send_raw_bytes(
            &state,
            Method::POST,
            "/api/projects/proj-upload/assets/upload?filename=unauth.doc",
            None,
            &[],
            Bytes::from_static(b"x"),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // 5b. Viewer JWT & read token -> 403
        for tok in [&viewer_jwt, &smp_read] {
            let (st, _, _) = send_raw_bytes(
                &state,
                Method::POST,
                "/api/projects/proj-upload/assets/upload?filename=forbidden.doc",
                Some(tok),
                &[],
                Bytes::from_static(b"x"),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN);
        }

        // 5c. kind=url rejected -> 400
        let (st, _, _) = send_raw_bytes(
            &state,
            Method::POST,
            "/api/projects/proj-upload/assets/upload?filename=u.doc&kind=url",
            Some(&super_jwt),
            &[],
            Bytes::from_static(b"x"),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // 5d. Path traversal filename rejected -> 400
        let (st, _, _) = send_raw_bytes(
            &state,
            Method::POST,
            "/api/projects/proj-upload/assets/upload?filename=..%2Fevil.doc",
            Some(&super_jwt),
            &[],
            Bytes::from_static(b"x"),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // 5e. Content-Length > 32 MiB -> 413 server.payload_too_large
        let (st, _, oversized_bytes) = send_raw_bytes(
            &state,
            Method::POST,
            "/api/projects/proj-upload/assets/upload?filename=huge.doc",
            Some(&super_jwt),
            &[(CONTENT_LENGTH.as_str(), "33554433")],
            Bytes::new(),
        )
        .await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
        let oversized_json: Value = serde_json::from_slice(&oversized_bytes).unwrap();
        assert_eq!(oversized_json["error"]["code"], "server.payload_too_large");

        // 5f. GET /assets/upload -> 405 Method Not Allowed
        let (st, hdrs, _) = send_raw_bytes(
            &state,
            Method::GET,
            "/api/projects/proj-upload/assets/upload",
            Some(&super_jwt),
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(
            hdrs.get(ALLOW).and_then(|v| v.to_str().ok()),
            Some("POST")
        );
    });

    let test_result = handle.await;
    db.cleanup().await;
    test_result.expect("binary_asset_upload_e2e task panicked");
}
