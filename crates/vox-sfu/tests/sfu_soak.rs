use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use str0m::{
    Candidate, Input, Output, Rtc,
    change::SdpAnswer,
    media::{Direction, MediaKind},
    net::{Protocol, Receive},
};
use uuid::Uuid;
use vox_sfu::{PeerCapabilities, SfuEngineAction, SfuRoomManager, VekkoSfuConfig};

#[tokio::test]
async fn twelve_peer_multi_room_soak_handshake_and_teardown() {
    let sfu_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7884);
    let sfu = SfuRoomManager::new(VekkoSfuConfig::default());

    let mut clients: Vec<(String, Uuid, SocketAddr, Rtc)> = Vec::new();
    for room_idx in 0..2 {
        let room_name = format!("soak_room_{room_idx}");
        for peer_idx in 0..6 {
            let uid = Uuid::now_v7();
            let port = 43000 + (room_idx * 10 + peer_idx) as u16;
            let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
            sfu.join_peer(
                &room_name,
                uid,
                format!("Peer-{room_idx}-{peer_idx}"),
                PeerCapabilities::default(),
                Some(sfu_addr),
            )
            .await
            .unwrap();

            let mut c = Rtc::new(Instant::now());
            c.add_local_candidate(Candidate::host(addr, Protocol::Udp).unwrap());
            let mut ch = c.sdp_api();
            ch.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
            let (offer, pending) = ch.apply().unwrap();
            let (ans_sdp, _) = sfu
                .handle_offer(&room_name, uid, &offer.to_sdp_string(), Vec::new())
                .await
                .unwrap();
            c.sdp_api()
                .accept_answer(pending, SdpAnswer::from_sdp_string(&ans_sdp).unwrap())
                .unwrap();
            clients.push((room_name.clone(), uid, addr, c));
        }
    }

    let mut now = Instant::now();
    for _ in 0..120 {
        let mut transmits = Vec::new();
        for (_, _, addr, client) in clients.iter_mut() {
            loop {
                match client.poll_output() {
                    Ok(Output::Transmit(tx)) => {
                        let actions = sfu
                            .process_datagram(now, *addr, sfu_addr, &tx.contents)
                            .await;
                        for a in actions {
                            if let SfuEngineAction::Transmit {
                                source,
                                destination,
                                contents,
                            } = a
                            {
                                transmits.push((source, destination, contents));
                            }
                        }
                    }
                    Ok(Output::Timeout(_)) | Err(_) => break,
                    Ok(Output::Event(_)) => {}
                }
            }
        }
        for a in sfu.poll_timeouts(now).await {
            if let SfuEngineAction::Transmit {
                source,
                destination,
                contents,
            } = a
            {
                transmits.push((source, destination, contents));
            }
        }
        for (source, destination, contents) in transmits {
            if let Some((_, _, _, c)) = clients.iter_mut().find(|(_, _, a, _)| *a == destination)
                && let Ok(rx) = Receive::new(Protocol::Udp, source, destination, &contents)
            {
                let _ = c.handle_input(Input::Receive(now, rx));
            }
        }
        now += Duration::from_millis(10);
        for (_, _, _, client) in clients.iter_mut() {
            let _ = client.handle_input(Input::Timeout(now));
        }
        if clients.iter().all(|(_, _, _, c)| c.is_connected()) {
            break;
        }
    }

    assert!(
        clients.iter().all(|(_, _, _, c)| c.is_connected()),
        "all 12 peers across 2 rooms must reach DTLS-SRTP Connected"
    );
    assert_eq!(sfu.list_rooms().await.len(), 2);

    for (room_name, uid, _, _) in clients {
        let _ = sfu.leave_peer(&room_name, uid).await;
    }
    assert!(
        sfu.list_rooms().await.is_empty(),
        "all rooms cleaned up cleanly"
    );
}
