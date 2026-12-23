# Repository Structure & Engineering Conventions

> **Document Status:** Phase 0 Baseline (Not Yet Implemented).

---

## 1. Proposed Repository Structure

```text
Vekko-Chat/
├── AGENTS.md
├── README.md
├── Cargo.toml                  # Rust workspace (vox-protocol, vekko-server, vekko-chat)
├── package.json                # pnpm workspace root
├── pnpm-workspace.yaml
├── docs/
│   ├── research/               # Phase 0 research findings
│   ├── architecture/           # System, networking, media, DB, API, ADRs
│   ├── security/               # Threat model & security guides
│   ├── deployment/             # Self-hosting & backup guides
│   └── development/            # Roadmap, milestones, conventions
├── crates/
│   └── vox-protocol/           # Shared Rust DTOs, RBAC bitflags, validation, errors
├── server/
│   ├── Cargo.toml
│   ├── src/                    # vekko-server modular monolith
│   ├── migrations/             # sqlx PostgreSQL migrations
│   └── tests/                  # Integration & security tests
├── apps/
│   └── desktop/
│       ├── package.json        # React 19 + TS + Vite + Tailwind v4
│       ├── src/                # UI components, stores, IMediaEngine
│       ├── src-tauri/          # Tauri v2 Rust core, capabilities, SQLite cache
│       └── tests/              # Vitest + Playwright UI tests
├── infrastructure/
│   └── docker/                 # docker-compose.yml, Caddyfile, turnserver.conf
└── scripts/                    # Dev, lint, backup, and release helper scripts
```

---

## 2. Coding & Quality Standards

### Rust (`server/`, `crates/`, `apps/desktop/src-tauri/`)
- **Formatting & Linting:** `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` must pass with zero warnings.
- **Error Handling:** Use `thiserror` for typed library/domain errors and `anyhow` only at top-level binaries/tests. Never `.unwrap()` or `.expect()` in request handlers or runtime loops.
- **Logging:** Use `tracing`. Never log secrets, tokens, passwords, verification codes, or private message contents.
- **Cross-Platform Hygiene:** Keep Windows/macOS/Linux-specific code isolated behind `#[cfg(target_os = "...")]` modules/traits.

### TypeScript & React (`apps/desktop/src/`)
- **Strict TypeScript:** `"strict": true`, no `any` escapes without justification.
- **UI Discipline:** Build reusable Vekko Chat design-system primitives (Button, Input, Modal, Tooltip, ContextMenu, Avatar, MessageCard, VoiceControls). Never ship dead buttons or unimplemented placeholders disguised as working features.
- **Accessibility:** Keyboard navigation, focus management, and WCAG-compliant contrast via Radix UI primitives.

### Testing & Definition of Done (§40)
A feature is **Done** only when:
1. Real backend & frontend integration is wired (no faked behavior).
2. Server-side authorization and input validation are enforced.
3. Unit + integration tests are written and passing.
4. Formatting, linting, typechecking, and full builds pass.
5. Documentation and `roadmap.md`/`milestones.md` reflect the actual state.

## Paired releases

After each update, publish matching Vekko Chat and Vekko Server releases from main unless the maintainer explicitly asks to skip publication. Verify the release tags, download links and SHA-256 checksums for both repositories.
