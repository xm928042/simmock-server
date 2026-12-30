use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use url::Url;
use uuid::Uuid;

use simmock_server::config::validate_postgres_url;
use simmock_server::db::run_migrations;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";

const EXPECTED_TABLES: [&str; 49] = [
    // Domain 1: Identity, RBAC, Audit & System Settings (8)
    "simmock_users",
    "simmock_user_tokens",
    "simmock_desktop_auth_codes",
    "simmock_projects",
    "simmock_project_members",
    "simmock_project_tokens",
    "simmock_audit_logs",
    "simmock_system_settings",
    // Domain 2: Assets & Dual-Track Environments (7)
    "simmock_environments",
    "simmock_directories",
    "simmock_apis",
    "simmock_api_examples",
    "simmock_example_versions",
    "simmock_storage_objects",
    "simmock_assets",
    // Domain 3: Data Bank (7)
    "simmock_datasource_presets",
    "simmock_datasource_preset_grants",
    "simmock_data_sources",
    "simmock_datasource_user_grants",
    "simmock_bank_variable_sets",
    "simmock_bank_variables",
    "simmock_bank_operations",
    // Domain 4: Sync & Personal Space (5)
    "simmock_sync_revisions",
    "simmock_personal_requests",
    "simmock_personal_environments",
    "simmock_personal_data_sources",
    "simmock_personal_sync_revisions",
    // Domain 5: Request Logs (1)
    "simmock_request_logs",
    // Domain 6: AI Workflow Engine (19)
    "simmock_ai_configs",
    "simmock_ai_config_user_prefs",
    "simmock_ai_config_user_grants",
    "simmock_user_ai_permissions",
    "simmock_ai_conversations",
    "simmock_ai_messages",
    "simmock_ai_capability_grants",
    "simmock_ai_actions",
    "simmock_ai_usage",
    "simmock_ai_images",
    "simmock_ai_workflow_tasks",
    "simmock_ai_workflow_steps",
    "simmock_ai_workflow_plan_history",
    "simmock_ai_workflow_approval_records",
    "simmock_ai_workflow_effect_scopes",
    "simmock_ai_workflow_effects",
    "simmock_ai_workflow_effect_generations",
    "simmock_confirm_token_bindings",
    "simmock_confirm_token_uses",
    // Domain 7: Collaboration Comments (2)
    "simmock_comments",
    "simmock_comment_images",
];

fn replace_db_name(base_url: &Url, db_name: &str) -> String {
    let mut u = base_url.clone();
    u.set_path(&format!("/{db_name}"));
    u.to_string()
}

async fn fetch_logical_tables(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        r#"
        SELECT c.relname::text
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = 'public'
          AND c.relkind IN ('r', 'p')
          AND NOT c.relispartition
          AND c.relname <> '_sqlx_migrations'
        ORDER BY c.relname
        "#,
    )
    .fetch_all(pool)
    .await
    .expect("query logical tables")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ColumnMeta {
    table_name: String,
    ordinal_position: i32,
    column_name: String,
    data_type: String,
    udt_name: String,
    is_nullable: String,
    column_default: Option<String>,
}

