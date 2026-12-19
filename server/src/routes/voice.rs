use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
};
use uuid::Uuid;
use vox_protocol::{
    Permissions, SfuBackendKind, SfuTokenResponse, VoiceChannelParticipantDto, VoiceChannelStateDto,
};
use vox_sfu::PeerCapabilities;

use crate::{
    auth::extractor::AuthenticatedUser,
    error::AppError,
    livekit::{mint_room_token, mint_room_token_with_sources},
    rbac::{evaluate_channel_permissions, evaluate_community_permissions},
    state::ServerState,
};

pub async fn mint_voice_channel_token(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
) -> Result<Json<SfuTokenResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, kind): (Option<Uuid>, String) =
        sqlx::query_as("SELECT community_id, kind FROM channels WHERE id = $1")
            .bind(channel_id)
            .fetch_optional(pool)
            .await?
            .ok_or(AppError::NotFound)?;

    let Some(community_id) = community_id else {
        return Err(AppError::Validation(String::from(
            "Only community voice channels use SFU channel tokens.",
        )));
    };
    if kind != "voice" {
        return Err(AppError::Validation(String::from(
            "Target channel is not a voice channel.",
        )));
    }

    let (_, perms) = evaluate_channel_permissions(pool, channel_id, user.user_id).await?;
    if !perms.contains(Permissions::CONNECT_VOICE) {
        return Err(AppError::Forbidden(String::from(
            "Missing CONNECT_VOICE permission for this channel.",
        )));
    }

    if !perms.contains(Permissions::ADMINISTRATOR) {
        let timed_out: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM community_members
                WHERE community_id = $1 AND user_id = $2 AND timed_out_until > NOW()
            )",
        )
        .bind(community_id)
        .bind(user.user_id)
        .fetch_one(pool)
        .await?;
        if timed_out {
            return Err(AppError::Forbidden(String::from(
                "You are currently timed out in this community.",
            )));
        }
    }

    let can_publish_audio = perms.contains(Permissions::SPEAK);
    let can_publish_video = perms.contains(Permissions::USE_CAMERA);
    let can_share_screen = perms.contains(Permissions::SHARE_SCREEN);
    let can_publish = can_publish_audio || can_publish_video || can_share_screen;
    let can_subscribe = true;

    let (username, display_name): (String, String) =
        sqlx::query_as("SELECT username, display_name FROM users WHERE id = $1")
            .bind(user.user_id)
            .fetch_one(pool)
            .await?;

    let room_name = format!("voice_{channel_id}");
    let (livekit_url, token) = match state.config.sfu.backend {
        SfuBackendKind::Livekit => mint_room_token_with_sources(
            &state.config.livekit,
            user.user_id,
            &display_name,
            &room_name,
            can_publish_audio,
            can_publish_video,
            can_share_screen,
            can_subscribe,
        )?,
        SfuBackendKind::VoxStr0m => {
            let local_candidate = state.sfu_local_candidate().await;
            state
                .sfu
                .join_peer(
                    &room_name,
                    user.user_id,
                    display_name.clone(),
                    PeerCapabilities {
                        can_publish_audio,
                        can_publish_video,
                        can_share_screen,
                        can_subscribe,
                    },
                    local_candidate,
                )
                .await
                .map_err(|e| AppError::Internal(format!("Vekko SFU join failed: {e}")))?;
            (
                state
                    .config
                    .public_url
                    .clone()
                    .unwrap_or_else(|| String::from("vox-str0m://embedded")),
                format!("vox-sfu:{}", user.user_id),
            )
        }
    };

    state
        .calls
        .handle_user_disconnect(&state.gateway, user.user_id)
        .await;

    state
        .voice_channels
        .join_channel(
            pool,
            &state.gateway,
            community_id,
            channel_id,
            VoiceChannelParticipantDto {
                user_id: user.user_id,
                username,
                display_name,
                muted: !can_publish_audio,
                deafened: false,
                speaking: false,
                camera_on: false,
                screen_sharing: false,
            },
        )
        .await;

    Ok(Json(SfuTokenResponse {
        livekit_url,
        room_name,
        token,
        ttl_seconds: state.config.livekit.token_ttl_secs,
        can_publish,
        can_subscribe,
        can_publish_video,
        can_share_screen,
        sfu_backend: state.config.sfu.backend,
        channel_id: Some(channel_id),
        call_id: None,
    }))
}

pub async fn list_community_voice_states(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<Vec<VoiceChannelStateDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    evaluate_community_permissions(pool, community_id, user.user_id).await?;
    let states = state
        .voice_channels
        .list_community_states(community_id)
        .await;
    Ok(Json(states))
}

pub async fn mint_call_sfu_token(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(call_id): Path<Uuid>,
) -> Result<Json<SfuTokenResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    if !state.calls.is_call_member(call_id, user.user_id).await {
        return Err(AppError::Forbidden(String::from(
            "You are not a participant in this call.",
        )));
    }

    let display_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(user.user_id)
        .fetch_one(pool)
        .await?;

    let room_name = format!("call_{call_id}");
    let (livekit_url, token) = match state.config.sfu.backend {
        SfuBackendKind::Livekit => mint_room_token(
            &state.config.livekit,
            user.user_id,
            &display_name,
            &room_name,
            true,
            true,
        )?,
        SfuBackendKind::VoxStr0m => {
            let local_candidate = state.sfu_local_candidate().await;
            state
                .sfu
                .join_peer(
                    &room_name,
                    user.user_id,
                    display_name.clone(),
                    PeerCapabilities::default(),
                    local_candidate,
                )
                .await
                .map_err(|e| AppError::Internal(format!("Vekko SFU join failed: {e}")))?;
            (
                state
                    .config
                    .public_url
                    .clone()
                    .unwrap_or_else(|| String::from("vox-str0m://embedded")),
                format!("vox-sfu:{}", user.user_id),
            )
        }
    };

    Ok(Json(SfuTokenResponse {
        livekit_url,
        room_name,
        token,
        ttl_seconds: state.config.livekit.token_ttl_secs,
        can_publish: true,
        can_subscribe: true,
        can_publish_video: true,
        can_share_screen: true,
        sfu_backend: state.config.sfu.backend,
        channel_id: None,
        call_id: Some(call_id),
    }))
}
