# Voice & Media Research — SFU, P2P Scaling, Hybrid Evaluation & Audio/Video

> **Document Status:** Phase 0 Research (Not Yet Implemented).
> **Scope:** Covers Prompt §6.4 (SFU), §17.2 (Small call P2P limits), §18 (Hybrid media evaluation), §20 (Audio DSP), §21 (Screen sharing), and §22 (Camera).

---

## 1. SFU Technology Comparison (§6.4)

| Solution | Language | License | Single-Node Self-Host | Simulcast / SVC | Rust Integration | Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **LiveKit Server** | Go | Apache 2.0 | **Yes (single binary, no Redis needed)** | Yes (Simulcast, Dynacast, Active Speaker) | Official `livekit-api` crate (room tokens & admin API) | **SELECTED** |
| **mediasoup** | Node.js + C++ | ISC | Requires custom Node signaling & room orchestration | Yes (Simulcast & SVC) | No official Rust server SDK | Rejected (high orchestration boilerplate) |
| **str0m** | Pure Rust | MIT / Apache 2.0 | Library only (Sans-I/O WebRTC state machine) | Manual implementation | Native Rust | Rejected for SFU (building SFU from scratch unjustified) |
| **webrtc-rs** | Pure Rust | MIT | Library only (`RTCPeerConnection` port) | Manual implementation | Native Rust | Rejected (heavy async overhead, slower cadence than `str0m`) |
| **Janus** | C | GPLv3 | Yes | Partial / plugin-based | REST/WS only | Rejected (GPLv3, older C plugin architecture) |

**Conclusion:** Building a custom SFU in Rust (`str0m` or `webrtc-rs`) would require implementing congestion control (GCC), simulcast layer switching, active-speaker detection, jitter buffers, and browser/webview edge-case workarounds from scratch. **LiveKit Server (Apache 2.0)** provides a battle-tested, single-node SFU without Redis, while `vox-server` retains full authorization control by minting short-lived, permission-scoped room JWTs via `livekit-api`.

---

## 2. P2P Small-Group Scaling Analysis (§17.2)

In a full-mesh P2P call with $N$ participants, each client maintains $N - 1$ peer connections and encodes/uploads $N - 1$ outbound streams:

| Participants ($N$) | Peer Connections per Client | Total Mesh Edges | Upload Bandwidth (Voice 48 kbps) | Upload Bandwidth (720p Video 1.5 Mbps + Voice) | Viability |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **2 (1:1)** | 1 | 1 | ~48 kbps | ~1.55 Mbps | **Ideal for P2P** |
| **3** | 2 | 3 | ~96 kbps | ~3.10 Mbps | **Viable for voice; borderline for video/screen** |
| **4** | 3 | 6 | ~144 kbps | ~4.65 Mbps | **Switch to SFU (Prompt §17.3 threshold)** |
| **8** | 7 | 28 | ~336 kbps | ~10.85 Mbps | **Unusable in P2P mesh; SFU mandatory** |

With an SFU, each participant uploads **1** stream (or 1 simulcast bundle) regardless of whether $N = 4$ or $N = 25$, and the SFU forwards only active/subscribed streams. This validates the prompt's **4+ participants → SFU by default** rule, with automatic upgrade from P2P to SFU when a 4th participant joins.

---

## 3. Honest Technical Evaluation of Hybrid Media (§18)

Prompt §18 asks whether a single call can simultaneously use **SFU for voice + P2P for camera + P2P for screen sharing**.

### Technical Assessment
Splitting media tracks across different topologies (SFU vs P2P) within the **same multi-party call** introduces severe engineering and UX problems:
1. **Broken Lip-Sync & A/V Synchronization:** WebRTC synchronizes audio and video using RTCP Sender Reports (NTP ↔ RTP timestamps) within a shared transport/session context. Routing voice through an SFU (one network path/RTT) and camera video over P2P (a different path/RTT) causes drift and desynchronized lip movement.
2. **Inverted Bandwidth Economics:** Voice is tiny (~32–64 kbps), whereas 1080p screen sharing is heavy (2–6 Mbps). Putting *voice* on the SFU while sending *camera/screen share* over $N-1$ P2P connections forces the broadcaster to upload $3\times$–$7\times$ the video bitrate — the exact opposite of what an SFU is meant to solve.
3. **Multiplied ICE/Firewall Failures:** A user would need both a LiveKit SFU connection *and* $N-1$ P2P `RTCPeerConnection`s with separate STUN/TURN allocations. A screen share could fail behind a firewall even though voice works.
4. **IP Address Leakage:** Sending camera/screen share over P2P exposes the user's public IP to peers even though voice was routed through the SFU.

