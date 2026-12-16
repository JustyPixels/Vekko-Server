use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::Arc,
};

use sqlx::PgPool;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::Mutex;
use uuid::Uuid;
use vox_protocol::{
    CallIceCandidateData, CallInviteData, CallMediaStateData, CallParticipantDto, CallSdpData,
    CallSessionDto, GatewayServerEvent, SfuBackendKind, new_id,
};
use vox_sfu::{PeerCapabilities, SfuRoomManager};

use crate::{
    config::{LiveKitConfig, SfuConfig},
    gateway::GatewayHub,
    livekit::mint_room_token,
};

pub struct SfuUpgradeContext<'a> {
    pub livekit: &'a LiveKitConfig,
    pub sfu_config: &'a SfuConfig,
    pub sfu: &'a Arc<SfuRoomManager>,
    pub local_candidate: Option<SocketAddr>,
    pub public_url: Option<&'a str>,
}

impl<'a> SfuUpgradeContext<'a> {
    #[must_use]
    pub fn is_sfu_available(&self) -> bool {
        self.sfu_config.backend == SfuBackendKind::VoxStr0m || self.livekit.is_enabled()
    }
}

pub const MAX_P2P_PARTICIPANTS: usize = 3;

#[derive(Debug, Clone)]
struct ActiveCall {
    call_id: Uuid,
    channel_id: Uuid,
    initiator_id: Uuid,
    topology: String,
    prefer_sfu: bool,
    created_at: String,
    invited: HashSet<Uuid>,
    participants: HashMap<Uuid, CallParticipantDto>,
}

impl ActiveCall {
    fn to_dto(&self) -> CallSessionDto {
        let mut participants: Vec<CallParticipantDto> =
            self.participants.values().cloned().collect();
        participants.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        CallSessionDto {
            call_id: self.call_id,
            channel_id: self.channel_id,
            initiator_id: self.initiator_id,
            topology: self.topology.clone(),
            participants,
            max_p2p_participants: MAX_P2P_PARTICIPANTS,
            created_at: self.created_at.clone(),
        }
    }

    fn all_recipients(&self) -> Vec<Uuid> {
        self.participants
            .keys()
            .copied()
            .chain(self.invited.iter().copied())
            .collect()
    }
}

#[derive(Debug, Default)]
pub struct CallSignalingManager {
    calls: Mutex<HashMap<Uuid, ActiveCall>>,
}

