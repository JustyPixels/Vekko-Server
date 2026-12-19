# Troubleshooting Guide (v0.1.0)

---

## 1. TLS / Caddy Fails to Issue Certificate
- **Symptom:** `https://vekko.example.com` fails TLS handshake or Caddy logs ACME timeout.
- **Fix:** Confirm DNS `A`/`AAAA` records point to the server IP and TCP ports `80` and `443` are open in both the OS firewall (`ufw`) and cloud provider security group.

## 2. WebSocket Gateway (`/ws/v1`) Disconnects Immediately
- **Symptom:** Desktop client stays on `reconnecting` or shows `disconnected`.
- **Fix:** Ensure your reverse proxy forwards `Upgrade` and `Connection` headers (Caddy handles this automatically) and has no aggressive 30-second idle proxy timeout without heartbeat forwarding. Vekko Chat sends gateway heartbeats every `30s` with a `75s` server idle read timeout.

## 3. Emails / Verification Codes Not Arriving
- **Symptom:** Registration succeeds but no 6-digit email arrives.
- **Fix:**
  - Check `docker compose logs vox-server` for `lettre` SMTP errors.
  - Verify `VOX_SMTP_PORT` matches `VOX_SMTP_ENCRYPTION` (`587` = `starttls`, `465` = `tls`).
  - Test delivery as a server admin via `POST /api/v1/admin/smtp/test`.

## 4. Voice Call Connects Signalling but Has No Audio
- **Symptom:** Call shows `Connected` in UI, but peers cannot hear each other.
- **Fix:**
  - Verify Coturn UDP/TCP `3478` and media relay ports (`50000-52000/udp`) are reachable from the internet.
  - Confirm `VOX_TURN_STATIC_SECRET` matches Coturn's `--static-auth-secret`.
  - For Community Voice / 4+ calls, verify LiveKit UDP `7882` and TCP `7881` are open and `VOX_LIVEKIT_URL` is reachable via `wss://vekko.example.com/livekit`.
  - On Windows desktop, run **Start Mic Loopback Test** under `Settings -> Voice & Video` to confirm the correct input/output devices are selected.

## 5. Desktop Camera or Screen Share Blocked
- **Symptom:** Camera preview or screen share button fails to capture.
- **Fix:**
  - **Windows:** Check `Settings -> Privacy & security -> Camera` and allow desktop apps to access the camera.
  - **Channel RBAC:** Confirm your role has `USE_CAMERA` and `SHARE_SCREEN` permissions in the target community voice channel.

## 6. Inspecting Desktop & Server Logs
- **Desktop Logs:** Open `Settings -> Diagnostics` in Vekko Chat to view the exact local log directory path (`%LOCALAPPDATA%\org.voxchat.desktop\logs` on Windows).
- **Server Logs:** Run `docker compose logs -f vox-server` (JSON-formatted via `tracing`, with secrets and message bodies redacted).
