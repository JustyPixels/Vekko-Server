# Architecture Research — Rust, Tauri v2 & Communication Platforms

> **Document Status:** Phase 0 Research (Not Yet Implemented).
> **Scope:** Covers Prompt §6.1 (Rust and Tauri architecture) and §6.2 (Communication application architecture).

---

## 1. Rust & Tauri v2 Architecture (§6.1)

### 1.1 Process Model & Security Boundaries
Tauri v2 separates the desktop application into two distinct OS processes:
- **Core Process (Rust):** Runs with native OS privileges. Manages application lifecycle, window creation, system tray, native plugins, local persistence, network connections, and OS credential storage.
- **WebView Process (Frontend):** Renders HTML/CSS/TypeScript inside the host OS webview engine (`wry` abstraction):
  - **Windows:** Microsoft Edge WebView2 (Chromium-based; standard on Windows 10/11 or bootstrapped via installer).
  - **macOS:** WebKit (`WKWebView`).
  - **Linux:** WebKitGTK (`webkit2gtk`).

**Tauri v2 Capability Security Model (Verified):**
Unlike Tauri v1's global allowlists, Tauri v2 uses **deny-by-default Capabilities** (`src-tauri/capabilities/*.json`). Each capability explicitly binds specific window labels (e.g., `main`) to named permissions (e.g., `core:default`, `notification:default`, `global-shortcut:allow-register`). If a webview window is not granted a capability, IPC calls to that plugin or command fail at runtime. An optional **Isolation Pattern** can also inject a secure JavaScript middle-layer to validate/sanitize IPC payloads before they reach the Rust core.

### 1.2 Backend/Frontend Communication (IPC)
Tauri v2 provides three primary IPC primitives:
1. **Commands (`#[tauri::command]` + `invoke()`):** Typed async RPC from frontend to Rust. Suitable for user actions (login, send message, join voice channel, update settings).
2. **Events (`app_handle.emit()` / `listen()`):** Pub/sub broadcast from Rust to frontend windows. Suitable for incoming WebSocket events (new message, presence change, call state transition, connection status).
3. **Channels (`tauri::ipc::Channel`):** Ordered, high-throughput streaming from Rust to frontend without global event overhead. Suitable for streaming audio meter levels, upload/download progress, or paginated message batches.

**Type Safety:** Using `tauri-specta` (or `ts-rs`) on shared DTOs in `crates/vox-protocol` generates TypeScript bindings directly from Rust structs/enums, preventing IPC schema drift.

### 1.3 State Management & Background Tasks
- **Rust State:** Managed via `tauri::Manager::manage()` with `Arc<AppState>` wrapping Tokio async primitives (`tokio::sync::RwLock`, `mpsc` channels, `CancellationToken`).
- **Background Tasks:** Long-lived async tasks (WebSocket gateway loop, heartbeat timer, offline message retry queue, token refresh scheduler) run on Tauri's embedded Tokio runtime (`tauri::async_runtime::spawn`). They emit state updates to the UI via Tauri events and shut down cleanly on `RunEvent::ExitRequested`.

### 1.4 Official Tauri v2 Plugins Evaluated
| Plugin | Purpose in Vekko Chat | Notes |
| :--- | :--- | :--- |
| `tauri-plugin-single-instance` | Prevent duplicate desktop instances; focus existing window on relaunch / deep link | Essential for desktop UX and future `vox://` invite links |
| `tauri-plugin-notification` | Native OS desktop notifications | Requires OS permission check/request flow |
| `tauri-plugin-global-shortcut` | System-wide Push-to-Talk (PTT) and Mute/Deafen hotkeys | Works when window is unfocused/minimized |
| `tauri-plugin-updater` | Signed auto-updates via static JSON manifest or update server | Requires Ed25519 signature verification |
| `tauri-plugin-log` | Structured logging to stdout + rotating local log files | Must pair with `tracing` redaction filters |
| `tauri-plugin-store` | Lightweight JSON key-value store for non-sensitive UI preferences | Never store tokens or secrets here |
| `tauri-plugin-stronghold` vs `keyring` | Secret storage | Evaluated in [security-research.md](../research/security-research.md); `keyring` crate selected for frictionless OS credential manager integration |

