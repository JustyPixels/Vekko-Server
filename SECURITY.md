# Security Policy

## Supported Versions

| Version | Supported |
| :--- | :--- |
| `v0.1.x` | Yes |

---

## Security Architecture & Guarantees

Vekko Chat is designed around self-hosted sovereignty and defense-in-depth:

- **Zero Telemetry:** Neither `vekko-chat` nor `vox-server` phones home or connects to Vekko Chat-operated services.
- **Credentials & Sessions:** Argon2id password hashing, HMAC-hashed 6-digit email verification codes, Ed25519 access JWTs, and rotating refresh tokens stored in the OS Keyring (`keyring` crate) rather than WebView storage.
- **Server-Authoritative RBAC:** 64-bit role bitmasks and channel overwrites enforced on every REST and WebSocket action.
- **Safe File Uploads:** Magic-byte validation (`infer`), configurable max upload size, active HTML/SVG/executable rejection, UUIDv7 disk isolation, `X-Content-Type-Options: nosniff`, and `Content-Security-Policy: sandbox`.
- **Network Privacy:** Optional `Prefer SFU` and `Hide IP in P2P Calls` (`iceTransportPolicy: "relay"` via Coturn).

See [docs/security/threat-model.md](docs/security/threat-model.md) and [docs/development/phase-12-stability-security-audit.md](docs/development/phase-12-stability-security-audit.md) for details.

---

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report security issues privately via **GitHub Security Advisories** ("Report a vulnerability" under the repository's **Security** tab). Include:
- Affected repository (`JustyPixels/Vekko-Chat` or `JustyPixels/Vekko-Server`) and version/commit
- Steps to reproduce or proof-of-concept
- Potential impact

We will acknowledge reports promptly and coordinate a fix and advisory before public disclosure.
