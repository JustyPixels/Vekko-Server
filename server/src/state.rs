use std::{collections::HashMap, sync::Arc, time::Instant};

use sqlx::PgPool;
use tokio::sync::RwLock;
use vox_protocol::LinkEmbedDto;

use crate::{
    auth::{crypto::JwtSigner, rate_limit::RateLimiter},
    calls::CallSignalingManager,
    config::ServerConfig,
    email::EmailTransport,
    gateway::GatewayHub,
    voice_channels::VoiceChannelManager,
};

#[derive(Debug, Clone)]
pub struct ServerState {
    pub config: ServerConfig,
    pub db: Option<PgPool>,
    pub jwt: JwtSigner,
    pub email: EmailTransport,
    pub rate_limiter: Arc<RateLimiter>,
    pub gateway: Arc<GatewayHub>,
    pub calls: Arc<CallSignalingManager>,
    pub voice_channels: Arc<VoiceChannelManager>,
    pub embed_cache: Arc<RwLock<HashMap<String, (Instant, LinkEmbedDto)>>>,
}

impl ServerState {
    #[must_use]
    pub fn new(config: ServerConfig, db: Option<PgPool>) -> Arc<Self> {
        let email = EmailTransport::from_config(&config.smtp);
        Self::with_email_transport(config, db, email)
    }

    #[must_use]
    pub fn with_email_transport(
        config: ServerConfig,
        db: Option<PgPool>,
        email: EmailTransport,
    ) -> Arc<Self> {
        let issuer = config
            .public_url
            .clone()
            .unwrap_or_else(|| config.server_name.clone());
        let jwt = JwtSigner::new(
            config.auth.jwt_ed25519_seed.expose(),
            issuer,
            config.auth.access_token_ttl_secs,
        );
        Arc::new(Self {
            config,
            db,
            jwt,
            email,
            rate_limiter: Arc::new(RateLimiter::new()),
            gateway: Arc::new(GatewayHub::new()),
            calls: Arc::new(CallSignalingManager::new()),
            voice_channels: Arc::new(VoiceChannelManager::new()),
            embed_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }
}
