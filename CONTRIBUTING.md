# Contributing to Vekko Chat

Thank you for helping improve **Vekko Chat**! Vekko Chat is an open-source, self-hosted-first communication platform built with Rust, Tauri v2, React 19, PostgreSQL, LiveKit, and Coturn.

If you'd like to support ongoing development, you can also back the project on Ko-fi: [https://ko-fi.com/justypixels](https://ko-fi.com/justypixels).

---

## Repositories

- **Desktop Client & Website:** [`JustyPixels/Vekko-Chat`](https://github.com/JustyPixels/Vekko-Chat)
- **Self-Hosted Server & Docker Stack:** [`JustyPixels/Vekko-Server`](https://github.com/JustyPixels/Vekko-Server)

---

## Prerequisites

- **Rust:** `1.85+` (`rustfmt` and `clippy` installed via `rustup component add rustfmt clippy`)
- **Node.js & pnpm:** Node `22+` and `pnpm 10+` (for `JustyPixels/Vekko-Chat`)
- **Docker / PostgreSQL 17:** Required to run `vox-server` integration tests (in `JustyPixels/Vekko-Server`)

---

## Development & Verification Checklist

Before opening a pull request, please ensure all checks pass cleanly:

### Desktop (`JustyPixels/Vekko-Chat`)
```bash
pnpm install
pnpm format:check
pnpm lint
pnpm typecheck
pnpm test
pnpm build:desktop:ui
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### Server (`JustyPixels/Vekko-Server`)
```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
# With PostgreSQL running and TEST_DATABASE_URL set:
cargo test --workspace
```

---

## Engineering Rules

1. **No hardcoded secrets** and **no sensitive data in logs** (passwords, verification codes, refresh tokens, JWTs, TURN/LiveKit secrets, or message contents).
2. **No `.unwrap()` or `.expect()` in production runtime/request paths** — use typed `Result` error handling.
3. **Server-authoritative security** — never trust client-side permission checks alone.
4. **Zero default telemetry** — never add analytics, crash-reporting SaaS, or mandatory cloud dependencies.

---

## Pull Request Process

1. Fork the target repository (`Vekko Chat` or `Vekko-Server`) and create a descriptive branch (`feat/...`, `fix/...`, `docs/...`).
2. Keep commits focused and well-tested.
3. Reference any related issue and summarize what was tested in your PR description.
