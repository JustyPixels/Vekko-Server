# Vekko Chat Threat Model (Phase 0)

> **Document Status:** Proposed / Target Threat Model (Phase 0 — Not Yet Implemented).

---

## 1. Protected Assets
1. **User Credentials & Secrets:** Passwords, email verification codes, Ed25519 JWT signing keys, refresh tokens, OS keyring entries.
2. **Private Communications:** Direct messages, private community messages, attachments, voice/video/screen streams.
3. **User Network Identity:** Real public & local IP addresses during P2P calls.
4. **Self-Hosted Infrastructure:** PostgreSQL database, SMTP credentials, Coturn `static-auth-secret`, server disk/bandwidth.

---

## 2. Trust Boundaries
- **TB1 (Desktop WebView ↔ Rust Core):** Untrusted rendered content (markdown, user-supplied strings) vs privileged OS/network Rust core.
- **TB2 (Client ↔ Reverse Proxy / `vox-server`):** Untrusted internet traffic vs authenticated server APIs.
- **TB3 (`vox-server` ↔ PostgreSQL / Coturn / SMTP):** Internal trusted backend network.
- **TB4 (Peer ↔ Peer in P2P Calls):** Untrusted or semi-trusted remote peer vs local network/device.

---

## 3. STRIDE Threat & Mitigation Matrix

| ID | Category | Threat Scenario | Mitigation | Target Phase |
| :--- | :--- | :--- | :--- | :--- |
| **T-01** | **Spoofing / Brute Force** | Credential stuffing or guessing 6-digit email verification codes | Argon2id (`m=64MiB, t=3, p=1`), HMAC-hashed codes, max 5 attempts/challenge, 10-min TTL, `tower-governor` IP + account rate limits, constant-time compare | Phase 4 |
| **T-02** | **Info Disclosure** | Account enumeration via register, resend, or password-reset endpoints | Generic `200 OK` responses on resend & forgot-password; uniform timing | Phase 4 |
| **T-03** | **Elevation / Theft** | Refresh token theft from local disk or WebView XSS | Refresh tokens stored in OS Keyring (`keyring` crate), never in JS; 15-min JWTs; rotating refresh tokens with reuse-detection family revocation | Phase 4 |
| **T-04** | **Tampering / IDOR** | Client edits roles, sends messages, or joins voice channels without permission | 100% server-authoritative 64-bit RBAC + channel overwrites checked on every REST/WS call; SFU capability checks bind publishing rights to authenticated room members | Phase 5, 9 |
| **T-05** | **Tampering / XSS** | Malicious markdown/link in chat executes JS and invokes Tauri commands | AST markdown parser (no raw HTML), URL scheme allowlist (`https`/`http`/`mailto`), strict CSP, Tauri v2 deny-by-default Capabilities | Phase 1, 6 |
| **T-06** | **Info Disclosure** | Peer public IP leaked during voice calls | Community channels & 4+ calls default to embedded str0m SFU; mDNS masks local LAN IPs; optional "Hide IP" forces `iceTransportPolicy: "relay"` via Coturn | Phase 8, 9 |
| **T-07** | **DoS / Abuse** | Open TURN relay abused for traffic amplification or bandwidth theft | Coturn `use-auth-secret` ephemeral HMAC-SHA1 credentials (1-hr TTL), `no-multicast-peers`, `bps-capacity` / `total-quota` limits | Phase 8 |
| **T-08** | **Tampering / Malware** | Malicious HTML/SVG/executable upload or path traversal | Magic-byte validation (`infer`), size limits, UUIDv7 storage keys, `Content-Disposition: attachment`, `X-Content-Type-Options: nosniff`, `CSP: sandbox` | Phase 11 |
| **T-09** | **Info Disclosure** | Secrets or private messages leaked in server/client logs | `tracing` field redaction, `#[serde(skip_serializing)]`, custom `Debug` impls on secret wrappers, no message body logging | Phase 1, 3 |
| **T-10** | **Admin / Config** | Plaintext SMTP or DB passwords committed or leaked on host | Env vars / Docker secrets (`*_FILE`), `0600` permissions, admin SMTP test never echoes credentials | Phase 3, 4 |
