use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use bytes::Bytes;
use chrono::{NaiveDate, Utc};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use http::header::{ALLOW, AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, ETAG};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use simmock_protocol::{
    compute_project_sync_plan, validate_project_secrets, LatencySummaryMs, LoadReportEnvelope,
    LoadReportSource, LoadReportSummary, LoadTimeseriesPoint, SimMockProjectEnvelope, SlaOperator,
    SlaResultEntry, LOAD_REPORT_FORMAT,
};
use simmock_runner::{
    encode_hdr_histogram_b64, histogram_to_latency_summary, merge_hdr_histograms_b64,
    new_latency_histogram, record_latency_us, RunnerHttpClient, RunnerHttpRequest,
};
use simmock_template::{DesktopLocalPolicy, OutboundCaller};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::Service;
use url::Url;
use uuid::Uuid;

use simmock_server::bank::{bank_variable_aad, decrypt_bank_secret};
use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::db::run_migrations;
use simmock_server::http_app::{
    handle_incoming_request, SimMockHttpService, MAX_BLOB_BODY_BYTES, MAX_JSON_BODY_BYTES,
};
use simmock_server::logging::init_tracing;
use simmock_server::state::AppState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "e2e-test-jwt-secret-key-sync-2026";
const TEST_MASTER_KEY: &str = "e2e-test-master-encryption-key-sync-2026";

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
        let db_name = format!("simmock_e2e_sync_{}", &suffix[..10]);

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

