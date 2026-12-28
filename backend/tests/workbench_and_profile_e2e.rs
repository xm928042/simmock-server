use std::net::SocketAddr;

use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderMap, Method, Request, StatusCode};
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
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-workbench-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-wb-2026";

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
        let db_name = format!("simmock_e2e_wb_{}", &suffix[..10]);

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

async fn send_bytes(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    raw_body: Bytes,
) -> (StatusCode, HeaderMap, Bytes) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    if let Some(ct) = content_type {
        builder = builder.header(CONTENT_TYPE, ct);
    }
    let req = builder.body(Full::new(raw_body)).expect("build HTTP request");
    let mut svc = SimMockHttpService::with_peer_addr(
        state.clone(),
        Some(SocketAddr::from(([127, 0, 0, 1], 12345))),
    );
    let resp = svc.call(req).await.expect("service call");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    (status, headers, bytes)
}

async fn send_json(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (ct, payload) = match body {
        Some(v) => (
            Some("application/json"),
            Bytes::from(serde_json::to_vec(&v).expect("serialize")),
        ),
        None => (None, Bytes::new()),
    };
    let (status, _, bytes) = send_bytes(state, method, uri, token, ct, payload).await;
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

#[tokio::test]
async fn workbench_profile_comments_template_and_search_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);

    // 1. Setup admin
    let (st, setup) = send_json(
        &state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({
            "username": "admin",
            "password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {setup}");
    let mut admin_token = setup["access_token"].as_str().unwrap().to_string();
    let admin_id = setup["user"]["id"].as_str().unwrap().to_string();

    // 2. PATCH /api/auth/me + avatar upload/fetch (plus SVG reject)
    let (st, me_upd) = send_json(
        &state,
        Method::PATCH,
        "/api/auth/me",
        Some(&admin_token),
        Some(json!({ "display_name": "Admin Display", "locale": "zh-CN" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch_me: {me_upd}");
    assert_eq!(me_upd["user"]["display_name"], "Admin Display");

    let (st, _, _) = send_bytes(
        &state,
        Method::POST,
        "/api/auth/me/avatar",
        Some(&admin_token),
        Some("image/svg+xml"),
        Bytes::from_static(b"<svg onload=alert(1)>"),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let png_bytes: Vec<u8> = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
    let (st, _, av_resp) = send_bytes(
        &state,
        Method::POST,
        "/api/auth/me/avatar",
        Some(&admin_token),
        Some("image/png"),
        Bytes::from(png_bytes.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let av_json: Value = serde_json::from_slice(&av_resp).unwrap();
    assert!(av_json["avatar_url"].as_str().unwrap().contains(&admin_id));

    let (st, av_hdrs, av_got) = send_bytes(
        &state,
        Method::GET,
        &format!("/api/users/{admin_id}/avatar"),
        Some(&admin_token),
        None,
        Bytes::new(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(av_hdrs.get("content-type").unwrap(), "image/png");
    assert_eq!(av_got.as_ref(), png_bytes.as_slice());

    // 3. Change password returns new working JWT
    let (st, chg) = send_json(
        &state,
        Method::POST,
        "/api/auth/change-password",
        Some(&admin_token),
        Some(json!({
            "old_password": "AdminPassword123!",
            "new_password": "AdminPassword456!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "change_password: {chg}");
    let new_token = chg["access_token"].as_str().unwrap().to_string();
    assert_ne!(new_token, admin_token);
    admin_token = new_token;

    // 4. Create user, search users, filter list_users, delete user
    let (st, u_created) = send_json(
        &state,
        Method::POST,
        "/api/users",
        Some(&admin_token),
        Some(json!({
            "username": "alice_dev",
            "password": "AlicePassword123!",
            "display_name": "Alice"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let alice_id = u_created["user"]["id"].as_str().unwrap().to_string();

    let (st, u_search) = send_json(
        &state,
        Method::GET,
        "/api/users/search?q=alice&limit=5",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(u_search["items"].as_array().unwrap().len(), 1);

    let (st, u_list_dis) = send_json(
        &state,
        Method::GET,
        "/api/users?is_disabled=false",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(u_list_dis["total"], 2);

    let (st, u_del) = send_json(
        &state,
        Method::DELETE,
        &format!("/api/users/{alice_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete_user: {u_del}");

    // 5. Project + OpenAPI import + Search + View filter
    let (st, proj_resp) = send_json(
        &state,
        Method::POST,
        "/api/projects",
        Some(&admin_token),
        Some(json!({ "code": "wb-demo", "name": "Workbench Demo", "is_public": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let pid = proj_resp["project"]["id"].as_str().unwrap().to_string();

    let (st, proj_mine) = send_json(
        &state,
        Method::GET,
        "/api/projects?view=mine&search=Workbench",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(proj_mine["total"], 1);

    let openapi_spec = json!({
        "openapi": "3.0.0",
        "info": { "title": "Orders API", "version": "1.0.0" },
        "paths": {
            "/orders": {
                "get": {
                    "summary": "List Orders",
                    "tags": ["orders"],
                    "responses": {
                        "200": {
                            "description": "OK",
                            "content": {
                                "application/json": {
                                    "example": { "ok": true, "items": [] }
                                }
                            }
                        }
                    }
                }
            }
        }
    });
    let (st, imp) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/import-openapi"),
        Some(&admin_token),
        Some(json!({ "spec": openapi_spec, "conflict_strategy": "skip" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "import_openapi: {imp}");
    assert_eq!(imp["created_apis"], 1);

    let (st, apis_list) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/apis"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let api_id = apis_list["items"][0]["id"].as_str().unwrap().to_string();

    let (st, api_detail) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/apis/{api_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let example_id = api_detail["examples"][0]["id"].as_str().unwrap().to_string();

    // 6. Global search (text + UUID prefix across projects/apis/examples/logs)
    let (st, srch) = send_json(
        &state,
        Method::GET,
        "/api/search?q=orders",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!srch["apis"].as_array().unwrap().is_empty());
    assert_eq!(srch["project_names"][&pid], "Workbench Demo");

    let api_prefix = &api_id[..8];
    let (st, srch_api_prefix) = send_json(
        &state,
        Method::GET,
        &format!("/api/search?q=%23{api_prefix}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        srch_api_prefix["apis"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"].as_str() == Some(api_id.as_str())),
        "global search should match API by #prefix: {srch_api_prefix}"
    );

    let ex_prefix = &example_id[..8];
    let (st, srch_ex_prefix) = send_json(
        &state,
        Method::GET,
        &format!("/api/search?q={ex_prefix}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        srch_ex_prefix["examples"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"].as_str() == Some(example_id.as_str())),
        "global search should match example by prefix: {srch_ex_prefix}"
    );

    let pid_prefix = &pid[..8];
    let (st, srch_proj_prefix) = send_json(
        &state,
        Method::GET,
        &format!("/api/search?q={pid_prefix}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        srch_proj_prefix["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"].as_str() == Some(pid.as_str())),
        "global search should match project by prefix: {srch_proj_prefix}"
    );

    // Log list prefix filters on api_id / example_id
    let (st, logs_prefix) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/logs?api_id={api_prefix}&example_id={ex_prefix}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "logs prefix filter: {logs_prefix}");
    assert!(logs_prefix["items"].is_array());

    // 7. Match test + Example hits
    let (st, mt) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/apis/{api_id}/examples/{example_id}/match-test"),
        Some(&admin_token),
        Some(json!({ "method": "GET", "path": "/orders" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "match_test: {mt}");
    assert_eq!(mt["matched"], true);

    let (st, hits) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/apis/{api_id}/example-hits?days=7"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "example_hits: {hits}");
    assert!(hits["hits"].is_object());

    // 8. Comments + comment images
    let (st, c_create) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/comments"),
        Some(&admin_token),
        Some(json!({ "body": "Looks good!", "api_id": api_id, "example_id": example_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create_comment: {c_create}");
    let comment_id = c_create["comment"]["id"].as_str().unwrap().to_string();

    let (st, _, img_bytes) = send_bytes(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/comments/{comment_id}/images?filename=shot.png"),
        Some(&admin_token),
        Some("image/png"),
        Bytes::from(png_bytes.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let img_json: Value = serde_json::from_slice(&img_bytes).unwrap();
    let img_id = img_json["image"]["id"].as_str().unwrap().to_string();

    let (st, _, got_img) = send_bytes(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/comment-images/{img_id}"),
        Some(&admin_token),
        None,
        Bytes::new(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(got_img.as_ref(), png_bytes.as_slice());

    let (st, c_list) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/comments?api_id={api_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(c_list["items"][0]["image_ids"].as_array().unwrap().len(), 1);

    let (st, _) = send_json(
        &state,
        Method::DELETE,
        &format!("/api/projects/{pid}/comments/{comment_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 9. Bank JSONPath test & preview write block
    let (st, jp) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/bank-jsonpath-test"),
        Some(&admin_token),
        Some(json!({ "sample": "{\"user\":{\"phone\":\"13800138000\"}}", "path": "$.user.phone" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "jsonpath: {jp}");
    assert_eq!(jp["values"], json!(["13800138000"]));

    let (st, pv_write) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/bank-operations/preview"),
        Some(&admin_token),
        Some(json!({ "op_type": "db_query", "sql_text": "DELETE FROM t", "is_write": true })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "preview write guard: {pv_write}");

    // 10. Logs stats + log to example (via mock gateway hit)
    let (st, _, _) = send_bytes(
        &state,
        Method::GET,
        "/mock/wb-demo/orders",
        None,
        None,
        Bytes::new(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Wait briefly for async request log flush
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let (st, log_list) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/logs"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let log_id = log_list["items"][0]["id"].as_str().unwrap().to_string();

    let (st, lstats) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/logs/stats?bucket=hour"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "log_stats: {lstats}");
    assert!(lstats["summary"]["total"].as_i64().unwrap() >= 1);

    let (st, rec) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/logs/{log_id}/to-example"),
        Some(&admin_token),
        Some(json!({ "confirm_raw": false })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "log_to_example: {rec}");

    // 11. Template workbench endpoints
    let (st, bv_cn_global) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/bank-variables"),
        Some(&admin_token),
        Some(json!({
            "key": "var_cn_global",
            "name": "阿萨德阿萨德",
            "scope": "global",
            "value": "全局中文值"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create global cn var: {bv_cn_global}");

    let (st, set_res) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/bank/sets"),
        Some(&admin_token),
        Some(json!({
            "slug": "custom_ns",
            "name": "Custom Namespace"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create custom_ns set: {set_res}");

    let (st, bv_cn_set) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/bank-variables"),
        Some(&admin_token),
        Some(json!({
            "key": "var_cn_set",
            "name": "接口中文变量",
            "set_slug": "custom_ns",
            "value": "接口中文值"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create set cn var: {bv_cn_set}");

    let (st, bv_cn_secret) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/bank-variables"),
        Some(&admin_token),
        Some(json!({
            "key": "var_cn_secret",
            "name": "机密中文",
            "scope": "global",
            "is_secret": true,
            "value": "TOP_SECRET_CN_999"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create secret cn var: {bv_cn_secret}");

    let (st, tp) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({ "template": "{\"id\":\"${uuid()}\"}", "mode": "json", "project_id": pid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview: {tp}");
    assert_eq!(tp["ok"], true);

    let (st, tp_cn_json) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "{\"g\":\"${vars.global.阿萨德阿萨德}\",\"i\":\"${vars.custom_ns.接口中文变量}\"}",
            "mode": "json",
            "project_id": pid,
            "api_id": api_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview cn json: {tp_cn_json}");
    assert_eq!(tp_cn_json["ok"], true);
    assert_eq!(tp_cn_json["rendered"]["g"], "全局中文值");
    assert_eq!(tp_cn_json["rendered"]["i"], "接口中文值");

    let (st, tp_cn_text) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "g=${vars.global.阿萨德阿萨德},i=${vars.custom_ns.接口中文变量}",
            "mode": "text",
            "project_id": pid,
            "api_id": api_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview cn text: {tp_cn_text}");
    assert_eq!(tp_cn_text["ok"], true);
    assert_eq!(tp_cn_text["rendered_text"], "g=全局中文值,i=接口中文值");

    let (st, tp_cn_undef) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "${vars.global.不存在变量}",
            "mode": "text",
            "project_id": pid
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview cn undef: {tp_cn_undef}");
    assert_eq!(tp_cn_undef["ok"], false);
    assert_eq!(tp_cn_undef["error"]["code"], "template.undefined_variable");

    // Under D-07 secret tiering: Member+ (admin) evaluates in memory with plaintext redacted,
    // while Viewer sees `template.undefined_variable`. Plaintext never leaks to either role.
    let (st, tp_cn_secret) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "{\"s\":\"${vars.global.机密中文}\"}",
            "mode": "json",
            "project_id": pid
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview cn secret: {tp_cn_secret}");
    assert_eq!(tp_cn_secret["ok"], true, "member+ preview should resolve secret in memory: {tp_cn_secret}");
    assert_eq!(tp_cn_secret["rendered"]["s"], "[REDACTED]");
    assert!(
        !tp_cn_secret.to_string().contains("TOP_SECRET_CN_999"),
        "secret value must not appear in preview response: {tp_cn_secret}"
    );

    let (st, viewer_user) = send_json(
        &state,
        Method::POST,
        "/api/users",
        Some(&admin_token),
        Some(json!({
            "username": "tpl_viewer",
            "password": "ViewerPassword123!",
            "display_name": "Template Viewer",
            "role": "user"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create viewer user: {viewer_user}");
    let viewer_id = viewer_user["user"]["id"].as_str().unwrap();
    let (st, _) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/members"),
        Some(&admin_token),
        Some(json!({ "user_id": viewer_id, "role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, viewer_login) = send_json(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "tpl_viewer", "password": "ViewerPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let viewer_token = viewer_login["access_token"].as_str().unwrap();
    let (st, tp_cn_secret_viewer) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(viewer_token),
        Some(json!({
            "template": "{\"s\":\"${vars.global.机密中文}\"}",
            "mode": "json",
            "project_id": pid
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "viewer secret preview: {tp_cn_secret_viewer}");
    assert_eq!(tp_cn_secret_viewer["ok"], false);
    assert_eq!(tp_cn_secret_viewer["error"]["code"], "template.undefined_variable");
    assert!(
        !tp_cn_secret_viewer.to_string().contains("TOP_SECRET_CN_999"),
        "secret value must not appear in viewer preview response: {tp_cn_secret_viewer}"
    );

    let (st, tp_key_global) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "{\"g\":\"${vars.global.var_cn_global}\"}",
            "mode": "json",
            "project_id": pid,
            "api_id": api_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview internal global key: {tp_key_global}");
    assert_eq!(tp_key_global["ok"], false);
    assert_eq!(tp_key_global["error"]["code"], "template.undefined_variable");

    let (st, tp_key_iface) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "${vars.interface.var_cn_api}",
            "mode": "text",
            "project_id": pid,
            "api_id": api_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview internal iface key: {tp_key_iface}");
    assert_eq!(tp_key_iface["ok"], false);
    assert_eq!(tp_key_iface["error"]["code"], "template.undefined_variable");

    for (tpl, mode) in [
        ("{\"ok\":\"${vars.global}\"}", "json"),
        ("${vars.custom_ns}", "text"),
        ("${vars}", "text"),
    ] {
        let (st, tp_ns) = send_json(
            &state,
            Method::POST,
            "/api/template/preview",
            Some(&admin_token),
            Some(json!({
                "template": tpl,
                "mode": mode,
                "project_id": pid,
                "api_id": api_id
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "template_preview namespace {tpl}: {tp_ns}");
        assert_eq!(tp_ns["ok"], false);
        assert_eq!(tp_ns["error"]["code"], "template.namespace_not_renderable");
    }

    // Legacy `vars.interface` namespace is removed and must evaluate as undefined.
    let (st, tp_no_iface) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "${vars.interface}",
            "mode": "text",
            "project_id": pid,
            "api_id": api_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview removed iface: {tp_no_iface}");
    assert_eq!(tp_no_iface["ok"], false);
    assert_eq!(tp_no_iface["error"]["code"], "template.undefined_variable");

    let (st, tp_top_global) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "${global}",
            "mode": "text",
            "project_id": pid,
            "api_id": api_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview top-level global: {tp_top_global}");
    assert_eq!(tp_top_global["ok"], false);
    assert_eq!(tp_top_global["error"]["code"], "template.undefined_variable");

    // Unified request context: request.body.*, request.raw_body, request.client_ip, request.form.*
    let (st, tp_ctx) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "{\"id\":\"${request.body.user.id}\",\"raw\":\"${request.raw_body}\",\"ip\":\"${request.client_ip}\",\"param\":\"${request.path_params.order_id}\"}",
            "mode": "json",
            "request": {
                "method": "POST",
                "path": "/orders/901",
                "path_params": { "order_id": "901" },
                "body": "{\"user\":{\"id\":\"u-901\"}}",
                "client_ip": "198.51.100.88"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview unified ctx: {tp_ctx}");
    assert_eq!(tp_ctx["ok"], true);
    assert_eq!(tp_ctx["rendered"]["id"], "u-901");
    assert_eq!(tp_ctx["rendered"]["raw"], "{\"user\":{\"id\":\"u-901\"}}");
    assert_eq!(tp_ctx["rendered"]["ip"], "198.51.100.88");
    assert_eq!(tp_ctx["rendered"]["param"], "901");

    let (st, tp_form) = send_json(
        &state,
        Method::POST,
        "/api/template/preview",
        Some(&admin_token),
        Some(json!({
            "template": "{\"u\":\"${request.form.user}\",\"raw\":\"${request.raw_body}\"}",
            "mode": "json",
            "request": {
                "method": "POST",
                "path": "/login",
                "body_format": "urlencoded",
                "body_rows": [
                    { "key": "user", "value": "bob", "enabled": true },
                    { "key": "disabled", "value": "nope", "enabled": false }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_preview form ctx: {tp_form}");
    assert_eq!(tp_form["ok"], true);
    assert_eq!(tp_form["rendered"], json!({ "u": "bob", "raw": "user=bob" }));

    let (st, tv) = send_json(
        &state,
        Method::POST,
        "/api/template/validate",
        Some(&admin_token),
        Some(json!({ "template": "{\"a\":1}", "mode": "json" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tv["ok"], true);

    let (st, tv_cn) = send_json(
        &state,
        Method::POST,
        "/api/template/validate",
        Some(&admin_token),
        Some(json!({ "template": "{\"g\":\"${vars.global.阿萨德阿萨德}\"}", "mode": "json" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_validate cn: {tv_cn}");
    assert_eq!(tv_cn["ok"], true);
    assert_eq!(tv_cn["issues"], json!([]));

    let (st, tv_text) = send_json(
        &state,
        Method::POST,
        "/api/template/validate",
        Some(&admin_token),
        Some(json!({
            "template": "payment ok ${now_iso()}",
            "format": "text",
            "mode": "auto",
            "is_json": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_validate text: {tv_text}");
    assert_eq!(tv_text["ok"], true);
    assert_eq!(tv_text["mode"], "text");
    assert_eq!(tv_text["issues"], json!([]));

    let (st, tv_text_dir) = send_json(
        &state,
        Method::POST,
        "/api/template/validate",
        Some(&admin_token),
        Some(json!({
            "template": "{\"$if\":\"true\",\"$then\":\"ok\"}",
            "format": "text",
            "mode": "auto"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_validate text directive: {tv_text_dir}");
    assert_eq!(tv_text_dir["ok"], false);
    assert_eq!(tv_text_dir["mode"], "text");
    assert_eq!(tv_text_dir["issues"][0]["code"], "directives_require_json_format");

    let (st, tv_text_bad) = send_json(
        &state,
        Method::POST,
        "/api/template/validate",
        Some(&admin_token),
        Some(json!({
            "template": "payment ok ${now_iso(",
            "format": "text",
            "mode": "auto"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_validate text unclosed: {tv_text_bad}");
    assert_eq!(tv_text_bad["ok"], false);
    assert_eq!(tv_text_bad["mode"], "text");
    assert_eq!(tv_text_bad["issues"][0]["code"], "template.syntax_error");

    let (st, tv_asset_bad) = send_json(
        &state,
        Method::POST,
        "/api/template/validate",
        Some(&admin_token),
        Some(json!({
            "template": "not-an-asset",
            "format": "asset",
            "mode": "auto"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_validate asset bad: {tv_asset_bad}");
    assert_eq!(tv_asset_bad["ok"], false);
    assert_eq!(tv_asset_bad["mode"], "asset");
    assert_eq!(tv_asset_bad["issues"][0]["code"], "invalid_asset_body");

    let (st, tdup) = send_json(
        &state,
        Method::POST,
        "/api/template/json-duplicates",
        Some(&admin_token),
        Some(json!({ "text": "{\"a\": 1, \"a\": 2}" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tdup["valid"], true);
    assert_eq!(tdup["duplicates"].as_array().unwrap().len(), 1);

    let (st, ttry) = send_json(
        &state,
        Method::POST,
        "/api/template/try",
        Some(&admin_token),
        Some(json!({ "expression": "${1 + 2}", "project_id": pid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ttry["ok"], true);
    assert_eq!(ttry["value"], 3);

    let (st, ttry_cn) = send_json(
        &state,
        Method::POST,
        "/api/template/try",
        Some(&admin_token),
        Some(json!({ "expression": "${vars.global.阿萨德阿萨德}", "project_id": pid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "template_try cn: {ttry_cn}");
    assert_eq!(ttry_cn["ok"], true);
    assert_eq!(ttry_cn["value"], "全局中文值");

    let (st, trv) = send_json(
        &state,
        Method::POST,
        "/api/template/resolve-vars",
        Some(&admin_token),
        Some(json!({ "project_id": pid, "items": [{ "key": "h1", "text": "hello" }, { "key": "h2", "text": "${vars.global.阿萨德阿萨德}" }] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(trv["items"][0]["text"], "hello");
    assert_eq!(trv["items"][1]["text"], "全局中文值");

    // P1-9: resolve-vars exceeding 100 items rejected with 400 validation_failed
    let too_many_items: Vec<Value> = (0..101)
        .map(|i| json!({ "key": format!("k{i}"), "text": "v" }))
        .collect();
    let (st, _) = send_json(
        &state,
        Method::POST,
        "/api/template/resolve-vars",
        Some(&admin_token),
        Some(json!({ "project_id": pid, "items": too_many_items })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, tloc) = send_json(
        &state,
        Method::GET,
        "/api/template/faker/locales",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tloc["locales"].as_array().unwrap().len(), 12);

    let (st, tfn) = send_json(
        &state,
        Method::GET,
        "/api/template/functions",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let funcs = tfn["functions"].as_array().unwrap();
    assert_eq!(funcs.len(), 74);
    assert!(tfn["categories"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["key"] == "faker"));
    assert!(funcs.iter().any(|f| f["name"] == "faker.name"));
    assert!(funcs.iter().any(|f| f["name"] == "faker.id_card_cn"));

    let (st, tman) = send_json(
        &state,
        Method::GET,
        "/api/template/manual",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tman["format"], "markdown");
    assert!(!tman["content"].as_str().unwrap().is_empty());

    // 12. Example image preview (both uploaded asset & url asset)
    let (st, up_asset) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/assets"),
        Some(&admin_token),
        Some(json!({
            "asset_key": "preview_png",
            "kind": "mock_attachment",
            "name": "Preview PNG",
            "filename": "preview.png",
            "mime_type": "image/png",
            "content_b64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create upload asset: {up_asset}");
    let up_asset_id = up_asset["asset"]["id"].as_str().unwrap().to_string();

    let (st, url_asset) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/assets"),
        Some(&admin_token),
        Some(json!({
            "asset_key": "preview_url",
            "kind": "url",
            "name": "Preview URL",
            "filename": "remote.png",
            "url": "https://example.com/demo.png"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create url asset: {url_asset}");

    let (st, img_ex1) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/apis/{api_id}/examples"),
        Some(&admin_token),
        Some(json!({
            "name": "Asset Image",
            "status_code": 200,
            "response_format": "asset",
            "response_body": format!("asset:{up_asset_id}"),
            "is_default": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create image ex1: {img_ex1}");
    let ex1_id = img_ex1["example"]["id"].as_str().unwrap().to_string();

    let (st, hdrs, raw_img) = send_bytes(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/examples/{ex1_id}/image"),
        Some(&admin_token),
        None,
        Bytes::new(),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "get upload example image");
    assert_eq!(
        hdrs.get(http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert!(!raw_img.is_empty());

    let (st, img_ex2) = send_json(
        &state,
        Method::POST,
        &format!("/api/projects/{pid}/apis/{api_id}/examples"),
        Some(&admin_token),
        Some(json!({
            "name": "URL Image",
            "status_code": 200,
            "response_format": "asset",
            "response_body": "asset:preview_url",
            "is_default": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create image ex2: {img_ex2}");
    let ex2_id = img_ex2["example"]["id"].as_str().unwrap().to_string();

    let (st, url_res) = send_json(
        &state,
        Method::GET,
        &format!("/api/projects/{pid}/examples/{ex2_id}/image"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "get url example image: {url_res}");
    assert_eq!(url_res["kind"], "url");
    assert_eq!(url_res["url"], "https://example.com/demo.png");

    drop(state);
    db.cleanup().await;
}
