# Vekko Chat User Guide (v0.1.0)

Welcome to **Vekko Chat** — a fast, private, self-hosted-first desktop communication app built with Rust, Tauri v2, and React 19.

---

## 1. Installing Vekko Chat on Windows

Download either release artifact from [GitHub Releases](https://github.com/JustyPixels/Vekko-Chat/releases/tag/v0.1.0):

- **Windows Installer (`Vekko-Chat_0.1.0_x64-setup.exe`):** Standard Windows NSIS installer with Start Menu shortcut and clean uninstaller.
- **Portable Archive (`Vekko-Chat_0.1.0_x64-portable.zip`):** Extract anywhere and run `vekko-chat.exe` directly — no installation required.

### Verifying Your Download (SHA-256)
In PowerShell:
```powershell
Get-FileHash .\Vekko-Chat_0.1.0_x64-setup.exe -Algorithm SHA256
```
Compare the output against `SHA256SUMS.txt` from the release page.

---

## 2. First-Startup Onboarding Wizard

When you first open Vekko Chat, a 7-step resumable wizard guides you through setup:

1. **Welcome:** Overview of Vekko Chat's self-hosted architecture.
2. **Connect to a Vekko Server:** Enter your community's server URL (e.g., `https://vekko.example.com`; `http://127.0.0.1:8080` is permitted for local testing).
3. **Create Account or Sign In:** Register with email, username, and password, then verify your 6-digit email code (or sign in with an existing account).
4. **Profile Setup:** Set your display name and optional custom status.
5. **Permissions & Privacy:** Review notification, microphone, and camera defaults.
6. **Audio Device Check:** Select your input/output devices, VAD or Push-to-Talk mode, and test microphone loopback.
7. **Launch:** Enter the main Vekko Chat workspace. Your refresh token stays securely inside the **Windows Credential Manager** (OS Keyring).

---

## 3. Communities, Text Channels & Attachments

- **Server Rail (left):** Switch between **Home** (Friends, Notifications, DMs) and your joined Communities, or click **+** to create or join a community via an 8-character invite code.
- **Messaging:** Send messages, reply to specific messages, edit or delete your own messages, and toggle emoji reactions.
- **Safe Links & Code:** Inline `` `code` `` spans and `https://`, `http://`, and `mailto:` links render safely.
- **Attachments:** Click the paperclip icon or drag-and-drop files into the message composer. Supported images preview inline; other validated files show a download card that saves directly to your Downloads folder.

---

## 4. Voice Calls, Video & Screen Sharing

Vekko Chat uses a **call-level hybrid media architecture**:

- **1:1 & 2–3 Person Calls (P2P):** Powered by the Native Rust Media Engine (`cpal` + WebRTC + Opus + Coturn ICE/TURN).
- **4+ Calls, Community Voice Channels, `Prefer SFU`, or 3-Party Screen Share:** Automatically routed through your server's **LiveKit SFU**.
- **Camera & Screen Sharing:** Use the Voice Dock controls to toggle your microphone, deafen, camera, or screen/window share (with optional system audio). When sharing your screen, a prominent `"You are sharing your screen"` banner with a **Stop Sharing** button appears.
- **Voice & Video Settings (`Settings -> Voice & Video`):**
  - Choose `Automatic`, `Prefer P2P (≤3)`, or `Prefer SFU (Hide IP)`.
  - Enable **Hide IP in P2P Calls** to force Coturn TURN relay-only mode.
  - Test your camera preview, configure `480p30` / `720p30` / `1080p30` / `1080p60` presets, and toggle Adaptive Simulcast.

---

## 5. Notifications, Mute & Do Not Disturb

- **Presence & DND:** Click your user card in the bottom-left dock to set `Online`, `Idle`, `Do Not Disturb` (suppresses OS notification popups and chimes), or `Invisible`.
- **Mute Communities & Channels:** Mute an entire community from its header dropdown or mute individual text channels from the sidebar.
- **Notification Preferences (`Settings -> Notifications`):** Toggle native OS notifications, notification chimes, **Show Private Message Previews** (redacts message text on lockscreens/popups), and **Mentions Only in Community Channels**.

---

## Support Vekko Chat

Vekko Chat is 100% free, open-source (MIT), and telemetry-free. If Vekko Chat helps your community, consider supporting development on Ko-fi: [https://ko-fi.com/justypixels](https://ko-fi.com/justypixels).
