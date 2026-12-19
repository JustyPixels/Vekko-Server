# Backup & Restore Guide (v0.1.0)

Protect your community's data by backing up three components:
1. **PostgreSQL 17 database** (`vox_pgdata`)
2. **Uploaded attachments** (`vox_attachments` at `/data/attachments`)
3. **Configuration & secrets** (`infrastructure/docker/.env` and `livekit/livekit.yaml`)

---

## 1. Creating a Consistent Backup

Run from `infrastructure/docker/`:

```bash
BACKUP_DIR="/var/backups/vox/$(date +%Y-%m-%d_%H%M%S)"
mkdir -p "$BACKUP_DIR"
chmod 700 "$BACKUP_DIR"

# 1. Dump PostgreSQL in custom compressed format
docker compose exec -T postgres pg_dump -U "${POSTGRES_USER:-vox}" -d "${POSTGRES_DB:-vox}" --format=custom > "$BACKUP_DIR/vox.dump"

# 2. Archive attachment files
docker run --rm -v docker_vox_attachments:/data:ro -v "$BACKUP_DIR":/backup alpine \
  tar -czf /backup/attachments.tar.gz -C /data .

# 3. Copy .env & LiveKit config (store encrypted off-site!)
cp .env "$BACKUP_DIR/env.backup"
cp livekit/livekit.yaml "$BACKUP_DIR/livekit.yaml"
chmod 600 "$BACKUP_DIR/env.backup"
```

> [!WARNING]
> `env.backup` contains your Ed25519 JWT seed, SMTP password, TURN secret, and database password. Encrypt backups with `age` or `gpg` before uploading to off-site object storage.

---

## 2. Restoring onto a Clean Server

1. Stop `vox-server` so no writes occur during restore:
   ```bash
   cd infrastructure/docker
   docker compose stop vox-server
   ```

2. Ensure PostgreSQL is running and clean, then restore the database dump:
   ```bash
   docker compose up -d postgres
   docker compose exec -T postgres pg_restore -U "${POSTGRES_USER:-vox}" -d "${POSTGRES_DB:-vox}" --clean --if-exists < /path/to/vox.dump
   ```

3. Restore attachments into the `vox_attachments` volume:
   ```bash
   docker run --rm -v docker_vox_attachments:/data -v /path/to/backup:/backup alpine \
     sh -c "rm -rf /data/* && tar -xzf /backup/attachments.tar.gz -C /data"
   ```

4. Start the full stack and verify readiness:
   ```bash
   docker compose up -d
   curl -fsS https://vekko.example.com/health/ready
   ```
