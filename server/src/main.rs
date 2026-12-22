use std::sync::Arc;

use anyhow::Context;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use vekko_server::{ServerState, config::ServerConfig, db, logging, routes::build_router};
use vox_protocol::{GatewayServerEvent, SfuActiveSpeakersData, SfuBackendKind};
use vox_sfu::{SfuEngineAction, SfuRuntime};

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

    let mut config = config;
    if config.sfu.backend == SfuBackendKind::VoxStr0m
        && config.sfu.public_ip.is_none()
        && let Some(resolved_ip) = resolve_public_ipv4_from_url(config.public_url.as_deref()).await
    {
        tracing::info!(%resolved_ip, "resolved VOX_SFU_PUBLIC_IP from VOX_PUBLIC_URL");
        config.sfu.public_ip = Some(resolved_ip);
    }

    let bind_addr = config.bind_addr;
    let sfu_backend = config.sfu.backend;
    let sfu_udp_port = config.sfu.udp_port;
    let state = ServerState::new(config, Some(pool));

    if sfu_backend == SfuBackendKind::VoxStr0m {
        let (action_tx, mut action_rx) = mpsc::unbounded_channel::<SfuEngineAction>();
        let handle = SfuRuntime::spawn(Arc::clone(&state.sfu), action_tx)
            .await
            .context("failed to start embedded vox-sfu runtime")?;
        *state.sfu_runtime.write().await = Some(handle);
        let gateway = Arc::clone(&state.gateway);
        tokio::spawn(async move {
            while let Some(action) = action_rx.recv().await {
                match action {
                    SfuEngineAction::SendSignal { to_user, signal } => {
                        gateway
                            .publish_to_users(&[to_user], GatewayServerEvent::SfuSignal(signal))
                            .await;
                    }
                    SfuEngineAction::ActiveSpeakers {
                        room_name,
                        recipients,
                        speaker_ids,
                    } => {
                        gateway
                            .publish_to_users(
                                &recipients,
                                GatewayServerEvent::SfuActiveSpeakers(SfuActiveSpeakersData {
                                    room_name,
                                    speaker_ids,
                                }),
                            )
                            .await;
                    }
                    SfuEngineAction::Diagnostics { to_user, data } => {
                        gateway
                            .publish_to_users(&[to_user], GatewayServerEvent::SfuDiagnostics(data))
                            .await;
                    }
                    SfuEngineAction::Transmit { .. } => {}
                }
            }
        });
    }
    tracing::info!(?sfu_backend, sfu_udp_port, "SFU backend configured");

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

async fn resolve_public_ipv4_from_url(public_url: Option<&str>) -> Option<std::net::IpAddr> {
    let raw = public_url?.trim();
    let without_scheme = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    let host_port = without_scheme.split('/').next()?.trim();
    let host = host_port
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(host_port)
        .trim_matches(['[', ']']);
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" {
        return None;
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return Some(std::net::IpAddr::V4(ip));
    }
    let addrs = tokio::net::lookup_host((host, 0)).await.ok()?;
    addrs
        .into_iter()
        .map(|a| a.ip())
        .find(std::net::IpAddr::is_ipv4)
}
