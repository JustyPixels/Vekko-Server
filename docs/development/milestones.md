# Vekko Chat Milestones & Acceptance Criteria

## 0.4.8 · Inline GIFs

Pair with Chat 0.4.8. Verify that Embed Links is granted for channels that should show GIF previews. Existing messages retain their stored permission unless an administrator explicitly changes it. No schema changes.

## Server reliability · GIF setup and history

Test normal, isolated and custom-port Compose generation with both setup scripts. Confirm authenticated GIF search and trending return playable provider links. Verify a non-admin member can reload sent messages when history is granted, and respect explicit channel denials. No automatic permission migration.

## 0.4.6 · Main release

Use main for desktop and server. Verify direct screen capture, isolated native audio, a matching UDP mapping, and both release checksums. See [deployment guidance](../deployment/str0m-upgrade.md). Test 1080p60 and 4K60 on the intended hardware before promising sustained frame rates.

## Embedded media and Windows call reliability · 0.4.6-experimental.2

Check both directions of audio and video, the screen picker, reconnect and taskbar controls. Verify generated Compose ports, migration and backup restoration before a stable release. See [upgrade steps](../deployment/str0m-upgrade.md).

## The Rebranding update · 0.4.6-experimental.1

Verify the taskbar title, launcher, updater URL, portable executable and server bundle. Check the website navigation on desktop and mobile. Preserve existing keyring, local database and protocol identifiers.

## Video latency and speech indicators · experimental.3

Run a 15-minute moving-clock share with two clients. Compare receiver frame age at the start and end. Check a simultaneous flash and sound, pause and resume, and verify the speech outline goes away during silence. Try 4K60 with a real 4K source and check the actual dimensions and frame rate in Video statistics.

## Community calls and screen sharing · experimental.2

Reserve two voice tokens before joining. Verify two-way speech and start both screen shares simultaneously. Toggle camera, stop sharing and confirm speech continues. Repeat on two physical Windows machines with a moving game and measure received resolution and decoded frames.

## Experimental reliability patch · 2026-12-18

Check microphone mute, shared audio continuity and screen track removal with two clients on the embedded SFU.

[0.4.5-experimental.3](experimental-reliability.md) pairs the str0m desktop and server. Account isolation, full retries, access checks, attachment transactions, PTT gating, replay recovery and the self-host package are implemented. Hardware and clean deployment acceptance remain open. Earlier release tables are historical.


---

## Phase 0 — Research & Architecture (Complete)
- **Deliverables:** `AGENTS.md`, `README.md`, 6 research docs, 5 architecture docs, 6 ADRs, threat model, self-hosting architecture, roadmap, milestones, conventions.
- **Gate:** User reviews Phase 0 Completion Report and approves architecture + unresolved decisions.

---

## Phase 1 — Project Foundation (Complete)
- **Goals:** Establish a working, linted, tested monorepo with a running Tauri v2 desktop window, `vox-server` health skeleton, shared `vox-protocol` crate, structured logging, and CI.
- **Scope:**
  - Initialize Git repository and workspace (`Cargo.toml` workspace + `pnpm-workspace.yaml`).
  - Create `crates/vox-protocol` (shared DTOs, UUIDv7 helpers, error types).
  - Create `apps/desktop` (Tauri v2 + React 19 + TypeScript strict + Vite + Tailwind v4 + `tauri-specta` + `tracing`/`tauri-plugin-log` + capability config).
  - Create `server/` (`vox-server` minimal Axum binary with `/health/live`).
  - Configure `rustfmt`, `clippy -D warnings`, ESLint, Prettier, Vitest, `cargo test`, and GitHub Actions CI.
- **Acceptance Criteria:**
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass.
  - `pnpm lint`, `pnpm typecheck`, `pnpm test` pass.
  - `apps/desktop` builds and opens a clean Vekko Chat window on Windows.
  - `vox-server` builds, starts, and responds `200 OK` on `/health/live`.

---

