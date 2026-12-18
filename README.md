> **Experimental 0.4.5-experimental.1** · Pair both experimental branches. Group calls require the embedded str0m server. See the [reliability review and setup guide](docs/development/experimental-reliability.md). Release links below refer to stable builds.

<div align="center">
  <img src="docs/assets/vox-logo.svg" alt="Vox Server Logo" width="96" height="96" />
  <h1>Vox Server</h1>
  <p><strong>Self-hosted modular Rust backend for Vox (Axum, PostgreSQL 17, embedded str0m SFU, Coturn, Caddy).</strong></p>
  <p>
    <a href="https://justypixels.github.io/Vox/"><img src="https://img.shields.io/badge/Website-justypixels.github.io%2FVox-494cd1?style=for-the-badge" alt="Website" /></a>
    <a href="https://github.com/JustyPixels/Vox"><img src="https://img.shields.io/badge/Desktop_Client-JustyPixels%2FVox-0f172a?style=for-the-badge&logo=github" alt="Vox Desktop" /></a>
    <a href="https://github.com/JustyPixels/Vox-Server/releases/tag/v0.4.0"><img src="https://img.shields.io/badge/Release-v0.4.0-494cd1?style=for-the-badge" alt="Release v0.4.0" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-494cd1?style=for-the-badge" alt="MIT License" /></a>
    <a href="https://ko-fi.com/justypixels"><img src="https://img.shields.io/badge/Support-Ko--fi-ff5e5b?style=for-the-badge&logo=ko-fi&logoColor=white" alt="Support on Ko-fi" /></a>
  </p>
</div>

<hr />

## 1-Command Automated Setup Wizard (Linux &amp; Windows)

Choose from **5 built-in deployment modes** — generates strong secrets, `.env`, `docker-compose.generated.yml`, `Caddyfile.generated`, and `livekit.generated.yaml` automatically:

1. **Standard Public VPS** (Ports `80` &amp; `443` open, automatic Let's Encrypt HTTPS)
2. **Custom HTTPS Port + DNS-01** (ISP blocks `80`/`443` — e.g. port `8443` + Cloudflare/DuckDNS/Porkbun/Route53)
3. **Cloudflare Tunnel (`cloudflared`)** (Zero inbound HTTP ports / behind CGNAT)
4. **Tailscale Private Server** (`*.ts.net` HTTPS, zero router port forwarding)
5. **Local Testing / Dev** (`http://127.0.0.1:8080` + built-in Mailpit inbox at `127.0.0.1:8025`)

### Linux / macOS
```bash
git clone --branch experimental https://github.com/JustyPixels/Vox-Server.git
cd Vox-Server/infrastructure/docker
chmod +x setup.sh && ./setup.sh
```

### Windows (PowerShell or Command Prompt)
```powershell
git clone --branch experimental https://github.com/JustyPixels/Vox-Server.git
cd Vox-Server\infrastructure\docker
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
  <p>Need the Windows desktop client? Head to <a href="https://github.com/JustyPixels/Vox"><strong>JustyPixels/Vox</strong></a>.</p>
  <a href="https://ko-fi.com/justypixels">
    <img src="https://img.shields.io/badge/Support_on-Ko--fi-ff5e5b?style=for-the-badge&logo=ko-fi&logoColor=white" alt="Support on Ko-fi" />
  </a>
</div>