use anyhow::Context;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use vekko_server::{ServerState, config::ServerConfig, db, logging, routes::build_router};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let command = std::env::args()
        .nth(1)
        .unwrap_or_else(|| String::from("serve"));

    if command == "healthcheck" {
        let bind_addr =
            std::env::var("VOX_BIND_ADDR").unwrap_or_else(|_| String::from("127.0.0.1:8080"));
        let port = bind_addr
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(8080);
        return run_healthcheck(port).await;
    }

    let config = ServerConfig::from_env().context("failed to load vekko-server configuration")?;
    logging::init_logging(&config);

    let pool = db::create_pool(&config)
        .await
        .context("failed to connect to PostgreSQL")?;

    if command == "migrate" {
        tracing::info!("running database migrations");
        db::run_migrations(&pool)
            .await
            .context("database migration failed")?;
        tracing::info!("database migrations completed");
        return Ok(());
    }

    if command != "serve" {
        anyhow::bail!(
            "unknown command '{command}' (expected 'serve', 'migrate', or 'healthcheck')"
        );
    }

    if config.auto_migrate {
        tracing::info!("running automatic database migrations");
        db::run_migrations(&pool)
            .await
            .context("automatic database migration failed")?;
    }

    let bind_addr = config.bind_addr;
    let state = ServerState::new(config, Some(pool));
    let app = build_router(state);

    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("failed to bind TCP listener on {bind_addr}"))?;

    tracing::info!(%bind_addr, "vekko-server listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("vekko-server exited with error")?;

    tracing::info!("vekko-server shut down cleanly");
    Ok(())
}

async fn run_healthcheck(port: u16) -> anyhow::Result<()> {
    let addr = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect(&addr)
        .await
        .with_context(|| format!("healthcheck failed to connect to {addr}"))?;
    stream
        .write_all(b"GET /health/live HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut buf = [0u8; 256];
    let n = stream.read(&mut buf).await?;
    let head = std::str::from_utf8(&buf[..n]).unwrap_or_default();
    if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") {
        Ok(())
    } else {
        anyhow::bail!("unexpected healthcheck response: {head}")
    }
}

async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        tracing::error!(?err, "failed to listen for ctrl-c signal");
    }
}
