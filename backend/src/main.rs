use std::net::SocketAddr;
use std::time::Duration;

use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tokio::net::TcpListener;
use tokio::sync::watch;

use simmock_server::config::ServerConfig;
use simmock_server::db::{connect_pool, run_migrations};
use simmock_server::http_app::handle_incoming_request;
use simmock_server::logging::init_tracing;
use simmock_server::routers::ai_assistant::cleanup_expired_ai_images;
use simmock_server::routers::audit::cleanup_expired_audit_logs;
use simmock_server::routers::logs::cleanup_all_expired_logs;
use simmock_server::state::AppState;
use simmock_server::storage::cleanup_orphan_local_objects;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 8 MiB worker stacks keep debug builds safe for deep in-process gateway + template try_send futures.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()?;
    runtime.block_on(async_main())
}

async fn async_main() -> Result<(), Box<dyn std::error::Error>> {
    init_tracing();

    let cfg = ServerConfig::from_env()?;
    let pool = connect_pool(&cfg.database_url, cfg.max_db_connections).await?;
    run_migrations(&pool).await?;

    let addr: SocketAddr = cfg.bind_addr.parse()?;
    let listener = TcpListener::bind(addr).await?;
    let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    tracing::info!(bind_addr = %cfg.bind_addr, bound_port, "SimMock Server listening");

    let state = AppState::new(pool, cfg);
    if bound_port > 0 {
        state.set_listen_port(bound_port);
    }
    if let Err(err) = state.reload_settings().await {
        tracing::warn!(error = %err, "Failed to preload system settings at startup");
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let log_cleanup_handle = spawn_log_cleanup_task(state.clone(), shutdown_rx.clone());
    let ai_image_cleanup_handle = spawn_ai_image_cleanup_task(state.clone(), shutdown_rx);

    let shutdown = wait_for_shutdown_signal();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => {
                tracing::info!("Shutdown signal received, stopping SimMock Server");
                let _ = shutdown_tx.send(true);
                break;
            }
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, peer_addr)) => {
                        let state_cloned = state.clone();
                        tokio::spawn(async move {
                            let io = TokioIo::new(stream);
                            let svc = service_fn(move |req| {
                                let st = state_cloned.clone();
                                async move { handle_incoming_request(st, Some(peer_addr), req).await }
                            });
                            if let Err(err) = Builder::new(TokioExecutor::new())
                                .serve_connection_with_upgrades(io, svc)
                                .await
                            {
                                tracing::debug!(error = %err, "HTTP connection closed");
                            }
                        });
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "Transient TCP accept error");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }

    let _ = log_cleanup_handle.await;
    let _ = ai_image_cleanup_handle.await;
    state.pool.close().await;
    Ok(())
}

fn spawn_log_cleanup_task(
    state: AppState,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let notify = state.settings_runtime.scheduler_notify();
    tokio::spawn(async move {
        loop {
            let snap = state.settings_snapshot();
            let interval_secs = snap.log_cleanup_interval_h.clamp(1, 168).saturating_mul(3600);
            let sleep_fut = tokio::time::sleep(Duration::from_secs(interval_secs));
            tokio::pin!(sleep_fut);

            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = notify.notified() => {
                    continue;
                }
                _ = &mut sleep_fut => {
                    let latest = state.settings_snapshot();
                    if latest.log_cleanup_enabled {
                        match cleanup_all_expired_logs(&state.pool, latest.log_cleanup_batch).await {
                            Ok(deleted) if deleted > 0 => {
                                tracing::info!(deleted_count = deleted, "Scheduled request log cleanup completed");
                            }
                            Ok(_) => {}
                            Err(err) => {
                                tracing::warn!(error = %err, "Scheduled request log cleanup failed");
                            }
                        }
                        if latest.audit_log_retention_days > 0 {
                            match cleanup_expired_audit_logs(
                                &state.pool,
                                latest.audit_log_retention_days,
                                latest.log_cleanup_batch,
                                true,
                            )
                            .await
                            {
                                Ok(deleted) if deleted > 0 => {
                                    tracing::info!(
                                        deleted_count = deleted,
                                        retention_days = latest.audit_log_retention_days,
                                        "Scheduled audit log cleanup completed"
                                    );
                                }
                                Ok(_) => {}
                                Err(err) => {
                                    tracing::warn!(error = %err, "Scheduled audit log cleanup failed");
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

fn spawn_ai_image_cleanup_task(
    state: AppState,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let notify = state.settings_runtime.scheduler_notify();
    tokio::spawn(async move {
        loop {
            let snap = state.settings_snapshot();
            let interval_secs = snap
                .ai_image_cleanup_interval_h
                .clamp(1, 720)
                .saturating_mul(3600);
            let sleep_fut = tokio::time::sleep(Duration::from_secs(interval_secs));
            tokio::pin!(sleep_fut);

            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = notify.notified() => {
                    continue;
                }
                _ = &mut sleep_fut => {
                    let latest = state.settings_snapshot();
                    match cleanup_expired_ai_images(&state, latest.ai_image_cleanup_batch).await {
                        Ok(deleted) if deleted > 0 => {
                            tracing::info!(deleted_count = deleted, "Scheduled AI image expiry cleanup completed");
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::warn!(error = %err, "Scheduled AI image expiry cleanup failed");
                        }
                    }
                    match cleanup_orphan_local_objects(&state, 3600).await {
                        Ok(deleted) if deleted > 0 => {
                            tracing::info!(deleted_count = deleted, "Scheduled orphan local blob GC completed");
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::warn!(error = %err, "Scheduled orphan local blob GC failed");
                        }
                    }
                }
            }
        }
    })
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