## Phases 2–13 (Summary Targets)
- **Phase 2 — UI Foundation:** Vekko Chat visual identity tokens (colors, typography, spacing, radii), 3-column Discord-inspired shell (Server rail, Channel/DM sidebar, Main stage + optional Member list, User/Voice dock), Settings modal, loading/error/empty states, clearly isolated mock data.
- **Phase 3 — Server Foundation:** `vox-server` config, PostgreSQL 17 `sqlx` pool + initial migrations, `/health/ready`, structured logging, Docker Compose (`caddy`, `vox-server`, `postgres`).
- **Phase 4 — Authentication & Onboarding:** 7-step resumable First-Startup Wizard, registration, `lettre` email verification codes, Argon2id, Ed25519 JWT + rotating refresh tokens in OS Keyring, password recovery, admin SMTP test.
- **Phase 5 — Communities & Permissions:** Community CRUD, invites, text/voice channels, 64-bit RBAC roles & channel overwrites, server-authoritative permission enforcement tests.
- **Phase 6 — Messaging:** Channel & DM messages, UUIDv7 keyset pagination, WebSocket `/ws/v1` gateway with `RESUME`, local SQLite cache & `outbox`, edits, deletes, replies, reactions, typing indicators, unread state.
- **Phase 7 — Friends & Presence:** Friend requests, accept/reject/remove, directional blocking, ephemeral presence (`online`/`idle`/`dnd`/`offline`) + custom status.
- **Phase 8 — Voice Foundation (P2P):** WebSocket call signaling, Coturn ephemeral HMAC-SHA1 credentials, 1:1 & 2–3 P2P voice, mute/deafen, global PTT (`tauri-plugin-global-shortcut`), VAD, device test, connection diagnostics.
- **Phase 9 — SFU & Group Voice:** LiveKit Server + `livekit-api`, community voice channels, automatic P2P→SFU upgrade at 4+ participants, active speaker detection.
- **Phase 10 — Camera & Screen Sharing:** Camera preview/toggle, monitor/window screen share, simulcast, `Automatic`/`Prefer P2P`/`Prefer SFU`/`Hide IP` settings, Windows/Linux/macOS docs.
- **Phase 11 — Notifications & Attachments:** Native OS notifications (`tauri-plugin-notification`), per-community/channel mute rules, validated file uploads/downloads (magic bytes, size limits, safe headers).
- **Phase 12 — Stability & Optimization:** CPU/RAM/network profiling, virtualized message list tuning, reconnect stress tests, security audit.
- **Phase 13 — Release Preparation:** Windows NSIS/MSI installer, self-hosted Docker release bundle, admin/user/backup/troubleshooting guides.
- **`v0.1.3` Patch Release:** Native screen-share stability fix, default `SHARE_SCREEN`/`USE_CAMERA` voice permissions, user avatars/banners/GIFs + bio + `Username#TAG`, UI/voice SFX + animations + Reduce Motion toggle, clean header, and custom frameless titlebar.
- **`v0.1.4` Patch Release:** Single active call/channel enforcement, fixed blank P2P/SFU screen share & P2P mic audio preservation, real-time screen-share picker, bottom connection status dock + ping graph, bottom user profile pop-up, and upgraded Discord-like marimba ringtone.
- **Phase 14 — Next-Gen Screen Sharing & Voice Quality (`v0.2.0`, Complete):** Hardware-accelerated Windows Graphics Capture (WGC) up to 60fps, native Rust RNNoise (`nnnoiseless`) noise suppression, True Fullscreen + Picture-in-Picture pop-out watch mode, and separate screen-share audio volume slider.
- **Phase 15 — Everyday Chat & Social Polish (`v0.3.0`, Complete):** Markdown/code/spoilers, emoji/GIF picker + custom emojis, link embeds, search/pins/threads, clipboard image paste & lightbox.
- **Phase 16 — Native Desktop Experience (`v0.3.2`, Complete):** SHA-256 verified auto-updater, system tray + start on boot, `Ctrl+K` quick switcher, global Mute/Deafen/PTT hotkeys.
- **`v0.3.3` Patch Release:** Windows Taskbar Thumbnail Toolbar (`ITaskbarList3`) hover controls (Camera, Mute, Deafen, Disconnect) and 180s updater download timeout.
- **`v0.3.4` Patch Release:** Fixed app/taskbar mute & deafen icon sync and added Discord-style startup auto-updater with SHA-256-verified in-place binary hot-swap (`--wait-pid` relaunch).
- **Phase 17 — Community & Server Admin Power (`v0.3.5`, Complete):** Channel categories & drag-and-drop/up-down reordering, community icons & banners, bans/timeouts/slowmode/audit logs, and in-app Server Admin dashboard.
- **`v0.3.6` Brand & Website Refresh:** New Vekko Chat mascot logo (`#494CD1` rounded badge + transparent mark), aligned Windows/Tauri app icons, cobalt-indigo desktop theme tokens, and `/unslop` GitHub Pages redesign.
- **Phase 18 — Self-Hosted Differentiators (`v0.6.0`, Planned):** Multi-server switcher, optional E2EE 1:1 DMs, high-bitrate Opus stereo rooms & zero-restriction self-hosted uploads.
