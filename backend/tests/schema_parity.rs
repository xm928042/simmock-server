use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use url::Url;
use uuid::Uuid;

use simmock_server::config::validate_postgres_url;
use simmock_server::db::run_migrations;

const DEFAULT_TEST_DB_URL: &str =
    "postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test";

const EXPECTED_TABLES: [&str; 43] = [
    // Domain 1: Identity, RBAC, Audit & System Settings (6)
    "simmock_users",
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
    // Domain 3: Data Bank (6)
    "simmock_datasource_presets",
    "simmock_datasource_preset_grants",
    "simmock_data_sources",
    "simmock_datasource_user_grants",
    "simmock_bank_variables",
    "simmock_bank_operations",
    // Domain 4: Scenarios, Load Plans, Load Reports & Sync (4)
    "simmock_scenarios",
    "simmock_load_plans",
    "simmock_load_reports",
    "simmock_sync_revisions",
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
            ordinal_position::int4,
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

async fn fetch_partition_function_def(pool: &PgPool) -> String {
    sqlx::query_scalar(
        r#"
        SELECT pg_get_functiondef(p.oid)::text
        FROM pg_proc p
        JOIN pg_namespace n ON n.oid = p.pronamespace
        WHERE n.nspname = 'public'
          AND p.proname = 'simmock_ensure_monthly_partition'
        "#,
    )
    .fetch_one(pool)
    .await
    .expect("query simmock_ensure_monthly_partition definition")
}

async fn verify_partition_behavior(pool: &PgPool, label: &str) {
    for parent in ["simmock_request_logs", "simmock_load_reports"] {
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

    // Idempotent monthly partition creation for simmock_load_reports
    let lr_1: String = sqlx::query_scalar(
        "SELECT simmock_ensure_monthly_partition('simmock_load_reports', DATE '2026-12-01')",
    )
    .fetch_one(pool)
    .await
    .expect("create dec 2026 load reports partition first call");
    let lr_2: String = sqlx::query_scalar(
        "SELECT simmock_ensure_monthly_partition('simmock_load_reports', DATE '2026-12-20')",
    )
    .fetch_one(pool)
    .await
    .expect("create dec 2026 load reports partition second call");
    assert_eq!(lr_1, "simmock_load_reports_p202612");
    assert_eq!(lr_2, "simmock_load_reports_p202612");

    // Whitelist enforcement against non-whitelisted / injection table names
    for bad_name in [
        "simmock_users",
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

        // 1. Compare all 43 logical table names
        let mut expected_sorted: Vec<String> =
            EXPECTED_TABLES.iter().map(|s| (*s).to_string()).collect();
        expected_sorted.sort();
        assert_eq!(expected_sorted.len(), 43);

        let tables_mig = fetch_logical_tables(&pool_mig).await;
        let tables_ddl = fetch_logical_tables(&pool_ddl).await;
        assert_eq!(tables_mig, tables_ddl, "logical table lists diverged");
        assert_eq!(
            tables_mig, expected_sorted,
            "logical table list does not match expected 43 tables"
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
            "uq_simmock_bank_variables_global",
            "uq_simmock_bank_variables_api",
            "uq_simmock_bank_variables_scenario",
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

        // Verify simmock_bank_variables CASCADE foreign keys
        let bank_var_fks: Vec<&ConstraintMeta> = con_mig
            .iter()
            .filter(|c| c.table_name == "simmock_bank_variables" && c.contype == "f")
            .collect();
        assert_eq!(
            bank_var_fks.len(),
            3,
            "simmock_bank_variables must have 3 FKs (project, api, scenario)"
        );
        for fk in bank_var_fks {
            assert!(
                fk.definition.contains("ON DELETE CASCADE"),
                "FK {} must cascade on delete: {}",
                fk.conname,
                fk.definition
            );
        }

        // Verify partition function definition parity
        let fn_mig = fetch_partition_function_def(&pool_mig).await;
        let fn_ddl = fetch_partition_function_def(&pool_ddl).await;
        assert_eq!(fn_mig, fn_ddl, "partition helper function diverged");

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
