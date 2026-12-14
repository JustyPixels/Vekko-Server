pub mod admin;
pub mod attachments;
pub mod auth;
pub mod calls;
pub mod channels;
pub mod communities;
pub mod dms;
pub mod embeds;
pub mod emojis;
pub mod friends;
pub mod gifs;
pub mod health;
pub mod invites;
pub mod messages;
pub mod moderation;
pub mod roles;
pub mod server;
pub mod sessions;
pub mod users;
pub mod voice;

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::{HeaderName, HeaderValue, Method, Request, StatusCode, header},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, patch, post, put},
};
use tower_http::{
    cors::CorsLayer,
    limit::RequestBodyLimitLayer,
    request_id::{MakeRequestId, PropagateRequestIdLayer, RequestId, SetRequestIdLayer},
    timeout::TimeoutLayer,
    trace::TraceLayer,
};
use vox_protocol::{ApiErrorCode, ApiErrorEnvelope, new_id};

use crate::{gateway, state::ServerState};

#[derive(Clone, Copy, Default)]
struct UuidV7RequestId;

impl MakeRequestId for UuidV7RequestId {
    fn make_request_id<B>(&mut self, _request: &axum::http::Request<B>) -> Option<RequestId> {
        let id = new_id().to_string();
        HeaderValue::from_str(&id).ok().map(RequestId::new)
    }
}

