# ADR-006: Authentication, Email Verification, Sessions & Secrets

- **Status:** Accepted (Phase 0 Baseline)
- **Context:** Vekko Chat requires secure self-hosted account creation with email verification, session management across devices, and zero plaintext secret exposure.
- **Decision:**
  - Hash passwords with **Argon2id** (`m = 64 MiB, t = 3, p = 1` default, OWASP floor enforced).
  - Generate CSPRNG 6-digit email verification codes stored only as **HMAC-SHA256** digests with 10-minute TTL, single-use invalidation, max 5 attempts, and rate-limited resends.
  - Issue **15-minute Ed25519 JWT access tokens** + **30-day rotating opaque SHA-256 refresh tokens** with family reuse detection.
  - Store client refresh tokens exclusively in the **OS Keyring** (`keyring` crate).
- **Consequences:** Strong resistance to credential stuffing, database leaks, token theft, and WebView XSS exfiltration.
