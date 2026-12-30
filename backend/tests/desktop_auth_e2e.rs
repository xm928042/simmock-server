use std::net::SocketAddr;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use bytes::Bytes;
use chrono::{Duration, Utc};
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::Service;
use url::Url;
use uuid::Uuid;

use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::crypto;
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::logging::init_tracing;
use simmock_server::state::AppState;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "desktop-auth-e2e-jwt-secret-key-2026";
const TEST_MASTER_KEY: &str = "desktop-auth-e2e-master-enc-key-2026";

fn replace_db_name(base_url: &Url, db_name: &str) -> String {
    let mut u = base_url.clone();
    u.set_path(&format!("/{db_name}"));
    u.to_string()
}

fn s256_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

struct TempPgDb {
    admin_pool: PgPool,
    pool: PgPool,
    db_url: String,
    db_name: String,
}

impl TempPgDb {
    async fn create() -> Self {
        let base_url_str = std::env::var("DATABASE_URL")
            .ok()
            .or_else(|| std::env::var("SIMMOCK_TEST_DB_URL").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_TEST_DB_URL.to_string());
        let base_url = validate_postgres_url(&base_url_str).expect("valid PostgreSQL test URL");

        let admin_pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&base_url_str)
            .await
            .expect("connect to base PostgreSQL test database");