pub fn build_router(state: Arc<ServerState>) -> Router {
    let x_request_id = HeaderName::from_static("x-request-id");
    let cors = build_cors_layer(&state.config.cors_allowed_origins);
    let upload_limit =
        (state.config.attachments.max_upload_bytes as usize).saturating_add(1024 * 1024);

    let standard_router = Router::new()
        .route("/health/live", get(health::health_live))
        .route("/health/ready", get(health::health_ready))
        .route("/api/v1/server/info", get(server::server_info))
        // Auth & Sessions (Phase 4)
        .route("/api/v1/auth/register", post(auth::register))
        .route("/api/v1/auth/verify-email", post(auth::verify_email))
        .route(
            "/api/v1/auth/resend-verification",
            post(auth::resend_verification),
        )
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/refresh", post(auth::refresh))
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/forgot-password", post(auth::forgot_password))
        .route("/api/v1/auth/reset-password", post(auth::reset_password))
        .route(
            "/api/v1/sessions",
            get(sessions::list_sessions).delete(sessions::revoke_other_sessions),
        )
        .route("/api/v1/sessions/{id}", delete(sessions::revoke_session))
        // Users & Notification Preferences (Phase 11)
        .route(
            "/api/v1/users/me",
            get(users::get_me).patch(users::update_me),
        )
        .route("/api/v1/users/me/avatar", delete(users::delete_avatar))
        .route("/api/v1/users/me/banner", delete(users::delete_banner))
        .route(
            "/api/v1/users/{user_id}/profile",
            get(users::get_public_profile),
        )
        .route(
            "/api/v1/users/{user_id}/media/{kind}",
            get(users::get_user_media),
        )
        .route(
            "/api/v1/users/me/notification-preferences",
            get(users::get_notification_preferences).put(users::update_notification_preferences),
        )
        // Communities, Channels, Roles, Members & Invites (Phase 5)
        .route(
            "/api/v1/communities",
            get(communities::list_communities).post(communities::create_community),
        )
        .route(
            "/api/v1/communities/{id}",
            get(communities::get_community)
                .patch(communities::update_community)
                .delete(communities::delete_community),
        )
        .route(
            "/api/v1/communities/{id}/leave",
            post(communities::leave_community),
        )
        .route(
            "/api/v1/communities/{id}/icon",
            delete(communities::delete_community_icon),
        )
        .route(
            "/api/v1/communities/{id}/banner",
            delete(communities::delete_community_banner),
        )
        .route(
            "/api/v1/communities/{id}/media/{kind}",
            get(communities::get_community_media),
        )
        .route(
            "/api/v1/communities/{id}/categories",
            post(channels::create_category),
        )
        .route(
            "/api/v1/categories/{id}",
            patch(channels::update_category).delete(channels::delete_category),
        )
        .route(
            "/api/v1/communities/{id}/channels",
            get(channels::list_channels).post(channels::create_channel),
        )
        .route(
            "/api/v1/communities/{id}/channels/reorder",
            put(channels::reorder_channels),
        )
        .route("/api/v1/communities/{id}/bans", get(moderation::list_bans))
        .route(
            "/api/v1/communities/{id}/bans/{user_id}",
            put(moderation::ban_member).delete(moderation::unban_member),
        )
        .route(
            "/api/v1/communities/{id}/members/{user_id}/timeout",
            put(moderation::timeout_member),
        )
        .route(
            "/api/v1/communities/{id}/audit-logs",
            get(moderation::list_community_audit_logs),
        )
        .route(
            "/api/v1/channels/{id}",
            patch(channels::update_channel).delete(channels::delete_channel),
        )
        .route(
            "/api/v1/channels/{id}/overwrites",
            put(channels::upsert_overwrite),
        )
        .route(
            "/api/v1/channels/{id}/permissions/me",
            get(channels::get_my_channel_permissions),
        )
        .route(
            "/api/v1/communities/{id}/roles",
            get(roles::list_roles).post(roles::create_role),
        )
        .route(
            "/api/v1/roles/{id}",
            patch(roles::update_role).delete(roles::delete_role),
        )
        .route(
            "/api/v1/communities/{id}/members/{user_id}/roles/{role_id}",
            put(roles::assign_member_role).delete(roles::remove_member_role),
        )
        .route(
            "/api/v1/communities/{id}/members/{user_id}",
            delete(roles::kick_member),
        )
        .route(
            "/api/v1/communities/{id}/invites",
            get(invites::list_invites).post(invites::create_invite),
        )
        .route(
            "/api/v1/communities/{id}/invites/{code}",
            delete(invites::revoke_invite),
        )
        .route("/api/v1/invites/{code}/join", post(invites::join_by_invite))
        // Messaging, DMs, Read States & Gateway (Phase 6)
        .route("/ws/v1", get(gateway::ws_handler))
        .route("/api/v1/dms", get(dms::list_dms).post(dms::open_dm))
        .route(
            "/api/v1/channels/{id}/messages",
            get(messages::list_messages).post(messages::create_message),
        )
        .route(
            "/api/v1/channels/{id}/messages/search",
            get(messages::search_channel_messages),
        )
        .route(
            "/api/v1/communities/{id}/messages/search",
            get(messages::search_community_messages),
        )
        .route(
            "/api/v1/channels/{id}/pins",
            get(messages::list_pinned_messages),
        )
        .route(
            "/api/v1/channels/{id}/pins/{message_id}",
            put(messages::pin_message).delete(messages::unpin_message),
        )
        .route(
            "/api/v1/channels/{id}/messages/{message_id}/thread",
            get(messages::get_thread),
        )
        .route(
            "/api/v1/channels/{id}/messages/{message_id}",
            patch(messages::edit_message).delete(messages::delete_message),
        )
        .route(
            "/api/v1/communities/{id}/emojis",
            get(emojis::list_community_emojis),
        )
        .route(
            "/api/v1/communities/{id}/emojis/{emoji_id}",
            delete(emojis::delete_community_emoji),
        )
        .route("/api/v1/emojis/{id}/image", get(emojis::get_emoji_image))
        .route("/api/v1/embeds/preview", get(embeds::fetch_link_preview))
        .route("/api/v1/embeds/image", get(embeds::proxy_embed_image))
        .route("/api/v1/gifs/trending", get(gifs::trending_gifs))
        .route("/api/v1/gifs/search", get(gifs::search_gifs))
        .route(
            "/api/v1/channels/{id}/messages/{message_id}/reactions/{emoji}",
            put(messages::add_reaction).delete(messages::remove_reaction),
        )
        .route("/api/v1/channels/{id}/typing", post(messages::send_typing))
        .route("/api/v1/channels/{id}/read", post(messages::mark_read))
        .route("/api/v1/read-states", get(messages::list_read_states))
        .route(
            "/api/v1/attachments/{id}",
            get(attachments::download_attachment),
        )
        // Friends & Blocks (Phase 7)
        .route("/api/v1/friends", get(friends::list_friends))
        .route(
            "/api/v1/friends/requests",
            post(friends::send_friend_request),
        )
        .route(
            "/api/v1/friends/requests/{id}/accept",
            post(friends::accept_friend_request),
        )
        .route(
            "/api/v1/friends/requests/{id}",
            delete(friends::delete_friend_request),
        )
        .route("/api/v1/friends/{user_id}", delete(friends::remove_friend))
        .route(
            "/api/v1/blocks/{user_id}",
            post(friends::block_user).delete(friends::unblock_user),
        )
        // Voice & P2P Calls (Phase 8) & SFU (Phase 9)
        .route("/api/v1/calls/ice-servers", post(calls::mint_ice_servers))
        .route(
            "/api/v1/calls/{id}/sfu-token",
            post(voice::mint_call_sfu_token),
        )
        .route(
            "/api/v1/voice/channels/{id}/token",
            post(voice::mint_voice_channel_token),
        )
        .route(
            "/api/v1/communities/{id}/voice-states",
            get(voice::list_community_voice_states),
        )
        // Admin
        .route("/api/v1/admin/overview", get(admin::get_admin_overview))
        .route(
            "/api/v1/admin/audit-logs",
            get(admin::list_admin_audit_logs),
        )
        .route("/api/v1/admin/smtp/test", post(admin::test_smtp))
        .fallback(not_found)
        .layer(RequestBodyLimitLayer::new(1024 * 1024));

    let upload_router = Router::new()
        .route("/api/v1/attachments", post(attachments::upload_attachment))
        .route("/api/v1/users/me/avatar", post(users::upload_avatar))
        .route("/api/v1/users/me/banner", post(users::upload_banner))
        .route(
            "/api/v1/communities/{id}/icon",
            post(communities::upload_community_icon),
        )
        .route(
            "/api/v1/communities/{id}/banner",
            post(communities::upload_community_banner),
        )
        .route(
            "/api/v1/communities/{id}/emojis",
            post(emojis::upload_community_emoji),
        )
        .layer(DefaultBodyLimit::max(upload_limit))
        .layer(RequestBodyLimitLayer::new(upload_limit));

    standard_router
        .merge(upload_router)
        .layer(middleware::from_fn(apply_security_headers))
        .layer(PropagateRequestIdLayer::new(x_request_id.clone()))
        .layer(SetRequestIdLayer::new(x_request_id, UuidV7RequestId))
        .layer(TraceLayer::new_for_http())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(cors)
        .with_state(state)
}

fn build_cors_layer(origins: &[String]) -> CorsLayer {
    let base = CorsLayer::new()
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::PUT,
            Method::DELETE,
        ])
        .allow_headers([
            axum::http::header::AUTHORIZATION,
            axum::http::header::CONTENT_TYPE,
            HeaderName::from_static("idempotency-key"),
        ]);

    let parsed: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();

    if parsed.is_empty() {
        base
    } else {
        base.allow_origin(parsed)
    }
}

async fn apply_security_headers(request: Request<axum::body::Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert_with(|| HeaderValue::from_static("nosniff"));
    headers
        .entry(header::X_FRAME_OPTIONS)
        .or_insert_with(|| HeaderValue::from_static("DENY"));
    headers
        .entry(HeaderName::from_static("referrer-policy"))
        .or_insert_with(|| HeaderValue::from_static("no-referrer"));
    response
}

async fn not_found() -> (StatusCode, Json<ApiErrorEnvelope>) {
    (
        StatusCode::NOT_FOUND,
        Json(ApiErrorEnvelope::new(
            ApiErrorCode::NotFound,
            "The requested endpoint does not exist.",
            None,
            new_id(),
        )),
    )
}
