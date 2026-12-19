# ADR-001: Tauri v2 Desktop Shell and Rust/Frontend Boundary

- **Status:** Accepted (User Approved)
- **Context:** Vekko Chat requires a cross-platform desktop client (Windows-first, future Linux/macOS) with low idle RAM/CPU, native OS integration (global Push-to-Talk hotkeys, OS keyring, notifications), and strong security boundaries.
- **Decision:** Use **Tauri v2** with deny-by-default capabilities (`src-tauri/capabilities/`). Keep networking (`reqwest`, `tokio-tungstenite`), auth/refresh token lifecycle, OS keyring (`keyring` crate), SQLite offline cache (`sqlx`), global PTT hotkeys, media routing policy, and the **Native Rust Media Engine (`MediaEngine` trait)** in **Rust**. Keep UI rendering, visual state, and media controls/video frame presentation in **TypeScript**. Use `tauri-specta` for compile-time IPC type generation.
- **Consequences:** Low binary size and memory footprint vs Electron; refresh tokens never enter JS memory; requires clear IPC contracts between Rust and TypeScript.
