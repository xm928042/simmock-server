use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{Duration, Utc};
use http::header::AUTHORIZATION;
use http::{HeaderMap, HeaderValue, StatusCode};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use url::Url;
use uuid::Uuid;

use simmock_server::audit::{record_audit_log, AuditActorType, AuditLogEntry};
use simmock_server::auth::{
    authenticate_request, authorize_project_access, resolve_project, validate_project_code,
    AuthPrincipal, ProjectRole, TokenScope,
};
use simmock_server::config::validate_postgres_url;
use simmock_server::crypto::{
    argon2id_raw, decrypt_with_aad, encrypt_with_aad, generate_project_token, hash_password,
    issue_jwt, issue_jwt_from_claims, verify_jwt, verify_password, JwtClaims,
};
use simmock_server::db::run_migrations;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";
const TEST_JWT_SECRET: &str = "integration-test-jwt-secret-key-2026";
const TEST_MASTER_KEY: &str = "integration-test-master-encryption-key-2026";

fn replace_db_name(base_url: &Url, db_name: &str) -> String {
    let mut u = base_url.clone();
    u.set_path(&format!("/{db_name}"));
    u.to_string()
}

struct TempPgDb {
    admin_pool: PgPool,
    pool: PgPool,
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
        let db_name = format!("simmock_auth_pg_{}", &suffix[..12]);

        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&admin_pool)
            .await
            .expect("create temp test database");

        let db_url = replace_db_name(&base_url, &db_name);
        let pool = match PgPoolOptions::new().max_connections(8).connect(&db_url).await {
            Ok(pool) => pool,
            Err(err) => {
                let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
                    .execute(&admin_pool)
                    .await;
                panic!("connect to temp test database failed: {err}");
            }
        };

        if let Err(err) = run_migrations(&pool).await {
            pool.close().await;
            let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
                .execute(&admin_pool)
                .await;
            panic!("run migrations on temp test database failed: {err}");
        }

        Self {
            admin_pool,
            pool,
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

fn bearer_headers(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).expect("valid header"),
    );
    headers
}

