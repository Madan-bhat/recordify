# Recordify

A lightweight Medal.tv–style instant-replay app. It lives in the system tray, keeps the last N seconds of your screen
(and audio) in memory, and saves them as an MP4 when you press a global shortcut (default **⌥⇧S** / **Alt+Shift+S**).
Clips can be trimmed in a built-in editor. Capture stays local by default; optional YouTube upload uses your own Google OAuth client and can open the video in YouTube Studio for further editing.

| Platform | Capture stack | Status |
| --- | --- | --- |
| **macOS 15+** (Apple Silicon) | ScreenCaptureKit + VideoToolbox + AVFoundation (`objc2`) | Production — verified on M1 Air |
| **Windows 10 1903+** | DXGI Desktop Duplication + OpenH264 (+ WASAPI audio) | MVP — CI builds + synthetic pipeline test |
| **Linux** | OpenH264 encode + MP4 mux; portal/PipeWire capture next | MVP — CI builds + synthetic pipeline test (placeholder capture frames until portal lands) |

- **App shell:** [Tauri 2](https://tauri.app) with a React + TypeScript UI.
- **Shared logic:** `crates/recordify-core` (ring buffer, settings, mixing) and `crates/recordify-mp4` (Win/Linux mux/trim).
- **Facade:** `crates/recordify-platform` re-exports the active OS backend.

## Install

Download an installer from [Releases](../../releases), or grab the platform artifact from any CI run:

| OS | Artifact | Bundle |
| --- | --- | --- |
| macOS | `Recordify-macos` | `.dmg` (ad-hoc signed; right-click → Open the first time) |
| Windows | `Recordify-windows` | NSIS `.exe` |
| Linux | `Recordify-linux` | `.AppImage` and `.deb` |

Onboarding walks you through permissions (macOS Screen Recording + relaunch; Windows mic; Linux portal on first Start), the shortcut, and the save folder.

## Develop

Requirements: Rust (stable), Node 24. On Linux also install the Tauri WebKitGTK deps (see the CI workflow).

```sh
npm install
npx tauri dev                       # app with hot-reloading UI
npx tauri build --bundles …         # see matrix below
npm run dev                         # UI only, in a browser, against a mock backend
```

| OS | Typical bundles |
| --- | --- |
| macOS | `app,dmg` |
| Windows | `nsis` |
| Linux | `appimage,deb` |

### Tests

```sh
cargo test -p recordify-core -p recordify-mp4
cargo test -p recordify-macos      # macOS host; VideoToolbox pipeline
cargo test -p recordify-windows    # Windows host; OpenH264 → MP4 pipeline
cargo test -p recordify-linux      # Linux host; OpenH264 → MP4 pipeline
cargo run -p recordify-macos --example selftest -- --seconds 15 --buffer 10
```

### CI and releases

[`.github/workflows/build.yml`](.github/workflows/build.yml) builds on `macos-15`, `windows-latest`, and `ubuntu-22.04` for every push and PR. Each job typechecks the UI, runs the shared + platform tests, and uploads installers. Pushing a `v*` tag creates a GitHub Release with every artifact attached:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

## Architecture

```
OS capture ──► hardware/software H.264 ──► GOP ring buffer (RAM)
system + mic PCM ───────────────────────► audio ring buffer (RAM)

Hotkey ─► snapshot ─► write_clip (passthrough video + mixed audio) ─► .partial ─► .mp4
Editor ─► trim Fast (remux) or Precise (re-encode where available)
```

| Path | Responsibility |
| --- | --- |
| `crates/recordify-core` | Settings, GOP/audio buffers, mixing, shared API types (`CaptureSource`, `EncodedFrame`, …) |
| `crates/recordify-mp4` | MP4 mux + trim for `EncodedFrame` plans (Windows/Linux) |
| `crates/recordify-macos` | ScreenCaptureKit, VideoToolbox, AVFoundation |
| `crates/recordify-windows` | DXGI + OpenH264 + WASAPI |
| `crates/recordify-linux` | xdg-desktop-portal + OpenH264 |
| `crates/recordify-platform` | `cfg`-gated re-exports for `src-tauri` |
| `src-tauri` / `src` | Tray app + React UI |
| `swift/` | Original Swift app (reference) |

## Windows code signing

CI builds an NSIS installer for Windows. It is **unsigned** unless you add these repository secrets:

| Secret | Value |
| --- | --- |
| `WINDOWS_CERTIFICATE` | Base64-encoded `.pfx` (`certutil -encode cert.pfx -` / `base64 -i cert.pfx`) |
| `WINDOWS_CERTIFICATE_PASSWORD` | Export password for that `.pfx` |

Without a real OV/EV code-signing certificate, Windows SmartScreen will warn on download. Signing cannot be faked in CI. To ship a trusted installer: buy an Authenticode cert (OV/EV), export a password-protected `.pfx`, base64-encode it into `WINDOWS_CERTIFICATE`, set `WINDOWS_CERTIFICATE_PASSWORD`, and re-run the Windows CI job / tag a release.

**If Windows says it “won’t open”:** on the SmartScreen dialog choose **More info → Run anyway**. After install, look for the red Recordify icon in the system tray (taskbar overflow `^`); left-click opens the window. The installer embeds the WebView2 bootstrapper for machines that don’t already have Edge WebView2.

## YouTube upload (optional)

**For users:** Settings → **Sign in with Google** (or Editor → YouTube). Google asks for upload permission. Then pick title/visibility and upload; Recordify can open **YouTube Studio** afterward for polish. Nothing uploads until you confirm.

**For maintainers (one-time Google Cloud setup):**

1. Create a Google Cloud project and enable **YouTube Data API v3**.
2. Configure the OAuth consent screen (**External**, Testing is fine at first; add yourself as a test user).
3. Create an OAuth client of type **Desktop app**.
4. Add repo secrets `RECORDIFY_YOUTUBE_CLIENT_ID` and `RECORDIFY_YOUTUBE_CLIENT_SECRET` so CI release builds bake them in. For local `tauri dev` / `tauri build`, export the same env vars.

Tokens are stored locally as `youtube_tokens.json`. Capture still never leaves the machine until the user uploads.

**Upload extras in the app:** persistent upload queue (bulk + auto-upload), uploaded badge on clips, smarter auto titles, Shorts `#Shorts` titles, optional custom thumbnail upload, Discord reveal/share, and Google Drive upload (`drive.file` scope — sign out/in once after updating to grant it).

**Shorts / overlay:** Settings → **Capture for Shorts (9:16)** center-crops the buffer (Windows pixel crop; macOS `sourceRect`). **Avatar overlay** composites a PNG/JPEG onto Windows frames (bottom-right). Webcam PIP is still next.

## Known limitations

- **macOS** remains the most complete path (hardware encode, AVFoundation trim, lock/sleep observers).
- **Windows** window capture currently falls back to display duplication; Media Foundation hardware encode is a follow-up to the OpenH264 path. System audio uses WASAPI loopback (what you hear); mic needs Privacy → Microphone allowed for Recordify.
- **Linux** uses the portal picker (Wayland cannot list windows like macOS). Live PipeWire frame dequeue still needs per-compositor polish; the portal session and encode/mux pipeline are in place.
- Builds are unsigned / not notarized unless you add signing secrets to CI.
- Precise trim on Win/Linux remuxes at keyframes (same as Fast) until a software re-encoder is wired into `recordify-mp4`.
