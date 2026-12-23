<div align="center">
  <img src="docs/assets/vekko-logo.svg" alt="Vekko Server Logo" width="96" height="96" />
  <h1>Vekko-Server</h1>
  <p><strong>Self-hosted modular Rust backend for Vekko Chat (Axum, PostgreSQL 17, embedded str0m SFU, Coturn, Caddy).</strong></p>
  <p>
    <a href="https://justypixels.github.io/Vekko-Chat/"><img src="https://img.shields.io/badge/Website-justypixels.github.io%2FVekko--Chat-494cd1?style=for-the-badge" alt="Website" /></a>
    <a href="https://github.com/JustyPixels/Vekko-Chat"><img src="https://img.shields.io/badge/Desktop_Client-JustyPixels%2FVekko--Chat-0f172a?style=for-the-badge&logo=github" alt="Vekko Chat" /></a>
    <a href="https://github.com/JustyPixels/Vekko-Server/releases/tag/v0.4.8"><img src="https://img.shields.io/badge/Release-v0.4.8-494cd1?style=for-the-badge" alt="Release v0.4.8" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-494cd1?style=for-the-badge" alt="MIT License" /></a>
    <a href="https://ko-fi.com/justypixels"><img src="https://img.shields.io/badge/Support-Ko--fi-ff5e5b?style=for-the-badge&logo=ko-fi&logoColor=white" alt="Support on Ko-fi" /></a>
  </p>
</div>

**Upgrade notice** — Group calls require matching str0m clients. [Read the migration and rollback steps](docs/deployment/str0m-upgrade.md) before updating.

## Embedded str0m on main

Download [Vekko Chat for Windows](https://github.com/JustyPixels/Vekko-Chat/releases/tag/v0.4.8) and [Vekko Server](https://github.com/JustyPixels/Vekko-Server/releases/tag/v0.4.8) together. Both ship from main. The old experimental branch is inactive. [Read the upgrade steps](docs/deployment/str0m-upgrade.md) before replacing a stack.

For games, choose **Open system picker** in the screen share dialog to send a browser capture track directly to WebRTC where supported. Choose an application in Vekko for Windows process audio. 1080p60 and 4K60 are targets. Actual output depends on capture support, encoding, bandwidth and receiver performance.


<hr />

## 1-Command Automated Setup Wizard (Linux &amp; Windows)

Choose from **5 built-in deployment modes** — generates strong secrets, `.env`, `docker-compose.generated.yml` and `Caddyfile.generated` automatically:

1. **Standard Public VPS** (Ports `80` &amp; `443` open, automatic Let's Encrypt HTTPS)
2. **Custom HTTPS Port + DNS-01** (ISP blocks `80`/`443` — e.g. port `8443` + Cloudflare/DuckDNS/Porkbun/Route53)
3. **Cloudflare Tunnel (`cloudflared`)** (Zero inbound HTTP ports / behind CGNAT)
4. **Tailscale Private Server** (`*.ts.net` HTTPS, zero router port forwarding)
5. **Local Testing / Dev** (`http://127.0.0.1:8080` + built-in Mailpit inbox at `127.0.0.1:8025`)

### Linux / macOS
```bash
git clone --branch main https://github.com/JustyPixels/Vekko-Server.git
cd Vekko-Server/infrastructure/docker
chmod +x setup.sh && ./setup.sh
```

### Windows (PowerShell or Command Prompt)
```powershell
git clone --branch main https://github.com/JustyPixels/Vekko-Server.git
cd Vekko-Server\infrastructure\docker
.\setup.ps1
# Or from CMD / double-click:
setup.cmd
```

## Documentation

- [Administrator Guide](docs/deployment/admin-guide.md)
- [Backup &amp; Restore Guide](docs/deployment/backup-restore-guide.md)
- [Troubleshooting Guide](docs/deployment/troubleshooting-guide.md)
- [Configuration Reference](docs/deployment/configuration-guide.md)
- [Threat Model](docs/security/threat-model.md) · [Contributing](CONTRIBUTING.md) · [Security Policy](SECURITY.md)

---

<div align="center">
  <p>Need the Windows desktop client? Head to <a href="https://github.com/JustyPixels/Vekko-Chat"><strong>JustyPixels/Vekko-Chat</strong></a>.</p>
  <a href="https://ko-fi.com/justypixels">
    <img src="https://img.shields.io/badge/Support_on-Ko--fi-ff5e5b?style=for-the-badge&logo=ko-fi&logoColor=white" alt="Support on Ko-fi" />
  </a>
</div>