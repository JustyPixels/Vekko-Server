use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message as WsMessage, WebSocket},
    },
    response::IntoResponse,
};
use futures_util::{SinkExt, StreamExt};
use sqlx::PgPool;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;
use vox_protocol::{
    GatewayClientFrame, GatewayHelloData, GatewayInvalidSessionData, GatewayServerEvent,
    GatewayServerFrame, validation::validate_status,
};

use vox_sfu::{PeerCapabilities, SfuRuntimeCommand};

use crate::{
    auth::extractor::AuthenticatedUser, calls::SfuUpgradeContext,
    rbac::evaluate_channel_permissions, state::ServerState,
};

pub const HEARTBEAT_INTERVAL_MS: u64 = 30_000;
pub const MAX_CONNECTIONS_PER_USER: usize = 16;
const MAX_REPLAY_BUFFER: usize = 256;
const CONNECTION_CHANNEL_CAPACITY: usize = 128;
const IDLE_READ_TIMEOUT_SECS: u64 = 75;
const STALE_OFFLINE_USER_SECS: u64 = 3600;

#[derive(Debug, Clone)]
struct BufferedEvent {
    seq: u64,
    event: GatewayServerEvent,
}

#[derive(Debug)]
struct UserGatewayState {
    next_seq: u64,
    replay_buffer: VecDeque<BufferedEvent>,
    connections: HashMap<Uuid, mpsc::Sender<GatewayServerFrame>>,
    connection_order: VecDeque<Uuid>,
    presence_override: Option<String>,
    custom_status: Option<String>,
    last_activity: Instant,
}

impl Default for UserGatewayState {
    fn default() -> Self {
        Self {
            next_seq: 0,
            replay_buffer: VecDeque::new(),
            connections: HashMap::new(),
            connection_order: VecDeque::new(),
            presence_override: None,
            custom_status: None,
            last_activity: Instant::now(),
        }
    }
}

#[derive(Debug, Default)]
pub struct GatewayHub {
    users: Mutex<HashMap<Uuid, UserGatewayState>>,
}

impl GatewayHub {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn online_user_count(&self) -> usize {
        let users = self.users.lock().await;
        users.values().filter(|u| !u.connections.is_empty()).count()
    }

    async fn register_connection(
        &self,
        user_id: Uuid,
    ) -> (Uuid, mpsc::Receiver<GatewayServerFrame>, bool) {
        let conn_id = Uuid::now_v7();
        let (tx, rx) = mpsc::channel(CONNECTION_CHANNEL_CAPACITY);
        let mut users = self.users.lock().await;
        if users.len() > 1024 {
            let stale_after = Duration::from_secs(STALE_OFFLINE_USER_SECS);
            users.retain(|_, s| {
                !s.connections.is_empty() || s.last_activity.elapsed() < stale_after
            });
        }
        let state = users.entry(user_id).or_default();
        let was_offline = state.connections.is_empty();
        while state.connections.len() >= MAX_CONNECTIONS_PER_USER {
            if let Some(oldest_id) = state.connection_order.pop_front() {
                state.connections.remove(&oldest_id);
            } else {
                break;
            }
        }
        state.connections.insert(conn_id, tx);
        state.connection_order.push_back(conn_id);
        state.last_activity = Instant::now();
        (conn_id, rx, was_offline)
    }

    async fn unregister_connection(&self, user_id: Uuid, conn_id: Uuid) -> (bool, Option<String>) {
        let mut users = self.users.lock().await;
        if let Some(state) = users.get_mut(&user_id) {
            state.connections.remove(&conn_id);
            state.connection_order.retain(|id| *id != conn_id);
            state.last_activity = Instant::now();
            let is_now_offline = state.connections.is_empty();
            return (is_now_offline, state.custom_status.clone());
        }
        (false, None)
    }

    pub async fn effective_status(&self, user_id: Uuid) -> String {
        let users = self.users.lock().await;
        let Some(state) = users.get(&user_id) else {
            return String::from("offline");
        };
        if state.connections.is_empty() {
            return String::from("offline");
        }
        state
            .presence_override
            .clone()
            .unwrap_or_else(|| String::from("online"))
    }

    pub async fn effective_statuses(&self, user_ids: &[Uuid]) -> HashMap<Uuid, String> {
        let users = self.users.lock().await;
        let mut out = HashMap::with_capacity(user_ids.len());
        for &uid in user_ids {
            let status = match users.get(&uid) {
                Some(state) if !state.connections.is_empty() => state
                    .presence_override
                    .clone()
                    .unwrap_or_else(|| String::from("online")),
                _ => String::from("offline"),
            };
            out.insert(uid, status);
        }
        out
    }

