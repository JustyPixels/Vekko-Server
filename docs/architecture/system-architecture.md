# System Architecture

> Experimental branch override · See [ADR-007](decisions/ADR-007-experimental-str0m.md) and the [current behavior](../development/experimental-reliability.md). The sections below describe the earlier architecture.

> **Document Status:** Proposed / Target Architecture (Phase 0 — Not Yet Implemented).

---

## 1. High-Level Topology

Vekko Chat uses a **self-hosted-first modular monolith** server paired with a **Tauri v2 desktop client**. Every community or user can deploy the entire stack independently via Docker Compose with zero reliance on Vekko Chat-operated cloud services.

```mermaid
flowchart TD
    subgraph Desktop["Vekko Chat Client (Tauri v2)"]
        UI["React 19 + TypeScript UI (WebView)"]
        IPC["Tauri v2 IPC (Commands / Events / Channels)"]
        RustCore["Rust Core (Auth, WS Gateway, Sync, PTT, Routing)"]
        MediaEngine["Native Rust Media Engine (Audio/Video/WebRTC)"]
        Keyring["OS Keyring (Refresh Tokens)"]
        LocalDB["Local SQLite WAL (Offline Cache & Outbox)"]

        UI <--> IPC
        IPC <--> RustCore
        RustCore <--> MediaEngine
        RustCore <--> Keyring
        RustCore <--> LocalDB
    end

    subgraph Infra["Self-Hosted Vekko Server Stack"]
        Caddy["Caddy Reverse Proxy (HTTPS / WSS TLS)"]
        VekkoServer["vox-server (Axum Modular Monolith)"]
        PG["PostgreSQL 17 (Primary DB)"]
        LiveKit["LiveKit Server (SFU - 4+ & Voice Channels)"]
        Coturn["Coturn (STUN / TURN / TURNS for P2P)"]
        SMTP["Configured SMTP Server"]
        Files["Attachment Storage Volume"]

        Caddy <--> VekkoServer
        Caddy <--> LiveKit
        VekkoServer <--> PG
        VekkoServer <--> Files
        VekkoServer -->|"livekit-api (Room JWTs)"| LiveKit
        VekkoServer -->|"Ephemeral HMAC-SHA1 Creds"| Coturn
        VekkoServer -->|"lettre (STARTTLS/TLS)"| SMTP
    end

    RustCore <-->|"HTTPS REST + WSS Gateway"| Caddy
    MediaEngine <-->|"WebRTC DTLS-SRTP (SFU)"| LiveKit
    MediaEngine <-->|"WebRTC P2P / STUN / TURN"| Coturn
```

---

## 2. Desktop Client Responsibility Matrix

| Responsibility | Owner | Rationale |
| :--- | :--- | :--- |
| UI rendering, layouts, themes, virtualization | **Frontend (React)** | Rich CSS/DOM rendering, accessible Radix primitives |
| Ephemeral visual state (modals, hover, drafts) | **Frontend (Zustand)** | Instant UI responsiveness |
| HTTP/REST & WebSocket gateway connections | **Rust Core** | Connection pooling, TLS enforcement, background reconnect |
| Token refresh & OS Keyring storage | **Rust Core** | Refresh tokens never enter WebView JS memory |
| Local message/channel SQLite cache & outbox | **Rust Core** | Fast offline startup, survives webview resets |
| Global Push-to-Talk (PTT) & Mute hotkeys | **Rust Core** | `tauri-plugin-global-shortcut` works when unfocused |
| Media routing policy evaluation | **Rust Core** | Enforces server/participant thresholds before media start |
| Native Rust Media Engine (`MediaEngine` trait) | **Rust Core** | Cross-platform audio (`cpal`, `sonora`/`nnnoiseless`), WebRTC (`livekit-webrtc`/`str0m`), and native screen/camera capture |

---

## 3. Server Modular Monolith (`vox-server`)

`vox-server` is a single Rust binary (`Axum 0.8` + `Tokio`) organized into strict internal domain modules with clear trait/service boundaries:
- `config` — Typed environment & secret loading, validation on startup.
- `db` — `sqlx` PostgreSQL pool, migrations, transaction helpers.
- `auth` — Registration, email verification codes, Argon2id hashing, Ed25519 JWTs, rotating refresh sessions, password recovery.
- `users` — Profiles, avatars, custom status, user preferences.
- `communities` — Communities, memberships, roles, 64-bit RBAC bitmask & channel overwrites, invites.
- `channels` — Text & voice channels, ordering, categories.
- `messages` — Channel & DM persistence, UUIDv7 cursor pagination, idempotency deduplication, edits, deletes, replies, reactions.
- `friends` — Friend requests, friendships, directional blocking.
- `presence` — In-memory ephemeral presence registry (`online`, `idle`, `dnd`, `offline`) and fan-out.
- `signaling` — WebSocket `/ws/v1` gateway, call invites, SDP/ICE relay, P2P-to-SFU upgrade coordination.
- `voice` — Coturn ephemeral credential generation, `livekit-api` room & JWT token orchestration.
- `files` — Multipart upload validation (magic bytes, size, MIME), randomized storage, safe download headers.
- `email` — `lettre` async SMTP dispatcher & admin SMTP test runner.
- `admin` — Server config, health checks (`/health/live`, `/health/ready`), audit log, CLI admin commands.

---

## 4. Message Synchronization & Reconnection Flow

```mermaid
sequenceDiagram
    participant UI as React UI
    participant Rust as Rust Core + SQLite
    participant Server as vox-server (WS + REST)

    UI->>Rust: send_message(channel_id, body, client_nonce)
    Rust->>Rust: Persist in local outbox (state: sending)
    Rust-->>UI: Optimistic message event
    Rust->>Server: POST /api/v1/channels/{id}/messages (Idempotency-Key: client_nonce)
    alt Network OK
        Server-->>Rust: 201 Created (server UUIDv7 id, created_at)
        Rust->>Rust: Mark synced in SQLite
        Rust-->>UI: MessageConfirmed event
        Server-->>Rust: WS MESSAGE_CREATE broadcast
    else Network Interrupted
        Rust->>Rust: Keep in outbox (state: pending_retry)
        Note over Rust,Server: WebSocket reconnects with exponential backoff
        Rust->>Server: WS RESUME (last_event_seq)
        Server-->>Rust: Replay missed events OR RESYNC_REQUIRED
        Rust->>Server: Retry outbox POST with same Idempotency-Key
        Server-->>Rust: 200/201 (deduplicated by client_nonce)
    end
```

---

## 5. First-Startup Onboarding Wizard (Resumable State Machine)

Persisted in local SQLite (`wizard_state` table) so closing the app mid-setup resumes cleanly:
1. **Welcome:** Vekko Chat branding, self-hosted privacy overview, Continue.
2. **Server Connection:** Enter server URL → `GET /api/v1/server/info` validates reachability, TLS, and API version compatibility → saves Server Profile.
3. **Account:** Create account (with email verification code entry) OR Log in OR Forgot Password.
4. **Profile Setup:** Display name, avatar, initial status.
5. **Permissions:** Clear explanation and just-in-time OS permission checks (Microphone, Notifications; Camera/Screen deferred until first use or optional test).
6. **Audio Setup:** Select input/output devices, live mic level meter, speaker test, VAD/PTT & noise suppression defaults.
7. **Completion:** Summary and transition to main Vekko Chat workspace.
