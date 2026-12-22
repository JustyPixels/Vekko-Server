# Vekko Server Configuration Guide (Phase 3 Foundation)

> **Status:** Implemented for Phase 3 (`vekko-server`, PostgreSQL 17, Docker Compose).

---

## 1. Environment Variables

Secrets may be supplied directly via `<VAR>` or from a mounted secret file via `<VAR>_FILE` (e.g., `DATABASE_URL_FILE=/run/secrets/db_url`).

| Variable | Required | Default | Description |
| :--- | :--- | :--- | :--- |
| `DATABASE_URL` / `DATABASE_URL_FILE` | **Yes** (`serve`, `migrate`) | — | PostgreSQL 17 connection URI (`postgres://user:pass@host:5432/db`) |
| `VOX_BIND_ADDR` | No | `127.0.0.1:8080` | Socket address to bind (`0.0.0.0:8080` inside Docker) |
| `VOX_SERVER_NAME` | No | `Vekko Chat Self-Hosted Server` | Public server display name returned by `/api/v1/server/info` |
| `VOX_PUBLIC_URL` | No | — | Canonical public HTTPS URL (e.g., `https://vekko.example.com`) |
| `VOX_DB_MAX_CONNECTIONS` | No | `16` | Maximum `sqlx` pool connections (`1`–`200`) |
| `VOX_DB_CONNECT_TIMEOUT_SECS` | No | `5` | Pool acquire timeout in seconds (`1`–`60`) |
| `VOX_AUTO_MIGRATE` | No | `true` | Automatically apply `sqlx` migrations on `serve` startup |
| `VOX_LOG` | No | `vekko_server=info,tower_http=info,sqlx::query=warn` | `tracing` filter directive |
| `VOX_LOG_FORMAT` | No | `pretty` | Log output format (`pretty` or `json`) |
| `VOX_CORS_ORIGINS` | No | *(empty)* | Comma-separated allowed CORS origins |

---

## 2. CLI Subcommands

- `vekko-server serve` (default) — Connects to PostgreSQL, optionally runs migrations, binds HTTP listener, and handles `Ctrl+C` graceful shutdown.
- `vekko-server migrate` — Connects to PostgreSQL, applies pending migrations in `server/migrations/`, and exits.
- `vekko-server healthcheck` — Probes `http://127.0.0.1:<port>/health/live` for container `HEALTHCHECK` without requiring `curl`.

---

## 3. Health Endpoints

- `GET /health/live` — Liveness probe (`200 OK` JSON `HealthResponse`).
- `GET /health/ready` — Readiness probe (`200 OK` when PostgreSQL `SELECT 1` succeeds; `503 Service Unavailable` with `status: "degraded"` when unavailable).
- `GET /api/v1/server/info` — Public server metadata and protocol compatibility check.

---

## 4. Local Development & Production Docker Quickstart

### Local Dev PostgreSQL 17
```powershell
docker compose -f infrastructure/docker/docker-compose.dev.yml up -d --wait postgres
$env:DATABASE_URL="postgres://vox:vox_dev_password@127.0.0.1:5432/vox_dev"
cargo run -p vekko-server -- serve
```

### Self-Hosted Production Stack
```bash
cp infrastructure/docker/.env.example infrastructure/docker/.env
chmod 600 infrastructure/docker/.env
# Edit .env with your domain and strong POSTGRES_PASSWORD
docker compose -f infrastructure/docker/docker-compose.yml --env-file infrastructure/docker/.env up -d --build
```

---

## 5. Phase 4 Authentication & SMTP Variables

See [smtp-configuration-guide.md](smtp-configuration-guide.md) for SMTP variables. Auth variables:

| Variable | Required | Default | Description |
| :--- | :--- | :--- | :--- |
| `VOX_JWT_ED25519_SEED` / `_FILE` | Recommended | Ephemeral dev key | Base64-encoded 32-byte Ed25519 signing seed |
| `VOX_CODE_PEPPER` / `_FILE` | Recommended | Dev placeholder | Secret pepper for HMAC-SHA256 verification codes |
| `VOX_ARGON2_MEMORY_KIB` | No | `65536` | Argon2id memory cost (`19456`–`1048576` KiB) |
| `VOX_ARGON2_TIME_COST` | No | `3` | Argon2id iterations (`2`–`16`) |
| `VOX_ARGON2_PARALLELISM` | No | `1` | Argon2id lanes (`1`–`8`) |
| `VOX_REGISTRATION_ENABLED` | No | `true` | Enable/disable new account registration |