### Recommended Alternative: Call-Level Hybrid Routing
Instead of splitting tracks within a single call, Vekko Chat uses **Call-Level Hybrid Routing**:
- **1:1 Private DM Calls:** **P2P by default** for all tracks (voice + camera + screen share) over a single `RTCPeerConnection` with STUN + Coturn TURN fallback.
- **Small Group DM Calls (2–3 participants):** **P2P mesh by default** for voice; automatically upgrades the call to **LiveKit SFU** if a 4th participant joins OR if a participant starts high-bitrate screen sharing (configurable server/client policy).
- **Large Group Calls (4+) & Community Voice Channels:** **LiveKit SFU by default** for all tracks (voice + camera + screen share).
- **User Preferences (§19):** `Automatic` (default), `Prefer P2P` (honored for ≤ 3 participants when server policy allows), `Prefer SFU` (forces SFU even for 1:1 calls for IP privacy).

---

## 4. Audio Processing & Native Audio Integration (§20)

### 4.1 Two Viable Client Media Approaches
1. **Phase 8–10 Windows-First Baseline (WebView2 WebRTC):**
   - Uses Chromium's built-in `libwebrtc` inside Windows WebView2 (`getUserMedia`, `RTCPeerConnection`, `livekit-client`).
   - Provides battle-tested **AEC3 (Acoustic Echo Cancellation)**, **NS (Noise Suppression)**, **AGC (Automatic Gain Control)**, Opus DTX/FEC, and `setSinkId()` output device selection out of the box.
   - Rust backend still owns signaling, call state machine, routing policy, and global Push-to-Talk hotkeys (`tauri-plugin-global-shortcut` → IPC command to toggle track enabled state).
2. **Pure-Rust Native Audio Pipeline (Future Cross-Platform Hardening):**
   - **`cpal`:** Cross-platform low-level audio I/O (WASAPI on Windows, CoreAudio on macOS, ALSA/PipeWire/Pulse on Linux).
   - **`sonora` / `aec3`:** Pure-Rust ports of WebRTC's AEC3, NS, and AGC2 without C++ build friction.
   - **`nnnoiseless`:** Pure-Rust RNNoise neural-network noise suppression for fans/keyboards.
   - **`audiopus` / `opus`:** Opus codec bindings.
   - **`ringbuf`:** Lock-free ring buffers bridging real-time OS audio callbacks to 10ms/20ms DSP frames.

**Architectural Decision (User Approved):** Vekko Chat will build a **Native Rust Media Engine** (`MediaEngine` trait in `vekko-chat`, using `cpal`, `sonora`/`aec3`, `nnnoiseless`, `livekit-webrtc`/`str0m`, and native OS screen/camera capture) from the start rather than relying on WebView2/WebKitGTK/WKWebView WebRTC differences. This guarantees uniform cross-platform audio DSP, Push-to-Talk, output device selection, and system audio capture.

---

## 5. Cross-Platform Screen Sharing & Camera Limitations (§21–22)

Because Tauri uses each OS's native webview rather than bundling Chromium, `getDisplayMedia()` and `getUserMedia()` behave differently across platforms:

| Capability | Windows (WebView2 / Chromium) | Linux (WebKitGTK) | macOS (WKWebView) |
| :--- | :--- | :--- | :--- |
| **Camera (`getUserMedia`)** | Full support + device selection | Supported (requires GStreamer plugins) | Supported (requires `Info.plist` + TCC prompt) |
| **Output Device (`setSinkId`)** | Full support | Partial / inconsistent | Not supported in WKWebView |
| **Screen/Window Video (`getDisplayMedia`)** | Full support (native Windows picker) | Requires `xdg-desktop-portal` + PipeWire (Wayland) | Modern macOS only; requires Screen Recording permission |
| **System / App Audio Sharing** | Supported (`systemAudio: 'include'`) | Often unsupported/incomplete in WebKitGTK | **Blocked in WKWebView**; requires native `ScreenCaptureKit` in Rust |

**Decision:** Windows is the Tier-1 initial target (full support via WebView2). Linux and macOS screen-audio capture and output device selection are explicitly documented as Tier-2 native Rust integration tasks (`ScreenCaptureKit` on macOS, `PipeWire`/`cpal` on Linux).
