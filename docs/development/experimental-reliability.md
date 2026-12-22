# Experimental Vekko Chat reliability review · 0.4.5-experimental.3

## Video latency and speech indicators · experimental.3

### Low-latency forwarding

str0m 0.24.1 asks for another poll one microsecond after a paced packet. Waiting a full two-millisecond runtime tick between packets could leave a fast share many seconds behind. The room now handles up to 32 immediately due timers per drain. Ordinary pacing deadlines remain in effect. Recheck the immediate deadline convention when upgrading str0m.

If the oldest unsent packet in a video stream is over 120 ms old, the server stops adding dependent frames and requests a keyframe. It resumes after the queue recovers and an independent frame arrives. Requests are limited to one per 500 ms per affected subscription. The threshold controls admission, not total end-to-end latency. The SFU keeps forwarding audio. For speech outlines, only microphone packets count. A silent level overrides a stuck activity flag and the last speech indication expires after 350 ms. Community calls use the SFU speaker list.

### Using high-resolution screen sharing

Choose a source at its native resolution. The Windows capture path avoids upscaling. Its fallback accepts 60 FPS and JPEG encoding can use AVX2 on supported CPUs. The browser picker shares the same presets. Screen limits at 30 FPS are 2, 5, 8, 14 and 20 Mbps for 360p through 2160p, increased by 50% above 30 FPS. All are ceilings. Actual performance depends on capture, encoding, decoder capacity and both network paths.

When sending above 1080p, three consecutive slow samples with evidence of encoder pressure trigger a switch toward 1080p for that share. Restart the share to try the higher setting again. In private calls monitoring covers the first peer. Open **Video statistics** in the call stage during video to see available stream rates, dimensions, network RTT, jitter, loss, frame drops and interval averages for buffering and codec work. RTT and jitter-buffer time cannot measure complete capture-to-display delay. Missing fields depend on WebView2 support.

### Repeatable timing check

Use two clients with a shared clock on the same machine, joined via the remote SFU. Render a millisecond timestamp and high-contrast binary time strip in a moving canvas before each capture. Read the strip from the receiving video in requestVideoFrameCallback and subtract from the receiver clock modulo the strip period. Log presented frame ages separately from decoded frame counts, resolution, loss and stalls. Generate a short tone and simultaneous flash every four seconds and compare detected arrivals. Inspect first and last minutes separately. Repeat with a real application and two physical PCs before accepting a hardware performance target.

### Remote test · 2026-12-19

Two Chromium clients on a single Windows host used a remote experimental str0m server on a low-RTT path. With a synthetic 1080p30 source, 917.4 seconds between samples averaged 29.57 decoded FPS and 7.53 Mbps. The received width was 1920 in 278 of 300 samples. Across 20,314 video callback measurements, median frame age was 81 ms, p95 was 129 ms and the maximum was 4.07 s. The median of interval medians was 123 ms in the first minute and 90 ms in the last. No sustained backlog was observed. The isolated stall remains unexplained. Nearest audio and visual marker offsets had a p95 of 63 ms, with 230 detected flashes and 229 tones. The measurement includes browser scheduling and excludes physical display and speaker delays.

A 4K60 synthetic stress test overloaded the encoder and triggered the 1080p fallback. Sustained 4K60, physical application capture and performance between two Windows PCs remain unverified.

## Community calls and screen sharing · experimental.2

Token reservation can precede WebRTC setup. The SFU now defers subscriptions until it accepts the initial offer. The desktop applies signals in sequence and retries its own offer after answering a conflicting server offer.

Screen sharing targets up to 2, 5, 8 or 14 Mbps at 360p, 720p, 1080p or larger sizes. Above 30 FPS those limits increase by 50%. Both paths allow congestion control to reduce bitrate. At 30 FPS and above the browser favors motion and can reduce resolution.

Two automated Chromium clients received distinct tones through a remote str0m server with the media patch on the existing deployment. With synthetic 720p30 motion, one receiver decoded 137 frames in 5.01 seconds. In reverse with a concurrent camera, the other decoded 101 in 4.92 seconds. Simultaneous shares reached about 30 FPS each with variable resolution. A local WebRTC pair using the private sender decoded 149 frames in 5.00 seconds. These short samples exclude physical devices, the packaged WebView and sustained WAN testing.

This is a prerelease for the paired experimental branches. Use both repositories at the same version. The earlier stable workspace and its standalone server copy are separate checkouts.

The desktop uses a separate experimental application ID, OS keyring service and startup entry. Sign in again and set up your devices in this profile. Your existing stable profile remains in place.

## Findings and decisions

The experimental desktop already used browser WebRTC for small calls. Its server already had six migrations and an embedded str0m room engine. The experimental Compose stack already exposed UDP 7884. We found several differences from the earlier stable audit.

