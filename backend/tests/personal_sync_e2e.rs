use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Value};
use simmock_server::config::{validate_postgres_url, ServerConfig};
use simmock_server::db::run_migrations;
use simmock_server::http_app::SimMockHttpService;
use simmock_server::state::AppState;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::Service;
use url::Url;
use uuid::Uuid;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "personal-sync-e2e-jwt-secret-2026";
const TEST_MASTER_KEY: &str = "personal-sync-e2e-master-key-2026";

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
        let db_name = format!("simmock_psync_{}", &suffix[..10]);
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

async fn api_call(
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
    let bytes = if let Some(val) = body {
        builder = builder.header(CONTENT_TYPE, "application/json");
        Bytes::from(serde_json::to_vec(&val).expect("serialize body"))
    } else {
        Bytes::new()
    };
    let req = builder.body(Full::new(bytes)).expect("build req");
    let mut svc = SimMockHttpService::new(state.clone());
    let resp = svc.call(req).await.expect("call service");
    let status = resp.status();
    let collected = resp
        .into_body()
        .collect()
        .await
        .expect("collect resp")
        .to_bytes();
    let parsed = if collected.is_empty() {
        json!(null)
    } else {
        serde_json::from_slice(&collected)
            .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&collected) }))
    };
    (status, parsed)
}

struct SeededUsers {
    alice_id: Uuid,
    alice_jwt: String,
    alice_smu: String,
    bob_id: Uuid,
    bob_jwt: String,
    smp_token: String,
}

