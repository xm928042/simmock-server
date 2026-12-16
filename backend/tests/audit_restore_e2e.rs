use std::collections::HashMap;
use std::net::SocketAddr;

use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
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
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-audit-restore-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-audit-restore-2026";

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
        let db_name = format!("simmock_e2e_ar_{}", &suffix[..10]);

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
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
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
    let json_val: Value =
        serde_json::from_slice(&raw_bytes).expect("response body must be valid JSON");
    (status, headers, json_val)
}

async fn find_latest_audit_id(
    state: &AppState,
    token: &str,
    project_ref: Option<&str>,
    action: &str,
    target_id: &str,
) -> Value {
    let uri = match project_ref {
        Some(pref) => {
            format!("/api/projects/{pref}/audit-logs?action={action}&page=1&page_size=50&include_snapshots=true")
        }
        None => format!("/api/audit-logs?action={action}&page=1&page_size=50&include_snapshots=true"),
    };
    let (st, _, res) = send_req(state, Method::GET, &uri, Some(token), None).await;
    assert_eq!(st, StatusCode::OK, "audit list query failed: {res}");
    res["items"]
        .as_array()
        .expect("items array")
        .iter()
        .find(|item| item["target_id"].as_str() == Some(target_id))
        .cloned()
        .unwrap_or_else(|| panic!("audit entry not found for action={action} target={target_id} in {res}"))
}