- The server could advertise group voice as unavailable while running str0m. Server metadata now recognizes the embedded backend and reports the package version.
- The desktop still shipped two SFU clients and cleared pending camera and screen tracks during the handoff. The experimental client now uses vox_str0m exclusively for group calls and carries the tracks across the handoff. A legacy LiveKit-only server needs an upgrade. The legacy adapter and external SFU configuration were retired in 0.4.6-experimental.2. Update the server and clients together.
- Small calls still use direct WebRTC. STUN and TURN help clients establish connectivity. The embedded SFU uses server-managed rooms, gateway signaling and UDP media. Previously documented native RNNoise processing has not been verified on this browser audio path.
- The release script still expected a monorepo. It now reads the sibling server checkout and verifies versions and the messaging contract before packaging. Experimental clients ignore stable release upgrades.

## Reliability behavior

1. Microphone transmission starts disabled until device settings load. PTT requires an active press, permission to publish and no mute or deafen. A newer press invalidates delayed releases. Voice device preferences persist locally.
2. SQLite scopes the outbox, notifications and message snapshots by server URL and user ID. Older unscoped rows remain in the old tables. Never replay or assign them to the next login. The app has no recovery UI for those drafts. Local data is not encrypted by this change.
3. The queue stores the original create request including the nonce, attachment IDs, reply and thread root. A retry looks it up using the current session and nonce. Transport failures can retry on connection. Rejected sends require manual retry. Attachment IDs require an earlier successful upload.
4. Only a connection failure or timeout while requesting the latest page permits offline fallback. Cached pages are labeled and do not mark messages read. Rejections invalidate that channel. Deletes evict records. A successful latest-page fetch replaces the snapshot. Offline clients cannot learn about revocation until reconnecting.
5. Community history, pins, threads, search and attachment downloads require Read Message History. Add Reactions is separate from Send Messages. Embed Links controls automatic previews for new and edited messages. Existing rows default to no preview. These controls do not provide private channel visibility.
6. A transaction inserts the message and claims its attachments. Any mismatch rolls back the whole write. Duplicate nonces are recognized before checking slowmode.
7. A full delivery queue retires its socket. Clients request replay from the last contiguous event and ignore duplicates. When replay is unavailable, the desktop refreshes read state, DMs, the active timeline, pins and open thread. Replay is in memory and bounded.

## Installation and verification

Back up PostgreSQL and attachments before upgrading. Apply the bundled migrations, including 20261218000007_message_embeds.sql. Check the public IPv4 address and UDP 7884 reachability. For the isolated stack, work in infrastructure/docker, copy .env.experimental.example to .env.experimental, replace placeholder credentials and generate independent signing and pepper secrets as directed in that file.

    docker compose --env-file .env.experimental -f docker-compose.experimental.yml config --quiet
    docker compose --env-file .env.experimental -f docker-compose.experimental.yml up -d --build

Use the paired server with the experimental desktop. The isolated stack publishes HTTPS on 8444. Select a trusted hostname and certificate for the test clients. Configure SMTP or a test mailbox separately if registration requires email. The isolated stack does not include Coturn. Test TURN separately on restrictive networks.

From the desktop checkout, run PowerShell 7 with sibling directories Vekko Chat and Vekko-Server.

    ./scripts/build-release.ps1 -SelfHostOnly
    pnpm format:check
    pnpm lint
    pnpm typecheck
    pnpm test
    pnpm build:desktop:ui

In each checkout run cargo fmt --check, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace and cargo build --workspace. Set TEST_DATABASE_URL to a disposable PostgreSQL 17 database for the server suite. Without it, database integration tests return early.

## Experimental screen share regression

Use a matched desktop and server. Each local sender gets its own send-only transceiver so adding screen audio cannot reuse an incoming voice transceiver. The SFU matches the browser track ID against the negotiated media, checks publishing capabilities and sends subscribers its own track IDs and authenticated owner metadata. Screen audio and microphone audio have independent controls.

On a private voice channel with two test accounts, verify both endpoints report vox_str0m and receive voice. Start sharing a test tab with a changing clock and a distinct tone after connecting. The receiver should classify the video as a screen share and receive a second audio track. Mute the publisher's microphone and check that the tab tone continues. Stop the share, verify both screen tracks disappear, then repeat without leaving the call. Check decoded frames and audio levels at the receiver. Leave while sharing, verify that the remaining participant loses the departed tracks, then rejoin with the same account. Check for bidirectional audio and a single remote microphone. Each publication needs a fresh track ID even when a new connection reuses a media section number.

## Release gate

The source was approved for main with the field checklist open. Before publishing a stable release, verify on separate Windows clients with real microphones and two networks.

- Restart in PTT mode, join without pressing, tap again within the release delay, mute and deafen. Verify received audio on another client.
- Upgrade a call from three to four users with camera and shared screen active. Check audio, video, speaker indicators and reconnection after packet loss.
- Queue a thread reply with an attachment, switch accounts on the same machine and reconnect. Only the original account should be able to deliver the intact reply once.
- Revoke history permission and reconnect. Check the timeline, search, pins, thread and offline fallback.
- Install the generated archive on a clean Docker host. Verify migration, registration, messaging, a call and restoration from backup.

The single-process SFU, in-memory replay, per-recipient database lookups and lack of a full hardware soak test remain constraints. The release gate stays open.
