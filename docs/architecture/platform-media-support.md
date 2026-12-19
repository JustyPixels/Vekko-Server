# Platform Media Support Matrix

> **Last Updated:** Phase 10 (Camera & Screen Sharing)

Vekko Chat uses a hybrid media architecture:
- **Native Rust Media Engine** (`apps/desktop/src-tauri/src/media_engine.rs`) for P2P 1:1 / ≤3 voice calls (`cpal` + `webrtc-rs` + Opus + WebRTC ICE/DTLS/SRTP + Coturn TURN).
- **LiveKit SFU WebRTC** (`livekit-client` inside Tauri WebView) for voice channels, 4+ participant calls, `Prefer SFU` privacy calls, camera video, and screen sharing with simulcast.

---

## Tier-1: Windows 10 / 11 (x86_64 & ARM64)

| Capability | Implementation | Notes |
| --- | --- | --- |
| Audio Capture / Playback (P2P) | `cpal` (WASAPI) + Opus | Low-latency native audio pipeline (`48 kHz`). |
| Camera Capture (SFU) | WebView2 `navigator.mediaDevices.getUserMedia` | Supports device enumeration, `480p30` / `720p30` / `1080p30` presets, and VP8/H264 simulcast. |
| Screen & Window Capture (SFU) | WebView2 `navigator.mediaDevices.getDisplayMedia` (Windows Graphics Capture) | Supports `720p30`, `1080p30`, `1080p60` presets. |
| System Audio Sharing | `systemAudio: "include"` in `getDisplayMedia` | Supported natively in Chromium / WebView2 on Windows 10/11. |

---

## Tier-2: Linux (Wayland & X11)

| Capability | Implementation | Requirements & Limitations |
| --- | --- | --- |
| Audio Capture / Playback (P2P) | `cpal` (ALSA / PulseAudio / PipeWire) | Requires ALSA/PipeWire development libraries at build time. |
| Camera Capture (SFU) | WebKitGTK `getUserMedia` (PipeWire / V4L2) | Requires `webkit2gtk-4.1` with media stream permissions enabled. |
| Screen & Window Capture (SFU) | `xdg-desktop-portal` + PipeWire (`getDisplayMedia`) | Requires a running `xdg-desktop-portal` backend (`xdg-desktop-portal-gnome`, `-kde`, `-wlr`, etc.) on Wayland. |
| System Audio Sharing | PipeWire audio monitor | Portal/WebKitGTK support varies by distro and WebKitGTK version; falls back gracefully to video-only share if audio capture is unavailable. |

---

## Tier-2: macOS (Apple Silicon & Intel)

| Capability | Implementation | Requirements & Limitations |
| --- | --- | --- |
| Audio Capture / Playback (P2P) | `cpal` (CoreAudio) | Prompts for Microphone TCC permission on first capture. |
| Camera Capture (SFU) | WKWebView `getUserMedia` (AVFoundation) | Requires `NSCameraUsageDescription` in `Info.plist` and macOS Camera TCC permission. |
| Screen & Window Capture (SFU) | WKWebView `getDisplayMedia` (`ScreenCaptureKit`) | Requires macOS 12.3+ and Screen Recording TCC permission in System Settings. |
| System Audio Sharing | `ScreenCaptureKit` audio | Supported on macOS 13+; if WKWebView declines audio, video-only share proceeds without error. |