    async fn visible_peers_for_user(pool: &PgPool, user_id: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT DISTINCT peer_id FROM (
                SELECT CASE WHEN user_a = $1 THEN user_b ELSE user_a END AS peer_id
                FROM friendships
                WHERE user_a = $1 OR user_b = $1
                UNION
                SELECT p2.user_id AS peer_id
                FROM dm_participants p1
                JOIN dm_participants p2 ON p2.channel_id = p1.channel_id
                WHERE p1.user_id = $1 AND p2.user_id <> $1
                UNION
                SELECT cm2.user_id AS peer_id
                FROM community_members cm1
                JOIN community_members cm2 ON cm2.community_id = cm1.community_id
                WHERE cm1.user_id = $1 AND cm2.user_id <> $1
            ) peers
            WHERE NOT EXISTS (
                SELECT 1 FROM user_blocks ub
                WHERE (ub.blocker_id = $1 AND ub.blocked_id = peers.peer_id)
                   OR (ub.blocker_id = peers.peer_id AND ub.blocked_id = $1)
            )",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    }

    async fn initialize_connection_presence(
        &self,
        pool: &PgPool,
        user_id: Uuid,
    ) -> (String, Option<String>) {
        let row = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT status, custom_status FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();

        let (db_status, db_custom) = row.unwrap_or_else(|| (String::from("online"), None));
        let mut users = self.users.lock().await;
        let state = users.entry(user_id).or_default();
        if state.presence_override.is_none() {
            let initial = match db_status.as_str() {
                "idle" | "dnd" => db_status,
                _ => String::from("online"),
            };
            state.presence_override = Some(initial);
        }
        if state.custom_status.is_none() {
            state.custom_status = db_custom;
        }
        let effective = if state.connections.is_empty() {
            String::from("offline")
        } else {
            state
                .presence_override
                .clone()
                .unwrap_or_else(|| String::from("online"))
        };
        (effective, state.custom_status.clone())
    }

    pub async fn set_user_presence(
        &self,
        pool: &PgPool,
        user_id: Uuid,
        status: String,
        custom_status: Option<String>,
    ) {
        let effective = {
            let mut users = self.users.lock().await;
            let state = users.entry(user_id).or_default();
            state.presence_override = Some(status.clone());
            state.custom_status = custom_status.clone();
            if state.connections.is_empty() {
                String::from("offline")
            } else {
                status
            }
        };

        let mut recipients = Self::visible_peers_for_user(pool, user_id).await;
        recipients.push(user_id);
        self.publish_to_users(
            &recipients,
            GatewayServerEvent::PresenceUpdate {
                user_id,
                status: effective,
                custom_status,
            },
        )
        .await;
    }

    async fn replay_since(
        &self,
        user_id: Uuid,
        last_seq: u64,
    ) -> Result<Vec<GatewayServerFrame>, GatewayInvalidSessionData> {
        let users = self.users.lock().await;
        let Some(state) = users.get(&user_id) else {
            if last_seq == 0 {
                return Ok(Vec::new());
            }
            return Err(GatewayInvalidSessionData {
                resync_required: true,
                reason: String::from("session state unavailable; full resync required"),
            });
        };

        if last_seq == state.next_seq {
            return Ok(Vec::new());
        }

        if last_seq > state.next_seq {
            return Err(GatewayInvalidSessionData {
                resync_required: true,
                reason: String::from("client sequence ahead of server state"),
            });
        }

        let Some(oldest) = state.replay_buffer.front() else {
            return Err(GatewayInvalidSessionData {
                resync_required: true,
                reason: String::from("replay buffer empty; full resync required"),
            });
        };

        if last_seq + 1 < oldest.seq {
            return Err(GatewayInvalidSessionData {
                resync_required: true,
                reason: String::from("sequence gap exceeds replay buffer; full resync required"),
            });
        }

        let frames = state
            .replay_buffer
            .iter()
            .filter(|item| item.seq > last_seq)
            .map(|item| GatewayServerFrame::Dispatch {
                seq: item.seq,
                event: item.event.clone(),
            })
            .collect();
        Ok(frames)
    }

    pub async fn publish_to_users(&self, user_ids: &[Uuid], event: GatewayServerEvent) {
        let unique: HashSet<Uuid> = user_ids.iter().copied().collect();
        if unique.is_empty() {
            return;
        }

        {
            let mut users = self.users.lock().await;
            for user_id in unique {
                let state = users.entry(user_id).or_default();
                state.next_seq += 1;
                let seq = state.next_seq;
                if state.replay_buffer.len() >= MAX_REPLAY_BUFFER {
                    state.replay_buffer.pop_front();
                }
                state.replay_buffer.push_back(BufferedEvent {
                    seq,
                    event: event.clone(),
                });

                let frame = GatewayServerFrame::Dispatch {
                    seq,
                    event: event.clone(),
                };
                // Preserve sequence order. A slow socket must reconnect and resume.
                state
                    .connections
                    .retain(|_, tx| tx.try_send(frame.clone()).is_ok());
                state
                    .connection_order
                    .retain(|id| state.connections.contains_key(id));
            }
        }
    }

    pub async fn broadcast_to_channel(
        &self,
        pool: &PgPool,
        channel_id: Uuid,
        event: GatewayServerEvent,
    ) {
        let channel_row = sqlx::query_as::<_, (Option<Uuid>, String)>(
            "SELECT community_id, kind FROM channels WHERE id = $1",
        )
        .bind(channel_id)
        .fetch_optional(pool)
        .await;

        let Ok(Some((community_id, _kind))) = channel_row else {
            return;
        };

        let recipients = match community_id {
            Some(cid) => {
                let member_ids = sqlx::query_scalar::<_, Uuid>(
                    "SELECT user_id FROM community_members WHERE community_id = $1",
                )
                .bind(cid)
                .fetch_all(pool)
                .await
                .unwrap_or_default();

                let mut allowed = Vec::new();
                for uid in member_ids {
                    if evaluate_channel_permissions(pool, channel_id, uid)
                        .await
                        .is_ok()
                    {
                        allowed.push(uid);
                    }
                }
                allowed
            }
            None => sqlx::query_scalar::<_, Uuid>(
                "SELECT user_id FROM dm_participants WHERE channel_id = $1",
            )
            .bind(channel_id)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        };

        self.publish_to_users(&recipients, event).await;
    }
}

pub async fn ws_handler(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(state, user.user_id, socket))
}