        let suffix = Uuid::new_v4().simple().to_string();
        let db_name = format!("simmock_dauth_{}", &suffix[..12]);

        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&admin_pool)
            .await
            .expect("create temp database");

        let db_url = replace_db_name(&base_url, &db_name);
        let pool = match PgPoolOptions::new().max_connections(16).connect(&db_url).await {
            Ok(pool) => pool,
            Err(err) => {
                let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
                    .execute(&admin_pool)
                    .await;
                panic!("connect to temp database failed: {err}");
            }
        };

        if let Err(err) = run_migrations(&pool).await {
            pool.close().await;
            let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
                .execute(&admin_pool)
                .await;
            panic!("run migrations failed: {err}");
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
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    let payload_bytes = match body {
        Some(v) => {
            builder = builder.header(CONTENT_TYPE, "application/json");
            Bytes::from(serde_json::to_vec(&v).expect("serialize json"))
        }
        None => Bytes::new(),
    };

    let req = builder
        .body(Full::new(payload_bytes))
        .expect("build HTTP request");
    let mut svc = SimMockHttpService::with_peer_addr(
        state.clone(),
        Some(SocketAddr::from(([127, 0, 0, 1], 45678))),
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
    let json_val: Value = serde_json::from_slice(&raw_bytes).unwrap_or_else(|_| {
        panic!(
            "non-JSON response ({status}): {}",
            String::from_utf8_lossy(&raw_bytes)
        )
    });
    (status, json_val)
}

async fn setup_admin_and_member(state: &AppState) -> (String, String, String, String, String) {
    let (status, setup_body) = send_req(
        state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({
            "username": "admin_root",
            "password": "StrongAdminPassword!1",
            "display_name": "Root Admin"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "setup failed: {setup_body}");
    let admin_jwt = setup_body["access_token"].as_str().unwrap().to_string();

    let (status, create_member) = send_req(
        state,
        Method::POST,
        "/api/users",
        Some(&admin_jwt),
        Some(json!({
            "username": "alice_dev",
            "password": "StrongAlicePassword!1",
            "display_name": "Alice"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create member: {create_member}");
    let member_id = create_member["user"]["id"].as_str().unwrap().to_string();

    let (status, login_member) = send_req(
        state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({
            "username": "alice_dev",
            "password": "StrongAlicePassword!1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login member: {login_member}");
    let member_jwt = login_member["access_token"].as_str().unwrap().to_string();

    let (status, proj) = send_req(
        state,
        Method::POST,
        "/api/projects",
        Some(&admin_jwt),
        Some(json!({
            "code": "demo-proj",
            "name": "Demo Project"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create project: {proj}");
    let project_id = proj["project"]["id"].as_str().unwrap().to_string();

    let (status, add_mem) = send_req(
        state,
        Method::POST,
        &format!("/api/projects/{project_id}/members"),
        Some(&admin_jwt),
        Some(json!({
            "user_id": member_id,
            "role": "member"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "add member: {add_mem}");

    (admin_jwt, member_jwt, member_id, project_id, "demo-proj".to_string())
}

async fn assert_audit_logs_clean(pool: &PgPool, forbidden_secrets: &[&str]) {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT action, detail::text FROM simmock_audit_logs",
    )
    .fetch_all(pool)
    .await
    .expect("query audit logs");

    for (action, detail_text) in rows {
        for secret in forbidden_secrets {
            assert!(
                !detail_text.contains(secret),
                "audit log `{action}` leaked secret `{secret}` in detail: {detail_text}"
            );
        }
    }
}

#[tokio::test]
async fn pkce_round_trip_and_principal_boundaries() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let (admin_jwt, member_jwt, _member_id, project_id, _project_code) =
        setup_admin_and_member(&state).await;

    // Issue a project token (`smp_`) to verify it is blocked on user-only endpoints.
    let (status, smp_body) = send_req(
        &state,
        Method::POST,
        &format!("/api/projects/{project_id}/tokens"),
        Some(&admin_jwt),
        Some(json!({
            "name": "ci-write",
            "scopes": "write"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create smp_: {smp_body}");
    let smp_token = smp_body["plaintext_token"].as_str().unwrap().to_string();
    let smp_token_id = smp_body["token"]["id"].as_str().unwrap().to_string();
    assert!(smp_token.starts_with("smp_"));

    // 1. Valid IPv4 loopback PKCE authorize (30d TTL) -> exchange (attempting 365d override must be ignored).
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = s256_challenge(verifier);
    let redirect_uri = "http://127.0.0.1:43123/callback";
    let (status, auth_body) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(&member_jwt),
        Some(json!({
            "redirect_uri": redirect_uri,
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "opaque-state-123",
            "token_name": "MengDeck MacBook",
            "expires_in_days": 30
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "authorize failed: {auth_body}");
    let auth_code = auth_body["code"].as_str().unwrap().to_string();
    let redirect_url = auth_body["redirect_url"].as_str().unwrap().to_string();
    let parsed_redirect = Url::parse(&redirect_url).expect("valid redirect_url");
    assert_eq!(parsed_redirect.host_str(), Some("127.0.0.1"));
    assert_eq!(parsed_redirect.port(), Some(43123));
    assert_eq!(parsed_redirect.path(), "/callback");
    assert_eq!(
        parsed_redirect
            .query_pairs()
            .find(|(k, _)| k == "code")
            .map(|(_, v)| v.into_owned())
            .as_deref(),
        Some(auth_code.as_str())
    );
    assert_eq!(
        parsed_redirect
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .as_deref(),
        Some("opaque-state-123")
    );

    // Ensure auth_code is stored strictly hashed and persists token_ttl_days = 30.
    let (stored_code_hash, stored_ttl_days): (String, i32) =
        sqlx::query_as("SELECT code_hash, token_ttl_days FROM simmock_desktop_auth_codes LIMIT 1")
            .fetch_one(&db.pool)
            .await
            .expect("fetch stored code_hash");
    assert_ne!(stored_code_hash, auth_code);
    assert_eq!(stored_code_hash, crypto::hash_token_sha256(&auth_code));
    assert_eq!(stored_ttl_days, 30);

    // Exchange anonymously with PKCE verifier; client-supplied expires_in_days: 365 must NOT override 30d.
    let before_exchange = Utc::now();
    let (status, ex_body) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": auth_code,
            "code_verifier": verifier,
            "redirect_uri": redirect_uri,
            "expires_in_days": 365
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "exchange failed: {ex_body}");
    let smu_token = ex_body["token"].as_str().unwrap().to_string();
    let token_id = ex_body["token_id"].as_str().unwrap().to_string();
    let token_prefix = ex_body["token_prefix"].as_str().unwrap().to_string();
    assert!(smu_token.starts_with("smu_"));
    assert!(smu_token.starts_with(&token_prefix));
    let issued_exp: chrono::DateTime<Utc> = ex_body["expires_at"]
        .as_str()
        .unwrap()
        .parse()
        .expect("RFC3339 expires_at");
    let delta_secs = (issued_exp - before_exchange).num_seconds();
    assert!(
        (29 * 86_400..=31 * 86_400).contains(&delta_secs),
        "expected ~30d TTL from authorize (not 365d override), got {delta_secs}s"
    );
    assert_eq!(ex_body["user"]["username"], "alice_dev");

    // Ensure smu_ token is stored strictly hashed.
    let (stored_token_hash,): (String,) =
        sqlx::query_as("SELECT token_hash FROM simmock_user_tokens WHERE id = $1")
            .bind(Uuid::parse_str(&token_id).unwrap())
            .fetch_one(&db.pool)
            .await
            .expect("fetch stored token_hash");
    assert_ne!(stored_token_hash, smu_token);
    assert_eq!(stored_token_hash, crypto::hash_token_sha256(&smu_token));

    // 2. IPv6 loopback redirect_uri is accepted.
    let (status, v6_body) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(&admin_jwt),
        Some(json!({
            "redirect_uri": "http://[::1]:43124/callback",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "ipv6-state",
            "token_name": "Admin Desktop"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "ipv6 authorize failed: {v6_body}");
    let admin_code = v6_body["code"].as_str().unwrap().to_string();
    let (status, admin_ex) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": admin_code,
            "code_verifier": verifier,
            "redirect_uri": "http://[::1]:43124/callback"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "ipv6 exchange failed: {admin_ex}");
    let admin_smu = admin_ex["token"].as_str().unwrap().to_string();

    // 3. `smu_` works on /api/auth/me, GET /api/projects, POST /api/projects.
    let (status, me_body) = send_req(&state, Method::GET, "/api/auth/me", Some(&smu_token), None).await;
    assert_eq!(status, StatusCode::OK, "smu_ /api/auth/me failed: {me_body}");
    assert_eq!(me_body["user"]["username"], "alice_dev");

    // Verify last_used_at was populated after use.
    let last_used: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT last_used_at FROM simmock_user_tokens WHERE id = $1")
            .bind(Uuid::parse_str(&token_id).unwrap())
            .fetch_one(&db.pool)
            .await
            .expect("fetch last_used_at");
    assert!(last_used.is_some(), "expected last_used_at to be updated");

    let (status, list_proj) =
        send_req(&state, Method::GET, "/api/projects", Some(&smu_token), None).await;
    assert_eq!(status, StatusCode::OK, "smu_ GET /api/projects: {list_proj}");
    assert_eq!(list_proj["total"].as_i64().unwrap(), 1);

    let (status, new_proj) = send_req(
        &state,
        Method::POST,
        "/api/projects",
        Some(&smu_token),
        Some(json!({ "code": "alice-local", "name": "Alice Local" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "smu_ POST /api/projects: {new_proj}");

    // 4. `smu_` MUST be blocked (403) on token mgmt, password change, desktop/authorize, logout, and super_admin system settings.
    for (method, path, body) in [
        (Method::GET, "/api/auth/tokens".to_string(), None),
        (
            Method::POST,
            "/api/auth/tokens".to_string(),
            Some(json!({ "name": "nested" })),
        ),
        (
            Method::DELETE,
            format!("/api/auth/tokens/{token_id}"),
            None,
        ),
        (
            Method::POST,
            "/api/auth/change-password".to_string(),
            Some(json!({
                "old_password": "StrongAlicePassword!1",
                "new_password": "NewAlicePassword!2"
            })),
        ),
        (
            Method::POST,
            "/api/auth/desktop/authorize".to_string(),
            Some(json!({
                "redirect_uri": redirect_uri,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "state": "s2"
            })),
        ),
        (Method::POST, "/api/auth/logout".to_string(), None),
        (
            Method::PATCH,
            "/api/auth/me".to_string(),
            Some(json!({ "display_name": "Nope" })),
        ),
    ] {
        let (st, b) = send_req(&state, method.clone(), &path, Some(&smu_token), body).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "smu_ should get 403 on {method} {path}: {b}");
    }

    for (method, path, body) in [
        (Method::GET, "/api/system/settings".to_string(), None),
        (
            Method::PUT,
            "/api/system/settings/single_session".to_string(),
            Some(json!({ "value": "true" })),
        ),
        (Method::GET, "/api/admin/storage-credentials".to_string(), None),
        (Method::GET, "/api/users".to_string(), None),
        (Method::GET, "/api/ai/providers".to_string(), None),
        (
            Method::POST,
            "/api/ai/providers".to_string(),
            Some(json!({ "name": "blocked-by-smu" })),
        ),
        (Method::GET, "/api/ai/usage?all=true".to_string(), None),
        (
            Method::GET,
            format!("/api/projects/{project_id}/tokens"),
            None,
        ),
        (
            Method::POST,
            format!("/api/projects/{project_id}/tokens"),
            Some(json!({ "name": "mint-from-smu", "scopes": "write" })),
        ),
        (
            Method::DELETE,
            format!("/api/projects/{project_id}/tokens/{smp_token_id}"),
            None,
        ),
    ] {
        let (st, b) = send_req(&state, method.clone(), &path, Some(&admin_smu), body).await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "super_admin smu_ should get 403 on {method} {path}: {b}"
        );
    }

    // Confirm super_admin JWT still succeeds on /api/ai/usage?all=true and project tokens list.
    let (st, _) = send_req(
        &state,
        Method::GET,
        "/api/ai/usage?all=true",
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(
        &state,
        Method::GET,
        &format!("/api/projects/{project_id}/tokens"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5. `smp_` MUST be blocked (403) on /api/projects list/create and /api/auth/* management.
    for (method, path, body) in [
        (Method::GET, "/api/projects".to_string(), None),
        (
            Method::POST,
            "/api/projects".to_string(),
            Some(json!({ "code": "smp-denied", "name": "Nope" })),
        ),
        (Method::GET, "/api/auth/me".to_string(), None),
        (Method::GET, "/api/auth/tokens".to_string(), None),
        (
            Method::POST,
            "/api/auth/tokens".to_string(),
            Some(json!({ "name": "nope" })),
        ),
        (
            Method::DELETE,
            format!("/api/auth/tokens/{token_id}"),
            None,
        ),
        (
            Method::POST,
            "/api/auth/desktop/authorize".to_string(),
            Some(json!({
                "redirect_uri": redirect_uri,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "state": "s3"
            })),
        ),
        (
            Method::POST,
            "/api/auth/change-password".to_string(),
            Some(json!({
                "old_password": "StrongAdminPassword!1",
                "new_password": "NewAdminPassword!2"
            })),
        ),
    ] {
        let (st, b) = send_req(&state, method.clone(), &path, Some(&smp_token), body).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "smp_ should get 403 on {method} {path}: {b}");
    }

    for action in ["auth.desktop_authorize", "auth.desktop_exchange"] {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM simmock_audit_logs WHERE action = $1")
                .bind(action)
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert!(count > 0, "expected audit log action `{action}`");
    }

    assert_audit_logs_clean(&db.pool, &[&smu_token, &admin_smu, &auth_code, &admin_code, verifier])
        .await;
    db.cleanup().await;
}

#[tokio::test]
async fn authorize_rejects_non_loopback_and_malformed_redirect_uris_with_audit() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let (_admin_jwt, member_jwt, _member_id, _project_id, _project_code) =
        setup_admin_and_member(&state).await;

    let challenge = s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");

    // Unauthenticated -> 401
    let (status, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        None,
        Some(json!({
            "redirect_uri": "http://127.0.0.1:43123/callback",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "st"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let bad_uris = [
        "https://evil.example/cb",
        "https://127.0.0.1:9000/callback",
        "http://127.0.0.1.evil.com/callback",
        "http://127.0.0.1.evil.com:9000/callback",
        "http://localhost:9000/callback",
        "mengdeck://callback",
        "http://user:pass@127.0.0.1:9000/callback",
        "http://@127.0.0.1:9000/callback",
        "http://[::ffff:127.0.0.1]:9000/callback",
        "http://127.0.0.1:9000/other",
        "http://127.0.0.1:9000/callback/",
        "http://127.0.0.1/callback",
        "http://127.0.0.1:0/callback",
        "http://127.0.0.1:9000/callback?extra=1",
        "http://127.0.0.1:9000/callback#frag",
        "http://127.0.0.2:9000/callback",
    ];

    for bad_uri in bad_uris {
        let (status, body) = send_req(
            &state,
            Method::POST,
            "/api/auth/desktop/authorize",
            Some(&member_jwt),
            Some(json!({
                "redirect_uri": bad_uri,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "state": "st-bad"
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "expected 400 for redirect_uri `{bad_uri}`, got {status}: {body}"
        );
    }

    let code_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM simmock_desktop_auth_codes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(code_count, 0, "no auth codes should be stored on invalid URIs");

    let failed_audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_audit_logs WHERE action = 'auth.desktop_authorize' AND detail->>'outcome' = 'failed'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(failed_audits, bad_uris.len() as i64);

    // Reject non-S256 method, bad challenge, empty state, and out-of-range TTL.
    for payload in [
        json!({
            "redirect_uri": "http://127.0.0.1:9000/callback",
            "code_challenge": challenge,
            "code_challenge_method": "plain",
            "state": "ok"
        }),
        json!({
            "redirect_uri": "http://127.0.0.1:9000/callback",
            "code_challenge": "too-short",
            "code_challenge_method": "S256",
            "state": "ok"
        }),
        json!({
            "redirect_uri": "http://127.0.0.1:9000/callback",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "   "
        }),
        json!({
            "redirect_uri": "http://127.0.0.1:9000/callback",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "ok",
            "expires_in_days": 0
        }),
        json!({
            "redirect_uri": "http://127.0.0.1:9000/callback",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "ok",
            "expires_in_days": 366
        }),
    ] {
        let (st, b) = send_req(
            &state,
            Method::POST,
            "/api/auth/desktop/authorize",
            Some(&member_jwt),
            Some(payload.clone()),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for {payload}: {b}");
    }

    db.cleanup().await;
}

#[tokio::test]
async fn exchange_rejects_wrong_verifier_expired_and_concurrent_replay() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let (_admin_jwt, member_jwt, _member_id, _project_id, _project_code) =
        setup_admin_and_member(&state).await;

    let verifier = "abcDEF1234567890_abcDEF1234567890-abcDEF123456";
    let wrong_verifier = "zzzDEF1234567890_abcDEF1234567890-abcDEF123456";
    let challenge = s256_challenge(verifier);
    let redirect_uri = "http://127.0.0.1:45555/callback";

    // Issue code 1: wrong verifier, mismatched redirect_uri, then concurrent double-exchange.
    let (st, b1) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(&member_jwt),
        Some(json!({
            "redirect_uri": redirect_uri,
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "race-state"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "authorize 1: {b1}");
    let code1 = b1["code"].as_str().unwrap().to_string();

    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": code1,
            "code_verifier": wrong_verifier,
            "redirect_uri": redirect_uri
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "wrong verifier must 401");

    // Missing, empty, or whitespace redirect_uri must be rejected with 400 without consuming code1.
    for (label, payload) in [
        (
            "missing redirect_uri",
            json!({
                "code": code1,
                "code_verifier": verifier
            }),
        ),
        (
            "empty redirect_uri",
            json!({
                "code": code1,
                "code_verifier": verifier,
                "redirect_uri": ""
            }),
        ),
        (
            "whitespace redirect_uri",
            json!({
                "code": code1,
                "code_verifier": verifier,
                "redirect_uri": "   "
            }),
        ),
    ] {
        let (st, body) = send_req(
            &state,
            Method::POST,
            "/api/auth/desktop/exchange",
            None,
            Some(payload),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{label} must 400: {body}");
    }

    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": code1,
            "code_verifier": verifier,
            "redirect_uri": "http://127.0.0.1:49999/callback"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "mismatched redirect_uri must 401");

    // Concurrent replay race: exactly ONE succeeds (200) and the other gets 401.
    let (r1, r2) = tokio::join!(
        send_req(
            &state,
            Method::POST,
            "/api/auth/desktop/exchange",
            None,
            Some(json!({
                "code": code1,
                "code_verifier": verifier,
                "redirect_uri": redirect_uri
            })),
        ),
        send_req(
            &state,
            Method::POST,
            "/api/auth/desktop/exchange",
            None,
            Some(json!({
                "code": code1,
                "code_verifier": verifier,
                "redirect_uri": redirect_uri
            })),
        )
    );
    let mut statuses = vec![r1.0, r2.0];
    statuses.sort_by_key(|s| s.as_u16());
    assert_eq!(
        statuses,
        vec![StatusCode::OK, StatusCode::UNAUTHORIZED],
        "concurrent exchange must allow exactly one winner"
    );

    // Sequential replay -> 401.
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": code1,
            "code_verifier": verifier,
            "redirect_uri": redirect_uri
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "replay must 401");

    // Issue code 2 and expire it in DB -> 401.
    let (st, b2) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(&member_jwt),
        Some(json!({
            "redirect_uri": redirect_uri,
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "exp-state"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let code2 = b2["code"].as_str().unwrap().to_string();

    sqlx::query(
        "UPDATE simmock_desktop_auth_codes SET expires_at = NOW() - INTERVAL '1 second' WHERE code_hash = $1",
    )
    .bind(crypto::hash_token_sha256(&code2))
    .execute(&db.pool)
    .await
    .unwrap();

    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": code2,
            "code_verifier": verifier,
            "redirect_uri": redirect_uri
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "expired code must 401");

    // Bogus code -> 401.
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": "nonexistent_code_12345",
            "code_verifier": verifier,
            "redirect_uri": redirect_uri
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test]
async fn desktop_login_preserves_browser_jwt_under_single_session_and_blocks_must_change_password() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let (admin_jwt, member_jwt, member_id, _project_id, _project_code) =
        setup_admin_and_member(&state).await;

    // Enable single_session.
    let (st, sb) = send_req(
        &state,
        Method::PUT,
        "/api/system/settings/single_session",
        Some(&admin_jwt),
        Some(json!({ "value": "true" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "enable single_session: {sb}");

    let tv_before: i32 =
        sqlx::query_scalar("SELECT token_version FROM simmock_users WHERE id = $1")
            .bind(Uuid::parse_str(&member_id).unwrap())
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // Desktop password login issues smu_ without bumping token_version.
    let (st, dl_body) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/login",
        None,
        Some(json!({
            "username": "alice_dev",
            "password": "StrongAlicePassword!1",
            "token_name": "MengDeck Win11"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "desktop/login failed: {dl_body}");
    let smu = dl_body["token"].as_str().unwrap().to_string();
    assert!(smu.starts_with("smu_"));

    let tv_after: i32 =
        sqlx::query_scalar("SELECT token_version FROM simmock_users WHERE id = $1")
            .bind(Uuid::parse_str(&member_id).unwrap())
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(tv_after, tv_before, "desktop/login must NOT bump token_version");

    // Browser JWT remains valid!
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&member_jwt), None).await;
    assert_eq!(st, StatusCode::OK, "browser JWT must remain valid under single_session");

    // Desktop smu_ works!
    let (st, _) = send_req(&state, Method::GET, "/api/projects", Some(&smu), None).await;
    assert_eq!(st, StatusCode::OK);

    // Wrong password -> 401.
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/login",
        None,
        Some(json!({
            "username": "alice_dev",
            "password": "WrongPassword!9"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // User with must_change_password = true -> 403 auth.password_change_required.
    let (st, mcp_user) = send_req(
        &state,
        Method::POST,
        "/api/users",
        Some(&admin_jwt),
        Some(json!({
            "username": "carol_mcp",
            "password": "TempCarolPassword!1",
            "must_change_password": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create carol: {mcp_user}");
    let carol_id = mcp_user["user"]["id"].as_str().unwrap().to_string();

    let (st, err_body) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/login",
        None,
        Some(json!({
            "username": "carol_mcp",
            "password": "TempCarolPassword!1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "must_change_password must 403: {err_body}");
    assert_eq!(err_body["error"]["code"], "auth.password_change_required");

    // Even if Carol logs in on browser, authorize and token create are blocked.
    let (st, carol_login) = send_req(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({
            "username": "carol_mcp",
            "password": "TempCarolPassword!1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let carol_jwt = carol_login["access_token"].as_str().unwrap();

    let (st, b) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(carol_jwt),
        Some(json!({ "name": "blocked" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(b["error"]["code"], "auth.password_change_required");

    let (st, b) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(carol_jwt),
        Some(json!({
            "redirect_uri": "http://127.0.0.1:43123/callback",
            "code_challenge": s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "code_challenge_method": "S256",
            "state": "carol"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(b["error"]["code"], "auth.password_change_required");

    // Flipping must_change_password = true on an existing user immediately rejects their smu_ with 401.
    sqlx::query("UPDATE simmock_users SET must_change_password = TRUE WHERE id = $1")
        .bind(Uuid::parse_str(&member_id).unwrap())
        .execute(&db.pool)
        .await
        .unwrap();
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&smu), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Silence unused var warning if carol_id isn't needed elsewhere.
    assert!(!carol_id.is_empty());
    let login_audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_audit_logs WHERE action = 'auth.desktop_login'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(login_audit_count > 0, "expected audit log action `auth.desktop_login`");
    assert_audit_logs_clean(&db.pool, &[&smu, "StrongAlicePassword!1", "TempCarolPassword!1"]).await;
    db.cleanup().await;
}

#[tokio::test]
async fn user_token_crud_and_revocation_on_password_change_reset_and_disable() {
    init_tracing();
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let (admin_jwt, mut member_jwt, member_id, _project_id, _project_code) =
        setup_admin_and_member(&state).await;
    let member_uuid = Uuid::parse_str(&member_id).unwrap();

    // Create a named smu_ token via POST /api/auth/tokens.
    let (st, created) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(&member_jwt),
        Some(json!({ "name": "CI Token", "expires_in_days": 30 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create user token: {created}");
    let tok1 = created["token"].as_str().unwrap().to_string();
    let tok1_id = created["token_id"].as_str().unwrap().to_string();
    assert!(tok1.starts_with("smu_"));

    // List tokens: must NOT expose plaintext or token_hash.
    let (st, list_body) =
        send_req(&state, Method::GET, "/api/auth/tokens", Some(&member_jwt), None).await;
    assert_eq!(st, StatusCode::OK, "list user tokens: {list_body}");
    let items = list_body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["status"], "active");
    assert!(items[0].get("token_hash").is_none());
    assert!(!list_body.to_string().contains(&tok1));

    // Another user (admin) cannot delete member's personal token -> 404.
    let (st, _) = send_req(
        &state,
        Method::DELETE,
        &format!("/api/auth/tokens/{tok1_id}"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Owner revokes token -> 200, immediate 401 on use, second delete -> 404.
    let (st, _) = send_req(
        &state,
        Method::DELETE,
        &format!("/api/auth/tokens/{tok1_id}"),
        Some(&member_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok1), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = send_req(
        &state,
        Method::DELETE,
        &format!("/api/auth/tokens/{tok1_id}"),
        Some(&member_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Expired token -> 401 and status "expired".
    let (st, exp_created) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(&member_jwt),
        Some(json!({ "name": "Soon Expired" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let exp_tok = exp_created["token"].as_str().unwrap().to_string();
    let exp_id = Uuid::parse_str(exp_created["token_id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE simmock_user_tokens SET expires_at = $1 WHERE id = $2")
        .bind(Utc::now() - Duration::seconds(5))
        .bind(exp_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&exp_tok), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, list_body) =
        send_req(&state, Method::GET, "/api/auth/tokens", Some(&member_jwt), None).await;
    assert_eq!(st, StatusCode::OK);
    let exp_item = list_body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == exp_id.to_string())
        .unwrap();
    assert_eq!(exp_item["status"], "expired");

    // Password change invalidates existing smu_ AND unconsumed auth codes.
    let (st, c2) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(&member_jwt),
        Some(json!({ "name": "Before PW Change" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tok2 = c2["token"].as_str().unwrap().to_string();
    let tok2_id = Uuid::parse_str(c2["token_id"].as_str().unwrap()).unwrap();

    let verifier_pw = "verifier-before-pw-change-01234567890123456789";
    let (st, pre_pw_auth) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(&member_jwt),
        Some(json!({
            "redirect_uri": "http://127.0.0.1:43123/callback",
            "code_challenge": s256_challenge(verifier_pw),
            "code_challenge_method": "S256",
            "state": "pre-pw"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pre_pw_code = pre_pw_auth["code"].as_str().unwrap().to_string();

    let (st, pw_body) = send_req(
        &state,
        Method::POST,
        "/api/auth/change-password",
        Some(&member_jwt),
        Some(json!({
            "old_password": "StrongAlicePassword!1",
            "new_password": "NewAlicePassword!2"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "change-password: {pw_body}");
    member_jwt = pw_body["access_token"].as_str().unwrap().to_string();

    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok2), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": pre_pw_code,
            "code_verifier": verifier_pw,
            "redirect_uri": "http://127.0.0.1:43123/callback"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "pre-password-change auth code must be invalidated");
    let tok2_revoked: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM simmock_user_tokens WHERE id = $1")
            .bind(tok2_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(tok2_revoked.is_some());

    // Admin password reset invalidates existing smu_.
    let (st, c3) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(&member_jwt),
        Some(json!({ "name": "Before Admin Reset" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tok3 = c3["token"].as_str().unwrap().to_string();
    let (st, _) = send_req(
        &state,
        Method::PATCH,
        &format!("/api/users/{member_uuid}"),
        Some(&admin_jwt),
        Some(json!({ "password": "AdminResetPassword!3" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok3), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Re-login after reset, create tok4, then admin disables user -> 401; re-enable -> STILL 401.
    let (st, relogin) = send_req(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({
            "username": "alice_dev",
            "password": "AdminResetPassword!3"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    member_jwt = relogin["access_token"].as_str().unwrap().to_string();

    let (st, c4) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(&member_jwt),
        Some(json!({ "name": "Before Disable" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tok4 = c4["token"].as_str().unwrap().to_string();

    let verifier_dis = "verifier-before-disable-0123456789012345678901";
    let (st, pre_dis_auth) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(&member_jwt),
        Some(json!({
            "redirect_uri": "http://127.0.0.1:43123/callback",
            "code_challenge": s256_challenge(verifier_dis),
            "code_challenge_method": "S256",
            "state": "pre-disable"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pre_dis_code = pre_dis_auth["code"].as_str().unwrap().to_string();

    let (st, _) = send_req(
        &state,
        Method::PATCH,
        &format!("/api/users/{member_uuid}"),
        Some(&admin_jwt),
        Some(json!({ "is_disabled": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok4), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": pre_dis_code,
            "code_verifier": verifier_dis,
            "redirect_uri": "http://127.0.0.1:43123/callback"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "pre-disable auth code must be invalidated");

    let (st, _) = send_req(
        &state,
        Method::PATCH,
        &format!("/api/users/{member_uuid}"),
        Some(&admin_jwt),
        Some(json!({ "is_disabled": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok4), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "revoked token must remain revoked after re-enable");

    // Direct SQL bump of simmock_users.token_version must immediately reject existing smu_ at read time.
    let (st, relogin2) = send_req(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({
            "username": "alice_dev",
            "password": "AdminResetPassword!3"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let member_jwt2 = relogin2["access_token"].as_str().unwrap();
    let (st, c5) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(member_jwt2),
        Some(json!({ "name": "Direct TV Bump" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tok5 = c5["token"].as_str().unwrap().to_string();
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok5), None).await;
    assert_eq!(st, StatusCode::OK);
    sqlx::query("UPDATE simmock_users SET token_version = token_version + 1 WHERE id = $1")
        .bind(member_uuid)
        .execute(&db.pool)
        .await
        .unwrap();
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok5), None).await;
    assert_eq!(st, StatusCode::OK, "smu_ must survive browser token_version bump");

    // Browser logout bumps token_version (kills fresh JWT) while keeping smu_ valid.
    let (st, relogin3) = send_req(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({
            "username": "alice_dev",
            "password": "AdminResetPassword!3"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let member_jwt3 = relogin3["access_token"].as_str().unwrap();
    let (st, _) = send_req(&state, Method::POST, "/api/auth/logout", Some(member_jwt3), None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(member_jwt3), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok5), None).await;
    assert_eq!(st, StatusCode::OK, "smu_ must survive browser logout");

    // Admin forcing must_change_password=true explicitly revokes active smu_.
    let (st, _) = send_req(
        &state,
        Method::PATCH,
        &format!("/api/users/{member_uuid}"),
        Some(&admin_jwt),
        Some(json!({ "must_change_password": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(&state, Method::GET, "/api/auth/me", Some(&tok5), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "forced password change must revoke smu_");

    for action in ["user_token.create", "user_token.revoke"] {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM simmock_audit_logs WHERE action = $1")
                .bind(action)
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert!(count > 0, "expected audit log action `{action}`");
    }

    assert_audit_logs_clean(&db.pool, &[&tok1, &exp_tok, &tok2, &tok3, &tok4, &tok5, &pre_pw_code, &pre_dis_code]).await;
    db.cleanup().await;
}

#[tokio::test]
async fn w15_auth_failure_audits_pkce_43_smu_least_privilege_and_exchange_rate_limit() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);

    let (st, setup) = send_req(
        &state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({ "username": "w15admin", "password": "StrongAdminPassword!1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let admin_jwt = setup["access_token"].as_str().unwrap().to_string();

    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/users",
        Some(&admin_jwt),
        Some(json!({ "username": "w15bob", "password": "StrongBobPassword!1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, bob_login) = send_req(
        &state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "w15bob", "password": "StrongBobPassword!1" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bob_jwt = bob_login["access_token"].as_str().unwrap().to_string();

    let (st, priv_proj) = send_req(
        &state,
        Method::POST,
        "/api/projects",
        Some(&bob_jwt),
        Some(json!({ "code": "bob-priv", "name": "Bob Private", "is_public": false })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let priv_id = priv_proj["project"]["id"].as_str().unwrap().to_string();

    let (st, adm_tok) = send_req(
        &state,
        Method::POST,
        "/api/auth/tokens",
        Some(&admin_jwt),
        Some(json!({ "name": "Admin Desktop" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let admin_smu = adm_tok["token"].as_str().unwrap().to_string();

    // Super admin JWT sees bob-priv; super admin smu_ does NOT (404).
    let (st, _) = send_req(&state, Method::GET, &format!("/api/projects/{priv_id}"), Some(&admin_jwt), None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_req(&state, Method::GET, &format!("/api/projects/{priv_id}"), Some(&admin_smu), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "super_admin smu_ must not bypass project membership");

    // Personal AI key write & AI grant routes reject smu_ with 403.
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/users/me/ai-configs",
        Some(&admin_smu),
        Some(json!({ "name": "Bad", "base_url": "https://api.openai.com/v1", "model": "gpt-4o", "api_key": "sk-test" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/ai/assistant/actions/grant",
        Some(&admin_smu),
        Some(json!({ "conversation_id": Uuid::new_v4(), "capability": "api_write" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 44-char PKCE code_challenge rejected (strict 43-char S256).
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/authorize",
        Some(&admin_jwt),
        Some(json!({
            "redirect_uri": "http://127.0.0.1:43123/callback",
            "code_challenge": "a".repeat(44),
            "code_challenge_method": "S256",
            "state": "s44"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "44-char S256 challenge must be rejected");

    // Desktop login & exchange failures write outcome='failed' audit logs without leaking secrets.
    let wrong_pw = "UltraWrongPasswordSecret_999";
    let bad_code = "smdac_bad_code_secret_888";
    let bad_verifier = "verif_secret_777_0123456789abcdefghijklmnopqrstuvwxyz";
    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/login",
        None,
        Some(json!({ "username": "w15bob", "password": wrong_pw })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _) = send_req(
        &state,
        Method::POST,
        "/api/auth/desktop/exchange",
        None,
        Some(json!({
            "code": bad_code,
            "code_verifier": bad_verifier,
            "redirect_uri": "http://127.0.0.1:43123/callback"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let fail_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_audit_logs WHERE action IN ('auth.desktop_authorize', 'auth.desktop_exchange', 'auth.desktop_login') AND detail->>'outcome' = 'failed'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(fail_cnt >= 3, "expected >= 3 failed desktop auth audit rows, got {fail_cnt}");
    assert_audit_logs_clean(&db.pool, &[wrong_pw, bad_code, bad_verifier]).await;

    // Rate limit on desktop_exchange (30/min per IP -> hits 429).
    let mut hit_429 = false;
    for _ in 0..35 {
        let (st, _) = send_req(
            &state,
            Method::POST,
            "/api/auth/desktop/exchange",
            None,
            Some(json!({
                "code": "smdac_rl_test",
                "code_verifier": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "redirect_uri": "http://127.0.0.1:43123/callback"
            })),
        )
        .await;
        if st == StatusCode::TOO_MANY_REQUESTS {
            hit_429 = true;
            break;
        }
    }
    assert!(hit_429, "desktop_exchange must enforce rate limit (429)");

    db.cleanup().await;
}
