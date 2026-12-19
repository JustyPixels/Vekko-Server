# Media Architecture — Voice, Video, Screen Sharing & Routing

> Experimental branch override · See [ADR-007](decisions/ADR-007-experimental-str0m.md) and the [current behavior](../development/experimental-reliability.md). The sections below describe the earlier architecture.

> **Document Status:** Phase 10 Implemented for 1:1 / 2–3 P2P Voice, Coturn STUN/TURN, `Hide IP` Relay-Only Mode, Native Rust Media Engine (`cpal`, DSP/VAD, Global PTT, `webrtc` P2P, Diagnostics), LiveKit SFU Community Voice Channels, `Prefer SFU` & 4+ / 3-party Screen-Share P2P→SFU Upgrade, Camera Preview/Toggle, Screen/Window Sharing with System Audio & Simulcast. See [platform-media-support.md](platform-media-support.md) for Windows/Linux/macOS support details.

---

## 1. Call-Level Hybrid Routing Model

Based on Phase 0 research ([voice-media-research.md](../research/voice-media-research.md)), Vekko Chat routes **all tracks within a given call** through the same topology (P2P or SFU) rather than splitting voice onto SFU and video/screen onto P2P within the same session.

| Call Scenario | Default Routing | Voice | Camera | Screen Share | Fallback / Privacy |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **1:1 Private DM Call** | **P2P** (single `RTCPeerConnection`) | P2P | P2P | P2P | STUN → Coturn TURN/TURNS; optional `relay`-only or SFU for IP privacy |
| **Small Group DM (2–3)** | **P2P Mesh** (voice); **SFU** if screen share added | P2P Mesh | P2P (low-res) or SFU | **Auto-upgrade to SFU** | Auto-upgrades to LiveKit SFU when 4th participant joins |
| **Large Group DM (4+)** | **LiveKit SFU** | SFU | SFU (Simulcast) | SFU | LiveKit ICE/TCP (`7881`) + Coturn |
| **Community Voice Channel** | **LiveKit SFU** | SFU | SFU (Simulcast) | SFU | Server-authoritative room JWTs; protects member IPs |

---

## 2. User Media Routing Preferences (§19)

Users can select a preference in Voice & Video Settings:
- **`Automatic` (Default):** Uses the table above (1:1 P2P, 2–3 P2P, 4+ SFU, Community Channels SFU).
- **`Prefer P2P`:** Keeps 1:1 and 2–3 group calls on P2P; **never** overrides the 4+ SFU threshold or server-enforced SFU-only privacy policies.
- **`Prefer SFU`:** Routes even 1:1 DM calls through the server's LiveKit SFU (prevents peer IP address exposure).
- **`Hide IP in P2P Calls` (Toggle):** Forces `iceTransportPolicy: "relay"` on P2P `RTCPeerConnection`s so all media routes through Coturn.

---

## 3. Native Rust `MediaEngine` & Audio UX

The Rust core owns the **Native Rust Media Engine** (`MediaEngine` trait) so audio, video, and screen capture behave consistently across Windows, Linux, and macOS without relying on WebView-specific WebRTC quirks:
- **Voice Controls:** Join/Leave, Self-Mute, Self-Deafen (mutes mic + suppresses remote audio playback), per-participant volume gain, Input/Output device selection (`cpal`), Input/Output volume sliders, Mic loopback test.
- **Voice Detection & Hotkeys:**
  - **Voice Activity Detection (VAD):** Configurable sensitivity threshold (dB) with smooth release hold.
  - **Push-to-Talk (PTT):** Global keybind registered in Rust via `tauri-plugin-global-shortcut` (works when minimized/in-game) with optional release delay.
- **Audio Processing (DSP):** Pure-Rust Echo Cancellation (`sonora` / `aec3`), Noise Suppression (`nnnoiseless`), and Automatic Gain Control enabled by default and configurable per-setting, encoded via Opus.
- **Connection Diagnostics:** Real-time stats streamed via Tauri IPC Channel exposing RTT (ms), jitter (ms), packet loss (%), active codec (Opus / VP8 / VP9 / H.264 / AV1), and active ICE candidate type (`host`, `srflx`, `relay` / SFU).

---

## 4. Camera & Screen Sharing (§21–22)

- **Camera:** Native device selection, local preview before enabling, resolution/FPS presets (`480p30`, `720p30`, `1080p30`), simulcast layers on SFU so low-bandwidth viewers receive lower layers automatically.
- **Screen Sharing:** Native monitor or application window capture, resolution/FPS presets (`720p30`, `1080p30`, `1080p60`), local preview, explicit stop-sharing banner, and system/application audio sharing.
- **Platform Capture Backends (Isolated behind Rust traits):**
  - **Windows (Tier-1):** Windows Graphics Capture (WGC) + WASAPI loopback audio.
  - **Linux (Tier-2):** `xdg-desktop-portal` + PipeWire video/audio capture.
  - **macOS (Tier-2):** `ScreenCaptureKit` for video and application/system audio.
