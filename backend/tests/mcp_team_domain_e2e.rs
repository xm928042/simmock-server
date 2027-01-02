use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use simmock_protocol::mcp::{McpChannel, McpDomainProfile};
use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::crypto;
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::mcp::McpCapabilityEngine;
use simmock_server::state::AppState;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::Service;
use uuid::Uuid;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "mcp-team-e2e-jwt-secret-key-2026";
const TEST_MASTER_KEY: &str = "mcp-team-e2e-master-enc-key-2026";

async fn connect_test_pg() -> Option<PgPool> {
    let raw = std::env::var("SIMMOCK_TEST_DB_URL")
        .unwrap_or_else(|_| DEFAULT_TEST_DB_URL.to_owned());
    let valid = validate_postgres_url(&raw).ok()?;
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .acquire_timeout(std::time::Duration::from_secs(3))
        .connect(valid.as_str())
        .await
        .ok()?;
    run_migrations(&pool).await.ok()?;
    Some(pool)
}

async fn create_user_and_smu(pool: &PgPool, is_super_admin: bool) -> (Uuid, String) {
    let uid = Uuid::new_v4();
    let uname = format!("tm_{}", &uid.simple().to_string()[..10]);
    sqlx::query(
        "INSERT INTO simmock_users (id, username, password_hash, is_super_admin)
         VALUES ($1, $2, 'unused', $3)",
    )
    .bind(uid)
    .bind(&uname)
    .bind(is_super_admin)
    .execute(pool)
    .await
    .expect("insert user");
    let gen = crypto::generate_user_token();
    sqlx::query(
        "INSERT INTO simmock_user_tokens (user_id, name, token_prefix, token_hash)
         VALUES ($1, 'team-e2e', $2, $3)",
    )
    .bind(uid)
    .bind(&gen.prefix)
    .bind(&gen.token_hash)
    .execute(pool)
    .await
    .expect("insert user token");
    (uid, gen.plaintext)
}

async fn add_member(pool: &PgPool, project_id: Uuid, user_id: Uuid, role: &str) {
    sqlx::query(
        "INSERT INTO simmock_project_members (project_id, user_id, role)
         VALUES ($1, $2, $3)",
    )
    .bind(project_id)
    .bind(user_id)
    .bind(role)
    .execute(pool)
    .await
    .expect("insert member");
}

async fn create_project(pool: &PgPool, owner_id: Uuid, prefix: &str) -> (Uuid, String) {
    let pid = Uuid::new_v4();
    let code = format!("{prefix}{}", &pid.simple().to_string()[..6]);
    sqlx::query(
        "INSERT INTO simmock_projects (id, code, name, owner_id)
         VALUES ($1, $2, $2, $3)",
    )
    .bind(pid)
    .bind(&code)
    .bind(owner_id)
    .execute(pool)
    .await
    .expect("insert project");
    add_member(pool, pid, owner_id, "owner").await;
    (pid, code)
}

async fn create_smp(pool: &PgPool, project_id: Uuid, scope: &str) -> String {
    let gen = crypto::generate_project_token();
    sqlx::query(
        "INSERT INTO simmock_project_tokens (project_id, name, token_prefix, token_hash, scopes)
         VALUES ($1, 'team-smp', $2, $3, $4)",
    )
    .bind(project_id)
    .bind(&gen.prefix)
    .bind(&gen.token_hash)
    .bind(scope)
    .execute(pool)
    .await
    .expect("insert smp");
    gen.plaintext
}

async fn mcp_call(svc: &mut SimMockHttpService, token: &str, tool: &str, args: Value) -> (bool, Value) {
    let body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": args }
    }))
    .unwrap();
    let req = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(CONTENT_TYPE, "application/json")
        .header("X-SimMock-Mcp-Domains", "full")
        .body(Full::new(Bytes::from(body)))
        .unwrap();
    let resp: Response<Full<Bytes>> = svc.call(req).await.expect("call");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let rpc: Value = serde_json::from_slice(&bytes).expect("rpc json");
    let result = &rpc["result"];
    let is_err = result["isError"].as_bool().unwrap_or(false);
    (is_err, result["structuredContent"].clone())
}

