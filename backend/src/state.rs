use sqlx::PgPool;

use crate::config::ServerConfig;

/// Shared application state passed across all HTTP routers and middleware.
#[derive(Clone, Debug)]
pub struct AppState {
    pub pool: PgPool,
    pub config: ServerConfig,
}

impl AppState {
    /// Creates a new [`AppState`] wrapping a PostgreSQL pool and validated server config.
    #[must_use]
    pub fn new(pool: PgPool, config: ServerConfig) -> Self {
        Self { pool, config }
    }

    /// Returns a reference to the PostgreSQL connection pool.
    #[must_use]
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Returns a reference to the validated server configuration.
    #[must_use]
    pub fn config(&self) -> &ServerConfig {
        &self.config
    }
}
