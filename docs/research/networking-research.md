# Networking Research — P2P WebRTC, NAT Traversal & Self-Hosting

> **Document Status:** Phase 0 Research (Not Yet Implemented).
> **Scope:** Covers Prompt §6.3 (P2P networking) and §6.5 (Self-hosted infrastructure networking).

---

## 1. P2P Networking & WebRTC Fundamentals (§6.3)

### 1.1 Protocol Stack
WebRTC provides encrypted, low-latency peer-to-peer and client-to-SFU media transport:
- **ICE (Interactive Connectivity Establishment, RFC 8445):** Orchestrates candidate discovery (`host`, `srflx`, `relay`), connectivity checks, and path selection.
- **STUN (Session Traversal Utilities for NAT, RFC 8489):** Allows a peer behind a NAT to discover its public IP and port (`srflx` candidate). Lightweight and stateless.
- **TURN (Traversal Using Relays around NAT, RFC 8656):** Relays media packets through a publicly reachable server (`relay` candidate) when direct P2P connectivity fails (e.g., symmetric NATs, restrictive corporate/university firewalls, UDP-blocked networks).
- **DTLS-SRTP:** Mandatory end-to-end (for P2P) or hop-by-hop (for SFU) key exchange and media encryption. Self-signed ephemeral DTLS certificates are authenticated via `a=fingerprint` hashes exchanged over the authenticated signaling channel.

### 1.2 Why Direct P2P Cannot Be Assumed
In real-world residential and enterprise networks:
- **Symmetric NATs / Carrier-Grade NAT (CGNAT):** Assign a different external port per destination IP, breaking STUN hole-punching (~10–20% of peers depending on mobile/ISP networks).
- **Strict Firewalls:** Block unsolicited inbound UDP or all outbound UDP entirely.
- **Required Fallback Hierarchy:**
  1. Direct UDP (`host` or `srflx` via STUN) — lowest latency, zero relay bandwidth cost.
  2. TURN over UDP (`turn:host:3478?transport=udp`) — bypasses symmetric NATs.
  3. TURN over TCP (`turn:host:3478?transport=tcp`) or **TURNS over TLS on port 443/5349** (`turns:host:5349?transport=tcp`) — bypasses UDP-blocking firewalls.
  4. For SFU calls (LiveKit), **ICE/TCP on port 7881** provides an additional non-UDP fallback.

### 1.3 Network Switching, VPNs & Dual-Stack IPv4/IPv6
- **Network Switching (Wi-Fi ↔ Ethernet / VPN connect):** Causes local interface/IP changes and drops active UDP bindings. Vekko Chat must detect ICE `disconnected` / `failed` states and trigger an **ICE Restart** (`pc.restartIce()` + new SDP offer/answer over WebSocket signaling) rather than forcing the user to hang up and rejoin.
- **VPN Compatibility:** Split-tunnel and full-tunnel VPNs alter routing tables and MTU. ICE gathers candidates across interfaces; if VPN UDP is blocked or unstable, TURN-over-TLS (`5349/tcp`) ensures call continuity.
- **IPv4 and IPv6:** Dual-stack hosts gather both IPv4 and IPv6 ICE candidates. Self-hosted servers should bind both when available, while Coturn/LiveKit must not fail if a VPS only has IPv4.

### 1.4 Privacy Implications of P2P Networking (IP Exposure)
**Critical Finding:** Standard WebRTC P2P (`iceTransportPolicy: "all"`) inherently reveals each peer's public IP address (`srflx` candidate) to the remote peer during ICE connectivity checks.
- **Local IP Mitigation (RFC 8828 & mDNS):** Modern Chromium/WebView2 obfuscates local LAN IPs (`192.168.x.x`) using `.local` mDNS hostnames, preventing internal LAN topology leaks.
- **Public IP Exposure:** Cannot be hidden in direct P2P. Therefore:
  1. Direct P2P is restricted to **trusted contexts** (1:1 Private DMs and 2–3 person small group DMs) and **explicitly disclosed** in UI/privacy settings.
  2. Users who want IP privacy even in 1:1 calls can enable **"Hide IP Address in Calls"** (sets `iceTransportPolicy: "relay"` via TURN, or forces SFU routing).
  3. **Community Voice Channels** route through the **LiveKit SFU by default**, ensuring community members never learn each other's IP addresses.

---

## 2. Protocol Selection per Subsystem (§27)

| Subsystem | Protocol | Rationale |
| :--- | :--- | :--- |
| **Auth, CRUD, History, Admin** | HTTPS REST (`/api/v1/*`, JSON) | Cacheable, standard status codes, easy rate-limiting, clean idempotency headers |
| **Real-time Events, Presence, Signaling** | WebSocket over TLS (`/ws/v1`, JSON frames) | Full-duplex low-latency push for messages, typing, presence, and SDP/ICE exchange |
| **Media (Audio, Video, Screen)** | WebRTC (RTP/RTCP over DTLS-SRTP) | Sub-100ms UDP media transport, congestion control (GCC), FEC/NACK |
| **File Uploads / Downloads** | HTTPS Multipart / Streaming | Progress tracking, range requests, strict size/MIME validation |

---

## 3. Self-Hosted Infrastructure Networking (§6.5)

### 3.1 Deployment Environments
Vekko Chat targets single-VPS Linux hosts (Ubuntu/Debian), dedicated servers, and homelabs using **Docker Compose** as the primary distribution format, with a documented bare-metal `systemd` option.

### 3.2 Reverse Proxy & TLS
- **Caddy (Recommended Default):** Automatic Let's Encrypt / ZeroSSL TLS certificate provisioning and renewal, native HTTP/2 and WebSocket (`wss://`) proxying, minimal configuration (`Caddyfile`), and zero manual certbot cron scripts.
- **Nginx / Traefik:** Supported as documented alternatives for administrators with existing reverse-proxy stacks (must forward `Upgrade` / `Connection` headers for `/ws/v1` and disable proxy buffering for uploads).

### 3.3 Coturn vs LiveKit Port & Credential Architecture
**Verified Research Finding:** LiveKit includes an embedded TURN server, **but** its authentication is tightly coupled to LiveKit room tokens and signaling — it **cannot** act as a generic standalone TURN server for 1:1 P2P WebRTC calls.
- **Solution:** Deploy **Coturn** as the dedicated STUN/TURN/TURNS server on ports `3478` (UDP/TCP) and `5349` (TLS), configured with `use-auth-secret` and `static-auth-secret` (TURN REST API). `vox-server` mints ephemeral HMAC-SHA1 credentials (`<expiry_unix>:<user_id>`, TTL e.g. 1 hour) for P2P calls.
- LiveKit runs with its own ICE/UDP port (`7882/udp` single-port strategy, or `50000-60000/udp`) and ICE/TCP fallback (`7881/tcp`), with LiveKit's built-in TURN disabled or pointed to Coturn so ports `3478`/`5349` do not conflict.

### 3.4 Firewall, Backups & Monitoring
- **Firewall (UFW / Cloud Security Groups):** Only `80/tcp`, `443/tcp`, `7881/tcp`, `7882/udp`, `3478/udp+tcp`, `5349/tcp`, and Coturn's relay UDP range (e.g., `49152-65535/udp` or constrained range like `50000-52000/udp` on small VPSs) need to be public. PostgreSQL (`5432`) and `vox-server` (`8080`) remain internal to the Docker network.
- **Health Checks:** `GET /health/live` (process alive) and `GET /health/ready` (PostgreSQL + LiveKit API reachable).
- **Backups:** Automated `pg_dump --format=custom` + uploaded attachments volume snapshot + `.env` / secrets backup.