async fn seed_users_and_tokens(state: &AppState) -> SeededUsers {
    let (st, setup) = api_call(
        state,
        Method::POST,
        "/api/auth/setup",
        None,
        Some(json!({
            "username": "alice_admin",
            "password": "StrongAlicePassword!123",
            "display_name": "Alice"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup alice failed: {setup}");
    let alice_jwt = setup["access_token"].as_str().unwrap().to_string();
    let alice_id = Uuid::parse_str(setup["user"]["id"].as_str().unwrap()).unwrap();

    let (st, alice_tok) = api_call(
        state,
        Method::POST,
        "/api/auth/tokens",
        Some(&alice_jwt),
        Some(json!({ "name": "alice-desktop", "expires_in_days": 30 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create alice smu failed: {alice_tok}");
    let alice_smu = alice_tok["token"].as_str().unwrap().to_string();
    assert!(alice_smu.starts_with("smu_"));

    let (st, bob_created) = api_call(
        state,
        Method::POST,
        "/api/users",
        Some(&alice_jwt),
        Some(json!({
            "username": "bob_dev",
            "password": "StrongBobPassword!123",
            "display_name": "Bob"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create bob failed: {bob_created}");
    let bob_id = Uuid::parse_str(bob_created["user"]["id"].as_str().unwrap()).unwrap();

    let (st, bob_login) = api_call(
        state,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({
            "username": "bob_dev",
            "password": "StrongBobPassword!123"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login bob failed: {bob_login}");
    let bob_jwt = bob_login["access_token"].as_str().unwrap().to_string();

    let (st, proj) = api_call(
        state,
        Method::POST,
        "/api/projects",
        Some(&alice_jwt),
        Some(json!({
            "code": "team-proj",
            "name": "Team Project"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create project failed: {proj}");
    let project_id = proj["project"]["id"].as_str().unwrap();

    let (st, smp_res) = api_call(
        state,
        Method::POST,
        &format!("/api/projects/{project_id}/tokens"),
        Some(&alice_jwt),
        Some(json!({ "name": "ci-token", "scopes": "write" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create smp failed: {smp_res}");
    let smp_token = smp_res["plaintext_token"].as_str().unwrap().to_string();
    assert!(smp_token.starts_with("smp_"));

    SeededUsers {
        alice_id,
        alice_jwt,
        alice_smu,
        bob_id,
        bob_jwt,
        smp_token,
    }
}

fn sample_request(id: &str, name: &str, url: &str) -> Value {
    json!({
        "id": id,
        "folder_path": "/orders",
        "protocol": "http",
        "method": "GET",
        "url": url,
        "name": name,
        "description": "personal saved request",
        "headers": { "x-trace": "${env.TRACE_ID}" },
        "query": { "page": "1" },
        "body_mode": "none",
        "auth": {
            "kind": "bearer",
            "token": "${env.API_TOKEN}"
        },
        "pre_steps": [],
        "post_steps": [],
        "assertions": [],
        "sort_order": 0
    })
}

fn empty_space() -> Value {
    json!({
        "requests": [],
        "environments": [],
        "bank": {
            "datasources": [],
            "sets": []
        },
        "updated_at": ""
    })
}

#[tokio::test]
async fn personal_sync_auth_and_user_isolation() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    // 1. Unauthenticated requests rejected with 401
    let (st, _) = api_call(&state, Method::GET, "/api/personal/sync", None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        None,
        Some(json!({ "space": empty_space() })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // 2. Project token (smp_) strictly forbidden with 403
    let (st, _) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.smp_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.smp_token),
        Some(json!({ "space": empty_space() })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 3. Initial GET via UserJwt initializes built-in `global` personal set idempotently
    let (st, alice_init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "alice initial pull failed: {alice_init}");
    let alice_base = alice_init["base_hashes"].as_object().unwrap();
    assert!(
        alice_base.contains_key("bank_set:global"),
        "expected bank_set:global in base_hashes: {alice_init}"
    );
    assert_eq!(
        alice_init["space"]["bank"]["sets"][0]["slug"].as_str(),
        Some("global")
    );
    assert_eq!(
        alice_init["space"]["bank"]["sets"][0]["is_builtin"].as_bool(),
        Some(true)
    );

    // 4. Alice pushes via smu_ token: request + local/server envs + ds + custom set + db_query + http_call
    let alice_space = json!({
        "requests": [
            sample_request("req-shared", "Alice Shared ID", "https://alice.example.com/v1/items")
        ],
        "environments": [
            {
                "slug": "local-dev",
                "name": "Local Dev",
                "scope": "local",
                "is_default": true,
                "variables": [
                    { "key": "TRACE_ID", "default_value": "local-trace", "is_secret": false, "description": "" },
                    { "key": "API_TOKEN", "default_value": null, "is_secret": true, "description": "kept on device" }
                ]
            },
            {
                "slug": "team-mirror",
                "name": "Team Mirror",
                "scope": "server",
                "is_default": true,
                "variables": [
                    { "key": "BASE_URL", "default_value": "https://mirror.example.com", "is_secret": false, "description": "" }
                ]
            }
        ],
        "bank": {
            "datasources": [
                {
                    "key": "alice_pg",
                    "name": "Alice PG",
                    "scope": "local",
                    "managed_by_server": false,
                    "db_type": "postgres",
                    "host": "db.alice.internal",
                    "port": 5432,
                    "database_name": "alice_db",
                    "username": "alice_ro",
                    "secret_ref": "keychain://alice_pg",
                    "is_enabled": true
                }
            ],
            "sets": [
                {
                    "slug": "global",
                    "name": "Global",
                    "description": "Built-in global variable set",
                    "is_builtin": true,
                    "variables": [
                        { "key": "global_tag", "name": "global_tag", "value": "alpha", "is_secret": false, "source": "manual" }
                    ],
                    "operations": []
                },
                {
                    "slug": "orders",
                    "name": "Orders",
                    "description": "Alice personal orders bank set",
                    "is_builtin": false,
                    "variables": [
                        { "key": "order_id", "name": "order_id", "value": "1001", "is_secret": false, "source": "manual" },
                        { "key": "order_secret", "name": "order_secret", "value": null, "is_secret": true, "source": "manual" }
                    ],
                    "operations": [
                        {
                            "key": "fetch_order",
                            "name": "Fetch Order",
                            "op_type": "db_query",
                            "datasource_key": "alice_pg",
                            "sql_text": "SELECT id FROM orders LIMIT 1",
                            "timeout_ms": 3000,
                            "max_rows": 10,
                            "is_write": false,
                            "capture_rules": [
                                { "var": "order_id", "path": "$[0].id" }
                            ]
                        },
                        {
                            "key": "ping_http",
                            "name": "Ping HTTP",
                            "op_type": "http_call",
                            "datasource_key": "",
                            "http_config": {
                                "method": "GET",
                                "url": "https://alice.example.com/ping",
                                "headers": {},
                                "follow_redirects": false
                            },
                            "timeout_ms": 2000,
                            "max_rows": 1,
                            "is_write": false,
                            "capture_rules": []
                        }
                    ]
                }
            ]
        },
        "updated_at": ""
    });

    let (st, push_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_smu),
        Some(json!({
            "space": alice_space,
            "base_hashes": alice_init["base_hashes"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "alice push via smu failed: {push_res}");
    assert_eq!(push_res["ok"].as_bool(), Some(true));
    assert!(push_res["base_hashes"].get("bank_ds:alice_pg").is_some());
    assert!(push_res["base_hashes"].get("bank_set:orders").is_some());
    assert!(push_res["base_hashes"].get("request:req-shared").is_some());
    assert!(
        push_res["base_hashes"].get("env:local-dev").is_none(),
        "scope='local' personal env must not be persisted or returned in base_hashes"
    );
    assert!(push_res["base_hashes"].get("env:team-mirror").is_some());

    // Verify DB isolation, scopes, placeholders, `bank_ds` revision kind, and audit log
    let env_scopes: Vec<(String, String, Value)> = sqlx::query_as(
        "SELECT slug, scope, variables_json FROM simmock_personal_environments WHERE owner_user_id = $1 ORDER BY slug ASC",
    )
    .bind(users.alice_id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(env_scopes.len(), 1);
    assert_eq!(env_scopes[0].0, "team-mirror");
    assert_eq!(env_scopes[0].1, "server");

    let secret_bank_row: (Option<String>, Option<String>, Option<Uuid>) = sqlx::query_as(
        r#"
        SELECT v.value, v.secrets_ciphertext, v.project_id
        FROM simmock_bank_variables v
        INNER JOIN simmock_bank_variable_sets s ON s.id = v.set_id
        WHERE s.owner_user_id = $1 AND s.slug = 'orders' AND v.key = 'order_secret'
        "#,
    )
    .bind(users.alice_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(secret_bank_row, (None, None, None));

    type OpOwnershipRow = (String, Option<Uuid>, Option<Uuid>, Option<Uuid>);
    let op_rows: Vec<OpOwnershipRow> = sqlx::query_as(
        r#"
        SELECT o.key, o.project_id, o.datasource_id, o.personal_datasource_id
        FROM simmock_bank_operations o
        INNER JOIN simmock_bank_variable_sets s ON s.id = o.set_id
        WHERE s.owner_user_id = $1
        ORDER BY o.key ASC
        "#,
    )
    .bind(users.alice_id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(op_rows.len(), 2);
    assert_eq!(op_rows[0].0, "fetch_order");
    assert_eq!(op_rows[0].1, None);
    assert_eq!(op_rows[0].2, None);
    assert!(op_rows[0].3.is_some(), "db_query must bind personal_datasource_id");
    assert_eq!(op_rows[1].0, "ping_http");
    assert_eq!(op_rows[1].1, None);
    assert_eq!(op_rows[1].2, None);
    assert_eq!(op_rows[1].3, None, "http_call must keep both datasource FKs NULL");

    let rev_kinds: Vec<(String, String)> = sqlx::query_as(
        "SELECT entity_kind, entity_key FROM simmock_personal_sync_revisions WHERE owner_user_id = $1 ORDER BY entity_kind, entity_key",
    )
    .bind(users.alice_id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert!(rev_kinds.iter().any(|(k, ek)| k == "bank_ds" && ek == "bank_ds:alice_pg"));
    assert!(!rev_kinds.iter().any(|(k, _)| k == "bank_datasource"));
    assert!(rev_kinds.iter().any(|(k, ek)| k == "bank_set" && ek == "bank_set:orders"));
    assert!(rev_kinds.iter().any(|(k, ek)| k == "request" && ek == "request:req-shared"));
    assert!(rev_kinds.iter().any(|(k, ek)| k == "environment" && ek == "env:team-mirror"));
    assert!(!rev_kinds.iter().any(|(k, ek)| k == "environment" && ek == "env:local-dev"));

    let audit_row: (Option<Uuid>, String) = sqlx::query_as(
        "SELECT project_id, action FROM simmock_audit_logs WHERE actor_id = $1 AND action = 'personal_sync.push' LIMIT 1",
    )
    .bind(users.alice_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(audit_row.0, None);
    assert_eq!(audit_row.1, "personal_sync.push");

    // 5. Bob cannot see Alice's data on GET /api/personal/sync
    let (st, bob_pull) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.bob_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "bob pull failed: {bob_pull}");
    assert_eq!(bob_pull["space"]["requests"].as_array().unwrap().len(), 0);
    assert_eq!(bob_pull["space"]["environments"].as_array().unwrap().len(), 0);
    assert_eq!(bob_pull["space"]["bank"]["datasources"].as_array().unwrap().len(), 0);
    assert_eq!(bob_pull["space"]["bank"]["sets"].as_array().unwrap().len(), 1);
    assert_eq!(bob_pull["space"]["bank"]["sets"][0]["slug"].as_str(), Some("global"));

    // 6. Bob cannot reference Alice's personal datasource key `alice_pg`
    let bob_foreign_ds_op = json!({
        "requests": [],
        "environments": [],
        "bank": {
            "datasources": [],
            "sets": [
                {
                    "slug": "global",
                    "name": "Global",
                    "description": "Built-in global variable set",
                    "is_builtin": true,
                    "variables": [],
                    "operations": [
                        {
                            "key": "steal_ds",
                            "name": "Steal Alice DS",
                            "op_type": "db_query",
                            "datasource_key": "alice_pg",
                            "sql_text": "SELECT 1",
                            "timeout_ms": 1000,
                            "max_rows": 1,
                            "is_write": false,
                            "capture_rules": []
                        }
                    ]
                }
            ]
        },
        "updated_at": ""
    });
    let (st, err_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.bob_jwt),
        Some(json!({
            "space": bob_foreign_ds_op,
            "base_hashes": bob_pull["base_hashes"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for foreign ds ref: {err_res}");

    // 7. Bob pushes his own request with same id `req-shared` and Alice's entity_key in base_hashes/resolutions.
    // Because Bob's isolated remote has no `req-shared` (`remote_hash` is absent), supplying Alice's base hash
    // yields a 409 conflict without leaking Alice's hash; resolving as `prefer_local` writes only to Bob's space.
    let bob_space = json!({
        "requests": [
            sample_request("req-shared", "Bob Own Request", "https://bob.example.com/v1/items")
        ],
        "environments": [],
        "bank": { "datasources": [], "sets": [] },
        "updated_at": ""
    });
    let (st, bob_conflict) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.bob_jwt),
        Some(json!({
            "space": bob_space,
            "base_hashes": {
                "request:req-shared": push_res["base_hashes"]["request:req-shared"],
                "bank_ds:alice_pg": push_res["base_hashes"]["bank_ds:alice_pg"]
            },
            "resolutions": {
                "bank_ds:alice_pg": "prefer_local"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "bob supplying alice base_hash should conflict against bob's empty remote: {bob_conflict}"
    );
    let bob_req_item = bob_conflict["plan"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["entity_key"] == "request:req-shared")
        .unwrap();
    assert!(
        bob_req_item.get("remote_hash").is_none() || bob_req_item["remote_hash"].is_null(),
        "bob conflict response must not leak alice remote_hash: {bob_req_item}"
    );

    let (st, bob_push) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.bob_jwt),
        Some(json!({
            "space": bob_space,
            "base_hashes": {
                "request:req-shared": push_res["base_hashes"]["request:req-shared"],
                "bank_ds:alice_pg": push_res["base_hashes"]["bank_ds:alice_pg"]
            },
            "resolutions": {
                "request:req-shared": "prefer_local",
                "bank_ds:alice_pg": "prefer_local"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "bob resolved push failed: {bob_push}");

    // Verify Alice's request & datasource are completely intact
    let (st, alice_after) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        alice_after["space"]["requests"][0]["name"].as_str(),
        Some("Alice Shared ID")
    );
    assert_eq!(
        alice_after["space"]["bank"]["datasources"][0]["key"].as_str(),
        Some("alice_pg")
    );
    let alice_ops = alice_after["space"]["bank"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slug"] == "orders")
        .unwrap()["operations"]
        .as_array()
        .unwrap();
    assert_eq!(alice_ops.len(), 2);

    // Ensure Bob's row really belongs to bob_id
    let bob_req_name: String = sqlx::query_scalar(
        "SELECT payload_json->>'name' FROM simmock_personal_requests WHERE owner_user_id = $1 AND request_key = 'req-shared'",
    )
    .bind(users.bob_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(bob_req_name, "Bob Own Request");

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_secret_hard_gate_sanitization_and_global_survival() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (_, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    let base_hashes = init["base_hashes"].clone();

    // 1. Plaintext RequestAuthSpec bearer token, basic password, and api_key_value rejected with 400
    let mut bad_bearer = sample_request("r-bearer", "Bad Bearer", "https://example.com/a");
    bad_bearer["auth"] = json!({ "kind": "bearer", "token": "sk-live-secret-bearer-value" });

    let mut bad_basic = sample_request("r-basic", "Bad Basic", "https://example.com/b");
    bad_basic["auth"] = json!({ "kind": "basic", "username": "alice", "password": "plaintext-basic-password" });

    let mut bad_apikey = sample_request("r-apikey", "Bad ApiKey", "https://example.com/c");
    bad_apikey["auth"] = json!({ "kind": "api_key", "api_key_name": "X-API-Key", "api_key_value": "raw-api-key-value", "api_key_in": "header" });

    for bad_req in [bad_bearer, bad_basic, bad_apikey] {
        let (st, res) = api_call(
            &state,
            Method::POST,
            "/api/personal/sync/push",
            Some(&users.alice_jwt),
            Some(json!({
                "space": { "requests": [bad_req], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" },
                "base_hashes": base_hashes
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for plaintext auth: {res}");
    }

    // 2. Plaintext datasource password field & non-placeholder secret_ref rejected with 400
    let (st, res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [],
                "environments": [],
                "bank": {
                    "datasources": [{
                        "key": "ds_bad",
                        "name": "Bad DS",
                        "scope": "local",
                        "managed_by_server": false,
                        "db_type": "postgres",
                        "host": "db.local",
                        "port": 5432,
                        "database_name": "test",
                        "username": "u",
                        "password": "plaintext-ds-password",
                        "is_enabled": true
                    }],
                    "sets": []
                },
                "updated_at": ""
            },
            "base_hashes": base_hashes
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for ds password field: {res}");

    let (st, res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [],
                "environments": [],
                "bank": {
                    "datasources": [{
                        "key": "ds_raw_ref",
                        "name": "Bad Ref DS",
                        "scope": "local",
                        "managed_by_server": false,
                        "db_type": "postgres",
                        "host": "db.local",
                        "port": 5432,
                        "database_name": "test",
                        "username": "u",
                        "secret_ref": "raw-unreferenced-password",
                        "is_enabled": true
                    }],
                    "sets": []
                },
                "updated_at": ""
            },
            "base_hashes": base_hashes
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for raw secret_ref: {res}");

    // 3. Plaintext secret env default_value & secret bank var value rejected with 400
    let (st, res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [],
                "environments": [{
                    "slug": "bad-env",
                    "name": "Bad Env",
                    "scope": "local",
                    "is_default": false,
                    "variables": [{ "key": "API_KEY", "default_value": "leaked-env-secret", "is_secret": true, "description": "" }]
                }],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": base_hashes
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for env secret default_value: {res}");

    let (st, res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [],
                "environments": [],
                "bank": {
                    "datasources": [],
                    "sets": [{
                        "slug": "billing",
                        "name": "Billing",
                        "description": "",
                        "is_builtin": false,
                        "variables": [{ "key": "tok", "name": "tok", "value": "leaked-bank-secret", "is_secret": true, "source": "manual" }],
                        "operations": []
                    }]
                },
                "updated_at": ""
            },
            "base_hashes": base_hashes
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for bank secret value: {res}");

    // 4. Invalid/reserved set_slug, builtin misuse, and invalid http_call rejected with 400
    for bad_set in [
        json!({ "slug": "env", "name": "Reserved", "description": "", "is_builtin": false, "variables": [], "operations": [] }),
        json!({ "slug": "Invalid-Slug", "name": "Bad", "description": "", "is_builtin": false, "variables": [], "operations": [] }),
        json!({ "slug": "global", "name": "Global", "description": "", "is_builtin": false, "variables": [], "operations": [] }),
        json!({
            "slug": "http_bad",
            "name": "Bad HTTP",
            "description": "",
            "is_builtin": false,
            "variables": [],
            "operations": [{
                "key": "missing_cfg",
                "name": "Missing cfg",
                "op_type": "http_call",
                "datasource_key": "",
                "timeout_ms": 1000,
                "max_rows": 1,
                "is_write": false,
                "capture_rules": []
            }]
        }),
    ] {
        let (st, res) = api_call(
            &state,
            Method::POST,
            "/api/personal/sync/push",
            Some(&users.alice_jwt),
            Some(json!({
                "space": { "requests": [], "environments": [], "bank": { "datasources": [], "sets": [bad_set] }, "updated_at": "" },
                "base_hashes": base_hashes
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for invalid set/op: {res}");
    }

    // 5. binary_file_path cleared on push & pull; valid vars ref allowed; global survives omission
    let mut req_with_bin = sample_request("r-bin", "With Binary Path", "https://example.com/upload");
    req_with_bin["auth"] = json!({ "kind": "bearer", "token": "${vars.global.tok_ref}" });
    req_with_bin["body_mode"] = json!("binary");
    req_with_bin["binary_file_path"] = json!("/Users/alice/private/payload.bin");

    let (st, push1) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [req_with_bin],
                "environments": [],
                "bank": {
                    "datasources": [],
                    "sets": [{
                        "slug": "global",
                        "name": "Global",
                        "description": "Built-in global variable set",
                        "is_builtin": true,
                        "variables": [{ "key": "keep_me", "name": "keep_me", "value": "still-here", "is_secret": false, "source": "manual" }],
                        "operations": []
                    }]
                },
                "updated_at": ""
            },
            "base_hashes": base_hashes
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "push with binary_file_path failed: {push1}");

    let stored_payload: Value = sqlx::query_scalar(
        "SELECT payload_json FROM simmock_personal_requests WHERE owner_user_id = $1 AND request_key = 'r-bin'",
    )
    .bind(users.alice_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(
        stored_payload.get("binary_file_path").is_none()
            || stored_payload["binary_file_path"].is_null(),
        "binary_file_path must be cleared in DB: {stored_payload}"
    );

    // Second push omits `global` set completely; `global` and its variable must survive
    let (st, push2) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [
                    sample_request("r-bin", "With Binary Path", "https://example.com/upload"),
                    sample_request("r-two", "Second Request", "https://example.com/two")
                ],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": push1["base_hashes"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "push omitting global failed: {push2}");

    let (st, pulled) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let r_bin = pulled["space"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "r-bin")
        .unwrap();
    assert!(r_bin.get("binary_file_path").is_none() || r_bin["binary_file_path"].is_null());
    let global_set = pulled["space"]["bank"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slug"] == "global")
        .expect("global set must survive omission");
    assert_eq!(global_set["variables"][0]["name"].as_str(), Some("keep_me"));
    assert_eq!(global_set["variables"][0]["value"].as_str(), Some("still-here"));

    // Verify zero rejected secret strings leaked into audit logs
    let audit_texts: Vec<String> = sqlx::query_scalar("SELECT detail::text FROM simmock_audit_logs")
        .fetch_all(&db.pool)
        .await
        .unwrap();
    for forbidden in [
        "sk-live-secret-bearer-value",
        "plaintext-basic-password",
        "raw-api-key-value",
        "plaintext-ds-password",
        "raw-unreferenced-password",
        "leaked-env-secret",
        "leaked-bank-secret",
    ] {
        for detail in &audit_texts {
            assert!(!detail.contains(forbidden), "audit log leaked {forbidden}");
        }
    }

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_three_way_conflicts_resolutions_and_concurrency() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (_, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;

    // Seed two requests from Device 1
    let seed_space = json!({
        "requests": [
            sample_request("req-1", "Original One", "https://example.com/1"),
            sample_request("req-2", "Original Two", "https://example.com/2")
        ],
        "environments": [],
        "bank": { "datasources": [], "sets": [] },
        "updated_at": ""
    });
    let (st, seeded) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": seed_space,
            "base_hashes": init["base_hashes"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "seed push failed: {seeded}");
    let base0 = seeded["base_hashes"].clone();

    // Device 1 edits req-1 and pushes against base0
    let dev1_space = json!({
        "requests": [
            sample_request("req-1", "From Device 1", "https://example.com/1"),
            sample_request("req-2", "Original Two", "https://example.com/2")
        ],
        "environments": [],
        "bank": { "datasources": [], "sets": [] },
        "updated_at": ""
    });
    let (st, dev1_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": dev1_space, "base_hashes": base0 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "dev1 push failed: {dev1_res}");

    // Device 2 edits BOTH req-1 (conflict) and req-2 (non-conflicting) against stale base0
    let dev2_space = json!({
        "requests": [
            sample_request("req-1", "From Device 2", "https://example.com/1"),
            sample_request("req-2", "Edited on Device 2", "https://example.com/2")
        ],
        "environments": [],
        "bank": { "datasources": [], "sets": [] },
        "updated_at": ""
    });
    let (st, conflict_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": dev2_space, "base_hashes": base0 })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "expected 409 conflict: {conflict_res}");
    assert_eq!(conflict_res["error"]["code"].as_str(), Some("server.sync_conflict"));
    assert_eq!(conflict_res["conflict_count"].as_u64(), Some(1));
    let req1_diff = conflict_res["plan"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["entity_key"] == "request:req-1")
        .unwrap();
    assert_eq!(req1_diff["status"].as_str(), Some("conflict"));

    // Invalid resolution entity_key prefix rejected with 400
    let (st, bad_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": dev2_space,
            "base_hashes": base0,
            "resolutions": { "api:http:GET:/x": "prefer_local" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for invalid resolution key: {bad_res}");

    // Resolve req-1 with `prefer_remote`: req-1 keeps Device 1, req-2 takes Device 2!
    let (st, resolved_remote) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": dev2_space,
            "base_hashes": base0,
            "resolutions": { "request:req-1": "prefer_remote" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "prefer_remote resolution failed: {resolved_remote}");
    let reqs = resolved_remote["space"]["requests"].as_array().unwrap();
    let r1 = reqs.iter().find(|r| r["id"] == "req-1").unwrap();
    let r2 = reqs.iter().find(|r| r["id"] == "req-2").unwrap();
    assert_eq!(r1["name"].as_str(), Some("From Device 1"));
    assert_eq!(r2["name"].as_str(), Some("Edited on Device 2"));

    // Diverge again and resolve with `conflict_strategy: "prefer_local"`
    let base1 = resolved_remote["base_hashes"].clone();
    let (st, _) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [
                    sample_request("req-1", "Round 2 Remote", "https://example.com/1"),
                    sample_request("req-2", "Edited on Device 2", "https://example.com/2")
                ],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": base1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, resolved_local) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [
                    sample_request("req-1", "Round 2 Local Wins", "https://example.com/1"),
                    sample_request("req-2", "Edited on Device 2", "https://example.com/2")
                ],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": base1,
            "conflict_strategy": "prefer_local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "prefer_local failed: {resolved_local}");
    let r1_local = resolved_local["space"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "req-1")
        .unwrap();
    assert_eq!(r1_local["name"].as_str(), Some("Round 2 Local Wins"));

    // Concurrent pushes against same base_hashes: advisory lock serializes -> 1x 200, 1x 409
    let base2 = resolved_local["base_hashes"].clone();
    let s1 = state.clone();
    let t1 = users.alice_jwt.clone();
    let b1 = base2.clone();
    let f1 = tokio::spawn(async move {
        api_call(
            &s1,
            Method::POST,
            "/api/personal/sync/push",
            Some(&t1),
            Some(json!({
                "space": {
                    "requests": [
                        sample_request("req-1", "Concurrent A", "https://example.com/1"),
                        sample_request("req-2", "Edited on Device 2", "https://example.com/2")
                    ],
                    "environments": [],
                    "bank": { "datasources": [], "sets": [] },
                    "updated_at": ""
                },
                "base_hashes": b1
            })),
        )
        .await
    });
    let s2 = state.clone();
    let t2 = users.alice_smu.clone();
    let b2 = base2.clone();
    let f2 = tokio::spawn(async move {
        api_call(
            &s2,
            Method::POST,
            "/api/personal/sync/push",
            Some(&t2),
            Some(json!({
                "space": {
                    "requests": [
                        sample_request("req-1", "Concurrent B", "https://example.com/1"),
                        sample_request("req-2", "Edited on Device 2", "https://example.com/2")
                    ],
                    "environments": [],
                    "bank": { "datasources": [], "sets": [] },
                    "updated_at": ""
                },
                "base_hashes": b2
            })),
        )
        .await
    });
    let (res_a, res_b) = tokio::join!(f1, f2);
    let statuses = [res_a.unwrap().0, res_b.unwrap().0];
    let ok_count = statuses.iter().filter(|&&s| s == StatusCode::OK).count();
    let conflict_count = statuses.iter().filter(|&&s| s == StatusCode::CONFLICT).count();
    assert_eq!((ok_count, conflict_count), (1, 1), "concurrent statuses: {statuses:?}");

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_revision_forged_plan_global_immutability_and_forbidden_inputs() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (st, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "init pull failed: {init}");
    let init_rev = init["revision"].as_i64().expect("revision must be integer seq");
    let init_base = init["base_hashes"].clone();

    // 1. expected_revision mismatch -> 409 sync.revision_mismatch; matching -> 200
    let (st, rev_err) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": init_base,
            "expected_revision": 999999
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "expected revision mismatch 409: {rev_err}");
    assert_eq!(rev_err["error"]["code"].as_str(), Some("sync.revision_mismatch"));

    let (st, rev_ok) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": init_base,
            "expected_revision": init_rev
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "expected matching revision 200: {rev_ok}");

    // 2. Forged client `plan` claiming unchanged / zero conflicts is ignored; server recomputes -> 409
    let forged_plan = json!({
        "items": [{
            "kind": "request",
            "entity_key": "request:rev-r1",
            "status": "unchanged",
            "action": "skip",
            "base_hash": init_base.get("request:rev-r1").cloned().unwrap_or(Value::Null),
            "local_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "remote_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "readonly_server_managed": false
        }],
        "unchanged_count": 1,
        "push_count": 0,
        "pull_count": 0,
        "converged_count": 0,
        "conflict_count": 0,
        "skipped_local_envs": []
    });
    let (st, forged_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("rev-r1", "Forged Overwrite", "https://example.com/rev")],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "plan": forged_plan
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "forged plan must be ignored and return 409: {forged_res}");
    assert_eq!(forged_res["error"]["code"].as_str(), Some("server.sync_conflict"));

    // 3. managed_by_server=true personal datasource, non-:memory: SQLite, and inline user:pass@ secret_ref -> 400
    let latest_base = rev_ok["base_hashes"].clone();
    for bad_ds in [
        json!({
            "key": "preset_spoof",
            "name": "Spoof Preset",
            "scope": "server",
            "managed_by_server": true,
            "db_type": "postgres",
            "host": "<server-managed>",
            "port": 5432,
            "database_name": "<server-managed>",
            "username": "",
            "secret_ref": "server-preset://spoof",
            "is_enabled": true
        }),
        json!({
            "key": "sqlite_file",
            "name": "Local SQLite File",
            "scope": "local",
            "managed_by_server": false,
            "db_type": "sqlite",
            "host": "",
            "port": null,
            "database_name": "/tmp/evil.db",
            "username": "",
            "is_enabled": true
        }),
        json!({
            "key": "inline_uri_cred",
            "name": "Inline Cred DS",
            "scope": "local",
            "managed_by_server": false,
            "db_type": "postgres",
            "host": "db.internal",
            "port": 5432,
            "database_name": "app",
            "username": "u",
            "secret_ref": "keychain://alice:s3cr3t@db.internal/app",
            "is_enabled": true
        }),
    ] {
        let (st, res) = api_call(
            &state,
            Method::POST,
            "/api/personal/sync/push",
            Some(&users.alice_jwt),
            Some(json!({
                "space": {
                    "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
                    "environments": [],
                    "bank": { "datasources": [bad_ds], "sets": [] },
                    "updated_at": ""
                },
                "base_hashes": latest_base
            })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for bad datasource: {res}");
    }

    // 4. Forbidden extra JSON keys across env, env var, bank var, and request auth -> 400
    let mut bad_auth_extra = sample_request("rev-r1", "Rev Test", "https://example.com/rev");
    bad_auth_extra["auth"] = json!({
        "kind": "bearer",
        "token": "${env.API_TOKEN}",
        "secrets_ciphertext": "enc:bad"
    });
    for bad_space in [
        json!({
            "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
            "environments": [{
                "slug": "env-bad-1",
                "name": "Bad Env",
                "scope": "local",
                "is_default": false,
                "secret_values": { "TOKEN": "leaked" },
                "variables": []
            }],
            "bank": { "datasources": [], "sets": [] },
            "updated_at": ""
        }),
        json!({
            "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
            "environments": [{
                "slug": "env-bad-2",
                "name": "Bad Env Var",
                "scope": "local",
                "is_default": false,
                "variables": [{ "key": "K", "value": "leaked", "is_secret": false }]
            }],
            "bank": { "datasources": [], "sets": [] },
            "updated_at": ""
        }),
        json!({
            "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
            "environments": [],
            "bank": {
                "datasources": [],
                "sets": [{
                    "slug": "custom_bad",
                    "name": "Custom",
                    "description": "",
                    "is_builtin": false,
                    "variables": [{ "key": "v1", "name": "v1", "password": "leaked", "is_secret": false, "source": "manual" }],
                    "operations": []
                }]
            },
            "updated_at": ""
        }),
        json!({
            "requests": [bad_auth_extra],
            "environments": [],
            "bank": { "datasources": [], "sets": [] },
            "updated_at": ""
        }),
    ] {
        let (st, res) = api_call(
            &state,
            Method::POST,
            "/api/personal/sync/push",
            Some(&users.alice_jwt),
            Some(json!({ "space": bad_space, "base_hashes": latest_base })),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for forbidden JSON key: {res}");
    }

    // 5. Attempting to rename built-in `global` returns 409 bank.builtin_set_immutable
    let (st, rename_err) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
                "environments": [],
                "bank": {
                    "datasources": [],
                    "sets": [{
                        "slug": "global",
                        "name": "Renamed Global",
                        "description": "Built-in global variable set",
                        "is_builtin": true,
                        "variables": [],
                        "operations": []
                    }]
                },
                "updated_at": ""
            },
            "base_hashes": latest_base
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "renaming global must return 409: {rename_err}");
    assert_eq!(rename_err["error"]["code"].as_str(), Some("bank.builtin_set_immutable"));

    // 6. Modifying & deleting variables inside `global` advances `space.updated_at`
    let ts_before = chrono::DateTime::parse_from_rfc3339(rev_ok["space"]["updated_at"].as_str().unwrap())
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    let (st, added_global_var) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
                "environments": [],
                "bank": {
                    "datasources": [],
                    "sets": [{
                        "slug": "global",
                        "name": "Global",
                        "description": "Built-in global variable set",
                        "is_builtin": true,
                        "variables": [{ "key": "gk", "name": "gk", "value": "v1", "is_secret": false, "source": "manual" }],
                        "operations": []
                    }]
                },
                "updated_at": ""
            },
            "base_hashes": latest_base
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "add global var failed: {added_global_var}");
    let ts_after_add =
        chrono::DateTime::parse_from_rfc3339(added_global_var["space"]["updated_at"].as_str().unwrap())
            .unwrap();
    assert!(ts_after_add > ts_before, "expected updated_at to advance after adding global var");

    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    let (st, del_global_var) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("rev-r1", "Rev Test", "https://example.com/rev")],
                "environments": [],
                "bank": {
                    "datasources": [],
                    "sets": [{
                        "slug": "global",
                        "name": "Global",
                        "description": "Built-in global variable set",
                        "is_builtin": true,
                        "variables": [],
                        "operations": []
                    }]
                },
                "updated_at": ""
            },
            "base_hashes": added_global_var["base_hashes"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete global var failed: {del_global_var}");
    let ts_after_del =
        chrono::DateTime::parse_from_rfc3339(del_global_var["space"]["updated_at"].as_str().unwrap())
            .unwrap();
    assert!(ts_after_del > ts_after_add, "expected updated_at to advance after deleting global var");

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_entity_merges_remote_modified_dangling_ds_and_redis_move() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (_, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;

    let seed = json!({
        "requests": [],
        "environments": [
            {
                "slug": "dev",
                "name": "Dev Original",
                "scope": "server",
                "is_default": false,
                "variables": [{ "key": "HOST", "default_value": "http://127.0.0.1:8080", "is_secret": false, "description": "" }]
            },
            {
                "slug": "mirror",
                "name": "Mirror Server",
                "scope": "server",
                "is_default": true,
                "variables": [{ "key": "HOST", "default_value": "https://mirror.example.com", "is_secret": false, "description": "" }]
            }
        ],
        "bank": {
            "datasources": [
                {
                    "key": "pg_main",
                    "name": "PG Original",
                    "scope": "local",
                    "managed_by_server": false,
                    "db_type": "postgres",
                    "host": "pg.internal",
                    "port": 5432,
                    "database_name": "app",
                    "username": "alice",
                    "secret_ref": "keychain://pg_main",
                    "is_enabled": true
                },
                {
                    "key": "redis_main",
                    "name": "Redis Main",
                    "scope": "local",
                    "managed_by_server": false,
                    "db_type": "redis",
                    "host": "redis.internal",
                    "port": 6379,
                    "database_name": "0",
                    "username": "",
                    "secret_ref": "keychain://redis_main",
                    "is_enabled": true
                }
            ],
            "sets": [
                {
                    "slug": "alpha",
                    "name": "Alpha Original",
                    "description": "",
                    "is_builtin": false,
                    "variables": [{ "key": "k", "name": "k", "value": "orig", "is_secret": false, "source": "manual" }],
                    "operations": [
                        {
                            "key": "read_pg",
                            "name": "Read PG",
                            "op_type": "db_query",
                            "datasource_key": "pg_main",
                            "sql_text": "SELECT 1",
                            "timeout_ms": 2000,
                            "max_rows": 10,
                            "is_write": false,
                            "capture_rules": []
                        },
                        {
                            "key": "cache_get",
                            "name": "Cache Get",
                            "op_type": "redis_cmd",
                            "datasource_key": "redis_main",
                            "redis_command": "GET",
                            "redis_args": ["user:1"],
                            "timeout_ms": 1500,
                            "max_rows": 1,
                            "is_write": false,
                            "capture_rules": []
                        }
                    ]
                }
            ]
        },
        "updated_at": ""
    });

    let (st, s0) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": seed, "base_hashes": init["base_hashes"] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "seed failed: {s0}");

    // 1. Move `cache_get` redis_cmd op from `alpha` to `beta`
    let mut moved = seed.clone();
    moved["bank"]["sets"][0]["operations"] = json!([moved["bank"]["sets"][0]["operations"][0]]);
    moved["bank"]["sets"].as_array_mut().unwrap().push(json!({
        "slug": "beta",
        "name": "Beta Set",
        "description": "",
        "is_builtin": false,
        "variables": [],
        "operations": [{
            "key": "cache_get",
            "name": "Cache Get Moved",
            "op_type": "redis_cmd",
            "datasource_key": "redis_main",
            "redis_command": "GET",
            "redis_args": ["user:2"],
            "timeout_ms": 1500,
            "max_rows": 1,
            "is_write": false,
            "capture_rules": []
        }]
    }));
    let (st, s1) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": moved, "base_hashes": s0["base_hashes"] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "move redis_cmd across sets failed: {s1}");
    let beta_set = s1["space"]["bank"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slug"] == "beta")
        .unwrap();
    assert_eq!(beta_set["operations"][0]["key"].as_str(), Some("cache_get"));
    assert_eq!(beta_set["operations"][0]["op_type"].as_str(), Some("redis_cmd"));
    assert_eq!(beta_set["operations"][0]["redis_args"], json!(["user:2"]));

    // 2. RemoteModified: Device 1 adds `new-from-dev1`; Device 2 omits it against stale base -> 409
    let base1 = s1["base_hashes"].clone();
    let mut dev1 = moved.clone();
    dev1["requests"] = json!([sample_request("new-from-dev1", "Dev1 New", "https://example.com/dev1")]);
    dev1["environments"][0]["name"] = json!("Dev Remote Edit");
    dev1["bank"]["datasources"][0]["name"] = json!("PG Remote Edit");
    dev1["bank"]["sets"][0]["name"] = json!("Alpha Remote Edit");
    let (st, d1_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": dev1, "base_hashes": base1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "dev1 update failed: {d1_res}");

    let mut dev2 = moved.clone();
    dev2["environments"][0]["name"] = json!("Dev Local Edit");
    dev2["bank"]["datasources"][0]["name"] = json!("PG Local Edit");
    dev2["bank"]["sets"][0]["name"] = json!("Alpha Local Edit");
    let (st, rm_conflict) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": dev2, "base_hashes": base1 })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "expected 409 on RemoteModified + conflicts: {rm_conflict}");
    assert_eq!(rm_conflict["pull_count"].as_u64(), Some(1));
    assert_eq!(rm_conflict["conflict_count"].as_u64(), Some(3));

    // 3. Per-entity resolutions across env, bank_ds, bank_set, and RemoteModified request
    let (st, merged_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": dev2,
            "base_hashes": base1,
            "resolutions": {
                "request:new-from-dev1": "prefer_remote",
                "env:dev": "prefer_remote",
                "bank_ds:pg_main": "prefer_local",
                "bank_set:alpha": "prefer_remote"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "multi-entity resolution failed: {merged_res}");
    let envs = merged_res["space"]["environments"].as_array().unwrap();
    let env_dev = envs.iter().find(|e| e["slug"] == "dev").unwrap();
    let env_mirror = envs.iter().find(|e| e["slug"] == "mirror").unwrap();
    assert_eq!(env_dev["name"].as_str(), Some("Dev Remote Edit"));
    assert_eq!(env_dev["scope"].as_str(), Some("server"));
    assert_eq!(env_mirror["scope"].as_str(), Some("server"));
    let ds_pg = merged_res["space"]["bank"]["datasources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == "pg_main")
        .unwrap();
    assert_eq!(ds_pg["name"].as_str(), Some("PG Local Edit"));
    let set_alpha = merged_res["space"]["bank"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slug"] == "alpha")
        .unwrap();
    assert_eq!(set_alpha["name"].as_str(), Some("Alpha Remote Edit"));
    assert_eq!(merged_res["space"]["requests"][0]["id"].as_str(), Some("new-from-dev1"));

    // 4. Partial merge creating a dangling datasource reference -> 400
    let base2 = merged_res["base_hashes"].clone();
    let mut remote_keeps_pg_ref = merged_res["space"].clone();
    if let Some(alpha) = remote_keeps_pg_ref["bank"]["sets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["slug"] == "alpha")
    {
        alpha["name"] = json!("Alpha Remote Still Uses PG");
    }
    let (st, r_keep) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": remote_keeps_pg_ref, "base_hashes": base2 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "remote_keeps_pg_ref push failed: {r_keep}");

    let mut local_deletes_pg = merged_res["space"].clone();
    local_deletes_pg["bank"]["datasources"] = json!([
        local_deletes_pg["bank"]["datasources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["key"] == "redis_main")
            .unwrap()
            .clone()
    ]);
    if let Some(alpha) = local_deletes_pg["bank"]["sets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["slug"] == "alpha")
    {
        alpha["operations"] = json!([]);
    }
    let (st, dangling_err) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": local_deletes_pg,
            "base_hashes": base2,
            "resolutions": {
                "bank_set:alpha": "prefer_remote"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for dangling datasource ref after merge: {dangling_err}");

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_blocks_smp_smu_pem_and_literal_auth_headers() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (_, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    let base_hashes = init["base_hashes"].clone();

    let assert_rejected_without_echo = |st: StatusCode, res: &Value, secret: &str, label: &str| {
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "{label}: expected 400, got {st}: {res}"
        );
        assert_eq!(
            res["error"]["code"].as_str(),
            Some("server.secret_plaintext_forbidden"),
            "{label}: unexpected error code: {res}"
        );
        let serialized = res.to_string();
        assert!(
            !serialized.contains(secret),
            "{label}: response echoed secret literal `{secret}`: {serialized}"
        );
    };

    // 1. Plaintext smp_ / smu_ tokens (>=44 chars per simmock-protocol scanner contract) across request fields, non-secret env/bank vars, and pre/post steps
    let smp_header = "smp_hdr_leaked_token_1111_0123456789abcdef012345";
    let smu_body = "smu_body_leaked_token_2222_0123456789abcdef01234";
    let smp_url = "smp_url_leaked_token_3333_0123456789abcdef012345";
    let smu_query = "smu_query_leaked_token_4444_0123456789abcdef0123";
    let smp_env = "smp_env_leaked_token_5555_0123456789abcdef012345";
    let smu_bank = "smu_bank_leaked_token_6666_0123456789abcdef01234";
    let smp_pre_step = "smp_pre_step_leaked_7777_0123456789abcdef0123456";
    let smu_post_step = "smu_post_step_leaked_8888_0123456789abcdef012345";

    let mut req_smp_header = sample_request("r-smp-hdr", "SMP Header", "https://example.com/a");
    req_smp_header["headers"] = json!({ "x-custom": smp_header });

    let mut req_smu_body = sample_request("r-smu-body", "SMU Body", "https://example.com/b");
    req_smu_body["body_mode"] = json!("json");
    req_smu_body["body"] = json!(format!(r#"{{"tok":"{smu_body}"}}"#));

    let req_smp_url = sample_request(
        "r-smp-url",
        "SMP URL",
        &format!("https://example.com/c?ref={smp_url}"),
    );

    let mut req_smu_query = sample_request("r-smu-qry", "SMU Query", "https://example.com/d");
    req_smu_query["query"] = json!({ "ref": smu_query });

    let mut req_smp_pre_step = sample_request("r-smp-pre", "SMP Pre", "https://example.com/e");
    req_smp_pre_step["pre_steps"] = json!([{
        "id": "pre-1",
        "kind": "set_var",
        "var_name": "tok",
        "value": smp_pre_step
    }]);

    let mut req_smu_post_step = sample_request("r-smu-post", "SMU Post", "https://example.com/f");
    req_smu_post_step["post_steps"] = json!([{
        "id": "post-1",
        "kind": "api_call",
        "api_key": "hook",
        "override_body": smu_post_step
    }]);

    let token_cases = vec![
        (
            "smp in request header",
            smp_header,
            json!({ "requests": [req_smp_header], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
        (
            "smu in request body",
            smu_body,
            json!({ "requests": [req_smu_body], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
        (
            "smp in request url",
            smp_url,
            json!({ "requests": [req_smp_url], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
        (
            "smu in request query",
            smu_query,
            json!({ "requests": [req_smu_query], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
        (
            "smp in non-secret env default_value",
            smp_env,
            json!({
                "requests": [],
                "environments": [{
                    "slug": "dev-local",
                    "name": "Dev Local",
                    "scope": "local",
                    "is_default": false,
                    "variables": [{ "key": "PUBLIC_NOTE", "default_value": smp_env, "is_secret": false, "description": "" }]
                }],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            }),
        ),
        (
            "smu in non-secret bank var value",
            smu_bank,
            json!({
                "requests": [],
                "environments": [],
                "bank": {
                    "datasources": [],
                    "sets": [{
                        "slug": "tokens",
                        "name": "Tokens",
                        "description": "",
                        "is_builtin": false,
                        "variables": [{ "key": "note", "name": "note", "value": smu_bank, "is_secret": false, "source": "manual" }],
                        "operations": []
                    }]
                },
                "updated_at": ""
            }),
        ),
        (
            "smp in pre_steps",
            smp_pre_step,
            json!({ "requests": [req_smp_pre_step], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
        (
            "smu in post_steps",
            smu_post_step,
            json!({ "requests": [req_smu_post_step], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
    ];

    for (label, secret, space) in token_cases {
        let (st, res) = api_call(
            &state,
            Method::POST,
            "/api/personal/sync/push",
            Some(&users.alice_jwt),
            Some(json!({ "space": space, "base_hashes": base_hashes })),
        )
        .await;
        assert_rejected_without_echo(st, &res, secret, label);
    }

    // 2. PEM private keys in request body, non-secret env value, non-secret bank var, and pre_steps
    let pkcs8_pem_marker = "MIIEvgIBADANBgkqhkiG9w0BAQEFAASCB";
    let rsa_pem_marker = "MIIEowIBAAKCAQEA1234567890";
    let ec_pem_marker = "MHcCAQEEI1234567890abcdef";
    let pkcs8_pem = format!("-----BEGIN PRIVATE KEY-----\n{pkcs8_pem_marker}\n-----END PRIVATE KEY-----");
    let rsa_pem = format!("-----BEGIN RSA PRIVATE KEY-----\n{rsa_pem_marker}\n-----END RSA PRIVATE KEY-----");
    let ec_pem = format!("-----BEGIN EC PRIVATE KEY-----\n{ec_pem_marker}\n-----END EC PRIVATE KEY-----");

    let mut req_pem_body = sample_request("r-pem-body", "PEM Body", "https://example.com/pem");
    req_pem_body["body_mode"] = json!("raw");
    req_pem_body["body"] = json!(pkcs8_pem);

    let mut req_pem_step = sample_request("r-pem-step", "PEM Step", "https://example.com/pem2");
    req_pem_step["pre_steps"] = json!([{
        "id": "pre-pem",
        "kind": "set_var",
        "var_name": "k",
        "value": ec_pem
    }]);

    let pem_cases = vec![
        (
            "PEM private key in request body",
            pkcs8_pem_marker,
            json!({ "requests": [req_pem_body], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
        (
            "RSA PEM private key in non-secret env value",
            rsa_pem_marker,
            json!({
                "requests": [],
                "environments": [{
                    "slug": "pem-env",
                    "name": "PEM Env",
                    "scope": "local",
                    "is_default": false,
                    "variables": [{ "key": "CERT_BODY", "default_value": rsa_pem, "is_secret": false, "description": "" }]
                }],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            }),
        ),
        (
            "EC PEM private key in non-secret bank var",
            ec_pem_marker,
            json!({
                "requests": [],
                "environments": [],
                "bank": {
                    "datasources": [],
                    "sets": [{
                        "slug": "certs",
                        "name": "Certs",
                        "description": "",
                        "is_builtin": false,
                        "variables": [{ "key": "pem", "name": "pem", "value": ec_pem, "is_secret": false, "source": "manual" }],
                        "operations": []
                    }]
                },
                "updated_at": ""
            }),
        ),
        (
            "EC PEM private key in pre_steps",
            ec_pem_marker,
            json!({ "requests": [req_pem_step], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" }),
        ),
    ];

    for (label, secret, space) in pem_cases {
        let (st, res) = api_call(
            &state,
            Method::POST,
            "/api/personal/sync/push",
            Some(&users.alice_jwt),
            Some(json!({ "space": space, "base_hashes": base_hashes })),
        )
        .await;
        assert_rejected_without_echo(st, &res, secret, label);
    }

    // 3. Non-templated literal auth headers/query params and Bearer literals rejected
    let literal_cases = vec![
        (
            "Authorization Bearer literal",
            "sk_live_123",
            json!({ "headers": { "Authorization": "Bearer sk_live_123" } }),
        ),
        (
            "X-Api-Key literal",
            "secret123",
            json!({ "headers": { "X-Api-Key": "secret123" } }),
        ),
        (
            "Cookie literal",
            "raw_cookie_val",
            json!({ "headers": { "Cookie": "session=raw_cookie_val" } }),
        ),
        (
            "X-Auth-Token literal",
            "literal-auth-tok",
            json!({ "headers": { "X-Auth-Token": "literal-auth-tok" } }),
        ),
        (
            "sensitive query param api_key literal",
            "literal-query-key",
            json!({ "query": { "api_key": "literal-query-key" } }),
        ),
        (
            "non-sensitive header Bearer literal",
            "sk_live_custom_hdr",
            json!({ "headers": { "X-Custom": "Bearer sk_live_custom_hdr" } }),
        ),
        (
            "request body Bearer literal",
            "sk_live_body_999",
            json!({ "body_mode": "json", "body": r#"{"auth":"Bearer sk_live_body_999"}"# }),
        ),
        (
            "request url Bearer literal",
            "sk_live_url_888",
            json!({ "url": "https://example.com/hook?auth=Bearer sk_live_url_888" }),
        ),
        (
            "pre_steps Bearer literal",
            "sk_live_step_777",
            json!({
                "pre_steps": [{
                    "id": "s-bearer",
                    "kind": "set_var",
                    "var_name": "hdr",
                    "value": "Bearer sk_live_step_777"
                }]
            }),
        ),
        (
            "Authorization Bearer Jinja string literal bypass",
            "sk_live_REAL_SECRET",
            json!({ "headers": { "Authorization": "Bearer {{ 'sk_live_REAL_SECRET' }}" } }),
        ),
        (
            "bare single-quoted Bearer literal bypass",
            "sk_live_quoted",
            json!({ "headers": { "X-Custom": "Bearer 'sk_live_quoted'" } }),
        ),
        (
            "X-Api-Key Jinja string literal bypass",
            "secret123",
            json!({ "headers": { "X-Api-Key": "{{ 'secret123' }}" } }),
        ),
        (
            "Authorization bare dollar-brace secret bypass",
            "sk_live_REAL_SECRET",
            json!({ "headers": { "Authorization": "Bearer ${sk_live_REAL_SECRET}" } }),
        ),
        (
            "X-Api-Key fallback syntax bypass",
            "sk_live_fallback",
            json!({ "headers": { "X-Api-Key": "${env.API_KEY:sk_live_fallback}" } }),
        ),
        (
            "request body Bearer Jinja string literal bypass",
            "sk_live_12345",
            json!({ "body_mode": "json", "body": r#"{"auth":"Bearer {{ 'sk_live_12345' }}"}"# }),
        ),
        (
            "request url Bearer Jinja string literal bypass",
            "sk_live_12345",
            json!({ "url": "https://example.com/hook?auth=Bearer {{ 'sk_live_12345' }}" }),
        ),
        (
            "pre_steps Bearer Jinja string literal bypass",
            "sk_live_12345",
            json!({
                "pre_steps": [{
                    "id": "s-jinja-bypass",
                    "kind": "set_var",
                    "var_name": "hdr",
                    "value": "Bearer {{ 'sk_live_12345' }}"
                }]
            }),
        ),
        (
            "PEM private key inside header key never echoes",
            "MII_KEY_IN_HEADER_NAME",
            json!({
                "headers": {
                    "X-Api-Key------BEGIN PRIVATE KEY-----MII_KEY_IN_HEADER_NAME": "placeholder"
                }
            }),
        ),
    ];

    for (idx, (label, secret, patch)) in literal_cases.into_iter().enumerate() {
        let mut req = sample_request(&format!("r-lit-{idx}"), label, "https://example.com/lit");
        for (k, v) in patch.as_object().unwrap() {
            req[k] = v.clone();
        }
        let (st, res) = api_call(
            &state,
            Method::POST,
            "/api/personal/sync/push",
            Some(&users.alice_jwt),
            Some(json!({
                "space": { "requests": [req], "environments": [], "bank": { "datasources": [], "sets": [] }, "updated_at": "" },
                "base_hashes": base_hashes
            })),
        )
        .await;
        assert_rejected_without_echo(st, &res, secret, label);
    }

    // 4. Templated placeholders in sensitive headers/query/body/steps succeed (200 OK)
    let mut templated_req = sample_request("r-ok-tpl", "Templated Auth", "https://example.com/ok");
    templated_req["headers"] = json!({
        "Authorization": "Bearer ${env.API_TOKEN}",
        "X-Api-Key": "${vars.auth.key}",
        "Cookie": "{{ vars.session_cookie }}"
    });
    templated_req["query"] = json!({ "api_key": "${env.QUERY_KEY}" });
    templated_req["body_mode"] = json!("json");
    templated_req["body"] = json!(r#"{"hdr":"Bearer ${env.API_TOKEN}"}"#);
    templated_req["pre_steps"] = json!([{
        "id": "pre-ok",
        "kind": "set_var",
        "var_name": "auth_hdr",
        "value": "Bearer {{ vars.api_token }}"
    }]);

    let (st, ok_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [
                    templated_req,
                    {
                        "id": "r-ok-tpl-jinja",
                        "folder_path": "/orders",
                        "protocol": "http",
                        "method": "GET",
                        "url": "https://example.com/ok2",
                        "name": "Templated Auth Jinja",
                        "description": "",
                        "headers": {
                            "X-Api-Key": "{{ vars.auth.key }}"
                        },
                        "query": {},
                        "body_mode": "none",
                        "auth": { "kind": "none" },
                        "pre_steps": [],
                        "post_steps": [],
                        "assertions": [],
                        "sort_order": 0
                    }
                ],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": base_hashes
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "templated auth request must succeed: {ok_res}");

    // Verify rejected secret strings never leaked into audit logs
    let audit_texts: Vec<String> = sqlx::query_scalar("SELECT detail::text FROM simmock_audit_logs")
        .fetch_all(&db.pool)
        .await
        .unwrap();
    for forbidden in [
        smp_header,
        smu_body,
        smp_url,
        smu_query,
        smp_env,
        smu_bank,
        smp_pre_step,
        smu_post_step,
        pkcs8_pem_marker,
        rsa_pem_marker,
        ec_pem_marker,
        "sk_live_123",
        "secret123",
        "raw_cookie_val",
        "literal-auth-tok",
        "literal-query-key",
        "sk_live_custom_hdr",
        "sk_live_body_999",
        "sk_live_url_888",
        "sk_live_step_777",
        "sk_live_REAL_SECRET",
        "sk_live_quoted",
        "sk_live_fallback",
        "sk_live_12345",
        "MII_KEY_IN_HEADER_NAME",
    ] {
        for detail in &audit_texts {
            assert!(!detail.contains(forbidden), "audit log leaked {forbidden}");
        }
    }

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_blocks_empty_push_without_base_hashes() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (st, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "init pull failed: {init}");

    let seed = json!({
        "requests": [
            sample_request("req-1", "One", "https://example.com/1"),
            sample_request("req-2", "Two", "https://example.com/2"),
            sample_request("req-3", "Three", "https://example.com/3")
        ],
        "environments": [],
        "bank": { "datasources": [], "sets": [] },
        "updated_at": ""
    });
    let (st, pushed) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": seed, "base_hashes": init["base_hashes"] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "seed 3 requests failed: {pushed}");

    // Empty space with conflict_strategy="local" and NO base_hashes must be rejected with 409.
    let (st, err_res) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": empty_space(),
            "conflict_strategy": "local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "expected 409 without base_hashes: {err_res}");
    assert_eq!(err_res["error"]["code"].as_str(), Some("server.sync_base_required"));

    let (st, pulled) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "pull after rejected push failed: {pulled}");
    assert_eq!(
        pulled["space"]["requests"].as_array().unwrap().len(),
        3,
        "remote requests must remain intact after missing base_hashes rejection"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_requires_confirm_deletes_and_confirm_replace() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (_, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;

    let seed = json!({
        "requests": [
            sample_request("req-1", "One", "https://example.com/1"),
            sample_request("req-2", "Two", "https://example.com/2"),
            sample_request("req-3", "Three", "https://example.com/3")
        ],
        "environments": [],
        "bank": { "datasources": [], "sets": [] },
        "updated_at": ""
    });
    let (st, seeded) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": seed, "base_hashes": init["base_hashes"] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "seed push failed: {seeded}");
    let base_hashes = seeded["base_hashes"].clone();

    // 1. force_local without confirm_replace -> 409 server.sync_confirm_replace_required
    let (st, force_err) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": empty_space(),
            "base_hashes": base_hashes,
            "conflict_strategy": "force_local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "expected 409 for force_local without confirm_replace: {force_err}");
    assert_eq!(
        force_err["error"]["code"].as_str(),
        Some("server.sync_confirm_replace_required")
    );

    // 2. Old base_hashes + empty space + local without confirm_deletes -> 409 server.sync_confirm_deletes_required
    let (st, del_err) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": empty_space(),
            "base_hashes": base_hashes,
            "conflict_strategy": "local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "expected 409 without confirm_deletes: {del_err}");
    assert_eq!(
        del_err["error"]["code"].as_str(),
        Some("server.sync_confirm_deletes_required")
    );
    let pending = del_err["pending_delete_keys"].as_array().unwrap();
    assert_eq!(pending.len(), 3, "expected 3 pending_delete_keys: {del_err}");
    assert!(del_err["plan"].is_object(), "expected plan in 409 response: {del_err}");

    let (st, still_there) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(still_there["space"]["requests"].as_array().unwrap().len(), 3);

    // 3. Resend with confirm_deletes: true -> 200 OK, deletes executed, audit log records deleted_keys + pre_delete_entity_count
    let (st, del_ok) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": empty_space(),
            "base_hashes": base_hashes,
            "conflict_strategy": "local",
            "confirm_deletes": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "expected 200 with confirm_deletes=true: {del_ok}");
    assert_eq!(del_ok["space"]["requests"].as_array().unwrap().len(), 0);

    let audit_detail: Value = sqlx::query_scalar(
        "SELECT detail FROM simmock_audit_logs WHERE actor_id = $1 AND action = 'personal_sync.push' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(users.alice_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(audit_detail["pre_delete_entity_count"].as_u64(), Some(4));
    assert_eq!(
        audit_detail["deleted_keys"],
        json!(["request:req-1", "request:req-2", "request:req-3"])
    );

    // 4. Small legitimate delete (1 of 3 requests, matching base_hashes) is exempt without confirm_deletes
    let (st, reseeded) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({ "space": seed, "base_hashes": del_ok["base_hashes"] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "reseed failed: {reseeded}");
    let partial_space = json!({
        "requests": [
            sample_request("req-1", "One", "https://example.com/1"),
            sample_request("req-2", "Two", "https://example.com/2")
        ],
        "environments": [],
        "bank": { "datasources": [], "sets": [] },
        "updated_at": ""
    });
    let (st, small_del_ok) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": partial_space,
            "base_hashes": reseeded["base_hashes"],
            "conflict_strategy": "local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "small legitimate delete should be exempt: {small_del_ok}");
    assert_eq!(small_del_ok["space"]["requests"].as_array().unwrap().len(), 2);

    let small_audit: Value = sqlx::query_scalar(
        "SELECT detail FROM simmock_audit_logs WHERE actor_id = $1 AND action = 'personal_sync.push' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(users.alice_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(small_audit["deleted_keys"], json!(["request:req-3"]));
    assert_eq!(small_audit["pre_delete_entity_count"].as_u64(), Some(4));

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_prefer_local_preserves_remote_modified_request() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    let (_, init) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    let init_base = init["base_hashes"].clone();

    // Device A pushes R1 starting from init_base
    let (st, res_a) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("R1", "Device A R1", "https://example.com/r1")],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": init_base
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "device A push R1 failed: {res_a}");

    // Device B (still on pre-R1 init_base) pushes only R2 with conflict_strategy="local".
    // R1 is RemoteModified so PreferLocal MUST keep remote R1 alongside local R2.
    let (st, res_b) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("R2", "Device B R2", "https://example.com/r2")],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": init_base,
            "conflict_strategy": "local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "device B push R2 with local failed: {res_b}");
    let mut ids: Vec<&str> = res_b["space"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, vec!["R1", "R2"], "R1 must be preserved alongside R2: {res_b}");

    // Confirm GET /api/personal/sync matches
    let (st, pulled) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mut pulled_ids: Vec<&str> = pulled["space"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    pulled_ids.sort_unstable();
    assert_eq!(pulled_ids, vec!["R1", "R2"]);

    // Verify force_local with confirm_replace=true + confirm_deletes=true replaces intentionally
    let (st, force_ok) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("R2", "Device B Only", "https://example.com/r2")],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": init_base,
            "conflict_strategy": "force_local",
            "confirm_replace": true,
            "confirm_deletes": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "confirmed force_local replace should succeed: {force_ok}");
    let remaining: Vec<&str> = force_ok["space"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(remaining, vec!["R2"]);

    // Deleting the sole remaining request (1/1 = 100% > 50%, excluding empty global) requires confirmation
    let (st, sole_del_err) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "space": {
                "requests": [sample_request("R3", "Only R3", "https://example.com/r3")],
                "environments": [],
                "bank": { "datasources": [], "sets": [] },
                "updated_at": ""
            },
            "base_hashes": force_ok["base_hashes"],
            "conflict_strategy": "local"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "deleting sole user request must require confirm_deletes: {sole_del_err}");
    assert_eq!(
        sole_del_err["error"]["code"].as_str(),
        Some("server.sync_confirm_deletes_required")
    );
    assert_eq!(sole_del_err["pending_delete_keys"], json!(["request:R2"]));

    db.cleanup().await;
}

#[tokio::test]
async fn personal_sync_incremental_tombstones_readonly_pull_and_pagination() {
    let db = TempPgDb::create().await;
    let state = build_state(&db);
    let users = seed_users_and_tokens(&state).await;

    // 1. Health check advertises incremental-1 protocol.
    let (st, health) = api_call(&state, Method::GET, "/api/health", None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(health["personal_sync_protocol"], "incremental-1");

    // 2. GET /api/personal/sync is strictly read-only (does NOT insert built-in global row).
    let (st, pull0) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync",
        Some(&users.alice_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "readonly pull failed: {pull0}");
    assert_eq!(pull0["revision"].as_i64(), Some(0));
    assert_eq!(pull0["deleted_entity_keys"], json!([]));
    assert!(pull0["space"]["bank"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["slug"] == "global" && s["is_builtin"] == true));
    let db_set_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_bank_variable_sets WHERE owner_user_id = $1",
    )
    .bind(users.alice_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(db_set_count, 0, "GET /api/personal/sync must NOT write DB");

    // 3. Summary endpoint enforces user auth (`smp_` -> 403) and returns lightweight counts.
    let (st, _) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync/summary",
        Some(&users.smp_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, summary0) = api_call(
        &state,
        Method::GET,
        "/api/personal/sync/summary",
        Some(&users.alice_smu),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(summary0["revision"].as_i64(), Some(0));

    // 4. Device A pushes r1 + r2 + local env + server env incrementally.
    let (st, push_a) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_smu),
        Some(json!({
            "upserts": [
                { "entity_key": "request:r1", "payload": sample_request("r1", "R1", "https://example.com/1") },
                { "entity_key": "request:r2", "payload": sample_request("r2", "R2", "https://example.com/2") },
                {
                    "entity_key": "env:dev-local",
                    "payload": {
                        "slug": "dev-local", "name": "Dev Local", "scope": "local", "is_default": false,
                        "variables": [{ "key": "LOCAL_ONLY", "default_value": "yes", "is_secret": false, "description": "" }]
                    }
                },
                {
                    "entity_key": "env:team-srv",
                    "payload": {
                        "slug": "team-srv", "name": "Team Server", "scope": "server", "is_default": false,
                        "variables": [{ "key": "SRV_HOST", "default_value": "https://api.example.com", "is_secret": false, "description": "" }]
                    }
                }
            ],
            "deletes": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "device A incremental push failed: {push_a}");
    let rev_a = push_a["revision"].as_i64().unwrap();
    let base_a = push_a["base_hashes"].clone();
    assert!(rev_a >= 3);

    // Confirm `scope='local'` personal env was NEVER written to DB.
    let env_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT slug, scope FROM simmock_personal_environments WHERE owner_user_id = $1",
    )
    .bind(users.alice_id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(env_rows, vec![("team-srv".to_string(), "server".to_string())]);

    // 5. Non-empty remote with missing base_revision AND empty base_hashes -> 409 server.sync_base_required.
    let (st, no_base_err) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_smu),
        Some(json!({
            "upserts": [
                { "entity_key": "request:r-unbased", "payload": sample_request("r-unbased", "Unbased", "https://example.com/u") }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(no_base_err["error"]["code"], "server.sync_base_required");

    // 6. Device B incrementally upserts r3 only -> r1 and r2 remain intact!
    let (st, push_b) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "base_revision": rev_a,
            "base_hashes": base_a,
            "upserts": [
                { "entity_key": "request:r3", "payload": sample_request("r3", "R3", "https://example.com/3") }
            ],
            "deletes": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "device B incremental push failed: {push_b}");
    let req_ids: Vec<String> = push_b["space"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(req_ids, vec!["r1", "r2", "r3"]);
    let rev_b = push_b["revision"].as_i64().unwrap();
    assert!(rev_b > rev_a);

    // 7. Device B explicitly deletes r1 -> tombstone written and reported in deleted_entity_keys.
    let (st, del_b) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_jwt),
        Some(json!({
            "base_revision": rev_b,
            "base_hashes": push_b["base_hashes"],
            "upserts": [],
            "deletes": ["request:r1"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "device B explicit delete failed: {del_b}");
    assert!(del_b["deleted_entity_keys"]
        .as_array()
        .unwrap()
        .iter()
        .any(|k| k == "request:r1"));
    let rev_del = del_b["revision"].as_i64().unwrap();
    assert!(rev_del > rev_b);

    // 8. Stale Device A tries to upsert deleted r1 using old base_revision/base_hashes -> 409 (no resurrection).
    let (st, res_conflict) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_smu),
        Some(json!({
            "base_revision": rev_a,
            "base_hashes": base_a,
            "upserts": [
                { "entity_key": "request:r1", "payload": sample_request("r1", "Stale Revive", "https://example.com/1-stale") }
            ],
            "deletes": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "stale upsert of deleted entity must conflict: {res_conflict}");
    assert_eq!(res_conflict["error"]["code"], "server.sync_conflict");

    // With prefer_remote, tombstone wins and r1 stays deleted.
    let (st, res_remote) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_smu),
        Some(json!({
            "base_revision": rev_a,
            "base_hashes": base_a,
            "conflict_strategy": "prefer_remote",
            "upserts": [
                { "entity_key": "request:r1", "payload": sample_request("r1", "Stale Revive", "https://example.com/1-stale") }
            ],
            "deletes": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "prefer_remote failed: {res_remote}");
    let after_ids: Vec<String> = res_remote["space"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(after_ids, vec!["r2", "r3"]);

    // 9. Opportunistic cleanup removes expired >1d desktop auth codes and >30d tombstones on push.
    sqlx::query(
        r#"
        INSERT INTO simmock_desktop_auth_codes (
            user_id, code_hash, code_challenge, code_challenge_method,
            redirect_uri, token_name, token_ttl_days, expires_at
        )
        VALUES ($1, repeat('f', 64), 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'S256',
                'http://127.0.0.1:4000/callback', 'old-code', 90, NOW() - INTERVAL '2 days')
        "#,
    )
    .bind(users.alice_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO simmock_personal_sync_revisions (
            owner_user_id, entity_kind, entity_key, canonical_hash, revision_no, deleted_at, seq
        )
        VALUES ($1, 'request', 'request:expired-tomb', repeat('0', 64), 1, NOW() - INTERVAL '31 days', 1)
        "#,
    )
    .bind(users.alice_id)
    .execute(&db.pool)
    .await
    .unwrap();

    let (st, cleanup_push) = api_call(
        &state,
        Method::POST,
        "/api/personal/sync/push",
        Some(&users.alice_smu),
        Some(json!({
            "base_revision": rev_del,
            "base_hashes": del_b["base_hashes"],
            "upserts": [
                { "entity_key": "request:r4", "payload": sample_request("r4", "R4", "https://example.com/4") }
            ],
            "deletes": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "cleanup push failed: {cleanup_push}");

    let old_codes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_desktop_auth_codes WHERE code_hash = repeat('f', 64)",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(old_codes, 0);
    let old_tombs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM simmock_personal_sync_revisions WHERE owner_user_id = $1 AND entity_key = 'request:expired-tomb'",
    )
    .bind(users.alice_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(old_tombs, 0);

    // 10. GET /api/auth/tokens supports limit/offset and returns X-Total-Count header.
    let mut svc = SimMockHttpService::new(state.clone());
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/auth/tokens?limit=1&offset=0")
        .header(AUTHORIZATION, format!("Bearer {}", users.alice_jwt))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = svc.call(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let total_hdr = resp
        .headers()
        .get("x-total-count")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .expect("X-Total-Count header must be present");
    assert!(total_hdr >= 1);

    db.cleanup().await;
}
