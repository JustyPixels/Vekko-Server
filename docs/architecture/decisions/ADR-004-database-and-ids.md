# ADR-004: PostgreSQL 17 Server Database and UUIDv7 Identifiers

- **Status:** Accepted (User Approved)
- **Context:** Vekko Chat requires reliable concurrent message persistence, relational RBAC/membership queries, compile-time checked SQL in Rust, and fast infinite-scroll history pagination.
- **Decision:** Use **PostgreSQL 17** via **`sqlx` 0.8** (with `sqlx migrate`) as the server database, and **UUIDv7 (RFC 9562)** for primary keys. Reserve **SQLite (WAL mode)** for the desktop client's local offline cache.
- **Alternatives Considered:** Supporting both PostgreSQL and SQLite on the server (doubles migration/SQL dialect testing burden); Snowflake IDs (8 bytes smaller, but require cluster node-ID coordination).
- **Consequences:** Native `UUID`, `TIMESTAMPTZ`, `JSONB`, MVCC concurrency, and $O(\log N)$ keyset pagination (`WHERE channel_id = $1 AND id < $2 ORDER BY id DESC LIMIT $3`). Self-hosters run Postgres cleanly inside the provided Docker Compose stack.
