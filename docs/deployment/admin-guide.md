# Vekko Server Administrator Guide (v0.1.0)

This guide covers deploying and operating a self-hosted **Vekko Server** stack (`vox-server`, PostgreSQL 17, LiveKit SFU, Coturn STUN/TURN, and Caddy TLS reverse proxy) on a Linux VPS.

---

## 1. Prerequisites & VPS Sizing

- **Small–Medium Community (up to ~100 concurrent users):** 2 vCPU, 4 GB RAM, 25+ GB SSD, Ubuntu 24.04 LTS or Debian 12.
- **Software:** Docker Engine 26+ with Docker Compose v2 (`docker compose version`), `openssl`, and a domain name (e.g., `vekko.example.com`) with an `A` / `AAAA` DNS record pointing to your server's public IP.

---

## 2. Firewall Ports

Open these ports on your VPS firewall (`ufw` / cloud security group):

| Port | Protocol | Service | Purpose |
| :--- | :--- | :--- | :--- |
| `80`, `443` | TCP | Caddy | Let's Encrypt ACME + HTTPS API + WSS `/ws/v1` + `/livekit` |
| `3478` | UDP + TCP | Coturn | STUN & TURN relay |
| `5349` | TCP | Coturn | TURNS (TURN-over-TLS) |
| `7881` | TCP | LiveKit | WebRTC ICE-over-TCP fallback |
| `7882` | UDP | LiveKit | WebRTC SFU media |
| `50000-52000` | UDP | Coturn | Dynamic TURN relay media ports |

Do **not** expose `5432` (PostgreSQL), `8080` (`vox-server`), or `7880` (LiveKit HTTP) publicly.

---

## 3. Automated 1-Command Setup Wizard (Recommended)

Both Linux and Windows include an interactive setup wizard that generates strong cryptographic secrets, writes `.env`, builds the exact `docker-compose.generated.yml` + `Caddyfile.generated` + `livekit.generated.yaml` for your network, and starts the stack:

- **Mode 1 — Standard Public VPS:** Ports `80` & `443` open with automatic Let's Encrypt HTTPS.
- **Mode 2 — Custom HTTPS Port + DNS-01:** ISP blocks `80`/`443` (e.g., port `8443` + Cloudflare/DuckDNS/Porkbun/Route53 DNS token).
- **Mode 3 — Cloudflare Tunnel (`cloudflared`):** Zero inbound HTTP ports or CGNAT.
- **Mode 4 — Tailscale Private Server:** `*.ts.net` HTTPS with zero router port forwarding.
- **Mode 5 — Local Testing / Dev:** `http://127.0.0.1:8080` + built-in Mailpit web inbox (`127.0.0.1:8025`) with zero domain or SMTP required.

### Linux / macOS
```bash
git clone https://github.com/JustyPixels/Vekko-Server.git
cd Vekko-Server/infrastructure/docker
chmod +x setup.sh && ./setup.sh
```

### Windows (PowerShell or Command Prompt)
```powershell
git clone https://github.com/JustyPixels/Vekko-Server.git
cd Vekko-Server\infrastructure\docker
.\setup.ps1
# Or double-click / run from CMD:
setup.cmd
```

---

## 4. Manual Quick Deployment with Docker Compose

1. Clone or unpack the release bundle from [`JustyPixels/Vekko-Server`](https://github.com/JustyPixels/Vekko-Server):
   ```bash
   git clone https://github.com/JustyPixels/Vekko-Server.git
   cd Vekko-Server/infrastructure/docker
   cp .env.example .env
   chmod 600 .env
   ```

2. Generate strong secrets and populate `.env`:
   ```bash
   openssl rand -base64 32   # Use for VOX_JWT_ED25519_SEED
   openssl rand -hex 32      # Use for VOX_CODE_PEPPER, POSTGRES_PASSWORD, VOX_TURN_STATIC_SECRET, VOX_LIVEKIT_API_SECRET
   ```
   Update `infrastructure/docker/livekit/livekit.yaml` so its `keys:` entry matches `VOX_LIVEKIT_API_KEY` and `VOX_LIVEKIT_API_SECRET`.

3. Configure SMTP in `.env` (`VOX_SMTP_HOST`, `VOX_SMTP_PORT`, `VOX_SMTP_ENCRYPTION`, `VOX_SMTP_USERNAME`, `VOX_SMTP_PASSWORD`, `VOX_SMTP_FROM_ADDRESS`) so new users receive 6-digit email verification codes.

4. Start the stack:
   ```bash
   docker compose up -d --build
   ```

5. Verify health:
   ```bash
   curl -fsS https://vekko.example.com/health/ready
   ```
   You should see `status: "ok"` with `database` and `livekit` checks passing.

---

## 4. Upgrading Vekko Server

1. Back up PostgreSQL and attachments (see [backup-restore-guide.md](backup-restore-guide.md)).
2. Pull the latest release tag:
   ```bash
   git fetch --tags
   git checkout v0.1.0
   cd infrastructure/docker
   docker compose up -d --build
   ```
   With `VOX_AUTO_MIGRATE=true`, `vox-server` applies any new `sqlx` migrations automatically on startup.
