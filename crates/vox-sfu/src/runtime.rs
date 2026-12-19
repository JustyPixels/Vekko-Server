use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::{net::UdpSocket, sync::mpsc};
use uuid::Uuid;
use vox_protocol::{SfuSignalMessage, SfuTrackHint, SfuTrackKind};

use crate::{
    error::SfuError,
    room::{PeerCapabilities, SfuEngineAction, SfuRoomManager},
};

#[derive(Debug)]
pub enum SfuRuntimeCommand {
    JoinPeer {
        room_name: String,
        user_id: Uuid,
        display_name: String,
        capabilities: PeerCapabilities,
    },
    LeavePeer {
        room_name: String,
        user_id: Uuid,
    },
    RemoveUserEverywhere {
        user_id: Uuid,
    },
    SetMuted {
        user_id: Uuid,
        muted: bool,
    },
    Offer {
        room_name: String,
        user_id: Uuid,
        sdp: String,
        track_hints: Vec<SfuTrackHint>,
    },
    Answer {
        room_name: String,
        user_id: Uuid,
        sdp: String,
    },
    IceCandidate {
        room_name: String,
        user_id: Uuid,
        candidate: String,
    },
    RequestKeyframe {
        room_name: String,
        source_user_id: Uuid,
        kind: SfuTrackKind,
    },
}

#[derive(Debug, Clone)]
pub struct SfuRuntimeHandle {
    tx: mpsc::UnboundedSender<SfuRuntimeCommand>,
    pub local_candidate_addr: SocketAddr,
}

impl SfuRuntimeHandle {
    pub fn send(&self, cmd: SfuRuntimeCommand) -> Result<(), SfuError> {
        self.tx
            .send(cmd)
            .map_err(|_| SfuError::Rtc(String::from("Vekko SFU runtime channel closed")))
    }

    pub fn send_signal(
        &self,
        user_id: Uuid,
        display_name: String,
        capabilities: PeerCapabilities,
        signal: SfuSignalMessage,
    ) -> Result<(), SfuError> {
        match signal {
            SfuSignalMessage::Join { room_name } => self.send(SfuRuntimeCommand::JoinPeer {
                room_name,
                user_id,
                display_name,
                capabilities,
            }),
            SfuSignalMessage::Offer {
                room_name,
                sdp,
                track_hints,
            } => self.send(SfuRuntimeCommand::Offer {
                room_name,
                user_id,
                sdp,
                track_hints,
            }),
            SfuSignalMessage::Answer { room_name, sdp } => self.send(SfuRuntimeCommand::Answer {
                room_name,
                user_id,
                sdp,
            }),
            SfuSignalMessage::IceCandidate {
                room_name,
                candidate,
            } => self.send(SfuRuntimeCommand::IceCandidate {
                room_name,
                user_id,
                candidate,
            }),
            SfuSignalMessage::Leave { room_name } => {
                self.send(SfuRuntimeCommand::LeavePeer { room_name, user_id })
            }
            SfuSignalMessage::SetMuted { muted, .. } => {
                self.send(SfuRuntimeCommand::SetMuted { user_id, muted })
            }
            SfuSignalMessage::RequestKeyframe {
                room_name,
                source_user_id,
                kind,
            } => self.send(SfuRuntimeCommand::RequestKeyframe {
                room_name,
                source_user_id,
                kind,
            }),
            SfuSignalMessage::TrackPublished { .. } | SfuSignalMessage::TrackUnpublished { .. } => {
                Ok(())
            }
        }
    }
}

pub struct SfuRuntime;

