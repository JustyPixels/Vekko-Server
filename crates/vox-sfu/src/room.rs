use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

use str0m::{
    Candidate, Event, Input, Output, Rtc,
    bwe::{Bitrate, BweKind},
    change::{SdpAnswer, SdpOffer, SdpPendingOffer},
    media::{Direction, KeyframeRequestKind, MediaData, MediaKind, Mid},
    net::{Protocol, Receive},
};
use tokio::sync::RwLock;
use uuid::Uuid;
use vox_protocol::{SfuDiagnosticsData, SfuSignalMessage, SfuTrackHint, SfuTrackKind};

use crate::{VekkoSfuConfig, error::SfuError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCapabilities {
    pub can_publish_audio: bool,
    pub can_publish_video: bool,
    pub can_share_screen: bool,
    pub can_subscribe: bool,
}

impl Default for PeerCapabilities {
    fn default() -> Self {
        Self {
            can_publish_audio: true,
            can_publish_video: true,
            can_share_screen: true,
            can_subscribe: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub room_name: String,
    pub peer_count: usize,
}

#[derive(Debug, Clone)]
pub struct PublishedTrack {
    pub owner_id: Uuid,
    pub display_name: String,
    pub mid: Mid,
    pub media_kind: MediaKind,
    pub track_kind: SfuTrackKind,
    pub stream_id: String,
    pub track_id: String,
}

#[derive(Debug, Clone)]
pub enum SfuEngineAction {
    Transmit {
        source: SocketAddr,
        destination: SocketAddr,
        contents: Vec<u8>,
    },
    SendSignal {
        to_user: Uuid,
        signal: SfuSignalMessage,
    },
    ActiveSpeakers {
        room_name: String,
        recipients: Vec<Uuid>,
        speaker_ids: Vec<Uuid>,
    },
    Diagnostics {
        to_user: Uuid,
        data: SfuDiagnosticsData,
    },
}

#[derive(Debug)]
struct DrainedPeer {
    transmits: Vec<(SocketAddr, SocketAddr, Vec<u8>)>,
    media: Vec<MediaData>,
    keyframes: Vec<(Mid, KeyframeRequestKind)>,
    added_media: Vec<(Mid, MediaKind, Direction)>,
    changed_media: Vec<(Mid, Direction)>,
    closed: bool,
    next_timeout: Instant,
}

fn immediate_deadline(cursor: Instant, deadline: Instant) -> bool {
    deadline.saturating_duration_since(cursor) <= Duration::from_micros(1)
}

fn microphone_active(level: Option<i8>, voice: Option<bool>) -> bool {
    // Chromium can keep the activity bit set on silent Opus packets.
    level.map_or(voice == Some(true), |db| {
        db > -48 && db <= 0 && voice != Some(false)
    })
}

#[derive(Default)]
struct VideoGate {
    requested: Option<Instant>,
}

impl VideoGate {
    // Drop complete frames before packetization. After a gap no delta is safe
    // until the publisher supplies a new independent frame.
    fn admit(&mut self, now: Instant, oldest: Option<Instant>, key: bool) -> (bool, bool) {
        let stale =
            oldest.is_some_and(|t| now.saturating_duration_since(t) > Duration::from_millis(120));
        if !stale && (self.requested.is_none() || key) {
            self.requested = None;
            return (true, false);
        }
        let request = self
            .requested
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(500));
        if request {
            self.requested = Some(now);
        }
        (false, request)
    }
}

pub struct SfuPeerSession {
    video_gates: HashMap<Mid, VideoGate>,
    pub user_id: Uuid,
    pub display_name: String,
    pub capabilities: PeerCapabilities,
    pub connected: bool,
    pub server_muted: bool,
    pub remote_addr: Option<SocketAddr>,
    pub published_tracks: HashMap<Mid, PublishedTrack>,
    pub subscriptions: HashMap<(Uuid, Mid), Mid>,
    retired_mids: Vec<Mid>,
    pub egress_sources: HashMap<Mid, (Uuid, Mid)>,
    initial_offer_received: bool,
    pub pending_offer: Option<SdpPendingOffer>,
    pub needs_renegotiate: bool,
    pub track_hints: Vec<SfuTrackHint>,
    pub speaking_until: Option<Instant>,
    pub rtt_ms: Option<u32>,
    pub egress_bitrate_kbps: u32,
    pub ingress_bitrate_kbps: u32,
    pub packet_loss_pct: u32,
    pub last_stats_emit: Instant,
    next_timeout: Instant,
    rtc: Rtc,
}

impl std::fmt::Debug for SfuPeerSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SfuPeerSession")
            .field("user_id", &self.user_id)
            .field("display_name", &self.display_name)
            .field("connected", &self.connected)
            .field("server_muted", &self.server_muted)
            .field("published_tracks", &self.published_tracks.len())
            .field("subscriptions", &self.subscriptions.len())
            .finish()
    }
}

impl SfuPeerSession {
    pub fn new(
        user_id: Uuid,
        display_name: impl Into<String>,
        capabilities: PeerCapabilities,
        local_candidate_addr: Option<SocketAddr>,
    ) -> Result<Self, SfuError> {
        let now = Instant::now();
        let mut rtc = Rtc::builder()
            .set_ice_lite(true)
            .set_stats_interval(Some(Duration::from_secs(2)))
            .set_send_buffer_video(2048)
            .enable_bwe(Some(Bitrate::kbps(5000)))
            .build(now);
        if let Some(addr) = local_candidate_addr {
            let candidate =
                Candidate::host(addr, Protocol::Udp).map_err(|e| SfuError::Rtc(e.to_string()))?;
            rtc.add_local_candidate(candidate);
        }
        Ok(Self {
            user_id,
            display_name: display_name.into(),
            capabilities,
            connected: false,
            server_muted: false,
            remote_addr: None,
            published_tracks: HashMap::new(),
            subscriptions: HashMap::new(),
            retired_mids: Vec::new(),
            egress_sources: HashMap::new(),
            video_gates: HashMap::new(),
            initial_offer_received: false,
            pending_offer: None,
            needs_renegotiate: false,
            track_hints: Vec::new(),
            speaking_until: None,
            rtt_ms: None,
            egress_bitrate_kbps: 0,
            ingress_bitrate_kbps: 0,
            packet_loss_pct: 0,
            last_stats_emit: now,
            next_timeout: now + Duration::from_millis(50),
            rtc,
        })
    }

    pub fn accept_offer(&mut self, offer_sdp: &str) -> Result<String, SfuError> {
        let offer = SdpOffer::from_sdp_string(offer_sdp)
            .map_err(|e| SfuError::InvalidSdpOffer(e.to_string()))?;
        let answer = self
            .rtc
            .sdp_api()
            .accept_offer(offer)
            .map_err(|e| SfuError::Rtc(e.to_string()))?;
        self.initial_offer_received = true;
        Ok(answer.to_sdp_string())
    }

