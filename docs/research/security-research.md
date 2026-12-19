# Security & Privacy Research

> **Document Status:** Phase 0 Research (Not Yet Implemented).
> **Scope:** Covers Prompt §6.7, §25 (File upload security), §28 (Security requirements), §29 (Privacy philosophy), and §33 (Logging privacy).

---

## 1. Secure Local Storage on Desktop

| Option | Mechanism | Pros | Cons | Verdict |
| :--- | :--- | :--- | :--- | :--- |
| **`keyring` crate** | Windows Credential Manager, macOS Keychain, Linux Secret Service (`libsecret` / KWallet) | Zero master-password friction; OS-protected per-user vault; native security model | Requires `dbus`/keyring daemon on headless Linux (desktop targets have it) | **SELECTED for Refresh Tokens** |
| **`tauri-plugin-stronghold`** | IOTA Stronghold encrypted vault file | Cross-platform file-based; memory-hardened | Requires a user master password or storing an unlock key somewhere (chicken-and-egg problem for auto-login) | Rejected for v1 auto-login tokens |
| **`localStorage` / `tauri-plugin-store`** | Plaintext JSON / WebView storage | Simple | Accessible to any XSS in the WebView | **PROHIBITED for secrets** |

**Rule:** Refresh tokens stay in Rust (`keyring` crate). The React frontend only receives short-lived access tokens (or Rust proxies authenticated API calls directly, which is even stronger — Rust adds the `Authorization: Bearer` header on HTTP/WS requests so tokens never touch JS).

---

## 2. Transport, Application & IPC Security

- **Encryption in Transit:**
  - All server HTTP and WebSocket traffic requires TLS 1.2/1.3 (terminated by Caddy or reverse proxy).
  - Desktop client **never** disables TLS certificate validation in production (explicitly prohibited by Prompt §28). Local development (`localhost` / `127.0.0.1`) may use explicit HTTP dev mode only when compiled/flagged for local dev.
  - WebRTC media uses mandatory **DTLS-SRTP**.
- **Tauri v2 Capability & CSP Hardening:**
  - Strict Content Security Policy (`default-src 'self'`, no `unsafe-inline` scripts, `connect-src` restricted to configured Vekko Chat server origins).
  - Tauri v2 Capabilities grant only minimum required plugin permissions to the `main` window.
  - All Tauri IPC command arguments are validated in Rust before use.
- **XSS, SQLi & CSRF Prevention:**
  - **XSS:** Message markdown rendering uses a strict AST-based parser (never `dangerouslySetInnerHTML` with raw HTML) + URL scheme allowlist (`https://`, `http://`, `mailto:` only — `javascript:` and `data:` blocked).
  - **SQLi:** `sqlx` parameterized queries exclusively; zero string-interpolated SQL.
  - **CSRF:** Desktop client uses `Authorization: Bearer` headers (not ambient cookies), eliminating classic CSRF.

---

## 3. Server-Side Authorization & Rate Limiting

- **Server-Authoritative RBAC:** Every REST endpoint and WebSocket action resolves the caller's `user_id` from the verified JWT, checks community membership, computes effective 64-bit role permissions + channel overwrites, and rejects unauthorized actions with `403 Forbidden`. Frontend permission checks exist **only** to hide/disable unavailable UI controls.
- **Rate Limiting (`tower-governor`):**
  - Strict per-IP + per-account buckets on `/auth/*` endpoints (login, register, verify, password reset).
  - Sliding-window limits on message sends, friend requests, invite creations, and file uploads.
  - Returns standard `429 Too Many Requests` with `Retry-After`.

---

## 4. File Upload & Download Security (§25)

Arbitrary file uploads are a major attack vector (stored XSS, malware hosting, SSRF, disk exhaustion):
1. **Size Limits:** Configurable max upload size (e.g., 25 MiB default, enforced before buffering entire body).
2. **Magic-Byte & MIME Validation:** Inspect file header bytes (`infer` crate), not just the client-supplied `Content-Type` or filename extension. Reject dangerous active web types (`text/html`, `image/svg+xml` unless sanitized/forced download, `.exe`/`.bat` policy configurable by server admin).
3. **Storage Isolation:** Store files outside the web root using randomized UUIDv7 object keys (never user-supplied filenames on disk, preventing path traversal `../`).
4. **Safe Serving Headers:** Serve downloads with `Content-Disposition: attachment` (or `inline` only for verified raster images/video), `X-Content-Type-Options: nosniff`, and `Content-Security-Policy: sandbox` so browsers/webviews cannot execute uploaded content in the server's origin.
5. **Malware Hook:** Architecture reserves an optional async scanner hook (e.g., ClamAV `clamd` socket) for administrators who enable scanning.

---

## 5. Logging Privacy & Zero-Telemetry Policy (§29, §33)

- **Zero Default Telemetry:** Vekko Chat makes **zero** outbound connections to Vekko Chat-operated servers. No analytics, crash-reporting SaaS, or update pings occur unless explicitly configured by the user/admin (and updater URLs point to self-hosted or user-approved release mirrors).
- **Structured Log Redaction:** Custom `tracing` wrappers and `#[serde(skip_serializing)]` / `Debug` redaction on secret types guarantee that passwords, verification codes, JWTs, refresh tokens, TURN secrets, SMTP passwords, and private message bodies **never** appear in server or client logs.
- **External Dependencies Documented:** Every runtime network call made by the client (configured Vekko Chat server, configured STUN/TURN, configured LiveKit SFU, optional update check) is user-visible and documented.
