use std::collections::BTreeMap;

use bytes::Bytes;
use chrono::{Duration, Utc};
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use simmock_protocol::mcp::{
    ApiMutationSpec, ExampleMutationSpec, McpCallMeta, McpChannel, McpDomainProfile,
    McpWritePolicy, OperationSpec, PlannedOperation, VariableTargetScope,
    DEFAULT_MCP_PROTOCOL_VERSION,
};
use simmock_protocol::ProtocolKind;
use simmock_server::auth::{
    AuthPrincipal, AuthenticatedProjectToken, AuthenticatedUser, AuthenticatedUserToken, TokenScope,
};
use simmock_server::config::{validate_postgres_url, ServerConfig, WebAiAssistantMode};
use simmock_server::crypto;
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::mcp::domains::change::{
    compute_ticket_mac, validate_plan_operations, verify_ticket_mac,
};
use simmock_server::mcp::domains::exec::handle_bank_execute;
use simmock_server::mcp::domains::meta::handle_capabilities;
use simmock_server::mcp::McpCapabilityEngine;
use simmock_server::state::AppState;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::Service;
use url::Url;
use uuid::Uuid;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "mcp-write-e2e-jwt-secret-key-2026";
const TEST_MASTER_KEY: &str = "mcp-write-e2e-master-enc-key-2026";

fn lazy_state(mode: WebAiAssistantMode, allow_destructive: bool, enable_bank_exec: bool) -> AppState {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(50))
        .connect_lazy("postgres://simmock:simmock@127.0.0.1:1/simmock_unused")
        .expect("lazy pool");
    let cfg = ServerConfig::new(
        "postgres://simmock:simmock@127.0.0.1:1/simmock_unused",
        "127.0.0.1:0",
        TEST_JWT_SECRET,
        TEST_MASTER_KEY,
        3600,
        2,
    )
    .expect("config")
    .with_mcp_enabled(true)
    .with_mcp_allow_destructive_writes(allow_destructive)
    .with_mcp_enable_bank_execute(enable_bank_exec)
    .with_web_ai_assistant_mode(mode);
    AppState::new(pool, cfg)
}

fn smp_principal(project_id: Uuid, scope: TokenScope) -> AuthPrincipal {
    AuthPrincipal::ProjectToken(AuthenticatedProjectToken {
        token_id: Uuid::new_v4(),
        project_id,
        name: "ci-token".to_owned(),
        token_prefix: "smp_test".to_owned(),
        scope,
    })
}

fn user_principal(user_id: Uuid, is_super_admin: bool) -> AuthPrincipal {
    AuthPrincipal::UserToken {
        user: AuthenticatedUser {
            user_id,
            username: "tester".to_owned(),
            display_name: Some("Tester".to_owned()),
            is_super_admin,
            must_change_password: false,
            token_version: 1,
        },
        token: AuthenticatedUserToken {
            token_id: Uuid::new_v4(),
            name: "cli".to_owned(),
            token_prefix: "smu_test".to_owned(),
            expires_at: None,
        },
    }
}

async fn send_raw(
    svc: &mut SimMockHttpService,
    method: Method,
    uri: &str,
    headers: Vec<(&str, &str)>,
    body: Bytes,
) -> (StatusCode, Bytes) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(k, v);
    }
    let req = builder.body(Full::new(body)).expect("build request");
    let resp: Response<Full<Bytes>> = svc.call(req).await.expect("service call");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    (status, bytes)
}

#[test]
fn ticket_hmac_binds_plan_actor_and_session() {
    let plan_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let other_actor = Uuid::new_v4();
    let mac = compute_ticket_mac(
        TEST_MASTER_KEY,
        "digest-abc",
        plan_id,
        "user",
        actor_id,
        Some("sess-1"),
    );
    assert!(verify_ticket_mac(&mac, &mac));
    assert!(!verify_ticket_mac(
        &mac,
        &compute_ticket_mac(TEST_MASTER_KEY, "digest-abc", plan_id, "user", other_actor, Some("sess-1"))
    ));
    assert!(!verify_ticket_mac(
        &mac,
        &compute_ticket_mac(TEST_MASTER_KEY, "digest-abc", plan_id, "user", actor_id, Some("sess-2"))
    ));
    assert!(!verify_ticket_mac(
        &mac,
        &compute_ticket_mac("wrong-key", "digest-abc", plan_id, "user", actor_id, Some("sess-1"))
    ));
}

