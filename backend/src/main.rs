use std::net::SocketAddr;
use std::time::Duration;

use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tokio::net::TcpListener;

use simmock_server::config::ServerConfig;
use simmock_server::db::{connect_pool, run_migrations};
use simmock_server::http_app::handle_incoming_request;
use simmock_server::logging::init_tracing;
use simmock_server::state::AppState;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_tracing();

    let cfg = ServerConfig::from_env()?;
    let pool = connect_pool(&cfg.database_url, cfg.max_db_connections).await?;
    run_migrations(&pool).await?;

    let addr: SocketAddr = cfg.bind_addr.parse()?;
    let listener = TcpListener::bind(addr).await?;
    tracing::info!(bind_addr = %cfg.bind_addr, "SimMock Server listening");

    let state = AppState::new(pool, cfg);
    let shutdown = wait_for_shutdown_signal();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => {
                tracing::info!("Shutdown signal received, stopping SimMock Server");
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

    state.pool.close().await;
    Ok(())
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
