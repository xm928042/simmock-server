use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

use crate::config::validate_postgres_url;
use crate::error::ServerError;

/// Creates a validated PostgreSQL connection pool.
pub async fn connect_pool(database_url: &str, max_connections: u32) -> Result<PgPool, ServerError> {
    validate_postgres_url(database_url)?;

    PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(database_url)
        .await
        .map_err(|err| {
            tracing::error!("Failed to connect to PostgreSQL pool: {}", err);
            ServerError::database_error()
        })
}

/// Applies embedded SQLx PostgreSQL migrations inside transactions.
pub async fn run_migrations(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        .map_err(|err| {
            tracing::error!("Failed to execute SQLx migrations: {}", err);
            ServerError::database_error()
        })
}

/// Checks PostgreSQL connectivity and verifies that the core schema is initialized.
pub async fn check_readiness(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::query("SELECT 1")
        .execute(pool)
        .await
        .map_err(|err| {
            tracing::error!("PostgreSQL readiness probe failed: {}", err);
            ServerError::service_unavailable(
                "数据库连接不可用",
                "Database connection is unavailable",
            )
        })?;

    let table_reg: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('simmock_users')::text")
            .fetch_one(pool)
            .await
            .map_err(|err| {
                tracing::error!("PostgreSQL schema readiness check failed: {}", err);
                ServerError::service_unavailable(
                    "数据库表结构尚未就绪",
                    "Database schema is not ready",
                )
            })?;

    if table_reg.is_none() {
        return Err(ServerError::service_unavailable(
            "数据库迁移尚未执行完成",
            "Database migrations have not been applied",
        ));
    }

    Ok(())
}
