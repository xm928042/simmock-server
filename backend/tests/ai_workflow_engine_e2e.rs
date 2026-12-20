use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::header::AUTHORIZATION;
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use simmock_template::DesktopLocalPolicy;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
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
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-wf-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-wf-2026";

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
        let db_name = format!("simmock_e2e_wf_{}", &suffix[..10]);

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
        Some(SocketAddr::from(([127, 0, 0, 1], 46464))),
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

#[tokio::test]
async fn confirm_tokens_actions_and_workflow_state_machine_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        // 1. Setup superadmin + member dev + project + initial API + example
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

        let (st, _, dev_user) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&super_jwt),
            &[],
            Some(json!({ "username": "devuser", "password": "DevUser!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let dev_id = dev_user["user"]["id"].as_str().unwrap().to_string();

        let (st, _, dev_login) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            &[],
            Some(json!({ "username": "devuser", "password": "DevUser!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let dev_jwt = dev_login["access_token"].as_str().unwrap().to_string();

        let (st, _, proj_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({ "code": "wf-alpha", "name": "WF Alpha" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_id = proj_res["project"]["id"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/wf-alpha/members",
            Some(&super_jwt),
            &[],
            Some(json!({ "user_id": dev_id, "role": "member" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, api_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/wf-alpha/apis",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "name": "Users List",
                "protocol": "http",
                "method": "GET",
                "path": "/users"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let api_id = api_res["api"]["id"].as_str().unwrap().to_string();

        let (st, _, ex_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/wf-alpha/apis/{api_id}/examples"),
            Some(&dev_jwt),
            &[],
            Some(json!({
                "name": "Initial 200",
                "status_code": 200,
                "response_body": "{\"initial\":true}",
                "is_default": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let ex_id = ex_res["example"]["id"].as_str().unwrap().to_string();

        let (st, _, conv_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&dev_jwt),
            &[],
            Some(json!({ "project_ref": "wf-alpha", "title": "WF E2E Session" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let conv_id = conv_res["id"].as_str().unwrap().to_string();

        // 2. Direct Actions + Fail-Closed Permissions + Confirm Token Anti-Replay & TOCTOU + Undo
        let tpl_preview_req = json!({
            "conversation_id": conv_id,
            "kind": "template",
            "example_id": ex_id,
            "response_body": "{\"updated_by_ai\":true}"
        });
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/preview",
            Some(&dev_jwt),
            &[],
            Some(tpl_preview_req.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Enable all 4 AI permissions for devuser
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/ai/assistant/permissions",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "allow_create": true,
                "allow_update": true,
                "allow_delete": true,
                "allow_datasource_query": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Granting `delete` at session level MUST be rejected 400
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/grant",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "project_id": proj_id,
                "capability": "entity_delete",
                "action": "delete"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Read-only SQL guard rejects write SQL (`DELETE FROM`) & multi-statement smuggling
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/preview",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "sql",
                "project_id": proj_id,
                "name": "Danger SQL",
                "sql_text": "DELETE FROM simmock_users"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Grant `template_edit` (`update`), preview, tamper digest rejected, issue `smct_` token
        let (st, _, preview_ok) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/preview",
            Some(&dev_jwt),
            &[],
            Some(tpl_preview_req.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(preview_ok["requires_grant"], true);
        let tpl_digest = preview_ok["payload_digest"].as_str().unwrap().to_string();

        // Applying before session grant MUST fail 403 even with confirm_token
        let (st, _, tok_ok) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/confirm-token",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"updated_by_ai\":true}",
                "payload_digest": tpl_digest
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let confirm_tok = tok_ok["token"].as_str().unwrap().to_string();
        assert!(confirm_tok.starts_with("smct_"));

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/confirm-token",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"updated_by_ai\":true}",
                "payload_digest": "0".repeat(64)
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/grant",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "project_id": proj_id,
                "capability": "template_edit",
                "action": "update"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Concurrent double-apply with exact same `smct_` token -> 1 OK + 1 409 conflict
        let apply_body = json!({
            "conversation_id": conv_id,
            "kind": "template",
            "example_id": ex_id,
            "response_body": "{\"updated_by_ai\":true}",
            "confirm_token": confirm_tok
        });
        let (r1, r2) = tokio::join!(
            send_req(
                &state,
                Method::POST,
                "/api/ai/assistant/actions/apply",
                Some(&dev_jwt),
                &[],
                Some(apply_body.clone()),
            ),
            send_req(
                &state,
                Method::POST,
                "/api/ai/assistant/actions/apply",
                Some(&dev_jwt),
                &[],
                Some(apply_body),
            ),
        );
        let mut statuses = vec![r1.0, r2.0];
        statuses.sort_by_key(|s| s.as_u16());
        assert_eq!(statuses, vec![StatusCode::OK, StatusCode::CONFLICT]);
        let action_id = if r1.0 == StatusCode::OK {
            r1.2["action_id"].as_str().unwrap().to_string()
        } else {
            r2.2["action_id"].as_str().unwrap().to_string()
        };

        // Replay token sequentially MUST fail 409 `server.confirm_token_already_used`
        let (st, _, replay_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/apply",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"updated_by_ai\":true}",
                "confirm_token": confirm_tok
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(replay_res["error"]["code"], "server.confirm_token_already_used");

        // Undo applied template action cleanly restores `{"initial":true}` & blocks double undo
        let (st, _, undo_ok) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/assistant/actions/{action_id}/undo"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "conversation_id": conv_id })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(undo_ok["undone"], true);

        let ex_uuid = Uuid::parse_str(&ex_id).unwrap();
        let restored_body: String = sqlx::query_scalar(
            "SELECT response_body FROM simmock_api_examples WHERE id = $1",
        )
        .bind(ex_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(restored_body, "{\"initial\":true}");

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/assistant/actions/{action_id}/undo"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "conversation_id": conv_id })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // TOCTOU test: issue token, mutate target in DB directly, apply -> 409
        let (st, _, p2) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/preview",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"toctou\":1}"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, tok2) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/confirm-token",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"toctou\":1}",
                "payload_digest": p2["payload_digest"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        sqlx::query("UPDATE simmock_api_examples SET updated_at = updated_at + INTERVAL '1 second' WHERE id = $1")
            .bind(ex_uuid)
            .execute(&pool)
            .await
            .unwrap();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/apply",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"toctou\":1}",
                "confirm_token": tok2["token"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Cross-conversation confirm_token replay MUST fail 403
        let (st, _, conv2_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&dev_jwt),
            &[],
            Some(json!({ "project_ref": "wf-alpha", "title": "Other Session" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let conv2_id = conv2_res["id"].as_str().unwrap().to_string();
        let (st, _, p_cross) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/preview",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"cross\":1}"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, tok_cross) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/confirm-token",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"cross\":1}",
                "payload_digest": p_cross["payload_digest"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/actions/apply",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "conversation_id": conv2_id,
                "kind": "template",
                "example_id": ex_id,
                "response_body": "{\"cross\":1}",
                "confirm_token": tok_cross["token"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 3. Multi-Step AI Workflow State Machine
        // Reject cyclic DAG & whitespace-padded `step_key` (`" s1 "`)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "message": "Whitespace step_key test",
                "project_id": proj_id,
                "steps": [
                    { "step_key": " s1 ", "tool_name": "create_directory", "input": { "path": "/ws" }, "depends_on": [] }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "message": "Cyclic test",
                "project_id": proj_id,
                "steps": [
                    { "step_key": "a", "tool_name": "create_directory", "input": { "path": "/a" }, "depends_on": ["b"] },
                    { "step_key": "b", "tool_name": "create_directory", "input": { "path": "/b" }, "depends_on": ["a"] }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Create 3-step DAG via SSE `/workflows/plan/stream` with clarification + `$ref`
        let plan_req_bytes = serde_json::to_vec(&json!({
            "message": "Build orders endpoint, example stub, and query",
            "project_ref": "wf-alpha",
            "conversation_id": conv_id,
            "two_stage": true,
            "clarifications": [{
                "key": "order_path",
                "prompt": "Confirm route path",
                "required": true,
                "step_id": "s1",
                "field_path": "path"
            }],
            "steps": [
                {
                    "step_key": "s1",
                    "tool_name": "create_api",
                    "input": { "name": "Orders", "protocol": "http", "method": "POST", "path": "/draft" },
                    "depends_on": []
                },
                {
                    "step_key": "s2",
                    "tool_name": "create_example",
                    "input": { "api_id": "$ref:s1.output.api_id", "name": "Created", "status_code": 201, "response_body": "{\"created\":true}" },
                    "depends_on": ["s1"]
                },
                {
                    "step_key": "s3",
                    "tool_name": "create_bank_operation",
                    "input": { "name": "Check Order", "sql_text": "SELECT 1", "_simulate_ambiguous": true },
                    "depends_on": ["s2"]
                }
            ]
        }))
        .unwrap();
        let (st, _, plan_sse_bytes) = send_bytes(
            &state,
            Method::POST,
            "/api/ai/workflows/plan/stream",
            Some(&dev_jwt),
            &[("content-type", "application/json")],
            Bytes::from(plan_req_bytes),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let plan_sse = String::from_utf8(plan_sse_bytes.to_vec()).unwrap();
        assert!(plan_sse.contains("event: progress"));
        assert!(plan_sse.contains("event: done"));

        let (st, _, task_list) = send_req(
            &state,
            Method::GET,
            "/api/ai/workflows/tasks?project_ref=wf-alpha",
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(task_list.as_array().unwrap().len(), 1);
        let mut task = task_list[0].clone();
        let task_id = task["id"].as_str().unwrap().to_string();
        assert_eq!(task["status"], "awaiting_outline");

        // `pause` in `awaiting_outline` MUST fail 409 (prevents `pause -> resume` bypass)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/pause"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Outline revise + confirm (`revision` mismatch rejected 409)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/outline/confirm"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": 99 })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _, revised_task) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/outline/revise"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": task["revision"], "feedback": "Make orders endpoint idempotent" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        task = revised_task;

        let (st, _, confirmed_task) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/outline/confirm"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": task["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        task = confirmed_task;
        assert_eq!(task["status"], "needs_clarification");

        // `approve` in `needs_clarification` MUST fail 409
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s1/approve"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": task["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Answer clarification -> merges path into `s1.input` and transitions to `awaiting_approval`
        let (st, _, clarified_task) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/clarifications"),
            Some(&dev_jwt),
            &[],
            Some(json!({
                "revision": task["revision"],
                "answers": { "order_path": "/orders" }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        task = clarified_task;
        assert_eq!(task["status"], "awaiting_approval");
        assert_eq!(task["steps"][0]["input"]["path"], "/orders");

        // Approve `s1`, patch `s1` input -> clears `approval_digest`, then test permission revoke stale check!
        let (st, _, app_s1) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s1/approve"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": task["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let approved_s1_digest = app_s1["steps"][0]["approval_digest"]
            .as_str()
            .unwrap()
            .to_string();

        // Verify 4-digest record persisted
        let task_uuid = Uuid::parse_str(&task_id).unwrap();
        let digest_cnt: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_ai_workflow_approval_records WHERE task_id = $1 AND step_key = 's1'",
        )
        .bind(task_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(digest_cnt, 1);

        // Patching input invalidates prior `approval_digest`
        let (st, _, patched_s1) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s1/input"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": app_s1["revision"], "input": { "name": "Orders Create API" } })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        task = patched_s1;
        let patched_s1_digest = task["steps"][0]["approval_digest"].as_str().unwrap();
        assert_ne!(patched_s1_digest, approved_s1_digest);
        assert_eq!(task["steps"][0]["status"], "awaiting_approval");

        // Re-approve `s1`, temporarily revoke `allow_create` -> `run` MUST reject 403!
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s1/approve"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": task["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/ai/assistant/permissions",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "allow_create": false,
                "allow_update": true,
                "allow_delete": true,
                "allow_datasource_query": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/run"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Restore `allow_create` & approve `s1`, `s2`, `s3`, then run `s1` and `s2` (`$ref` resolution!)
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            "/api/ai/assistant/permissions",
            Some(&dev_jwt),
            &[],
            Some(json!({
                "allow_create": true,
                "allow_update": true,
                "allow_delete": true,
                "allow_datasource_query": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // P2-26: Pre-approving `s2` with unresolved `$ref:s1.output.api_id` before `s1` finishes MUST fail 409!
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s2/approve"),
            Some(&dev_jwt),
            &[],
            Some(json!({})),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        for sk in ["s1", "s3"] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{task_id}/steps/{sk}/approve"),
                Some(&dev_jwt),
                &[],
                Some(json!({})),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
        }

        // Run `s1` (create_api) -> epoch=1
        let (st, _, after_s1) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/run"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(after_s1["steps"][0]["status"], "completed");
        let eff_s1_id = after_s1["effects"][0]["id"].as_str().unwrap().to_string();

        // Now that `s1` completed, approving `s2` resolves `$ref:s1.output.api_id` cleanly -> 200 OK
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s2/approve"),
            Some(&dev_jwt),
            &[],
            Some(json!({})),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Re-approving an already `completed` step MUST fail 409
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s1/approve"),
            Some(&dev_jwt),
            &[],
            Some(json!({})),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Run `s2` (`$ref:s1.output.api_id` -> create_example) -> epoch=2
        let (st, _, after_s2) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/run"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(after_s2["steps"][1]["status"], "completed");
        let eff_s2_id = after_s2["effects"][1]["id"].as_str().unwrap().to_string();
        assert_eq!(after_s2["effect_scopes"][0]["epoch"], 2);

        // Run `s3` (`_simulate_ambiguous: true`) -> transitions to `awaiting_reconcile`, blocks `run` & `retry` & out-of-order `undo` & `reject`
        let (st, _, after_s3_amb) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/run"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(after_s3_amb["status"], "awaiting_reconciliation");
        assert_eq!(after_s3_amb["steps"][2]["status"], "ambiguous");
        assert!(
            !after_s3_amb["allowed_actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("cancel")),
            "awaiting_reconciliation must not expose cancel action"
        );

        // `run`, `retry`, `reject`, `pause`, `cancel`, and `undo` while scope has active ambiguous effect MUST fail 409
        for blocked_uri in [
            format!("/api/ai/workflows/tasks/{task_id}/run"),
            format!("/api/ai/workflows/tasks/{task_id}/steps/s3/retry"),
            format!("/api/ai/workflows/tasks/{task_id}/effects/{eff_s2_id}/undo"),
            format!("/api/ai/workflows/tasks/{task_id}/pause"),
            format!("/api/ai/workflows/tasks/{task_id}/cancel"),
        ] {
            let (st, _, _) = send_req(&state, Method::POST, &blocked_uri, Some(&dev_jwt), &[], None).await;
            assert_eq!(st, StatusCode::CONFLICT);
        }
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s3/reject"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "feedback": "Try bypass reconcile" })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Reconcile with `advance_generation` -> writes `simmock_ai_workflow_effect_generations`, unlocks scope
        let (st, _, rec_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/reconcile"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "resolution": "advance_generation" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rec_res["status"], "awaiting_approval");

        // Reconcile when task is no longer `awaiting_reconciliation` MUST fail 409 (P1-B)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/reconcile"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "resolution": "advance_generation" })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // `PUT /plan` while task has `completed` steps (`s1`, `s2`) MUST fail 409
        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            &format!("/api/ai/workflows/tasks/{task_id}/plan"),
            Some(&dev_jwt),
            &[],
            Some(json!({
                "revision": rec_res["revision"],
                "steps": [
                    { "step_key": "r1", "tool_name": "create_directory", "input": { "path": "/r1" }, "depends_on": [] }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let gen_cnt: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_ai_workflow_effect_generations WHERE task_id = $1 AND step_key = 's3'",
        )
        .bind(task_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(gen_cnt, 1);

        // Reject `s3` -> replan -> confirm (preserves `s1` and `s2` as `completed`!)
        let (st, _, rej_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s3/reject"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "feedback": "Remove simulated ambiguity and finalize query" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rej_res["status"], "replanning");

        let (st, _, rrun) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/replan/run"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(rrun["proposed_plan"].is_object());

        let (st, _, rconf) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/replan/confirm"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": rrun["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rconf["steps"][0]["status"], "completed");
        assert_eq!(rconf["steps"][1]["status"], "completed");
        assert_eq!(rconf["steps"][2]["status"], "awaiting_approval");

        // Clear `_simulate_ambiguous` on `s3`, approve, and run -> task completes!
        let (st, _, patch_s3) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s3/input"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": rconf["revision"], "input": { "_simulate_ambiguous": false } })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s3/approve"),
            Some(&dev_jwt),
            &[],
            Some(json!({ "revision": patch_s3["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, done_task) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/run"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(done_task["status"], "completed");
        for blocked_post in [
            format!("/api/ai/workflows/tasks/{task_id}/steps/s1/retry"),
            format!("/api/ai/workflows/tasks/{task_id}/replan/reject"),
        ] {
            let (st, _, _) = send_req(&state, Method::POST, &blocked_post, Some(&dev_jwt), &[], None).await;
            assert_eq!(st, StatusCode::CONFLICT);
        }
        let eff_s3_id = done_task["effects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["step_key"] == "s3" && e["state"] == "succeeded")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        // LIFO Epoch Undo: undoing `eff_s1_id` (epoch 1) while `scope.epoch == 3` MUST fail 409!
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/effects/{eff_s1_id}/undo"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Downgrade member to `viewer` -> `effects/{id}/undo` MUST fail 403!
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/wf-alpha/members/{dev_id}"),
            Some(&super_jwt),
            &[],
            Some(json!({ "role": "viewer" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/effects/{eff_s3_id}/undo"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/wf-alpha/members/{dev_id}"),
            Some(&super_jwt),
            &[],
            Some(json!({ "role": "member" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Undo strictly in LIFO order: `s3` -> `s2` -> `s1` cleanly resets epoch back to 0!
        for eff_id in [&eff_s3_id, &eff_s2_id, &eff_s1_id] {
            let (st, _, u_res) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{task_id}/effects/{eff_id}/undo"),
                Some(&dev_jwt),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            let _ = u_res;
        }

        let (st, _, final_task) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks/{task_id}"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(final_task["effect_scopes"][0]["epoch"], 0);

        // Pause / Resume / Cancel transitions
        let (st, _, p_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/pause"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(p_res["status"], "paused");

        let (st, _, res_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/resume"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(res_res["status"], "awaiting_approval");

        let (st, _, c_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/cancel"),
            Some(&dev_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(c_res["status"], "cancelled");
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("AI workflow engine E2E test panicked");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MockLlmMode {
    MultiProto,
    Repair,
    PermissionWrite,
    ReplanPlan,
}

#[derive(Debug)]
struct MockLlmState {
    mode: MockLlmMode,
    requests: Vec<Value>,
}

fn mock_step(
    step_key: &str,
    tool_name: &str,
    input: Value,
    depends_on: Vec<&str>,
    title: &str,
    preview: &str,
    rationale: &str,
) -> Value {
    json!({
        "step_key": step_key,
        "tool_name": tool_name,
        "input": input,
        "depends_on": depends_on,
        "title": title,
        "preview": preview,
        "rationale": rationale
    })
}

fn multi_proto_plan_json() -> Value {
    json!({
        "goal": "创建一个订单服务项目并配置多协议接口",
        "summary": "先创建订单服务项目，再依次创建 HTTP、GraphQL、SSE、WebSocket 与 gRPC 接口及协议响应示例",
        "kind": "write",
        "outline": {
            "goal": "创建一个订单服务项目并配置多协议接口",
            "summary": "共 8 个步骤：创建项目、创建五种协议接口，并为 SSE 与 WebSocket 配置响应示例",
            "can_auto_steps": [
                { "title": "创建订单服务项目", "description": "创建项目基础信息", "tool_hint": "create_project" },
                { "title": "创建 HTTP 订单查询接口", "description": "GET /orders", "tool_hint": "create_api" },
                { "title": "创建 GraphQL 订单查询接口", "description": "POST /graphql/orders", "tool_hint": "create_api" },
                { "title": "创建 SSE 订单事件流接口", "description": "GET /orders/events", "tool_hint": "create_api" },
                { "title": "创建 SSE 响应示例", "description": "配置 sse_events 帧序列", "tool_hint": "create_example" },
                { "title": "创建 WebSocket 订单聊天接口", "description": "GET /ws/orders", "tool_hint": "create_api" },
                { "title": "创建 WebSocket 响应示例", "description": "配置 ws_rules 规则", "tool_hint": "create_example" },
                { "title": "创建 gRPC 订单查询接口", "description": "order.OrderService/GetOrder", "tool_hint": "create_api" }
            ],
            "manual_checkpoints": [],
            "assumptions": ["默认使用本地项目编码 order-svc"],
            "questions": []
        },
        "clarifications": [],
        "steps": [
            mock_step(
                "step_1",
                "create_project",
                json!({ "code": "order-svc", "name": "订单服务" }),
                vec![],
                "创建订单服务项目",
                "将创建项目「订单服务」（编码 order-svc）",
                "先建立项目，后续接口都挂载到该项目下"
            ),
            mock_step(
                "step_2",
                "create_api",
                json!({
                    "project_id": "$ref:step_1.output.project_id",
                    "name": "订单查询 HTTP",
                    "protocol": "http",
                    "method": "GET",
                    "path": "/orders"
                }),
                vec!["step_1"],
                "创建 HTTP 订单查询接口",
                "将创建 HTTP 接口：GET /orders",
                "提供基础 HTTP 订单查询能力"
            ),
            mock_step(
                "step_3",
                "create_api",
                json!({
                    "project_id": "$ref:step_1.output.project_id",
                    "name": "订单 GraphQL",
                    "protocol": "graphql",
                    "method": "POST",
                    "path": "/graphql/orders"
                }),
                vec!["step_1"],
                "创建 GraphQL 订单查询接口",
                "将创建 GraphQL 接口：POST /graphql/orders",
                "提供 GraphQL 订单查询能力"
            ),
            mock_step(
                "step_4",
                "create_api",
                json!({
                    "project_id": "$ref:step_1.output.project_id",
                    "name": "订单事件 SSE",
                    "protocol": "sse",
                    "method": "GET",
                    "path": "/orders/events"
                }),
                vec!["step_1"],
                "创建 SSE 订单事件流接口",
                "将创建 SSE 接口：GET /orders/events",
                "提供订单事件流推送能力"
            ),
            mock_step(
                "step_5",
                "create_example",
                json!({
                    "api_id": "$ref:step_4.output.api_id",
                    "project_id": "$ref:step_1.output.project_id",
                    "name": "订单 SSE 事件流示例",
                    "response_format": "sse",
                    "status_code": 200,
                    "sse_events": [
                        {
                            "event": "message",
                            "id": "1",
                            "delay_ms": 500,
                            "data": "{\"orderId\":\"${faker.name()}\"}"
                        }
                    ]
                }),
                vec!["step_1", "step_4"],
                "创建 SSE 响应示例",
                "将配置 1 帧 SSE 事件流（延迟 500ms）",
                "为 SSE 接口提供可执行事件帧序列"
            ),
            mock_step(
                "step_6",
                "create_api",
                json!({
                    "project_id": "$ref:step_1.output.project_id",
                    "name": "订单聊天 WebSocket",
                    "protocol": "websocket",
                    "method": "GET",
                    "path": "/ws/orders"
                }),
                vec!["step_1"],
                "创建 WebSocket 订单聊天接口",
                "将创建 WebSocket 接口：GET /ws/orders",
                "提供订单实时聊天通道"
            ),
            mock_step(
                "step_7",
                "create_example",
                json!({
                    "api_id": "$ref:step_6.output.api_id",
                    "project_id": "$ref:step_1.output.project_id",
                    "name": "订单 WebSocket 规则",
                    "response_format": "json",
                    "status_code": 101,
                    "ws_rules": {
                        "on_connect": [
                            { "frame_type": "text", "payload": "{\"type\":\"welcome\"}" }
                        ],
                        "on_message": [{
                            "match_operator": "contains",
                            "match_value": "ping",
                            "reply_delay_ms": 100,
                            "replies": [
                                { "frame_type": "text", "payload": "{\"type\":\"pong\"}" }
                            ]
                        }],
                        "interval_push": {
                            "enabled": true,
                            "interval_ms": 1000,
                            "frame_type": "text",
                            "payload": "{\"type\":\"tick\"}"
                        }
                    }
                }),
                vec!["step_1", "step_6"],
                "创建 WebSocket 响应示例",
                "将配置建连 1 帧与消息规则 1 条",
                "为 WebSocket 接口提供握手与消息回复规则"
            ),
            mock_step(
                "step_8",
                "create_api",
                json!({
                    "project_id": "$ref:step_1.output.project_id",
                    "name": "订单 gRPC 查询",
                    "protocol": "grpc",
                    "method": "POST",
                    "path": "order.OrderService/GetOrder",
                    "grpc_spec": {
                        "proto_asset_key": "order.proto",
                        "service": "order.OrderService",
                        "method_name": "GetOrder",
                        "call_type": "unary"
                    }
                }),
                vec!["step_1"],
                "创建 gRPC 订单查询接口",
                "将创建 gRPC 接口：order.OrderService/GetOrder",
                "提供 gRPC 订单查询契约"
            )
        ]
    })
}

fn revised_outline_json() -> Value {
    json!({
        "goal": "创建一个订单服务项目并配置多协议接口",
        "summary": "已按意见修订：先创建项目，再依次创建 HTTP、GraphQL、SSE、WebSocket 与 gRPC 接口",
        "can_auto_steps": [
            { "title": "创建订单服务项目", "description": "创建项目基础信息", "tool_hint": "create_project" },
            { "title": "创建五种协议接口与示例", "description": "覆盖 HTTP/GraphQL/SSE/WebSocket/gRPC", "tool_hint": "create_api" }
        ],
        "manual_checkpoints": [],
        "assumptions": ["使用本地模拟数据", "保留项目编码 order-svc"],
        "questions": [],
        "domains": ["project", "api", "example"],
        "needs_confirmation": true
    })
}

fn repair_plan_json(valid_delay: bool) -> Value {
    let delay = if valid_delay { 500 } else { 99_999 };
    json!({
        "goal": "创建可校验的 SSE 示例",
        "summary": "创建演示接口与 SSE 响应示例",
        "outline": {
            "goal": "创建可校验的 SSE 示例",
            "summary": "先创建接口再创建 SSE 示例",
            "can_auto_steps": [],
            "manual_checkpoints": [],
            "assumptions": [],
            "questions": []
        },
        "clarifications": [],
        "steps": [
            mock_step(
                "step_1",
                "create_api",
                json!({ "name": "修复演示接口", "protocol": "http", "method": "GET", "path": "/repair" }),
                vec![],
                "创建修复演示接口",
                "将创建 HTTP 接口：GET /repair",
                "为 SSE 示例提供挂载接口"
            ),
            mock_step(
                "step_2",
                "create_example",
                json!({
                    "api_id": "$ref:step_1.output.api_id",
                    "name": "修复 SSE 示例",
                    "response_format": "sse",
                    "status_code": 200,
                    "sse_events": [{
                        "event": "message",
                        "delay_ms": delay,
                        "data": "{\"ok\":true}"
                    }]
                }),
                vec!["step_1"],
                "创建修复 SSE 示例",
                "将配置 SSE 事件帧",
                "验证编译器预校验与自修"
            )
        ]
    })
}

fn permission_plan_json() -> Value {
    json!({
        "goal": "创建权限演示项目",
        "summary": "创建项目以验证权限门禁",
        "clarifications": [],
        "steps": [
            mock_step(
                "step_1",
                "create_project",
                json!({ "code": "perm-demo", "name": "权限演示" }),
                vec![],
                "创建权限演示项目",
                "将创建项目「权限演示」",
                "验证 fail-closed 权限拒绝"
            )
        ]
    })
}

fn replan_initial_plan_json() -> Value {
    json!({
        "goal": "重排演示任务",
        "summary": "创建两个目录用于验证服务端重排",
        "clarifications": [],
        "steps": [
            mock_step(
                "r1",
                "create_directory",
                json!({ "path": "/r1", "name": "r1" }),
                vec![],
                "创建目录 r1",
                "将创建目录 /r1",
                "先创建第一个目录"
            ),
            mock_step(
                "r2",
                "create_directory",
                json!({ "path": "/r2", "name": "r2" }),
                vec![],
                "创建目录 r2",
                "将创建目录 /r2",
                "再创建第二个目录"
            )
        ]
    })
}

fn replan_proposal_json() -> Value {
    json!({
        "goal": "重排演示任务",
        "summary": "已按驳回意见调整剩余目录步骤",
        "outline": {
            "goal": "重排演示任务",
            "summary": "调整剩余目录步骤，保留已完成步骤",
            "can_auto_steps": [],
            "manual_checkpoints": [],
            "assumptions": [],
            "questions": []
        },
        "clarifications": [],
        "steps": [
            mock_step(
                "r1",
                "create_directory",
                json!({ "path": "/r1", "name": "r1" }),
                vec![],
                "创建目录 r1",
                "将创建目录 /r1",
                "保留已完成步骤"
            ),
            mock_step(
                "r2",
                "create_directory",
                json!({ "path": "/r2-revised", "name": "r2-revised" }),
                vec![],
                "修订目录 r2",
                "将创建目录 /r2-revised",
                "按驳回意见调整目录路径"
            )
        ]
    })
}

async fn spawn_mock_llm_server(state: Arc<Mutex<MockLlmState>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock LLM TCP listener");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let state = Arc::clone(&state);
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
                for line in head_str.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse::<usize>().unwrap_or(0);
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
                let body_slice = &buf[body_start..(body_start + content_len).min(buf.len())];
                let req_json: Value =
                    serde_json::from_slice(body_slice).unwrap_or(Value::Null);
                let is_stream = req_json.get("stream").and_then(Value::as_bool) == Some(true);
                let content_value = if is_stream {
                    let mut guard = state.lock().unwrap();
                    guard.requests.push(req_json.clone());
                    None
                } else {
                    let messages = req_json
                        .get("messages")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let system_text = messages
                        .iter()
                        .find(|m| m.get("role").and_then(Value::as_str) == Some("system"))
                        .and_then(|m| m.get("content"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let last_user_text = messages
                        .iter()
                        .rev()
                        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
                        .and_then(|m| m.get("content"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let mut guard = state.lock().unwrap();
                    guard.requests.push(req_json.clone());
                    let mode = guard.mode;
                    let content = if system_text.contains("人工检查点续编器") {
                        checkpoint_resume_json()
                    } else if system_text.contains("大纲修订器") {
                        revised_outline_json()
                    } else if system_text.contains("步骤编译器") {
                        multi_proto_plan_json()
                    } else if system_text.contains("重排器") {
                        replan_proposal_json()
                    } else if system_text.contains("工作流规划器") {
                        match mode {
                            MockLlmMode::MultiProto => multi_proto_plan_json(),
                            MockLlmMode::Repair => {
                                repair_plan_json(last_user_text.contains("未通过编译器校验"))
                            }
                            MockLlmMode::PermissionWrite => permission_plan_json(),
                            MockLlmMode::ReplanPlan => replan_initial_plan_json(),
                        }
                    } else {
                        multi_proto_plan_json()
                    };
                    Some(content)
                };
                if is_stream {
                    let sse_body = concat!(
                        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"internal chain of thought\"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"<think>secret plan</think>Hello \"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
                        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15}}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse_body.len(),
                        sse_body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    return;
                }
                let content_value = content_value.unwrap_or_else(multi_proto_plan_json);
                let resp_body = json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": content_value.to_string() },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 50, "completion_tokens": 80, "total_tokens": 130 }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/v1")
}

fn parse_sse_events(raw: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for block in raw.split("\n\n") {
        let mut event = None;
        let mut data_lines = Vec::new();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("event: ") {
                event = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data: ") {
                data_lines.push(rest);
            }
        }
        if let Some(ev) = event {
            if let Ok(value) = serde_json::from_str::<Value>(&data_lines.join("\n")) {
                out.push((ev, value));
            }
        }
    }
    out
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
    AppState::with_outbound_policy(
        db.pool.clone(),
        cfg,
        Arc::new(DesktopLocalPolicy::default()),
    )
}

struct Phase1Fixture {
    token: String,
    config_id: String,
    base_proj_id: String,
    conv_main: String,
    conv_other: String,
    conv_repair: String,
    conv_perm: String,
    conv_replan: String,
    conv_chat: String,
}

async fn setup_phase1_fixture(state: &AppState, mock_base_url: String) -> Phase1Fixture {
    let (st, _, setup_res) = send_req(
        state,
        Method::POST,
        "/api/auth/setup",
        None,
        &[],
        Some(json!({ "username": "superadmin", "password": "SuperAdmin!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let token = setup_res["access_token"].as_str().unwrap().to_string();

    let (st, _, proj_res) = send_req(
        state,
        Method::POST,
        "/api/projects",
        Some(&token),
        &[],
        Some(json!({ "code": "wf-base", "name": "WF Base" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let base_proj_id = proj_res["project"]["id"].as_str().unwrap().to_string();

    let (st, _, cfg_res) = send_req(
        state,
        Method::POST,
        "/api/users/me/ai-configs",
        Some(&token),
        &[],
        Some(json!({
            "name": "Mock Planner",
            "base_url": mock_base_url,
            "model": "deepseek-reasoner",
            "api_key": "sk-mock-key",
            "api_format": "openai_chat",
            "max_tokens": 2048,
            "context_window": 8192
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let config_id = cfg_res["id"].as_str().unwrap().to_string();

    let mut conv_ids = Vec::new();
    for title in ["main", "other", "repair", "perm", "replan", "chat"] {
        let (st, _, conv_res) = send_req(
            state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&token),
            &[],
            Some(json!({ "title": format!("phase1-{title}") })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        conv_ids.push(conv_res["id"].as_str().unwrap().to_string());
    }
    Phase1Fixture {
        token,
        config_id,
        base_proj_id,
        conv_main: conv_ids[0].clone(),
        conv_other: conv_ids[1].clone(),
        conv_repair: conv_ids[2].clone(),
        conv_perm: conv_ids[3].clone(),
        conv_replan: conv_ids[4].clone(),
        conv_chat: conv_ids[5].clone(),
    }
}

async fn enable_all_ai_permissions(state: &AppState, token: &str) {
    let (st, _, _) = send_req(
        state,
        Method::PUT,
        "/api/ai/assistant/permissions",
        Some(token),
        &[],
        Some(json!({
            "allow_create": true,
            "allow_update": true,
            "allow_delete": true,
            "allow_datasource_query": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn phase1_fast_path_permission_repair_isolation_and_true_stream_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let mock_state = Arc::new(Mutex::new(MockLlmState {
        mode: MockLlmMode::MultiProto,
        requests: Vec::new(),
    }));
    let mock_base_url = spawn_mock_llm_server(Arc::clone(&mock_state)).await;
    let mock_for_test = Arc::clone(&mock_state);

    let handle = tokio::spawn(async move {
        let fx = setup_phase1_fixture(&state, mock_base_url).await;

        // Fast-path deterministic navigation & capability overview with zero LLM calls.
        let before_calls = mock_for_test.lock().unwrap().requests.len();
        let (st, _, fast) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "帮我打开审计",
                "conversation_id": fx.conv_main,
                "selected_config_id": fx.config_id,
                "locale": "zh-CN",
                "orchestrate": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(fast["task"].is_null());
        assert_eq!(fast["navigate"]["route_name"], "audit");
        assert!(fast["boundary"].as_str().unwrap().contains("审计"));
        assert_eq!(fast["kind"], "execute");
        assert_eq!(fast["plan"], json!({}));
        assert_eq!(fast["issues"], json!([]));
        assert_eq!(mock_for_test.lock().unwrap().requests.len(), before_calls);

        let (st, _, cap) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "你都能帮我做些什么",
                "conversation_id": fx.conv_main,
                "selected_config_id": fx.config_id
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(cap["task"].is_null());
        assert_eq!(cap["intent_reason"], "capability_overview");
        assert_eq!(cap["kind"], "answer");
        assert!(cap["boundary"].as_str().unwrap().contains("SimMock"));
        assert_eq!(mock_for_test.lock().unwrap().requests.len(), before_calls);

        let (st, _, nav_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{}/messages", fx.conv_main),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(nav_msgs.as_array().unwrap().iter().any(|m| {
            m["role"] == "assistant" && m["meta"]["navigate"]["route_name"] == "audit"
        }));

        // Fail-closed permission denial returns task: null + permission_denied and restores history.
        mock_for_test.lock().unwrap().mode = MockLlmMode::PermissionWrite;
        let (st, _, denied) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "创建一个权限演示项目",
                "conversation_id": fx.conv_perm,
                "selected_config_id": fx.config_id,
                "two_stage": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(denied["task"].is_null());
        assert_eq!(denied["intent_reason"], "permission_denied");
        assert_eq!(denied["kind"], "write");
        assert!(denied["permission_denied"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("create")));
        assert!(!denied["permission_message"].as_str().unwrap().is_empty());
        let (st, _, empty_tasks) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks?conversation_id={}", fx.conv_perm),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(empty_tasks.as_array().unwrap().is_empty());
        let (st, _, denied_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{}/messages", fx.conv_perm),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(denied_msgs.as_array().unwrap().len(), 2);
        assert!(denied_msgs.as_array().unwrap().iter().any(|m| {
            m["role"] == "assistant"
                && m["meta"]["permission_denied"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|v| v.as_str() == Some("create")))
        }));

        enable_all_ai_permissions(&state, &fx.token).await;

        // Compile pre-validation self-repair: 99999ms rejected -> 500ms accepted.
        mock_for_test.lock().unwrap().mode = MockLlmMode::Repair;
        let (st, _, repaired) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "创建并校验 SSE 示例",
                "conversation_id": fx.conv_repair,
                "selected_config_id": fx.config_id,
                "two_stage": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let repaired_task = &repaired["task"];
        assert_eq!(repaired_task["status"], "awaiting_approval");
        let sse_delay = repaired_task["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step_key"] == "step_2")
            .unwrap()["input"]["sse_events"][0]["delay_ms"]
            .as_i64()
            .unwrap();
        assert_eq!(sse_delay, 500);
        let saw_repair_error = mock_for_test.lock().unwrap().requests.iter().any(|req| {
            req.get("messages")
                .and_then(Value::as_array)
                .is_some_and(|msgs| {
                    msgs.iter().any(|m| {
                        m.get("role").and_then(Value::as_str) == Some("user")
                            && m.get("content")
                                .and_then(Value::as_str)
                                .is_some_and(|text| {
                                    text.contains("未通过编译器校验") && text.contains("delay_ms")
                                })
                    })
                })
        });
        assert!(saw_repair_error, "repair round must feed compile error back to LLM");

        // Conversation isolation for explicit deterministic tasks.
        let (st, _, iso_main) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "主会话隔离任务",
                "conversation_id": fx.conv_main,
                "two_stage": false,
                "steps": [{
                    "step_key": "iso_main",
                    "tool_name": "create_project",
                    "input": { "code": "iso-main", "name": "Iso Main" },
                    "depends_on": []
                }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let main_task_id = iso_main["task"]["id"].as_str().unwrap().to_string();
        let (st, _, iso_other) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "其他会话隔离任务",
                "conversation_id": fx.conv_other,
                "two_stage": false,
                "steps": [{
                    "step_key": "iso_other",
                    "tool_name": "create_project",
                    "input": { "code": "iso-other", "name": "Iso Other" },
                    "depends_on": []
                }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let other_task_id = iso_other["task"]["id"].as_str().unwrap().to_string();
        assert_eq!(iso_other["task"]["conversation_id"], fx.conv_other.as_str());

        let (st, _, main_tasks) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks?conversation_id={}", fx.conv_main),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let main_tasks = main_tasks.as_array().unwrap();
        assert_eq!(main_tasks.len(), 1);
        assert_eq!(main_tasks[0]["id"], main_task_id.as_str());
        assert_eq!(main_tasks[0]["conversation_id"], fx.conv_main.as_str());

        let (st, _, other_tasks) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks?conversation_id={}", fx.conv_other),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let other_tasks = other_tasks.as_array().unwrap();
        assert_eq!(other_tasks.len(), 1);
        assert_eq!(other_tasks[0]["id"], other_task_id.as_str());

        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/ai/workflows/tasks?conversation_id=not-a-uuid",
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // True streaming assistant chat with DeepSeek reasoning_content stripping.
        let chat_body = serde_json::to_vec(&json!({
            "conversation_id": fx.conv_chat,
            "selected_config_id": fx.config_id,
            "message": "请流式回答这个问题",
            "locale": "zh-CN"
        }))
        .unwrap();
        let (st, chat_headers, chat_raw) = send_bytes(
            &state,
            Method::POST,
            "/api/ai/assistant/stream",
            Some(&fx.token),
            &[("content-type", "application/json")],
            Bytes::from(chat_body),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(chat_headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream"));
        let chat_text = String::from_utf8(chat_raw.to_vec()).unwrap();
        let chat_events = parse_sse_events(&chat_text);
        assert!(chat_events.iter().any(|(ev, _)| ev == "open"));
        assert!(chat_events.iter().any(|(ev, _)| ev == "done"));
        let delta_events: Vec<&Value> = chat_events
            .iter()
            .filter(|(ev, _)| ev == "delta")
            .map(|(_, val)| val)
            .collect();
        assert!(delta_events.len() >= 2, "stream must emit incremental deltas");
        let joined: String = delta_events
            .iter()
            .filter_map(|val| val["delta"].as_str())
            .collect();
        assert_eq!(joined, "Hello world");
        assert!(!chat_text.contains("internal chain of thought"));
        assert!(!chat_text.contains("secret plan"));
        let chat_done = chat_events
            .iter()
            .rev()
            .find(|(ev, _)| ev == "done")
            .map(|(_, val)| val.clone())
            .unwrap();
        assert_eq!(chat_done["conversation_id"], fx.conv_chat.as_str());
        let (st, _, chat_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{}/messages", fx.conv_chat),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let assistant_msg = chat_msgs
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "assistant")
            .unwrap();
        assert_eq!(assistant_msg["content"], "Hello world");
        assert!(mock_for_test
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|req| req.get("stream").and_then(Value::as_bool) == Some(true)));
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("Phase 1 fast-path/permission/stream E2E test panicked");
}
#[tokio::test]
async fn phase1_multiproto_llm_outline_execution_and_impact_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let mock_state = Arc::new(Mutex::new(MockLlmState {
        mode: MockLlmMode::MultiProto,
        requests: Vec::new(),
    }));
    let mock_base_url = spawn_mock_llm_server(Arc::clone(&mock_state)).await;

    let handle = tokio::spawn(async move {
        let fx = setup_phase1_fixture(&state, mock_base_url).await;
        enable_all_ai_permissions(&state, &fx.token).await;

        let plan_body = serde_json::to_vec(&json!({
            "message": "创建一个订单服务项目，包含 HTTP、GraphQL、SSE、WebSocket 和 gRPC 接口",
            "conversation_id": fx.conv_main,
            "selected_config_id": fx.config_id,
            "locale": "zh-CN",
            "orchestrate": true,
            "context": { "project_id": Value::Null, "items": [] },
            "page_state": { "kind": "projects" },
            "image_ids": []
        }))
        .unwrap();
        let (st, headers, plan_sse_raw) = send_bytes(
            &state,
            Method::POST,
            "/api/ai/workflows/plan/stream",
            Some(&fx.token),
            &[("content-type", "application/json")],
            Bytes::from(plan_body),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream"));
        let plan_sse = String::from_utf8(plan_sse_raw.to_vec()).unwrap();
        let plan_events = parse_sse_events(&plan_sse);
        assert!(plan_events.iter().any(|(ev, _)| ev == "progress"));
        let plan_done = plan_events
            .iter()
            .rev()
            .find(|(ev, _)| ev == "done")
            .map(|(_, val)| val.clone())
            .expect("plan stream done event");
        assert_eq!(plan_done["conversation_id"], fx.conv_main.as_str());
        let mut task = plan_done["task"].clone();
        let main_task_id = task["id"].as_str().unwrap().to_string();
        assert_eq!(task["status"], "awaiting_outline");
        let (st, _, persisted_msgs) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/assistant/conversations/{}/messages", fx.conv_main),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(persisted_msgs.as_array().unwrap().iter().any(|m| {
            m["role"] == "assistant" && m["meta"]["workflow_task_id"] == main_task_id.as_str()
        }));
        assert!(task["outline"]["summary"].as_str().unwrap().contains("步骤"));
        assert!(task["outline"]["can_auto_steps"]
            .as_array()
            .is_some_and(|items| !items.is_empty()));
        let planned_steps = task["plan"]["steps"].as_array().unwrap();
        assert_eq!(planned_steps.len(), 8);
        for step in planned_steps {
            assert_eq!(step["step_id"], step["step_key"]);
            assert_eq!(step["tool"], step["tool_name"]);
            assert!(!step["title"].as_str().unwrap().is_empty());
            assert!(!step["preview"].as_str().unwrap().is_empty());
            assert!(!step["rationale"].as_str().unwrap().is_empty());
            assert_ne!(step["title"], step["tool_name"]);
        }
        let protocols: Vec<String> = planned_steps
            .iter()
            .filter(|s| s["tool_name"] == "create_api")
            .filter_map(|s| s["input"]["protocol"].as_str().map(str::to_string))
            .collect();
        for expected in ["http", "graphql", "sse", "websocket", "grpc"] {
            assert!(
                protocols.iter().any(|p| p == expected),
                "missing protocol {expected}"
            );
        }
        assert!(planned_steps.iter().any(|s| {
            s["tool_name"] == "create_example"
                && s["input"]["sse_events"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
        }));
        assert!(planned_steps.iter().any(|s| {
            s["tool_name"] == "create_example" && s["input"]["ws_rules"].is_object()
        }));
        assert!(planned_steps.iter().any(|s| {
            s["tool_name"] == "create_api" && s["input"]["grpc_spec"].is_object()
        }));

        let feedback = "请保持协议顺序并强调先建项目";
        let revise_body = serde_json::to_vec(&json!({
            "revision": task["revision"],
            "feedback": feedback,
            "selected_config_id": fx.config_id,
            "locale": "zh-CN"
        }))
        .unwrap();
        let (st, _, revise_sse_raw) = send_bytes(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{main_task_id}/outline/revise/stream"),
            Some(&fx.token),
            &[("content-type", "application/json")],
            Bytes::from(revise_body),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let revise_sse = String::from_utf8(revise_sse_raw.to_vec()).unwrap();
        let revise_events = parse_sse_events(&revise_sse);
        task = revise_events
            .iter()
            .rev()
            .find(|(ev, _)| ev == "done")
            .map(|(_, val)| val.clone())
            .expect("revise done event");
        assert_eq!(task["status"], "awaiting_outline");
        assert!(task["outline"]["summary"].as_str().unwrap().contains("修订"));
        assert!(task["outline"]["user_feedback_history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(feedback)));

        let confirm_body = serde_json::to_vec(&json!({
            "revision": task["revision"],
            "selected_config_id": fx.config_id,
            "locale": "zh-CN"
        }))
        .unwrap();
        let (st, _, confirm_sse_raw) = send_bytes(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{main_task_id}/outline/confirm/stream"),
            Some(&fx.token),
            &[("content-type", "application/json")],
            Bytes::from(confirm_body),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let confirm_sse = String::from_utf8(confirm_sse_raw.to_vec()).unwrap();
        let confirm_events = parse_sse_events(&confirm_sse);
        task = confirm_events
            .iter()
            .rev()
            .find(|(ev, _)| ev == "done")
            .map(|(_, val)| val.clone())
            .expect("confirm done event");
        assert_eq!(task["status"], "awaiting_approval");
        assert_eq!(task["steps"].as_array().unwrap().len(), 8);
        for step in task["steps"].as_array().unwrap() {
            assert!(
                step["approval_digest"]
                    .as_str()
                    .is_some_and(|d| !d.is_empty()),
                "awaiting_approval step must expose non-null live digest"
            );
            assert!(step["form"]["fields"]
                .as_array()
                .is_some_and(|f| !f.is_empty()));
            assert!(step["form"].get("key_values").is_some());
            assert!(step.get("impact").is_some());
        }
        let create_api_step = task["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step_key"] == "step_2")
            .unwrap()
            .clone();
        assert!(create_api_step["form"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "protocol"));
        assert!(create_api_step["form"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "path"));

        // Cross-step $ref cannot be approved before prerequisite step completes.
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{main_task_id}/steps/step_2/approve"),
            Some(&fx.token),
            &[],
            Some(json!({})),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let step_keys: Vec<String> = task["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["step_key"].as_str().unwrap().to_string())
            .collect();
        for (idx, key) in step_keys.iter().enumerate() {
            let (st, _, current) = send_req(
                &state,
                Method::GET,
                &format!("/api/ai/workflows/tasks/{main_task_id}"),
                Some(&fx.token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            let step = current["steps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["step_key"] == key.as_str())
                .unwrap()
                .clone();
            let digest = step["approval_digest"].as_str().unwrap().to_string();
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{main_task_id}/steps/{key}/approve"),
                Some(&fx.token),
                &[],
                Some(json!({ "digest": digest, "revision": current["revision"] })),
            )
            .await;
            assert_eq!(st, StatusCode::OK, "approve {key}");
            let (st, _, after_run) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{main_task_id}/run"),
                Some(&fx.token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK, "run {key}");
            task = after_run;
            if idx == 0 {
                let step2_after = task["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["step_key"] == "step_2")
                    .unwrap()
                    .clone();
                assert!(step2_after["approval_digest"].is_string());
                assert!(step2_after["form"]["targets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t["display_value"]
                        .as_str()
                        .is_some_and(|name| name.contains("订单服务"))));
            }
        }
        assert_eq!(task["status"], "completed");
        assert_eq!(task["effects"].as_array().unwrap().len(), 8);

        let mut effects_by_key: Vec<(String, String)> = Vec::new();
        for key in step_keys.iter().rev() {
            let eff = task["effects"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["step_key"] == key.as_str() && e["state"] == "succeeded")
                .unwrap();
            effects_by_key.push((key.clone(), eff["id"].as_str().unwrap().to_string()));
        }
        for (key, effect_id) in &effects_by_key {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{main_task_id}/effects/{effect_id}/undo"),
                Some(&fx.token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK, "LIFO undo {key}");
        }
        let (st, _, undone_task) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks/{main_task_id}"),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(undone_task["effect_scopes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|scope| scope["epoch"] == 0));
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/projects/order-svc",
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Impact/form projection on update step against existing project.
        let (st, _, impact_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "更新基础项目",
                "project_id": fx.base_proj_id,
                "two_stage": false,
                "steps": [{
                    "step_key": "u1",
                    "tool_name": "update_project",
                    "input": { "name": "WF Base Updated" },
                    "depends_on": []
                }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let impact_step = &impact_res["task"]["steps"][0];
        assert_eq!(impact_step["impact"]["target_type"], "project");
        assert_eq!(
            impact_step["impact"]["target_ids"][0],
            fx.base_proj_id.as_str()
        );
        assert!(impact_step["form"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "name"));
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("Phase 1 multi-protocol execution E2E test panicked");
}
#[tokio::test]
async fn phase1_server_driven_replan_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let mock_state = Arc::new(Mutex::new(MockLlmState {
        mode: MockLlmMode::ReplanPlan,
        requests: Vec::new(),
    }));
    let mock_base_url = spawn_mock_llm_server(Arc::clone(&mock_state)).await;

    let handle = tokio::spawn(async move {
        let fx = setup_phase1_fixture(&state, mock_base_url).await;
        enable_all_ai_permissions(&state, &fx.token).await;

        let (st, _, replan_plan) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&fx.token),
            &[],
            Some(json!({
                "message": "重排演示任务",
                "project_id": fx.base_proj_id,
                "conversation_id": fx.conv_replan,
                "selected_config_id": fx.config_id
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let replan_task = replan_plan["task"].clone();
        let replan_task_id = replan_task["id"].as_str().unwrap().to_string();
        assert_eq!(replan_task["status"], "awaiting_approval");

        let r1_digest = replan_task["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step_key"] == "r1")
            .unwrap()["approval_digest"]
            .as_str()
            .unwrap()
            .to_string();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{replan_task_id}/steps/r1/approve"),
            Some(&fx.token),
            &[],
            Some(json!({ "digest": r1_digest, "revision": replan_task["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, after_r1) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{replan_task_id}/run"),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let r1_output_before = after_r1["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step_key"] == "r1")
            .unwrap()["output"]
            .clone();
        assert!(!r1_output_before.is_null());

        let (st, _, rejected) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{replan_task_id}/steps/r2/reject"),
            Some(&fx.token),
            &[],
            Some(json!({ "feedback": "请将第二个目录改为 /r2-revised" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rejected["status"], "replanning");
        assert!(rejected["proposed_plan"].is_null());

        let mut converged = Value::Null;
        for _ in 0..100 {
            let (st, _, latest) = send_req(
                &state,
                Method::GET,
                &format!("/api/ai/workflows/tasks/{replan_task_id}"),
                Some(&fx.token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            if latest["status"] == "awaiting_plan_confirmation" {
                converged = latest;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(converged["status"], "awaiting_plan_confirmation");
        assert!(converged["proposed_plan"].is_object());
        let proposed_steps = converged["proposed_plan"]["steps"].as_array().unwrap();
        let proposed_r2 = proposed_steps
            .iter()
            .find(|s| s["step_key"] == "r2")
            .unwrap();
        assert_eq!(proposed_r2["input"]["path"], "/r2-revised");
        let completed_r1 = converged["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step_key"] == "r1")
            .unwrap();
        assert_eq!(completed_r1["status"], "completed");
        assert_eq!(completed_r1["output"], r1_output_before);

        // reject_replan also accepts awaiting_plan_confirmation.
        let (st, _, rejected_replan) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{replan_task_id}/replan/reject"),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rejected_replan["status"], "awaiting_approval");
        assert!(rejected_replan["proposed_plan"].is_null());
        assert_eq!(
            rejected_replan["steps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["step_key"] == "r1")
                .unwrap()["status"],
            "completed"
        );

        let (st, _, rej2) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{replan_task_id}/steps/r2/reject"),
            Some(&fx.token),
            &[],
            Some(json!({ "feedback": "请将第二个目录改为 /r2-revised" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rej2["status"], "replanning");
        let mut reconverged = Value::Null;
        for _ in 0..100 {
            let (st, _, latest) = send_req(
                &state,
                Method::GET,
                &format!("/api/ai/workflows/tasks/{replan_task_id}"),
                Some(&fx.token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            if latest["status"] == "awaiting_plan_confirmation" {
                reconverged = latest;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(reconverged["status"], "awaiting_plan_confirmation");
        let (st, _, rrun) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{replan_task_id}/replan/run"),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rrun["status"], "awaiting_plan_confirmation");
        assert!(rrun["proposed_plan"].is_object());
        let (st, _, rconf) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{replan_task_id}/replan/confirm"),
            Some(&fx.token),
            &[],
            Some(json!({ "revision": rrun["revision"] })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(rconf["status"], "awaiting_approval");
        let rconf_steps = rconf["steps"].as_array().unwrap();
        let rconf_r1 = rconf_steps
            .iter()
            .find(|s| s["step_key"] == "r1")
            .unwrap();
        let rconf_r2 = rconf_steps
            .iter()
            .find(|s| s["step_key"] == "r2")
            .unwrap();
        assert_eq!(rconf_r1["status"], "completed");
        assert_eq!(rconf_r1["output"], r1_output_before);
        assert_eq!(rconf_r2["status"], "awaiting_approval");
        assert_eq!(rconf_r2["input"]["path"], "/r2-revised");
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("Phase 1 server-driven replan E2E test panicked");
}

fn checkpoint_resume_json() -> Value {
    json!({
        "goal": "完成人工检查点后的续编步骤",
        "summary": "已根据上传的 .proto 资源续编检查点后续接口",
        "steps": [
            mock_step(
                "after_checkpoint",
                "create_api",
                json!({
                    "name": "检查点后续接口",
                    "protocol": "http",
                    "method": "GET",
                    "path": "/after-checkpoint"
                }),
                vec![],
                "创建检查点后续接口",
                "将创建 HTTP 接口：GET /after-checkpoint",
                "人工检查点完成后继续执行剩余接口编排"
            )
        ]
    })
}

async fn setup_superadmin_token(state: &AppState) -> String {
    let (st, _, setup_res) = send_req(
        state,
        Method::POST,
        "/api/auth/setup",
        None,
        &[],
        Some(json!({ "username": "superadmin", "password": "SuperAdmin!2026" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    setup_res["access_token"].as_str().unwrap().to_string()
}

async fn create_project_for_token(
    state: &AppState,
    token: &str,
    code: &str,
    name: &str,
) -> String {
    let (st, _, proj_res) = send_req(
        state,
        Method::POST,
        "/api/projects",
        Some(token),
        &[],
        Some(json!({ "code": code, "name": name })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    proj_res["project"]["id"].as_str().unwrap().to_string()
}

async fn create_explicit_task(
    state: &AppState,
    token: &str,
    message: &str,
    project_id: Option<&str>,
    steps: Value,
) -> Value {
    let mut body = json!({
        "message": message,
        "two_stage": false,
        "steps": steps
    });
    if let Some(pid) = project_id {
        body["project_id"] = json!(pid);
    }
    let (st, _, res) = send_req(
        state,
        Method::POST,
        "/api/ai/workflows/plan",
        Some(token),
        &[],
        Some(body),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create explicit task: {res}");
    res["task"].clone()
}

fn find_step(task: &Value, step_key: &str) -> Value {
    task["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step_key"] == step_key)
        .cloned()
        .unwrap_or_else(|| panic!("missing step {step_key} in task {task}"))
}

fn effect_id_for_step(task: &Value, step_key: &str) -> String {
    task["effects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|effect| effect["step_key"] == step_key && effect["state"] == "succeeded")
        .and_then(|effect| effect["id"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("missing succeeded effect for {step_key}"))
}

async fn approve_step_only(
    state: &AppState,
    token: &str,
    task_id: &str,
    step_key: &str,
) -> Value {
    let (st, _, current) = send_req(
        state,
        Method::GET,
        &format!("/api/ai/workflows/tasks/{task_id}"),
        Some(token),
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let step = find_step(&current, step_key);
    let digest = step["approval_digest"].as_str().unwrap_or("").to_string();
    let (st, _, approved) = send_req(
        state,
        Method::POST,
        &format!("/api/ai/workflows/tasks/{task_id}/steps/{step_key}/approve"),
        Some(token),
        &[],
        Some(json!({
            "digest": digest,
            "revision": current["revision"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "approve {step_key}: {approved}");
    approved
}

async fn approve_and_run_step(
    state: &AppState,
    token: &str,
    task_id: &str,
    step_key: &str,
) -> Value {
    let _ = approve_step_only(state, token, task_id, step_key).await;
    let (st, _, run_res) = send_req(
        state,
        Method::POST,
        &format!("/api/ai/workflows/tasks/{task_id}/run"),
        Some(token),
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "run {step_key}: {run_res}");
    run_res
}

async fn upload_proto_asset(
    state: &AppState,
    token: &str,
    project_ref: &str,
    filename: &str,
    asset_key: &str,
) {
    let proto_source = r#"syntax = "proto3";
package order;
service OrderService {
  rpc GetOrder (GetOrderRequest) returns (GetOrderResponse);
}
message GetOrderRequest { string order_id = 1; }
message GetOrderResponse { string order_id = 1; }
"#;
    let uri = format!(
        "/api/projects/{project_ref}/assets/upload?filename={filename}&kind=proto&asset_key={asset_key}&name={asset_key}&mime_type=text%2Fplain"
    );
    let (st, _headers, raw) = send_bytes(
        state,
        Method::POST,
        &uri,
        Some(token),
        &[("content-type", "text/plain")],
        Bytes::from_static(proto_source.as_bytes()),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "upload proto asset failed: {}",
        String::from_utf8_lossy(&raw)
    );
}

async fn create_api_for_test(
    state: &AppState,
    token: &str,
    project_ref: &str,
    payload: Value,
) -> String {
    let (st, _, res) = send_req(
        state,
        Method::POST,
        &format!("/api/projects/{project_ref}/apis"),
        Some(token),
        &[],
        Some(payload),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create api failed: {res}");
    res["api"]["id"].as_str().unwrap().to_string()
}

async fn create_example_for_test(
    state: &AppState,
    token: &str,
    project_ref: &str,
    api_id: &str,
    payload: Value,
) {
    let (st, _, res) = send_req(
        state,
        Method::POST,
        &format!("/api/projects/{project_ref}/apis/{api_id}/examples"),
        Some(token),
        &[],
        Some(payload),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create example failed: {res}");
}

#[tokio::test]
async fn phase2_tools_variables_assets_and_lifo_undo_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);

    let handle = tokio::spawn(async move {
        let token = setup_superadmin_token(&state).await;
        enable_all_ai_permissions(&state, &token).await;
        let vars_pid = create_project_for_token(&state, &token, "p2-vars", "P2 Vars").await;
        let assets_pid = create_project_for_token(&state, &token, "p2-assets", "P2 Assets").await;
        let bank_pid = create_project_for_token(&state, &token, "p2-bank", "P2 Bank").await;

        let (st, _, secret_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/p2-vars/bank-variables",
            Some(&token),
            &[],
            Some(json!({
                "key": "ai_secret",
                "name": "ai_secret",
                "scope": "global",
                "value": "secret-orig",
                "is_secret": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create secret variable: {secret_res}");

        let var_task = create_explicit_task(
            &state,
            &token,
            "创建工作流变量并删除",
            Some(&vars_pid),
            json!([
                {
                    "step_key": "upsert_var",
                    "tool_name": "upsert_project_variable",
                    "input": {
                        "project_id": &vars_pid,
                        "scope": "global",
                        "name": "ai_plain",
                        "value": "hello",
                        "description": "from ai"
                    },
                    "depends_on": []
                },
                {
                    "step_key": "delete_var",
                    "tool_name": "delete_project_variable",
                    "input": {
                        "project_id": &vars_pid,
                        "variable_id": "$ref:upsert_var.output.variable_id"
                    },
                    "depends_on": ["upsert_var"]
                }
            ]),
        )
        .await;
        assert_eq!(var_task["status"], "awaiting_approval");
        let var_task_id = var_task["id"].as_str().unwrap().to_string();
        let after_upsert =
            approve_and_run_step(&state, &token, &var_task_id, "upsert_var").await;
        let upsert_step = find_step(&after_upsert, "upsert_var");
        assert_eq!(upsert_step["status"], "completed");
        let var_id = upsert_step["output"]["variable_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(upsert_step["output"]["name"], "ai_plain");
        assert_eq!(upsert_step["output"]["value"], "hello");

        let (st, _, vars_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-vars/bank-variables",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(vars_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == var_id.as_str() && item["value"] == "hello"));

        let (st, _, audit_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-vars/audit-logs?page_size=100",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let upsert_step_id = upsert_step["id"].as_str().unwrap().to_string();
        assert!(audit_list["items"].as_array().unwrap().iter().any(|item| {
            item["action"] == "ai_workflow.tool_execute"
                && item["ai_step_id"] == upsert_step_id.as_str()
                && item["ai_actor"] == "superadmin"
        }));
        let after_delete =
            approve_and_run_step(&state, &token, &var_task_id, "delete_var").await;
        assert_eq!(after_delete["status"], "completed");
        assert_eq!(find_step(&after_delete, "delete_var")["status"], "completed");
        let (st, _, vars_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-vars/bank-variables",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(!vars_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == var_id.as_str()));

        let upsert_effect = effect_id_for_step(&after_delete, "upsert_var");
        let delete_effect = effect_id_for_step(&after_delete, "delete_var");
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{var_task_id}/effects/{upsert_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{var_task_id}/effects/{delete_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, vars_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-vars/bank-variables",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(vars_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == var_id.as_str() && item["value"] == "hello"));

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{var_task_id}/effects/{upsert_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, vars_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-vars/bank-variables",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(!vars_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == var_id.as_str()));

        let secret_task = create_explicit_task(
            &state,
            &token,
            "覆盖 Secret 变量",
            Some(&vars_pid),
            json!([{
                "step_key": "overwrite_secret",
                "tool_name": "upsert_project_variable",
                "input": {
                    "project_id": &vars_pid,
                    "scope": "global",
                    "name": "ai_secret",
                    "value": "hacked"
                },
                "depends_on": []
            }]),
        )
        .await;
        let secret_task_id = secret_task["id"].as_str().unwrap().to_string();
        let _ = approve_step_only(&state, &token, &secret_task_id, "overwrite_secret").await;
        let (st, _, secret_err) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{secret_task_id}/run"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT, "secret overwrite must conflict: {secret_err}");
        let vars_uuid = Uuid::parse_str(&vars_pid).unwrap();
        let (is_secret, plain_value, has_cipher): (bool, Option<String>, bool) = sqlx::query_as(
            "SELECT is_secret, value, secrets_ciphertext IS NOT NULL
             FROM simmock_bank_variables WHERE project_id = $1 AND name = $2",
        )
        .bind(vars_uuid)
        .bind("ai_secret")
        .fetch_one(&state.pool)
        .await
        .unwrap();
        assert!(is_secret);
        assert!(plain_value.is_none());
        assert!(has_cipher);
        let asset_task = create_explicit_task(
            &state,
            &token,
            "登记外部资源链接",
            Some(&assets_pid),
            json!([{
                "step_key": "register_asset",
                "tool_name": "register_asset_url",
                "input": {
                    "project_id": &assets_pid,
                    "asset_key": "ext-doc",
                    "name": "External Doc",
                    "url": "https://example.com/doc.txt",
                    "filename": "doc.txt",
                    "delivery": "attachment"
                },
                "depends_on": []
            }]),
        )
        .await;
        let asset_task_id = asset_task["id"].as_str().unwrap().to_string();
        let asset_run = approve_and_run_step(&state, &token, &asset_task_id, "register_asset").await;
        let asset_output = find_step(&asset_run, "register_asset")["output"].clone();
        let asset_id = asset_output["asset_id"].as_str().unwrap().to_string();
        assert_eq!(asset_output["kind"], "url");
        assert_eq!(asset_output["url"], "https://example.com/doc.txt");

        let (st, _, assets_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-assets/assets",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(assets_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == asset_id.as_str()));
        let asset_effect = effect_id_for_step(&asset_run, "register_asset");
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{asset_task_id}/effects/{asset_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, assets_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-assets/assets",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(!assets_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == asset_id.as_str()));

        let bad_asset_task = create_explicit_task(
            &state,
            &token,
            "登记非法协议资源",
            Some(&assets_pid),
            json!([{
                "step_key": "register_bad_asset",
                "tool_name": "register_asset_url",
                "input": {
                    "project_id": &assets_pid,
                    "asset_key": "bad-doc",
                    "name": "Bad Doc",
                    "url": "ftp://example.com/doc.txt",
                    "filename": "doc.txt"
                },
                "depends_on": []
            }]),
        )
        .await;
        let bad_asset_task_id = bad_asset_task["id"].as_str().unwrap().to_string();
        let _ = approve_step_only(&state, &token, &bad_asset_task_id, "register_bad_asset").await;
        let (st, _, bad_err) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{bad_asset_task_id}/run"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "ftp url must be rejected: {bad_err}");
        let (st, _, assets_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-assets/assets",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(assets_list["items"].as_array().unwrap().is_empty());
        let (st, _, ds_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/p2-bank/datasources",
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

        let create_op_task = create_explicit_task(
            &state,
            &token,
            "创建数据银行操作",
            Some(&bank_pid),
            json!([{
                "step_key": "create_op",
                "tool_name": "create_bank_operation",
                "input": {
                    "project_id": &bank_pid,
                    "name": "AI 订单查询",
                    "datasource_id": &ds_id,
                    "sql_text": "SELECT 1 AS one",
                    "timeout_ms": 3000,
                    "max_rows": 10,
                    "description": "ai op"
                },
                "depends_on": []
            }]),
        )
        .await;
        let create_op_task_id = create_op_task["id"].as_str().unwrap().to_string();
        let create_op_run =
            approve_and_run_step(&state, &token, &create_op_task_id, "create_op").await;
        let create_op_output = find_step(&create_op_run, "create_op")["output"].clone();
        let op_id = create_op_output["operation_id"].as_str().unwrap().to_string();
        assert_eq!(create_op_output["name"], "AI 订单查询");
        assert_eq!(create_op_output["datasource_id"], ds_id.as_str());
        let create_effect = effect_id_for_step(&create_op_run, "create_op");

        let update_op_task = create_explicit_task(
            &state,
            &token,
            "更新数据银行操作",
            Some(&bank_pid),
            json!([{
                "step_key": "update_op",
                "tool_name": "update_bank_operation",
                "input": {
                    "project_id": &bank_pid,
                    "operation_id": &op_id,
                    "name": "AI 订单查询更新",
                    "sql_text": "SELECT 2 AS two",
                    "timeout_ms": 4000,
                    "max_rows": 20,
                    "description": "updated"
                },
                "depends_on": []
            }]),
        )
        .await;
        let update_op_task_id = update_op_task["id"].as_str().unwrap().to_string();
        let update_op_run =
            approve_and_run_step(&state, &token, &update_op_task_id, "update_op").await;
        let update_effect = effect_id_for_step(&update_op_run, "update_op");
        let (st, _, ops_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-bank/bank-operations",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let updated_op = ops_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == op_id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(updated_op["name"], "AI 订单查询更新");
        assert_eq!(updated_op["sql_text"], "SELECT 2 AS two");
        assert_eq!(updated_op["timeout_ms"], 4000);
        assert_eq!(updated_op["max_rows"], 20);

        let delete_op_task = create_explicit_task(
            &state,
            &token,
            "删除数据银行操作",
            Some(&bank_pid),
            json!([{
                "step_key": "delete_op",
                "tool_name": "delete_bank_operation",
                "input": {
                    "project_id": &bank_pid,
                    "operation_id": &op_id
                },
                "depends_on": []
            }]),
        )
        .await;
        let delete_op_task_id = delete_op_task["id"].as_str().unwrap().to_string();
        let delete_op_run =
            approve_and_run_step(&state, &token, &delete_op_task_id, "delete_op").await;
        let delete_effect = effect_id_for_step(&delete_op_run, "delete_op");
        let (st, _, ops_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-bank/bank-operations",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(ops_list["items"].as_array().unwrap().is_empty());
        let prefill_task = create_explicit_task(
            &state,
            &token,
            "预填数据银行操作",
            Some(&bank_pid),
            json!([{
                "step_key": "prefill_op",
                "tool_name": "create_bank_operation",
                "input": {
                    "project_id": &bank_pid,
                    "prefill_mode": true,
                    "name": "AI 预填查询",
                    "datasource_id": &ds_id,
                    "sql_text": "SELECT 3 AS three",
                    "timeout_ms": 2500,
                    "max_rows": 50,
                    "description": "prefill demo",
                    "page_token_hint": "tok-123"
                },
                "depends_on": []
            }]),
        )
        .await;
        let prefill_task_id = prefill_task["id"].as_str().unwrap().to_string();
        let prefill_run =
            approve_and_run_step(&state, &token, &prefill_task_id, "prefill_op").await;
        let prefill_output = find_step(&prefill_run, "prefill_op")["output"].clone();
        let prefill = prefill_output["prefill"].clone();
        assert_eq!(prefill["kind"], "bank_op");
        assert_eq!(prefill["identity"]["project_id"], bank_pid.as_str());
        assert!(prefill["identity"].get("operation_id").is_none());
        assert_eq!(prefill["display"]["datasource_name"], "Demo DB");
        assert_eq!(prefill["fields"]["name"], "AI 预填查询");
        assert_eq!(prefill["fields"]["datasource_id"], ds_id.as_str());
        assert_eq!(prefill["fields"]["sql_text"], "SELECT 3 AS three");
        assert_eq!(prefill["fields"]["timeout_ms"], 2500);
        assert_eq!(prefill["fields"]["max_rows"], 50);
        assert_eq!(prefill["fields"]["description"], "prefill demo");
        assert!(prefill["fields"]["capture_rules"].is_array());
        assert_eq!(prefill["page_token_hint"], "tok-123");
        let prefill_effect = effect_id_for_step(&prefill_run, "prefill_op");
        let (st, _, ops_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-bank/bank-operations",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(ops_list["items"].as_array().unwrap().is_empty());

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{create_op_task_id}/effects/{create_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{prefill_task_id}/effects/{prefill_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{delete_op_task_id}/effects/{delete_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, ops_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-bank/bank-operations",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let restored_after_delete = ops_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == op_id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(restored_after_delete["name"], "AI 订单查询更新");
        assert_eq!(restored_after_delete["sql_text"], "SELECT 2 AS two");

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{update_op_task_id}/effects/{update_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, ops_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-bank/bank-operations",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let restored_after_update = ops_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == op_id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(restored_after_update["name"], "AI 订单查询");
        assert_eq!(restored_after_update["sql_text"], "SELECT 1 AS one");

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{create_op_task_id}/effects/{create_effect}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, ops_list) = send_req(
            &state,
            Method::GET,
            "/api/projects/p2-bank/bank-operations",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(ops_list["items"].as_array().unwrap().is_empty());
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("Phase 2 variables/assets/bank ops LIFO undo E2E test panicked");
}

#[tokio::test]
async fn phase2_manual_checkpoint_continue_and_skip_cascade_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let mock_state = Arc::new(Mutex::new(MockLlmState {
        mode: MockLlmMode::MultiProto,
        requests: Vec::new(),
    }));
    let mock_base_url = spawn_mock_llm_server(mock_state).await;

    let handle = tokio::spawn(async move {
        let fx = setup_phase1_fixture(&state, mock_base_url).await;
        enable_all_ai_permissions(&state, &fx.token).await;

        let task = create_explicit_task(
            &state,
            &fx.token,
            "创建 gRPC 接口并在人工检查点上传 proto 后续编",
            Some(&fx.base_proj_id),
            json!([
                {
                    "step_key": "grpc_api",
                    "tool_name": "create_api",
                    "input": {
                        "project_id": &fx.base_proj_id,
                        "name": "订单 gRPC 查询",
                        "protocol": "grpc",
                        "method": "POST",
                        "path": "order.OrderService/GetOrder",
                        "grpc_spec": {
                            "proto_asset_key": "order.proto",
                            "service": "order.OrderService",
                            "method_name": "GetOrder",
                            "call_type": "unary"
                        }
                    },
                    "depends_on": []
                },
                {
                    "step_key": "proto_cp",
                    "tool_name": "workflow.manual_checkpoint",
                    "input": {
                        "project_id": &fx.base_proj_id,
                        "title": "上传 order.proto",
                        "instruction": "请在资源库上传 order.proto 契约文件",
                        "action_kind": "upload_asset",
                        "resume_goal": "上传 proto 后创建检查点后续接口",
                        "skippable": true
                    },
                    "depends_on": ["grpc_api"]
                }
            ]),
        )
        .await;
        let task_id = task["id"].as_str().unwrap().to_string();
        let after_api = approve_and_run_step(&state, &fx.token, &task_id, "grpc_api").await;
        assert_eq!(after_api["status"], "awaiting_checkpoint");
        let cp = find_step(&after_api, "proto_cp");
        assert_eq!(cp["status"], "waiting_manual");
        assert_eq!(cp["output"]["action_kind"], "upload_asset");
        assert_eq!(cp["output"]["title"], "上传 order.proto");
        let allowed = after_api["allowed_actions"].as_array().unwrap();
        assert!(allowed.iter().any(|item| item == "checkpoint_continue"));
        assert!(allowed.iter().any(|item| item == "checkpoint_skip"));

        upload_proto_asset(&state, &fx.token, "wf-base", "order.proto", "order.proto").await;
        let (st, _, continued) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/checkpoints/proto_cp/continue"),
            Some(&fx.token),
            &[],
            Some(json!({
                "revision": after_api["revision"],
                "note": "已上传 order.proto",
                "selected_config_id": fx.config_id,
                "locale": "zh-CN"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "checkpoint continue failed: {continued}");
        assert_eq!(continued["status"], "awaiting_approval");
        let checkpoint_done = find_step(&continued, "proto_cp");
        assert_eq!(checkpoint_done["status"], "completed");
        let proto_assets = checkpoint_done["output"]["proto_assets"]
            .as_array()
            .unwrap();
        assert!(proto_assets.iter().any(|asset| {
            asset["filename"] == "order.proto" || asset["name"] == "order.proto"
        }));
        assert!(checkpoint_done["output"]["discovered_resources"]["assets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|asset| asset["filename"] == "order.proto"));
        let follow_step = find_step(&continued, "after_checkpoint");
        assert_eq!(follow_step["status"], "awaiting_approval");
        assert_eq!(follow_step["tool_name"], "create_api");
        assert_eq!(follow_step["input"]["path"], "/after-checkpoint");

        let completed =
            approve_and_run_step(&state, &fx.token, &task_id, "after_checkpoint").await;
        assert_eq!(completed["status"], "completed");
        assert_eq!(find_step(&completed, "after_checkpoint")["status"], "completed");
        let skip_task = create_explicit_task(
            &state,
            &fx.token,
            "人工检查点跳过级联测试",
            Some(&fx.base_proj_id),
            json!([
                {
                    "step_key": "skip_cp",
                    "tool_name": "workflow.manual_checkpoint",
                    "input": {
                        "project_id": &fx.base_proj_id,
                        "title": "人工上传契约",
                        "instruction": "本次将跳过该检查点",
                        "action_kind": "upload_asset",
                        "skippable": true
                    },
                    "depends_on": []
                },
                {
                    "step_key": "dependent_api",
                    "tool_name": "create_api",
                    "input": {
                        "project_id": &fx.base_proj_id,
                        "name": "依赖检查点接口",
                        "protocol": "http",
                        "method": "GET",
                        "path": "/dependent"
                    },
                    "depends_on": ["skip_cp"]
                }
            ]),
        )
        .await;
        assert_eq!(skip_task["status"], "awaiting_approval");
        let skip_task_id = skip_task["id"].as_str().unwrap().to_string();
        let (st, _, awaiting_cp) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{skip_task_id}/run"),
            Some(&fx.token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "activate checkpoint failed: {awaiting_cp}");
        assert_eq!(awaiting_cp["status"], "awaiting_checkpoint");
        assert_eq!(find_step(&awaiting_cp, "skip_cp")["status"], "waiting_manual");

        let (st, _, skipped) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{skip_task_id}/checkpoints/skip_cp/skip"),
            Some(&fx.token),
            &[],
            Some(json!({
                "revision": awaiting_cp["revision"],
                "selected_config_id": fx.config_id,
                "locale": "zh-CN"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "skip checkpoint failed: {skipped}");
        assert_eq!(skipped["status"], "completed");
        assert_eq!(find_step(&skipped, "skip_cp")["status"], "skipped");
        assert_eq!(find_step(&skipped, "dependent_api")["status"], "skipped");
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("Phase 2 manual checkpoint continue/skip E2E test panicked");
}

#[tokio::test]
async fn phase2_multiproto_try_send_and_dual_attribution_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);

    let handle = tokio::spawn(async move {
        let token = setup_superadmin_token(&state).await;
        let proj_id = create_project_for_token(&state, &token, "try-proj", "Try Project").await;

        let http_id = create_api_for_test(
            &state,
            &token,
            "try-proj",
            json!({ "protocol": "http", "method": "GET", "path": "/try-http", "name": "Try HTTP" }),
        )
        .await;
        create_example_for_test(
            &state,
            &token,
            "try-proj",
            &http_id,
            json!({
                "name": "HTTP 默认",
                "status_code": 200,
                "response_body": "{\"ok\":true}",
                "response_format": "json",
                "is_default": true
            }),
        )
        .await;

        let gql_id = create_api_for_test(
            &state,
            &token,
            "try-proj",
            json!({ "protocol": "graphql", "method": "POST", "path": "/try-graphql", "name": "Try GraphQL" }),
        )
        .await;
        create_example_for_test(
            &state,
            &token,
            "try-proj",
            &gql_id,
            json!({
                "name": "GraphQL 默认",
                "status_code": 200,
                "response_body": "{\"data\":{\"ping\":\"pong\"},\"errors\":[]}",
                "response_format": "json",
                "is_default": true
            }),
        )
        .await;

        let sse_id = create_api_for_test(
            &state,
            &token,
            "try-proj",
            json!({ "protocol": "sse", "method": "GET", "path": "/try-sse", "name": "Try SSE" }),
        )
        .await;
        create_example_for_test(
            &state,
            &token,
            "try-proj",
            &sse_id,
            json!({
                "name": "SSE 默认",
                "status_code": 200,
                "response_format": "sse",
                "sse_events": [
                    { "event": "message", "id": "1", "delay_ms": 0, "data": "{\"n\":1}" },
                    { "event": "message", "id": "2", "delay_ms": 0, "data": "{\"n\":2}" }
                ],
                "is_default": true
            }),
        )
        .await;

        let ws_id = create_api_for_test(
            &state,
            &token,
            "try-proj",
            json!({ "protocol": "websocket", "method": "GET", "path": "/try-ws", "name": "Try WS" }),
        )
        .await;
        create_example_for_test(
            &state,
            &token,
            "try-proj",
            &ws_id,
            json!({
                "name": "WS 默认",
                "status_code": 101,
                "response_format": "json",
                "ws_rules": {
                    "on_connect": [
                        { "frame_type": "text", "payload": "{\"type\":\"welcome\"}" }
                    ],
                    "on_message": [{
                        "match_operator": "contains",
                        "match_value": "ping",
                        "reply_delay_ms": 0,
                        "replies": [
                            { "frame_type": "text", "payload": "{\"type\":\"pong\"}" }
                        ]
                    }],
                    "interval_push": {
                        "enabled": false,
                        "interval_ms": 1000,
                        "frame_type": "text",
                        "payload": "tick"
                    }
                },
                "is_default": true
            }),
        )
        .await;

        let grpc_id = create_api_for_test(
            &state,
            &token,
            "try-proj",
            json!({
                "protocol": "grpc",
                "method": "POST",
                "path": "order.OrderService/GetOrder",
                "name": "Try gRPC",
                "grpc_spec": {
                    "proto_asset_key": "order.proto",
                    "service": "order.OrderService",
                    "method_name": "GetOrder",
                    "call_type": "unary"
                }
            }),
        )
        .await;
        create_example_for_test(
            &state,
            &token,
            "try-proj",
            &grpc_id,
            json!({
                "name": "GRPC 默认",
                "status_code": 200,
                "response_format": "json",
                "response_headers": { "grpc-status": "0" },
                "response_body": "{\"orderId\":\"1\"}",
                "is_default": true
            }),
        )
        .await;
        upload_proto_asset(&state, &token, "try-proj", "order.proto", "order.proto").await;
        let task = create_explicit_task(
            &state,
            &token,
            "多协议试一试请求",
            Some(&proj_id),
            json!([
                {
                    "step_key": "try_http",
                    "tool_name": "try_send",
                    "input": {
                        "project_id": &proj_id,
                        "api_id": &http_id,
                        "headers": { "x-try": "http" },
                        "query": { "q": "abc" }
                    },
                    "depends_on": []
                },
                {
                    "step_key": "try_graphql",
                    "tool_name": "try_send",
                    "input": {
                        "project_id": &proj_id,
                        "api_id": &gql_id,
                        "body": { "query": "{ ping }" }
                    },
                    "depends_on": []
                },
                {
                    "step_key": "try_sse",
                    "tool_name": "try_send",
                    "input": {
                        "project_id": &proj_id,
                        "api_id": &sse_id,
                        "headers": { "accept": "text/event-stream" }
                    },
                    "depends_on": []
                },
                {
                    "step_key": "try_ws",
                    "tool_name": "try_send",
                    "input": {
                        "project_id": &proj_id,
                        "api_id": &ws_id,
                        "ws_messages": ["ping"]
                    },
                    "depends_on": []
                },
                {
                    "step_key": "try_grpc",
                    "tool_name": "try_send",
                    "input": {
                        "project_id": &proj_id,
                        "api_id": &grpc_id,
                        "headers": {
                            "authorization": "Bearer super-secret-token",
                            "x-trace": "trace-1"
                        },
                        "body": { "orderId": "1" }
                    },
                    "depends_on": []
                }
            ]),
        )
        .await;
        assert_eq!(task["status"], "awaiting_approval");
        let task_id = task["id"].as_str().unwrap().to_string();

        // Grant endpoint for `try_send` must be idempotent 200 OK (no DB CHECK constraint failure).
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/try_http/grant"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let after_http = approve_and_run_step(&state, &token, &task_id, "try_http").await;
        let http_output = find_step(&after_http, "try_http")["output"].clone();
        assert_eq!(http_output["protocol"], "http");
        assert_eq!(http_output["status_code"], 200);
        assert_eq!(http_output["api_id"], http_id.as_str());
        assert!(http_output["body"].as_str().unwrap().contains("ok"));
        assert!(http_output["headers"]["content-type"]
            .as_str()
            .unwrap()
            .contains("application/json"));
        assert!(http_output["latency_ms"].is_number());

        let after_gql = approve_and_run_step(&state, &token, &task_id, "try_graphql").await;
        let gql_output = find_step(&after_gql, "try_graphql")["output"].clone();
        assert_eq!(gql_output["protocol"], "graphql");
        assert_eq!(gql_output["status_code"], 200);
        assert_eq!(gql_output["api_id"], gql_id.as_str());
        assert!(gql_output["body"].as_str().unwrap().contains("pong"));

        let after_sse = approve_and_run_step(&state, &token, &task_id, "try_sse").await;
        let sse_output = find_step(&after_sse, "try_sse")["output"].clone();
        assert_eq!(sse_output["protocol"], "sse");
        assert_eq!(sse_output["status_code"], 200);
        assert_eq!(sse_output["frame_count"], 2);
        assert_eq!(sse_output["truncated"], false);
        let sse_frames = sse_output["frames"].as_array().unwrap();
        assert_eq!(sse_frames.len(), 2);
        assert_eq!(sse_frames[0]["event"], "message");
        assert_eq!(sse_frames[0]["id"], "1");
        assert!(sse_frames[0]["data"].as_str().unwrap().contains("1"));
        assert!(sse_frames[1]["data"].as_str().unwrap().contains("2"));

        let after_ws = approve_and_run_step(&state, &token, &task_id, "try_ws").await;
        let ws_output = find_step(&after_ws, "try_ws")["output"].clone();
        assert_eq!(ws_output["protocol"], "websocket");
        assert_eq!(ws_output["matched_example"], "WS 默认");
        assert_eq!(ws_output["truncated"], false);
        assert!(ws_output["frame_count"].as_u64().unwrap() >= 2);
        let ws_frames = ws_output["frames"].as_array().unwrap();
        assert!(ws_frames
            .iter()
            .any(|frame| frame["origin"] == "on_connect"
                && frame["payload"].as_str().unwrap().contains("welcome")));
        assert!(ws_frames
            .iter()
            .any(|frame| frame["origin"] == "on_message"
                && frame["payload"].as_str().unwrap().contains("pong")));

        let completed = approve_and_run_step(&state, &token, &task_id, "try_grpc").await;
        assert_eq!(completed["status"], "completed");
        let grpc_output = find_step(&completed, "try_grpc")["output"].clone();
        assert_eq!(grpc_output["protocol"], "grpc");
        assert_eq!(grpc_output["proto_ready"], true);
        assert_eq!(grpc_output["matched_example"], "GRPC 默认");
        assert_eq!(grpc_output["status_code"], 200);
        assert!(grpc_output["response_preview"]
            .as_str()
            .unwrap()
            .contains("orderId"));
        let command = grpc_output["grpcurl_command"].as_str().unwrap();
        assert!(command.starts_with("grpcurl -plaintext"));
        assert!(command.contains("x-simmock-project: try-proj"));
        assert!(command.contains("order.OrderService/GetOrder"));
        assert!(command.contains("-proto"));
        assert!(command.contains("trace-1"));
        assert!(!command.contains("super-secret-token"));
        let expected_steps = [
            ("try_http", "http"),
            ("try_graphql", "graphql"),
            ("try_sse", "sse"),
            ("try_ws", "websocket"),
            ("try_grpc", "grpc"),
        ];
        let (st, _, logs) = send_req(
            &state,
            Method::GET,
            "/api/projects/try-proj/logs?page_size=50",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "list logs failed: {logs}");
        let log_items = logs["items"].as_array().unwrap();
        assert!(log_items.len() >= 5, "expected at least 5 request logs: {logs}");
        for item in log_items {
            assert!(item["ai_step_id"].as_str().is_some(), "missing ai_step_id: {item}");
            assert_eq!(item["ai_actor"], "superadmin");
            assert!(Uuid::parse_str(item["ai_step_id"].as_str().unwrap()).is_ok());
        }
        for (step_key, protocol) in expected_steps {
            let step_id = find_step(&completed, step_key)["id"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(
                log_items.iter().any(|item| {
                    item["ai_step_id"] == step_id.as_str() && item["protocol"] == protocol
                }),
                "missing attributed {protocol} log for {step_key}"
            );
        }

        let (st, _, project_audits) = send_req(
            &state,
            Method::GET,
            "/api/projects/try-proj/audit-logs?page_size=100",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "project audit list failed: {project_audits}");
        let ai_audits: Vec<Value> = project_audits["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["ai_step_id"].as_str().is_some())
            .cloned()
            .collect();
        assert!(ai_audits.len() >= 5, "expected >=5 AI audit items: {project_audits}");
        for item in &ai_audits {
            assert_eq!(item["ai_actor"], "superadmin");
            assert_eq!(item["detail"]["ai_step_id"], item["ai_step_id"]);
            assert_eq!(item["detail"]["ai_actor"], item["ai_actor"]);
        }
        for (step_key, _) in expected_steps {
            let step_id = find_step(&completed, step_key)["id"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(ai_audits
                .iter()
                .any(|item| item["ai_step_id"] == step_id.as_str()));
        }

        let (st, _, detailed_audits) = send_req(
            &state,
            Method::GET,
            "/api/projects/try-proj/audit-logs?page_size=100&include_snapshots=true",
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "audit snapshot list failed: {detailed_audits}");
        assert!(detailed_audits["items"].as_array().unwrap().iter().any(|item| {
            item["ai_step_id"].as_str().is_some() && item["ai_actor"] == "superadmin"
        }));

        let (st, _, global_audits) = send_req(
            &state,
            Method::GET,
            &format!("/api/audit-logs?project_id={proj_id}&page_size=100"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "global audit list failed: {global_audits}");
        assert!(global_audits["items"].as_array().unwrap().iter().any(|item| {
            item["ai_step_id"].as_str().is_some() && item["ai_actor"] == "superadmin"
        }));

        let sample_audit = ai_audits.first().unwrap();
        let audit_id = sample_audit["id"].as_str().unwrap();
        let sample_step_id = sample_audit["ai_step_id"].as_str().unwrap();
        let (st, _, audit_detail) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/try-proj/audit-logs/{audit_id}"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "audit detail failed: {audit_detail}");
        assert_eq!(audit_detail["item"]["ai_step_id"], sample_step_id);
        assert_eq!(audit_detail["item"]["ai_actor"], "superadmin");
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("Phase 2 multi-protocol try_send attribution E2E test panicked");
}

#[tokio::test]
async fn grant_step_resolves_cross_step_project_ref_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        let token = setup_superadmin_token(&state).await;
        enable_all_ai_permissions(&state, &token).await;

        let (st, _, conv_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&token),
            &[],
            Some(json!({ "title": "grant-ref-regression" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create conversation: {conv_res}");
        let conv_id = conv_res["id"].as_str().unwrap().to_string();

        // Task has no initial project_id: step 1 creates one, step 2 references it.
        let (st, _, plan_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&token),
            &[],
            Some(json!({
                "message": "创建项目并通过 $ref 写入项目变量",
                "conversation_id": conv_id,
                "two_stage": false,
                "steps": [
                    {
                        "step_key": "create_proj",
                        "tool_name": "create_project",
                        "input": { "code": "grant-ref-proj", "name": "Grant Ref Project" },
                        "depends_on": []
                    },
                    {
                        "step_key": "upsert_var",
                        "tool_name": "upsert_project_variable",
                        "input": {
                            "project_id": "$ref:create_proj.output.project_id",
                            "scope": "global",
                            "name": "grant_ref_var",
                            "value": "hello"
                        },
                        "depends_on": ["create_proj"]
                    }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create task: {plan_res}");
        let task = plan_res["task"].clone();
        assert!(
            task["project_id"].is_null(),
            "task must not have an initial project_id: {task}"
        );
        assert_eq!(task["status"], "awaiting_approval");
        let task_id = task["id"].as_str().unwrap().to_string();

        // Before step 1 completes, step 2's $ref is unresolved -> conflict.
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/upsert_var/grant"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let after_step1 = approve_and_run_step(&state, &token, &task_id, "create_proj").await;
        let created_step = find_step(&after_step1, "create_proj");
        assert_eq!(created_step["status"], "completed", "step1: {created_step}");
        let project_id = created_step["output"]["project_id"]
            .as_str()
            .expect("create_project output.project_id")
            .to_string();

        // Granting step 2 must resolve the $ref and return 200 OK.
        let (st, _, granted) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/upsert_var/grant"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "grant step 2: {granted}");

        let grant_project_ids: Vec<Option<Uuid>> = sqlx::query_scalar(
            "SELECT project_id FROM simmock_ai_capability_grants
             WHERE conversation_id = $1
               AND capability = 'upsert_project_variable'
               AND action = 'update'",
        )
        .bind(Uuid::parse_str(&conv_id).unwrap())
        .fetch_all(&pool)
        .await
        .expect("query capability grants");
        assert_eq!(grant_project_ids.len(), 1);
        assert_eq!(
            grant_project_ids[0],
            Some(Uuid::parse_str(&project_id).unwrap()),
            "grant row must bind the resolved effective project_id"
        );

        let after_step2 = approve_and_run_step(&state, &token, &task_id, "upsert_var").await;
        assert_eq!(after_step2["status"], "completed");
        let upserted = find_step(&after_step2, "upsert_var");
        assert_eq!(upserted["status"], "completed", "step2: {upserted}");
        assert_eq!(upserted["output"]["name"], "grant_ref_var");
        assert_eq!(upserted["output"]["value"], "hello");
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("grant cross-step $ref E2E test panicked");
}

#[tokio::test]
async fn ai_workflow_cancel_with_rollback_and_undo_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        let token = setup_superadmin_token(&state).await;
        enable_all_ai_permissions(&state, &token).await;

        let (st, _, proj_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&token),
            &[],
            Some(json!({ "code": "rb-proj", "name": "Rollback Test Project" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create project: {proj_res}");
        let proj_id = proj_res["project"]["id"].as_str().unwrap().to_string();

        let (st, _, conv_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&token),
            &[],
            Some(json!({ "title": "cancel-rollback-e2e" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create conv: {conv_res}");
        let conv_id = conv_res["id"].as_str().unwrap().to_string();

        // 1. Multi-step create_api -> update_api -> create_example -> try_send -> pending delete_api
        let (st, _, plan_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&token),
            &[],
            Some(json!({
                "message": "创建并更新接口、创建示例、试发请求并待删",
                "project_id": proj_id,
                "conversation_id": conv_id,
                "two_stage": false,
                "steps": [
                    {
                        "step_key": "s1",
                        "tool_name": "create_api",
                        "input": { "project_id": proj_id, "method": "GET", "path": "/rb-orders", "name": "RB Orders" },
                        "depends_on": []
                    },
                    {
                        "step_key": "s2",
                        "tool_name": "update_api",
                        "input": {
                            "project_id": proj_id,
                            "api_id": "$ref:s1.output.api_id",
                            "name": "RB Orders Updated",
                            "description": "updated once"
                        },
                        "depends_on": ["s1"]
                    },
                    {
                        "step_key": "s3",
                        "tool_name": "create_example",
                        "input": {
                            "project_id": proj_id,
                            "api_id": "$ref:s1.output.api_id",
                            "name": "Success 200",
                            "status_code": 200,
                            "response_body": "{\"ok\":true}",
                            "is_default": true
                        },
                        "depends_on": ["s2"]
                    },
                    {
                        "step_key": "s4",
                        "tool_name": "try_send",
                        "input": {
                            "project_id": proj_id,
                            "api_id": "$ref:s1.output.api_id",
                            "protocol": "http",
                            "method": "GET",
                            "path": "/rb-orders"
                        },
                        "depends_on": ["s3"]
                    },
                    {
                        "step_key": "s5",
                        "tool_name": "delete_api",
                        "input": {
                            "project_id": proj_id,
                            "api_id": "$ref:s1.output.api_id"
                        },
                        "depends_on": ["s4"]
                    }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "plan 1: {plan_res}");
        let task1_id = plan_res["task"]["id"].as_str().unwrap().to_string();

        for key in ["s1", "s2", "s3"] {
            let (st, _, gr) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{task1_id}/steps/{key}/grant"),
                Some(&token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK, "grant {key}: {gr}");
            let updated = approve_and_run_step(&state, &token, &task1_id, key).await;
            assert_eq!(find_step(&updated, key)["status"], "completed");
        }

        // Right after s3 completes, only s3 is LIFO-undoable.
        let (st, _, before_try) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks/{task1_id}"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(find_step(&before_try, "s3")["can_undo"], true);
        assert_eq!(find_step(&before_try, "s2")["can_undo"], false);
        assert_eq!(find_step(&before_try, "s1")["can_undo"], false);
        let api_id_str = find_step(&before_try, "s1")["output"]["api_id"]
            .as_str()
            .unwrap()
            .to_string();
        let api_uuid = Uuid::parse_str(&api_id_str).unwrap();

        let (st, _, gr4) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task1_id}/steps/s4/grant"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "grant s4: {gr4}");
        let after_s4 = approve_and_run_step(&state, &token, &task1_id, "s4").await;
        assert_eq!(find_step(&after_s4, "s4")["status"], "completed");
        assert_eq!(after_s4["rollback_preview"]["can_rollback"], true);
        assert_eq!(
            after_s4["rollback_preview"]["undoable_step_keys"],
            json!(["s3", "s2", "s1"])
        );
        assert_eq!(
            after_s4["rollback_preview"]["non_undoable_step_keys"],
            json!(["s4"])
        );
        assert!(after_s4["rollback_preview"]["blocked_reason"].is_null());

        // Cancel with rollback -> reverses s4 (skipped) -> s3 -> s2 -> s1 atomically!
        let (st, _, cancelled_rb) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task1_id}/cancel"),
            Some(&token),
            &[],
            Some(json!({ "rollback": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "cancel rollback: {cancelled_rb}");
        assert_eq!(cancelled_rb["status"], "cancelled");
        assert_eq!(cancelled_rb["rollback"]["requested"], true);
        assert_eq!(cancelled_rb["rollback"]["undone_count"], 3);
        assert_eq!(
            cancelled_rb["rollback"]["undone_step_keys"],
            json!(["s3", "s2", "s1"])
        );
        assert_eq!(cancelled_rb["rollback"]["skipped"].as_array().unwrap().len(), 1);
        assert_eq!(cancelled_rb["rollback"]["skipped"][0]["step_key"], "s4");
        assert_eq!(cancelled_rb["effect_scopes"][0]["epoch"], 0);
        for key in ["s1", "s2", "s3", "s4"] {
            assert_eq!(find_step(&cancelled_rb, key)["status"], "undone");
        }
        assert_eq!(find_step(&cancelled_rb, "s5")["status"], "awaiting_approval");

        let api_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM simmock_apis WHERE id = $1")
            .bind(api_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(api_count, 0, "API must be rolled back completely");

        // 2. External modification conflict aborts cancel-with-rollback atomically, then empty-body cancel keeps changes.
        let (st, _, plan2) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&token),
            &[],
            Some(json!({
                "message": "创建接口并等待第二步",
                "project_id": proj_id,
                "conversation_id": conv_id,
                "two_stage": false,
                "steps": [
                    {
                        "step_key": "a1",
                        "tool_name": "create_api",
                        "input": { "project_id": proj_id, "method": "GET", "path": "/rb-conflict", "name": "RB Conflict" },
                        "depends_on": []
                    },
                    {
                        "step_key": "a2",
                        "tool_name": "create_example",
                        "input": {
                            "project_id": proj_id,
                            "api_id": "$ref:a1.output.api_id",
                            "name": "Ex",
                            "status_code": 200,
                            "response_body": "{}"
                        },
                        "depends_on": ["a1"]
                    }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "plan 2: {plan2}");
        let task2_id = plan2["task"]["id"].as_str().unwrap().to_string();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task2_id}/steps/a1/grant"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let after_a1 = approve_and_run_step(&state, &token, &task2_id, "a1").await;
        let conflict_api_id = find_step(&after_a1, "a1")["output"]["api_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Externally modify the API via project API route.
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/rb-proj/apis/{conflict_api_id}"),
            Some(&token),
            &[],
            Some(json!({ "name": "Externally Edited API" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Rollback cancel MUST return 409 and leave task uncancelled.
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task2_id}/cancel"),
            Some(&token),
            &[],
            Some(json!({ "rollback": true })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _, task2_after_conflict) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks/{task2_id}"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(task2_after_conflict["status"], "awaiting_approval");

        // Plain cancel (no body) MUST succeed and keep the API intact.
        let (st, _, task2_cancelled) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task2_id}/cancel"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(task2_cancelled["status"], "cancelled");

        // 3. Completed task rejects cancel-with-rollback (409) and allows single-step LIFO undo.
        let (st, _, plan3) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&token),
            &[],
            Some(json!({
                "message": "两步完成并单步撤回",
                "project_id": proj_id,
                "conversation_id": conv_id,
                "two_stage": false,
                "steps": [
                    {
                        "step_key": "c1",
                        "tool_name": "create_api",
                        "input": { "project_id": proj_id, "method": "GET", "path": "/rb-single", "name": "RB Single" },
                        "depends_on": []
                    },
                    {
                        "step_key": "c2",
                        "tool_name": "create_example",
                        "input": {
                            "project_id": proj_id,
                            "api_id": "$ref:c1.output.api_id",
                            "name": "Ex2",
                            "status_code": 200,
                            "response_body": "{}"
                        },
                        "depends_on": ["c1"]
                    }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "plan 3: {plan3}");
        let task3_id = plan3["task"]["id"].as_str().unwrap().to_string();
        for key in ["c1", "c2"] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{task3_id}/steps/{key}/grant"),
                Some(&token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            let _ = approve_and_run_step(&state, &token, &task3_id, key).await;
        }
        let (st, _, task3_done) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks/{task3_id}"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(task3_done["status"], "completed");
        assert_eq!(task3_done["rollback_preview"]["can_rollback"], false);
        assert_eq!(find_step(&task3_done, "c2")["can_undo"], true);
        assert_eq!(find_step(&task3_done, "c1")["can_undo"], false);
        let eff_c2 = find_step(&task3_done, "c2")["latest_effect_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task3_id}/cancel"),
            Some(&token),
            &[],
            Some(json!({ "rollback": true })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _, task3_undone_c2) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task3_id}/effects/{eff_c2}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "undo c2: {task3_undone_c2}");
        assert_eq!(task3_undone_c2["status"], "awaiting_approval");
        assert_eq!(find_step(&task3_undone_c2, "c2")["status"], "awaiting_approval");
        assert_eq!(find_step(&task3_undone_c2, "c1")["can_undo"], true);

        // 4. Cross-scope create_project + create_api + pending example -> cancel with rollback cleans new project!
        let (st, _, plan4) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&token),
            &[],
            Some(json!({
                "message": "新建项目并在其中建接口再取消回滚",
                "conversation_id": conv_id,
                "two_stage": false,
                "steps": [
                    {
                        "step_key": "p1",
                        "tool_name": "create_project",
                        "input": { "code": "rb-cross-proj", "name": "RB Cross Project" },
                        "depends_on": []
                    },
                    {
                        "step_key": "p2",
                        "tool_name": "create_api",
                        "input": { "project_id": "$ref:p1.output.project_id", "method": "GET", "path": "/cross", "name": "Cross API" },
                        "depends_on": ["p1"]
                    },
                    {
                        "step_key": "p3",
                        "tool_name": "create_example",
                        "input": {
                            "project_id": "$ref:p1.output.project_id",
                            "api_id": "$ref:p2.output.api_id",
                            "name": "Ex3",
                            "status_code": 200,
                            "response_body": "{}"
                        },
                        "depends_on": ["p2"]
                    }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "plan 4: {plan4}");
        let task4_id = plan4["task"]["id"].as_str().unwrap().to_string();
        for key in ["p1", "p2"] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                &format!("/api/ai/workflows/tasks/{task4_id}/steps/{key}/grant"),
                Some(&token),
                &[],
                None,
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            let _ = approve_and_run_step(&state, &token, &task4_id, key).await;
        }
        // Dependent cross-scope step p2 is completed -> upstream p1 MUST NOT be individually undoable.
        let (st, _, task4_before_rb) = send_req(
            &state,
            Method::GET,
            &format!("/api/ai/workflows/tasks/{task4_id}"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(find_step(&task4_before_rb, "p1")["can_undo"], false);
        assert_eq!(find_step(&task4_before_rb, "p2")["can_undo"], true);
        let eff_p1 = find_step(&task4_before_rb, "p1")["latest_effect_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task4_id}/effects/{eff_p1}/undo"),
            Some(&token),
            &[],
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::CONFLICT,
            "undoing upstream cross-scope p1 while dependent p2 is completed must fail 409"
        );
        let (st, _, task4_rb) = send_req(
            &state,
            Method::POST,
            &format!("/api/ai/workflows/tasks/{task4_id}/cancel"),
            Some(&token),
            &[],
            Some(json!({ "rollback": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "cross-scope rollback: {task4_rb}");
        assert_eq!(task4_rb["status"], "cancelled");
        assert_eq!(task4_rb["rollback"]["undone_count"], 2);
        assert_eq!(task4_rb["rollback"]["undone_step_keys"], json!(["p2", "p1"]));
        let cross_proj_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM simmock_projects WHERE code = 'rb-cross-proj'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(cross_proj_count, 0, "new project must be rolled back");
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("AI workflow cancel rollback & undo E2E test panicked");
}

#[tokio::test]
async fn ai_workflow_cross_project_idor_blocked_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_local_ai_state(&db);

    let handle = tokio::spawn(async move {
        let admin_token = setup_superadmin_token(&state).await;
        enable_all_ai_permissions(&state, &admin_token).await;

        let (st, _, victim_proj) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&admin_token),
            &[],
            Some(json!({ "code": "idor-victim", "name": "Victim Project" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "victim project: {victim_proj}");
        let victim_pid = victim_proj["project"]["id"].as_str().unwrap().to_string();

        let (st, _, own_proj) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&admin_token),
            &[],
            Some(json!({ "code": "idor-own", "name": "Attacker Own Project" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "own project: {own_proj}");
        let own_pid = own_proj["project"]["id"].as_str().unwrap().to_string();

        let (st, _, attacker_user) = send_req(
            &state,
            Method::POST,
            "/api/users",
            Some(&admin_token),
            &[],
            Some(json!({ "username": "idorattacker", "password": "AttackerUser!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "attacker user: {attacker_user}");
        let attacker_id = attacker_user["user"]["id"].as_str().unwrap().to_string();

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/{own_pid}/members"),
            Some(&admin_token),
            &[],
            Some(json!({ "user_id": attacker_id, "role": "member" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, login_res) = send_req(
            &state,
            Method::POST,
            "/api/auth/login",
            None,
            &[],
            Some(json!({ "username": "idorattacker", "password": "AttackerUser!2026" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let attacker_token = login_res["access_token"].as_str().unwrap().to_string();

        let (st, _, conv_res) = send_req(
            &state,
            Method::POST,
            "/api/ai/assistant/conversations",
            Some(&attacker_token),
            &[],
            Some(json!({ "title": "idor-conv" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let conv_id = conv_res["id"].as_str().unwrap().to_string();

        // 1. Explicit steps targeting victim project must be rejected (403 or anti-enumeration 404)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&attacker_token),
            &[],
            Some(json!({
                "message": "cross project step",
                "project_id": own_pid,
                "conversation_id": conv_id,
                "two_stage": false,
                "steps": [{
                    "step_key": "s1",
                    "tool_name": "create_api",
                    "input": {
                        "project_id": victim_pid,
                        "name": "evil",
                        "protocol": "http",
                        "method": "GET",
                        "path": "/evil"
                    },
                    "depends_on": []
                }]
            })),
        )
        .await;
        assert!(
            matches!(st, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "plan targeting victim project must be blocked (403/404), got {st}"
        );

        // 2. Create a valid task in own_pid, then try replace_task_plan and patch_step_input targeting victim_pid
        let (st, _, own_plan) = send_req(
            &state,
            Method::POST,
            "/api/ai/workflows/plan",
            Some(&attacker_token),
            &[],
            Some(json!({
                "message": "own project step",
                "project_id": own_pid,
                "conversation_id": conv_id,
                "two_stage": false,
                "steps": [{
                    "step_key": "s1",
                    "tool_name": "create_api",
                    "input": {
                        "project_id": own_pid,
                        "name": "ok",
                        "protocol": "http",
                        "method": "GET",
                        "path": "/ok"
                    },
                    "depends_on": []
                }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "own plan: {own_plan}");
        let task_id = own_plan["task"]["id"].as_str().unwrap().to_string();
        let revision = own_plan["task"]["revision"].as_i64().unwrap();

        let (st, _, _) = send_req(
            &state,
            Method::PUT,
            &format!("/api/ai/workflows/tasks/{task_id}/plan"),
            Some(&attacker_token),
            &[],
            Some(json!({
                "revision": revision,
                "steps": [{
                    "step_key": "s1",
                    "tool_name": "create_api",
                    "input": {
                        "project_id": victim_pid,
                        "name": "evil",
                        "protocol": "http",
                        "method": "GET",
                        "path": "/evil"
                    },
                    "depends_on": []
                }]
            })),
        )
        .await;
        assert!(
            matches!(st, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "replace_task_plan targeting victim project must be blocked (403/404), got {st}"
        );

        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/ai/workflows/tasks/{task_id}/steps/s1/input"),
            Some(&attacker_token),
            &[],
            Some(json!({
                "revision": revision,
                "input": { "project_id": victim_pid }
            })),
        )
        .await;
        assert!(
            matches!(st, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "patch_step_input targeting victim project must be blocked (403/404), got {st}"
        );
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("AI workflow cross-project IDOR E2E test panicked");
}
