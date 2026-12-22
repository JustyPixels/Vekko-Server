# Moving to embedded str0m

This change affects both the desktop and Vekko Server. Use matching builds. Direct WebRTC and STUN/TURN remain available for small calls. Community channels and calls routed to the SFU use the Rust media engine and the authenticated gateway. The external SFU, token issuer, reverse-proxy route and service profile have been removed. Older clients cannot be relied upon for group voice after cutover.

## Before upgrading

1. Let users finish calls. Send queued messages before updating. Legacy local outbox rows have no reliable owner and remain untouched in SQLite. The new client never sends them automatically.
2. Back up PostgreSQL, attachment storage, configuration and signing keys. Record the current Compose project name, image digests, database migrations, and client versions. Verify restoration on a separate instance.
3. Stage a matching server and desktop together. Preserve existing volumes and secrets. Review the new Compose file alongside any generated override. Running setup directly in an existing deployment can replace settings. Generate in an empty directory and merge intentionally.
4. Set VOX_SFU_BACKEND=vox_str0m. Remove obsolete external SFU secrets from active configuration. Set VOX_SFU_PUBLIC_IP to a reachable IPv4 address if DNS points to a proxy. Use the same UDP port for the host, container and advertised ICE candidate. The default VOX_SFU_UDP_PORT is 7884. If a second instance already owns 7884, choose another unused port, such as 7894, and forward it separately. An HTTPS tunnel alone cannot relay UDP.
5. Check database migration 20261218000007 for the message embed flag. The application runs pending migrations at startup. Verify registration, login, direct calls, group audio, screen and camera from a second network. An HTTP readiness response cannot validate media.

## Rollback

Stop new writes and preserve a copy of the post-change data. Restore the previous server image, matching Compose files, client and settings. Restore the corresponding database and attachment backup if the earlier binary rejects the migration. Restoring a snapshot can lose newer writes. Keep the previous deployment recoverable until the upgrade is accepted.