#[tokio::test]
async fn capabilities_and_plan_validation_gates_without_db() {
    let state = lazy_state(WebAiAssistantMode::Full, false, false);
    let pid = Uuid::new_v4();
    let rw_smp = smp_principal(pid, TokenScope::Write);
    let ro_smp = smp_principal(pid, TokenScope::Read);
    let smu = user_principal(Uuid::new_v4(), false);

    // List tools count matches active read vs write surface
    assert_eq!(
        McpCapabilityEngine::list_tools(&McpDomainProfile::Full, McpChannel::McpHttp, false).len(),
        18
    );
    assert_eq!(
        McpCapabilityEngine::list_tools(&McpDomainProfile::Full, McpChannel::McpHttp, true).len(),
        23
    );

    // Capabilities reflect per-principal write policy & 20 shared operations
    let cap_rw: Value =
        handle_capabilities(&state, &rw_smp, DEFAULT_MCP_PROTOCOL_VERSION, &McpDomainProfile::Full)
            .expect("cap rw");
    assert_eq!(
        serde_json::from_value::<McpWritePolicy>(cap_rw["write_policy"].clone()).unwrap(),
        McpWritePolicy::PlanConfirm
    );
    assert_eq!(cap_rw["supported_operations"].as_array().unwrap().len(), 20);
    assert_eq!(cap_rw["active_context"]["enable_bank_execute"], false);

    let cap_ro: Value =
        handle_capabilities(&state, &ro_smp, DEFAULT_MCP_PROTOCOL_VERSION, &McpDomainProfile::Full)
            .expect("cap ro");
    assert_eq!(
        serde_json::from_value::<McpWritePolicy>(cap_ro["write_policy"].clone()).unwrap(),
        McpWritePolicy::Disabled
    );
    assert_eq!(cap_ro["supported_operations"].as_array().unwrap().len(), 0);

    // smp_ forbidden from CreateProject
    let create_proj = vec![PlannedOperation {
        step_key: "proj".to_owned(),
        op: OperationSpec::CreateProject {
            code: "newproj".to_owned(),
            name: "New".to_owned(),
            description: None,
        },
    }];
    assert_eq!(
        validate_plan_operations(&state, &rw_smp, &create_proj)
            .await
            .unwrap_err()
            .code,
        "mcp.forbidden_scope"
    );

    // Destructive delete blocked when mcp_allow_destructive_writes=false
    let del_api = vec![PlannedOperation {
        step_key: "del".to_owned(),
        op: OperationSpec::DeleteApi {
            project_ref: pid.to_string(),
            api_id: Uuid::new_v4().to_string(),
        },
    }];
    assert_eq!(
        validate_plan_operations(&state, &smu, &del_api)
            .await
            .unwrap_err()
            .code,
        "mcp.forbidden_scope"
    );

    // Plaintext secret rejected with mcp.secret_forbidden
    let secret_op = vec![PlannedOperation {
        step_key: "sec".to_owned(),
        op: OperationSpec::UpsertVariable {
            project_ref: pid.to_string(),
            scope: VariableTargetScope::ProjectEnv {
                env_slug: "dev".to_owned(),
            },
            key: "openai_api_key".to_owned(),
            value: "sk-proj-1234567890abcdefghijklmnop".to_owned(),
            description: None,
        },
    }];
    assert_eq!(
        validate_plan_operations(&state, &smu, &secret_op)
            .await
            .unwrap_err()
            .code,
        "mcp.secret_forbidden"
    );

    // Desktop-only op rejected cleanly
    let desktop_op = vec![PlannedOperation {
        step_key: "rw".to_owned(),
        op: OperationSpec::DeleteRewriteRule {
            rule_id: "r1".to_owned(),
        },
    }];
    assert_eq!(
        validate_plan_operations(&state, &smu, &desktop_op)
            .await
            .unwrap_err()
            .code,
        "mcp.tool_not_available"
    );

    // bank_execute disabled by default
    let bank_err = handle_bank_execute(
        &state,
        &smu,
        &json!({ "project_ref": pid.to_string(), "operation_id": Uuid::new_v4().to_string() }),
    )
    .await
    .unwrap_err();
    assert_eq!(bank_err.code, "mcp.forbidden_scope");
}