impl CallSignalingManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    async fn load_user_summary(pool: &PgPool, user_id: Uuid) -> Option<(String, String)> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT username, display_name FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
    }

    async fn verify_channel_access(pool: &PgPool, channel_id: Uuid, user_id: Uuid) -> bool {
        let channel =
            sqlx::query_as::<_, (Option<Uuid>,)>("SELECT community_id FROM channels WHERE id = $1")
                .bind(channel_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();

        let Some((community_id,)) = channel else {
            return false;
        };

        match community_id {
            Some(cid) => sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM community_members WHERE community_id = $1 AND user_id = $2)",
            )
            .bind(cid)
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap_or(false),
            None => sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM dm_participants WHERE channel_id = $1 AND user_id = $2)",
            )
            .bind(channel_id)
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap_or(false),
        }
    }

    async fn is_blocked_between(pool: &PgPool, a: Uuid, b: Uuid) -> bool {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(
                SELECT 1 FROM user_blocks
                WHERE (blocker_id = $1 AND blocked_id = $2)
                   OR (blocker_id = $2 AND blocked_id = $1)
            )",
        )
        .bind(a)
        .bind(b)
        .fetch_one(pool)
        .await
        .unwrap_or(false)
    }

    pub async fn invite_call(
        &self,
        pool: &PgPool,
        gateway: &Arc<GatewayHub>,
        p2p_allowed: bool,
        caller_id: Uuid,
        data: CallInviteData,
    ) {
        if !p2p_allowed {
            return;
        }
        if !Self::verify_channel_access(pool, data.channel_id, caller_id).await {
            return;
        }
        let Some((caller_username, caller_display_name)) =
            Self::load_user_summary(pool, caller_id).await
        else {
            return;
        };

        let mut targets: Vec<Uuid> = Vec::new();
        for target_id in data.target_user_ids {
            if target_id == caller_id || targets.contains(&target_id) {
                continue;
            }
            if !Self::verify_channel_access(pool, data.channel_id, target_id).await {
                continue;
            }
            if Self::is_blocked_between(pool, caller_id, target_id).await {
                continue;
            }
            targets.push(target_id);
        }
        if targets.is_empty() {
            return;
        }

        let call_id = new_id();
        let created_at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z"));

        let mut participants = HashMap::new();
        participants.insert(
            caller_id,
            CallParticipantDto {
                user_id: caller_id,
                username: caller_username,
                display_name: caller_display_name.clone(),
                muted: false,
                deafened: false,
                speaking: false,
                camera_on: false,
                screen_sharing: false,
            },
        );

        let prefer_sfu = data.routing_preference.as_deref() == Some("prefer_sfu");
        let invited: HashSet<Uuid> = targets.iter().copied().collect();
        let call = ActiveCall {
            call_id,
            channel_id: data.channel_id,
            initiator_id: caller_id,
            topology: String::from("p2p"),
            prefer_sfu,
            created_at,
            invited,
            participants,
        };
        let dto = call.to_dto();

        {
            let mut calls = self.calls.lock().await;
            calls.insert(call_id, call);
        }

        let mut recipients = targets;
        recipients.push(caller_id);
        gateway
            .publish_to_users(
                &recipients,
                GatewayServerEvent::CallIncoming {
                    call: Box::new(dto),
                    from_user_id: caller_id,
                    from_display_name: caller_display_name,
                },
            )
            .await;
    }

    pub async fn is_call_member(&self, call_id: Uuid, user_id: Uuid) -> bool {
        let calls = self.calls.lock().await;
        calls
            .get(&call_id)
            .is_some_and(|c| c.participants.contains_key(&user_id))
    }

    pub async fn accept_call(
        &self,
        pool: &PgPool,
        gateway: &Arc<GatewayHub>,
        sfu_ctx: &SfuUpgradeContext<'_>,
        user_id: Uuid,
        call_id: Uuid,
    ) {
        let Some((username, display_name)) = Self::load_user_summary(pool, user_id).await else {
            return;
        };

        let sfu_available = sfu_ctx.is_sfu_available();
        let mut upgrade_required: Option<(Vec<Uuid>, usize)> = None;
        let mut upgrade_sfu: Option<CallSessionDto> = None;
        let mut accepted_event: Option<(Vec<Uuid>, CallSessionDto)> = None;

        {
            let mut calls = self.calls.lock().await;
            let Some(call) = calls.get_mut(&call_id) else {
                return;
            };
            if !call.invited.contains(&user_id) && !call.participants.contains_key(&user_id) {
                return;
            }

            let would_exceed_p2p = !call.participants.contains_key(&user_id)
                && (call.participants.len() >= MAX_P2P_PARTICIPANTS || call.topology == "sfu");
            let should_use_sfu_preference = call.prefer_sfu && sfu_available;

            if would_exceed_p2p && !sfu_available {
                let mut recipients = call.all_recipients();
                recipients.push(user_id);
                upgrade_required = Some((recipients, call.participants.len() + 1));
            } else {
                call.invited.remove(&user_id);
                call.participants.insert(
                    user_id,
                    CallParticipantDto {
                        user_id,
                        username,
                        display_name,
                        muted: false,
                        deafened: false,
                        speaking: false,
                        camera_on: false,
                        screen_sharing: false,
                    },
                );
                if (would_exceed_p2p || should_use_sfu_preference) && sfu_available {
                    call.topology = String::from("sfu");
                    upgrade_sfu = Some(call.to_dto());
                } else {
                    let dto = call.to_dto();
                    let recipients: Vec<Uuid> = call.participants.keys().copied().collect();
                    accepted_event = Some((recipients, dto));
                }
            }
        }

        if let Some((recipients, count)) = upgrade_required {
            gateway
                .publish_to_users(
                    &recipients,
                    GatewayServerEvent::CallUpgradeRequired {
                        call_id,
                        participant_count: count,
                        reason: String::from(
                            "P2P calls support at most 3 participants and no SFU backend is configured on this server.",
                        ),
                    },
                )
                .await;
            return;
        }

        if let Some(dto) = upgrade_sfu {
            Self::publish_sfu_upgrade(gateway, sfu_ctx, &dto).await;
            return;
        }

        if let Some((recipients, dto)) = accepted_event {
            gateway
                .publish_to_users(
                    &recipients,
                    GatewayServerEvent::CallAccepted {
                        call: Box::new(dto),
                        user_id,
                    },
                )
                .await;
        }
    }

    pub async fn reject_call(&self, gateway: &Arc<GatewayHub>, user_id: Uuid, call_id: Uuid) {
        let (notify_users, end_call) = {
            let mut calls = self.calls.lock().await;
            let Some(call) = calls.get_mut(&call_id) else {
                return;
            };
            if !call.invited.remove(&user_id) {
                return;
            }
            let mut notify_users = call.all_recipients();
            notify_users.push(user_id);
            let mut end_call = false;
            if call.invited.is_empty() && call.participants.len() <= 1 {
                end_call = true;
                calls.remove(&call_id);
            }
            (notify_users, end_call)
        };

        gateway
            .publish_to_users(
                &notify_users,
                GatewayServerEvent::CallRejected { call_id, user_id },
            )
            .await;

        if end_call {
            gateway
                .publish_to_users(
                    &notify_users,
                    GatewayServerEvent::CallEnded {
                        call_id,
                        reason: String::from("rejected"),
                    },
                )
                .await;
        }
    }

    pub async fn hangup_call(&self, gateway: &Arc<GatewayHub>, user_id: Uuid, call_id: Uuid) {
        let (recipients, should_end) = {
            let mut calls = self.calls.lock().await;
            let Some(call) = calls.get_mut(&call_id) else {
                return;
            };
            let removed =
                call.participants.remove(&user_id).is_some() || call.invited.remove(&user_id);
            if !removed {
                return;
            }
            let mut recipients = call.all_recipients();
            recipients.push(user_id);
            let mut should_end = false;
            if call.participants.len() <= 1 && call.invited.is_empty() {
                should_end = true;
                calls.remove(&call_id);
            }
            (recipients, should_end)
        };

        if should_end {
            gateway
                .publish_to_users(
                    &recipients,
                    GatewayServerEvent::CallEnded {
                        call_id,
                        reason: String::from("hangup"),
                    },
                )
                .await;
        }
    }

    pub async fn relay_offer(
        &self,
        gateway: &Arc<GatewayHub>,
        from_user_id: Uuid,
        data: CallSdpData,
    ) {
        let allowed = {
            let calls = self.calls.lock().await;
            calls.get(&data.call_id).is_some_and(|c| {
                c.participants.contains_key(&from_user_id)
                    && c.participants.contains_key(&data.target_user_id)
            })
        };
        if !allowed {
            return;
        }
        gateway
            .publish_to_users(
                &[data.target_user_id],
                GatewayServerEvent::CallOffer {
                    call_id: data.call_id,
                    from_user_id,
                    sdp: data.sdp,
                },
            )
            .await;
    }

    pub async fn relay_answer(
        &self,
        gateway: &Arc<GatewayHub>,
        from_user_id: Uuid,
        data: CallSdpData,
    ) {
        let allowed = {
            let calls = self.calls.lock().await;
            calls.get(&data.call_id).is_some_and(|c| {
                c.participants.contains_key(&from_user_id)
                    && c.participants.contains_key(&data.target_user_id)
            })
        };
        if !allowed {
            return;
        }
        gateway
            .publish_to_users(
                &[data.target_user_id],
                GatewayServerEvent::CallAnswer {
                    call_id: data.call_id,
                    from_user_id,
                    sdp: data.sdp,
                },
            )
            .await;
    }

    pub async fn relay_ice_candidate(
        &self,
        gateway: &Arc<GatewayHub>,
        from_user_id: Uuid,
        data: CallIceCandidateData,
    ) {
        let allowed = {
            let calls = self.calls.lock().await;
            calls.get(&data.call_id).is_some_and(|c| {
                c.participants.contains_key(&from_user_id)
                    && c.participants.contains_key(&data.target_user_id)
            })
        };
        if !allowed {
            return;
        }
        gateway
            .publish_to_users(
                &[data.target_user_id],
                GatewayServerEvent::CallIceCandidate {
                    call_id: data.call_id,
                    from_user_id,
                    candidate: data.candidate,
                    sdp_mid: data.sdp_mid,
                    sdp_mline_index: data.sdp_mline_index,
                },
            )
            .await;
    }

    async fn publish_sfu_upgrade(
        gateway: &Arc<GatewayHub>,
        sfu_ctx: &SfuUpgradeContext<'_>,
        dto: &CallSessionDto,
    ) {
        let room_name = format!("call_{}", dto.call_id);
        match sfu_ctx.sfu_config.backend {
            SfuBackendKind::VoxStr0m => {
                let url = sfu_ctx
                    .public_url
                    .map(str::to_string)
                    .unwrap_or_else(|| String::from("vox-str0m://embedded"));
                for p in &dto.participants {
                    if sfu_ctx
                        .sfu
                        .join_peer(
                            &room_name,
                            p.user_id,
                            p.display_name.clone(),
                            PeerCapabilities::default(),
                            sfu_ctx.local_candidate,
                        )
                        .await
                        .is_ok()
                    {
                        gateway
                            .publish_to_users(
                                &[p.user_id],
                                GatewayServerEvent::CallUpgradeToSfu {
                                    call: Box::new(dto.clone()),
                                    livekit_url: url.clone(),
                                    room_name: room_name.clone(),
                                    token: format!("vox-sfu:{}", p.user_id),
                                    sfu_backend: SfuBackendKind::VoxStr0m,
                                },
                            )
                            .await;
                    }
                }
            }
            SfuBackendKind::Livekit => {
                for p in &dto.participants {
                    if let Ok((lk_url, token)) = mint_room_token(
                        sfu_ctx.livekit,
                        p.user_id,
                        &p.display_name,
                        &room_name,
                        true,
                        true,
                    ) {
                        gateway
                            .publish_to_users(
                                &[p.user_id],
                                GatewayServerEvent::CallUpgradeToSfu {
                                    call: Box::new(dto.clone()),
                                    livekit_url: lk_url,
                                    room_name: room_name.clone(),
                                    token,
                                    sfu_backend: SfuBackendKind::Livekit,
                                },
                            )
                            .await;
                    }
                }
            }
        }
    }

    pub async fn update_media_state(
        &self,
        gateway: &Arc<GatewayHub>,
        sfu_ctx: &SfuUpgradeContext<'_>,
        user_id: Uuid,
        data: CallMediaStateData,
    ) {
        let sfu_available = sfu_ctx.is_sfu_available();
        let (recipients, upgrade_sfu): (Option<Vec<Uuid>>, Option<CallSessionDto>) = {
            let mut calls = self.calls.lock().await;
            let Some(call) = calls.get_mut(&data.call_id) else {
                return;
            };
            let Some(part) = call.participants.get_mut(&user_id) else {
                return;
            };
            part.muted = data.muted;
            part.deafened = data.deafened;
            part.speaking = data.speaking;
            part.camera_on = data.camera_on;
            part.screen_sharing = data.screen_sharing;

            let recipients: Vec<Uuid> = call.participants.keys().copied().collect();
            let upgrade = if data.screen_sharing
                && call.topology == "p2p"
                && call.participants.len() >= 3
                && sfu_available
            {
                call.topology = String::from("sfu");
                Some(call.to_dto())
            } else {
                None
            };
            (Some(recipients), upgrade)
        };

        if let Some(recipients) = recipients {
            gateway
                .publish_to_users(
                    &recipients,
                    GatewayServerEvent::CallMediaState {
                        call_id: data.call_id,
                        user_id,
                        muted: data.muted,
                        deafened: data.deafened,
                        speaking: data.speaking,
                        camera_on: data.camera_on,
                        screen_sharing: data.screen_sharing,
                    },
                )
                .await;
        }

        if let Some(dto) = upgrade_sfu {
            Self::publish_sfu_upgrade(gateway, sfu_ctx, &dto).await;
        }
    }

    pub async fn leave_other_calls(
        &self,
        gateway: &Arc<GatewayHub>,
        user_id: Uuid,
        keep_call_id: Option<Uuid>,
    ) {
        let call_ids: Vec<Uuid> = {
            let calls = self.calls.lock().await;
            calls
                .iter()
                .filter(|(id, c)| {
                    Some(**id) != keep_call_id
                        && (c.participants.contains_key(&user_id) || c.invited.contains(&user_id))
                })
                .map(|(id, _)| *id)
                .collect()
        };

        for call_id in call_ids {
            self.hangup_call(gateway, user_id, call_id).await;
        }
    }

    pub async fn handle_user_disconnect(&self, gateway: &Arc<GatewayHub>, user_id: Uuid) {
        self.leave_other_calls(gateway, user_id, None).await;
    }
}
