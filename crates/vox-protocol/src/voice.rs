use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IceServerDto {
    pub urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IceServersResponse {
    pub ice_servers: Vec<IceServerDto>,
    pub ttl_seconds: u64,
    pub turn_configured: bool,
    pub p2p_allowed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallParticipantDto {
    pub user_id: Uuid,
    pub username: String,
    pub display_name: String,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
    #[serde(default)]
    pub camera_on: bool,
    #[serde(default)]
    pub screen_sharing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallSessionDto {
    pub call_id: Uuid,
    pub channel_id: Uuid,
    pub initiator_id: Uuid,
    pub topology: String,
    pub participants: Vec<CallParticipantDto>,
    pub max_p2p_participants: usize,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallInviteData {
    pub channel_id: Uuid,
    pub target_user_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_preference: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallIdData {
    pub call_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallSdpData {
    pub call_id: Uuid,
    pub target_user_id: Uuid,
    pub sdp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallIceCandidateData {
    pub call_id: Uuid,
    pub target_user_id: Uuid,
    pub candidate: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdp_mid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdp_mline_index: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallMediaStateData {
    pub call_id: Uuid,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
    #[serde(default)]
    pub camera_on: bool,
    #[serde(default)]
    pub screen_sharing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioDeviceDto {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioDeviceListDto {
    pub inputs: Vec<AudioDeviceDto>,
    pub outputs: Vec<AudioDeviceDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceSettingsDto {
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub input_gain: f32,
    pub output_gain: f32,
    pub input_mode: String,
    pub vad_threshold_db: f32,
    pub ptt_shortcut: Option<String>,
    pub ptt_release_delay_ms: u32,
    pub hide_ip_relay_only: bool,
    pub noise_gate_enabled: bool,
    pub agc_enabled: bool,
    #[serde(default = "default_routing_preference")]
    pub routing_preference: String,
    #[serde(default)]
    pub camera_device: Option<String>,
    #[serde(default = "default_camera_resolution")]
    pub camera_resolution: String,
    #[serde(default = "default_screen_resolution")]
    pub screen_resolution: String,
    #[serde(default = "default_true")]
    pub screen_share_audio: bool,
    #[serde(default = "default_true")]
    pub simulcast_enabled: bool,
    #[serde(default = "default_true")]
    pub rnnoise_enabled: bool,
}

fn default_routing_preference() -> String {
    String::from("automatic")
}

fn default_camera_resolution() -> String {
    String::from("720p30")
}

fn default_screen_resolution() -> String {
    String::from("1080p30")
}

const fn default_true() -> bool {
    true
}

impl Default for VoiceSettingsDto {
    fn default() -> Self {
        Self {
            input_device: None,
            output_device: None,
            input_gain: 1.0,
            output_gain: 1.0,
            input_mode: String::from("vad"),
            vad_threshold_db: -45.0,
            ptt_shortcut: Some(String::from("CommandOrControl+Shift+M")),
            ptt_release_delay_ms: 180,
            hide_ip_relay_only: false,
            noise_gate_enabled: true,
            agc_enabled: true,
            routing_preference: default_routing_preference(),
            camera_device: None,
            camera_resolution: default_camera_resolution(),
            screen_resolution: default_screen_resolution(),
            screen_share_audio: true,
            simulcast_enabled: true,
            rnnoise_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioLevelEvent {
    pub level_db: f32,
    pub speaking: bool,
    pub loopback_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceDiagnosticsDto {
    pub call_id: Option<Uuid>,
    pub peer_user_id: Option<Uuid>,
    pub connection_state: String,
    pub ice_connection_state: String,
    pub candidate_type: String,
    pub rtt_ms: Option<f64>,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub packets_lost: i64,
    pub codec: String,
    pub relay_only: bool,
}

impl Default for VoiceDiagnosticsDto {
    fn default() -> Self {
        Self {
            call_id: None,
            peer_user_id: None,
            connection_state: String::from("disconnected"),
            ice_connection_state: String::from("new"),
            candidate_type: String::from("none"),
            rtt_ms: None,
            packets_sent: 0,
            packets_received: 0,
            packets_lost: 0,
            codec: String::from("PCMU/8000"),
            relay_only: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SfuBackendKind {
    #[default]
    Livekit,
    VoxStr0m,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SfuTrackKind {
    Microphone,
    Camera,
    ScreenVideo,
    ScreenAudio,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SfuTrackHint {
    pub stream_id: String,
    pub track_id: String,
    pub user_id: Uuid,
    pub display_name: String,
    pub kind: SfuTrackKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SfuActiveSpeakersData {
    pub room_name: String,
    pub speaker_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SfuDiagnosticsData {
    pub room_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<u32>,
    pub ingress_bitrate_kbps: u32,
    pub egress_bitrate_kbps: u32,
    pub packet_loss_pct: u32,
    pub active_tracks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SfuSignalMessage {
    Join {
        room_name: String,
    },
    Offer {
        room_name: String,
        sdp: String,
        #[serde(default)]
        track_hints: Vec<SfuTrackHint>,
    },
    Answer {
        room_name: String,
        sdp: String,
    },
    IceCandidate {
        room_name: String,
        candidate: String,
    },
    Leave {
        room_name: String,
    },
    SetMuted {
        room_name: String,
        muted: bool,
    },
    RequestKeyframe {
        room_name: String,
        source_user_id: Uuid,
        kind: SfuTrackKind,
    },
    TrackPublished {
        room_name: String,
        user_id: Uuid,
        track_kind: SfuTrackKind,
    },
    TrackUnpublished {
        room_name: String,
        user_id: Uuid,
        track_kind: SfuTrackKind,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SfuTokenResponse {
    pub livekit_url: String,
    pub room_name: String,
    pub token: String,
    pub ttl_seconds: u64,
    pub can_publish: bool,
    pub can_subscribe: bool,
    #[serde(default)]
    pub can_publish_video: bool,
    #[serde(default)]
    pub can_share_screen: bool,
    #[serde(default)]
    pub sfu_backend: SfuBackendKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceChannelParticipantDto {
    pub user_id: Uuid,
    pub username: String,
    pub display_name: String,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
    #[serde(default)]
    pub camera_on: bool,
    #[serde(default)]
    pub screen_sharing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceChannelStateDto {
    pub channel_id: Uuid,
    pub community_id: Uuid,
    pub participants: Vec<VoiceChannelParticipantDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceChannelActionData {
    pub channel_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceChannelMediaStateData {
    pub channel_id: Uuid,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
    #[serde(default)]
    pub camera_on: bool,
    #[serde(default)]
    pub screen_sharing: bool,
}
