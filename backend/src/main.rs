use std::net::SocketAddr;

use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tokio::net::TcpListener;

use simmock_server::config::ServerConfig;
use simmock_server::db::{connect_pool, run_migrations};
use simmock_server::http_app::handle_health_routes;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = ServerConfig::from_env()?;
    let pool = connect_pool(&cfg.database_url, cfg.max_db_connections).await?;
    run_migrations(&pool).await?;

    let addr: SocketAddr = cfg.bind_addr.parse()?;
    let listener = TcpListener::bind(addr).await?;
    tracing::info!(bind_addr = %cfg.bind_addr, "SimMock Server listening");

    loop {
        let (stream, _) = listener.accept().await?;
        let pool_cloned = pool.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let svc = service_fn(move |req| {
                let p = pool_cloned.clone();
                async move { handle_health_routes(&p, req).await }
            });
            if let Err(err) = Builder::new(TokioExecutor::new())
                .serve_connection(io, svc)
                .await
            {
                tracing::debug!("HTTP connection closed: {}", err);
            }
        });
    }
}