#[test]
fn team_domain_tool_surface_is_strictly_read_only_for_audit() {
    let full_ro = McpCapabilityEngine::list_tools(&McpDomainProfile::Full, McpChannel::McpHttp, false);
    let full_rw = McpCapabilityEngine::list_tools(&McpDomainProfile::Full, McpChannel::McpHttp, true);
    let readonly = McpCapabilityEngine::list_tools(&McpDomainProfile::Readonly, McpChannel::McpHttp, false);

    assert_eq!(full_ro.len(), 20);
    assert_eq!(full_rw.len(), 26);
    assert!(full_ro.iter().any(|t| t.name == "audit_logs_query"));
    assert!(full_ro.iter().any(|t| t.name == "comments_list"));
    assert!(full_rw.iter().any(|t| t.name == "comment_create"));
    assert!(readonly.iter().all(|t| !matches!(
        t.name.as_str(),
        "audit_logs_query" | "comments_list" | "comment_create"
    )));
    for t in &full_rw {
        assert!(
            !t.name.contains("audit_delete") && !t.name.contains("audit_restore"),
            "audit delete/restore must never be exposed over MCP: {}",
            t.name
        );
    }
}

#[tokio::test]
async fn pg_e2e_team_audit_logs_rbac_redaction_and_comments() {
    let Some(pool) = connect_test_pg().await else {
        eprintln!("Skipping PG16 MCP team E2E (no test PostgreSQL reachable)");
        return;
    };

    let raw_db = std::env::var("SIMMOCK_TEST_DB_URL")
        .unwrap_or_else(|_| DEFAULT_TEST_DB_URL.to_owned());
    let cfg = ServerConfig::new(&raw_db, "127.0.0.1:0", TEST_JWT_SECRET, TEST_MASTER_KEY, 3600, 8)
        .expect("cfg")
        .with_mcp_enabled(true);
    let state = AppState::new(pool.clone(), cfg);
    let mut svc = SimMockHttpService::new(state);

    let (owner_id, owner_smu) = create_user_and_smu(&pool, false).await;
    let (admin_id, admin_smu) = create_user_and_smu(&pool, false).await;
    let (member_id, member_smu) = create_user_and_smu(&pool, false).await;
    let (viewer_id, viewer_smu) = create_user_and_smu(&pool, false).await;
    let (sa_id, sa_smu) = create_user_and_smu(&pool, true).await;

    let (pid_a, code_a) = create_project(&pool, owner_id, "teama").await;
    let (pid_b, _code_b) = create_project(&pool, owner_id, "teamb").await;
    add_member(&pool, pid_a, admin_id, "admin").await;
    add_member(&pool, pid_a, member_id, "member").await;
    add_member(&pool, pid_a, viewer_id, "viewer").await;

    let smp_ro = create_smp(&pool, pid_a, "read").await;
    let smp_rw = create_smp(&pool, pid_a, "write").await;

    let api_b_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO simmock_apis (id, project_id, method, path, name)
         VALUES ($1, $2, 'GET', '/other', 'Other')",
    )
    .bind(api_b_id)
    .bind(pid_b)
    .execute(&pool)
    .await
    .expect("insert api b");

    // Seed audit log containing sensitive raw ciphertext columns that MUST NEVER leak.
    let secret_cipher_before = "CIPHERTEXT_BEFORE_DO_NOT_LEAK_991";
    let secret_cipher_after = "CIPHERTEXT_AFTER_DO_NOT_LEAK_992";
    sqlx::query(
        "INSERT INTO simmock_audit_logs (
            project_id, actor_type, actor_id, actor_label, action, target_type, target_id,
            detail, snapshot_before, snapshot_after, snapshot_before_raw, snapshot_after_raw
         )
         VALUES ($1, 'user', $2, 'owner', 'mcp.change_apply', 'change_plan', 'plan-1',
                 '{\"channel\":\"mcp_http\",\"tool_name\":\"change_apply\",\"outcome\":\"ok\",\"token\":\"sk_live_abcdefghijkl123456\"}'::jsonb,
                 '{\"password\":\"plain_snap_pw\"}'::jsonb,
                 '{\"x-mock-token\":\"raw_snap_mock_tok\"}'::jsonb,
                 $3, $4)",
    )
    .bind(pid_a)
    .bind(owner_id)
    .bind(secret_cipher_before)
    .bind(secret_cipher_after)
    .execute(&pool)
    .await
    .expect("insert seeded audit log");

    // 1. Review Focus #4: Viewer, Member, smp_read, and smp_write MUST be rejected on audit_logs_query
    for denied_tok in [&viewer_smu, &member_smu, &smp_ro, &smp_rw] {
        let (is_err, payload) = mcp_call(
            &mut svc,
            denied_tok,
            "audit_logs_query",
            json!({ "project_ref": code_a }),
        )
        .await;
        assert!(is_err, "audit_logs_query must deny lower role / smp_");
        assert_eq!(payload["code"], "mcp.forbidden_scope");
    }

    // 2. Admin & Owner succeed with GIN JSONB filters; zero raw ciphertext or unredacted secrets leak
    for ok_tok in [&admin_smu, &owner_smu] {
        let (is_err, payload) = mcp_call(
            &mut svc,
            ok_tok,
            "audit_logs_query",
            json!({
                "project_ref": code_a,
                "channel": "mcp_http",
                "tool_name": "change_apply",
                "outcome": "ok"
            }),
        )
        .await;
        assert!(!is_err, "Admin/Owner audit_logs_query failed: {payload}");
        assert_eq!(payload["data"]["untrusted_content"], true);
        let serialized = payload.to_string();
        assert!(!serialized.contains("snapshot_before_raw"));
        assert!(!serialized.contains("snapshot_after_raw"));
        assert!(!serialized.contains(secret_cipher_before));
        assert!(!serialized.contains(secret_cipher_after));
        assert!(!serialized.contains("sk_live_abcdefghijkl123456"));
        assert!(!serialized.contains("plain_snap_pw"));
        assert!(!serialized.contains("raw_snap_mock_tok"));
        assert_eq!(payload["data"]["data"]["total"], 1);
    }

    // 3. comment_create enforces Member+, no super-admin override, secret block, and project scoping
    let (is_err, v_err) = mcp_call(
        &mut svc,
        &viewer_smu,
        "comment_create",
        json!({ "project_ref": code_a, "body": "viewer cannot post" }),
    )
    .await;
    assert!(is_err);
    assert_eq!(v_err["code"], "mcp.forbidden_scope");

    let (is_err, sa_err) = mcp_call(
        &mut svc,
        &sa_smu,
        "comment_create",
        json!({ "project_ref": code_a, "body": "sa without membership" }),
    )
    .await;
    assert!(is_err);
    assert_eq!(sa_err["code"], "mcp.forbidden_scope");

    let (is_err, sec_err) = mcp_call(
        &mut svc,
        &member_smu,
        "comment_create",
        json!({ "project_ref": code_a, "body": "leak sk_live_abcdefghijkl123456" }),
    )
    .await;
    assert!(is_err);
    assert_eq!(sec_err["code"], "mcp.secret_forbidden");

    let (is_err, cross_api) = mcp_call(
        &mut svc,
        &member_smu,
        "comment_create",
        json!({ "project_ref": code_a, "api_id": api_b_id, "body": "cross-project api" }),
    )
    .await;
    assert!(is_err);
    assert_eq!(cross_api["code"], "mcp.not_found");

    let (is_err, created) = mcp_call(
        &mut svc,
        &member_smu,
        "comment_create",
        json!({ "project_ref": code_a, "body": "LGTM, looks ready for staging" }),
    )
    .await;
    assert!(!is_err, "member comment_create failed: {created}");
    let cid = created["data"]["id"].as_str().unwrap().to_owned();

    let (is_err, listed) = mcp_call(
        &mut svc,
        &viewer_smu,
        "comments_list",
        json!({ "project_ref": code_a }),
    )
    .await;
    assert!(!is_err, "viewer comments_list failed: {listed}");
    assert_eq!(listed["data"]["untrusted_content"], true);
    assert!(listed.to_string().contains(&cid));

    // Verify transactional audit row created for comment_create
    let comment_audit_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_audit_logs WHERE project_id = $1 AND action = 'mcp.comment_create' AND target_id = $2",
    )
    .bind(pid_a)
    .bind(&cid)
    .fetch_one(&pool)
    .await
    .expect("count audit");
    assert_eq!(comment_audit_cnt, 1);

    // Cleanup seeded rows cleanly
    sqlx::query("DELETE FROM simmock_projects WHERE id IN ($1, $2)")
        .bind(pid_a)
        .bind(pid_b)
        .execute(&pool)
        .await
        .expect("cleanup projects");
    sqlx::query("DELETE FROM simmock_users WHERE id IN ($1, $2, $3, $4, $5)")
        .bind(owner_id)
        .bind(admin_id)
        .bind(member_id)
        .bind(viewer_id)
        .bind(sa_id)
        .execute(&pool)
        .await
        .expect("cleanup users");
}
