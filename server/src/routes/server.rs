use std::sync::Arc;

use axum::{Json, extract::State};
use vox_protocol::{MIN_CLIENT_VERSION, PROTOCOL_VERSION, ServerInfoResponse};

use crate::state::ServerState;

pub async fn server_info(State(state): State<Arc<ServerState>>) -> Json<ServerInfoResponse> {
    Json(ServerInfoResponse {
        server_name: state.config.server_name.clone(),
        api_version: String::from("v1"),
        protocol_version: PROTOCOL_VERSION,
        min_client_version: MIN_CLIENT_VERSION.to_string(),
        phase: format!("v{}", env!("CARGO_PKG_VERSION")),
        registration_enabled: state.config.auth.registration_enabled,
        sfu_enabled: state.config.sfu.backend == vox_protocol::SfuBackendKind::VoxStr0m
            || state.config.livekit.is_enabled(),
        p2p_allowed: state.config.turn.p2p_allowed,
    })
}