#[tokio::test]
async fn web_ai_assistant_mode_gates_llm_routes_and_keeps_health_and_mcp_alive() {
    for (mode, expected_mode_str, expected_code) in [
        (WebAiAssistantMode::Disabled, "disabled", "server.web_ai_assistant_disabled"),
        (WebAiAssistantMode::Lite, "lite", "server.web_ai_assistant_lite_mode"),
    ] {
        let mut svc = SimMockHttpService::new(lazy_state(mode, false, false));

        // GET /api/health always exposes web_ai_assistant_mode
        let (st, body) = send_raw(&mut svc, Method::GET, "/api/health", vec![], Bytes::new()).await;
        assert_eq!(st, StatusCode::OK);
        let health: Value = serde_json::from_slice(&body).expect("health json");
        assert_eq!(health["web_ai_assistant_mode"], expected_mode_str);

        // LLM stream & workflow plan endpoints return 403 with exact error code
        for uri in [
            "/api/ai/assistant/stream",
            "/api/ai/workflows/plan",
            "/api/ai/workflows/plan/stream",
        ] {
            let (st, body) = send_raw(
                &mut svc,
                Method::POST,
                uri,
                vec![(CONTENT_TYPE.as_str(), "application/json")],
                Bytes::from_static(br#"{"message":"hi"}"#),
            )
            .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{uri} under {expected_mode_str}");
            let err_json: Value = serde_json::from_slice(&body).expect("err json");
            assert_eq!(err_json["error"]["code"], expected_code);
        }

        // /mcp ping/auth stays alive (returns 401 without token, not disabled/403)
        let (st, _) = send_raw(
            &mut svc,
            Method::POST,
            "/mcp",
            vec![(CONTENT_TYPE.as_str(), "application/json")],
            Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }
}

async fn connect_test_pg() -> Option<PgPool> {
    let raw = std::env::var("SIMMOCK_TEST_DB_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_TEST_DB_URL.to_owned());
    let parsed = Url::parse(&raw).ok()?;
    let db_name = parsed.path().trim_start_matches('/').to_ascii_lowercase();
    if !db_name.contains("test") {
        return None;
    }
    if validate_postgres_url(&raw).is_err() {
        return None;
    }
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .acquire_timeout(std::time::Duration::from_secs(3))
        .connect(&raw)
        .await
        .ok()?;
    run_migrations(&pool).await.expect("migrations");
    Some(pool)
}

async fn create_test_user_and_smu(pool: &PgPool, is_super_admin: bool) -> (Uuid, String) {
    let uid = Uuid::new_v4();
    let uname = format!("mcp_u_{}", &uid.simple().to_string()[..8]);
    let pw = crypto::hash_password("StrongPass123!").expect("hash");
    sqlx::query(
        "INSERT INTO simmock_users (id, username, display_name, password_hash, is_super_admin)
         VALUES ($1, $2, $2, $3, $4)",
    )
    .bind(uid)
    .bind(&uname)
    .bind(&pw)
    .bind(is_super_admin)
    .execute(pool)
    .await
    .expect("insert user");
    let gen = crypto::generate_user_token();
    sqlx::query(
        "INSERT INTO simmock_user_tokens (user_id, name, token_prefix, token_hash)
         VALUES ($1, 'mcp-test', $2, $3)",
    )
    .bind(uid)
    .bind(&gen.prefix)
    .bind(&gen.token_hash)
    .execute(pool)
    .await
    .expect("insert user token");
    (uid, gen.plaintext)
}

async fn create_test_project(pool: &PgPool, owner_id: Uuid, code_prefix: &str) -> (Uuid, String) {
    let pid = Uuid::new_v4();
    let code = format!("{code_prefix}{}", &pid.simple().to_string()[..6]);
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
    sqlx::query(
        "INSERT INTO simmock_project_members (project_id, user_id, role)
         VALUES ($1, $2, 'owner')",
    )
    .bind(pid)
    .bind(owner_id)
    .execute(pool)
    .await
    .expect("insert owner member");
    (pid, code)
}

async fn create_test_smp(pool: &PgPool, project_id: Uuid, scope: &str) -> (Uuid, String) {
    let gen = crypto::generate_project_token();
    let actual_id: Uuid = sqlx::query_scalar(
        "INSERT INTO simmock_project_tokens (project_id, name, token_prefix, token_hash, scopes)
         VALUES ($1, 'mcp-smp', $2, $3, $4)
         RETURNING id",
    )
    .bind(project_id)
    .bind(&gen.prefix)
    .bind(&gen.token_hash)
    .bind(scope)
    .fetch_one(pool)
    .await
    .expect("insert project token");
    (actual_id, gen.plaintext)
}

async fn mcp_call(
    svc: &mut SimMockHttpService,
    token: &str,
    session_id: Option<&str>,
    tool: &str,
    args: Value,
) -> Value {
    let auth = format!("Bearer {token}");
    let mut hdrs = vec![
        (AUTHORIZATION.as_str(), auth.as_str()),
        (CONTENT_TYPE.as_str(), "application/json"),
    ];
    if let Some(sid) = session_id {
        hdrs.push(("Mcp-Session-Id", sid));
    }
    let body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": args }
    }))
    .unwrap();
    let (status, resp_bytes) = send_raw(svc, Method::POST, "/mcp", hdrs, Bytes::from(body)).await;
    assert_eq!(status, StatusCode::OK);
    let rpc: Value = serde_json::from_slice(&resp_bytes).expect("rpc json");
    rpc["result"].clone()
}