impl SfuRuntime {
    pub async fn spawn(
        manager: Arc<SfuRoomManager>,
        action_tx: mpsc::UnboundedSender<SfuEngineAction>,
    ) -> Result<SfuRuntimeHandle, SfuError> {
        let bind_addr = manager.config().udp_bind_addr;
        let socket = UdpSocket::bind(bind_addr).await.map_err(|e| {
            SfuError::Rtc(format!("Failed to bind SFU UDP socket {bind_addr}: {e}"))
        })?;
        let actual_addr = socket
            .local_addr()
            .map_err(|e| SfuError::Rtc(format!("Failed reading SFU local_addr: {e}")))?;

        let host_ip = manager
            .config()
            .public_ip
            .unwrap_or_else(discover_local_ipv4);
        let local_candidate_addr = SocketAddr::new(host_ip, actual_addr.port());
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SfuRuntimeCommand>();

        tracing::info!(%actual_addr, %local_candidate_addr, "vox-sfu UDP media runtime started");

        tokio::spawn(async move {
            let mut buf = vec![0u8; 65_535];
            // Service str0m pacing deadlines between bursts of video packets.
            let mut tick = tokio::time::interval(Duration::from_millis(2));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    recv = socket.recv_from(&mut buf) => {
                        match recv {
                            Ok((len, src)) => {
                                let actions = manager
                                    .process_datagram(Instant::now(), src, local_candidate_addr, &buf[..len])
                                    .await;
                                Self::dispatch_actions(&socket, &action_tx, actions).await;
                            }
                            Err(err) => {
                                tracing::warn!(%err, "vox-sfu UDP recv error");
                            }
                        }
                    }
                    maybe_cmd = cmd_rx.recv() => {
                        let Some(cmd) = maybe_cmd else {
                            break;
                        };
                        match cmd {
                            SfuRuntimeCommand::JoinPeer { room_name, user_id, display_name, capabilities } => {
                                if let Err(err) = manager
                                    .join_peer(&room_name, user_id, display_name, capabilities, Some(local_candidate_addr))
                                    .await
                                {
                                    tracing::warn!(%err, %room_name, %user_id, "vox-sfu join_peer failed");
                                }
                            }
                            SfuRuntimeCommand::LeavePeer { room_name, user_id } => {
                                let _ = manager.leave_peer(&room_name, user_id).await;
                            }
                            SfuRuntimeCommand::RemoveUserEverywhere { user_id } => {
                                let actions = manager.remove_user_from_all_rooms(user_id).await;
                                Self::dispatch_actions(&socket, &action_tx, actions).await;
                            }
                            SfuRuntimeCommand::SetMuted { user_id, muted } => {
                                manager.set_peer_muted(user_id, muted).await;
                            }
                            SfuRuntimeCommand::Offer { room_name, user_id, sdp, track_hints } => {
                                match manager.handle_offer(&room_name, user_id, &sdp, track_hints).await {
                                    Ok((_, actions)) => Self::dispatch_actions(&socket, &action_tx, actions).await,
                                    Err(err) => tracing::warn!(%err, %room_name, %user_id, "vox-sfu handle_offer failed"),
                                }
                            }
                            SfuRuntimeCommand::Answer { room_name, user_id, sdp } => {
                                match manager.handle_answer(&room_name, user_id, &sdp).await {
                                    Ok(actions) => Self::dispatch_actions(&socket, &action_tx, actions).await,
                                    Err(err) => tracing::warn!(%err, %room_name, %user_id, "vox-sfu handle_answer failed"),
                                }
                            }
                            SfuRuntimeCommand::IceCandidate { room_name, user_id, candidate } => {
                                if let Ok(actions) = manager.handle_ice_candidate(&room_name, user_id, &candidate).await {
                                    Self::dispatch_actions(&socket, &action_tx, actions).await;
                                }
                            }
                            SfuRuntimeCommand::RequestKeyframe { room_name, source_user_id, kind } => {
                                if let Ok(actions) = manager.request_keyframe(&room_name, source_user_id, kind).await {
                                    Self::dispatch_actions(&socket, &action_tx, actions).await;
                                }
                            }
                        }
                    }
                    _ = tick.tick() => {
                        let actions = manager.poll_timeouts(Instant::now()).await;
                        Self::dispatch_actions(&socket, &action_tx, actions).await;
                    }
                }
            }
        });

        Ok(SfuRuntimeHandle {
            tx: cmd_tx,
            local_candidate_addr,
        })
    }

    async fn dispatch_actions(
        socket: &UdpSocket,
        action_tx: &mpsc::UnboundedSender<SfuEngineAction>,
        actions: Vec<SfuEngineAction>,
    ) {
        for action in actions {
            match action {
                SfuEngineAction::Transmit {
                    destination,
                    contents,
                    ..
                } => {
                    let _ = socket.send_to(&contents, destination).await;
                }
                other => {
                    let _ = action_tx.send(other);
                }
            }
        }
    }
}

fn discover_local_ipv4() -> IpAddr {
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
        && sock.connect("8.8.8.8:80").is_ok()
        && let Ok(addr) = sock.local_addr()
    {
        return addr.ip();
    }
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}