async fn handle_socket(state: Arc<ServerState>, user_id: Uuid, socket: WebSocket) {
    let (conn_id, mut rx, was_offline) = state.gateway.register_connection(user_id).await;
    let (mut ws_sender, mut ws_receiver) = socket.split();

    let server_time = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z"));
    let hello = GatewayServerFrame::Hello {
        d: GatewayHelloData {
            heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
            user_id,
            server_time,
        },
    };
    if let Ok(payload) = serde_json::to_string(&hello)
        && ws_sender
            .send(WsMessage::Text(payload.into()))
            .await
            .is_err()
    {
        let _ = state.gateway.unregister_connection(user_id, conn_id).await;
        return;
    }

    if was_offline && let Some(pool) = state.db.as_ref() {
        let (effective, custom_status) = state
            .gateway
            .initialize_connection_presence(pool, user_id)
            .await;
        if effective != "offline" {
            let peers = GatewayHub::visible_peers_for_user(pool, user_id).await;
            state
                .gateway
                .publish_to_users(
                    &peers,
                    GatewayServerEvent::PresenceUpdate {
                        user_id,
                        status: effective,
                        custom_status,
                    },
                )
                .await;
        }
    }

    let (direct_tx, mut direct_rx) = mpsc::channel::<GatewayServerFrame>(MAX_REPLAY_BUFFER + 16);

    let mut writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                maybe_frame = rx.recv() => {
                    let Some(frame) = maybe_frame else { break; };
                    let Ok(payload) = serde_json::to_string(&frame) else { continue; };
                    if !matches!(tokio::time::timeout(Duration::from_secs(15), ws_sender.send(WsMessage::Text(payload.into()))).await, Ok(Ok(()))) {
                        break;
                    }
                }
                maybe_direct = direct_rx.recv() => {
                    let Some(frame) = maybe_direct else { break; };
                    let Ok(payload) = serde_json::to_string(&frame) else { continue; };
                    if !matches!(tokio::time::timeout(Duration::from_secs(15), ws_sender.send(WsMessage::Text(payload.into()))).await, Ok(Ok(()))) {
                        break;
                    }
                }
            }
        }
    });

    let read_timeout = Duration::from_secs(IDLE_READ_TIMEOUT_SECS);
    loop {
        let read = tokio::select! {
            _ = &mut writer_task => break,
            result = tokio::time::timeout(read_timeout, ws_receiver.next()) => result,
        };
        let Ok(Some(Ok(msg))) = read else {
            break;
        };
        match msg {
            WsMessage::Text(text) => {
                let Ok(frame) = serde_json::from_str::<GatewayClientFrame>(&text) else {
                    continue;
                };
                match frame {
                    GatewayClientFrame::Heartbeat { .. } => {
                        let _ = direct_tx.send(GatewayServerFrame::HeartbeatAck).await;
                    }
                    GatewayClientFrame::Resume { d } => {
                        match state.gateway.replay_since(user_id, d.last_seq).await {
                            Ok(frames) => {
                                for f in frames {
                                    if direct_tx.send(f).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            Err(invalid) => {
                                let _ = direct_tx
                                    .send(GatewayServerFrame::InvalidSession { d: invalid })
                                    .await;
                            }
                        }
                    }
                    GatewayClientFrame::PresenceUpdate { d } => {
                        if let Ok(valid_status) = validate_status(&d.status)
                            && let Some(pool) = state.db.as_ref()
                        {
                            let custom = d
                                .custom_status
                                .map(|s| s.trim().chars().take(128).collect::<String>())
                                .filter(|s| !s.is_empty());
                            let _ = sqlx::query(
                                "UPDATE users SET status = $2, custom_status = $3, updated_at = NOW() WHERE id = $1",
                            )
                            .bind(user_id)
                            .bind(&valid_status)
                            .bind(&custom)
                            .execute(pool)
                            .await;
                            state
                                .gateway
                                .set_user_presence(pool, user_id, valid_status, custom)
                                .await;
                        }
                    }
                    GatewayClientFrame::CallInvite { d } => {
                        if let Some(pool) = state.db.as_ref() {
                            state
                                .voice_channels
                                .handle_user_disconnect(pool, &state.gateway, user_id)
                                .await;
                            state
                                .calls
                                .handle_user_disconnect(&state.gateway, user_id)
                                .await;
                            state
                                .calls
                                .invite_call(
                                    pool,
                                    &state.gateway,
                                    state.config.turn.p2p_allowed,
                                    user_id,
                                    d,
                                )
                                .await;
                        }
                    }
                    GatewayClientFrame::CallAccept { d } => {
                        if let Some(pool) = state.db.as_ref() {
                            state
                                .voice_channels
                                .handle_user_disconnect(pool, &state.gateway, user_id)
                                .await;
                            state
                                .calls
                                .leave_other_calls(&state.gateway, user_id, Some(d.call_id))
                                .await;
                            let local_candidate = state.sfu_local_candidate().await;
                            let sfu_ctx = SfuUpgradeContext {
                                livekit: &state.config.livekit,
                                sfu_config: &state.config.sfu,
                                sfu: &state.sfu,
                                local_candidate,
                                public_url: state.config.public_url.as_deref(),
                            };
                            state
                                .calls
                                .accept_call(pool, &state.gateway, &sfu_ctx, user_id, d.call_id)
                                .await;
                        }
                    }
                    GatewayClientFrame::CallReject { d } => {
                        state
                            .calls
                            .reject_call(&state.gateway, user_id, d.call_id)
                            .await;
                    }
                    GatewayClientFrame::CallHangup { d } => {
                        state
                            .calls
                            .hangup_call(&state.gateway, user_id, d.call_id)
                            .await;
                    }
                    GatewayClientFrame::CallOffer { d } => {
                        state.calls.relay_offer(&state.gateway, user_id, d).await;
                    }
                    GatewayClientFrame::CallAnswer { d } => {
                        state.calls.relay_answer(&state.gateway, user_id, d).await;
                    }
                    GatewayClientFrame::CallIceCandidate { d } => {
                        state
                            .calls
                            .relay_ice_candidate(&state.gateway, user_id, d)
                            .await;
                    }
                    GatewayClientFrame::CallMediaState { d } => {
                        if let Some(rt) = state.sfu_runtime.read().await.as_ref() {
                            let _ = rt.send(SfuRuntimeCommand::SetMuted {
                                user_id,
                                muted: d.muted,
                            });
                        }
                        let local_candidate = state.sfu_local_candidate().await;
                        let sfu_ctx = SfuUpgradeContext {
                            livekit: &state.config.livekit,
                            sfu_config: &state.config.sfu,
                            sfu: &state.sfu,
                            local_candidate,
                            public_url: state.config.public_url.as_deref(),
                        };
                        state
                            .calls
                            .update_media_state(&state.gateway, &sfu_ctx, user_id, d)
                            .await;
                    }
                    GatewayClientFrame::VoiceChannelLeave { d } => {
                        if let Some(rt) = state.sfu_runtime.read().await.as_ref() {
                            let _ = rt.send(SfuRuntimeCommand::LeavePeer {
                                room_name: format!("voice_{}", d.channel_id),
                                user_id,
                            });
                        }
                        if let Some(pool) = state.db.as_ref() {
                            state
                                .voice_channels
                                .leave_channel(pool, &state.gateway, d.channel_id, user_id)
                                .await;
                        }
                    }
                    GatewayClientFrame::VoiceChannelMediaState { d } => {
                        if let Some(rt) = state.sfu_runtime.read().await.as_ref() {
                            let _ = rt.send(SfuRuntimeCommand::SetMuted {
                                user_id,
                                muted: d.muted,
                            });
                        }
                        if let Some(pool) = state.db.as_ref() {
                            state
                                .voice_channels
                                .update_media_state(pool, &state.gateway, user_id, d)
                                .await;
                        }
                    }
                    GatewayClientFrame::SfuSignal { d } => {
                        let rt = state.sfu_runtime.read().await.clone();
                        if let Some(rt) = rt {
                            let display_name = if let Some(pool) = state.db.as_ref() {
                                sqlx::query_scalar::<_, String>(
                                    "SELECT display_name FROM users WHERE id = $1",
                                )
                                .bind(user_id)
                                .fetch_optional(pool)
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| String::from("User"))
                            } else {
                                String::from("User")
                            };
                            if let Err(err) = rt.send_signal(
                                user_id,
                                display_name,
                                PeerCapabilities::default(),
                                d,
                            ) {
                                tracing::debug!(?user_id, %err, "failed to forward SFU signal");
                            }
                        }
                    }
                }
            }
            WsMessage::Close(_) => break,
            WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Binary(_) => {}
        }
    }

    drop(direct_tx);
    writer_task.abort();
    let (is_now_offline, custom_status) =
        state.gateway.unregister_connection(user_id, conn_id).await;
    if is_now_offline {
        if let Some(rt) = state.sfu_runtime.read().await.as_ref() {
            let _ = rt.send(SfuRuntimeCommand::RemoveUserEverywhere { user_id });
        }
    }
    if is_now_offline && let Some(pool) = state.db.as_ref() {
        state
            .calls
            .handle_user_disconnect(&state.gateway, user_id)
            .await;
        state
            .voice_channels
            .handle_user_disconnect(pool, &state.gateway, user_id)
            .await;
        let peers = GatewayHub::visible_peers_for_user(pool, user_id).await;
        state
            .gateway
            .publish_to_users(
                &peers,
                GatewayServerEvent::PresenceUpdate {
                    user_id,
                    status: String::from("offline"),
                    custom_status,
                },
            )
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slow_connection_closes_and_dropped_frame_is_replayable() {
        let hub = GatewayHub::new();
        let uid = Uuid::now_v7();
        let (_, mut rx, _) = hub.register_connection(uid).await;
        for _ in 0..=CONNECTION_CHANNEL_CAPACITY {
            hub.publish_to_users(
                &[uid],
                GatewayServerEvent::PresenceUpdate {
                    user_id: uid,
                    status: "online".into(),
                    custom_status: None,
                },
            )
            .await;
        }
        assert!(rx.is_closed());
        while rx.try_recv().is_ok() {}
        let frames = hub
            .replay_since(uid, CONNECTION_CHANNEL_CAPACITY as u64)
            .await
            .expect("resume");
        assert_eq!(frames.len(), 1);
    }

    #[tokio::test]
    async fn enforces_max_connections_per_user_evicting_oldest() {
        let hub = GatewayHub::new();
        let uid = Uuid::now_v7();
        let mut receivers = Vec::new();
        for _ in 0..=MAX_CONNECTIONS_PER_USER {
            let (_cid, rx, _) = hub.register_connection(uid).await;
            receivers.push(rx);
        }
        let users = hub.users.lock().await;
        let state = users.get(&uid).expect("user state exists");
        assert_eq!(state.connections.len(), MAX_CONNECTIONS_PER_USER);
    }
}