fn parse_tool_payload(result: &Value) -> (bool, Value) {
    let is_err = result["isError"].as_bool().unwrap_or(false);
    if let Some(structured) = result.get("structuredContent").filter(|v| !v.is_null()) {
        return (is_err, structured.clone());
    }
    let text = result["content"][0]["text"].as_str().unwrap_or("{}");
    (is_err, serde_json::from_str(text).unwrap_or(Value::Null))
}

#[tokio::test]
async fn pg_e2e_change_plan_apply_undo_rbac_conflicts_replay_ssrf_and_audit_atomicity() {
    let Some(pool) = connect_test_pg().await else {
        eprintln!("Skipping PG16 MCP write E2E (no test PostgreSQL reachable)");
        return;
    };

    let raw_db = std::env::var("SIMMOCK_TEST_DB_URL")
        .unwrap_or_else(|_| DEFAULT_TEST_DB_URL.to_owned());
    let cfg = ServerConfig::new(&raw_db, "127.0.0.1:0", TEST_JWT_SECRET, TEST_MASTER_KEY, 3600, 8)
        .expect("cfg")
        .with_mcp_enabled(true)
        .with_mcp_allow_destructive_writes(false)
        .with_mcp_enable_bank_execute(false);
    let state = AppState::new(pool.clone(), cfg);
    let mut svc = SimMockHttpService::new(state.clone());

    let (member_id, member_smu) = create_test_user_and_smu(&pool, false).await;
    let (other_id, other_smu) = create_test_user_and_smu(&pool, false).await;
    let (_sa_id, sa_smu) = create_test_user_and_smu(&pool, true).await;
    let (pid_a, code_a) = create_test_project(&pool, member_id, "mcpa").await;
    let (pid_b, code_b) = create_test_project(&pool, other_id, "mcpb").await;
    let (_smp_rw_id, smp_rw) = create_test_smp(&pool, pid_a, "write").await;
    let (_smp_ro_id, smp_ro) = create_test_smp(&pool, pid_a, "read").await;

    // 1. Full chained plan -> apply -> gateway serves -> undo
    let ops = vec![
        PlannedOperation {
            step_key: "dir".to_owned(),
            op: OperationSpec::CreateDirectory {
                project_ref: code_a.clone(),
                name: "Orders".to_owned(),
                parent_id: None,
            },
        },
        PlannedOperation {
            step_key: "api".to_owned(),
            op: OperationSpec::CreateApi {
                project_ref: code_a.clone(),
                spec: Box::new(ApiMutationSpec {
                    name: "Get Order".to_owned(),
                    protocol: ProtocolKind::Http,
                    method: "GET".to_owned(),
                    path: "/orders/1".to_owned(),
                    directory_id: Some("$step.dir.id".to_owned()),
                    description: None,
                    graphql_operation: None,
                    grpc_service: None,
                    grpc_method: None,
                }),
            },
        },
        PlannedOperation {
            step_key: "ex".to_owned(),
            op: OperationSpec::CreateExample {
                project_ref: code_a.clone(),
                api_id: "$step.api.id".to_owned(),
                spec: Box::new(ExampleMutationSpec {
                    name: "200 OK".to_owned(),
                    status_code: 200,
                    match_mode: "all".to_owned(),
                    match_headers: BTreeMap::new(),
                    match_query: BTreeMap::new(),
                    match_body: None,
                    match_path_params: BTreeMap::new(),
                    response_headers: BTreeMap::new(),
                    response_body: json!({ "orderId": "ord-1" }),
                    priority: None,
                    delay_ms: None,
                }),
            },
        },
    ];
    let (err, plan_val) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_plan",
        json!({ "summary": "chain", "operations": ops }),
    ).await);
    assert!(!err, "change_plan failed: {plan_val}");
    let plan_id = plan_val["data"]["plan_id"].as_str().unwrap().to_owned();
    let confirm_token = plan_val["data"]["confirm_token"].as_str().unwrap().to_owned();

    let (err, apply_val) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_apply",
        json!({ "plan_id": plan_id, "confirm_token": confirm_token }),
    ).await);
    assert!(!err, "change_apply failed: {apply_val}");
    let action_id = apply_val["data"]["action_id"].as_str().unwrap().to_owned();
    let api_id_str = apply_val["data"]["created_ids"]["api"].as_str().unwrap().to_owned();
    let api_id = Uuid::parse_str(&api_id_str).unwrap();

    // Gateway serves created mock
    let (gw_st, gw_body) = send_raw(
        &mut svc,
        Method::GET,
        &format!("/mock/{code_a}/orders/1"),
        vec![],
        Bytes::new(),
    )
    .await;
    assert_eq!(gw_st, StatusCode::OK);
    assert!(String::from_utf8_lossy(&gw_body).contains("ord-1"));

    // Review Focus #2: replay consumed confirm_token -> mcp.confirm_token_invalid
    let (err, replay_val) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_apply",
        json!({ "plan_id": plan_id, "confirm_token": confirm_token }),
    ).await);
    assert!(err);
    assert_eq!(replay_val["code"], "mcp.confirm_token_invalid");

    // 2. Super-admin WITHOUT explicit project member row MUST be denied MCP write
    let (err, sa_val) = parse_tool_payload(&mcp_call(
        &mut svc,
        &sa_smu,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "a",
                "op": { "op": "create_directory", "project_ref": code_a, "name": "SA" }
            }]
        }),
    ).await);
    assert!(err);
    assert_eq!(sa_val["code"], "mcp.forbidden_scope");

    // 3. smp_ Write works in bound project, blocked on CreateProject and cross-project; smp_ Read blocked
    let (err, smp_ok) = parse_tool_payload(&mcp_call(
        &mut svc,
        &smp_rw,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "d",
                "op": { "op": "create_directory", "project_ref": code_a, "name": "SmpDir" }
            }]
        }),
    ).await);
    assert!(!err, "smp write failed: {smp_ok}");
    let (err, smp_cross) = parse_tool_payload(&mcp_call(
        &mut svc,
        &smp_rw,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "d",
                "op": { "op": "create_directory", "project_ref": code_b, "name": "Cross" }
            }]
        }),
    ).await);
    assert!(err);
    assert_eq!(smp_cross["code"], "mcp.forbidden_scope");
    let (err, smp_ro_err) = parse_tool_payload(&mcp_call(
        &mut svc,
        &smp_ro,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "d",
                "op": { "op": "create_directory", "project_ref": code_a, "name": "Ro" }
            }]
        }),
    ).await);
    assert!(err);
    assert_eq!(smp_ro_err["code"], "mcp.tool_not_available");

    // 4. Review Focus #1: concurrent update between plan and apply -> mcp.conflict_digest
    let (err, conflict_plan) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "upd",
                "op": {
                    "op": "update_api",
                    "project_ref": code_a,
                    "api_id": api_id.to_string(),
                    "patch": { "name": "FromMcp" }
                }
            }]
        }),
    ).await);
    assert!(!err);
    let c_pid = conflict_plan["data"]["plan_id"].as_str().unwrap().to_owned();
    let c_tok = conflict_plan["data"]["confirm_token"].as_str().unwrap().to_owned();
    sqlx::query("UPDATE simmock_apis SET name = 'ExternalEdit', updated_at = NOW() + INTERVAL '2 seconds' WHERE id = $1")
        .bind(api_id)
        .execute(&pool)
        .await
        .unwrap();
    let (err, conflict_res) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_apply",
        json!({ "plan_id": c_pid, "confirm_token": c_tok }),
    ).await);
    assert!(err);
    assert_eq!(conflict_res["code"], "mcp.conflict_digest");

    // Cross-actor confirm_token theft -> mcp.confirm_token_invalid
    let (err, cross_plan) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "d2",
                "op": { "op": "create_directory", "project_ref": code_a, "name": "Steal" }
            }]
        }),
    ).await);
    assert!(!err);
    let s_pid = cross_plan["data"]["plan_id"].as_str().unwrap().to_owned();
    let s_tok = cross_plan["data"]["confirm_token"].as_str().unwrap().to_owned();
    let (err, steal_res) = parse_tool_payload(&mcp_call(
        &mut svc,
        &other_smu,
        None,
        "change_apply",
        json!({ "plan_id": s_pid, "confirm_token": s_tok }),
    ).await);
    assert!(err);
    assert_eq!(steal_res["code"], "mcp.confirm_token_invalid");

    // Expired confirm_token -> mcp.confirm_token_invalid
    let expired_at = Utc::now() - Duration::minutes(1);
    let s_digest = crypto::hash_token_sha256(&s_tok);
    sqlx::query("UPDATE simmock_confirm_token_bindings SET expires_at = $2 WHERE token_digest = $1")
        .bind(&s_digest)
        .bind(expired_at)
        .execute(&pool)
        .await
        .unwrap();
    let (err, exp_res) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_apply",
        json!({ "plan_id": s_pid, "confirm_token": s_tok }),
    ).await);
    assert!(err);
    assert_eq!(exp_res["code"], "mcp.confirm_token_invalid");

    // 5. Review Focus #3: audit-log insert failure MUST roll back mutation completely
    let (err, atom_plan) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "atom_dir",
                "op": { "op": "create_directory", "project_ref": code_a, "name": "MustRollback" }
            }]
        }),
    ).await);
    assert!(!err);
    let a_pid = atom_plan["data"]["plan_id"].as_str().unwrap().to_owned();
    let a_tok = atom_plan["data"]["confirm_token"].as_str().unwrap().to_owned();
    sqlx::query(
        "CREATE OR REPLACE FUNCTION simmock_fail_mcp_audit() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.action = 'mcp.change_apply' THEN
             RAISE EXCEPTION 'forced audit failure';
           END IF;
           RETURN NEW;
         END; $$",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER trg_fail_mcp_audit BEFORE INSERT ON simmock_audit_logs
         FOR EACH ROW EXECUTE FUNCTION simmock_fail_mcp_audit()",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (err, _atom_err) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_apply",
        json!({ "plan_id": a_pid, "confirm_token": a_tok }),
    ).await);
    assert!(err);
    sqlx::query("DROP TRIGGER IF EXISTS trg_fail_mcp_audit ON simmock_audit_logs")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DROP FUNCTION IF EXISTS simmock_fail_mcp_audit()")
        .execute(&pool)
        .await
        .unwrap();
    let leaked_dir: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_directories WHERE project_id = $1 AND name = 'MustRollback'",
    )
    .bind(pid_a)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(leaked_dir, 0, "failed audit log insert must roll back DB mutation");

    // 6. SSRF block via debug_send
    for bad_url in ["http://127.0.0.1:80/", "http://169.254.169.254/latest/meta-data/"] {
        let (err, ssrf_res) = parse_tool_payload(&mcp_call(
            &mut svc,
            &member_smu,
            None,
            "debug_send",
            json!({ "project_ref": code_a, "url": bad_url }),
        ).await);
        assert!(err, "expected SSRF block for {bad_url}");
        assert_eq!(ssrf_res["code"], "mcp.outbound_blocked");
    }

    // 7. Existing is_secret=true env variable cannot be overwritten via MCP
    sqlx::query(
        "INSERT INTO simmock_environments (project_id, slug, name, scope, variables_json)
         VALUES ($1, 'dev', 'Dev', 'server', '[{\"key\":\"CUSTOM_FLAG\",\"value\":\"secret-val\",\"is_secret\":true}]'::jsonb)",
    )
    .bind(pid_a)
    .execute(&pool)
    .await
    .unwrap();
    let (err, env_sec) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_plan",
        json!({
            "operations": [{
                "step_key": "ev",
                "op": {
                    "op": "upsert_variable",
                    "project_ref": code_a,
                    "scope": { "project_env": { "env_slug": "dev" } },
                    "key": "CUSTOM_FLAG",
                    "value": "override"
                }
            }]
        }),
    ).await);
    assert!(err);
    assert_eq!(env_sec["code"], "mcp.secret_forbidden");

    // 8. Undo restores cleanly
    let (err, undo_res) = parse_tool_payload(&mcp_call(
        &mut svc,
        &member_smu,
        None,
        "change_undo",
        json!({ "action_id": action_id }),
    ).await);
    assert!(!err, "change_undo failed: {undo_res}");
    assert_eq!(undo_res["data"]["undone"], true);
    let remaining_api: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM simmock_apis WHERE id = $1")
        .bind(api_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining_api, 0);

    // Confirm audit rows recorded for apply/undo/token_replay/conflict_digest/ssrf_blocked
    let outcomes: Vec<String> = sqlx::query_scalar(
        "SELECT COALESCE(detail->>'outcome', '') FROM simmock_audit_logs WHERE project_id = $1 OR target_id = $2 OR actor_id = $3",
    )
    .bind(pid_a)
    .bind(&plan_id)
    .bind(member_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(outcomes.iter().any(|o| o == "ok"));
    assert!(outcomes.iter().any(|o| o == "conflict_digest"));
    assert!(outcomes.iter().any(|o| o == "ssrf_blocked"));
    let _ = McpCallMeta {
        request_id: "done".to_owned(),
        session_id: None,
        channel: McpChannel::McpHttp,
        client_name: None,
        client_version: None,
        protocol_version: DEFAULT_MCP_PROTOCOL_VERSION.to_owned(),
    };
    let _ = pid_b;
    sqlx::query("DELETE FROM simmock_projects WHERE id IN ($1, $2)")
        .bind(pid_a)
        .bind(pid_b)
        .execute(&pool)
        .await
        .expect("project cleanup must succeed even with smp_ ai actions");
    sqlx::query("DELETE FROM simmock_users WHERE id IN ($1, $2, $3)")
        .bind(member_id)
        .bind(other_id)
        .bind(_sa_id)
        .execute(&pool)
        .await
        .expect("user cleanup must succeed");
}