    pub fn accept_answer(&mut self, answer_sdp: &str) -> Result<(), SfuError> {
        let Some(pending) = self.pending_offer.take() else {
            return Ok(());
        };
        let answer = SdpAnswer::from_sdp_string(answer_sdp)
            .map_err(|e| SfuError::InvalidSdpOffer(format!("Invalid SDP answer: {e}")))?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| SfuError::Rtc(e.to_string()))
    }

    pub fn add_remote_ice_candidate(&mut self, candidate_str: &str) -> Result<(), SfuError> {
        let candidate = Candidate::from_sdp_string(candidate_str)
            .map_err(|e| SfuError::Rtc(format!("Invalid ICE candidate: {e}")))?;
        self.rtc.add_remote_candidate(candidate);
        Ok(())
    }

    pub fn handle_datagram(
        &mut self,
        now: Instant,
        source: SocketAddr,
        destination: SocketAddr,
        contents: &[u8],
    ) -> Result<(), SfuError> {
        let receive = Receive::new(Protocol::Udp, source, destination, contents)
            .map_err(|e| SfuError::Rtc(e.to_string()))?;
        self.remote_addr = Some(source);
        self.rtc
            .handle_input(Input::Receive(now, receive))
            .map_err(|e| SfuError::Rtc(e.to_string()))
    }

    pub fn accepts_datagram(
        &self,
        now: Instant,
        source: SocketAddr,
        destination: SocketAddr,
        contents: &[u8],
    ) -> bool {
        let Ok(receive) = Receive::new(Protocol::Udp, source, destination, contents) else {
            return false;
        };
        self.rtc.accepts(&Input::Receive(now, receive))
    }

    pub fn handle_timeout(&mut self, now: Instant) -> Result<(), SfuError> {
        self.rtc
            .handle_input(Input::Timeout(now))
            .map_err(|e| SfuError::Rtc(e.to_string()))
    }

    pub fn poll_output(&mut self) -> Result<Output, SfuError> {
        let out = self
            .rtc
            .poll_output()
            .map_err(|e| SfuError::Rtc(e.to_string()))?;
        if let Output::Event(Event::Connected) = &out {
            self.connected = true;
        }
        Ok(out)
    }

    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connected || self.rtc.is_connected()
    }

    fn drain(&mut self, now: Instant) -> Result<DrainedPeer, SfuError> {
        let mut drained = DrainedPeer {
            transmits: Vec::new(),
            media: Vec::new(),
            keyframes: Vec::new(),
            added_media: Vec::new(),
            changed_media: Vec::new(),
            closed: false,
            next_timeout: now + Duration::from_millis(50),
        };

        // str0m asks for an immediate timeout after each paced RTP packet.
        // Waiting for the next 2 ms tick here limits video to ~500 packets/s.
        // Bound each burst so one peer cannot monopolize the room lock.
        let mut immediate = 0;
        let mut cursor = now;
        loop {
            match self
                .rtc
                .poll_output()
                .map_err(|e| SfuError::Rtc(e.to_string()))?
            {
                Output::Transmit(tx) => {
                    drained
                        .transmits
                        .push((tx.source, tx.destination, tx.contents.to_vec()));
                }
                // str0m 0.24 represents PacerReason::Immediate as last_handle_time + 1 µs.
                Output::Timeout(t) if immediate < 32 && immediate_deadline(cursor, t) => {
                    immediate += 1;
                    cursor = cursor.max(t);
                    self.handle_timeout(cursor)?;
                }
                Output::Timeout(t) => {
                    drained.next_timeout = t;
                    self.next_timeout = t;
                    break;
                }
                Output::Event(ev) => match ev {
                    Event::Connected => {
                        self.connected = true;
                        tracing::info!(user_id = %self.user_id, "vox-sfu peer DTLS-SRTP connected");
                    }
                    Event::MediaAdded(ma) => {
                        drained.added_media.push((ma.mid, ma.kind, ma.direction));
                    }
                    Event::MediaChanged(mc) => {
                        drained.changed_media.push((mc.mid, mc.direction));
                    }
                    Event::MediaData(data) => {
                        drained.media.push(data);
                    }
                    Event::KeyframeRequest(kf) => {
                        drained.keyframes.push((kf.mid, kf.kind));
                    }
                    Event::PeerStats(stats) => {
                        if let Some(rtt) = stats.rtt {
                            self.rtt_ms = Some(rtt.as_millis() as u32);
                        }
                        if let Some(loss) = stats.ingress_loss_fraction {
                            self.packet_loss_pct = (loss * 100.0).round().clamp(0.0, 100.0) as u32;
                        }
                    }
                    Event::EgressBitrateEstimate(bwe) => {
                        let est = match bwe {
                            BweKind::Twcc { estimate, .. } => Some(estimate),
                            BweKind::Remb { estimate, .. } => Some(estimate),
                            _ => None,
                        };
                        if let Some(est) = est {
                            self.egress_bitrate_kbps = (est.as_u64() / 1000) as u32;
                        }
                    }
                    Event::Closed => {
                        drained.closed = true;
                    }
                    _ => {}
                },
            }
        }
        Ok(drained)
    }

    fn classify_new_media(&self, mid: Mid, kind: MediaKind) -> SfuTrackKind {
        // Browser track ids and subscriber-facing ids are different namespaces.
        if let Some(media) = self.rtc.media(mid)
            && let Some(hint) = self.track_hints.iter().find(|hint| {
                let audio = matches!(
                    hint.kind,
                    SfuTrackKind::Microphone | SfuTrackKind::ScreenAudio
                );
                hint.track_id == media.track_id() && audio == (kind == MediaKind::Audio)
            })
        {
            return hint.kind;
        }
        match kind {
            MediaKind::Audio => SfuTrackKind::Microphone,
            MediaKind::Video => SfuTrackKind::Camera,
        }
    }

    fn can_publish_track(&self, kind: SfuTrackKind) -> bool {
        match kind {
            SfuTrackKind::Microphone => self.capabilities.can_publish_audio,
            SfuTrackKind::Camera => self.capabilities.can_publish_video,
            SfuTrackKind::ScreenVideo | SfuTrackKind::ScreenAudio => {
                self.capabilities.can_share_screen
            }
        }
    }
}

#[derive(Debug)]
pub struct SfuRoom {
    pub room_name: String,
    pub peers: HashMap<Uuid, SfuPeerSession>,
    pub active_speakers: Vec<Uuid>,
}

impl SfuRoom {
    // Keep outgoing mids until str0m can negotiate their removal, even if a
    // replacement publisher immediately reuses the same source mid.
    fn retire_publisher(&mut self, owner: Uuid) {
        for peer in self.peers.values_mut() {
            peer.subscriptions.retain(|(user, _), mid| {
                if *user != owner {
                    return true;
                }
                peer.retired_mids.push(*mid);
                peer.egress_sources.remove(mid);
                peer.video_gates.remove(mid);
                false
            });
        }
    }