#[tokio::test]
async fn audit_snapshot_and_restore_all_five_resources_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        // 0. Bootstrap super_admin, users, two projects, and project token
        let (st, _, setup_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/setup",
            None,
            Some(json!({
                "username": "superadmin",
                "password": "SuperAdmin!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();

        let mut user_tokens = HashMap::new();
        let mut user_ids = HashMap::new();
        for uname in ["alice_admin", "bob_member", "carol_viewer"] {
            let (st, _, res) = send_req(
                &state,
                Method::POST,
                "/api/users",
                Some(&super_jwt),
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
                Some(json!({
                    "username": uname,
                    "password": "Password!2026"
                })),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            user_tokens.insert(uname, login_res["access_token"].as_str().unwrap().to_string());
        }

        let (st, _, proj_a_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            Some(json!({
                "code": "proj-alpha",
                "name": "Alpha Original",
                "description": "Initial description",
                "base_path": "/v-init"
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
            Some(json!({
                "code": "proj-beta",
                "name": "Beta Project"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let _proj_b_id = proj_b_res["project"]["id"].as_str().unwrap().to_string();

        for (uname, role) in [
            ("alice_admin", "admin"),
            ("bob_member", "member"),
            ("carol_viewer", "viewer"),
        ] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/proj-alpha/members",
                Some(&super_jwt),
                Some(json!({
                    "user_id": user_ids[uname],
                    "role": role
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }
        // Make alice_admin admin of proj-beta as well for cross-project IDOR check
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-beta/members",
            Some(&super_jwt),
            Some(json!({
                "user_id": user_ids["alice_admin"],
                "role": "admin"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        // Create write-scoped project token for proj-alpha
        let (st, _, tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/tokens",
            Some(&super_jwt),
            Some(json!({ "name": "ci-write", "scopes": "write" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let project_token = tok_res["plaintext_token"].as_str().unwrap().to_string();

        let admin_jwt = user_tokens["alice_admin"].clone();
        let member_jwt = user_tokens["bob_member"].clone();
        let viewer_jwt = user_tokens["carol_viewer"].clone();

        // ====================================================================
        // 1. Directory create / update / delete + restore + cycle + missing parent
        // ====================================================================
        let (st, _, dir_root) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(&admin_jwt),
            Some(json!({ "name": "Users", "path": "/users" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dir_root_id = dir_root["directory"]["id"].as_str().unwrap().to_string();

        let (st, _, dir_child) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(&admin_jwt),
            Some(json!({ "name": "Admin", "path": "/users/admin", "parent_id": dir_root_id })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dir_child_id = dir_child["directory"]["id"].as_str().unwrap().to_string();

        // Update child directory
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/directories/{dir_child_id}"),
            Some(&admin_jwt),
            Some(json!({ "name": "Admin Renamed", "path": "/users/admin-new" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let dir_update_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "directory.update",
            &dir_child_id,
        )
        .await;
        assert_eq!(dir_update_audit["can_restore"], json!(true));
        assert_eq!(dir_update_audit["snapshot_before"]["name"], json!("Admin"));
        assert_eq!(dir_update_audit["snapshot_after"]["name"], json!("Admin Renamed"));

        // Restore directory.update via project-scoped route
        let dir_update_audit_id = dir_update_audit["id"].as_str().unwrap();
        let (st, _, restore_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/audit-logs/{dir_update_audit_id}/restore"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "directory restore failed: {restore_res}");
        assert_eq!(restore_res["restored"], json!(true));

        let (st, _, dirs_res) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/directories",
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let restored_child = dirs_res["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"].as_str() == Some(&dir_child_id))
            .unwrap();
        assert_eq!(restored_child["name"], json!("Admin"));
        assert_eq!(restored_child["path"], json!("/users/admin"));

        // Delete child directory, then delete root directory, then restore child -> missing parent warning!
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/directories/{dir_child_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let dir_delete_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "directory.delete",
            &dir_child_id,
        )
        .await;
        assert_eq!(dir_delete_audit["can_restore"], json!(true));

        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/directories/{dir_root_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, restore_del_dir) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                dir_delete_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            restore_del_dir["warnings"][0]["code"],
            json!("directory_parent_missing")
        );

        // Directory cycle detection (422) & path conflict (409) during restore
        let (st, _, dir_sub) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(&admin_jwt),
            Some(json!({ "name": "Sub", "path": "/sub", "parent_id": dir_child_id })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dir_sub_id = dir_sub["directory"]["id"].as_str().unwrap().to_string();
        // Update dir_child to root (no parent) -> then update dir_child parent to dir_sub? That would fail on PATCH itself;
        // instead update dir_child name, detach dir_sub, update dir_child parent=dir_sub, then restore dir_sub?
        // Cleanest cycle test: move dir_sub to root, set dir_child parent=dir_sub, then try restoring dir_sub's update (which had parent=dir_child)!
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/directories/{dir_sub_id}"),
            Some(&admin_jwt),
            Some(json!({ "parent_id": null })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let dir_sub_detach_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "directory.update",
            &dir_sub_id,
        )
        .await;
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/directories/{dir_child_id}"),
            Some(&admin_jwt),
            Some(json!({ "parent_id": dir_sub_id })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, cycle_err) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                dir_sub_detach_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "cycle restore must return 422: {cycle_err}");
        assert_eq!(cycle_err["error"]["code"], json!("server.directory_cycle"));

        // Reset dir_child parent back to null and remove helper dir_sub
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/directories/{dir_child_id}"),
            Some(&admin_jwt),
            Some(json!({ "parent_id": null })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/directories/{dir_sub_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Directory path conflict (409) when restoring dir_child back to `/users/admin` while another dir occupies `/users/admin`
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/directories/{dir_child_id}"),
            Some(&admin_jwt),
            Some(json!({ "path": "/users/admin-temp" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, dir_conflict_holder2) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/directories",
            Some(&admin_jwt),
            Some(json!({ "name": "Admin Conflict", "path": "/users/admin" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dir_holder2_id = dir_conflict_holder2["directory"]["id"].as_str().unwrap().to_string();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                dir_update_audit_id
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT, "duplicate directory path must return 409");
        let _ = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/directories/{dir_holder2_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                dir_update_audit_id
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // ====================================================================
        // 2. API create / update / delete + cascaded examples restore + double restore
        // ====================================================================
        let (st, _, api_create_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/apis",
            Some(&admin_jwt),
            Some(json!({
                "directory_id": dir_child_id,
                "protocol": "http",
                "method": "GET",
                "path": "/orders",
                "name": "List Orders",
                "description": "Original API description"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let api_id = api_create_res["api"]["id"].as_str().unwrap().to_string();

        // Create entry must NOT be restorable; non-admin probing via global route must get 403 BEFORE 400
        let api_create_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "api.create",
            &api_id,
        )
        .await;
        assert_eq!(api_create_audit["can_restore"], json!(false));
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/audit-logs/{}/restore",
                api_create_audit["id"].as_str().unwrap()
            ),
            Some(&member_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                api_create_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Update API
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{api_id}"),
            Some(&admin_jwt),
            Some(json!({
                "name": "List Orders Updated",
                "path": "/orders-updated",
                "description": "Modified description"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let api_update_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "api.update",
            &api_id,
        )
        .await;
        assert_eq!(api_update_audit["can_restore"], json!(true));
        assert_eq!(api_update_audit["snapshot_before"]["name"], json!("List Orders"));
        assert_eq!(api_update_audit["snapshot_before"]["path"], json!("/orders"));
        assert_eq!(api_update_audit["snapshot_after"]["name"], json!("List Orders Updated"));

        // RBAC & IDOR checks before restoring:
        let api_update_audit_id = api_update_audit["id"].as_str().unwrap();
        // - Project token rejected (403)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/audit-logs/{api_update_audit_id}/restore"),
            Some(&project_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        // - Member rejected (403)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/audit-logs/{api_update_audit_id}/restore"),
            Some(&member_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        // - Viewer rejected (403)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/audit-logs/{api_update_audit_id}/restore"),
            Some(&viewer_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        // - Cross-project IDOR rejected (404)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-beta/audit-logs/{api_update_audit_id}/restore"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Restore api.update
        let (st, _, api_restore_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/audit-logs/{api_update_audit_id}/restore"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "api.update restore failed: {api_restore_res}");
        let api_restore_audit_id = api_restore_res["audit_id"].as_str().unwrap().to_string();

        let (st, _, api_get) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{api_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(api_get["api"]["name"], json!("List Orders"));
        assert_eq!(api_get["api"]["path"], json!("/orders"));
        assert_eq!(api_get["api"]["description"], json!("Original API description"));

        // Second-level restore: restore the `api.restore` entry to revert back to "List Orders Updated"
        let (st, _, second_restore) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/audit-logs/{api_restore_audit_id}/restore"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "second restore failed: {second_restore}");
        let (st, _, api_get2) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{api_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(api_get2["api"]["name"], json!("List Orders Updated"));

        // Add example to API, test example update & delete restore, then API delete restore with cascaded example
        let (st, _, ex_create_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-alpha/apis/{api_id}/examples"),
            Some(&admin_jwt),
            Some(json!({
                "name": "OK 200",
                "status_code": 200,
                "response_body": "{\"ok\":true}",
                "is_default": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ex_id = ex_create_res["example"]["id"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{api_id}/examples/{ex_id}"),
            Some(&admin_jwt),
            Some(json!({
                "name": "Bad 500",
                "status_code": 500,
                "response_body": "{\"ok\":false}"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let ex_update_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "example.update",
            &ex_id,
        )
        .await;
        assert_eq!(ex_update_audit["can_restore"], json!(true));
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                ex_update_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, ex_after_restore) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{api_id}/examples/{ex_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ex_after_restore["example"]["name"], json!("OK 200"));
        assert_eq!(ex_after_restore["example"]["status_code"], json!(200));
        assert_eq!(ex_after_restore["example"]["latest_version_no"], json!(3));

        // Delete example and restore it
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/apis/{api_id}/examples/{ex_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let ex_del_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "example.delete",
            &ex_id,
        )
        .await;
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                ex_del_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Delete API (cascades example) and remove its directory, then restore API -> recovers API + example + missing dir warning
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/apis/{api_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let api_del_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "api.delete",
            &api_id,
        )
        .await;
        assert_eq!(api_del_audit["can_restore"], json!(true));

        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/directories/{dir_child_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, api_del_restore) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                api_del_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "api.delete restore failed: {api_del_restore}");
        assert_eq!(
            api_del_restore["warnings"][0]["code"],
            json!("api_directory_missing")
        );

        let (st, _, api_restored_get) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/apis/{api_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(api_restored_get["api"]["directory_id"], Value::Null);
        assert_eq!(api_restored_get["examples"].as_array().unwrap().len(), 1);
        assert_eq!(api_restored_get["examples"][0]["id"], json!(ex_id));

        // ====================================================================
        // 3. 256 KiB truncation guard: oversized example body must NOT be restorable
        // ====================================================================
        let huge_body = "X".repeat(270 * 1024);
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{api_id}/examples/{ex_id}"),
            Some(&admin_jwt),
            Some(json!({ "response_body": huge_body })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        // Update again so huge_body enters `snapshot_before`
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/apis/{api_id}/examples/{ex_id}"),
            Some(&admin_jwt),
            Some(json!({ "response_body": "{\"small\":true}" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let trunc_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "example.update",
            &ex_id,
        )
        .await;
        assert_eq!(trunc_audit["can_restore"], json!(false));
        assert_eq!(
            trunc_audit["snapshot_before"]["__truncated_fields__"],
            json!(["response_body"])
        );
        let (st, _, trunc_err) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                trunc_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "truncated restore must be refused: {trunc_err}");

        // ====================================================================
        // 4. Environment create / update / delete + ZERO SECRET LEAKAGE + restore
        // ====================================================================
        let secret_val_a = "ULTRA-SECRET-TOKEN-ALPHA-99999";
        let secret_val_b = "ULTRA-SECRET-KEY-BETA-88888";
        let (st, _, env_create_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-alpha/environments",
            Some(&admin_jwt),
            Some(json!({
                "slug": "staging",
                "name": "Staging Env",
                "scope": "server",
                "is_default": true,
                "variables": [
                    { "key": "BASE_URL", "default_value": "https://staging.example.com", "is_secret": false },
                    { "key": "API_TOKEN", "is_secret": true },
                    { "key": "SIGN_KEY", "is_secret": true }
                ],
                "secret_values": {
                    "API_TOKEN": secret_val_a,
                    "SIGN_KEY": secret_val_b
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let env_id = env_create_res["environment"]["id"].as_str().unwrap().to_string();

        // Update environment: change BASE_URL, name, and clear SIGN_KEY secret
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-alpha/environments/{env_id}"),
            Some(&admin_jwt),
            Some(json!({
                "name": "Staging Env V2",
                "variables": [
                    { "key": "BASE_URL", "default_value": "https://staging2.example.com", "is_secret": false },
                    { "key": "API_TOKEN", "is_secret": true },
                    { "key": "SIGN_KEY", "is_secret": true }
                ],
                "clear_secret_keys": ["SIGN_KEY"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // HARD ASSERTION: zero plaintext secrets and zero `smenc:` ciphertext anywhere in simmock_audit_logs
        let all_audit_blobs: Vec<String> = sqlx::query_scalar(
            "SELECT COALESCE(detail::text, '') || COALESCE(snapshot_before::text, '') || COALESCE(snapshot_after::text, '') FROM simmock_audit_logs",
        )
        .fetch_all(&pool)
        .await
        .expect("query audit blobs");
        for blob in &all_audit_blobs {
            assert!(!blob.contains(secret_val_a), "Plaintext secret A leaked into audit DB!");
            assert!(!blob.contains(secret_val_b), "Plaintext secret B leaked into audit DB!");
            assert!(!blob.contains("smenc:"), "Ciphertext leaked into audit DB!");
        }

        let env_update_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "environment.update",
            &env_id,
        )
        .await;
        assert_eq!(env_update_audit["can_restore"], json!(true));
        let audit_json_str = env_update_audit.to_string();
        assert!(!audit_json_str.contains(secret_val_a));
        assert!(!audit_json_str.contains(secret_val_b));
        assert!(!audit_json_str.contains("smenc:"));

        // Restore environment.update -> restores BASE_URL & name, preserves API_TOKEN ciphertext, warns about missing SIGN_KEY
        let (st, _, env_restore_res) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                env_update_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "env.update restore failed: {env_restore_res}");
        let warnings = env_restore_res["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0]["code"], json!("environment_secrets_missing"));
        assert!(warnings[0]["message"].as_str().unwrap().contains("SIGN_KEY"));
        assert!(!warnings[0]["message"].as_str().unwrap().contains("API_TOKEN"));

        let (st, _, env_after) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/proj-alpha/environments/{env_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(env_after["environment"]["name"], json!("Staging Env"));
        assert_eq!(env_after["environment"]["secret_keys"], json!(["API_TOKEN"]));

        // Delete environment and restore -> recreates env and warns about API_TOKEN needing re-entry
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-alpha/environments/{env_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let env_del_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "environment.delete",
            &env_id,
        )
        .await;
        assert_eq!(env_del_audit["can_restore"], json!(true));
        let (st, _, env_del_restore) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                env_del_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            env_del_restore["warnings"][0]["code"],
            json!("environment_secrets_missing")
        );
        assert!(env_del_restore["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("API_TOKEN"));

        // ====================================================================
        // 5. Project update & delete restore + shorthand action filter & since/until
        // ====================================================================
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            "/api/projects/proj-alpha",
            Some(&admin_jwt),
            Some(json!({ "name": "Alpha Mutated", "description": "Mutated desc" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let proj_update_audit = find_latest_audit_id(
            &state,
            &admin_jwt,
            Some("proj-alpha"),
            "project.update",
            &proj_a_id,
        )
        .await;
        assert_eq!(proj_update_audit["can_restore"], json!(true));
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!(
                "/api/projects/proj-alpha/audit-logs/{}/restore",
                proj_update_audit["id"].as_str().unwrap()
            ),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, proj_after_upd) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha",
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(proj_after_upd["project"]["name"], json!("Alpha Original"));

        // Shorthand action filter `?action=update` matches `api.update`, `environment.update`, `project.update`
        let (st, _, shorthand_res) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/audit-logs?action=update&page=1&page_size=50",
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let actions: Vec<&str> = shorthand_res["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["action"].as_str())
            .collect();
        assert!(actions.contains(&"api.update"));
        assert!(actions.contains(&"environment.update"));
        assert!(actions.contains(&"project.update"));

        // Invalid since timestamp returns 400 (ServerError::validation_failed)
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha/audit-logs?since=not-a-date",
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Delete project, verify non-super_admin gets 403, super_admin restores project + owner member
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            "/api/projects/proj-alpha",
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let proj_del_audit =
            find_latest_audit_id(&state, &super_jwt, None, "project.delete", &proj_a_id).await;
        assert_eq!(proj_del_audit["can_restore"], json!(true));
        let proj_del_audit_id = proj_del_audit["id"].as_str().unwrap();

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/audit-logs/{proj_del_audit_id}/restore"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Orphaned child-resource audit (`project_id = NULL` after project deletion) must return 400, not 500
        let (st, _, orphan_err) = send_req(
            &state,
            Method::POST,
            &format!("/api/audit-logs/{api_update_audit_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "orphan child restore must return 400: {orphan_err}");

        let (st, _, proj_del_restore) = send_req(
            &state,
            Method::POST,
            &format!("/api/audit-logs/{proj_del_audit_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "project.delete restore failed: {proj_del_restore}");
        assert_eq!(
            proj_del_restore["warnings"][0]["code"],
            json!("project_cascade_children_not_restored")
        );

        let (st, _, proj_reborn) = send_req(
            &state,
            Method::GET,
            "/api/projects/proj-alpha",
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(proj_reborn["project"]["id"], json!(proj_a_id));
        assert_eq!(proj_reborn["project"]["name"], json!("Alpha Original"));

        // Restoring the same project.delete again conflicts (409)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/audit-logs/{proj_del_audit_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Additional boundary tests on proj-beta: API route conflict 409, Example name conflict 409 & parent API gone 404, Environment slug conflict 409
        let (st, _, b_api1) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-beta/apis",
            Some(&admin_jwt),
            Some(json!({ "protocol": "http", "method": "GET", "path": "/b1", "name": "B1" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let b_api1_id = b_api1["api"]["id"].as_str().unwrap().to_string();
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-beta/apis/{b_api1_id}"),
            Some(&admin_jwt),
            Some(json!({ "path": "/b1-renamed" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let b_api1_upd_audit = find_latest_audit_id(&state, &admin_jwt, Some("proj-beta"), "api.update", &b_api1_id).await;
        // Occupy `/b1` with another API
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-beta/apis",
            Some(&admin_jwt),
            Some(json!({ "protocol": "http", "method": "GET", "path": "/b1", "name": "B1 Blocker" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-beta/audit-logs/{}/restore", b_api1_upd_audit["id"].as_str().unwrap()),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Example name conflict 409 & parent API deleted -> 404
        let (st, _, b_ex1) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-beta/apis/{b_api1_id}/examples"),
            Some(&admin_jwt),
            Some(json!({ "name": "ExOne", "status_code": 200 })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let b_ex1_id = b_ex1["example"]["id"].as_str().unwrap().to_string();
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-beta/apis/{b_api1_id}/examples/{b_ex1_id}"),
            Some(&admin_jwt),
            Some(json!({ "name": "ExOneRenamed" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let b_ex1_upd_audit = find_latest_audit_id(&state, &admin_jwt, Some("proj-beta"), "example.update", &b_ex1_id).await;
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-beta/apis/{b_api1_id}/examples"),
            Some(&admin_jwt),
            Some(json!({ "name": "ExOne", "status_code": 201 })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-beta/audit-logs/{}/restore", b_ex1_upd_audit["id"].as_str().unwrap()),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        // Delete parent API -> restoring example returns 404
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/proj-beta/apis/{b_api1_id}"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-beta/audit-logs/{}/restore", b_ex1_upd_audit["id"].as_str().unwrap()),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Environment slug conflict 409
        let (st, _, b_env) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-beta/environments",
            Some(&admin_jwt),
            Some(json!({ "slug": "dev", "name": "Dev", "scope": "server" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let b_env_id = b_env["environment"]["id"].as_str().unwrap().to_string();
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/proj-beta/environments/{b_env_id}"),
            Some(&admin_jwt),
            Some(json!({ "slug": "dev-2" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let b_env_upd_audit = find_latest_audit_id(&state, &admin_jwt, Some("proj-beta"), "environment.update", &b_env_id).await;
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/proj-beta/environments",
            Some(&admin_jwt),
            Some(json!({ "slug": "dev", "name": "Dev Blocker", "scope": "server" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/proj-beta/audit-logs/{}/restore", b_env_upd_audit["id"].as_str().unwrap()),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // P2-5: Non-super-admin calling global restore gets 403 immediately even on nonexistent UUID
        let random_id = uuid::Uuid::new_v4();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/audit-logs/{random_id}/restore"),
            Some(&admin_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("audit_restore_e2e task panicked");
}

#[tokio::test]
async fn audit_defect_remediation_regressions_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        let (st, _, setup_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/setup",
            None,
            Some(json!({
                "username": "superadmin",
                "password": "SuperAdmin!2026"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let super_jwt = setup_res["access_token"].as_str().unwrap().to_string();

        let (st, _, proj_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            Some(json!({ "code": "audit-reg", "name": "Audit Regressions" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_id = proj_res["project"]["id"].as_str().unwrap().to_string();

        // Create API + Example with secret-looking literal values (P0-3)
        let (st, _, api_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/audit-reg/apis",
            Some(&super_jwt),
            Some(json!({
                "protocol": "http",
                "method": "GET",
                "path": "/v1/secrets-test",
                "name": "Secrets API",
                "description": "Preserve me when optional field absent"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let api_id = api_res["api"]["id"].as_str().unwrap().to_string();

        let (st, _, ex_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/audit-reg/apis/{api_id}/examples"),
            Some(&super_jwt),
            Some(json!({
                "name": "Secret Ex",
                "status_code": 200,
                "response_headers": { "Authorization": "Bearer secret_bearer_987" },
                "response_body": "{\"api_key\":\"sk-live-secret-987\",\"note\":\"UniqueBodyNeedleXYZ\"}"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ex_id = ex_res["example"]["id"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/audit-reg/apis/{api_id}/examples/{ex_id}"),
            Some(&super_jwt),
            Some(json!({
                "response_headers": { "Authorization": "Bearer replaced_token" },
                "response_body": "{\"ok\":true}"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // P1-4: Default list omits snapshots, exposes has_snapshots & resource_name, detail returns snapshots
        let (st, _, list_default) = send_req(
            &state,
            Method::GET,
            "/api/projects/audit-reg/audit-logs?action=example.update&page=1&page_size=10",
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let summary_row = list_default["items"].as_array().unwrap().first().unwrap().clone();
        let ex_upd_id = summary_row["id"].as_str().unwrap().to_string();
        assert_eq!(summary_row["has_snapshots"], json!(true));
        assert_eq!(summary_row["can_restore"], json!(true));
        assert!(summary_row["snapshot_before"].is_null());
        assert!(summary_row["snapshot_after"].is_null());
        assert_eq!(summary_row["resource_name"], json!("Secret Ex"));

        let (st, _, detail_res) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/audit-reg/audit-logs/{ex_upd_id}"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(
            detail_res["item"]["snapshot_before"]["response_headers"]["Authorization"]
                .as_str()
                .unwrap()
                .contains("[REDACTED]"),
            "display snapshot must stay scrubbed: {detail_res}"
        );

        // P1-5: Keyword only matches metadata/detail, NOT snapshot body
        let (st, _, kw_body) = send_req(
            &state,
            Method::GET,
            "/api/projects/audit-reg/audit-logs?keyword=UniqueBodyNeedleXYZ",
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(kw_body["total"], json!(0));
        let (st, _, kw_meta) = send_req(
            &state,
            Method::GET,
            "/api/projects/audit-reg/audit-logs?keyword=Secret%20Ex",
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(kw_meta["total"].as_i64().unwrap() >= 2);

        // P0-3: Restore restores real un-scrubbed token & api_key via snapshot_before_raw
        let (st, _, ex_restore1) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/audit-reg/audit-logs/{ex_upd_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "restore failed: {ex_restore1}");
        assert_eq!(ex_restore1["noop"], json!(false));

        let (st, _, ex_after) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/audit-reg/apis/{api_id}/examples/{ex_id}"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            ex_after["example"]["response_headers"]["Authorization"],
            json!("Bearer secret_bearer_987")
        );
        assert_eq!(
            ex_after["example"]["response_body"],
            json!("{\"api_key\":\"sk-live-secret-987\",\"note\":\"UniqueBodyNeedleXYZ\"}")
        );
        let ver_before_noop = ex_after["example"]["latest_version_no"].as_i64().unwrap();

        // P2-6: Second identical restore is a no-op (does not bump version or write duplicate audit)
        let (st, _, ex_restore2) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/audit-reg/audit-logs/{ex_upd_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ex_restore2["noop"], json!(true));
        assert!(ex_restore2["audit_id"].is_null());

        let (st, _, ex_after_noop) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/audit-reg/apis/{api_id}/examples/{ex_id}"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(ex_after_noop["example"]["latest_version_no"], json!(ver_before_noop));

        // P0-3 legacy check: clear snapshot_before_raw -> can_restore=false & restore rejected 400
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/audit-reg/apis/{api_id}/examples/{ex_id}"),
            Some(&super_jwt),
            Some(json!({ "name": "Changed Name" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        sqlx::query("UPDATE simmock_audit_logs SET snapshot_before_raw = NULL WHERE id = $1")
            .bind(uuid::Uuid::parse_str(&ex_upd_id).unwrap())
            .execute(&pool)
            .await
            .unwrap();
        let (st, _, detail_legacy) = send_req(
            &state,
            Method::GET,
            &format!("/api/audit-logs/{ex_upd_id}"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(detail_legacy["item"]["can_restore"], json!(false));
        let (st, _, legacy_err) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/audit-reg/audit-logs/{ex_upd_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "legacy redacted row must be rejected: {legacy_err}");

        // P1-6: api.delete with 20 x 20KiB examples (>400KiB total array) remains restorable
        let (st, _, big_api_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/audit-reg/apis",
            Some(&super_jwt),
            Some(json!({
                "protocol": "http",
                "method": "POST",
                "path": "/v1/many-examples",
                "name": "Many Examples API"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let big_api_id = big_api_res["api"]["id"].as_str().unwrap().to_string();
        let body_20k = "x".repeat(20 * 1024);
        for i in 0..20 {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                &format!("/api/projects/audit-reg/apis/{big_api_id}/examples"),
                Some(&super_jwt),
                Some(json!({
                    "name": format!("BulkEx-{i}"),
                    "status_code": 200,
                    "response_body": body_20k
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/audit-reg/apis/{big_api_id}"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let del_audit = find_latest_audit_id(&state, &super_jwt, Some("audit-reg"), "api.delete", &big_api_id).await;
        assert_eq!(del_audit["can_restore"], json!(true));
        let (st, _, restored_big) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/audit-reg/audit-logs/{}/restore", del_audit["id"].as_str().unwrap()),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "20x20KiB api.delete restore failed: {restored_big}");
        let (st, _, big_fetched) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/audit-reg/apis/{big_api_id}"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(big_fetched["examples"].as_array().unwrap().len(), 20);

        // P2-7: Strict type check rejects malformed snapshot field, omitted optional field preserves current
        let proj_uuid = uuid::Uuid::parse_str(&proj_id).unwrap();
        let bad_audit_id: uuid::Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_audit_logs (
                project_id, actor_type, actor_label, action, target_type, target_id,
                snapshot_before
            )
            VALUES ($1, 'system', 'test', 'api.update', 'api', $2, $3)
            RETURNING id
            "#,
        )
        .bind(proj_uuid)
        .bind(&api_id)
        .bind(json!({
            "id": api_id,
            "protocol": "http",
            "method": "GET",
            "path": "/v1/secrets-test",
            "name": "Bad Priority",
            "priority": "not-an-int"
        }))
        .fetch_one(&pool)
        .await
        .unwrap();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/audit-reg/audit-logs/{bad_audit_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let partial_audit_id: uuid::Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_audit_logs (
                project_id, actor_type, actor_label, action, target_type, target_id,
                snapshot_before
            )
            VALUES ($1, 'system', 'test', 'api.update', 'api', $2, $3)
            RETURNING id
            "#,
        )
        .bind(proj_uuid)
        .bind(&api_id)
        .bind(json!({
            "id": api_id,
            "protocol": "http",
            "method": "GET",
            "path": "/v1/secrets-test",
            "name": "Partial Restored Name"
        }))
        .fetch_one(&pool)
        .await
        .unwrap();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/audit-reg/audit-logs/{partial_audit_id}/restore"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, api_after_partial) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/audit-reg/apis/{api_id}"),
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(api_after_partial["api"]["name"], json!("Partial Restored Name"));
        assert_eq!(
            api_after_partial["api"]["description"],
            json!("Preserve me when optional field absent")
        );

        // P2-8: Expired non-delete audit cleanup preserves delete entries
        let old_upd_id: uuid::Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_audit_logs (
                project_id, actor_type, actor_label, action, target_type, target_id, created_at
            )
            VALUES ($1, 'system', 'test', 'api.update', 'api', $2, NOW() - INTERVAL '45 days')
            RETURNING id
            "#,
        )
        .bind(proj_uuid)
        .bind(&api_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let old_del_id: uuid::Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO simmock_audit_logs (
                project_id, actor_type, actor_label, action, target_type, target_id, created_at
            )
            VALUES ($1, 'system', 'test', 'api.delete', 'api', $2, NOW() - INTERVAL '45 days')
            RETURNING id
            "#,
        )
        .bind(proj_uuid)
        .bind(&api_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let (st, _, cleanup_res) = send_req(
            &state,
            Method::DELETE,
            "/api/audit-logs/expired?days=30",
            Some(&super_jwt),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(cleanup_res["deleted"].as_u64().unwrap() >= 1);

        let upd_exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM simmock_audit_logs WHERE id = $1)")
                .bind(old_upd_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let del_exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM simmock_audit_logs WHERE id = $1)")
                .bind(old_del_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!upd_exists, "expired non-delete audit must be deleted");
        assert!(del_exists, "expired delete audit must be preserved by default");
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("audit_defect_remediation_regressions_e2e panicked");
}
