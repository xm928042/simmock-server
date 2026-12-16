use std::collections::{HashMap, HashSet};
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate, Utc};
use http::StatusCode;
use simmock_runner::{BankConnectorConfig, BankConnectorManager, DynamicProtoRegistry};
use simmock_template::{OutboundCaller, OutboundPolicy};
use sqlx::PgPool;
use tokio::sync::{Mutex, OnceCell, OwnedSemaphorePermit, RwLock, Semaphore};
use uuid::Uuid;

use crate::bank::ServerDbSecretProvider;
use crate::config::ServerConfig;
use crate::error::ServerError;
use crate::gateway::GatewayProjectData;
use crate::settings_registry::{
    DynamicServerOutboundPolicy, LoginRateLimitRule, LoginRateLimiter, RuntimeSettingsSnapshot,
    SettingsRuntime,
};

const GATEWAY_CACHE_MAX_PROJECTS: usize = 256;
const GATEWAY_CACHE_TTL: Duration = Duration::from_secs(30);
const TEMPLATE_RENDER_MAX_CONCURRENCY: usize = 64;
const TEMPLATE_RATE_LIMIT_MAX_ATTEMPTS: usize = 120;
const TEMPLATE_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(10);

/// Cached gateway runtime snapshot and lazily compiled gRPC descriptor registry for one project.
pub struct CachedGatewayProject {
    pub data: Arc<GatewayProjectData>,
    pub proto_registry: OnceCell<Option<Arc<DynamicProtoRegistry>>>,
    inserted_at: Instant,
    last_accessed_at: Mutex<Instant>,
}

/// Bounded TTL cache for project gateway snapshots (`P1-23`).
#[derive(Default)]
pub struct GatewayCache {
    by_id: RwLock<HashMap<Uuid, Arc<CachedGatewayProject>>>,
    code_index: RwLock<HashMap<String, (Uuid, Instant)>>,
}

impl GatewayCache {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get_project_id_by_code(&self, code: &str) -> Option<Uuid> {
        let now = Instant::now();
        let guard = self.code_index.read().await;
        guard.get(code).and_then(|(id, inserted)| {
            (now.saturating_duration_since(*inserted) < GATEWAY_CACHE_TTL).then_some(*id)
        })
    }

    pub async fn get_by_id(&self, project_id: Uuid) -> Option<Arc<CachedGatewayProject>> {
        let now = Instant::now();
        let entry = {
            let guard = self.by_id.read().await;
            guard.get(&project_id).cloned()
        }?;
        if now.saturating_duration_since(entry.inserted_at) >= GATEWAY_CACHE_TTL {
            return None;
        }
        if let Ok(mut ts) = entry.last_accessed_at.try_lock() {
            *ts = now;
        }
        Some(entry)
    }

    pub async fn put(&self, project_code: String, data: Arc<GatewayProjectData>) -> Arc<CachedGatewayProject> {
        let project_id = data.project.id;
        let now = Instant::now();
        let entry = Arc::new(CachedGatewayProject {
            data,
            proto_registry: OnceCell::new(),
            inserted_at: now,
            last_accessed_at: Mutex::new(now),
        });
        {
            let mut guard = self.by_id.write().await;
            guard.retain(|_, v| now.saturating_duration_since(v.inserted_at) < GATEWAY_CACHE_TTL);
            if guard.len() >= GATEWAY_CACHE_MAX_PROJECTS && !guard.contains_key(&project_id) {
                let mut oldest_key: Option<Uuid> = None;
                let mut oldest_time = now;
                for (k, v) in guard.iter() {
                    let accessed = v
                        .last_accessed_at
                        .try_lock()
                        .map(|g| *g)
                        .unwrap_or(v.inserted_at);
                    if oldest_key.is_none() || accessed < oldest_time {
                        oldest_key = Some(*k);
                        oldest_time = accessed;
                    }
                }
                if let Some(evict) = oldest_key {
                    guard.remove(&evict);
                }
            }
            guard.insert(project_id, Arc::clone(&entry));
        }
        {
            let mut codes = self.code_index.write().await;
            codes.retain(|_, (_, ts)| now.saturating_duration_since(*ts) < GATEWAY_CACHE_TTL);
            if codes.len() >= GATEWAY_CACHE_MAX_PROJECTS * 2 && !codes.contains_key(&project_code) {
                if let Some(evict) = codes.keys().next().cloned() {
                    codes.remove(&evict);
                }
            }
            codes.insert(project_code, (project_id, now));
        }
        entry
    }

    pub async fn invalidate_project(&self, project_id: Uuid) {
        {
            let mut guard = self.by_id.write().await;
            guard.remove(&project_id);
        }
        {
            let mut codes = self.code_index.write().await;
            codes.retain(|_, (id, _)| *id != project_id);
        }
    }

    pub async fn invalidate_all(&self) {
        {
            let mut guard = self.by_id.write().await;
            guard.clear();
        }
        {
            let mut codes = self.code_index.write().await;
            codes.clear();
        }
    }
}

/// Shared application state passed across all HTTP routers and middleware.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: ServerConfig,
    pub outbound_policy: Arc<dyn OutboundPolicy>,
    pub bank_manager: Arc<BankConnectorManager>,
    pub settings_runtime: Arc<SettingsRuntime>,
    pub ensured_partitions: Arc<RwLock<HashSet<(String, i32, u32)>>>,
    pub listen_port: Arc<AtomicU16>,
    pub template_render_semaphore: Arc<Semaphore>,
    pub template_rate_limiter: Arc<LoginRateLimiter>,
    pub gateway_cache: Arc<GatewayCache>,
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

fn default_disabled_sqlite_root() -> PathBuf {
    std::env::temp_dir().join("simmock-server-sqlite-disabled")
}

