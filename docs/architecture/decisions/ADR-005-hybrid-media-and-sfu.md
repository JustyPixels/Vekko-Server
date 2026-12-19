# ADR-005: Call-Level Hybrid Media Architecture (LiveKit SFU + Coturn)

- **Status:** Accepted (User Approved)
- **Context:** Vekko Chat must support 1:1 private P2P calls, small group calls, 4+ SFU calls, community voice channels, camera, screen sharing, and TURN fallback, while keeping latency low and call stability high.
- **Decision:**
  1. Use **LiveKit Server (Apache 2.0, single-node mode)** as the SFU, orchestrated by `vox-server` via `livekit-api`.
  2. Use **Coturn** for standalone STUN/TURN/TURNS (because LiveKit's built-in TURN cannot serve standalone P2P WebRTC).
  3. Adopt **Call-Level Hybrid Routing** rather than splitting voice (SFU) and video/screen (P2P) within the same call: 1:1 DMs use P2P by default; 2–3 DMs use P2P mesh (auto-upgrading to SFU on 4th participant or screen share); 4+ DMs and all community voice channels use LiveKit SFU for all tracks.
  4. Build a **Native Rust Media Engine** (`MediaEngine` trait in `vekko-chat`, targeting `livekit-webrtc` / `str0m` + `cpal` + `sonora`/`nnnoiseless` + native OS capture: Windows Graphics Capture, PipeWire, ScreenCaptureKit) for uniform cross-platform audio/video/screen capture independent of WebKitGTK/WKWebView limitations.
- **Consequences:** Preserves A/V lip-sync, avoids N-way video upload saturation, protects community member IPs, and keeps signaling/ICE state machines reliable.
