# Vekko Chat SFU (`str0m`) — Experimental Reconstruction Roadmap

## Experimental reliability patch · 2026-12-18

[0.4.5-experimental.1](experimental-reliability.md) pairs the str0m desktop and server. Account isolation, full retries, access checks, attachment transactions, PTT gating, replay recovery and the self-host package are implemented. Hardware and clean deployment acceptance remain open. Earlier release tables are historical.

> **Branch:** `experimental` (`JustyPixels/Vekko-Chat` & `JustyPixels/Vekko-Server`)
> **Workspace:** Isolated from `main` — `LiveKit` remains the default production SFU on `main` until SFU Phase 6 passes.
> **Core Engine:** [`str0m`](https://crates.io/crates/str0m) (`default-features = false, features = ["rust-crypto"]`, sans-I/O pure-Rust WebRTC).

---

## Why Replace LiveKit with an Embedded `vox-sfu` (`str0m`)?

1. **Zero Extra Media Server Container:** `vox-sfu` embeds directly inside `vox-server`, eliminating the separate `livekit/livekit-server` container, `livekit.yaml`, and external LiveKit JWT key-pair configuration.
2. **Pure-Rust, Sans-I/O Architecture:** `str0m` with `rust-crypto` compiles cleanly on Windows and Linux with zero OpenSSL or NASM dependencies, and sans-I/O keeps the RTP/RTCP forwarding loop deterministic and easy to unit-test in memory.
3. **Single Shared UDP Mux Port (`7884/udp`):** One UDP socket handles ICE/DTLS/SRTP for all rooms, minimizing firewall surface alongside `443/tcp` (HTTPS/WSS) and `3478` (Coturn).
4. **Native Vekko Chat RBAC & Features:** Room membership, `USE_CAMERA`, `SHARE_SCREEN`, server mute/deafen, and independent `screen_share_audio` tracks are enforced directly against Vekko Chat's 64-bit RBAC and WebSocket gateway without third-party room abstractions.

```mermaid
flowchart LR
    Client["vekko-chat (WebView2 / Native Rust)"]
    WS["vox-server /ws/v1 Signaling"]
    SFU["crates/vox-sfu (str0m::Rtc Rooms)"]
    UDP["Shared UDP Socket :7884 (DTLS-SRTP)"]

    Client <-->|"Join / Offer / Answer / ICE"| WS
    WS <-->|"SfuRoomManager"| SFU
    Client <-->|"Opus Audio + VP8/H.264 Video"| UDP
    UDP <-->|"handle_input / poll_output"| SFU
```

---

## SFU Phase Roadmap

| Phase | Name | Status | Scope & Key Deliverables |
| :--- | :--- | :--- | :--- |
| **SFU 1** | **Foundation & Room Engine** | **Complete** | `crates/vox-sfu` (`SfuRoomManager`, `SfuRoom`, `SfuPeerSession`, `VekkoSfuConfig`), `vox-protocol` `SfuBackendKind` & `SfuSignalMessage`, `VOX_SFU_BACKEND=livekit\|vox_str0m` server config, `docker-compose.experimental.yml`, in-memory `str0m` DTLS-SRTP handshake test |
| **SFU 2** | **UDP Mux & Opus Audio Forwarding** | **Complete (Experimental)** | Shared Tokio `UdpSocket` loop (`7884/udp`) in `SfuRuntime`, `/ws/v1` `SfuSignal` dispatch, multi-party Opus RTP forwarding between peers, desktop `vekkoSfuClient.ts` + `sfu_send_signal` Tauri IPC |
| **SFU 3** | **Active Speaker, Moderation & TURN** | **Complete (Experimental)** | RFC 6464 audio-level active speaker detection (`SfuActiveSpeakers`), server-enforced mute/leave/disconnect (`SetMuted`, `LeavePeer`, `RemoveUserEverywhere`), Coturn ICE config in `vekkoSfuClient.ts` |
| **SFU 4** | **Camera & Screen Share Video** | **Complete (Experimental)** | VP8/H.264 RTP packet forwarding, dynamic SDP renegotiation on track publish/unpublish with `SfuTrackHint`, `PLI`/`FIR` keyframe forwarding, independent `screen_audio` volume routing |
| **SFU 5** | **Bandwidth Control & Diagnostics** | **Complete (Experimental)** | `TWCC`/`REMB` `EgressBitrateEstimate` & `PeerStats` RTT/loss diagnostics (`SfuDiagnostics`), client `getStats()` RTT polling, `Vekko Chat str0m SFU` status dock label |
| **SFU 6** | **Soak Testing & Production Switch** | **Complete (Experimental)** | 12-peer 2-room soak test (`tests/sfu_soak.rs`), `Dockerfile.server` + `setup.sh`/`setup.ps1` `--sfu vox_str0m\|livekit` selector (live multi-machine test pending before `main` merge) |

---

## Phase Acceptance Criteria

### SFU Phase 1 — Foundation & Room Engine (Current)
- `crates/vox-sfu` compiles cleanly under `cargo clippy --workspace --all-targets -- -D warnings`.
- `SfuRoomManager` enforces `max_rooms`, `max_peers_per_room`, and per-peer `PeerCapabilities` (`can_publish_audio`, `can_publish_video`, `can_share_screen`, `can_subscribe`).
- Automated in-memory test creates a real `str0m::Rtc` client and an `SfuPeerSession`, exchanges SDP Offer/Answer, pumps `poll_output` <-> `handle_input` datagrams, and verifies both reach `is_connected() == true`.
- `main` branch behavior (`VOX_SFU_BACKEND=livekit` default) remains 100% intact.
- Isolated `infrastructure/docker/docker-compose.experimental.yml` runs on non-colliding ports (`8444/tcp`, `7884/udp`) without touching production containers or volumes.

### SFU Phase 2 — UDP Mux & Opus Audio Forwarding
- Single `UdpSocket` bound to `VOX_SFU_UDP_PORT` demultiplexes incoming STUN/DTLS/SRTP packets to the matching `SfuPeerSession`.
- Peers in the same voice channel or 4+ upgraded call exchange bidirectional 48 kHz Opus audio through `vox-sfu` without `livekit-server`.

### SFU Phase 3 — Active Speaker, Moderation & TURN
- Server-enforced `mute`, `deafen`, and `kick` drop/suppress RTP forwarding immediately.
- RFC 6464 audio levels drive active speaker UI rings; Coturn relay works behind symmetric NATs.

### SFU Phase 4 — Camera & Screen Share Video
- Camera and 1080p60/4K60 screen shares (plus isolated app/system `screen_share_audio`) forward cleanly with `PLI` keyframe recovery on late join.

### SFU Phase 5 — Bandwidth Control & Diagnostics
- `TWCC`/`REMB` prevents packet-loss stalls on slower uplinks; diagnostics dock shows `Vekko Chat str0m SFU` RTT, packet loss, and bitrate.

### SFU Phase 6 — Soak Testing & Production Switch
- Verified 10–25 peer stability and clean upgrade path before merging `experimental` into `main`.

---

## Safe Side-by-Side Testing Preparation

1. **Keep your production stack separate:** Never run `experimental` inside your production `Vekko-Server` directory or reuse `vox_pgdata` / `80` / `443` / `7881` / `7882`.
2. **Use a separate directory & ports:** Run `git clone -b experimental https://github.com/JustyPixels/Vekko-Server.git vox-server-exp`, copy `infrastructure/docker/.env.experimental.example` to `.env.experimental`, and use `docker compose -f docker-compose.experimental.yml --env-file .env.experimental up -d --build`.
3. **Open UDP `7884` and TCP `8444`** on your router/VPS firewall when testing `experimental` remotely.
