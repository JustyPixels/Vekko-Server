use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    attachments::AttachmentDto,
    friends::{FriendRequestDto, PresenceUpdateData},
    voice::{
        CallIceCandidateData, CallIdData, CallInviteData, CallMediaStateData, CallSdpData,
        CallSessionDto, SfuActiveSpeakersData, SfuBackendKind, SfuDiagnosticsData,
        SfuSignalMessage, VoiceChannelActionData, VoiceChannelMediaStateData, VoiceChannelStateDto,
    },
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessageReactionDto {
    pub emoji: String,
    pub count: usize,
    pub reacted_by_me: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessageReplyPreview {
    pub id: Uuid,
    pub author_id: Uuid,
    pub author_display_name: String,
    pub content_preview: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessageDto {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub community_id: Option<Uuid>,
    pub author_id: Uuid,
    pub author_username: String,
    #[serde(default)]
    pub author_tag: String,
    pub author_display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_avatar_key: Option<String>,
    pub reply_to_id: Option<Uuid>,
    pub reply_preview: Option<MessageReplyPreview>,
    pub client_nonce: Option<Uuid>,
    pub content: String,
    #[serde(default)]
    pub embeds_allowed: bool,
    pub mentions_everyone: bool,
    pub mentioned_user_ids: Vec<Uuid>,
    pub reactions: Vec<MessageReactionDto>,
    #[serde(default)]
    pub attachments: Vec<AttachmentDto>,
    #[serde(default)]
    pub pinned_at: Option<String>,
    #[serde(default)]
    pub pinned_by: Option<Uuid>,
    #[serde(default)]
    pub thread_root_id: Option<Uuid>,
    #[serde(default)]
    pub thread_reply_count: i64,
    #[serde(default)]
    pub thread_last_reply_at: Option<String>,
    pub edited_at: Option<String>,
    pub deleted_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessagePageResponse {
    pub items: Vec<MessageDto>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessageSearchResponse {
    pub items: Vec<MessageDto>,
    pub total_estimate: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadResponse {
    pub root: MessageDto,
    pub replies: Vec<MessageDto>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommunityEmojiDto {
    pub id: Uuid,
    pub community_id: Uuid,
    pub name: String,
    pub uploader_id: Uuid,
    pub mime_type: String,
    pub animated: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkEmbedDto {
    pub url: String,
    pub site_name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub image_url: Option<String>,
    pub content_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreateMessageRequest {
    pub content: String,
    pub reply_to_id: Option<Uuid>,
    pub client_nonce: Option<Uuid>,
    #[serde(default)]
    pub attachment_ids: Vec<Uuid>,
    #[serde(default)]
    pub thread_root_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditMessageRequest {
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkReadRequest {
    pub last_read_msg_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadStateDto {
    pub channel_id: Uuid,
    pub last_read_msg_id: Option<Uuid>,
    pub unread_count: i64,
    pub mention_count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DmThreadDto {
    pub channel_id: Uuid,
    pub peer_user_id: Uuid,
    pub peer_username: String,
    #[serde(default)]
    pub peer_tag: String,
    pub peer_display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_avatar_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_banner_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_bio: Option<String>,
    pub peer_status: String,
    pub last_message_id: Option<Uuid>,
    pub last_message_preview: Option<String>,
    pub last_message_at: Option<String>,
    pub unread_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenDmRequest {
    pub target_user_id: Option<Uuid>,
    pub target_username: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutboxMessageDto {
    pub client_nonce: Uuid,
    pub channel_id: Uuid,
    pub content: String,
    pub reply_to_id: Option<Uuid>,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GatewayClientFrame {
    Heartbeat { d: Option<u64> },
    Resume { d: GatewayResumeData },
    PresenceUpdate { d: PresenceUpdateData },
    CallInvite { d: CallInviteData },
    CallAccept { d: CallIdData },
    CallReject { d: CallIdData },
    CallHangup { d: CallIdData },
    CallOffer { d: CallSdpData },
    CallAnswer { d: CallSdpData },
    CallIceCandidate { d: CallIceCandidateData },
    CallMediaState { d: CallMediaStateData },
    VoiceChannelLeave { d: VoiceChannelActionData },
    VoiceChannelMediaState { d: VoiceChannelMediaStateData },
    SfuSignal { d: SfuSignalMessage },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayResumeData {
    pub last_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayHelloData {
    pub heartbeat_interval_ms: u64,
    pub user_id: Uuid,
    pub server_time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayInvalidSessionData {
    pub resync_required: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "t", content = "d", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GatewayServerEvent {
    MessageCreate(Box<MessageDto>),
    MessageUpdate(Box<MessageDto>),
    MessageDelete {
        id: Uuid,
        channel_id: Uuid,
        deleted_at: String,
    },
    MessagePinUpdate {
        channel_id: Uuid,
        message_id: Uuid,
        pinned_at: Option<String>,
        pinned_by: Option<Uuid>,
    },
    CommunityEmojisUpdate {
        community_id: Uuid,
    },
    ReactionAdd {
        channel_id: Uuid,
        message_id: Uuid,
        user_id: Uuid,
        emoji: String,
    },
    ReactionRemove {
        channel_id: Uuid,
        message_id: Uuid,
        user_id: Uuid,
        emoji: String,
    },
    TypingStart {
        channel_id: Uuid,
        user_id: Uuid,
        display_name: String,
        expires_in_ms: u64,
    },
    ChannelReadUpdate {
        channel_id: Uuid,
        last_read_msg_id: Uuid,
        unread_count: i64,
        mention_count: i32,
    },
    DmCreate(Box<DmThreadDto>),
    PresenceUpdate {
        user_id: Uuid,
        status: String,
        custom_status: Option<String>,
    },
    FriendRequestCreate(Box<FriendRequestDto>),
    FriendUpdate {
        kind: String,
        user_id: Uuid,
        request_id: Option<Uuid>,
    },
    CallIncoming {
        call: Box<CallSessionDto>,
        from_user_id: Uuid,
        from_display_name: String,
    },
    CallAccepted {
        call: Box<CallSessionDto>,
        user_id: Uuid,
    },
    CallRejected {
        call_id: Uuid,
        user_id: Uuid,
    },
    CallOffer {
        call_id: Uuid,
        from_user_id: Uuid,
        sdp: String,
    },
    CallAnswer {
        call_id: Uuid,
        from_user_id: Uuid,
        sdp: String,
    },
    CallIceCandidate {
        call_id: Uuid,
        from_user_id: Uuid,
        candidate: String,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u16>,
    },
    CallMediaState {
        call_id: Uuid,
        user_id: Uuid,
        muted: bool,
        deafened: bool,
        speaking: bool,
        #[serde(default)]
        camera_on: bool,
        #[serde(default)]
        screen_sharing: bool,
    },
    CallEnded {
        call_id: Uuid,
        reason: String,
    },
    CallUpgradeRequired {
        call_id: Uuid,
        participant_count: usize,
        reason: String,
    },
    CallUpgradeToSfu {
        call: Box<CallSessionDto>,
        livekit_url: String,
        room_name: String,
        token: String,
        #[serde(default)]
        sfu_backend: SfuBackendKind,
    },
    VoiceChannelState(VoiceChannelStateDto),
    SfuSignal(SfuSignalMessage),
    SfuActiveSpeakers(SfuActiveSpeakersData),
    SfuDiagnostics(SfuDiagnosticsData),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GatewayServerFrame {
    Hello {
        d: GatewayHelloData,
    },
    HeartbeatAck,
    Dispatch {
        seq: u64,
        #[serde(flatten)]
        event: GatewayServerEvent,
    },
    InvalidSession {
        d: GatewayInvalidSessionData,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifItemDto {
    pub id: String,
    pub title: String,
    pub preview_url: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifSearchResponse {
    pub provider: String,
    pub configured: bool,
    pub items: Vec<GifItemDto>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::{
        SfuActiveSpeakersData, SfuDiagnosticsData, SfuSignalMessage, SfuTrackHint, SfuTrackKind,
    };

    #[test]
    fn sfu_gateway_frames_round_trip_serde() {
        let uid = Uuid::now_v7();
        let frames = vec![
            GatewayServerFrame::Dispatch {
                seq: 1,
                event: GatewayServerEvent::SfuSignal(SfuSignalMessage::Offer {
                    room_name: String::from("voice_1"),
                    sdp: String::from("v=0\r\n"),
                    track_hints: vec![SfuTrackHint {
                        stream_id: String::from("vox-1"),
                        track_id: String::from("trk-1"),
                        user_id: uid,
                        display_name: String::from("Alice"),
                        kind: SfuTrackKind::Microphone,
                    }],
                }),
            },
            GatewayServerFrame::Dispatch {
                seq: 2,
                event: GatewayServerEvent::SfuSignal(SfuSignalMessage::Answer {
                    room_name: String::from("voice_1"),
                    sdp: String::from("v=0\r\n"),
                }),
            },
            GatewayServerFrame::Dispatch {
                seq: 3,
                event: GatewayServerEvent::SfuActiveSpeakers(SfuActiveSpeakersData {
                    room_name: String::from("voice_1"),
                    speaker_ids: vec![uid],
                }),
            },
            GatewayServerFrame::Dispatch {
                seq: 4,
                event: GatewayServerEvent::SfuDiagnostics(SfuDiagnosticsData {
                    room_name: String::from("voice_1"),
                    rtt_ms: Some(18),
                    ingress_bitrate_kbps: 64,
                    egress_bitrate_kbps: 128,
                    packet_loss_pct: 0,
                    active_tracks: 2,
                }),
            },
        ];

        for frame in frames {
            let json = serde_json::to_string(&frame).unwrap();
            let decoded: GatewayServerFrame = serde_json::from_str(&json).unwrap();
            assert_eq!(frame, decoded);
        }

        let client_frame = GatewayClientFrame::SfuSignal {
            d: SfuSignalMessage::Offer {
                room_name: String::from("voice_1"),
                sdp: String::from("v=0\r\n"),
                track_hints: Vec::new(),
            },
        };
        let c_json = serde_json::to_string(&client_frame).unwrap();
        let c_decoded: GatewayClientFrame = serde_json::from_str(&c_json).unwrap();
        assert_eq!(client_frame, c_decoded);
    }
}
