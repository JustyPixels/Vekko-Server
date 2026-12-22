# Networking Architecture

> Current media architecture · See [ADR-007](decisions/ADR-007-experimental-str0m.md) and the [current behavior](../development/experimental-reliability.md). The sections below describe the earlier architecture.

> **Document Status:** Proposed / Target Architecture (Phase 0 — Not Yet Implemented).

---

## 1. Transport Layer Overview

| Channel | Protocol | Port(s) | Purpose |
| :--- | :--- | :--- | :--- |
| **Control & History API** | HTTPS (TLS 1.2/1.3) | `443/tcp` | Auth, CRUD, message history, file upload/download, ICE/SFU token minting |
| **Real-Time Gateway** | WebSocket over TLS (`wss://`) | `443/tcp` (`/ws/v1`) | Real-time message push, typing, presence, call invites, WebRTC SDP/ICE signaling |
| **SFU Media (str0m)** | WebRTC UDP | `7884/udp` by default | Embedded in the application server |
| **P2P NAT Traversal (Coturn)** | STUN / TURN / TURNS | `3478/udp+tcp`, `5349/tcp`, relay UDP range | Direct P2P hole-punching and relay fallback for 1:1 and 2–3 party calls |

---

## 2. WebSocket Gateway (`/ws/v1`)

### 2.1 Authentication & Lifecycle
1. Client opens `wss://<server>/ws/v1` with `Authorization: Bearer <access_token>` header (sent by Rust core, avoiding query-string token leakage in proxy logs).
2. Server verifies JWT signature and expiration, binds connection to `user_id` + `session_id`, and sends `HELLO` (`heartbeat_interval_ms`, `session_resume_ttl_ms`).
3. Client sends `HEARTBEAT` every `heartbeat_interval_ms` (e.g., 25s) with `last_seq`; server replies `HEARTBEAT_ACK`. Missing 2 consecutive heartbeats closes the socket as zombie.

### 2.2 Reconnection & Event Replay
- Every server-emitted event carries a monotonic `seq` integer per gateway session.
- On unexpected disconnect, Rust Core reconnects with **exponential backoff + jitter** (`1s, 2s, 4s, 8s, 16s, max 30s`).
- Client sends `RESUME { session_id, last_seq }`.
  - If within the server's bounded replay buffer, missed events are replayed in order.
  - Otherwise, server sends `INVALID_SESSION { resync_required: true }` and client fetches missed channel messages via REST keyset pagination (`after=<last_message_id>`).

---

## 3. P2P & SFU Call Signaling Flows

```mermaid
sequenceDiagram
    participant Alice as Alice (Desktop)
    participant Server as vox-server (WS + Voice API)
    participant Bob as Bob (Desktop)
    participant Coturn as Coturn STUN/TURN

    Alice->>Server: POST /api/v1/calls/ice-servers
    Server-->>Alice: STUN + Ephemeral Coturn HMAC Creds
    Alice->>Server: WS call.invite (target: Bob, mode: p2p)
    Server-->>Bob: WS call.incoming (call_id, from: Alice)
    Bob->>Server: POST /api/v1/calls/ice-servers
    Server-->>Bob: STUN + Ephemeral Coturn HMAC Creds
    Bob->>Server: WS call.accept (call_id)
    Server-->>Alice: WS call.accepted (call_id)
    Alice->>Server: WS call.offer (sdp)
    Server-->>Bob: WS call.offer (sdp)
    Bob->>Server: WS call.answer (sdp)
    Server-->>Alice: WS call.answer (sdp)
    Alice->>Server: WS call.ice_candidate
    Server-->>Bob: WS call.ice_candidate
    Note over Alice,Coturn: Direct P2P DTLS-SRTP media or Coturn relay fallback
```

### P2P-to-SFU Seamless Upgrade (When 4th Participant Joins)
1. When a fourth participant joins, the server admits participants to the embedded room and announces CALL_UPGRADE_TO_SFU.
2. Clients exchange SDP and ICE via SFU_SIGNAL on their authenticated gateway. Test handoff with active media before rollout.

---

## 4. Ephemeral Coturn Credential Minting
`vox-server` never shares static TURN passwords with clients. For each call session:
- `username = "<expiry_unix_timestamp>:<user_id>"` (e.g., `+3600s` TTL)
- `credential = Base64(HMAC-SHA1(coturn_static_auth_secret, username))`
- Coturn validates the signature statelessly without database lookups.
