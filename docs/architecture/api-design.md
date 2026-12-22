# API & Gateway Design

> Current media architecture · See [ADR-007](decisions/ADR-007-experimental-str0m.md) and the [current behavior](../development/experimental-reliability.md). The sections below describe the earlier architecture.

> **Document Status:** Phase 11 Implemented for System, Auth, Sessions, Users & Notification Preferences, Admin SMTP, Communities, Channels, Roles, Members, Invites, Messaging, DMs, Attachments (`POST /api/v1/attachments`, `GET /api/v1/attachments/{id}`), Friends, Blocking, Presence, Coturn ICE Credentials, P2P Call Signaling, embedded str0m signaling, Camera & Screen Share.
> **Base Path:** `/api/v1` (REST JSON) and `/ws/v1` (WebSocket Gateway).

---

## 1. Conventions & Error Envelope

- **Authentication:** `Authorization: Bearer <ed25519_jwt>`
- **Pagination:** Keyset cursors (`?before=<uuidv7>&limit=50`, max 100).
- **Idempotency:** `Idempotency-Key: <uuidv4>` header on `POST .../messages`.
- **Rate-Limit Headers:** `X-RateLimit-Limit`, `X-RateLimit-Remaining`, `X-RateLimit-Reset`, `Retry-After` (on `429`).
- **Standard Error Envelope:**
```json
{
  "error": {
    "code": "RATE_LIMIT_EXCEEDED",
    "message": "Too many verification attempts. Please request a new code.",
    "details": { "retry_after_seconds": 60 },
    "request_id": "0193a2f1-..."
  }
}
```

---

## 2. REST Endpoints (`/api/v1`)

### System & Health
- `GET /health/live` — Liveness probe (`200 OK`).
- `GET /health/ready` — Readiness probe (verifies PostgreSQL connectivity).
- `GET /api/v1/server/info` — Public server metadata (server name, Vekko Chat API version, min client version, registration policy, SFU enabled, P2P allowed).

### Authentication & Sessions
- `POST /api/v1/auth/register` — Create pending user & send email verification code.
- `POST /api/v1/auth/verify-email` — Validate 6-digit code, activate account, issue tokens.
- `POST /api/v1/auth/resend-verification` — Rate-limited resend (anti-enumeration `200 OK`).
- `POST /api/v1/auth/login` — Verify Argon2id password, issue access + refresh tokens.
- `POST /api/v1/auth/refresh` — Rotate refresh token (with reuse theft detection).
- `POST /api/v1/auth/logout` — Revoke current session.
- `POST /api/v1/auth/forgot-password` — Send recovery code (anti-enumeration `200 OK`).
- `POST /api/v1/auth/reset-password` — Validate code, update password, revoke all sessions.
- `GET /api/v1/sessions` — List active devices/sessions for current user.
- `DELETE /api/v1/sessions/{id}` — Revoke specific session (`DELETE /api/v1/sessions` revokes all others).

### Users, Friends & DMs
- `GET /api/v1/users/me` / `PATCH /api/v1/users/me` — Profile, display name, avatar, custom status.
- `GET /api/v1/users/me/notification-preferences` / `PUT /api/v1/users/me/notification-preferences` — Desktop notifications, sounds, message previews, mentions-only, muted communities/channels.
- `GET /api/v1/friends` — List friends and pending incoming/outgoing requests.
- `POST /api/v1/friends/requests` — Send friend request by username.
- `POST /api/v1/friends/requests/{id}/accept` / `DELETE /api/v1/friends/requests/{id}`
- `DELETE /api/v1/friends/{user_id}` — Remove friend.
- `POST /api/v1/blocks/{user_id}` / `DELETE /api/v1/blocks/{user_id}` — Block/unblock user.
- `GET /api/v1/dms` / `POST /api/v1/dms` — List or open 1:1 / group DM thread.

### Communities, Roles, Channels & Invites
- `GET /api/v1/communities` / `POST /api/v1/communities`
- `GET /api/v1/communities/{id}` / `PATCH /api/v1/communities/{id}` / `DELETE /api/v1/communities/{id}`
- `POST /api/v1/communities/{id}/invites` / `POST /api/v1/invites/{code}/join`
- `GET /api/v1/communities/{id}/roles` / `POST /api/v1/communities/{id}/roles` / `PATCH /api/v1/roles/{id}`
- `GET /api/v1/communities/{id}/channels` / `POST /api/v1/communities/{id}/channels`
- `PATCH /api/v1/channels/{id}` / `DELETE /api/v1/channels/{id}`

### Messaging, DMs & Attachments
- `GET /api/v1/dms` / `POST /api/v1/dms` (list and open 1:1 DM threads; enforces `user_blocks`)
- `GET /api/v1/channels/{id}/messages?before=<uuid>&after=<uuid>&limit=50`
- `POST /api/v1/channels/{id}/messages` (with `Idempotency-Key` / `client_nonce`)
- `PATCH /api/v1/channels/{id}/messages/{message_id}` / `DELETE /api/v1/channels/{id}/messages/{message_id}`
- `PUT /api/v1/channels/{id}/messages/{message_id}/reactions/{emoji}` / `DELETE /api/v1/channels/{id}/messages/{message_id}/reactions/{emoji}`
- `POST /api/v1/channels/{id}/typing`
- `POST /api/v1/channels/{id}/read` (update `last_read_msg_id`) / `GET /api/v1/read-states`
- `POST /api/v1/attachments` / `GET /api/v1/attachments/{id}` (magic-byte validated uploads, RBAC & safe download headers)

### Voice, Calls & Media Orchestration
- `POST /api/v1/calls/ice-servers` — Mint ephemeral Coturn STUN/TURN credentials.
- `POST /api/v1/voice/channels/{id}/token` — Check voice permissions and register an embedded SFU participant with server-owned capabilities.
- `POST /api/v1/calls/{id}/sfu-token` — Join a group SFU room after checking call membership.

### Server Administration
- `GET /api/v1/admin/config` / `PATCH /api/v1/admin/config`
- `POST /api/v1/admin/smtp/test` — Send diagnostic test email using configured SMTP settings.

---

## 3. WebSocket Gateway (`/ws/v1`)

### Client → Server Opcodes
- `HEARTBEAT { last_seq }`
- `RESUME { session_id, last_seq }`
- `PRESENCE_UPDATE { status, custom_status }`
- `CALL_INVITE`, `CALL_ACCEPT`, `CALL_REJECT`, `CALL_OFFER`, `CALL_ANSWER`, `CALL_ICE_CANDIDATE`, `CALL_HANGUP`

### Server → Client Events
- `HELLO`, `HEARTBEAT_ACK`, `READY`, `INVALID_SESSION`
- `MESSAGE_CREATE`, `MESSAGE_UPDATE`, `MESSAGE_DELETE`, `REACTION_ADD`, `REACTION_REMOVE`, `TYPING_START`, `CHANNEL_READ_UPDATE`, `DM_CREATE`
- `PRESENCE_UPDATE`
- `FRIEND_REQUEST_CREATE`, `FRIEND_UPDATE`
- `COMMUNITY_UPDATE`, `CHANNEL_CREATE`, `CHANNEL_UPDATE`, `MEMBER_JOIN`, `MEMBER_LEAVE`, `ROLE_UPDATE`
- `CALL_INCOMING`, `CALL_ACCEPTED`, `CALL_REJECTED`, `CALL_OFFER`, `CALL_ANSWER`, `CALL_ICE_CANDIDATE`, `CALL_UPGRADE_TO_SFU`, `CALL_ENDED`