async fn fetch_columns(pool: &PgPool, tables: &[String]) -> Vec<ColumnMeta> {
    let rows = sqlx::query(
        r#"
        SELECT
            table_name::text,
            ROW_NUMBER() OVER (PARTITION BY table_name ORDER BY ordinal_position)::int4 AS ordinal_position,
            column_name::text,
            data_type::text,
            udt_name::text,
            is_nullable::text,
            column_default::text
        FROM information_schema.columns
        WHERE table_schema = 'public'
          AND table_name = ANY($1)
        ORDER BY table_name, ordinal_position
        "#,
    )
    .bind(tables)
    .fetch_all(pool)
    .await
    .expect("query columns");

    rows.into_iter()
        .map(|r| ColumnMeta {
            table_name: r.get("table_name"),
            ordinal_position: r.get("ordinal_position"),
            column_name: r.get("column_name"),
            data_type: r.get("data_type"),
            udt_name: r.get("udt_name"),
            is_nullable: r.get("is_nullable"),
            column_default: r.get("column_default"),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IndexMeta {
    tablename: String,
    indexname: String,
    indexdef: String,
}

async fn fetch_indexes(pool: &PgPool, tables: &[String]) -> Vec<IndexMeta> {
    let rows = sqlx::query(
        r#"
        SELECT
            tablename::text,
            indexname::text,
            indexdef::text
        FROM pg_indexes
        WHERE schemaname = 'public'
          AND tablename = ANY($1)
        ORDER BY tablename, indexname
        "#,
    )
    .bind(tables)
    .fetch_all(pool)
    .await
    .expect("query indexes");

    rows.into_iter()
        .map(|r| IndexMeta {
            tablename: r.get("tablename"),
            indexname: r.get("indexname"),
            indexdef: r.get("indexdef"),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConstraintMeta {
    table_name: String,
    conname: String,
    contype: String,
    definition: String,
}

async fn fetch_constraints(pool: &PgPool, tables: &[String]) -> Vec<ConstraintMeta> {
    let rows = sqlx::query(
        r#"
        SELECT
            cls.relname::text AS table_name,
            con.conname::text AS conname,
            con.contype::text AS contype,
            pg_get_constraintdef(con.oid, true)::text AS definition
        FROM pg_constraint con
        JOIN pg_class cls ON cls.oid = con.conrelid
        JOIN pg_namespace ns ON ns.oid = cls.relnamespace
        WHERE ns.nspname = 'public'
          AND cls.relname = ANY($1)
          AND NOT cls.relispartition
        ORDER BY cls.relname, con.conname, con.contype::text
        "#,
    )
    .bind(tables)
    .fetch_all(pool)
    .await
    .expect("query constraints");

    rows.into_iter()
        .map(|r| ConstraintMeta {
            table_name: r.get("table_name"),
            conname: r.get("conname"),
            contype: r.get("contype"),
            definition: r.get("definition"),
        })
        .collect()
}

async fn fetch_function_def(pool: &PgPool, fn_name: &str) -> String {
    sqlx::query_scalar(
        r#"
        SELECT pg_get_functiondef(p.oid)::text
        FROM pg_proc p
        JOIN pg_namespace n ON n.oid = p.pronamespace
        WHERE n.nspname = 'public'
          AND p.proname = $1
        "#,
    )
    .bind(fn_name)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|e| panic!("query function {fn_name} definition: {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TriggerMeta {
    table_name: String,
    tgname: String,
    definition: String,
}

async fn fetch_triggers(pool: &PgPool, tables: &[String]) -> Vec<TriggerMeta> {
    let rows = sqlx::query(
        r#"
        SELECT
            cls.relname::text AS table_name,
            tg.tgname::text AS tgname,
            pg_get_triggerdef(tg.oid, true)::text AS definition
        FROM pg_trigger tg
        JOIN pg_class cls ON cls.oid = tg.tgrelid
        JOIN pg_namespace ns ON ns.oid = cls.relnamespace
        WHERE ns.nspname = 'public'
          AND cls.relname = ANY($1)
          AND NOT tg.tgisinternal
        ORDER BY cls.relname, tg.tgname
        "#,
    )
    .bind(tables)
    .fetch_all(pool)
    .await
    .expect("query triggers");

    rows.into_iter()
        .map(|r| TriggerMeta {
            table_name: r.get("table_name"),
            tgname: r.get("tgname"),
            definition: r.get("definition"),
        })
        .collect()
}

async fn verify_partition_behavior(pool: &PgPool, label: &str) {
    for parent in ["simmock_request_logs"] {
        let relkind: String = sqlx::query_scalar(
            r#"
            SELECT c.relkind::text
            FROM pg_class c
            JOIN pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = 'public' AND c.relname = $1
            "#,
        )
        .bind(parent)
        .fetch_one(pool)
        .await
        .expect("query partitioned table relkind");
        assert_eq!(relkind, "p", "[{label}] {parent} must be partitioned table");

        let default_name = format!("{parent}_default");
        let bound_expr: String = sqlx::query_scalar(
            r#"
            SELECT pg_get_expr(c.relpartbound, c.oid)::text
            FROM pg_class c
            JOIN pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = 'public' AND c.relname = $1 AND c.relispartition
            "#,
        )
        .bind(&default_name)
        .fetch_one(pool)
        .await
        .expect("query default partition bound");
        assert_eq!(
            bound_expr, "DEFAULT",
            "[{label}] {default_name} must be DEFAULT partition"
        );
    }

    // Idempotent monthly partition creation for simmock_request_logs
    let part_1: String = sqlx::query_scalar(
        "SELECT simmock_ensure_monthly_partition('simmock_request_logs', DATE '2026-12-01')",
    )
    .fetch_one(pool)
    .await
    .expect("create dec 2026 request logs partition first call");
    let part_2: String = sqlx::query_scalar(
        "SELECT simmock_ensure_monthly_partition('simmock_request_logs', DATE '2026-12-15')",
    )
    .fetch_one(pool)
    .await
    .expect("create dec 2026 request logs partition second call");
    assert_eq!(part_1, "simmock_request_logs_p202612");
    assert_eq!(part_2, "simmock_request_logs_p202612");

    // Insert row into Dec 2026 and verify partition routing
    sqlx::query(
        r#"
        INSERT INTO simmock_request_logs (protocol, request_method, request_path, response_status, created_at)
        VALUES ('http', 'GET', '/parity-check', 200, '2026-12-15T12:00:00Z'::timestamptz)
        "#,
    )
    .execute(pool)
    .await
    .expect("insert row into simmock_request_logs dec 2026 partition");

    let part_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM simmock_request_logs_p202612")
        .fetch_one(pool)
        .await
        .expect("count rows in simmock_request_logs_p202612");
    assert_eq!(part_count, 1, "[{label}] row must land in dec 2026 partition");

    // Whitelist enforcement against non-whitelisted / decommissioned / injection table names
    for bad_name in [
        "simmock_users",
        "simmock_load_reports",
        "simmock_request_logs; DROP TABLE simmock_users;--",
    ] {
        let res = sqlx::query_scalar::<_, String>(
            "SELECT simmock_ensure_monthly_partition($1, DATE '2026-12-01')",
        )
        .bind(bad_name)
        .fetch_one(pool)
        .await;
        assert!(
            res.is_err(),
            "[{label}] illegal table name `{bad_name}` must be rejected"
        );
    }
}

#[tokio::test]
async fn migration_and_root_schema_sql_are_100_percent_identical() {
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
    let db_mig = format!("simmock_parity_mig_{}", &suffix[..12]);
    let db_ddl = format!("simmock_parity_ddl_{}", &suffix[..12]);

    sqlx::query(&format!("CREATE DATABASE \"{db_mig}\""))
        .execute(&admin_pool)
        .await
        .expect("create temp migration database");
    sqlx::query(&format!("CREATE DATABASE \"{db_ddl}\""))
        .execute(&admin_pool)
        .await
        .expect("create temp ddl database");

    let url_mig = replace_db_name(&base_url, &db_mig);
    let url_ddl = replace_db_name(&base_url, &db_ddl);

    let test_handle = tokio::spawn(async move {
        let pool_mig = PgPoolOptions::new()
            .max_connections(4)
            .connect(&url_mig)
            .await
            .expect("connect to migration temp db");
        let pool_ddl = PgPoolOptions::new()
            .max_connections(4)
            .connect(&url_ddl)
            .await
            .expect("connect to ddl temp db");

        run_migrations(&pool_mig)
            .await
            .expect("run sqlx migrations on temp db");

        let root_ddl = include_str!("../../simmock_schema.sql");
        sqlx::raw_sql(root_ddl)
            .execute(&pool_ddl)
            .await
            .expect("execute root simmock_schema.sql on temp db");

        // 1. Compare all 49 logical table names
        let mut expected_sorted: Vec<String> =
            EXPECTED_TABLES.iter().map(|s| (*s).to_string()).collect();
        expected_sorted.sort();
        assert_eq!(expected_sorted.len(), 49);

        let tables_mig = fetch_logical_tables(&pool_mig).await;
        let tables_ddl = fetch_logical_tables(&pool_ddl).await;
        assert_eq!(tables_mig, tables_ddl, "logical table lists diverged");
        assert_eq!(
            tables_mig, expected_sorted,
            "logical table list does not match expected 49 tables"
        );

        // 2. Compare all columns, types, nullability, defaults
        let cols_mig = fetch_columns(&pool_mig, &expected_sorted).await;
        let cols_ddl = fetch_columns(&pool_ddl, &expected_sorted).await;
        assert_eq!(cols_mig, cols_ddl, "column metadata diverged");

        // 3. Compare all indexes and constraints
        let idx_mig = fetch_indexes(&pool_mig, &expected_sorted).await;
        let idx_ddl = fetch_indexes(&pool_ddl, &expected_sorted).await;
        assert_eq!(idx_mig, idx_ddl, "index definitions diverged");

        let con_mig = fetch_constraints(&pool_mig, &expected_sorted).await;
        let con_ddl = fetch_constraints(&pool_ddl, &expected_sorted).await;
        assert_eq!(con_mig, con_ddl, "constraint definitions diverged");

        // Explicit verification of GIN, pg_trgm, and bank_variables partial unique indexes
        let trgm_indexes: Vec<&str> = [
            "ix_simmock_users_username_trgm",
            "ix_simmock_users_display_name_trgm",
            "ix_simmock_projects_code_trgm",
            "ix_simmock_projects_name_trgm",
            "ix_simmock_apis_path_trgm",
            "ix_simmock_apis_name_trgm",
        ]
        .into_iter()
        .collect();
        for trgm_idx in trgm_indexes {
            let found = idx_mig
                .iter()
                .find(|i| i.indexname == trgm_idx)
                .unwrap_or_else(|| panic!("missing pg_trgm index {trgm_idx}"));
            assert!(
                found.indexdef.contains("USING gin") && found.indexdef.contains("gin_trgm_ops"),
                "index {trgm_idx} must use GIN gin_trgm_ops: {}",
                found.indexdef
            );
        }

        for partial_idx in [
            "uq_simmock_bank_variable_sets_project_slug",
            "uq_simmock_bank_variable_sets_owner_slug",
        ] {
            let found = idx_mig
                .iter()
                .find(|i| i.indexname == partial_idx)
                .unwrap_or_else(|| panic!("missing partial unique index {partial_idx}"));
            assert!(
                found.indexdef.contains("CREATE UNIQUE INDEX") && found.indexdef.contains("WHERE"),
                "index {partial_idx} must be a partial unique index: {}",
                found.indexdef
            );
        }

        for gin_idx in [
            "ix_simmock_personal_requests_payload_gin",
            "ix_simmock_personal_environments_variables_gin",
            "ix_simmock_bank_operations_http_config_gin",
        ] {
            let found = idx_mig
                .iter()
                .find(|i| i.indexname == gin_idx)
                .unwrap_or_else(|| panic!("missing GIN index {gin_idx}"));
            assert!(
                found.indexdef.contains("USING gin"),
                "index {gin_idx} must use GIN: {}",
                found.indexdef
            );
        }

        // Verify simmock_bank_variables CASCADE foreign keys (project, set) and UNIQUE (set_id, name)
        let bank_var_fks: Vec<&ConstraintMeta> = con_mig
            .iter()
            .filter(|c| c.table_name == "simmock_bank_variables" && c.contype == "f")
            .collect();
        assert_eq!(
            bank_var_fks.len(),
            2,
            "simmock_bank_variables must have 2 FKs (project, set)"
        );
        for fk in bank_var_fks {
            assert!(
                fk.definition.contains("ON DELETE CASCADE"),
                "FK {} must cascade on delete: {}",
                fk.conname,
                fk.definition
            );
        }
        assert!(
            con_mig.iter().any(|c| {
                c.table_name == "simmock_bank_variables"
                    && c.contype == "u"
                    && c.definition == "UNIQUE (set_id, name)"
            }),
            "simmock_bank_variables must have UNIQUE (set_id, name)"
        );
        assert!(
            !cols_mig
                .iter()
                .any(|c| c.table_name == "simmock_bank_variables"
                    && matches!(c.column_name.as_str(), "scope" | "api_id")),
            "simmock_bank_variables must not retain scope or api_id columns"
        );

        // Verify personal environments & datasources carry no secret columns
        assert!(
            !cols_mig
                .iter()
                .any(|c| c.table_name == "simmock_personal_environments"
                    && (c.column_name.contains("secret")
                        || c.column_name.contains("password")
                        || c.column_name.contains("ciphertext"))),
            "simmock_personal_environments must not store secret columns"
        );
        assert!(
            cols_mig
                .iter()
                .any(|c| c.table_name == "simmock_personal_data_sources"
                    && c.column_name == "secret_ref"),
            "simmock_personal_data_sources must include secret_ref"
        );
        assert!(
            !cols_mig
                .iter()
                .any(|c| c.table_name == "simmock_personal_data_sources"
                    && (c.column_name.contains("ciphertext")
                        || c.column_name.contains("password"))),
            "simmock_personal_data_sources must not store ciphertext or password columns"
        );

        // Verify function definitions and triggers parity
        for fn_name in [
            "simmock_ensure_monthly_partition",
            "simmock_enforce_bank_set_project_match",
        ] {
            let fn_mig = fetch_function_def(&pool_mig, fn_name).await;
            let fn_ddl = fetch_function_def(&pool_ddl, fn_name).await;
            assert_eq!(fn_mig, fn_ddl, "function {fn_name} diverged");
        }
        let trg_mig = fetch_triggers(&pool_mig, &expected_sorted).await;
        let trg_ddl = fetch_triggers(&pool_ddl, &expected_sorted).await;
        assert_eq!(trg_mig, trg_ddl, "trigger definitions diverged");
        assert!(
            trg_mig.iter().any(|t| {
                t.table_name == "simmock_bank_variables"
                    && t.tgname == "trg_simmock_bank_variables_set_project_match"
            }),
            "missing trigger trg_simmock_bank_variables_set_project_match"
        );
        assert!(
            trg_mig.iter().any(|t| {
                t.table_name == "simmock_bank_operations"
                    && t.tgname == "trg_simmock_bank_operations_set_project_match"
            }),
            "missing trigger trg_simmock_bank_operations_set_project_match"
        );
        assert!(
            con_mig.iter().any(|c| {
                c.table_name == "simmock_bank_operations"
                    && c.contype == "f"
                    && c.conname == "simmock_bank_operations_personal_datasource_id_fkey"
                    && c.definition.contains("ON DELETE CASCADE")
            }),
            "simmock_bank_operations must have personal_datasource_id ON DELETE CASCADE FK"
        );

        // 4. Verify partitioned tables, default partitions, idempotent partition creation & whitelist
        verify_partition_behavior(&pool_mig, "migrations").await;
        verify_partition_behavior(&pool_ddl, "simmock_schema.sql").await;

        pool_mig.close().await;
        pool_ddl.close().await;
    });

    let test_result = test_handle.await;

    // Always drop both temporary databases cleanly
    let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_mig}\" WITH (FORCE)"))
        .execute(&admin_pool)
        .await;
    let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_ddl}\" WITH (FORCE)"))
        .execute(&admin_pool)
        .await;
    admin_pool.close().await;

    if let Err(join_err) = test_result {
        std::panic::resume_unwind(join_err.into_panic());
    }
}

#[tokio::test]
async fn migration_0006_resolves_bank_var_collisions_and_splits_sync_revisions() {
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
    let db_name = format!("simmock_mig0006_{}", &suffix[..12]);
    sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
        .execute(&admin_pool)
        .await
        .expect("create temp migration 0006 database");

    let db_url = replace_db_name(&base_url, &db_name);

    let test_handle = tokio::spawn(async move {
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect(&db_url)
            .await
            .expect("connect to temp db");

        // Apply only migrations 0001..=0005 first
        let mut migrator = sqlx::migrate!("./migrations");
        migrator.migrations.to_mut().retain(|m| m.version <= 5);
        migrator
            .run(&pool)
            .await
            .expect("run baseline migrations 0001..=0005");

        // Seed user, project, and two APIs
        let user_id = Uuid::new_v4();
        let project_id = Uuid::new_v4();
        let api_1_id = Uuid::new_v4();
        let api_2_id = Uuid::new_v4();

        sqlx::query(
            "INSERT INTO simmock_users (id, username, password_hash) VALUES ($1, 'mig_user', 'hash')",
        )
        .bind(user_id)
        .execute(&pool)
        .await
        .expect("seed user");

        sqlx::query(
            "INSERT INTO simmock_projects (id, code, name, owner_id) VALUES ($1, 'mig_proj', 'Mig Proj', $2)",
        )
        .bind(project_id)
        .bind(user_id)
        .execute(&pool)
        .await
        .expect("seed project");

        sqlx::query(
            "INSERT INTO simmock_apis (id, project_id, protocol, method, path, name) VALUES ($1, $2, 'http', 'GET', '/one', 'One'), ($3, $2, 'http', 'GET', '/two', 'Two')",
        )
        .bind(api_1_id)
        .bind(project_id)
        .bind(api_2_id)
        .execute(&pool)
        .await
        .expect("seed apis");

        // Seed colliding bank variables: global + chained suffix + two colliding api rows + max-length collision
        let long_name = "a".repeat(120);
        let var_global_id = Uuid::new_v4();
        let var_chained_id = Uuid::new_v4();
        let var_api1_id = Uuid::new_v4();
        let var_api2_id = Uuid::new_v4();
        let var_long_global_id = Uuid::new_v4();
        let var_long_api_id = Uuid::new_v4();

        sqlx::query(
            r#"
            INSERT INTO simmock_bank_variables
                (id, project_id, key, name, scope, api_id, value, is_secret, created_at)
            VALUES
                ($1, $7, 'k_global', 'token', 'global', NULL, 'global-val', FALSE, '2026-01-01T00:00:01Z'),
                ($2, $7, 'k_chained', 'token_api_2', 'global', NULL, 'chained-val', FALSE, '2026-01-01T00:00:02Z'),
                ($3, $7, 'k_api1', 'token', 'api', $8, 'api1-val', FALSE, '2026-01-01T00:00:03Z'),
                ($4, $7, 'k_api2', 'token', 'api', $9, 'api2-val', FALSE, '2026-01-01T00:00:04Z'),
                ($5, $7, 'k_long_g', $10, 'global', NULL, 'long-global-val', FALSE, '2026-01-01T00:00:05Z'),
                ($6, $7, 'k_long_a', $10, 'api', $8, 'long-api-val', FALSE, '2026-01-01T00:00:06Z')
            "#,
        )
        .bind(var_global_id)
        .bind(var_chained_id)
        .bind(var_api1_id)
        .bind(var_api2_id)
        .bind(var_long_global_id)
        .bind(var_long_api_id)
        .bind(project_id)
        .bind(api_1_id)
        .bind(api_2_id)
        .bind(&long_name)
        .execute(&pool)
        .await
        .expect("seed colliding bank variables");

        // Seed legacy bank operation (http_call)
        let op_id = Uuid::new_v4();
        let http_cfg = serde_json::json!({
            "method": "GET",
            "url": "https://example.com/health"
        });
        sqlx::query(
            r#"
            INSERT INTO simmock_bank_operations
                (id, project_id, key, name, op_type, http_config)
            VALUES ($1, $2, 'op_health', 'Health Check', 'http_call', $3)
            "#,
        )
        .bind(op_id)
        .bind(project_id)
        .bind(&http_cfg)
        .execute(&pool)
        .await
        .expect("seed legacy bank operation");

        // Seed legacy sync revisions ('bank' and 'api')
        sqlx::query(
            r#"
            INSERT INTO simmock_sync_revisions (project_id, entity_kind, entity_key, canonical_hash)
            VALUES
                ($1, 'bank', 'bank', repeat('a', 64)),
                ($1, 'api', 'api:http:GET:/one', repeat('b', 64))
            "#,
        )
        .bind(project_id)
        .execute(&pool)
        .await
        .expect("seed legacy sync revisions");

        // Execute full migrations (applies 0006)
        run_migrations(&pool)
            .await
            .expect("apply full migrations including 0006");

        // 1. Project has exactly 1 built-in global set
        let sets = sqlx::query(
            "SELECT id, slug, is_builtin, owner_user_id FROM simmock_bank_variable_sets WHERE project_id = $1",
        )
        .bind(project_id)
        .fetch_all(&pool)
        .await
        .expect("query backfilled sets");
        assert_eq!(sets.len(), 1, "project must have exactly one backfilled global set");
        let global_set_id: Uuid = sets[0].get("id");
        let slug: String = sets[0].get("slug");
        let is_builtin: bool = sets[0].get("is_builtin");
        let owner_user_id: Option<Uuid> = sets[0].get("owner_user_id");
        assert_eq!(slug, "global");
        assert!(is_builtin);
        assert!(owner_user_id.is_none());

        // 2. All 6 bank variables survive in global set with deterministic disambiguated names
        let vars = sqlx::query(
            "SELECT id, set_id, name, value FROM simmock_bank_variables WHERE project_id = $1 ORDER BY created_at",
        )
        .bind(project_id)
        .fetch_all(&pool)
        .await
        .expect("query migrated bank variables");
        assert_eq!(vars.len(), 6, "no bank variables may be dropped");
        let by_id: std::collections::HashMap<Uuid, (Uuid, String, String)> = vars
            .into_iter()
            .map(|r| {
                (
                    r.get("id"),
                    (r.get("set_id"), r.get("name"), r.get("value")),
                )
            })
            .collect();

        for (id, (set_id, name, _val)) in &by_id {
            assert_eq!(*set_id, global_set_id, "var {id} must belong to global set");
            assert!(name.chars().count() <= 120, "name {name} exceeded 120 chars");
        }
        assert_eq!(by_id[&var_global_id].1, "token");
        assert_eq!(by_id[&var_global_id].2, "global-val");
        assert_eq!(by_id[&var_chained_id].1, "token_api_2");
        assert_eq!(by_id[&var_api1_id].1, "token_api_3");
        assert_eq!(by_id[&var_api1_id].2, "api1-val");
        assert_eq!(by_id[&var_api2_id].1, "token_api_4");
        assert_eq!(by_id[&var_api2_id].2, "api2-val");
        assert_eq!(by_id[&var_long_global_id].1, long_name);
        assert_ne!(by_id[&var_long_api_id].1, long_name);
        assert_eq!(by_id[&var_long_api_id].2, "long-api-val");

        // 3. Legacy bank operation is attached to global set with http_config intact
        let op_row = sqlx::query(
            "SELECT set_id, op_type, http_config FROM simmock_bank_operations WHERE id = $1",
        )
        .bind(op_id)
        .fetch_one(&pool)
        .await
        .expect("query migrated bank operation");
        assert_eq!(op_row.get::<Uuid, _>("set_id"), global_set_id);
        assert_eq!(op_row.get::<String, _>("op_type"), "http_call");
        assert_eq!(op_row.get::<serde_json::Value, _>("http_config"), http_cfg);

        // 4. Sync revisions: legacy 'bank' removed, 'api' preserved, CHECK enforces split kinds
        let rev_kinds: Vec<String> = sqlx::query_scalar(
            "SELECT entity_kind FROM simmock_sync_revisions WHERE project_id = $1 ORDER BY entity_kind",
        )
        .bind(project_id)
        .fetch_all(&pool)
        .await
        .expect("query sync revision kinds");
        assert_eq!(rev_kinds, vec!["api".to_string()]);

        let bank_insert = sqlx::query(
            "INSERT INTO simmock_sync_revisions (project_id, entity_kind, entity_key, canonical_hash) VALUES ($1, 'bank', 'bank', repeat('c', 64))",
        )
        .bind(project_id)
        .execute(&pool)
        .await;
        assert!(bank_insert.is_err(), "legacy entity_kind='bank' must be rejected");

        for valid_kind in ["bank_ds", "bank_set"] {
            sqlx::query(
                "INSERT INTO simmock_sync_revisions (project_id, entity_kind, entity_key, canonical_hash) VALUES ($1, $2, $3, repeat('d', 64))",
            )
            .bind(project_id)
            .bind(valid_kind)
            .bind(format!("{valid_kind}:item"))
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("entity_kind='{valid_kind}' must be accepted: {e}"));
        }

        // 5. Set invariants: owner XOR, builtin global, slug regex & reserved words
        for (label, sql) in [
            (
                "both project_id and owner_user_id",
                "INSERT INTO simmock_bank_variable_sets (project_id, owner_user_id, slug, name) VALUES ($1, $2, 'x1', 'X1')",
            ),
            (
                "neither project_id nor owner_user_id",
                "INSERT INTO simmock_bank_variable_sets (project_id, owner_user_id, slug, name) VALUES (NULL, NULL, 'x2', 'X2')",
            ),
            (
                "global with is_builtin=false",
                "INSERT INTO simmock_bank_variable_sets (project_id, slug, name, is_builtin) VALUES ($1, 'global', 'Dup', FALSE)",
            ),
            (
                "non-global with is_builtin=true",
                "INSERT INTO simmock_bank_variable_sets (project_id, slug, name, is_builtin) VALUES ($1, 'custom', 'Bad', TRUE)",
            ),
            (
                "invalid slug format",
                "INSERT INTO simmock_bank_variable_sets (project_id, slug, name) VALUES ($1, 'Bad-Slug', 'Bad')",
            ),
            (
                "reserved slug env",
                "INSERT INTO simmock_bank_variable_sets (project_id, slug, name) VALUES ($1, 'env', 'Env')",
            ),
            (
                "reserved slug interface",
                "INSERT INTO simmock_bank_variable_sets (project_id, slug, name) VALUES ($1, 'interface', 'If')",
            ),
        ] {
            let mut q = sqlx::query(sql);
            if sql.contains("$1") {
                q = q.bind(project_id);
            }
            if sql.contains("$2") {
                q = q.bind(user_id);
            }
            assert!(q.execute(&pool).await.is_err(), "set invariant failed: {label}");
        }

        // 6. Personal environment scope CHECK and personal datasource secret_ref
        sqlx::query(
            "INSERT INTO simmock_personal_environments (owner_user_id, slug, name, scope) VALUES ($1, 'dev', 'Dev', 'local'), ($1, 'prod', 'Prod', 'server')",
        )
        .bind(user_id)
        .execute(&pool)
        .await
        .expect("insert local/server personal environments");

        let bad_scope = sqlx::query(
            "INSERT INTO simmock_personal_environments (owner_user_id, slug, name, scope) VALUES ($1, 'bad', 'Bad', 'shared')",
        )
        .bind(user_id)
        .execute(&pool)
        .await;
        assert!(bad_scope.is_err(), "personal env scope CHECK must reject 'shared'");

        let personal_ds_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_personal_data_sources (owner_user_id, key, name, secret_ref) VALUES ($1, 'ds1', 'DS1', 'keychain://bank-ds/ds1') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("insert personal datasource with secret_ref");

        // 7. Ownership trigger on simmock_bank_variables & simmock_bank_operations + personal datasource FK/CHECK
        let project_b_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO simmock_projects (id, code, name, owner_id) VALUES ($1, 'mig_proj_b', 'Mig Proj B', $2)",
        )
        .bind(project_b_id)
        .bind(user_id)
        .execute(&pool)
        .await
        .expect("seed second project");

        let project_b_set_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_bank_variable_sets (project_id, slug, name, is_builtin) VALUES ($1, 'global', 'Global', TRUE) RETURNING id",
        )
        .bind(project_b_id)
        .fetch_one(&pool)
        .await
        .expect("create project B global set");

        let personal_set_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_bank_variable_sets (owner_user_id, slug, name, is_builtin) VALUES ($1, 'global', 'Global', TRUE) RETURNING id",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("create personal global set");

        let project_ds_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_data_sources (project_id, key, name) VALUES ($1, 'pds1', 'Proj DS') RETURNING id",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .expect("create project datasource");

        // All 3 invalid (project_id, set_id) combinations rejected on simmock_bank_variables
        for (label, pid, sid) in [
            ("var project_A -> project_B set", Some(project_id), project_b_set_id),
            ("var project_A -> personal set", Some(project_id), personal_set_id),
            ("var NULL project -> project set", None, global_set_id),
        ] {
            let res = sqlx::query(
                "INSERT INTO simmock_bank_variables (project_id, set_id, key, name, value) VALUES ($1, $2, 'bad_k', 'bad_n', 'v')",
            )
            .bind(pid)
            .bind(sid)
            .execute(&pool)
            .await;
            assert!(res.is_err(), "trigger must reject: {label}");
        }

        // All 3 invalid (project_id, set_id) combinations rejected on simmock_bank_operations
        for (label, pid, sid) in [
            ("op project_A -> project_B set", Some(project_id), project_b_set_id),
            ("op project_A -> personal set", Some(project_id), personal_set_id),
            ("op NULL project -> project set", None, global_set_id),
        ] {
            let res = sqlx::query(
                "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type) VALUES ($1, $2, 'bad_op', 'Bad Op', 'http_call')",
            )
            .bind(pid)
            .bind(sid)
            .execute(&pool)
            .await;
            assert!(res.is_err(), "trigger must reject: {label}");
        }

        // Valid UPDATE mismatch also rejected on both tables
        let upd_var = sqlx::query("UPDATE simmock_bank_variables SET set_id = $1 WHERE id = $2")
            .bind(project_b_set_id)
            .bind(var_global_id)
            .execute(&pool)
            .await;
        assert!(upd_var.is_err(), "trigger must reject UPDATE set_id mismatch on bank_variables");
        let upd_op = sqlx::query("UPDATE simmock_bank_operations SET set_id = $1 WHERE id = $2")
            .bind(personal_set_id)
            .bind(op_id)
            .execute(&pool)
            .await;
        assert!(upd_op.is_err(), "trigger must reject UPDATE set_id mismatch on bank_operations");

        // Valid personal bank variable & personal bank operations (db_query + http_call) succeed
        sqlx::query(
            "INSERT INTO simmock_bank_variables (project_id, set_id, key, name, value) VALUES (NULL, $1, 'p_var_k', 'p_token', 'p_val')",
        )
        .bind(personal_set_id)
        .execute(&pool)
        .await
        .expect("insert personal bank variable");

        sqlx::query(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type, personal_datasource_id) VALUES (NULL, $1, 'p_db_op', 'Personal DB', 'db_query', $2)",
        )
        .bind(personal_set_id)
        .bind(personal_ds_id)
        .execute(&pool)
        .await
        .expect("insert personal db_query bank operation");

        sqlx::query(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type, http_config) VALUES (NULL, $1, 'p_http_op', 'Personal HTTP', 'http_call', $2)",
        )
        .bind(personal_set_id)
        .bind(&http_cfg)
        .execute(&pool)
        .await
        .expect("insert personal http_call bank operation");

        // uq_simmock_bank_operations_set_key blocks duplicate key in same personal set
        let dup_personal_op = sqlx::query(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type) VALUES (NULL, $1, 'p_http_op', 'Dup HTTP', 'http_call')",
        )
        .bind(personal_set_id)
        .execute(&pool)
        .await;
        assert!(dup_personal_op.is_err(), "uq_simmock_bank_operations_set_key must block duplicate");

        // Cross-domain datasource/op_type mismatches rejected
        for (label, pid, sid, op_type, ds_id, pds_id) in [
            ("http_call with project datasource", Some(project_id), global_set_id, "http_call", Some(project_ds_id), None),
            ("http_call with personal datasource", None, personal_set_id, "http_call", None, Some(personal_ds_id)),
            ("project db_query with personal datasource", Some(project_id), global_set_id, "db_query", None, Some(personal_ds_id)),
            ("project db_query with both datasources", Some(project_id), global_set_id, "db_query", Some(project_ds_id), Some(personal_ds_id)),
            ("personal db_query with project datasource", None, personal_set_id, "db_query", Some(project_ds_id), None),
            ("personal db_query with no datasource", None, personal_set_id, "db_query", None, None),
        ] {
            let res = sqlx::query(
                "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type, datasource_id, personal_datasource_id) VALUES ($1, $2, 'x_op', 'Cross Op', $3, $4, $5)",
            )
            .bind(pid)
            .bind(sid)
            .bind(op_type)
            .bind(ds_id)
            .bind(pds_id)
            .execute(&pool)
            .await;
            assert!(res.is_err(), "CHECK must reject: {label}");
        }

        // Verify project datasource ON DELETE SET NULL still works on project db_query op
        let proj_op_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type, datasource_id) VALUES ($1, $2, 'proj_db_op', 'Proj DB', 'db_query', $3) RETURNING id",
        )
        .bind(project_id)
        .bind(global_set_id)
        .bind(project_ds_id)
        .fetch_one(&pool)
        .await
        .expect("insert project db_query op");
        sqlx::query("DELETE FROM simmock_data_sources WHERE id = $1")
            .bind(project_ds_id)
            .execute(&pool)
            .await
            .expect("delete project datasource should SET NULL cleanly");
        let after_ds: Option<Uuid> = sqlx::query_scalar(
            "SELECT datasource_id FROM simmock_bank_operations WHERE id = $1",
        )
        .bind(proj_op_id)
        .fetch_one(&pool)
        .await
        .expect("read project op datasource_id after delete");
        assert!(after_ds.is_none());

        // Verify personal datasource ON DELETE CASCADE deletes personal db_query op
        sqlx::query("DELETE FROM simmock_personal_data_sources WHERE id = $1")
            .bind(personal_ds_id)
            .execute(&pool)
            .await
            .expect("delete personal datasource should cascade");
        let rem_personal_db_ops: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM simmock_bank_operations WHERE set_id = $1 AND key = 'p_db_op'",
        )
        .bind(personal_set_id)
        .fetch_one(&pool)
        .await
        .expect("count personal db ops after cascade");
        assert_eq!(rem_personal_db_ops, 0);

        pool.close().await;
    });

    let test_result = test_handle.await;
    let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
        .execute(&admin_pool)
        .await;
    admin_pool.close().await;

    if let Err(join_err) = test_result {
        std::panic::resume_unwind(join_err.into_panic());
    }
}