impl AppState {
    /// Creates a new [`AppState`] with hot-reloadable SSRF protection ([`DynamicServerOutboundPolicy`]).
    #[must_use]
    pub fn new(pool: PgPool, config: ServerConfig) -> Self {
        let dynamic_outbound = Arc::new(DynamicServerOutboundPolicy::new());
        let outbound_policy: Arc<dyn OutboundPolicy> = dynamic_outbound.clone();
        Self::build_with_policy(pool, config, outbound_policy, Some(dynamic_outbound))
    }

    /// Creates a new [`AppState`] with a custom [`OutboundPolicy`] (used in integration tests).
    #[must_use]
    pub fn with_outbound_policy(
        pool: PgPool,
        config: ServerConfig,
        outbound_policy: Arc<dyn OutboundPolicy>,
    ) -> Self {
        Self::build_with_policy(pool, config, outbound_policy, None)
    }

    fn build_with_policy(
        pool: PgPool,
        config: ServerConfig,
        outbound_policy: Arc<dyn OutboundPolicy>,
        dynamic_outbound: Option<Arc<DynamicServerOutboundPolicy>>,
    ) -> Self {
        let secret_provider = Arc::new(ServerDbSecretProvider::new(
            pool.clone(),
            config.master_key.clone(),
        ));
        let sqlite_disabled_root = default_disabled_sqlite_root();
        let bank_config = BankConnectorConfig::new(Arc::clone(&outbound_policy), secret_provider)
            .with_caller(OutboundCaller::RunnerStep)
            .with_sqlite_root(Some(sqlite_disabled_root.clone()));
        let bank_manager = Arc::new(BankConnectorManager::new(bank_config));
        let settings_runtime = Arc::new(SettingsRuntime::new(
            dynamic_outbound,
            sqlite_disabled_root,
        ));

        let configured_port = config
            .bind_addr
            .parse::<SocketAddr>()
            .ok()
            .map(|a| a.port())
            .unwrap_or(0);

        Self {
            pool,
            config,
            outbound_policy,
            bank_manager,
            settings_runtime,
            ensured_partitions: Arc::new(RwLock::new(HashSet::new())),
            listen_port: Arc::new(AtomicU16::new(configured_port)),
            template_render_semaphore: Arc::new(Semaphore::new(TEMPLATE_RENDER_MAX_CONCURRENCY)),
            template_rate_limiter: Arc::new(LoginRateLimiter::new()),
            gateway_cache: Arc::new(GatewayCache::new()),
        }
    }

    /// Updates the runtime bound HTTP port (used for passthrough proxy self-loop protection).
    pub fn set_listen_port(&self, port: u16) {
        self.listen_port.store(port, Ordering::Relaxed);
    }

    /// Returns the runtime bound HTTP port, if known and non-zero.
    #[must_use]
    pub fn listen_port(&self) -> Option<u16> {
        let port = self.listen_port.load(Ordering::Relaxed);
        (port > 0).then_some(port)
    }

    /// Acquires a bounded template rendering semaphore permit (P1-9).
    pub async fn acquire_template_render_permit(&self) -> Result<OwnedSemaphorePermit, ServerError> {
        match tokio::time::timeout(
            Duration::from_secs(5),
            Arc::clone(&self.template_render_semaphore).acquire_owned(),
        )
        .await
        {
            Ok(Ok(permit)) => Ok(permit),
            Ok(Err(_)) | Err(_) => Err(ServerError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "server.template_busy",
                "模板渲染队列繁忙，请稍后重试",
                "Template rendering concurrency limit reached; please retry later",
            )),
        }
    }

    /// Enforces a sliding-window per-caller rate limit on template evaluation endpoints (P1-9).
    pub fn check_template_rate_limit(&self, key: &str) -> Result<(), ServerError> {
        self.template_rate_limiter
            .check_and_record(
                key,
                LoginRateLimitRule {
                    max_attempts: TEMPLATE_RATE_LIMIT_MAX_ATTEMPTS,
                    window: TEMPLATE_RATE_LIMIT_WINDOW,
                },
            )
            .map_err(|wait| {
                ServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "server.template_rate_limited",
                    format!("模板请求过于频繁，请在 {wait} 秒后重试"),
                    format!("Template evaluation rate limit exceeded; retry in {wait}s"),
                )
            })
    }

    /// Invalidates any cached gateway project snapshot & compiled proto registry for `project_id`.
    pub async fn invalidate_gateway_cache(&self, project_id: Uuid) {
        self.gateway_cache.invalidate_project(project_id).await;
    }

    /// Clears all cached gateway snapshots (e.g., when global/preset resources change).
    pub async fn invalidate_all_gateway_caches(&self) {
        self.gateway_cache.invalidate_all().await;
    }

    /// Reloads runtime settings from PostgreSQL and propagates outbound/SQLite/scheduler updates.
    pub async fn reload_settings(&self) -> Result<RuntimeSettingsSnapshot, ServerError> {
        self.settings_runtime
            .reload_from_db(&self.pool, &self.config, &self.bank_manager)
            .await
    }

    /// Returns a cloned copy of the active [`RuntimeSettingsSnapshot`].
    #[must_use]
    pub fn settings_snapshot(&self) -> RuntimeSettingsSnapshot {
        self.settings_runtime.snapshot()
    }

    /// Ensures the monthly PostgreSQL partition for `table_name` (`simmock_request_logs`) exists
    /// for `target_date`, calling `simmock_ensure_monthly_partition` at most once per
    /// `(table_name, year, month)` per process.
    pub async fn ensure_monthly_partition(
        &self,
        table_name: &str,
        target_date: NaiveDate,
    ) -> Result<(), ServerError> {
        if table_name != "simmock_request_logs" {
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
