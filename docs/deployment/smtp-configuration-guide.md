# Vekko Chat SMTP Configuration Guide (Phase 4)

> **Status:** Implemented in `vekko-server` (`server/src/email/mod.rs` using `lettre` 0.11).

---

## 1. Environment Variables & Secret Files

Never commit SMTP passwords to version control. Use `.env` (`chmod 600`) or Docker/systemd secret files (`VOX_SMTP_PASSWORD_FILE`).

| Variable | Default | Description |
| :--- | :--- | :--- |
| `VOX_SMTP_HOST` | *(unset)* | SMTP relay hostname (e.g., `smtp.example.com`) |
| `VOX_SMTP_PORT` | `587` | SMTP port (`587` STARTTLS, `465` implicit TLS, `25` unencrypted local) |
| `VOX_SMTP_ENCRYPTION` | `starttls` | `starttls`, `tls`, or `none` |
| `VOX_SMTP_USERNAME` | *(unset)* | SMTP authentication username |
| `VOX_SMTP_PASSWORD` / `VOX_SMTP_PASSWORD_FILE` | *(unset)* | SMTP password or app password (stored in `Redacted<String>`) |
| `VOX_SMTP_FROM_ADDRESS` | `noreply@localhost` | Envelope/header sender address |
| `VOX_SMTP_FROM_NAME` | `Vekko Server` | Sender display name |

---

## 2. Testing SMTP Delivery

Server administrators (`is_server_admin = true`) can verify SMTP connectivity and credentials via:

```bash
curl -X POST https://vekko.example.com/api/v1/admin/smtp/test \
  -H "Authorization: Bearer <ADMIN_JWT>" \
  -H "Content-Type: application/json" \
  -d '{"recipient_email":"admin@example.com"}'
```

Returns `200 OK` (`{ "success": true, ... }`) on success, or `503 Service Unavailable` with a sanitized error message if SMTP is unconfigured or unreachable.
