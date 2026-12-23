# Vekko Chat Development Roadmap

## 0.4.8 · Inline GIFs

Pair with Chat 0.4.8. Verify that Embed Links is granted for channels that should show GIF previews. Existing messages retain their stored permission unless an administrator explicitly changes it. No schema changes.

## Server reliability · GIF setup and history

Compose and both setup scripts forward VOX_GIPHY_API_KEY and VOX_KLIPY_API_KEY from the deployment .env. Keep provider keys on the server. For older generated configurations, add both mappings from the current Compose template and recreate the server service. Do not print resolved secrets. If messages disappear on channel reentry, check Read Message History for the member role and channel overrides before changing permissions.

## 0.4.6 · Main release

Use main for desktop and server. Verify direct screen capture, isolated native audio, a matching UDP mapping, and both release checksums. See [deployment guidance](../deployment/str0m-upgrade.md). Test 1080p60 and 4K60 on the intended hardware before promising sustained frame rates.

## Embedded media and Windows call reliability · 0.4.6-experimental.2

Retire the external SFU. Keep direct WebRTC, embedded str0m and TURN. Ship explicit share selection and protect Windows taskbar callbacks against re-entry. See [upgrade steps](../deployment/str0m-upgrade.md).

## The Rebranding update · 0.4.6-experimental.1

The Windows app and site use Vekko Chat. In-app labels use Vekko. Both release channels share the mascot and retain distinct application IDs.

## Video latency and speech indicators · experimental.3

Community screen shares now service immediate str0m pacing deadlines and recover from a stale send queue at a keyframe. The client can reduce an overloaded high-resolution share to 1080p. Video statistics are available on the call stage.

## Community calls and screen sharing · experimental.2

The SFU waits for the initial client offer before subscribing. Desktop signaling handles overlapping offers, and private and server calls share new adaptive video limits.

## Experimental reliability patch · 2026-12-18

Experimental screen sharing uses separate WebRTC senders for voice, camera, tab video and tab audio.

[0.4.5-experimental.3](experimental-reliability.md) pairs the str0m desktop and server. Account isolation, full retries, access checks, attachment transactions, PTT gating, replay recovery and the self-host package are implemented. Hardware and clean deployment acceptance remain open. Earlier release tables are historical.


---

## Phase Overview

| Phase | Name | Status | Depends On | Priority | Key Deliverables |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **0** | **Research & Architecture** | **Complete** | — | P0 | Research docs, ADRs, system/network/media/DB/API design, threat model, roadmap |
| **1** | **Project Foundation** | **Complete** | Phase 0 | P0 | Cargo + pnpm workspace, Tauri v2 shell, React + Tailwind v4, lint/fmt/test/CI, `tracing` |
| **2** | **UI Foundation** | **Complete** | Phase 1 | P0 | Vekko Chat design system, main Discord-inspired layout, reusable primitives, settings shell |
| **3** | **Server Foundation** | **Complete** | Phase 1 | P0 | `vox-server` Axum skeleton, PostgreSQL + `sqlx` migrations, Docker Compose, health checks |
| **4** | **Authentication & Onboarding** | **Complete** | Phase 2, 3 | P0 | First-startup wizard, register, email verification (`lettre`), Argon2id, sessions, keyring, recovery |
| **5** | **Communities & Permissions** | **Complete** | Phase 4 | P0 | Communities, text/voice channels, 64-bit RBAC roles & overwrites, invites |
| **6** | **Messaging** | **Complete** | Phase 5 | P0 | Channel & DM messages, UUIDv7 pagination, WS real-time sync, outbox, edits, deletes, replies, reactions |
| **7** | **Friends & Presence** | **Complete** | Phase 4, 6 | P1 | Friend requests, blocking, online/idle/DND/offline presence, custom status |
| **8** | **Voice Foundation (P2P)** | **Complete** | Phase 4, 7 | P0 | WS signaling, Coturn STUN/TURN, 1:1 & 2–3 P2P voice, VAD, global PTT, diagnostics |
| **9** | **SFU & Group Voice** | **Complete** | Phase 3, 8 | P0 | LiveKit SFU integration, community voice channels, 4+ auto-upgrade, active speaker |
| **10** | **Camera & Screen Sharing** | **Complete** | Phase 9 | P1 | Camera preview/toggle, screen/window share, simulcast, user routing preferences |
| **11** | **Notifications & Attachments** | **Complete** | Phase 6, 7 | P1 | Desktop notifications, mute/DND rules, validated file uploads/downloads |
| **12** | **Stability & Optimization** | **Complete** | Phase 1–11 | P0 | CPU/RAM/network profiling, reconnect hardening, security audit, regression suite |
| **13** | **Release Preparation** | **Complete** | Phase 12 | P0 | Windows installer & portable, self-hosted Docker bundle, guides, website, `v0.1.0` release |

## Maintenance Releases

- **`v0.1.3`:** Fixed native Windows screen-share heap corruption crash (`ManuallyDrop<PROPVARIANT>`), enabled `SHARE_SCREEN` & `USE_CAMERA` on default `@everyone` roles + role permission editor, added profile avatars/banners (PNG/JPEG/WebP/GIF) + bio + `Username#TAG` identifiers, added UI/voice sound effects + animations + Reduce Motion toggle, removed QA view switcher from the live header, and added a custom frameless window titlebar.
- **`v0.1.4`:** Enforced single active voice channel/call (auto-leaving previous call/channel on join/accept), fixed blank screen sharing (Win32 `SelectObject` before `GetDIBits`, GPU window fallback, DOM-mounted canvas + `requestFrame`), fixed P2P mic audio loss on screen share, added 2.5s auto-refreshing screen-share picker, moved call connection status & ping-over-time graph into a bottom Wi-Fi dock popover, added a bottom user profile pop-up card, and upgraded the Discord-like marimba call ringtone.

## Phase 14–18 Expansion Roadmap

| Phase | Title | Status | Target | Key Deliverables |
| --- | --- | --- | --- | --- |
| **14** | **Next-Gen Screen Sharing & Voice Quality** | **Complete** | `v0.2.0` | Windows Graphics Capture (WGC) 60fps D3D11 pipeline, native Rust RNNoise (`nnnoiseless`) AI noise suppression, True Fullscreen + Picture-in-Picture watch mode, separate screen-share audio volume slider |
| **15** | **Everyday Chat & Social Polish** | **Complete** | `v0.3.0` | Full Markdown + syntax-highlighted code blocks + spoilers, built-in Emoji & GIF picker + custom server emojis, privacy-proxied link embeds, PostgreSQL full-text message search, pinned messages, threads, `Ctrl+V` image paste & lightbox |
| **16** | **Native Desktop Experience** | **Complete** | `v0.3.2` (`v0.3.4` taskbar + auto-updater patch) | In-app signed auto-updater with startup hot-swap, system tray + minimize-to-tray + launch on boot, `Ctrl+K` quick switcher, customizable global Mute/Deafen/PTT hotkeys, Windows taskbar hover call controls |
| **17** | **Community & Server Admin Power** | **Complete** | `v0.3.5` | Collapsible channel categories + drag-and-drop reordering, community icons & banners, moderation (bans, timeouts, slowmode, audit log viewer), in-app Server Admin dashboard |
| **18** | **Self-Hosted Differentiators** | Planned | `v0.6.0` | Multi-server account switcher, optional E2EE 1:1 DMs, high-bitrate 128–256 kbps Opus stereo rooms & unrestricted self-hosted upload limits |