#[tokio::test]
async fn migration_0006_to_0007_remediation_and_invariants() {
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
    let db_name = format!("simmock_mig0007_{}", &suffix[..12]);
    sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
        .execute(&admin_pool)
        .await
        .expect("create temp 0007 migration db");

    let db_url = replace_db_name(&base_url, &db_name);

    let test_handle = tokio::spawn(async move {
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect(&db_url)
            .await
            .expect("connect to temp db");

        // Apply only migrations 0001..=0006 first
        let mut migrator = sqlx::migrate!("./migrations");
        migrator.migrations.to_mut().retain(|m| m.version <= 6);
        migrator
            .run(&pool)
            .await
            .expect("run baseline migrations 0001..=0006");

        let user_a = Uuid::new_v4();
        let user_b = Uuid::new_v4();
        let project_id = Uuid::new_v4();

        sqlx::query(
            "INSERT INTO simmock_users (id, username, password_hash) VALUES ($1, 'u_a', 'hash'), ($2, 'u_b', 'hash')",
        )
        .bind(user_a)
        .bind(user_b)
        .execute(&pool)
        .await
        .expect("seed users");

        sqlx::query(
            "INSERT INTO simmock_projects (id, code, name, owner_id) VALUES ($1, 'p_0007', 'P 0007', $2)",
        )
        .bind(project_id)
        .bind(user_a)
        .execute(&pool)
        .await
        .expect("seed project");

        let set_global: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_bank_variable_sets (project_id, slug, name, is_builtin) VALUES ($1, 'global', 'Global', TRUE) RETURNING id",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .expect("seed global set");

        let set_custom: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_bank_variable_sets (project_id, slug, name, is_builtin) VALUES ($1, 'auth_set', 'Auth Set', FALSE) RETURNING id",
        )
        .bind(project_id)
        .fetch_one(&pool)
        .await
        .expect("seed custom set");

        let personal_set_a: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_bank_variable_sets (owner_user_id, slug, name, is_builtin) VALUES ($1, 'global', 'Global', TRUE) RETURNING id",
        )
        .bind(user_a)
        .fetch_one(&pool)
        .await
        .expect("seed personal set A");

        let ds_a: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_personal_data_sources (owner_user_id, key, name) VALUES ($1, 'ds_a', 'DS A') RETURNING id",
        )
        .bind(user_a)
        .fetch_one(&pool)
        .await
        .expect("seed personal ds A");

        let ds_b: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_personal_data_sources (owner_user_id, key, name) VALUES ($1, 'ds_b', 'DS B') RETURNING id",
        )
        .bind(user_b)
        .fetch_one(&pool)
        .await
        .expect("seed personal ds B");

        // Seed colliding (set_id, key) rows including chained `_k2` and max 128-char key
        let long_key = "k".repeat(128);
        let v1 = Uuid::new_v4();
        let v2 = Uuid::new_v4();
        let v3 = Uuid::new_v4();
        let vl1 = Uuid::new_v4();
        let vl2 = Uuid::new_v4();
        sqlx::query(
            r#"
            INSERT INTO simmock_bank_variables
                (id, project_id, set_id, key, name, value, is_secret, created_at)
            VALUES
                ($1, $6, $7, 'dup_k', 'n1', 'v1', FALSE, '2026-01-01T00:00:01Z'),
                ($2, $6, $7, 'dup_k_k2', 'n2', 'v2', FALSE, '2026-01-01T00:00:02Z'),
                ($3, $6, $7, 'dup_k', 'n3', 'v3', FALSE, '2026-01-01T00:00:03Z'),
                ($4, $6, $7, $8, 'nl1', 'vl1', FALSE, '2026-01-01T00:00:04Z'),
                ($5, $6, $7, $8, 'nl2', 'vl2', FALSE, '2026-01-01T00:00:05Z')
            "#,
        )
        .bind(v1)
        .bind(v2)
        .bind(v3)
        .bind(vl1)
        .bind(vl2)
        .bind(project_id)
        .bind(set_global)
        .bind(&long_key)
        .execute(&pool)
        .await
        .expect("seed colliding variable keys");

        // Seed legacy personal sync revisions including obsolete entity kinds
        sqlx::query(
            r#"
            INSERT INTO simmock_personal_sync_revisions
                (owner_user_id, entity_kind, entity_key, canonical_hash, updated_at)
            VALUES
                ($1, 'directory', 'dir:old', repeat('a', 64), '2026-01-01T00:00:01Z'),
                ($1, 'request', 'request:r1', repeat('b', 64), '2026-01-01T00:00:02Z'),
                ($1, 'environment', 'env:prod', repeat('c', 64), '2026-01-01T00:00:03Z')
            "#,
        )
        .bind(user_a)
        .execute(&pool)
        .await
        .expect("seed personal sync revisions");

        // Apply migration 0007
        run_migrations(&pool)
            .await
            .expect("apply migration 0007");

        // 1. Duplicate keys in same set were disambiguated deterministically and <= 128 chars
        let rows = sqlx::query("SELECT id, key FROM simmock_bank_variables WHERE set_id = $1")
            .bind(set_global)
            .fetch_all(&pool)
            .await
            .expect("fetch migrated bank vars");
        let keys: std::collections::HashMap<Uuid, String> =
            rows.into_iter().map(|r| (r.get("id"), r.get("key"))).collect();
        assert_eq!(keys[&v1], "dup_k");
        assert_eq!(keys[&v2], "dup_k_k2");
        assert_eq!(keys[&v3], "dup_k_k3");
        assert_eq!(keys[&vl1], long_key);
        assert_ne!(keys[&vl2], long_key);
        assert!(keys[&vl2].chars().count() <= 128);

        // uq_simmock_bank_variables_set_key rejects duplicate key in same set
        let dup_var_key = sqlx::query(
            "INSERT INTO simmock_bank_variables (project_id, set_id, key, name, value) VALUES ($1, $2, 'dup_k', 'n_new', 'x')",
        )
        .bind(project_id)
        .bind(set_global)
        .execute(&pool)
        .await;
        assert!(dup_var_key.is_err(), "uq_simmock_bank_variables_set_key must reject duplicate");

        // 2. Operations allow same key across sets, reject duplicate key within same set
        sqlx::query(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type) VALUES ($1, $2, 'shared_op', 'Global Op', 'http_call')",
        )
        .bind(project_id)
        .bind(set_global)
        .execute(&pool)
        .await
        .expect("insert op in global set");

        sqlx::query(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type) VALUES ($1, $2, 'shared_op', 'Auth Op', 'http_call')",
        )
        .bind(project_id)
        .bind(set_custom)
        .execute(&pool)
        .await
        .expect("same op key in another set must succeed after 0007");

        let dup_same_set = sqlx::query(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type) VALUES ($1, $2, 'shared_op', 'Dup Auth Op', 'http_call')",
        )
        .bind(project_id)
        .bind(set_custom)
        .execute(&pool)
        .await;
        assert!(dup_same_set.is_err(), "same op key within same set must fail");

        // 3. Trigger rejects cross-user personal_datasource_id on INSERT and UPDATE
        let own_op_id: Uuid = sqlx::query_scalar(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type, personal_datasource_id) VALUES (NULL, $1, 'own_db', 'Own DB', 'db_query', $2) RETURNING id",
        )
        .bind(personal_set_a)
        .bind(ds_a)
        .fetch_one(&pool)
        .await
        .expect("owned personal datasource must succeed");

        let cross_insert = sqlx::query(
            "INSERT INTO simmock_bank_operations (project_id, set_id, key, name, op_type, personal_datasource_id) VALUES (NULL, $1, 'cross_db', 'Cross DB', 'db_query', $2)",
        )
        .bind(personal_set_a)
        .bind(ds_b)
        .execute(&pool)
        .await
        .expect_err("trigger must reject cross-user personal_datasource_id INSERT");
        assert_eq!(
            cross_insert.as_database_error().and_then(|e| e.code().map(|c| c.into_owned())).as_deref(),
            Some("23514")
        );

        let cross_update = sqlx::query(
            "UPDATE simmock_bank_operations SET personal_datasource_id = $1 WHERE id = $2",
        )
        .bind(ds_b)
        .bind(own_op_id)
        .execute(&pool)
        .await
        .expect_err("trigger must reject cross-user personal_datasource_id UPDATE");
        assert_eq!(
            cross_update.as_database_error().and_then(|e| e.code().map(|c| c.into_owned())).as_deref(),
            Some("23514")
        );

        // 4. simmock_personal_sync_revisions cleaned obsolete kinds, backfilled seq, enforces CHECK
        let revs = sqlx::query(
            "SELECT entity_kind, entity_key, seq, deleted_at FROM simmock_personal_sync_revisions WHERE owner_user_id = $1 ORDER BY seq ASC",
        )
        .bind(user_a)
        .fetch_all(&pool)
        .await
        .expect("fetch personal sync revisions");
        assert_eq!(revs.len(), 2);
        assert_eq!(revs[0].get::<String, _>("entity_kind"), "request");
        assert_eq!(revs[0].get::<Option<i64>, _>("seq"), Some(1));
        assert!(revs[0].get::<Option<chrono::DateTime<chrono::Utc>>, _>("deleted_at").is_none());
        assert_eq!(revs[1].get::<String, _>("entity_kind"), "environment");
        assert_eq!(revs[1].get::<Option<i64>, _>("seq"), Some(2));

        let bad_kind = sqlx::query(
            "INSERT INTO simmock_personal_sync_revisions (owner_user_id, entity_kind, entity_key, canonical_hash, seq) VALUES ($1, 'directory', 'dir:x', repeat('0', 64), 3)",
        )
        .bind(user_a)
        .execute(&pool)
        .await;
        assert!(bad_kind.is_err(), "entity_kind CHECK must reject 'directory'");

        let bad_kind_asset = sqlx::query(
            "INSERT INTO simmock_personal_sync_revisions (owner_user_id, entity_kind, entity_key, canonical_hash, seq) VALUES ($1, 'asset', 'asset:x', repeat('0', 64), 3)",
        )
        .bind(user_a)
        .execute(&pool)
        .await;
        assert!(bad_kind_asset.is_err(), "entity_kind CHECK must reject 'asset'");

        pool.close().await;
    });

    let test_result = test_handle.await;
    let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
        .execute(&admin_pool)
        .await;
    admin_pool.close().await;

    if let Err(join_err) = test_result {
        std::panic::resume_unwind(join_err.into_panic());
    }
}
