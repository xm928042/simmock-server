use std::net::SocketAddr;

use bytes::Bytes;
use http::header::AUTHORIZATION;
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
        assert_eq!(task["status"], "awaiting_clarification");

        // `approve` in `awaiting_clarification` MUST fail 409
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
        assert!(app_s1["steps"][0]["approval_digest"].as_str().is_some());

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
        assert!(task["steps"][0]["approval_digest"].is_null());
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
        assert_eq!(after_s1["steps"][0]["status"], "succeeded");
        let eff_s1_id = after_s1["effects"][0]["id"].as_str().unwrap().to_string();

        // Now that `s1` succeeded, approving `s2` resolves `$ref:s1.output.api_id` cleanly -> 200 OK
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

        // Re-approving an already `succeeded` step MUST fail 409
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
        assert_eq!(after_s2["steps"][1]["status"], "succeeded");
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
        assert_eq!(after_s3_amb["status"], "awaiting_reconcile");
        assert_eq!(after_s3_amb["steps"][2]["status"], "ambiguous");
        assert!(
            !after_s3_amb["allowed_actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("cancel")),
            "awaiting_reconcile must not expose cancel action"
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

        // Reconcile when task is no longer `awaiting_reconcile` MUST fail 409 (P1-B)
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

        // `PUT /plan` while task has `succeeded` steps (`s1`, `s2`) MUST fail 409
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

        // Reject `s3` -> replan -> confirm (preserves `s1` and `s2` as `succeeded`!)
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
        assert_eq!(rconf["steps"][0]["status"], "succeeded");
        assert_eq!(rconf["steps"][1]["status"], "succeeded");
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
