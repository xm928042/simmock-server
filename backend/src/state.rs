use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use chrono::{Datelike, NaiveDate, Utc};
use simmock_runner::{BankConnectorConfig, BankConnectorManager};
use simmock_template::{OutboundCaller, OutboundPolicy, ServerStrictPolicy};
use sqlx::PgPool;
use tokio::sync::RwLock;

use crate::bank::ServerDbSecretProvider;
use crate::config::ServerConfig;
use crate::error::ServerError;

/// Shared application state passed across all HTTP routers and middleware.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: ServerConfig,
    pub outbound_policy: Arc<dyn OutboundPolicy>,
    pub bank_manager: Arc<BankConnectorManager>,
    pub ensured_partitions: Arc<RwLock<HashSet<(String, i32, u32)>>>,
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
            ensured_partitions: Arc::new(RwLock::new(HashSet::new())),
        }
    }

    /// Ensures the monthly PostgreSQL partition for `table_name` (`simmock_request_logs` or
    /// `simmock_load_reports`) exists for `target_date`, calling `simmock_ensure_monthly_partition`
    /// at most once per `(table_name, year, month)` per process.
    pub async fn ensure_monthly_partition(
        &self,
        table_name: &str,
        target_date: NaiveDate,
    ) -> Result<(), ServerError> {
        if !matches!(table_name, "simmock_request_logs" | "simmock_load_reports") {
            return Err(ServerError::validation_failed(
                format!("不支持的分区表 `{table_name}`"),
                format!("Unsupported partitioned table `{table_name}`"),
            ));
        }

        let key = (
            table_name.to_string(),
            target_date.year(),
            target_date.month(),
        );
        {
            let guard = self.ensured_partitions.read().await;
            if guard.contains(&key) {
                return Ok(());
            }
        }

        let mut guard = self.ensured_partitions.write().await;
        if guard.contains(&key) {
            return Ok(());
        }

        sqlx::query_scalar::<_, String>("SELECT simmock_ensure_monthly_partition($1, $2::date)")
            .bind(table_name)
            .bind(target_date)
            .fetch_one(&self.pool)
            .await?;

        guard.insert(key);
        Ok(())
    }

    /// Ensures the monthly PostgreSQL partition for `simmock_request_logs` exists for `target_date`.
    pub async fn ensure_request_log_partition(&self, target_date: NaiveDate) -> Result<(), ServerError> {
        self.ensure_monthly_partition("simmock_request_logs", target_date)
            .await
    }

    /// Ensures the current UTC month's partition exists for `simmock_request_logs`.
    pub async fn ensure_current_request_log_partition(&self) -> Result<(), ServerError> {
        self.ensure_request_log_partition(Utc::now().date_naive())
            .await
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