### 1.5 Crash Handling, Logging & Packaging
- **Crash Handling:** Install a custom Rust `std::panic::set_hook` writing sanitized panic backtraces (no PII/tokens) to the local log directory, plus optional user-initiated diagnostic bundle export.
- **Packaging & Distribution:**
  - **Windows (Primary Tier-1):** NSIS `.exe` or WiX `.msi` installer via `tauri-bundler`, with WebView2 bootstrapper and Authenticode code signing (when release certificates are available).
  - **Linux (Tier-2):** `.AppImage`, `.deb`, `.rpm` (note `webkit2gtk-4.1` and PipeWire/GStreamer runtime dependencies).
  - **macOS (Tier-2):** `.dmg` / `.app` universal binary with hardened runtime, `Info.plist` usage descriptions (`NSMicrophoneUsageDescription`, `NSCameraUsageDescription`), and Apple notarization.

---

## 2. Communication Application Architecture (§6.2)

### 2.1 User Identity & Multi-Server Reality
Because Vekko Chat is **self-hosted-first**, there is no global Vekko Chat identity authority:
- Each Vekko Chat server instance maintains its own user namespace (`user_id` UUIDv7, unique `username` + `email` per server).
- The desktop client stores a **Server Profile** per connected Vekko Chat server (server URL, server fingerprint/version, active user ID, OS-keyring refresh token reference).
- Future federation/multi-server switching is supported cleanly by scoping local SQLite cache rows and keyring entries by `server_id`.

### 2.2 Messaging Persistence, Ordering & Synchronization
WebSockets are **ephemeral transport**, not a persistence or delivery guarantee. Reliable messaging requires:
1. **Server-Generated Monotonic IDs (UUIDv7):** Every persisted message receives a server-assigned UUIDv7 (48-bit ms timestamp + random/counter bits). Clients never dictate canonical message ordering.
2. **Client Idempotency Keys (`client_nonce` / `Idempotency-Key`):** When a user sends a message, the client generates a UUIDv4 `client_nonce`. If the network drops mid-request and the client retries, the server deduplicates by `(channel_id, author_id, client_nonce)` and returns the original persisted message instead of creating a duplicate.
3. **Keyset (Cursor) Pagination:** Fetching history uses `WHERE channel_id = $1 AND id < $2 ORDER BY id DESC LIMIT 50` instead of `OFFSET`, ensuring $O(\log N)$ index seeks even with millions of messages.
4. **Reconnection Catch-Up:** Each WebSocket session tracks a `last_event_seq` (or per-channel `last_message_id` watermarks in local SQLite). On reconnect, the client sends `RESUME`; if the server's in-memory replay window covers the gap, missed events are replayed immediately; otherwise, the server signals `RESYNC_REQUIRED` and the client fetches missed messages via REST cursor pagination.
5. **Offline Behavior:** Local SQLite (WAL mode) caches recent channels, communities, and messages so the UI opens instantaneously offline, displays cached history with a clear "Offline / Reconnecting" banner, and queues outbound messages in a local `outbox` table with explicit `sending` / `failed (retry)` states (never silently dropped).

### 2.3 Communities, Roles, Channels & Friends
- **Communities & Channels:** Hierarchical model (`Community -> Channels [text | voice]`) with `Roles` and `Channel Permission Overwrites` evaluated server-side as a 64-bit bitmask.
- **Direct Messages:** Modeled as `dm_threads` (1:1 or small group) sharing the same `messages` table or uniform message pipeline, reducing duplicated client/server logic.
- **Friend Graph:** Explicit state machine (`pending_outgoing`, `pending_incoming`, `accepted`, `blocked`). Blocking is directional and enforced server-side (blocks DMs, friend requests, call invites, and presence visibility).

### 2.4 Presence & Notifications Without Central Servers
- **Presence:** Ephemeral in-memory state on `vox-server` driven by active WebSocket connections (`online`, `idle`, `dnd`, `offline`, plus persisted `custom_status`). Fan-out is scoped only to mutual friends and active community members currently online — no central Vekko Chat presence service exists.
- **Notifications:** Server emits notification events over WebSocket for mentions, DMs, friend requests, and call invites; desktop client respects local DND, per-community/per-channel mute settings, and OS notification privacy (optionally hiding message body previews).
