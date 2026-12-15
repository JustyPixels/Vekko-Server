use std::{collections::HashMap, net::SocketAddr, time::Instant};

use str0m::{
    Candidate, Event, Input, Output, Rtc,
    change::SdpOffer,
    net::{Protocol, Receive},
};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::{VoxSfuConfig, error::SfuError};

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

#[derive(Debug)]
pub struct SfuPeerSession {
    pub user_id: Uuid,
    pub display_name: String,
    pub capabilities: PeerCapabilities,
    pub connected: bool,
    rtc: Rtc,
}

impl SfuPeerSession {
    pub fn new(
        user_id: Uuid,
        display_name: impl Into<String>,
        capabilities: PeerCapabilities,
        local_candidate_addr: Option<SocketAddr>,
    ) -> Result<Self, SfuError> {
        let mut rtc = Rtc::new(Instant::now());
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
        Ok(answer.to_sdp_string())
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
        self.rtc
            .handle_input(Input::Receive(now, receive))
            .map_err(|e| SfuError::Rtc(e.to_string()))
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
}

#[derive(Debug)]
pub struct SfuRoom {
    pub room_name: String,
    pub peers: HashMap<Uuid, SfuPeerSession>,
}

impl SfuRoom {
    #[must_use]
    pub fn new(room_name: impl Into<String>) -> Self {
        Self {
            room_name: room_name.into(),
            peers: HashMap::new(),
        }
    }
}

#[derive(Debug)]
pub struct SfuRoomManager {
    config: VoxSfuConfig,
    rooms: RwLock<HashMap<String, SfuRoom>>,
}

impl SfuRoomManager {
    #[must_use]
    pub fn new(config: VoxSfuConfig) -> Self {
        Self {
            config,
            rooms: RwLock::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn config(&self) -> &VoxSfuConfig {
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
        if !room.peers.contains_key(&user_id) && room.peers.len() >= self.config.max_peers_per_room
        {
            return Err(SfuError::RoomFull(
                room_name.to_string(),
                self.config.max_peers_per_room,
            ));
        }

        let session =
            SfuPeerSession::new(user_id, display_name, capabilities, local_candidate_addr)?;
        room.peers.insert(user_id, session);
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
        let remaining = room.peers.len();
        if remaining == 0 {
            rooms.remove(room_name);
        }
        Ok(remaining)
    }

    pub async fn accept_peer_offer(
        &self,
        room_name: &str,
        user_id: Uuid,
        offer_sdp: &str,
    ) -> Result<String, SfuError> {
        let mut rooms = self.rooms.write().await;
        let room = rooms
            .get_mut(room_name)
            .ok_or_else(|| SfuError::RoomNotFound(room_name.to_string()))?;
        let peer = room
            .peers
            .get_mut(&user_id)
            .ok_or_else(|| SfuError::PeerNotFound(user_id, room_name.to_string()))?;
        peer.accept_offer(offer_sdp)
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
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    use str0m::{
        Candidate, Event, Input, Output, Rtc,
        media::{Direction, MediaKind},
        net::{Protocol, Receive},
    };
    use uuid::Uuid;

    use super::{PeerCapabilities, SfuPeerSession, SfuRoomManager};
    use crate::{VoxSfuConfig, error::SfuError};

    #[tokio::test]
    async fn room_manager_enforces_capacity_and_cleans_up_empty_rooms() {
        let mgr = SfuRoomManager::new(VoxSfuConfig {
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
        let answer = str0m::change::SdpAnswer::from_sdp_string(&answer_sdp).unwrap();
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
                    Ok(Output::Event(Event::Connected)) => {}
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

        assert!(client.is_connected(), "client Rtc did not connect");
        assert!(
            sfu_peer.is_connected(),
            "sfu_peer SfuPeerSession did not connect"
        );
    }
}
