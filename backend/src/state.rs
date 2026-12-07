use std::fmt;
use std::sync::Arc;

use simmock_runner::{BankConnectorConfig, BankConnectorManager};
use simmock_template::{OutboundCaller, OutboundPolicy, ServerStrictPolicy};
use sqlx::PgPool;

use crate::bank::ServerDbSecretProvider;
use crate::config::ServerConfig;

/// Shared application state passed across all HTTP routers and middleware.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: ServerConfig,
    pub outbound_policy: Arc<dyn OutboundPolicy>,
    pub bank_manager: Arc<BankConnectorManager>,
}

impl fmt::Debug for AppState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppState")
            .field("pool", &self.pool)
            .field("config", &self.config)
            .field("bank_manager", &self.bank_manager)
            .finish_non_exhaustive()
    }
}

impl AppState {
    /// Creates a new [`AppState`] with strict SSRF protection ([`ServerStrictPolicy`]).
    #[must_use]
    pub fn new(pool: PgPool, config: ServerConfig) -> Self {
        Self::with_outbound_policy(pool, config, Arc::new(ServerStrictPolicy::new()))
    }

    /// Creates a new [`AppState`] with a custom [`OutboundPolicy`] (used in integration tests).
    #[must_use]
    pub fn with_outbound_policy(
        pool: PgPool,
        config: ServerConfig,
        outbound_policy: Arc<dyn OutboundPolicy>,
    ) -> Self {
        let secret_provider = Arc::new(ServerDbSecretProvider::new(
            pool.clone(),
            config.master_key.clone(),
        ));
        let sqlite_disabled_root = std::env::temp_dir().join("simmock-server-sqlite-disabled");
        let bank_config = BankConnectorConfig::new(Arc::clone(&outbound_policy), secret_provider)
            .with_caller(OutboundCaller::RunnerStep)
            .with_sqlite_root(Some(sqlite_disabled_root));
        let bank_manager = Arc::new(BankConnectorManager::new(bank_config));

        Self {
            pool,
            config,
            outbound_policy,
            bank_manager,
        }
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

    /// Returns a reference to the active outbound network policy.
    #[must_use]
    pub fn outbound_policy(&self) -> &Arc<dyn OutboundPolicy> {
        &self.outbound_policy
    }

    /// Returns a reference to the shared Data Bank connector manager.
    #[must_use]
    pub fn bank_manager(&self) -> &Arc<BankConnectorManager> {
        &self.bank_manager
    }
}