    #[must_use]
    pub fn new(room_name: impl Into<String>) -> Self {
        Self {
            room_name: room_name.into(),
            peers: HashMap::new(),
            active_speakers: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct SfuRoomManager {
    config: VekkoSfuConfig,
    rooms: RwLock<HashMap<String, SfuRoom>>,
}

impl SfuRoomManager {
    #[must_use]
    pub fn new(config: VekkoSfuConfig) -> Self {
        Self {
            config,
            rooms: RwLock::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn config(&self) -> &VekkoSfuConfig {
        &self.config
    }

    pub async fn join_peer(
        &self,
        room_name: &str,
        user_id: Uuid,
        display_name: impl Into<String>,
        capabilities: PeerCapabilities,
        local_candidate_addr: Option<SocketAddr>,
    ) -> Result<usize, SfuError> {
        let mut rooms = self.rooms.write().await;
        if !rooms.contains_key(room_name) && rooms.len() >= self.config.max_rooms {
            return Err(SfuError::MaxRoomsReached(self.config.max_rooms));
        }
        let room = rooms
            .entry(room_name.to_string())
            .or_insert_with(|| SfuRoom::new(room_name));
        if room.peers.contains_key(&user_id) {
            return Ok(room.peers.len());
        }
        if room.peers.len() >= self.config.max_peers_per_room {
            return Err(SfuError::RoomFull(
                room_name.to_string(),
                self.config.max_peers_per_room,
            ));
        }

        let session =
            SfuPeerSession::new(user_id, display_name, capabilities, local_candidate_addr)?;
        if room.peers.insert(user_id, session).is_some() {
            room.retire_publisher(user_id);
        }
        Ok(room.peers.len())
    }

    pub async fn leave_peer(&self, room_name: &str, user_id: Uuid) -> Result<usize, SfuError> {
        let mut rooms = self.rooms.write().await;
        let room = rooms
            .get_mut(room_name)
            .ok_or_else(|| SfuError::RoomNotFound(room_name.to_string()))?;
        if room.peers.remove(&user_id).is_none() {
            return Err(SfuError::PeerNotFound(user_id, room_name.to_string()));
        }
        room.retire_publisher(user_id);
        let remaining = room.peers.len();
        if remaining == 0 {
            rooms.remove(room_name);
        }
        Ok(remaining)
    }

    pub async fn remove_user_from_all_rooms(&self, user_id: Uuid) -> Vec<SfuEngineAction> {
        let mut rooms = self.rooms.write().await;
        let mut actions = Vec::new();
        let mut empty_rooms = Vec::new();

        for (room_name, room) in rooms.iter_mut() {
            if room.peers.remove(&user_id).is_some() {
                room.retire_publisher(user_id);
                if room.peers.is_empty() {
                    empty_rooms.push(room_name.clone());
                } else {
                    let recipients: Vec<Uuid> = room.peers.keys().copied().collect();
                    room.active_speakers.retain(|id| *id != user_id);
                    actions.push(SfuEngineAction::ActiveSpeakers {
                        room_name: room_name.clone(),
                        recipients,
                        speaker_ids: room.active_speakers.clone(),
                    });
                }
            }
        }
        for name in empty_rooms {
            rooms.remove(&name);
        }
        actions
    }

    pub async fn set_peer_muted(&self, user_id: Uuid, muted: bool) {
        let mut rooms = self.rooms.write().await;
        for room in rooms.values_mut() {
            if let Some(peer) = room.peers.get_mut(&user_id) {
                peer.server_muted = muted;
                if muted {
                    peer.speaking_until = None;
                }
            }
        }
    }

    pub async fn accept_peer_offer(
        &self,
        room_name: &str,
        user_id: Uuid,
        offer_sdp: &str,
    ) -> Result<String, SfuError> {
        let (answer_sdp, _) = self
            .handle_offer(room_name, user_id, offer_sdp, Vec::new())
            .await?;
        Ok(answer_sdp)
    }

    pub async fn handle_offer(
        &self,
        room_name: &str,
        user_id: Uuid,
        offer_sdp: &str,
        track_hints: Vec<SfuTrackHint>,
    ) -> Result<(String, Vec<SfuEngineAction>), SfuError> {
        let now = Instant::now();
        let mut rooms = self.rooms.write().await;
        let room = rooms
            .get_mut(room_name)
            .ok_or_else(|| SfuError::RoomNotFound(room_name.to_string()))?;

        let answer_sdp;
        let mut actions = Vec::new();
        {
            let peer = room
                .peers
                .get_mut(&user_id)
                .ok_or_else(|| SfuError::PeerNotFound(user_id, room_name.to_string()))?;
            // On glare the browser rolls back and retries after answering our offer.
            if peer.pending_offer.is_some() {
                return Err(SfuError::Rtc(
                    "client offer crossed pending SFU offer".into(),
                ));
            }
            answer_sdp = peer.accept_offer(offer_sdp)?;
            peer.track_hints = track_hints;
            tracing::info!(%room_name, %user_id, "vox-sfu accepted peer SDP offer");
            let mut drained = peer.drain(now)?;
            let transmits = std::mem::take(&mut drained.transmits);
            Self::push_transmits(&mut actions, transmits);
            Self::apply_media_changes(peer, user_id, &drained.added_media, &drained.changed_media);
        }

        actions.push(SfuEngineAction::SendSignal {
            to_user: user_id,
            signal: SfuSignalMessage::Answer {
                room_name: room_name.to_string(),
                sdp: answer_sdp.clone(),
            },
        });

        Self::reconcile_room_subscriptions(room_name, room, now, &mut actions)?;
        Ok((answer_sdp, actions))
    }

    pub async fn handle_answer(
        &self,
        room_name: &str,
        user_id: Uuid,
        answer_sdp: &str,
    ) -> Result<Vec<SfuEngineAction>, SfuError> {
        let now = Instant::now();
        let mut rooms = self.rooms.write().await;
        let room = rooms
            .get_mut(room_name)
            .ok_or_else(|| SfuError::RoomNotFound(room_name.to_string()))?;
        let mut actions = Vec::new();
        let mut keyframe_targets = Vec::new();

        {
            let peer = room
                .peers
                .get_mut(&user_id)
                .ok_or_else(|| SfuError::PeerNotFound(user_id, room_name.to_string()))?;
            peer.accept_answer(answer_sdp)?;
            let mut drained = peer.drain(now)?;
            let transmits = std::mem::take(&mut drained.transmits);
            Self::push_transmits(&mut actions, transmits);
            for (owner_id, source_mid) in peer.egress_sources.values() {
                keyframe_targets.push((*owner_id, *source_mid));
            }
        }

        for (owner_id, source_mid) in keyframe_targets {
            if let Some(pub_peer) = room.peers.get_mut(&owner_id)
                && let Some(track) = pub_peer.published_tracks.get(&source_mid)
                && track.media_kind == MediaKind::Video
                && let Some(mut writer) = pub_peer.rtc.writer(source_mid)
            {
                let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
                let mut drained = pub_peer.drain(now)?;
                let transmits = std::mem::take(&mut drained.transmits);
                Self::push_transmits(&mut actions, transmits);
            }
        }

        Self::reconcile_room_subscriptions(room_name, room, now, &mut actions)?;
        Ok(actions)
    }

    pub async fn handle_ice_candidate(
        &self,
        room_name: &str,
        user_id: Uuid,
        candidate_str: &str,
    ) -> Result<Vec<SfuEngineAction>, SfuError> {
        let now = Instant::now();
        let mut rooms = self.rooms.write().await;
        let room = rooms
            .get_mut(room_name)
            .ok_or_else(|| SfuError::RoomNotFound(room_name.to_string()))?;
        let peer = room
            .peers
            .get_mut(&user_id)
            .ok_or_else(|| SfuError::PeerNotFound(user_id, room_name.to_string()))?;
        peer.add_remote_ice_candidate(candidate_str)?;
        let drained = peer.drain(now)?;
        let mut actions = Vec::new();
        Self::push_transmits(&mut actions, drained.transmits);
        Ok(actions)
    }

    pub async fn request_keyframe(
        &self,
        room_name: &str,
        source_user_id: Uuid,
        kind: SfuTrackKind,
    ) -> Result<Vec<SfuEngineAction>, SfuError> {
        let now = Instant::now();
        let mut rooms = self.rooms.write().await;
        let room = rooms
            .get_mut(room_name)
            .ok_or_else(|| SfuError::RoomNotFound(room_name.to_string()))?;
        let mut actions = Vec::new();
        if let Some(pub_peer) = room.peers.get_mut(&source_user_id) {
            let mids: Vec<Mid> = pub_peer
                .published_tracks
                .values()
                .filter(|t| t.track_kind == kind && t.media_kind == MediaKind::Video)
                .map(|t| t.mid)
                .collect();
            for mid in mids {
                if let Some(mut writer) = pub_peer.rtc.writer(mid) {
                    let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
                }
            }
            let mut drained = pub_peer.drain(now)?;
            let transmits = std::mem::take(&mut drained.transmits);
            Self::push_transmits(&mut actions, transmits);
        }
        Ok(actions)
    }

    pub async fn process_datagram(
        &self,
        now: Instant,
        source: SocketAddr,
        destination: SocketAddr,
        contents: &[u8],
    ) -> Vec<SfuEngineAction> {
        let mut rooms = self.rooms.write().await;
        let mut actions = Vec::new();

        for (room_name, room) in rooms.iter_mut() {
            let target_uid = room
                .peers
                .iter()
                .find(|(_, p)| p.remote_addr == Some(source))
                .map(|(id, _)| *id)
                .or_else(|| {
                    room.peers
                        .iter()
                        .find(|(_, p)| p.accepts_datagram(now, source, destination, contents))
                        .map(|(id, _)| *id)
                });

            let Some(uid) = target_uid else {
                continue;
            };

            let mut drained = {
                let Some(peer) = room.peers.get_mut(&uid) else {
                    continue;
                };
                if peer
                    .handle_datagram(now, source, destination, contents)
                    .is_err()
                {
                    return actions;
                }
                match peer.drain(now) {
                    Ok(d) => d,
                    Err(_) => return actions,
                }
            };

            let transmits = std::mem::take(&mut drained.transmits);
            Self::push_transmits(&mut actions, transmits);
            if let Some(peer) = room.peers.get_mut(&uid) {
                Self::apply_media_changes(peer, uid, &drained.added_media, &drained.changed_media);
            }
            if !drained.added_media.is_empty() || !drained.changed_media.is_empty() {
                let _ = Self::reconcile_room_subscriptions(room_name, room, now, &mut actions);
            }
            Self::route_media_and_keyframes(room_name, room, uid, drained, now, &mut actions);
            break;
        }

        actions
    }

    pub async fn poll_timeouts(&self, now: Instant) -> Vec<SfuEngineAction> {
        let mut rooms = self.rooms.write().await;
        let mut actions = Vec::new();
        let mut empty_rooms = Vec::new();

        for (room_name, room) in rooms.iter_mut() {
            let peer_ids: Vec<Uuid> = room.peers.keys().copied().collect();
            let mut media_changed = false;
            let mut closed_peers = Vec::new();
            let mut media_batches = Vec::new();

            for uid in peer_ids {
                let Some(peer) = room.peers.get_mut(&uid) else {
                    continue;
                };
                if now < peer.next_timeout {
                    continue;
                }
                if peer.handle_timeout(now).is_err() {
                    continue;
                }
                if let Ok(drained) = peer.drain(now) {
                    Self::push_transmits(&mut actions, drained.transmits.clone());
                    if !drained.added_media.is_empty() || !drained.changed_media.is_empty() {
                        Self::apply_media_changes(
                            peer,
                            uid,
                            &drained.added_media,
                            &drained.changed_media,
                        );
                        media_changed = true;
                    }
                    if drained.closed {
                        closed_peers.push(uid);
                    }
                    if !drained.media.is_empty() || !drained.keyframes.is_empty() {
                        media_batches.push((uid, drained));
                    }
                }
                if let Some(p) = room.peers.get_mut(&uid)
                    && p.is_connected()
                    && p.last_stats_emit.elapsed() >= Duration::from_secs(2)
                {
                    p.last_stats_emit = now;
                    actions.push(SfuEngineAction::Diagnostics {
                        to_user: uid,
                        data: SfuDiagnosticsData {
                            room_name: room_name.clone(),
                            rtt_ms: p.rtt_ms,
                            ingress_bitrate_kbps: p.ingress_bitrate_kbps,
                            egress_bitrate_kbps: p.egress_bitrate_kbps,
                            packet_loss_pct: p.packet_loss_pct,
                            active_tracks: p.published_tracks.len() + p.subscriptions.len(),
                        },
                    });
                }
            }

            for (uid, drained) in media_batches {
                Self::route_media_and_keyframes(room_name, room, uid, drained, now, &mut actions);
            }

            for closed_uid in closed_peers {
                room.peers.remove(&closed_uid);
                room.retire_publisher(closed_uid);
            }
            if (media_changed
                || room
                    .peers
                    .values()
                    .any(|peer| !peer.retired_mids.is_empty() && peer.pending_offer.is_none()))
                && let Err(err) =
                    Self::reconcile_room_subscriptions(room_name, room, now, &mut actions)
            {
                tracing::warn!(%err,"could not update SFU tracks");
            }

            let mut next_speakers: Vec<Uuid> = room
                .peers
                .iter()
                .filter(|(_, p)| !p.server_muted && p.speaking_until.is_some_and(|t| t > now))
                .map(|(id, _)| *id)
                .collect();
            next_speakers.sort();
            if next_speakers != room.active_speakers {
                room.active_speakers = next_speakers.clone();
                if !room.peers.is_empty() {
                    actions.push(SfuEngineAction::ActiveSpeakers {
                        room_name: room_name.clone(),
                        recipients: room.peers.keys().copied().collect(),
                        speaker_ids: next_speakers,
                    });
                }
            }

            if room.peers.is_empty() {
                empty_rooms.push(room_name.clone());
            }
        }

        for name in empty_rooms {
            rooms.remove(&name);
        }
        actions
    }

    pub async fn list_rooms(&self) -> Vec<RoomSummary> {
        let rooms = self.rooms.read().await;
        rooms
            .values()
            .map(|r| RoomSummary {
                room_name: r.room_name.clone(),
                peer_count: r.peers.len(),
            })
            .collect()
    }

    fn push_transmits(
        actions: &mut Vec<SfuEngineAction>,
        transmits: Vec<(SocketAddr, SocketAddr, Vec<u8>)>,
    ) {
        for (source, destination, contents) in transmits {
            actions.push(SfuEngineAction::Transmit {
                source,
                destination,
                contents,
            });
        }
    }

    fn apply_media_changes(
        peer: &mut SfuPeerSession,
        user_id: Uuid,
        added: &[(Mid, MediaKind, Direction)],
        changed: &[(Mid, Direction)],
    ) {
        for (mid, kind, dir) in added {
            if matches!(dir, Direction::RecvOnly | Direction::SendRecv) {
                let track_kind = peer.classify_new_media(*mid, *kind);
                if peer.can_publish_track(track_kind) {
                    peer.published_tracks.insert(
                        *mid,
                        PublishedTrack {
                            owner_id: user_id,
                            display_name: peer.display_name.clone(),
                            mid: *mid,
                            media_kind: *kind,
                            track_kind,
                            stream_id: format!("vox-{user_id}-{mid}"),
                            track_id: Uuid::now_v7().to_string(),
                        },
                    );
                }
            }
        }
        for (mid, dir) in changed {
            if matches!(dir, Direction::Inactive | Direction::SendOnly) {
                peer.published_tracks.remove(mid);
            }
        }
    }

    fn reconcile_room_subscriptions(
        room_name: &str,
        room: &mut SfuRoom,
        now: Instant,
        actions: &mut Vec<SfuEngineAction>,
    ) -> Result<(), SfuError> {
        let all_published: Vec<PublishedTrack> = room
            .peers
            .values()
            .flat_map(|p| p.published_tracks.values().cloned())
            .collect();

        let sub_ids: Vec<Uuid> = room.peers.keys().copied().collect();
        for sub_id in sub_ids {
            let Some(sub) = room.peers.get_mut(&sub_id) else {
                continue;
            };
            // The HTTP token reserves a seat before the WebView is ready for SDP.
            if !sub.initial_offer_received || !sub.capabilities.can_subscribe {
                continue;
            }
            let missing: Vec<PublishedTrack> = all_published
                .iter()
                .filter(|t| {
                    t.owner_id != sub_id && !sub.subscriptions.contains_key(&(t.owner_id, t.mid))
                })
                .cloned()
                .collect();
            let removed: Vec<_> = sub
                .subscriptions
                .iter()
                .filter(|(key, _)| !all_published.iter().any(|t| (t.owner_id, t.mid) == **key))
                .map(|(key, mid)| (*key, *mid))
                .collect();
            if missing.is_empty() && removed.is_empty() && sub.retired_mids.is_empty() {
                continue;
            }
            if sub.pending_offer.is_some() {
                sub.needs_renegotiate = true;
                continue;
            }

            let mut changes = sub.rtc.sdp_api();
            for mid in &sub.retired_mids {
                changes.stop_media(*mid);
            }
            for (_, mid) in &removed {
                changes.stop_media(*mid);
            }
            let mut added_pairs = Vec::new();
            let mut track_hints = Vec::new();
            for t in missing {
                track_hints.push(SfuTrackHint {
                    stream_id: t.stream_id.clone(),
                    track_id: t.track_id.clone(),
                    user_id: t.owner_id,
                    display_name: t.display_name.clone(),
                    kind: t.track_kind,
                });
                let out_mid = changes.add_media(
                    t.media_kind,
                    Direction::SendOnly,
                    Some(t.stream_id.clone()),
                    Some(t.track_id.clone()),
                    None,
                );
                added_pairs.push(((t.owner_id, t.mid), out_mid));
            }
            if let Some((offer, pending)) = changes.apply() {
                let video = all_published
                    .iter()
                    .filter(|track| {
                        track.owner_id != sub_id && track.media_kind == MediaKind::Video
                    })
                    .count();
                // A long audio-only period can leave the estimate below one video frame
                // per pacing window. Restore the initial estimate on the first screen.
                if video == 1
                    && sub.egress_bitrate_kbps < 5000
                    && track_hints
                        .iter()
                        .any(|h| h.kind == SfuTrackKind::ScreenVideo)
                {
                    sub.rtc.bwe().reset(Bitrate::kbps(5000));
                }
                sub.rtc
                    .bwe()
                    .set_desired_bitrate(Bitrate::kbps(match video {
                        0 => 128,
                        1 => 32000,
                        _ => 40000,
                    }));
                sub.pending_offer = Some(pending);
                sub.needs_renegotiate = false;
                sub.retired_mids.clear();
                for (key, mid) in removed {
                    sub.subscriptions.remove(&key);
                    sub.egress_sources.remove(&mid);
                    sub.video_gates.remove(&mid);
                }
                for (src_key, out_mid) in added_pairs {
                    sub.subscriptions.insert(src_key, out_mid);
                    sub.egress_sources.insert(out_mid, src_key);
                }
                let drained = sub.drain(now)?;
                Self::push_transmits(actions, drained.transmits);
                actions.push(SfuEngineAction::SendSignal {
                    to_user: sub_id,
                    signal: SfuSignalMessage::Offer {
                        room_name: room_name.to_string(),
                        sdp: offer.to_sdp_string(),
                        track_hints,
                    },
                });
            }
        }
        Ok(())
    }

    fn route_media_and_keyframes(
        room_name: &str,
        room: &mut SfuRoom,
        source_uid: Uuid,
        drained: DrainedPeer,
        now: Instant,
        actions: &mut Vec<SfuEngineAction>,
    ) {
        let source_muted = room.peers.get(&source_uid).is_some_and(|p| p.server_muted);

        for data in drained.media {
            let Some(pub_track) = room
                .peers
                .get(&source_uid)
                .and_then(|p| p.published_tracks.get(&data.mid))
                .cloned()
            else {
                continue;
            };

            if pub_track.track_kind == SfuTrackKind::Microphone {
                if source_muted {
                    continue;
                }
                let voice_active =
                    microphone_active(data.ext_vals.audio_level, data.ext_vals.voice_activity);
                if voice_active && let Some(src_peer) = room.peers.get_mut(&source_uid) {
                    let was_speaking = src_peer.speaking_until.is_some_and(|t| t > now);
                    src_peer.speaking_until = Some(now + Duration::from_millis(350));
                    if !was_speaking && !room.active_speakers.contains(&source_uid) {
                        room.active_speakers.push(source_uid);
                        actions.push(SfuEngineAction::ActiveSpeakers {
                            room_name: room_name.to_string(),
                            recipients: room.peers.keys().copied().collect(),
                            speaker_ids: room.active_speakers.clone(),
                        });
                    }
                }
            }

            let sub_ids: Vec<Uuid> = room
                .peers
                .keys()
                .copied()
                .filter(|id| *id != source_uid)
                .collect();

            let mut refresh = false;
            for sub_id in sub_ids {
                let Some(sub) = room.peers.get_mut(&sub_id) else {
                    continue;
                };
                if !sub.is_connected() {
                    continue;
                }
                let Some(&out_mid) = sub.subscriptions.get(&(source_uid, data.mid)) else {
                    continue;
                };
                if pub_track.media_kind == MediaKind::Video {
                    let oldest = sub
                        .rtc
                        .direct_api()
                        .stream_tx_by_mid(out_mid, None)
                        .and_then(|tx| tx.queue_info()?.first_unsent());
                    let (send, request) = sub.video_gates.entry(out_mid).or_default().admit(
                        now,
                        oldest,
                        data.is_keyframe(),
                    );
                    refresh |= request;
                    if !send {
                        continue;
                    }
                }
                let Some(mut writer) = sub.rtc.writer(out_mid) else {
                    continue;
                };
                let Some(pt) = writer.match_params(data.params) else {
                    continue;
                };
                if let Some(level) = data.ext_vals.audio_level {
                    writer =
                        writer.audio_level(level, data.ext_vals.voice_activity.unwrap_or(false));
                }
                if let Some(orient) = data.ext_vals.video_orientation {
                    writer = writer.video_orientation(orient);
                }
                if writer.write(pt, now, data.time, data.data.clone()).is_ok()
                    && let Ok(d) = sub.drain(now)
                {
                    Self::push_transmits(actions, d.transmits);
                }
            }
            if refresh
                && let Some(publisher) = room.peers.get_mut(&source_uid)
                && let Some(mut writer) = publisher.rtc.writer(data.mid)
            {
                if let Err(err) = writer.request_keyframe(None, KeyframeRequestKind::Pli) {
                    tracing::debug!(%err,"keyframe request unavailable");
                }
                if let Ok(d) = publisher.drain(now) {
                    Self::push_transmits(actions, d.transmits);
                }
            }
        }

        // Forward subscriber PLI/FIR keyframe requests back to the original publisher
        for (egress_mid, kf_kind) in drained.keyframes {
            let target = room
                .peers
                .get(&source_uid)
                .and_then(|p| p.egress_sources.get(&egress_mid).copied());
            if let Some((pub_uid, pub_mid)) = target
                && let Some(pub_peer) = room.peers.get_mut(&pub_uid)
                && let Some(mut writer) = pub_peer.rtc.writer(pub_mid)
            {
                let _ = writer.request_keyframe(None, kf_kind);
                if let Ok(d) = pub_peer.drain(now) {
                    Self::push_transmits(actions, d.transmits);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    #[test]
    fn immediate_pacer_deadline_is_one_microsecond_ahead() {
        let now = Instant::now();
        assert!(super::immediate_deadline(
            now,
            now + Duration::from_micros(1)
        ));
        assert!(!super::immediate_deadline(
            now,
            now + Duration::from_micros(200)
        ));
    }
    #[test]
    fn stale_video_waits_for_keyframe_and_limits_pli() {
        let now = Instant::now();
        let mut gate = super::VideoGate::default();
        assert_eq!(gate.admit(now, None, false), (true, false));
        assert_eq!(
            gate.admit(now, Some(now - Duration::from_millis(150)), false),
            (false, true)
        );
        assert_eq!(gate.admit(now, None, false), (false, false));
        assert_eq!(
            gate.admit(now + Duration::from_secs(1), None, false),
            (false, true)
        );
        assert_eq!(
            gate.admit(now + Duration::from_secs(1), None, true),
            (true, false)
        );
    }
    #[test]
    fn silence_overrides_stuck_activity_bit() {
        assert!(!super::microphone_active(Some(-127), Some(true)));
        assert!(!super::microphone_active(Some(-55), Some(true)));
        assert!(super::microphone_active(Some(-23), Some(true)));
        assert!(super::microphone_active(Some(-23), None));
    }

    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    use str0m::{
        Candidate, Event, Input, Output, Rtc,
        change::{SdpAnswer, SdpOffer},
        media::{Direction, KeyframeRequestKind, MediaKind, MediaTime},
        net::{Protocol, Receive},
    };
    use uuid::Uuid;
    use vox_protocol::{SfuSignalMessage, SfuTrackHint, SfuTrackKind};

    use super::{PeerCapabilities, SfuEngineAction, SfuPeerSession, SfuRoomManager};
    use crate::{VekkoSfuConfig, error::SfuError};

    #[allow(clippy::too_many_arguments)]
    async fn pump_clients_and_sfu(
        clients: &mut [(Uuid, SocketAddr, Rtc)],
        sfu: &SfuRoomManager,
        sfu_addr: SocketAddr,
        room_name: &str,
        now: &mut Instant,
        received_media: &mut Vec<(Uuid, Vec<u8>)>,
        received_keyframes: &mut Vec<Uuid>,
        steps: usize,
    ) {
        for _ in 0..steps {
            let mut pending_signals = VecDeque::new();
            for (uid, c_addr, client) in clients.iter_mut() {
                loop {
                    match client.poll_output() {
                        Ok(Output::Transmit(tx)) => {
                            let actions = sfu
                                .process_datagram(*now, *c_addr, sfu_addr, &tx.contents)
                                .await;
                            pending_signals.extend(actions);
                        }
                        Ok(Output::Timeout(_)) => break,
                        Ok(Output::Event(Event::MediaData(data))) => {
                            received_media.push((*uid, data.data.to_vec()));
                        }
                        Ok(Output::Event(Event::KeyframeRequest(_))) => {
                            received_keyframes.push(*uid);
                        }
                        Ok(Output::Event(_)) => {}
                        Err(_) => break,
                    }
                }
            }

            let timeout_actions = sfu.poll_timeouts(*now).await;
            pending_signals.extend(timeout_actions);

            while let Some(action) = pending_signals.pop_front() {
                match action {
                    SfuEngineAction::Transmit {
                        source,
                        destination,
                        contents,
                    } => {
                        if let Some((_, _, client)) =
                            clients.iter_mut().find(|(_, addr, _)| *addr == destination)
                            && let Ok(rx) =
                                Receive::new(Protocol::Udp, source, destination, &contents)
                        {
                            let _ = client.handle_input(Input::Receive(*now, rx));
                        }
                    }
                    SfuEngineAction::SendSignal {
                        to_user,
                        signal: SfuSignalMessage::Offer { sdp, .. },
                    } => {
                        if let Some((_, _, client)) =
                            clients.iter_mut().find(|(id, _, _)| *id == to_user)
                        {
                            let offer = SdpOffer::from_sdp_string(&sdp).unwrap();
                            let answer = client.sdp_api().accept_offer(offer).unwrap();
                            let reply_actions = sfu
                                .handle_answer(room_name, to_user, &answer.to_sdp_string())
                                .await
                                .unwrap();
                            pending_signals.extend(reply_actions);
                        }
                    }
                    _ => {}
                }
            }

            *now += Duration::from_millis(10);
            for (_, _, client) in clients.iter_mut() {
                let _ = client.handle_input(Input::Timeout(*now));
            }
        }
    }

    #[tokio::test]
    async fn room_manager_enforces_capacity_and_cleans_up_empty_rooms() {
        let mgr = SfuRoomManager::new(VekkoSfuConfig {
            max_peers_per_room: 2,
            max_rooms: 1,
            ..Default::default()
        });
        let u1 = Uuid::now_v7();
        let u2 = Uuid::now_v7();
        let u3 = Uuid::now_v7();

        assert_eq!(
            mgr.join_peer("voice_1", u1, "Alice", PeerCapabilities::default(), None)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            mgr.join_peer("voice_1", u2, "Bob", PeerCapabilities::default(), None)
                .await
                .unwrap(),
            2
        );
        let full = mgr
            .join_peer("voice_1", u3, "Carol", PeerCapabilities::default(), None)
            .await
            .unwrap_err();
        assert!(matches!(full, SfuError::RoomFull(_, 2)));

        let max_rooms = mgr
            .join_peer("voice_2", u3, "Carol", PeerCapabilities::default(), None)
            .await
            .unwrap_err();
        assert!(matches!(max_rooms, SfuError::MaxRoomsReached(1)));

        assert_eq!(mgr.leave_peer("voice_1", u1).await.unwrap(), 1);
        assert_eq!(mgr.leave_peer("voice_1", u2).await.unwrap(), 0);
        assert!(mgr.list_rooms().await.is_empty());
    }

    #[test]
    fn str0m_peer_session_completes_ice_dtls_handshake_in_memory() {
        let client_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 40001);
        let sfu_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7884);

        let mut client = Rtc::new(Instant::now());
        client.add_local_candidate(Candidate::host(client_addr, Protocol::Udp).unwrap());

        let mut changes = client.sdp_api();
        changes.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let (offer, pending) = changes.apply().unwrap();

        let mut sfu_peer = SfuPeerSession::new(
            Uuid::now_v7(),
            "Tester",
            PeerCapabilities::default(),
            Some(sfu_addr),
        )
        .unwrap();
        let answer_sdp = sfu_peer.accept_offer(&offer.to_sdp_string()).unwrap();
        let answer = SdpAnswer::from_sdp_string(&answer_sdp).unwrap();
        client.sdp_api().accept_answer(pending, answer).unwrap();

        let mut now = Instant::now();
        for _ in 0..200 {
            if client.is_connected() && sfu_peer.is_connected() {
                break;
            }
            let mut next_client_t = now + Duration::from_millis(20);
            loop {
                match client.poll_output() {
                    Ok(Output::Transmit(tx)) => {
                        let _ =
                            sfu_peer.handle_datagram(now, tx.source, tx.destination, &tx.contents);
                    }
                    Ok(Output::Timeout(t)) => {
                        next_client_t = next_client_t.min(t);
                        break;
                    }
                    Ok(Output::Event(_)) => {}
                    Err(_) => break,
                }
            }
            let mut next_sfu_t = now + Duration::from_millis(20);
            loop {
                match sfu_peer.poll_output() {
                    Ok(Output::Transmit(tx)) => {
                        if let Ok(rx) =
                            Receive::new(Protocol::Udp, tx.source, tx.destination, &tx.contents)
                        {
                            let _ = client.handle_input(Input::Receive(now, rx));
                        }
                    }
                    Ok(Output::Timeout(t)) => {
                        next_sfu_t = next_sfu_t.min(t);
                        break;
                    }
                    Ok(Output::Event(_)) => {}
                    Err(_) => break,
                }
            }
            now = now.max(
                next_client_t
                    .min(next_sfu_t)
                    .max(now + Duration::from_millis(5)),
            );
            let _ = client.handle_input(Input::Timeout(now));
            let _ = sfu_peer.handle_timeout(now);
        }

        assert!(client.is_connected());
        assert!(sfu_peer.is_connected());
    }

    #[tokio::test]
    async fn three_peer_opus_audio_forwarding_and_mute_enforcement() {
        let sfu_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7884);
        let sfu = SfuRoomManager::new(VekkoSfuConfig::default());
        let room = "voice_audio_test";

        let u1 = Uuid::now_v7();
        let u2 = Uuid::now_v7();
        let u3 = Uuid::now_v7();
        let a1 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41001);
        let a2 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41002);
        let a3 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41003);

        sfu.join_peer(
            room,
            u1,
            "Alice",
            PeerCapabilities::default(),
            Some(sfu_addr),
        )
        .await
        .unwrap();
        sfu.join_peer(room, u2, "Bob", PeerCapabilities::default(), Some(sfu_addr))
            .await
            .unwrap();
        sfu.join_peer(
            room,
            u3,
            "Carol",
            PeerCapabilities::default(),
            Some(sfu_addr),
        )
        .await
        .unwrap();

        let mut clients = Vec::new();
        let mut alice_mid = None;
        let mut initial_actions = VecDeque::new();
        for (uid, addr, is_alice) in [(u1, a1, true), (u2, a2, false), (u3, a3, false)] {
            let mut c = Rtc::new(Instant::now());
            c.add_local_candidate(Candidate::host(addr, Protocol::Udp).unwrap());
            let mut ch = c.sdp_api();
            let mid = ch.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
            if is_alice {
                alice_mid = Some(mid);
            }
            let (offer, pending) = ch.apply().unwrap();
            let (ans_sdp, actions) = sfu
                .handle_offer(room, uid, &offer.to_sdp_string(), Vec::new())
                .await
                .unwrap();
            c.sdp_api()
                .accept_answer(pending, SdpAnswer::from_sdp_string(&ans_sdp).unwrap())
                .unwrap();
            clients.push((uid, addr, c));
            initial_actions.extend(actions);
        }

        while let Some(action) = initial_actions.pop_front() {
            if let SfuEngineAction::SendSignal {
                to_user,
                signal: SfuSignalMessage::Offer { sdp, .. },
            } = action
                && let Some((_, _, c)) = clients.iter_mut().find(|(id, _, _)| *id == to_user)
            {
                let offer = SdpOffer::from_sdp_string(&sdp).unwrap();
                let answer = c.sdp_api().accept_offer(offer).unwrap();
                let reply = sfu
                    .handle_answer(room, to_user, &answer.to_sdp_string())
                    .await
                    .unwrap();
                initial_actions.extend(reply);
            }
        }

        let mut now = Instant::now();
        let mut recv_media = Vec::new();
        let mut recv_kf = Vec::new();
        pump_clients_and_sfu(
            &mut clients,
            &sfu,
            sfu_addr,
            room,
            &mut now,
            &mut recv_media,
            &mut recv_kf,
            80,
        )
        .await;

        assert!(clients.iter().all(|(_, _, c)| c.is_connected()));

        // Alice sends an Opus audio payload
        let payload = vec![0xF8u8, 0xFF, 0xFE, 0x11, 0x22, 0x33];
        {
            let mid = alice_mid.unwrap();
            let writer = clients[0].2.writer(mid).unwrap();
            let pt = writer.payload_params().next().unwrap().pt();
            writer
                .audio_level(-20, true)
                .write(pt, now, MediaTime::from_90khz(960), payload.clone())
                .unwrap();
        }
        pump_clients_and_sfu(
            &mut clients,
            &sfu,
            sfu_addr,
            room,
            &mut now,
            &mut recv_media,
            &mut recv_kf,
            30,
        )
        .await;

        assert!(
            recv_media
                .iter()
                .any(|(uid, d)| *uid == u2 && d == &payload)
        );
        assert!(
            recv_media
                .iter()
                .any(|(uid, d)| *uid == u3 && d == &payload)
        );

        // Server mute Alice -> next audio frame MUST NOT be forwarded
        recv_media.clear();
        sfu.set_peer_muted(u1, true).await;
        {
            let mid = alice_mid.unwrap();
            let writer = clients[0].2.writer(mid).unwrap();
            let pt = writer.payload_params().next().unwrap().pt();
            writer
                .write(pt, now, MediaTime::from_90khz(1920), payload)
                .unwrap();
        }
        pump_clients_and_sfu(
            &mut clients,
            &sfu,
            sfu_addr,
            room,
            &mut now,
            &mut recv_media,
            &mut recv_kf,
            20,
        )
        .await;
        assert!(recv_media.is_empty(), "muted peer audio must not forward");
    }

    #[tokio::test]
    async fn subscriber_gets_screen_audio_and_video_with_server_owned_ids() {
        let sfu = SfuRoomManager::new(VekkoSfuConfig::default());
        let room = "voice_share";
        let publisher = Uuid::now_v7();
        let subscriber = Uuid::now_v7();
        for uid in [publisher, subscriber] {
            sfu.join_peer(
                room,
                uid,
                "Verified",
                PeerCapabilities::default(),
                Some("127.0.0.1:7884".parse().unwrap()),
            )
            .await
            .unwrap();
        }
        let mut rtc = Rtc::new(Instant::now());
        rtc.add_local_candidate(
            Candidate::host("127.0.0.1:42100".parse().unwrap(), Protocol::Udp).unwrap(),
        );
        let mut changes = rtc.sdp_api();
        let mut added = Vec::new();
        let mut hints = Vec::new();
        for (id, media, kind) in [
            ("mic", MediaKind::Audio, SfuTrackKind::Microphone),
            ("video", MediaKind::Video, SfuTrackKind::ScreenVideo),
            ("sound", MediaKind::Audio, SfuTrackKind::ScreenAudio),
        ] {
            let mid = changes.add_media(
                media,
                Direction::SendOnly,
                Some("stream".into()),
                Some(id.into()),
                None,
            );
            added.push((mid, media, Direction::RecvOnly));
            hints.push(SfuTrackHint {
                stream_id: "stream".into(),
                track_id: id.into(),
                user_id: subscriber,
                display_name: "ignored".into(),
                kind,
            });
        }
        hints.reverse();
        let (offer, _) = changes.apply().unwrap();
        let mut rooms = sfu.rooms.write().await;
        let state = rooms.get_mut(room).unwrap();
        let peer = state.peers.get_mut(&publisher).unwrap();
        peer.accept_offer(&offer.to_sdp_string()).unwrap();
        peer.track_hints = hints;
        SfuRoomManager::apply_media_changes(peer, publisher, &added, &[]);
        let mut actions = Vec::new();
        SfuRoomManager::reconcile_room_subscriptions(room, state, Instant::now(), &mut actions)
            .unwrap();
        assert!(
            actions.is_empty(),
            "must not signal a token-only participant"
        );
        assert!(state.peers[&subscriber].pending_offer.is_none());
        drop(rooms);
        let mut listener = Rtc::new(Instant::now());
        listener.add_local_candidate(
            Candidate::host("127.0.0.1:42101".parse().unwrap(), Protocol::Udp).unwrap(),
        );
        let mut listener_changes = listener.sdp_api();
        listener_changes.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
        let (initial, _) = listener_changes.apply().unwrap();
        let (_, actions) = sfu
            .handle_offer(room, subscriber, &initial.to_sdp_string(), Vec::new())
            .await
            .unwrap();
        assert!(matches!(
            actions.first(),
            Some(SfuEngineAction::SendSignal {
                signal: SfuSignalMessage::Answer { .. },
                ..
            })
        ));
        let (sdp, hints) = actions
            .iter()
            .find_map(|action| match action {
                SfuEngineAction::SendSignal {
                    to_user,
                    signal:
                        SfuSignalMessage::Offer {
                            sdp, track_hints, ..
                        },
                } if *to_user == subscriber => Some((sdp, track_hints)),
                _ => None,
            })
            .unwrap();
        assert_eq!(hints.len(), 3);
        for kind in [
            SfuTrackKind::Microphone,
            SfuTrackKind::ScreenAudio,
            SfuTrackKind::ScreenVideo,
        ] {
            let hint = hints.iter().find(|h| h.kind == kind).unwrap();
            assert_eq!(hint.user_id, publisher);
            assert_eq!(hint.display_name, "Verified");
            assert!(sdp.contains(&format!("msid:{} {}", hint.stream_id, hint.track_id)));
        }
        sfu.leave_peer(room, publisher).await.unwrap();
        let rooms = sfu.rooms.read().await;
        let peer = &rooms[room].peers[&subscriber];
        assert!(peer.subscriptions.is_empty());
        assert!(peer.egress_sources.is_empty());
        assert_eq!(peer.retired_mids.len(), 3);
    }

    #[tokio::test]
    async fn video_track_forwards_pli_keyframe_request_to_publisher() {
        let sfu_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7884);
        let sfu = SfuRoomManager::new(VekkoSfuConfig::default());
        let room = "voice_video_pli";

        let u1 = Uuid::now_v7();
        let u2 = Uuid::now_v7();
        let a1 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 42001);
        let a2 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 42002);

        sfu.join_peer(
            room,
            u1,
            "Alice",
            PeerCapabilities::default(),
            Some(sfu_addr),
        )
        .await
        .unwrap();
        sfu.join_peer(room, u2, "Bob", PeerCapabilities::default(), Some(sfu_addr))
            .await
            .unwrap();

        let mut c1 = Rtc::new(Instant::now());
        c1.add_local_candidate(Candidate::host(a1, Protocol::Udp).unwrap());
        let mut ch1 = c1.sdp_api();
        let _vid_mid = ch1.add_media(
            MediaKind::Video,
            Direction::SendOnly,
            Some("screen".into()),
            Some("screen-0".into()),
            None,
        );
        let (offer1, p1) = ch1.apply().unwrap();
        let (ans1, _) = sfu
            .handle_offer(
                room,
                u1,
                &offer1.to_sdp_string(),
                vec![SfuTrackHint {
                    stream_id: "screen".into(),
                    track_id: "screen-0".into(),
                    user_id: u1,
                    display_name: "Alice".into(),
                    kind: SfuTrackKind::ScreenVideo,
                }],
            )
            .await
            .unwrap();
        c1.sdp_api()
            .accept_answer(p1, SdpAnswer::from_sdp_string(&ans1).unwrap())
            .unwrap();

        let mut c2 = Rtc::new(Instant::now());
        c2.add_local_candidate(Candidate::host(a2, Protocol::Udp).unwrap());
        let mut ch2 = c2.sdp_api();
        ch2.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let (offer2, p2) = ch2.apply().unwrap();
        let (ans2, _) = sfu
            .handle_offer(room, u2, &offer2.to_sdp_string(), Vec::new())
            .await
            .unwrap();
        c2.sdp_api()
            .accept_answer(p2, SdpAnswer::from_sdp_string(&ans2).unwrap())
            .unwrap();

        let mut now = Instant::now();
        let mut clients = vec![(u1, a1, c1), (u2, a2, c2)];
        let mut recv_media = Vec::new();
        let mut recv_kf = Vec::new();
        pump_clients_and_sfu(
            &mut clients,
            &sfu,
            sfu_addr,
            room,
            &mut now,
            &mut recv_media,
            &mut recv_kf,
            80,
        )
        .await;

        let actions = sfu
            .request_keyframe(room, u1, SfuTrackKind::ScreenVideo)
            .await
            .unwrap();
        assert!(
            actions.is_empty()
                || actions
                    .iter()
                    .all(|a| matches!(a, SfuEngineAction::Transmit { .. }))
        );
        for a in actions {
            if let SfuEngineAction::Transmit {
                source,
                destination,
                contents,
            } = a
                && let Some((_, _, c)) =
                    clients.iter_mut().find(|(_, addr, _)| *addr == destination)
                && let Ok(rx) = Receive::new(Protocol::Udp, source, destination, &contents)
            {
                let _ = c.handle_input(Input::Receive(now, rx));
            }
        }
        pump_clients_and_sfu(
            &mut clients,
            &sfu,
            sfu_addr,
            room,
            &mut now,
            &mut recv_media,
            &mut recv_kf,
            20,
        )
        .await;

        assert!(
            recv_kf.contains(&u1),
            "publisher Alice should receive PLI keyframe request"
        );
        let _ = KeyframeRequestKind::Pli;
    }
}