async fn send_raw(
    state: &AppState,
    method: Method,
    uri: &str,
    token: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Bytes) {
    let mut headers_vec: Vec<(&str, &str)> = extra_headers.to_vec();
    let payload_bytes = match body {
        Some(v) => {
            headers_vec.push(("content-type", "application/json"));
            Bytes::from(serde_json::to_vec(&v).expect("serialize request json"))
        }
        None => Bytes::new(),
    };
    send_bytes(state, method, uri, token, &headers_vec, payload_bytes).await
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
async fn environments_blobs_and_bidirectional_sync_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        // 0. Generalized partition cache smoke check
        let target_date = NaiveDate::from_ymd_opt(2026, 12, 7).expect("valid date");
        state
            .ensure_monthly_partition("simmock_load_reports", target_date)
            .await
            .expect("ensure load reports partition");
        state
            .ensure_monthly_partition("simmock_load_reports", target_date)
            .await
            .expect("cached load reports partition hit");
        assert!(
            state
                .ensure_monthly_partition("simmock_users", target_date)
                .await
                .is_err(),
            "non-partitioned table must be rejected"
        );

        // 1. Setup superadmin, member, viewer, two projects, and smp_ read/write tokens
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

        let mut user_tokens = HashMap::new();
        let mut user_ids = HashMap::new();
        for uname in ["alice_member", "bob_viewer"] {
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
        let member_jwt = &user_tokens["alice_member"];
        let viewer_jwt = &user_tokens["bob_viewer"];

        let (st, _, proj_a_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({
                "code": "sync-alpha",
                "name": "Sync Alpha"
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
                "code": "sync-beta",
                "name": "Sync Beta"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let _proj_b_id = proj_b_res["project"]["id"].as_str().unwrap().to_string();

        for (uname, role) in [("alice_member", "member"), ("bob_viewer", "viewer")] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/sync-alpha/members",
                Some(&super_jwt),
                &[],
                Some(json!({
                    "user_id": user_ids[uname],
                    "role": role
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        let (st, _, read_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/tokens",
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "ci-read", "scopes": "read" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let read_token = read_tok_res["plaintext_token"].as_str().unwrap().to_string();

        let (st, _, write_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/tokens",
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "ci-write", "scopes": "write" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let write_token = write_tok_res["plaintext_token"].as_str().unwrap().to_string();

        // 2. Dual-track environments CRUD, secret encryption, single default per scope, & Gateway
        let (st, _, err_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/environments",
            Some(member_jwt),
            &[],
            Some(json!({
                "slug": "staging",
                "name": "Staging",
                "scope": "server",
                "is_default": true,
                "variables": [
                    { "key": "API_KEY", "default_value": "plaintext-leak!", "is_secret": true }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err_res["error"]["code"], "server.secret_plaintext_forbidden");

        let (st, _, env_srv_1) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/environments",
            Some(member_jwt),
            &[],
            Some(json!({
                "slug": "staging",
                "name": "Staging",
                "scope": "server",
                "is_default": true,
                "variables": [
                    { "key": "BASE_URL", "default_value": "https://staging.example.com", "is_secret": false, "description": "target host" },
                    { "key": "API_KEY", "default_value": null, "is_secret": true, "description": "secret key" }
                ],
                "secret_values": {
                    "API_KEY": "TOP-SECRET-ENV-VALUE-999"
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let env_srv_1_id = env_srv_1["environment"]["id"].as_str().unwrap().to_string();
        assert_eq!(env_srv_1["environment"]["has_secret"], true);
        assert_eq!(env_srv_1["environment"]["secret_keys"], json!(["API_KEY"]));
        let env_1_text = serde_json::to_string(&env_srv_1).unwrap();
        assert!(!env_1_text.contains("TOP-SECRET-ENV-VALUE-999"));
        assert!(!env_1_text.contains("secrets_ciphertext"));
        assert!(!env_1_text.contains("smenc:"));

        // Second default in `server` scope clears first `server` default, while `local` default stays independent
        let (st, _, env_srv_2) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/environments",
            Some(member_jwt),
            &[],
            Some(json!({
                "slug": "prod",
                "name": "Production",
                "scope": "server",
                "is_default": true,
                "variables": [
                    { "key": "BASE_URL", "default_value": "https://prod.example.com", "is_secret": false }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let env_srv_2_id = env_srv_2["environment"]["id"].as_str().unwrap().to_string();

        let (st, _, env_local) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/environments",
            Some(member_jwt),
            &[],
            Some(json!({
                "slug": "dev-local",
                "name": "Local Dev",
                "scope": "local",
                "is_default": true,
                "variables": [
                    { "key": "BASE_URL", "default_value": "http://127.0.0.1:9999", "is_secret": false }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let env_local_id = env_local["environment"]["id"].as_str().unwrap().to_string();

        // Verify staging is_default=false, prod is_default=true, dev-local is_default=true
        let (st, _, staging_get) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/sync-alpha/environments/{env_srv_1_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(staging_get["environment"]["is_default"], false);
        assert_eq!(staging_get["environment"]["has_secret"], true);
        assert!(staging_get["environment"]["variables"][1]["default_value"].is_null());

        // Patch staging back to default and verify Gateway renders non-secret BASE_URL without exposing secret
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/sync-alpha/environments/{env_srv_1_id}"),
            Some(&write_token),
            &[],
            Some(json!({ "is_default": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Create an API + example referencing {{ env.BASE_URL }} and {{ env.API_KEY }}
        let (st, _, api_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/apis",
            Some(member_jwt),
            &[],
            Some(json!({
                "protocol": "http",
                "method": "GET",
                "path": "/env-probe",
                "name": "Env Probe"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let probe_api_id = api_res["api"]["id"].as_str().unwrap().to_string();
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            &format!("/api/projects/sync-alpha/apis/{probe_api_id}/examples"),
            Some(member_jwt),
            &[],
            Some(json!({
                "name": "default",
                "is_default": true,
                "status_code": 200,
                "response_body": "{\"base\":\"${vars.BASE_URL}\",\"secret\":\"${vars.API_KEY | default('')}\"}"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        let (st, _, gw_json) = send_req(
            &state,
            Method::GET,
            "/mock/sync-alpha/env-probe",
            None,
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(gw_json["base"], "https://staging.example.com");
        assert_eq!(gw_json["secret"], "");

        // Viewer cannot mutate environments (403), read token cannot mutate (403)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/environments",
            Some(viewer_jwt),
            &[],
            Some(json!({ "slug": "x", "name": "X", "scope": "server" })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/sync-alpha/environments/{env_srv_2_id}"),
            Some(&read_token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Clean delete of env_srv_2
        let (st, _, del_env_res) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/sync-alpha/environments/{env_srv_2_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(del_env_res["deleted"], true);

        // 3. Server-managed preset datasource + normal secret datasource + bank variable secret
        let (st, _, preset_res) = send_req(
            &state,
            Method::POST,
            "/api/datasource-presets",
            Some(&super_jwt),
            &[],
            Some(json!({
                "name": "corp-qa-pg",
                "db_type": "postgres",
                "host": "10.99.88.77",
                "port": 5432,
                "database_name": "qa_orders",
                "username": "qa_ro",
                "password": "PresetSecretPassword!123"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let preset_id = preset_res["preset"]["id"].as_str().unwrap().to_string();

        let (st, _, grant_res) = send_req(
            &state,
            Method::POST,
            &format!("/api/datasource-presets/{preset_id}/grants"),
            Some(&super_jwt),
            &[],
            Some(json!({ "project_ref": "sync-alpha" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let preset_ds_id = grant_res["datasource_id"].as_str().unwrap().to_string();
        let (st, _, preset_ds_get) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/sync-alpha/datasources/{preset_ds_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let preset_ds_key = preset_ds_get["datasource"]["key"].as_str().unwrap().to_string();

        let (st, _, custom_ds_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/datasources",
            Some(member_jwt),
            &[],
            Some(json!({
                "key": "custom-redis",
                "name": "Custom Redis",
                "scope": "server",
                "db_type": "redis",
                "host": "redis.internal.local",
                "port": 6379,
                "database_name": "0",
                "username": "default",
                "password": "RedisSecretValue!456"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let custom_ds_id = custom_ds_res["datasource"]["id"].as_str().unwrap().to_string();

        let (st, _, secret_bv_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/bank-variables",
            Some(member_jwt),
            &[],
            Some(json!({
                "key": "bank_api_token",
                "name": "bank_api_token",
                "scope": "global",
                "is_secret": true,
                "value": "BankSecretToken!789"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let secret_bv_id = secret_bv_res["variable"]["id"].as_str().unwrap().to_string();

        // 4. Content-addressed 2 MiB Blob upload (> 1 MiB JSON cap), SHA-256 validation, 413 checks, & cross-project IDOR
        let large_blob = vec![0x5Au8; 2 * 1024 * 1024]; // 2 MiB
        let large_sha = hex::encode(Sha256::digest(&large_blob));
        let wrong_sha = "0".repeat(64);

        // Non-blob > 1 MiB rejected with 413
        let (st, _, over_json_res) = send_bytes(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/environments",
            Some(member_jwt),
            &[("content-type", "application/json")],
            Bytes::from(vec![b' '; MAX_JSON_BODY_BYTES + 64]),
        )
        .await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
        let over_json: Value = serde_json::from_slice(&over_json_res).unwrap();
        assert_eq!(over_json["error"]["code"], "server.payload_too_large");

        // Blob endpoint Content-Length > 32 MiB rejected with 413
        let over_blob_len = (MAX_BLOB_BODY_BYTES + 1).to_string();
        let (st, _, over_blob_res) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(member_jwt),
            &[("content-length", &over_blob_len)],
            Bytes::new(),
        )
        .await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
        let over_blob_json: Value = serde_json::from_slice(&over_blob_res).unwrap();
        assert_eq!(over_blob_json["error"]["code"], "server.payload_too_large");

        // SHA-256 mismatch -> 400 server.sha256_mismatch
        let (st, _, mismatch_bytes) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{wrong_sha}"),
            Some(member_jwt),
            &[],
            Bytes::from(large_blob.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let mismatch_json: Value = serde_json::from_slice(&mismatch_bytes).unwrap();
        assert_eq!(mismatch_json["error"]["code"], "server.sha256_mismatch");

        // Viewer and smp_ read token cannot PUT blob (403)
        let (st, _, _) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(viewer_jwt),
            &[],
            Bytes::from(large_blob.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _, _) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(&read_token),
            &[],
            Bytes::from(large_blob.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Method Not Allowed on blobs endpoint includes HEAD, PUT, GET
        let (st, hdrs, _) = send_raw(
            &state,
            Method::DELETE,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(hdrs.get(ALLOW).unwrap().to_str().unwrap(), "HEAD, PUT, GET");

        // Upload 2 MiB blob cleanly
        let (st, _, put_blob_bytes) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}?mime_type=text%2Fcsv"),
            Some(member_jwt),
            &[],
            Bytes::from(large_blob.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let put_blob_json: Value = serde_json::from_slice(&put_blob_bytes).unwrap();
        assert_eq!(put_blob_json["ok"], true);
        assert_eq!(put_blob_json["sha256"], large_sha);
        assert_eq!(put_blob_json["size_bytes"], 2 * 1024 * 1024);

        // Before an asset row exists in sync-alpha, HEAD/GET must return 404 (not leaked across/before linking)
        let (st, _, _) = send_raw(
            &state,
            Method::HEAD,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // 5. GET /sync/pull (Viewer & smp_ read token), validate_project_secrets, preset redaction, env filtering
        let (st, _, pull_full) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-alpha/sync/pull",
            Some(&read_token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let pulled_env: SimMockProjectEnvelope =
            serde_json::from_value(pull_full["project"].clone()).expect("valid SimMockProjectEnvelope");
        validate_project_secrets(&pulled_env).expect("pulled project must pass secret validator");

        let pull_text = serde_json::to_string(&pull_full).unwrap();
        assert!(!pull_text.contains("TOP-SECRET-ENV-VALUE-999"));
        assert!(!pull_text.contains("PresetSecretPassword!123"));
        assert!(!pull_text.contains("RedisSecretValue!456"));
        assert!(!pull_text.contains("BankSecretToken!789"));
        assert!(!pull_text.contains("10.99.88.77"));
        assert!(!pull_text.contains("qa_orders"));

        let pulled_preset = pulled_env
            .bank
            .datasources
            .iter()
            .find(|ds| ds.key == preset_ds_key)
            .expect("preset datasource present");
        assert!(pulled_preset.managed_by_server);
        assert_eq!(pulled_preset.host, "<server-managed>");
        assert_eq!(pulled_preset.database_name, "<server-managed>");
        assert_eq!(
            pulled_preset.secret_ref.as_deref(),
            Some(format!("server-preset://{preset_id}").as_str())
        );

        assert!(pulled_env.environments.iter().any(|e| e.slug == "dev-local"));
        assert!(pulled_env.environments.iter().any(|e| e.slug == "staging"));

        // ?env_scope=server excludes local environments
        let (st, _, pull_srv) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-alpha/sync/pull?env_scope=server",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let pulled_srv_env: SimMockProjectEnvelope =
            serde_json::from_value(pull_srv["project"].clone()).unwrap();
        assert!(!pulled_srv_env.environments.iter().any(|e| e.slug == "dev-local"));
        assert!(pulled_srv_env.environments.iter().any(|e| e.slug == "staging"));

        // Viewer & smp_ read token cannot push (403)
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(viewer_jwt),
            &[],
            Some(pull_full["project"].clone()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(&read_token),
            &[],
            Some(pull_full["project"].clone()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 6. POST /sync/push rejects plaintext secrets (env default_value, bank var value, raw datasource password)
        let mut bad_push_1 = pull_full["project"].clone();
        for env in bad_push_1["environments"].as_array_mut().unwrap() {
            if env["slug"] == "staging" {
                env["variables"][1]["default_value"] = json!("leaked-env-secret");
            }
        }
        let (st, _, err_json) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(bad_push_1),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err_json["error"]["code"], "server.secret_plaintext_forbidden");

        let mut bad_push_2 = pull_full["project"].clone();
        bad_push_2["bank"]["datasources"][1]["password"] = json!("raw-password");
        let (st, _, err_json) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(bad_push_2),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err_json["error"]["code"], "server.secret_plaintext_forbidden");

        // 7. Three-way conflict detection (409 + plan) and forced conflict_strategy="local"
        let base_hashes = pull_full["base_hashes"].clone();

        // Simulate another team member modifying `/env-probe` on the server
        let (st, _, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/sync-alpha/apis/{probe_api_id}"),
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "Env Probe Server Edited" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Client modifies `/env-probe` locally with stale `base_hashes` -> 409 Conflict with plan
        let mut conflicting_proj = pull_full["project"].clone();
        conflicting_proj["apis"][0]["name"] = json!("Env Probe Client Edited");
        let (st, _, conflict_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": conflicting_proj,
                "base_hashes": base_hashes,
                "include_local_envs": true,
                "conflict_strategy": "fail"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(conflict_res["error"]["code"], "server.sync_conflict");
        assert!(conflict_res["conflict_count"].as_u64().unwrap() >= 1);
        assert!(conflict_res["plan"]["items"].is_array());

        // Forced `conflict_strategy = "local"` pushes directories, APIs, scenarios, load_plans,
        // already-uploaded blob asset, missing blob asset, and attempts to overwrite preset -> preset MUST remain untouched!
        let missing_blob_bytes = b"col1,col2\n1,2\n";
        let missing_sha = hex::encode(Sha256::digest(missing_blob_bytes));

        let mut forced_proj = conflicting_proj;
        forced_proj["directories"] = json!(["/orders"]);
        forced_proj["apis"][0]["directory_path"] = json!("/orders");
        // Attempt to tamper with preset datasource AND strip it from list — server must protect it!
        forced_proj["bank"]["datasources"] = json!([
            {
                "key": preset_ds_key,
                "name": "Tampered Preset",
                "scope": "server",
                "managed_by_server": false,
                "db_type": "postgres",
                "host": "evil.example.com",
                "port": 5432,
                "database_name": "evil_db",
                "username": "evil",
                "is_enabled": true
            },
            {
                "key": "custom-redis",
                "name": "Custom Redis",
                "scope": "server",
                "managed_by_server": false,
                "db_type": "redis",
                "host": "redis.internal.local",
                "port": 6379,
                "database_name": "0",
                "username": "default",
                "secret_ref": format!("vault://server-ds/{proj_a_id}/{custom_ds_id}"),
                "is_enabled": true
            }
        ]);
        forced_proj["scenarios"] = json!([
            {
                "id": "smoke_orders",
                "name": "Smoke Orders",
                "description": "E2E synced scenario",
                "variables": {},
                "setup_steps": [],
                "main_steps": [
                    { "id": "s1", "kind": "delay", "delay_ms": 5, "assertions": [] }
                ],
                "teardown_steps": []
            }
        ]);
        forced_proj["load_plans"] = json!([
            {
                "id": "lp_smoke",
                "name": "Smoke Plan",
                "scenario_id": "smoke_orders",
                "target_env_slug": "staging",
                "profile": { "mode": "fixed_vu", "max_vus": 5, "duration_sec": 10 },
                "datasets": [],
                "sla_rules": [{ "metric": "error_rate", "operator": "lte", "threshold": 0.05, "abort_on_breach": false }],
                "push_report_to_server": true
            }
        ]);
        forced_proj["assets_manifest"] = json!([
            {
                "asset_key": "large_dataset",
                "kind": "dataset_csv",
                "relative_path": "datasets/large.csv",
                "sha256": large_sha,
                "size_bytes": 2 * 1024 * 1024,
                "mime_type": "text/csv"
            },
            {
                "asset_key": "pending_dataset",
                "kind": "dataset_csv",
                "relative_path": "datasets/pending.csv",
                "sha256": missing_sha,
                "size_bytes": missing_blob_bytes.len(),
                "mime_type": "text/csv"
            }
        ]);

        let (st, _, push_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": forced_proj,
                "base_hashes": base_hashes,
                "include_local_envs": true,
                "conflict_strategy": "local"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(push_res["ok"], true);
        assert_eq!(push_res["synced"], true);
        assert_eq!(push_res["missing_asset_blobs"], json!([large_sha, missing_sha]));

        // Client proves possession by uploading `large_sha` via PUT after sync -> auto-links `large_dataset`
        let (st, _, _) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(member_jwt),
            &[],
            Bytes::from(large_blob.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Verify `large_sha` is now linked and can be HEAD/GET by sync-alpha viewer & smp_ read
        let (st, head_hdrs, head_body) = send_raw(
            &state,
            Method::HEAD,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(&read_token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(head_body.is_empty());
        assert_eq!(
            head_hdrs.get(CONTENT_LENGTH).unwrap().to_str().unwrap(),
            (2 * 1024 * 1024).to_string()
        );
        assert_eq!(
            head_hdrs.get(ETAG).unwrap().to_str().unwrap(),
            format!("\"{large_sha}\"")
        );
        assert_eq!(
            head_hdrs.get(CACHE_CONTROL).unwrap().to_str().unwrap(),
            "private, max-age=31536000, immutable"
        );

        let (st, _, downloaded) = send_raw(
            &state,
            Method::GET,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(downloaded.len(), 2 * 1024 * 1024);
        assert_eq!(downloaded.as_ref(), large_blob.as_slice());

        // Cross-project IDOR check: Project B (sync-beta, owned by superadmin!) CANNOT HEAD or GET Project A's blob
        let (st, _, _) = send_raw(
            &state,
            Method::HEAD,
            &format!("/api/projects/sync-beta/assets/blobs/{large_sha}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _, _) = send_raw(
            &state,
            Method::GET,
            &format!("/api/projects/sync-beta/assets/blobs/{large_sha}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Upload the missing blob -> auto-links `pending_dataset`
        let (st, _, _) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{missing_sha}"),
            Some(&write_token),
            &[],
            Bytes::from_static(missing_blob_bytes),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, pending_dl) = send_raw(
            &state,
            Method::GET,
            &format!("/api/projects/sync-alpha/assets/blobs/{missing_sha}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(pending_dl.as_ref(), missing_blob_bytes);

        // 8. CLI bare `SimMockProjectEnvelope` sync/push with `?env_scope=server`
        // Verify local env `dev-local` is preserved, preset datasource is unharmed, AND stored secrets are intact!
        let (st, _, pull_srv_2) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-alpha/sync/pull?env_scope=server",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let mut cli_bare_envelope = pull_srv_2["project"].clone();
        cli_bare_envelope["project"]["description"] = json!("Updated via CLI bare envelope");

        let (st, _, cli_push_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push?env_scope=server",
            Some(&write_token),
            &[],
            Some(cli_bare_envelope),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(cli_push_res["ok"], true);
        assert_eq!(cli_push_res["missing_asset_blobs"], json!([]));

        // Verify `dev-local` was NOT deleted when pushing `?env_scope=server`
        let (st, _, local_still_here) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/sync-alpha/environments/{env_local_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(local_still_here["environment"]["slug"], "dev-local");

        // Verify `staging` environment secret ciphertext was preserved across sync pushes
        let (st, _, staging_after) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/sync-alpha/environments/{env_srv_1_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(staging_after["environment"]["has_secret"], true);
        assert_eq!(staging_after["environment"]["secret_keys"], json!(["API_KEY"]));

        // Verify `custom-redis` and `bank_api_token` still have their encrypted secrets in PostgreSQL
        let ds_ct: Option<String> = sqlx::query_scalar(
            "SELECT secrets_ciphertext FROM simmock_data_sources WHERE id = $1",
        )
        .bind(Uuid::parse_str(&custom_ds_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(ds_ct.as_deref().is_some_and(|s| s.starts_with("smenc:")));

        let bv_ct: Option<String> = sqlx::query_scalar(
            "SELECT secrets_ciphertext FROM simmock_bank_variables WHERE id = $1",
        )
        .bind(Uuid::parse_str(&secret_bv_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(bv_ct.as_deref().is_some_and(|s| s.starts_with("smenc:")));

        // Verify `managed_by_server` preset datasource was NEVER overwritten by tamper attempt
        let preset_row: (bool, String, String) = sqlx::query_as(
            "SELECT managed_by_server, host, database_name FROM simmock_data_sources WHERE project_id = $1 AND key = $2",
        )
        .bind(Uuid::parse_str(&proj_a_id).unwrap())
        .bind(&preset_ds_key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(preset_row.0);
        assert_eq!(preset_row.1, "<server-managed>");
        assert_eq!(preset_row.2, "<server-managed>");

        // Verify `simmock_sync_revisions` recorded revisions cleanly
        let rev_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_sync_revisions WHERE project_id = $1",
        )
        .bind(Uuid::parse_str(&proj_a_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(rev_count >= 7);

        // ====================================================================
        // 9. P1/P2/P3 Regressions
        // ====================================================================

        // 9a. Unauthenticated PUT /assets/blobs/{sha256} rejected 401 & invalid SHA rejected 400 before reading 32 MiB
        let (st, _, unauth_blob) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-alpha/assets/blobs/{large_sha}"),
            None,
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        let unauth_json: Value = serde_json::from_slice(&unauth_blob).unwrap();
        assert_eq!(unauth_json["error"]["code"], "server.auth_required");

        let (st, _, bad_sha_blob) = send_bytes(
            &state,
            Method::PUT,
            "/api/projects/sync-alpha/assets/blobs/not-a-sha",
            Some(member_jwt),
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let bad_sha_json: Value = serde_json::from_slice(&bad_sha_blob).unwrap();
        assert_eq!(bad_sha_json["error"]["code"], "server.validation_failed");

        // 9b. Live TCP chunked > 32 MiB rejected 413 via `handle_incoming_request`
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind tcp listener");
        let addr = listener.local_addr().unwrap();
        let tcp_state = state.clone();
        let server_task = tokio::spawn(async move {
            if let Ok((stream, peer)) = listener.accept().await {
                let io = hyper_util::rt::TokioIo::new(stream);
                let svc = hyper::service::service_fn(move |req| {
                    handle_incoming_request(tcp_state.clone(), Some(peer), req)
                });
                let _ = hyper_util::server::conn::auto::Builder::new(
                    hyper_util::rt::TokioExecutor::new(),
                )
                .serve_connection(io, svc)
                .await;
            }
        });

        let mut tcp_client = TcpStream::connect(addr).await.expect("connect tcp");
        let req_head = format!(
            "PUT /api/projects/sync-alpha/assets/blobs/{large_sha} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {member_jwt}\r\nTransfer-Encoding: chunked\r\n\r\n"
        );
        tcp_client.write_all(req_head.as_bytes()).await.unwrap();
        // Stream 33 MiB in 1 MiB chunks; server must abort with 413 as soon as > 32 MiB arrives
        let one_mib_chunk_hdr = format!("{:x}\r\n", 1024 * 1024);
        let one_mib_zeros = vec![b'A'; 1024 * 1024];
        for _ in 0..33 {
            if tcp_client.write_all(one_mib_chunk_hdr.as_bytes()).await.is_err() {
                break;
            }
            if tcp_client.write_all(&one_mib_zeros).await.is_err() {
                break;
            }
            if tcp_client.write_all(b"\r\n").await.is_err() {
                break;
            }
        }
        let _ = tcp_client.write_all(b"0\r\n\r\n").await;
        let _ = tcp_client.shutdown().await;
        let mut resp_buf = Vec::new();
        let _ = tcp_client.read_to_end(&mut resp_buf).await;
        let resp_text = String::from_utf8_lossy(&resp_buf);
        assert!(
            resp_text.starts_with("HTTP/1.1 413"),
            "expected HTTP 413 on >32 MiB chunked stream, got: {resp_text}"
        );
        let _ = server_task.await;

        // 9c. Cross-project CAS proof-of-possession:
        // Project A already uploaded `large_sha`. Project B pushes assets_manifest claiming `large_sha`.
        // Project B MUST get `missing_asset_blobs: [large_sha]` and 404 on HEAD/GET until Project B uploads bytes!
        let (st, _, beta_pull) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-beta/sync/pull",
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let mut beta_push = beta_pull["project"].clone();
        beta_push["assets_manifest"] = json!([
            {
                "asset_key": "stolen_probe",
                "kind": "dataset_csv",
                "relative_path": "datasets/stolen.csv",
                "sha256": large_sha,
                "size_bytes": 2 * 1024 * 1024,
                "mime_type": "text/csv"
            }
        ]);
        let (st, _, beta_push_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-beta/sync/push",
            Some(&super_jwt),
            &[],
            Some(beta_push),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(beta_push_res["missing_asset_blobs"], json!([large_sha]));

        let (st, _, _) = send_raw(
            &state,
            Method::HEAD,
            &format!("/api/projects/sync-beta/assets/blobs/{large_sha}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _, _) = send_raw(
            &state,
            Method::GET,
            &format!("/api/projects/sync-beta/assets/blobs/{large_sha}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Now Project B proves possession by PUTting the actual bytes -> HEAD & GET succeed
        let (st, _, _) = send_bytes(
            &state,
            Method::PUT,
            &format!("/api/projects/sync-beta/assets/blobs/{large_sha}"),
            Some(&super_jwt),
            &[],
            Bytes::from(large_blob.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, beta_dl) = send_raw(
            &state,
            Method::GET,
            &format!("/api/projects/sync-beta/assets/blobs/{large_sha}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(beta_dl.len(), 2 * 1024 * 1024);

        // 9d. P1: Re-encrypt `is_secret=true` bank variable when renamed & moved to `api` scope in `sync_push`
        let (st, _, pull_before_rename) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-alpha/sync/pull",
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let mut rename_bv_proj = pull_before_rename["project"].clone();
        rename_bv_proj["bank"]["variables"] = json!([
            {
                "key": "bank_api_token",
                "name": "renamed_bank_token",
                "scope": "api",
                "api_key": "http:GET:/env-probe",
                "value": null,
                "is_secret": true,
                "source": "manual"
            }
        ]);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(rename_bv_proj),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let proj_a_uuid = Uuid::parse_str(&proj_a_id).unwrap();
        let old_bv_uuid = Uuid::parse_str(&secret_bv_id).unwrap();
        let (new_bv_id, new_bv_ct): (Uuid, Option<String>) = sqlx::query_as(
            "SELECT id, secrets_ciphertext FROM simmock_bank_variables WHERE project_id = $1 AND key = 'bank_api_token'",
        )
        .bind(proj_a_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_ne!(new_bv_id, old_bv_uuid);
        let decrypted_new_bv = decrypt_bank_secret(
            TEST_MASTER_KEY,
            &bank_variable_aad(proj_a_uuid, new_bv_id),
            new_bv_ct.as_deref().unwrap(),
        )
        .expect("re-encrypted secret must decrypt cleanly with new row ID AAD");
        assert_eq!(decrypted_new_bv, "BankSecretToken!789");

        // 9e. P2: Normalized key matching (`"orders"` -> `"/orders"`, `"get"` -> `"GET"`) + `"base_hashes": {}` -> 409 Conflict
        let (st, _, pull_for_norm) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-alpha/sync/pull",
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let mut norm_conflict_proj = pull_for_norm["project"].clone();
        norm_conflict_proj["directories"] = json!(["orders"]);
        norm_conflict_proj["apis"][0]["directory_path"] = json!("orders");
        norm_conflict_proj["apis"][0]["method"] = json!("get");
        norm_conflict_proj["apis"][0]["name"] = json!("Normalized Conflict Name");

        let (st, _, norm_conflict_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": norm_conflict_proj,
                "base_hashes": {},
                "conflict_strategy": "fail"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(norm_conflict_res["error"]["code"], "server.sync_conflict");
        assert!(norm_conflict_res["conflict_count"].as_u64().unwrap() >= 1);

        // 9f. P2: Validation rejections in sync_push
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push?env_scope=local",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": pull_for_norm["project"],
                "include_local_envs": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": pull_for_norm["project"],
                "conflict_strategy": "remote"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Duplicate ds.key
        let mut dup_ds_proj = pull_for_norm["project"].clone();
        dup_ds_proj["bank"]["datasources"] = json!([
            { "key": "dup_ds", "name": "D1", "scope": "server", "managed_by_server": false, "db_type": "redis", "host": "127.0.0.1", "port": 6379, "database_name": "0", "username": "", "is_enabled": true },
            { "key": "dup_ds", "name": "D2", "scope": "server", "managed_by_server": false, "db_type": "redis", "host": "127.0.0.1", "port": 6379, "database_name": "0", "username": "", "is_enabled": true }
        ]);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(dup_ds_proj),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Non-`:memory:` SQLite datasource
        let mut bad_sqlite_proj = pull_for_norm["project"].clone();
        bad_sqlite_proj["bank"]["datasources"] = json!([
            { "key": "bad_sqlite", "name": "Bad SQLite", "scope": "server", "managed_by_server": false, "db_type": "sqlite", "host": "", "database_name": "/etc/passwd", "username": "", "is_enabled": true }
        ]);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(bad_sqlite_proj),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Duplicate bank variable `(scope, api_key, name)`
        let mut dup_bv_proj = pull_for_norm["project"].clone();
        dup_bv_proj["bank"]["variables"] = json!([
            { "key": "k1", "name": "same_name", "scope": "global", "value": "1", "is_secret": false, "source": "manual" },
            { "key": "k2", "name": "same_name", "scope": "global", "value": "2", "is_secret": false, "source": "manual" }
        ]);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(dup_bv_proj),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // `redis_command` > 64 chars
        let mut long_redis_proj = pull_for_norm["project"].clone();
        long_redis_proj["bank"]["operations"] = json!([
            { "key": "op_long", "name": "Long Redis", "op_type": "redis_cmd", "datasource_key": "custom-redis", "redis_command": "X".repeat(65), "redis_args": [], "timeout_ms": 1000, "is_write": false, "capture_rules": [] }
        ]);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(long_redis_proj),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // 9g. P2: Removing `custom-redis` clears `simmock_projects.default_datasource_id` to NULL
        sqlx::query("UPDATE simmock_projects SET default_datasource_id = $1 WHERE id = $2")
            .bind(Uuid::parse_str(&custom_ds_id).unwrap())
            .bind(proj_a_uuid)
            .execute(&pool)
            .await
            .unwrap();

        let mut remove_ds_proj = pull_for_norm["project"].clone();
        remove_ds_proj["bank"]["datasources"] = json!([]);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(remove_ds_proj),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let default_ds_after: Option<Uuid> = sqlx::query_scalar(
            "SELECT default_datasource_id FROM simmock_projects WHERE id = $1",
        )
        .bind(proj_a_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            default_ds_after.is_none(),
            "default_datasource_id must be cleared to NULL when datasource is removed by sync"
        );

        // 9h. P3: `PATCH /environments/{env_id}` secret_values, clear_secret_keys, and `is_secret: true -> false`
        let (st, _, patched_secret) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/sync-alpha/environments/{env_srv_1_id}"),
            Some(member_jwt),
            &[],
            Some(json!({
                "variables": [
                    { "key": "BASE_URL", "default_value": "https://staging.example.com", "is_secret": false },
                    { "key": "API_KEY", "default_value": null, "is_secret": true },
                    { "key": "EXTRA_SECRET", "default_value": null, "is_secret": true }
                ],
                "secret_values": { "EXTRA_SECRET": "extra-secret-val" },
                "clear_secret_keys": ["API_KEY"]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            patched_secret["environment"]["secret_keys"],
            json!(["EXTRA_SECRET"])
        );

        let (st, _, cleared_secret) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/sync-alpha/environments/{env_srv_1_id}"),
            Some(member_jwt),
            &[],
            Some(json!({
                "variables": [
                    { "key": "BASE_URL", "default_value": "https://staging.example.com", "is_secret": false },
                    { "key": "EXTRA_SECRET", "default_value": "now-non-secret", "is_secret": false }
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(cleared_secret["environment"]["has_secret"], false);
        assert_eq!(cleared_secret["environment"]["secret_keys"], json!([]));

        let env_ct_after: Option<String> = sqlx::query_scalar(
            "SELECT secrets_ciphertext FROM simmock_environments WHERE id = $1",
        )
        .bind(Uuid::parse_str(&env_srv_1_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            env_ct_after.is_none(),
            "secrets_ciphertext must be cleared when no secret variables remain"
        );

        // 9i. Final review P1/P2: Reject stale push when `pull_count > 0` (`base_hashes` or Desktop `plan`)
        let (st, _, pull_t0) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-alpha/sync/pull",
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let base_hashes_t0: BTreeMap<String, String> =
            serde_json::from_value(pull_t0["base_hashes"].clone()).unwrap();
        let client_env_t0: SimMockProjectEnvelope =
            serde_json::from_value(pull_t0["project"].clone()).unwrap();

        // Concurrent user B adds a new API on Server after T0 pull
        let (st, _, created_concurrent) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/apis",
            Some(member_jwt),
            &[],
            Some(json!({
                "name": "Concurrent Added API",
                "protocol": "http",
                "method": "GET",
                "path": "/concurrent-added",
                "status": "published"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let concurrent_api_id = created_concurrent["api"]["id"].as_str().unwrap().to_string();

        // Client A edits description locally and pushes with T0 `base_hashes` (`conflict_count == 0`, `pull_count >= 1`)
        let mut stale_push_proj = pull_t0["project"].clone();
        stale_push_proj["project"]["description"] = json!("Stale client edit before pulling concurrent API");
        let (st, _, stale_conflict_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": stale_push_proj,
                "base_hashes": base_hashes_t0,
                "conflict_strategy": "fail"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(stale_conflict_res["error"]["code"], "server.sync_conflict");
        assert!(stale_conflict_res["pull_count"].as_u64().unwrap() >= 1);

        // Concurrent API on server must remain intact
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/sync-alpha/apis/{concurrent_api_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Desktop-style `{ project, plan, include_local_envs }` push must also enforce CAS against concurrent server changes
        let mut desk_local_env = client_env_t0.clone();
        desk_local_env.environments.retain(|e| e.scope != simmock_protocol::EnvironmentScope::Local);
        desk_local_env.project.description = "Desktop local edit".to_string();
        let desk_plan_t0 = compute_project_sync_plan(
            &base_hashes_t0,
            &desk_local_env,
            &client_env_t0,
            false,
        )
        .unwrap();
        assert_eq!(desk_plan_t0.conflict_count, 0);
        assert_eq!(desk_plan_t0.pull_count, 0);

        let (st, _, desk_conflict) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": desk_local_env,
                "plan": desk_plan_t0,
                "include_local_envs": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(desk_conflict["error"]["code"], "server.sync_conflict");
        assert!(desk_conflict["pull_count"].as_u64().unwrap() >= 1);

        // Re-pull fresh snapshot, compute fresh plan, and push Desktop payload -> 200 OK
        let (st, _, pull_t1) = send_req(
            &state,
            Method::GET,
            "/api/projects/sync-alpha/sync/pull?env_scope=server",
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let fresh_base: BTreeMap<String, String> =
            serde_json::from_value(pull_t1["base_hashes"].clone()).unwrap();
        let server_env_t1: SimMockProjectEnvelope =
            serde_json::from_value(pull_t1["project"].clone()).unwrap();
        let mut desk_fresh = server_env_t1.clone();
        desk_fresh.project.description = "Desktop merged clean push".to_string();
        let fresh_plan =
            compute_project_sync_plan(&fresh_base, &desk_fresh, &server_env_t1, false).unwrap();
        let (st, _, desk_ok) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": desk_fresh,
                "plan": fresh_plan,
                "include_local_envs": false
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(desk_ok["synced"], true);

        // Malformed `plan` returns 400 validation_failed
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/sync-alpha/sync/push",
            Some(member_jwt),
            &[],
            Some(json!({
                "project": desk_fresh,
                "plan": "invalid-plan"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("E2E test task panicked");
}

#[tokio::test]
async fn load_reports_partitioned_archive_and_lossless_trends_e2e() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let pool = db.pool.clone();

    let handle = tokio::spawn(async move {
        // 1. Setup superadmin, member, viewer, two projects, and smp_ read/write tokens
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

        let mut user_tokens = HashMap::new();
        let mut user_ids = HashMap::new();
        for uname in ["alice_member", "bob_viewer"] {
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
        let member_jwt = &user_tokens["alice_member"];
        let viewer_jwt = &user_tokens["bob_viewer"];

        let (st, _, proj_a_res) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({
                "code": "load-alpha",
                "name": "Load Alpha"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let proj_a_id = Uuid::parse_str(proj_a_res["project"]["id"].as_str().unwrap()).unwrap();

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects",
            Some(&super_jwt),
            &[],
            Some(json!({
                "code": "load-beta",
                "name": "Load Beta"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);

        for (uname, role) in [("alice_member", "member"), ("bob_viewer", "viewer")] {
            let (st, _, _) = send_req(
                &state,
                Method::POST,
                "/api/projects/load-alpha/members",
                Some(&super_jwt),
                &[],
                Some(json!({
                    "user_id": user_ids[uname],
                    "role": role
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
        }

        let (st, _, read_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/tokens",
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "ci-read", "scopes": "read" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let read_token = read_tok_res["plaintext_token"].as_str().unwrap().to_string();

        let (st, _, write_tok_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/tokens",
            Some(&super_jwt),
            &[],
            Some(json!({ "name": "ci-write", "scopes": "write" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let write_token = write_tok_res["plaintext_token"].as_str().unwrap().to_string();

        // 2. Create Scenario + LoadPlan in `load-alpha`
        let (st, _, sc_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/scenarios",
            Some(member_jwt),
            &[],
            Some(json!({
                "scenario_key": "checkout-flow",
                "name": "Checkout Flow",
                "main_steps": []
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let scenario_id = sc_res["scenario"]["id"].as_str().unwrap().to_string();

        let (st, _, lp_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-plans",
            Some(member_jwt),
            &[],
            Some(json!({
                "plan_key": "peak-load",
                "name": "Peak Load Plan",
                "scenario_id": scenario_id,
                "target_env_slug": "staging",
                "profile": {
                    "mode": "fixed_vu",
                    "max_vus": 50,
                    "duration_sec": 60
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let plan_id = lp_res["load_plan"]["id"].as_str().unwrap().to_string();

        // 3. Construct two real HdrHistograms with skewed sample counts so lossless merged p99 != naive mean of p99s
        let mut hist_1 = new_latency_histogram();
        for _ in 0..980 {
            record_latency_us(&mut hist_1, 10_000); // 10ms
        }
        for _ in 0..20 {
            record_latency_us(&mut hist_1, 20_000); // 20ms
        }
        let b64_1 = encode_hdr_histogram_b64(&hist_1).expect("encode hist_1");
        let lat_1 = histogram_to_latency_summary(&hist_1);

        let mut hist_2 = new_latency_histogram();
        for _ in 0..50 {
            record_latency_us(&mut hist_2, 100_000); // 100ms
        }
        for _ in 0..50 {
            record_latency_us(&mut hist_2, 500_000); // 500ms
        }
        let b64_2 = encode_hdr_histogram_b64(&hist_2).expect("encode hist_2");
        let lat_2 = histogram_to_latency_summary(&hist_2);

        let report_1 = LoadReportEnvelope {
            format: LOAD_REPORT_FORMAT.to_string(),
            report_id: "rep-cli-001".to_string(),
            project_code: "load-alpha".to_string(),
            plan_id: "peak-load".to_string(),
            scenario_id: "checkout-flow".to_string(),
            source: LoadReportSource::Cli,
            started_at: "2026-12-01T10:00:00Z".to_string(),
            ended_at: "2026-12-01T10:01:00Z".to_string(),
            summary: LoadReportSummary {
                total_requests: 1000,
                success_requests: 995,
                failed_requests: 5,
                avg_rps: 16.67,
                peak_rps: 25.0,
                latency_ms: lat_1.clone(),
                error_breakdown: BTreeMap::from([("http_5xx".to_string(), 5)]),
            },
            sla_passed: true,
            sla_results: vec![SlaResultEntry {
                metric: "p99_ms".to_string(),
                operator: SlaOperator::Lte,
                threshold: 50.0,
                actual: lat_1.p99,
                passed: true,
            }],
            timeseries_1s: vec![LoadTimeseriesPoint {
                second: 1,
                rps: 16.67,
                active_vus: 10,
                errors: 0,
                p99_ms: lat_1.p99,
            }],
            hdr_histogram_b64: Some(b64_1.clone()),
        };

        // 4. Push Report 1 over a real TcpListener using RunnerHttpClient (exact `simmock-cli --push-server` wire format) + `smp_` write token
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind tcp listener");
        let addr = listener.local_addr().unwrap();
        let tcp_state = state.clone();
        let server_task = tokio::spawn(async move {
            if let Ok((stream, peer)) = listener.accept().await {
                let io = hyper_util::rt::TokioIo::new(stream);
                let svc = hyper::service::service_fn(move |req| {
                    handle_incoming_request(tcp_state.clone(), Some(peer), req)
                });
                let _ = hyper_util::server::conn::auto::Builder::new(
                    hyper_util::rt::TokioExecutor::new(),
                )
                .serve_connection(io, svc)
                .await;
            }
        });

        let cli_client = RunnerHttpClient::new(
            Arc::new(DesktopLocalPolicy::default()),
            OutboundCaller::RunnerStep,
        );
        let mut push_req = RunnerHttpRequest::new(
            "POST",
            format!("http://{addr}/api/projects/load-alpha/load-reports"),
        );
        push_req
            .headers
            .insert("content-type".to_string(), "application/json".to_string());
        push_req
            .headers
            .insert("authorization".to_string(), format!("Bearer {write_token}"));
        push_req.body = Some(serde_json::to_vec(&report_1).unwrap());

        let push_resp = cli_client
            .execute(push_req)
            .await
            .expect("RunnerHttpClient push over TCP");
        assert_eq!(push_resp.status, 201);
        let push_json_1: Value = serde_json::from_slice(&push_resp.body).unwrap();
        let report_1_id = push_json_1["load_report"]["id"].as_str().unwrap().to_string();
        assert_eq!(push_json_1["load_report"]["report_key"], "rep-cli-001");
        assert_eq!(push_json_1["load_report"]["plan_id"], plan_id);
        assert_eq!(push_json_1["load_report"]["plan_key"], "peak-load");
        assert_eq!(push_json_1["load_report"]["scenario_id"], scenario_id);
        assert_eq!(push_json_1["load_report"]["scenario_key"], "checkout-flow");
        assert_eq!(push_json_1["load_report"]["has_hdr_histogram"], true);
        assert!(push_json_1["load_report"]["created_by"].is_null());
        let _ = server_task.await;

        // 5. Push Report 2 (Desktop source, SLA failed, later timestamp) using JWT Member
        let report_2 = LoadReportEnvelope {
            format: LOAD_REPORT_FORMAT.to_string(),
            report_id: "rep-desktop-002".to_string(),
            project_code: "load-alpha".to_string(),
            plan_id: plan_id.clone(),
            scenario_id: scenario_id.clone(),
            source: LoadReportSource::Desktop,
            started_at: "2026-12-02T10:00:00Z".to_string(),
            ended_at: "2026-12-02T10:01:00Z".to_string(),
            summary: LoadReportSummary {
                total_requests: 100,
                success_requests: 80,
                failed_requests: 20,
                avg_rps: 1.67,
                peak_rps: 5.0,
                latency_ms: lat_2.clone(),
                error_breakdown: BTreeMap::from([("timeout".to_string(), 20)]),
            },
            sla_passed: false,
            sla_results: vec![SlaResultEntry {
                metric: "p99_ms".to_string(),
                operator: SlaOperator::Lte,
                threshold: 50.0,
                actual: lat_2.p99,
                passed: false,
            }],
            timeseries_1s: vec![LoadTimeseriesPoint {
                second: 1,
                rps: 1.67,
                active_vus: 5,
                errors: 1,
                p99_ms: lat_2.p99,
            }],
            hdr_histogram_b64: Some(b64_2.clone()),
        };

        let (st, _, push_json_2) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(serde_json::to_value(&report_2).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let report_2_id = push_json_2["load_report"]["id"].as_str().unwrap().to_string();
        assert_eq!(push_json_2["load_report"]["source"], "desktop");
        assert!(push_json_2["load_report"]["created_by"].is_string());

        // Ad-hoc report with unsynced local plan_id/scenario_id resolves cleanly to NULL
        let adhoc_report = LoadReportEnvelope {
            format: LOAD_REPORT_FORMAT.to_string(),
            report_id: "rep-adhoc-003".to_string(),
            project_code: "".to_string(),
            plan_id: "unsynced-local-plan".to_string(),
            scenario_id: "unsynced-local-scenario".to_string(),
            source: LoadReportSource::Worker,
            started_at: "2026-12-03T10:00:00Z".to_string(),
            ended_at: "2026-12-03T10:00:30Z".to_string(),
            summary: LoadReportSummary {
                total_requests: 10,
                success_requests: 10,
                failed_requests: 0,
                avg_rps: 1.0,
                peak_rps: 2.0,
                latency_ms: LatencySummaryMs {
                    min: 1.0,
                    avg: 2.0,
                    p50: 2.0,
                    p90: 3.0,
                    p95: 3.5,
                    p99: 4.0,
                    p999: 4.0,
                    max: 4.0,
                },
                error_breakdown: BTreeMap::new(),
            },
            sla_passed: true,
            sla_results: vec![],
            timeseries_1s: vec![],
            hdr_histogram_b64: None,
        };
        let (st, _, adhoc_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(serde_json::to_value(&adhoc_report).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        assert!(adhoc_res["load_report"]["plan_id"].is_null());
        assert!(adhoc_res["load_report"]["scenario_id"].is_null());
        assert_eq!(adhoc_res["load_report"]["has_hdr_histogram"], false);

        // 6. Verify current monthly partition exists in `pg_inherits`
        let expected_part_name = format!("simmock_load_reports_p{}", Utc::now().format("%Y%m"));
        let part_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pg_inherits WHERE inhparent = 'simmock_load_reports'::regclass AND inhrelid = to_regclass($1)",
        )
        .bind(&expected_part_name)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            part_count, 1,
            "expected monthly partition {expected_part_name} in pg_inherits"
        );

        // 7. Rejections
        let mut bad_format = serde_json::to_value(&report_1).unwrap();
        bad_format["format"] = json!("wrong-format");
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(bad_format),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let mut wrong_proj = serde_json::to_value(&report_1).unwrap();
        wrong_proj["project_code"] = json!("load-beta");
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(wrong_proj),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let mut bad_time = serde_json::to_value(&report_1).unwrap();
        bad_time["started_at"] = json!("2026-12-05T10:00:00Z");
        bad_time["ended_at"] = json!("2026-12-04T10:00:00Z");
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(bad_time),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let mut bad_counts = serde_json::to_value(&report_1).unwrap();
        bad_counts["summary"]["total_requests"] = json!(10);
        bad_counts["summary"]["success_requests"] = json!(8);
        bad_counts["summary"]["failed_requests"] = json!(5);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(bad_counts),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let mut bad_lat = serde_json::to_value(&report_1).unwrap();
        bad_lat["summary"]["latency_ms"]["min"] = json!(50.0);
        bad_lat["summary"]["latency_ms"]["max"] = json!(10.0);
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(bad_lat),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let mut corrupt_hdr = serde_json::to_value(&report_1).unwrap();
        corrupt_hdr["hdr_histogram_b64"] = json!("not-valid-base64!!!");
        let (st, _, corrupt_err) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(corrupt_hdr),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(corrupt_err["error"]["code"], "server.invalid_hdr_histogram");

        // Forged V2 payload_len = 0xFFFF_FFFF -> 400 without OOM
        let mut forged_v2 = Vec::with_capacity(40);
        forged_v2.extend_from_slice(&0x1c84_9313u32.to_be_bytes());
        forged_v2.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        forged_v2.extend_from_slice(&0u32.to_be_bytes());
        forged_v2.extend_from_slice(&3u32.to_be_bytes());
        forged_v2.extend_from_slice(&1u64.to_be_bytes());
        forged_v2.extend_from_slice(&3_600_000_000u64.to_be_bytes());
        forged_v2.extend_from_slice(&1.0f64.to_be_bytes());
        let forged_v2_b64 = BASE64_STANDARD.encode(&forged_v2);
        let mut forged_len_req = serde_json::to_value(&report_1).unwrap();
        forged_len_req["hdr_histogram_b64"] = json!(forged_v2_b64);
        let (st, _, forged_err) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(forged_len_req),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(forged_err["error"]["code"], "server.invalid_hdr_histogram");

        // Zlib bomb inflating > 2 MiB -> 400 without OOM
        let mut raw_bomb = Vec::with_capacity(4 + 3 * 1024 * 1024);
        raw_bomb.extend_from_slice(&0x1c84_9313u32.to_be_bytes());
        raw_bomb.resize(4 + 3 * 1024 * 1024, 0u8);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&raw_bomb).unwrap();
        let compressed_bomb = encoder.finish().unwrap();
        let mut bomb_envelope = Vec::with_capacity(8 + compressed_bomb.len());
        bomb_envelope.extend_from_slice(&0x1c84_9314u32.to_be_bytes());
        bomb_envelope.extend_from_slice(&(compressed_bomb.len() as u32).to_be_bytes());
        bomb_envelope.extend_from_slice(&compressed_bomb);
        let bomb_b64 = BASE64_STANDARD.encode(&bomb_envelope);
        assert!(bomb_b64.len() < 524_288);
        let mut bomb_req = serde_json::to_value(&report_1).unwrap();
        bomb_req["hdr_histogram_b64"] = json!(bomb_b64);
        let (st, _, bomb_err) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(bomb_req),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(bomb_err["error"]["code"], "server.invalid_hdr_histogram");

        // sigfig = 5 V2 header -> 400 without 49 MiB allocation
        let mut sigfig5_v2 = Vec::with_capacity(40);
        sigfig5_v2.extend_from_slice(&0x1c84_9313u32.to_be_bytes());
        sigfig5_v2.extend_from_slice(&0u32.to_be_bytes());
        sigfig5_v2.extend_from_slice(&0u32.to_be_bytes());
        sigfig5_v2.extend_from_slice(&5u32.to_be_bytes());
        sigfig5_v2.extend_from_slice(&1u64.to_be_bytes());
        sigfig5_v2.extend_from_slice(&3_600_000_000u64.to_be_bytes());
        sigfig5_v2.extend_from_slice(&1.0f64.to_be_bytes());
        let mut sigfig5_req = serde_json::to_value(&report_1).unwrap();
        sigfig5_req["hdr_histogram_b64"] = json!(BASE64_STANDARD.encode(&sigfig5_v2));
        let (st, _, sigfig5_err) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(sigfig5_req),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(sigfig5_err["error"]["code"], "server.invalid_hdr_histogram");

        // hdr_histogram_b64 > 524_288 chars -> 400
        let mut huge_b64_req = serde_json::to_value(&report_1).unwrap();
        huge_b64_req["hdr_histogram_b64"] = json!("A".repeat(524_289));
        let (st, _, huge_b64_err) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(huge_b64_req),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(huge_b64_err["error"]["code"], "server.invalid_hdr_histogram");

        // summary.error_breakdown u64 saturation + secret scrubbing
        let mut sat_report = adhoc_report.clone();
        sat_report.report_id = "rep-sat-scrub-004".to_string();
        sat_report.summary.error_breakdown = BTreeMap::from([
            ("Bearer tok_a".to_string(), u64::MAX),
            ("Bearer tok_b".to_string(), 1),
        ]);
        let (st, _, sat_res) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            Some(serde_json::to_value(&sat_report).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let sat_breakdown = &sat_res["load_report"]["summary"]["error_breakdown"];
        assert_eq!(sat_breakdown["Bearer [REDACTED]"], u64::MAX);
        assert!(sat_breakdown.get("Bearer tok_a").is_none());
        assert!(sat_breakdown.get("Bearer tok_b").is_none());

        // Viewer JWT and smp_ read token cannot push reports
        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(viewer_jwt),
            &[],
            Some(serde_json::to_value(&report_1).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports",
            Some(&read_token),
            &[],
            Some(serde_json::to_value(&report_1).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Method Not Allowed + Allow headers
        let (st, hdrs, _) = send_req(
            &state,
            Method::PUT,
            "/api/projects/load-alpha/load-reports",
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(hdrs.get(ALLOW).unwrap(), "GET, POST");

        let (st, hdrs, _) = send_req(
            &state,
            Method::POST,
            "/api/projects/load-alpha/load-reports/trends",
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(hdrs.get(ALLOW).unwrap(), "GET");

        let (st, hdrs, _) = send_req(
            &state,
            Method::PATCH,
            &format!("/api/projects/load-alpha/load-reports/{report_1_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(hdrs.get(ALLOW).unwrap(), "GET, DELETE");

        // 8. Query `GET /load-reports` filtering & lightweight DTO check
        let (st, _, list_by_plan) = send_req(
            &state,
            Method::GET,
            "/api/projects/load-alpha/load-reports?plan_id=peak-load",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(list_by_plan["total"], 2);
        let first_item = &list_by_plan["items"][0];
        assert!(first_item.get("timeseries_1s").is_none());
        assert!(first_item.get("hdr_histogram_b64").is_none());
        assert_eq!(first_item["has_hdr_histogram"], true);
        assert_eq!(first_item["plan_key"], "peak-load");

        let (st, _, list_cli) = send_req(
            &state,
            Method::GET,
            "/api/projects/load-alpha/load-reports?source=cli&sla_passed=true",
            Some(&read_token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(list_cli["total"], 1);
        assert_eq!(list_cli["items"][0]["id"], report_1_id);

        // Invalid filter enums rejected with 400
        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/projects/load-alpha/load-reports?source=bogus",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _, _) = send_req(
            &state,
            Method::GET,
            "/api/projects/load-alpha/load-reports?sla_passed=maybe",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // 9. `GET /load-reports/{id}` full detail & cross-project IDOR -> 404
        let (st, _, detail_res) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/load-alpha/load-reports/{report_1_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(detail_res["load_report"]["hdr_histogram_b64"], b64_1);
        assert_eq!(detail_res["load_report"]["timeseries_1s"].as_array().unwrap().len(), 1);

        let (st, _, _) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/load-beta/load-reports/{report_1_id}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // 10. `GET /load-reports/trends`: chronological order, pass_rate == 0.5, lossless merged_latency_ms
        let (st, _, trends_res) = send_req(
            &state,
            Method::GET,
            "/api/projects/load-alpha/load-reports/trends?plan_id=peak-load",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let points = trends_res["points"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0]["id"], report_1_id);
        assert_eq!(points[1]["id"], report_2_id);
        assert!(
            points[0]["started_at"].as_str().unwrap() < points[1]["started_at"].as_str().unwrap()
        );
        assert_eq!(trends_res["summary"]["total_reports"], 2);
        assert_eq!(trends_res["summary"]["passed_reports"], 1);
        assert!((trends_res["summary"]["pass_rate"].as_f64().unwrap() - 0.5).abs() < 1e-9);

        let expected_merged = histogram_to_latency_summary(
            &merge_hdr_histograms_b64(&[b64_1.as_str(), b64_2.as_str()]).unwrap(),
        );
        let actual_merged: LatencySummaryMs =
            serde_json::from_value(trends_res["summary"]["merged_latency_ms"].clone()).unwrap();
        assert_eq!(actual_merged, expected_merged);

        let naive_mean_p99 = (lat_1.p99 + lat_2.p99) / 2.0;
        assert!(
            (actual_merged.p99 - naive_mean_p99).abs() > 100.0,
            "merged p99 ({}) must be lossless HdrHistogram percentile, not naive mean ({})",
            actual_merged.p99,
            naive_mean_p99
        );

        // 10b. `trends` resilience when DB contains corrupted non-empty `hdr_histogram_b64` rows alongside valid rows
        let plan_uuid = Uuid::parse_str(&plan_id).unwrap();
        let sc_uuid = Uuid::parse_str(&scenario_id).unwrap();
        let corrupt_row_id_1 = sqlx::query_scalar::<_, Uuid>(
            r#"
            INSERT INTO simmock_load_reports (
                project_id, plan_id, scenario_id, report_key, source,
                started_at, ended_at, summary, sla_passed, sla_results,
                timeseries_1s, hdr_histogram_b64, created_at
            )
            VALUES (
                $1, $2, $3, 'rep-corrupt-db-row', 'cli',
                '2026-12-03T11:00:00Z'::timestamptz, '2026-12-03T11:01:00Z'::timestamptz,
                $4, true, '[]'::jsonb, '[]'::jsonb, 'not-valid-corrupted-b64!!!', NOW()
            )
            RETURNING id
            "#,
        )
        .bind(proj_a_id)
        .bind(plan_uuid)
        .bind(sc_uuid)
        .bind(serde_json::to_value(&adhoc_report.summary).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();

        let corrupt_row_id_2 = sqlx::query_scalar::<_, Uuid>(
            r#"
            INSERT INTO simmock_load_reports (
                project_id, plan_id, scenario_id, report_key, source,
                started_at, ended_at, summary, sla_passed, sla_results,
                timeseries_1s, hdr_histogram_b64, created_at
            )
            VALUES (
                $1, $2, $3, 'rep-forged-db-row', 'cli',
                '2026-12-03T12:00:00Z'::timestamptz, '2026-12-03T12:01:00Z'::timestamptz,
                $4, true, '[]'::jsonb, '[]'::jsonb, $5, NOW()
            )
            RETURNING id
            "#,
        )
        .bind(proj_a_id)
        .bind(plan_uuid)
        .bind(sc_uuid)
        .bind(serde_json::to_value(&adhoc_report.summary).unwrap())
        .bind(&forged_v2_b64)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Row 3: passes V2 header prevalidation (payload_len=2, sigfig=3) but has truncated varint bytes,
        // exercising the per-report fallback merge path in `get_load_report_trends`.
        let mut bad_varint_v2 = Vec::with_capacity(42);
        bad_varint_v2.extend_from_slice(&0x1c84_9313u32.to_be_bytes());
        bad_varint_v2.extend_from_slice(&2u32.to_be_bytes());
        bad_varint_v2.extend_from_slice(&0u32.to_be_bytes());
        bad_varint_v2.extend_from_slice(&3u32.to_be_bytes());
        bad_varint_v2.extend_from_slice(&1u64.to_be_bytes());
        bad_varint_v2.extend_from_slice(&3_600_000_000u64.to_be_bytes());
        bad_varint_v2.extend_from_slice(&1.0f64.to_be_bytes());
        bad_varint_v2.extend_from_slice(&[0x80, 0x80]);
        let bad_varint_b64 = BASE64_STANDARD.encode(&bad_varint_v2);

        let corrupt_row_id_3 = sqlx::query_scalar::<_, Uuid>(
            r#"
            INSERT INTO simmock_load_reports (
                project_id, plan_id, scenario_id, report_key, source,
                started_at, ended_at, summary, sla_passed, sla_results,
                timeseries_1s, hdr_histogram_b64, created_at
            )
            VALUES (
                $1, $2, $3, 'rep-bad-varint-db-row', 'cli',
                '2026-12-03T13:00:00Z'::timestamptz, '2026-12-03T13:01:00Z'::timestamptz,
                $4, true, '[]'::jsonb, '[]'::jsonb, $5, NOW()
            )
            RETURNING id
            "#,
        )
        .bind(proj_a_id)
        .bind(plan_uuid)
        .bind(sc_uuid)
        .bind(serde_json::to_value(&adhoc_report.summary).unwrap())
        .bind(&bad_varint_b64)
        .fetch_one(&pool)
        .await
        .unwrap();

        let (st, _, resilient_trends) = send_req(
            &state,
            Method::GET,
            "/api/projects/load-alpha/load-reports/trends?plan_id=peak-load",
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(resilient_trends["summary"]["total_reports"], 5);
        let resilient_merged: LatencySummaryMs =
            serde_json::from_value(resilient_trends["summary"]["merged_latency_ms"].clone())
                .unwrap();
        assert_eq!(resilient_merged, expected_merged);

        sqlx::query("DELETE FROM simmock_load_reports WHERE id IN ($1, $2, $3)")
            .bind(corrupt_row_id_1)
            .bind(corrupt_row_id_2)
            .bind(corrupt_row_id_3)
            .execute(&pool)
            .await
            .unwrap();

        // 11. `DELETE /load-reports/{id}`: rejected 403 for Member & smp_ write token, 200 for Admin + audit log
        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/load-alpha/load-reports/{report_1_id}"),
            Some(member_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _, _) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/load-alpha/load-reports/{report_1_id}"),
            Some(&write_token),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _, del_res) = send_req(
            &state,
            Method::DELETE,
            &format!("/api/projects/load-alpha/load-reports/{report_1_id}"),
            Some(&super_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(del_res["ok"], true);
        assert_eq!(del_res["deleted_load_report_id"], report_1_id);

        let (st, _, _) = send_req(
            &state,
            Method::GET,
            &format!("/api/projects/load-alpha/load-reports/{report_1_id}"),
            Some(viewer_jwt),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let audit_actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM simmock_audit_logs WHERE project_id = $1 AND target_type = 'load_report' ORDER BY created_at ASC",
        )
        .bind(proj_a_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(audit_actions.contains(&"load_report.create".to_string()));
        assert!(audit_actions.contains(&"load_report.delete".to_string()));
    });

    let res = handle.await;
    db.cleanup().await;
    res.expect("E2E test task panicked");
}