#[tokio::test]
async fn crypto_primitives_and_pg_auth_rbac_constraints() {
    let db = TempPgDb::create().await;
    let pool = db.pool.clone();

    let test_handle = tokio::spawn(async move {
        // ====================================================================
        // 1. Crypto invariants: Argon2id vector & tamper, AES-GCM AAD, JWT alg:none & exp
        // ====================================================================
        let tag = argon2id_raw(
            &[0x01u8; 32],
            &[0x02u8; 16],
            &[0x03u8; 8],
            &[0x04u8; 12],
            32,
            3,
            4,
            32,
        )
        .expect("RFC 9106 §5.3 Argon2id vector");
        assert_eq!(
            hex::encode(&*tag),
            "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"
        );

        let phc = hash_password("StrongPass!2026").expect("hash_password");
        assert!(verify_password("StrongPass!2026", &phc).expect("verify correct"));
        assert!(!verify_password("WrongPass!2026", &phc).expect("verify wrong"));
        let (phc_prefix, digest_b64) = phc.rsplit_once('$').expect("phc parts");
        let mut digest_chars: Vec<char> = digest_b64.chars().collect();
        digest_chars[0] = if digest_chars[0] == 'A' { 'B' } else { 'A' };
        let bad_phc = format!(
            "{phc_prefix}${}",
            digest_chars.into_iter().collect::<String>()
        );
        assert!(!verify_password("StrongPass!2026", &bad_phc).expect("tampered phc false"));
        assert!(verify_password("StrongPass!2026", "$argon2id$v=19$m=16,t=2$aa$bb").is_err());

        let ct = encrypt_with_aad(
            TEST_MASTER_KEY,
            "system_settings",
            "simmock_system_settings:global:secret_a",
            "top-secret-value",
        )
        .expect("encrypt_with_aad");
        assert_eq!(
            decrypt_with_aad(
                TEST_MASTER_KEY,
                "system_settings",
                "simmock_system_settings:global:secret_a",
                &ct
            )
            .expect("decrypt"),
            "top-secret-value"
        );
        assert_eq!(
            decrypt_with_aad(
                TEST_MASTER_KEY,
                "system_settings",
                "simmock_system_settings:global:secret_b",
                &ct
            )
            .unwrap_err()
            .code,
            "server.decryption_failed"
        );
        let (ct_prefix, ct_body) = ct.rsplit_once('.').expect("smenc parts");
        let mut ct_chars: Vec<char> = ct_body.chars().collect();
        ct_chars[0] = if ct_chars[0] == 'A' { 'B' } else { 'A' };
        let tampered_ct = format!("{ct_prefix}.{}", ct_chars.into_iter().collect::<String>());
        assert_eq!(
            decrypt_with_aad(
                TEST_MASTER_KEY,
                "system_settings",
                "simmock_system_settings:global:secret_a",
                &tampered_ct
            )
            .unwrap_err()
            .code,
            "server.decryption_failed"
        );

        // ====================================================================
        // 2. Seed users & projects in real PostgreSQL 16
        // ====================================================================
        let super_pw = hash_password("SuperAdmin#2026").expect("hash");
        let owner_pw = hash_password("OwnerPass#2026").expect("hash");
        let member_pw = hash_password("MemberPass#2026").expect("hash");
        let outsider_pw = hash_password("OutsiderPass#2026").expect("hash");
        let disabled_pw = hash_password("DisabledPass#2026").expect("hash");

        let super_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_users (username, password_hash, display_name, is_super_admin) VALUES ('superadmin', $1, 'Super Admin', TRUE) RETURNING id",
        )
        .bind(&super_pw)
        .fetch_one(&pool)
        .await
        .expect("insert superadmin");

        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_users (username, password_hash, display_name) VALUES ('alice_owner', $1, 'Alice') RETURNING id",
        )
        .bind(&owner_pw)
        .fetch_one(&pool)
        .await
        .expect("insert owner");

        let member_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_users (username, password_hash, display_name) VALUES ('bob_member', $1, 'Bob') RETURNING id",
        )
        .bind(&member_pw)
        .fetch_one(&pool)
        .await
        .expect("insert member");

        let outsider_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_users (username, password_hash, display_name) VALUES ('charlie_outsider', $1, 'Charlie') RETURNING id",
        )
        .bind(&outsider_pw)
        .fetch_one(&pool)
        .await
        .expect("insert outsider");

        let disabled_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_users (username, password_hash, display_name, is_disabled) VALUES ('dave_disabled', $1, 'Dave', TRUE) RETURNING id",
        )
        .bind(&disabled_pw)
        .fetch_one(&pool)
        .await
        .expect("insert disabled user");

        assert!(validate_project_code("proj-alpha").is_ok());
        assert_eq!(
            validate_project_code("api").unwrap_err().code,
            "server.reserved_project_code"
        );

        let proj_a_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_projects (code, name, owner_id, is_public, is_disabled) VALUES ('proj-alpha', 'Project Alpha', $1, FALSE, FALSE) RETURNING id",
        )
        .bind(owner_id)
        .fetch_one(&pool)
        .await
        .expect("insert proj_a");

        let proj_b_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_projects (code, name, owner_id, is_public, is_disabled) VALUES ('proj-public', 'Project Public', $1, TRUE, FALSE) RETURNING id",
        )
        .bind(owner_id)
        .fetch_one(&pool)
        .await
        .expect("insert proj_b");

        let proj_disabled_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_projects (code, name, owner_id, is_public, is_disabled) VALUES ('proj-disabled', 'Project Disabled', $1, TRUE, TRUE) RETURNING id",
        )
        .bind(owner_id)
        .fetch_one(&pool)
        .await
        .expect("insert proj_disabled");

        sqlx::query(
            "INSERT INTO simmock_project_members (project_id, user_id, role) VALUES ($1, $2, 'owner'), ($1, $3, 'member')",
        )
        .bind(proj_a_id)
        .bind(owner_id)
        .bind(member_id)
        .execute(&pool)
        .await
        .expect("insert proj_a members");

        sqlx::query(
            "INSERT INTO simmock_project_members (project_id, user_id, role) VALUES ($1, $2, 'owner')",
        )
        .bind(proj_b_id)
        .bind(owner_id)
        .execute(&pool)
        .await
        .expect("insert proj_b owner");

        sqlx::query(
            "INSERT INTO simmock_project_members (project_id, user_id, role) VALUES ($1, $2, 'owner')",
        )
        .bind(proj_disabled_id)
        .bind(owner_id)
        .execute(&pool)
        .await
        .expect("insert proj_disabled owner");

        let proj_a_by_uuid = resolve_project(&pool, &proj_a_id.to_string())
            .await
            .expect("resolve by uuid");
        let proj_a = resolve_project(&pool, "proj-alpha")
            .await
            .expect("resolve by code");
        assert_eq!(proj_a_by_uuid.id, proj_a.id);
        assert_eq!(
            resolve_project(&pool, "non-existent-project")
                .await
                .unwrap_err()
                .code,
            "server.not_found"
        );

        let proj_b = resolve_project(&pool, "proj-public").await.expect("proj_b");
        let proj_disabled = resolve_project(&pool, "proj-disabled")
            .await
            .expect("proj_disabled");

        // ====================================================================
        // 3. JWT authentication: alg:none, expiry, token_version revocation, disabled user
        // ====================================================================
        let member_jwt = issue_jwt(TEST_JWT_SECRET, member_id, "bob_member", false, 0, 3600)
            .expect("issue member jwt");
        let parts: Vec<&str> = member_jwt.split('.').collect();
        let none_hdr = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
        let alg_none_jwt = format!("{none_hdr}.{}.{}", parts[1], parts[2]);
        assert_eq!(
            verify_jwt(TEST_JWT_SECRET, &alg_none_jwt).unwrap_err().code,
            "server.jwt_invalid"
        );

        let now = Utc::now().timestamp();
        let expired_jwt = issue_jwt_from_claims(
            TEST_JWT_SECRET,
            &JwtClaims {
                sub: member_id,
                username: "bob_member".to_string(),
                is_super_admin: false,
                token_version: 0,
                iat: now - 100,
                exp: now - 5,
            },
        )
        .expect("issue expired jwt");
        assert_eq!(
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&expired_jwt))
                .await
                .unwrap_err()
                .code,
            "server.jwt_invalid"
        );

        let member_principal =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&member_jwt))
                .await
                .expect("authenticate member");
        assert!(matches!(member_principal, AuthPrincipal::User(_)));

        sqlx::query("UPDATE simmock_users SET token_version = token_version + 1 WHERE id = $1")
            .bind(member_id)
            .execute(&pool)
            .await
            .expect("bump token_version");
        let revoked_err =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&member_jwt))
                .await
                .unwrap_err();
        assert_eq!(revoked_err.code, "server.session_revoked");
        assert_eq!(revoked_err.status, StatusCode::UNAUTHORIZED);

        let member_jwt_v1 = issue_jwt(TEST_JWT_SECRET, member_id, "bob_member", false, 1, 3600)
            .expect("issue member jwt v1");
        let member_principal_v1 =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&member_jwt_v1))
                .await
                .expect("authenticate member v1");

        let disabled_jwt =
            issue_jwt(TEST_JWT_SECRET, disabled_id, "dave_disabled", false, 0, 3600)
                .expect("disabled jwt");
        let disabled_err =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&disabled_jwt))
                .await
                .unwrap_err();
        assert_eq!(disabled_err.code, "server.user_disabled");
        assert_eq!(disabled_err.status, StatusCode::FORBIDDEN);

        // ====================================================================
        // 4. User RBAC: member vs outsider vs public read-only vs disabled project vs super_admin
        // ====================================================================
        let outsider_jwt =
            issue_jwt(TEST_JWT_SECRET, outsider_id, "charlie_outsider", false, 0, 3600)
                .expect("outsider jwt");
        let outsider_principal =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&outsider_jwt))
                .await
                .expect("outsider auth");

        let super_jwt =
            issue_jwt(TEST_JWT_SECRET, super_id, "superadmin", true, 0, 3600).expect("super jwt");
        let super_principal =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&super_jwt))
                .await
                .expect("super auth");

        let owner_jwt =
            issue_jwt(TEST_JWT_SECRET, owner_id, "alice_owner", false, 0, 3600).expect("owner jwt");
        let owner_principal =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&owner_jwt))
                .await
                .expect("owner auth");

        assert!(
            authorize_project_access(&pool, &member_principal_v1, &proj_a, ProjectRole::Member)
                .await
                .is_ok()
        );
        assert_eq!(
            authorize_project_access(&pool, &member_principal_v1, &proj_a, ProjectRole::Admin)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );

        assert_eq!(
            authorize_project_access(&pool, &outsider_principal, &proj_a, ProjectRole::Viewer)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        let pub_access =
            authorize_project_access(&pool, &outsider_principal, &proj_b, ProjectRole::Viewer)
                .await
                .expect("outsider can read public project");
        assert!(pub_access.via_public_read);
        assert_eq!(pub_access.effective_role, ProjectRole::Viewer);
        assert_eq!(
            authorize_project_access(&pool, &outsider_principal, &proj_b, ProjectRole::Member)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );

        assert_eq!(
            authorize_project_access(&pool, &owner_principal, &proj_disabled, ProjectRole::Viewer)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        let super_disabled_access =
            authorize_project_access(&pool, &super_principal, &proj_disabled, ProjectRole::Owner)
                .await
                .expect("super_admin accesses disabled project");
        assert!(super_disabled_access.via_super_admin);

        // ====================================================================
        // 5. `smp_` project tokens: valid, read/write, cross-project 403, revoked, expired, disabled
        // ====================================================================
        let tok_read = generate_project_token();
        let tok_write = generate_project_token();
        let tok_revoked = generate_project_token();
        let tok_expired = generate_project_token();
        let tok_disabled_proj = generate_project_token();

        let future_ts = Utc::now() + Duration::hours(24);
        let past_ts = Utc::now() - Duration::minutes(5);
        let now_ts = Utc::now();

        for (project_id, name, tok, scope, expires_at, revoked_at) in [
            (proj_a_id, "ci-read", &tok_read, "read", Some(future_ts), None),
            (proj_a_id, "ci-write", &tok_write, "write", Some(future_ts), None),
            (
                proj_a_id,
                "ci-revoked",
                &tok_revoked,
                "write",
                Some(future_ts),
                Some(now_ts),
            ),
            (proj_a_id, "ci-expired", &tok_expired, "write", Some(past_ts), None),
            (
                proj_disabled_id,
                "disabled-proj-tok",
                &tok_disabled_proj,
                "write",
                Some(future_ts),
                None,
            ),
        ] {
            sqlx::query(
                "INSERT INTO simmock_project_tokens (project_id, name, token_prefix, token_hash, scopes, expires_at, revoked_at, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(project_id)
            .bind(name)
            .bind(&tok.prefix)
            .bind(&tok.token_hash)
            .bind(scope)
            .bind(expires_at)
            .bind(revoked_at)
            .bind(owner_id)
            .execute(&pool)
            .await
            .expect("insert project token");
        }

        // Valid read token
        let read_principal =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&tok_read.plaintext))
                .await
                .expect("valid read smp_ token");
        assert_eq!(
            read_principal.as_project_token().expect("token").scope,
            TokenScope::Read
        );
        assert!(
            authorize_project_access(&pool, &read_principal, &proj_a, ProjectRole::Viewer)
                .await
                .is_ok()
        );
        // Read token rejected for write (Member)
        assert_eq!(
            authorize_project_access(&pool, &read_principal, &proj_a, ProjectRole::Member)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        // Cross-project access even on public proj_b must be 403
        assert_eq!(
            authorize_project_access(&pool, &read_principal, &proj_b, ProjectRole::Viewer)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );

        // Valid write token: Viewer & Member ok, Admin & Owner 403 (no governance escalation)
        let write_principal =
            authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(&tok_write.plaintext))
                .await
                .expect("valid write smp_ token");
        assert!(
            authorize_project_access(&pool, &write_principal, &proj_a, ProjectRole::Member)
                .await
                .is_ok()
        );
        assert_eq!(
            authorize_project_access(&pool, &write_principal, &proj_a, ProjectRole::Admin)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            authorize_project_access(&pool, &write_principal, &proj_a, ProjectRole::Owner)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );
        // Write token cross-project 403
        assert_eq!(
            authorize_project_access(&pool, &write_principal, &proj_b, ProjectRole::Viewer)
                .await
                .unwrap_err()
                .status,
            StatusCode::FORBIDDEN
        );

        // Revoked / Expired / Unknown tokens -> 401 server.token_invalid
        for invalid_tok in [
            tok_revoked.plaintext.as_str(),
            tok_expired.plaintext.as_str(),
            "smp_nonexistent_token_000000000000000000000",
        ] {
            let err = authenticate_request(&pool, TEST_JWT_SECRET, &bearer_headers(invalid_tok))
                .await
                .unwrap_err();
            assert_eq!(err.code, "server.token_invalid");
            assert_eq!(err.status, StatusCode::UNAUTHORIZED);
        }

        // Disabled project token -> rejected (403)
        let dis_tok_err = authenticate_request(
            &pool,
            TEST_JWT_SECRET,
            &bearer_headers(&tok_disabled_proj.plaintext),
        )
        .await
        .unwrap_err();
        assert_eq!(dis_tok_err.status, StatusCode::FORBIDDEN);

        // ====================================================================
        // 6. Audit log insertion & secret scrubbing (both pool & transaction)
        // ====================================================================
        let mut tx = pool.begin().await.expect("begin tx");
        let audit_id = record_audit_log(
            &mut *tx,
            AuditLogEntry::from_principal(&owner_principal, "token.create", "project_token")
                .with_project_id(Some(proj_a_id))
                .with_target_id("tok-1")
                .with_detail(json!({
                    "token_prefix": tok_write.prefix,
                    "plaintext_token": tok_write.plaintext,
                    "password": "secret-password",
                    "note": format!("Bearer {}", tok_read.plaintext)
                }))
                .with_request_id(Some("req-audit-1".to_string()))
                .with_client_ip(Some("127.0.0.1".to_string())),
        )
        .await
        .expect("record audit log");
        tx.commit().await.expect("commit audit tx");

        let (stored_actor_type, stored_detail): (String, serde_json::Value) = sqlx::query_as(
            "SELECT actor_type, detail FROM simmock_audit_logs WHERE id = $1",
        )
        .bind(audit_id)
        .fetch_one(&pool)
        .await
        .expect("fetch audit log");
        assert_eq!(stored_actor_type, AuditActorType::User.as_str());
        assert_eq!(stored_detail["token_prefix"], tok_write.prefix);
        assert_eq!(stored_detail["plaintext_token"], "[REDACTED]");
        assert_eq!(stored_detail["password"], "[REDACTED]");
        assert!(!stored_detail["note"]
            .as_str()
            .expect("note str")
            .contains(&tok_read.plaintext));

        // ====================================================================
        // 7. `simmock_bank_variables`: 3 partial unique indexes + ON DELETE CASCADE
        // ====================================================================
        let api_1_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_apis (project_id, protocol, method, path, name) VALUES ($1, 'http', 'GET', '/users', 'Get Users') RETURNING id",
        )
        .bind(proj_a_id)
        .fetch_one(&pool)
        .await
        .expect("insert api_1");

        let api_2_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_apis (project_id, protocol, method, path, name) VALUES ($1, 'http', 'POST', '/users', 'Create User') RETURNING id",
        )
        .bind(proj_a_id)
        .fetch_one(&pool)
        .await
        .expect("insert api_2");

        let scen_1_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_scenarios (project_id, scenario_key, name) VALUES ($1, 'scen-1', 'Scenario 1') RETURNING id",
        )
        .bind(proj_a_id)
        .fetch_one(&pool)
        .await
        .expect("insert scen_1");

        let scen_2_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_scenarios (project_id, scenario_key, name) VALUES ($1, 'scen-2', 'Scenario 2') RETURNING id",
        )
        .bind(proj_a_id)
        .fetch_one(&pool)
        .await
        .expect("insert scen_2");

        // Same name 'shared_var' across global, api_1, api_2, scen_1, scen_2 must all succeed!
        sqlx::query(
            "INSERT INTO simmock_bank_variables (project_id, key, name, scope, value) VALUES ($1, 'k_global', 'shared_var', 'global', 'v0')",
        )
        .bind(proj_a_id)
        .execute(&pool)
        .await
        .expect("insert global bank var");

        // Duplicate global name in same project must fail (uq_simmock_bank_variables_global)
        assert!(
            sqlx::query(
                "INSERT INTO simmock_bank_variables (project_id, key, name, scope, value) VALUES ($1, 'k_global_2', 'shared_var', 'global', 'v_dup')",
            )
            .bind(proj_a_id)
            .execute(&pool)
            .await
            .is_err()
        );

        for (key, api_id) in [("k_api_1", api_1_id), ("k_api_2", api_2_id)] {
            sqlx::query(
                "INSERT INTO simmock_bank_variables (project_id, key, name, scope, api_id, value) VALUES ($1, $2, 'shared_var', 'api', $3, 'v_api')",
            )
            .bind(proj_a_id)
            .bind(key)
            .bind(api_id)
            .execute(&pool)
            .await
            .expect("insert api bank var");
        }

        // Duplicate api name under same api_1 must fail (uq_simmock_bank_variables_api)
        assert!(
            sqlx::query(
                "INSERT INTO simmock_bank_variables (project_id, key, name, scope, api_id, value) VALUES ($1, 'k_api_dup', 'shared_var', 'api', $2, 'v_dup')",
            )
            .bind(proj_a_id)
            .bind(api_1_id)
            .execute(&pool)
            .await
            .is_err()
        );

        for (key, scen_id) in [("k_scen_1", scen_1_id), ("k_scen_2", scen_2_id)] {
            sqlx::query(
                "INSERT INTO simmock_bank_variables (project_id, key, name, scope, scenario_id, value) VALUES ($1, $2, 'shared_var', 'scenario', $3, 'v_scen')",
            )
            .bind(proj_a_id)
            .bind(key)
            .bind(scen_id)
            .execute(&pool)
            .await
            .expect("insert scenario bank var");
        }

        // Duplicate scenario name under same scen_1 must fail (uq_simmock_bank_variables_scenario)
        assert!(
            sqlx::query(
                "INSERT INTO simmock_bank_variables (project_id, key, name, scope, scenario_id, value) VALUES ($1, 'k_scen_dup', 'shared_var', 'scenario', $2, 'v_dup')",
            )
            .bind(proj_a_id)
            .bind(scen_1_id)
            .execute(&pool)
            .await
            .is_err()
        );

        // Verify ON DELETE CASCADE for api_1 -> removes only api_1 variable (5 -> 4)
        sqlx::query("DELETE FROM simmock_apis WHERE id = $1")
            .bind(api_1_id)
            .execute(&pool)
            .await
            .expect("delete api_1");
        let after_api_del: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM simmock_bank_variables WHERE project_id = $1")
                .bind(proj_a_id)
                .fetch_one(&pool)
                .await
                .expect("count after api delete");
        assert_eq!(after_api_del, 4);

        // Verify ON DELETE CASCADE for scen_1 -> removes only scen_1 variable (4 -> 3)
        sqlx::query("DELETE FROM simmock_scenarios WHERE id = $1")
            .bind(scen_1_id)
            .execute(&pool)
            .await
            .expect("delete scen_1");
        let after_scen_del: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM simmock_bank_variables WHERE project_id = $1")
                .bind(proj_a_id)
                .fetch_one(&pool)
                .await
                .expect("count after scenario delete");
        assert_eq!(after_scen_del, 3);

        // Verify ON DELETE CASCADE for project -> removes all remaining bank variables (3 -> 0)
        sqlx::query("DELETE FROM simmock_projects WHERE id = $1")
            .bind(proj_a_id)
            .execute(&pool)
            .await
            .expect("delete proj_a");
        let after_proj_del: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM simmock_bank_variables WHERE project_id = $1")
                .bind(proj_a_id)
                .fetch_one(&pool)
                .await
                .expect("count after project delete");
        assert_eq!(after_proj_del, 0);

        // ====================================================================
        // 8. 4-way concurrent `simmock_ensure_monthly_partition` idempotency
        // ====================================================================
        for parent in ["simmock_request_logs", "simmock_load_reports"] {
            let mut handles = Vec::with_capacity(4);
            for _ in 0..4 {
                let p = pool.clone();
                let tbl = parent.to_string();
                handles.push(tokio::spawn(async move {
                    sqlx::query_scalar::<_, String>(
                        "SELECT simmock_ensure_monthly_partition($1, DATE '2027-02-18')",
                    )
                    .bind(&tbl)
                    .fetch_one(&p)
                    .await
                }));
            }

            let expected_part = format!("{parent}_p202702");
            for h in handles {
                let got = h
                    .await
                    .expect("join concurrent partition task")
                    .expect("partition function must succeed concurrently");
                assert_eq!(got, expected_part);
            }

            let count_parts: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'public' AND c.relname = $1 AND c.relispartition",
            )
            .bind(&expected_part)
            .fetch_one(&pool)
            .await
            .expect("verify single partition exists");
            assert_eq!(count_parts, 1);
        }
    });

    let join_res = test_handle.await;
    db.cleanup().await;

    if let Err(err) = join_res {
        std::panic::resume_unwind(err.into_panic());
    }
}
