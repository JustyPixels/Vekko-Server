# Self-Hosting & Deployment Architecture

> **Document Status:** Production Self-Hosting Stack Implemented (`infrastructure/docker/docker-compose.yml` with PostgreSQL 17, `vox-server`, LiveKit SFU, Coturn, Caddy, and `vox_attachments`). See [admin-guide.md](admin-guide.md), [backup-restore-guide.md](backup-restore-guide.md), and [troubleshooting-guide.md](troubleshooting-guide.md).

---

## 1. Deployment Philosophy (§7)

Vekko Chat is **100% self-hostable** with zero dependency on Vekko Chat-operated infrastructure. A single community or individual can run the complete stack on a standard Linux VPS (e.g., 2 vCPU, 4 GB RAM for small-to-medium communities) using **Docker Compose**.

---

## 2. Reference Docker Compose Topology

| Service | Image / Binary | Network Mode | Purpose |
| :--- | :--- | :--- | :--- |
| **`caddy`** | `caddy:2-alpine` | Bridge (`80`, `443`) | Automatic Let's Encrypt TLS, HTTPS reverse proxy to `vox-server`, WSS proxy to `/ws/v1` and LiveKit `/livekit` |
| **`vox-server`** | Custom Rust image | Bridge (internal `8080`) | REST API, WebSocket gateway, signaling, auth, email (`lettre`), LiveKit & Coturn orchestration |
| **`postgres`** | `postgres:17-alpine` | Bridge (internal `5432`) | Primary relational database with persistent volume |
| **`livekit`** | `livekit/livekit-server` | Host or mapped ports (`7880`, `7881`, `7882/udp`) | Single-node SFU (no Redis required); built-in TURN disabled to avoid port conflict with Coturn |
| **`coturn`** | `coturn/coturn` | `network_mode: host` (recommended) | STUN/TURN/TURNS (`3478`, `5349`) for P2P NAT traversal & relay fallback |

---

## 3. Required Firewall Ports

| Port | Protocol | Service | Purpose |
| :--- | :--- | :--- | :--- |
| `80`, `443` | TCP | Caddy | ACME TLS challenge, HTTPS API, WSS Gateway |
| `7881` | TCP | LiveKit | WebRTC ICE-over-TCP fallback |
| `7882` | UDP | LiveKit | WebRTC SFU media (single-port strategy) |
| `3478` | UDP + TCP | Coturn | STUN & TURN relay |
| `5349` | TCP | Coturn | TURNS (TURN-over-TLS for strict firewalls) |
| `50000-52000` (configurable) | UDP | Coturn | Dynamic TURN relay media ports |

*Internal ports (`5432` PostgreSQL, `8080` `vox-server`, `7880` LiveKit HTTP) are **never** exposed publicly.*

---

## 4. Secrets, SMTP, Health & Backups

- **Secrets Management:** All secrets (`VOX_JWT_ED25519_KEY`, `VOX_CODE_PEPPER`, `POSTGRES_PASSWORD`, `LIVEKIT_API_SECRET`, `COTURN_AUTH_SECRET`, `VOX_SMTP_PASSWORD`) are injected via environment variables or Docker `_FILE` secrets (`0600` file permissions). Startup fails fast with a clear error if required secrets are missing or weak.
- **SMTP Configuration:** Supports host, port, mode (`starttls` / `tls` / `none`), username, password, sender address, and sender name, verifiable via `POST /api/v1/admin/smtp/test` or `vox-server admin test-smtp`.
- **Health Checks:** `/health/live` (process up) and `/health/ready` (PostgreSQL + LiveKit reachable) wired into Docker `HEALTHCHECK`.
- **Backups:** Scheduled `pg_dump --format=custom` + attachment volume archive + encrypted secrets backup, with documented point-in-time restore steps.
- **Bare-Metal Alternative:** Documented `systemd` units for `vox-server`, `livekit-server`, `coturn`, `postgresql`, and `caddy` using `LoadCredential=` for secrets.
