# Authentication & Email Verification Research

> **Document Status:** Phase 0 Research (Not Yet Implemented).
> **Scope:** Covers Prompt §6.6 and §10 (Account creation, email verification, passwords, sessions, recovery, SMTP).

---

## 1. Password Security & Hashing

- **Algorithm:** **Argon2id** via the Rust `argon2` crate (`0.5+`), using `SaltString::generate(&mut OsRng)`.
- **Parameters (OWASP Password Storage Cheat Sheet):**
  - OWASP minimum baseline: $m = 19\text{ MiB}$ ($19,456\text{ KiB}$), $t = 2$ iterations, $p = 1$ parallelism.
  - **Vekko Chat Default:** $m = 64\text{ MiB}$, $t = 3$, $p = 1$ (configurable by server admins down to the OWASP floor on low-RAM VPSs).
  - **Transparent Rehash-on-Login:** Stored PHC string embeds parameters; if the server's configured cost increases, `vox-server` automatically re-hashes on next successful login.
- **Password Policy (NIST SP 800-63B Aligned):**
  - Minimum 10 characters (recommend 12+), maximum 128 characters (prevents DoS on hashing).
  - Check against a compact common-password deny-list; avoid arbitrary composition rules (e.g., forcing symbols) that reduce entropy.
  - Hashing runs on `tokio::task::spawn_blocking` so CPU-bound Argon2id work never stalls the async HTTP/WebSocket runtime.

---

## 2. Email Verification Code Lifecycle (§10)

Per **NIST SP 800-63B**, email-delivered OTPs are appropriate for **account registration verification** and **account recovery**, whereas primary login MFA should later use TOTP authenticator apps or FIDO2/WebAuthn passkeys.

### 2.1 Registration & Verification Sequence
1. User submits `email`, `username`, and `password` (`POST /api/v1/auth/register`).
2. Server normalizes email (lowercase, trimmed), validates username format, hashes password with Argon2id, and creates the user with `email_verified = false` (or rejects/returns generic response if email is already verified to prevent account enumeration).
3. Server generates a **6-digit numeric code** (or 8-char alphanumeric option) using OS CSPRNG (`rand::rngs::OsRng`).
4. Server **never stores the plaintext code**: it stores `HMAC-SHA256(server_pepper, code || ":" || challenge_id)` in `email_verification_codes` with `expires_at = NOW() + 10 minutes`, `attempts = 0`, `max_attempts = 5`.
5. Any previous unused verification codes for that user/purpose are immediately invalidated.
6. Server dispatches the email asynchronously via `lettre` (with a clear 10-minute expiry notice).
7. User submits `code` (`POST /api/v1/auth/verify-email`).
8. Server verifies HMAC in constant time (`subtle::ConstantTimeEq`), checks expiration and attempt count, marks `used_at = NOW()` (single-use), sets `email_verified = true`, and issues initial session tokens.

### 2.2 Rate Limiting & Anti-Abuse
- **Verification Attempt Limit:** Max **5 wrong guesses** per code challenge → challenge is invalidated and user must request a new code.
- **Resend Cooldown:** Minimum **60 seconds** between resends per email, max **5 resends per hour**.
- **IP & Account Rate Limits:** Enforced via `tower-governor` on `/register`, `/verify-email`, `/resend-verification`, `/login`, and `/forgot-password`.
- **Anti-Enumeration:** `/forgot-password` and `/resend-verification` always return `200 OK` with a generic message regardless of whether the email exists. On `/register`, if an unverified account exists for that email, re-trigger verification cleanly; if a verified account exists, return a generic conflict or send a "someone tried to register with your email" notice depending on server privacy mode.

---

## 3. Session Management & Refresh Token Rotation

- **Access Token:** Short-lived **JWT signed with Ed25519 (`EdDSA`)** (`jsonwebtoken` or `jwt-simple` crate), **15-minute TTL**. Contains `sub` (user_id), `sid` (session_id), `iat`, `exp`, `iss` (server URL/ID). Verified statelessly on REST requests and WebSocket upgrades.
- **Refresh Token:** **256-bit CSPRNG opaque token**, **30-day rolling TTL**.
  - **Server Storage:** Only `SHA-256(refresh_token)` is stored in the `sessions` table alongside `device_name`, `user_agent`, `ip_prefix`, `created_at`, `last_used_at`, and `revoked_at`.
  - **Client Storage:** Stored exclusively in the **OS Keyring** via Rust `keyring` crate — **never** exposed to WebView `localStorage`, `sessionStorage`, or JS memory.
  - **Rotation & Reuse Detection:** Every `POST /api/v1/auth/refresh` atomically revokes the presented refresh token and issues a new one within the same `session_family_id`. If a previously rotated (already-used) refresh token is presented again, **token theft is assumed** and the server revokes the entire session family immediately.
- **Revocation:** Users can view active sessions/devices, revoke a single session, or "Log out all devices" (`UPDATE sessions SET revoked_at = NOW() WHERE user_id = $1`).

---

## 4. Password Recovery Flow
1. User requests recovery (`POST /api/v1/auth/forgot-password` with `email`).
2. Server generates a single-use HMAC-hashed recovery code (15-minute TTL, max 5 attempts) and emails it via `lettre`.
3. User submits `email`, `code`, and `new_password` (`POST /api/v1/auth/reset-password`).
4. Server validates code in constant time, updates `password_hash` (Argon2id), **revokes all active sessions** for the user, and sends a security notification email alerting the user that their password was changed.

---

## 5. SMTP Delivery & Secret Handling (`lettre`)
- **Library:** `lettre` `0.11` with `tokio1`, `smtp-transport`, `rustls-tls` (pure Rust TLS, avoids OpenSSL headaches across platforms).
- **Supported Modes:** Implicit TLS (port `465`), STARTTLS (port `587`, default), and unencrypted local relay (`25` only when explicitly enabled for localhost/LAN testing).
- **Credential Security:** SMTP password/app-password is supplied via environment variables / Docker secrets (`VOX_SMTP_PASSWORD_FILE`) or encrypted at rest with a server master key if configured via admin CLI/API — **never** stored in plaintext tracked config files.
- **Admin SMTP Test:** `POST /api/v1/admin/smtp/test` sends a diagnostic test email to an admin-specified address and returns sanitized connection/TLS/auth diagnostics without leaking credentials.
