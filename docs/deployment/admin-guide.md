# Vekko Server Administrator Guide (v0.1.0)

This guide covers deploying and operating a self-hosted **Vekko Server** stack (`vekko-server`, PostgreSQL 17, embedded str0m SFU, Coturn STUN/TURN, and Caddy TLS reverse proxy) on a Linux VPS.

---

## 1. Prerequisites & VPS Sizing

- **Small–Medium Community (up to ~100 concurrent users):** 2 vCPU, 4 GB RAM, 25+ GB SSD, Ubuntu 24.04 LTS or Debian 12.
- **Software:** Docker Engine 26+ with Docker Compose v2 (`docker compose version`), `openssl`, and a domain name (e.g., `vekko.example.com`) with an `A` / `AAAA` DNS record pointing to your server's public IP.

---

## 2. Firewall Ports

Open these ports on your VPS firewall (`ufw` / cloud security group):

| Port | Protocol | Service | Purpose |
| :--- | :--- | :--- | :--- |
| `80`, `443` | TCP | Caddy | Let's Encrypt ACME + HTTPS API + WSS `/ws/v1` |
| `3478` | UDP + TCP | Coturn | STUN & TURN relay |
| `5349` | TCP | Coturn | TURNS (TURN-over-TLS) |
| `7884` | UDP | Vekko Server | Embedded str0m media |
| `50000-52000` | UDP | Coturn | Dynamic TURN relay media ports |

Do **not** expose `5432` (PostgreSQL), `8080` (`vekko-server`) publicly.

---

## 3. Automated 1-Command Setup Wizard (Recommended)

Both Linux and Windows include an interactive setup wizard that generates strong cryptographic secrets, writes `.env`, builds the exact `docker-compose.generated.yml` + `Caddyfile.generated` for your network, and starts the stack:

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
   openssl rand -hex 32      # Use for VOX_CODE_PEPPER, POSTGRES_PASSWORD, VOX_TURN_STATIC_SECRET
   ```
   Set VOX_SFU_PUBLIC_IP to a routable server IP behind NAT or a reverse proxy. Forward UDP 7884 directly to the server.

3. Configure SMTP in `.env` (`VOX_SMTP_HOST`, `VOX_SMTP_PORT`, `VOX_SMTP_ENCRYPTION`, `VOX_SMTP_USERNAME`, `VOX_SMTP_PASSWORD`, `VOX_SMTP_FROM_ADDRESS`) so new users receive 6-digit email verification codes.

4. Start the stack:
   ```bash
   docker compose up -d --build
   ```

5. Verify health:
   ```bash
   curl -fsS https://vekko.example.com/health/ready
   ```
   Check database readiness and verify UDP reachability separately with a call.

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
   With `VOX_AUTO_MIGRATE=true`, `vekko-server` applies any new `sqlx` migrations automatically on startup.
