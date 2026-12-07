# Recordify

A lightweight Medal.tv–style instant-replay app for macOS. It lives in the menu bar, keeps the last N seconds of your screen
(and audio) in memory, and saves them as an MP4 when you press a global shortcut (default **⌥⇧S**). Clips can be trimmed in a
built-in editor. Nothing leaves your Mac: no accounts, no network access.

- **Backend:** Rust, talking to ScreenCaptureKit, VideoToolbox, and AVFoundation directly through [`objc2`](https://github.com/madsmtm/objc2) bindings.
- **App shell:** [Tauri 2](https://tauri.app) with a React + TypeScript UI.
- **Platform:** macOS 15+ on Apple Silicon. The capture-agnostic logic is in `crates/recordify-core`, so other platforms could be added later.

## Install

Download the DMG from [Releases](../../releases), or the `Recordify-dmg` artifact from any CI run, and drag Recordify into Applications.
The build is ad-hoc signed and not notarized, so the first time you open it, right-click the app and choose **Open**. If macOS still
refuses, go to **System Settings › Privacy & Security** and click **Open Anyway**.

Onboarding then walks you through Screen Recording permission (macOS needs the app to relaunch once afterwards), audio, the shortcut,
and the save folder.

## Develop

Requirements: Rust (stable), Node 24, and the Xcode Command Line Tools.

```sh
npm install
npx tauri dev                       # app with hot-reloading UI
npx tauri build --bundles app,dmg   # release .app and .dmg in target/release/bundle/
npm run dev                         # UI only, in a browser, against a mock backend
                                    #   (?onboarding, ?idle, ?nopermission to see other states)
```

While Recordify is running, you can control it from the command line:

```sh
/Applications/Recordify.app/Contents/MacOS/recordify --save-clip       # save a clip
/Applications/Recordify.app/Contents/MacOS/recordify --toggle-capture  # start or stop buffering
```

### Tests

```sh
cargo test --workspace     # unit tests + encoder → writer → trim pipeline test (no permissions needed; runs in CI)
cargo run -p recordify-macos --example selftest -- --seconds 15 --buffer 10
cargo run -p recordify-macos --example selftest -- --codec hevc --height native --mic
cargo run -p recordify-macos --example selftest -- --window com.apple.Safari
```

`selftest` does a real ScreenCaptureKit capture and saves a clip mid-capture, then runs fast and precise trims into `/tmp`. It needs
Screen Recording permission for whatever runs it, such as Terminal.

> **Permissions and rebuilds.** macOS keys privacy permissions to the code signature. Ad-hoc builds get a new one every time, so
> after rebuilding you may need to toggle Recordify off and on in **Screen & System Audio Recording** settings.

### CI and releases

[`.github/workflows/build-dmg.yml`](.github/workflows/build-dmg.yml) runs on `macos-15` for every push and pull request. It typechecks
the UI, runs `cargo test --workspace`, and builds the DMG as an artifact. Pushing a `v*` tag also creates a GitHub release with the
DMG attached, and the version comes from the tag:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

## Architecture

```
SCStream (ScreenCaptureKit)
 ├─ Screen      NV12 frames ──► VTCompressionSession (hardware H.264/HEVC) ──► GOP ring buffer (RAM, compressed)
 ├─ Audio       system audio PCM ──┐
 └─ Microphone  mic PCM ───────────┴─► normalized to 48 kHz stereo f32 ──► audio ring buffer (RAM)

Hotkey ─► snapshot (copies references only) ─► background thread:
          AVAssetWriter (video passthrough + mixed AAC) ─► .partial ─► rename to .mp4

Editor ─► AVAssetExportSession: Fast (passthrough, keyframe-accurate) or Precise (re-encode, frame-accurate)
```

| Path | Responsibility |
| --- | --- |
| `crates/recordify-core` | Platform-independent: GOP/audio ring buffers, clip planning, audio mixing, settings, disk-space checks |
| `crates/recordify-macos` | ScreenCaptureKit capture, VideoToolbox encoder, AVAssetWriter clip writer, trim export, permissions, thumbnails |
| `src-tauri` | App: controller (state machine, retries, sleep/lock), tray, hotkey, clip library, Tauri commands |
| `src` | React UI: onboarding, clip grid, editor, settings |
| `swift/` | The original Swift/SwiftUI implementation, kept for reference |

### Why this stack

- **ScreenCaptureKit** is Apple's supported API for capturing displays, apps, or windows along with system audio and the microphone ([ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit)).
- **VideoToolbox** directly, rather than encoding with `AVAssetWriter`, gives a long-lived real-time hardware encoder whose
  compressed output stays in memory ([`VTCompressionSession`](https://developer.apple.com/documentation/videotoolbox/vtcompressionsession),
  [`kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder`](https://developer.apple.com/documentation/videotoolbox/kvtvideoencoderspecification_requirehardwareacceleratedvideoencoder)).
- **AVAssetWriter** with no output settings for video copies compressed frames instead of re-encoding them ([`AVAssetWriter`](https://developer.apple.com/documentation/avfoundation/avassetwriter)).
- **AVAssetExportSession** does the trims. The passthrough preset cuts losslessly at keyframes. Adding a video composition forces a re-encode, which makes the cut frame-accurate ([`AVAssetExportSession`](https://developer.apple.com/documentation/avfoundation/avassetexportsession)).
- **Tauri's global-shortcut plugin** uses Carbon hot keys on macOS, so no Accessibility or Input Monitoring permission is needed.
- **Tauri over Electron** keeps the app small (about 11 MB `.app`, 5 MB DMG) and uses the system WebKit.

### Rolling buffer, timestamps and sync

- **Video is stored compressed only.** Raw frames go straight into the hardware encoder, which runs with no B-frames and a keyframe at least every second.
  The buffer drops whole keyframe groups (GOPs), so it always starts on a keyframe and holds between N and N+1 seconds.
- **Audio is stored as PCM** (48 kHz stereo float) and only encoded to AAC (160 kbps) when a clip is saved.
- **Video, system audio, and microphone all share the host clock.** A clip covers `[save time − duration, save time]`.
  Video starts at the keyframe at or before the window, and the writer session hides the lead-in frames. Audio is placed by timestamp:
  jitter under 10 ms is snapped together, and real gaps stay silent
  ([`startSession(atSourceTime:)`](https://developer.apple.com/documentation/avfoundation/avassetwriter/startsession(atsourcetime:))).
- **ScreenCaptureKit sends no frames while the screen is static,** so clips are variable frame rate.

### Interruptions

| Situation | Behavior |
| --- | --- |
| Mac sleeps / screen locks | Buffering pauses on `NSWorkspace` will-sleep and the `com.apple.screenIsLocked` notification, and resumes on wake or unlock. While locked, ScreenCaptureKit reports no displays. |
| Stream stopped by the system or an error | Retries up to 3 times, 3 s apart, then shows the error ([`SCStreamError.Code`](https://developer.apple.com/documentation/screencapturekit/scstreamerror/code)) |
| User stops sharing from the macOS menu | Treated as intentional; no retry |
| Captured window closed or hidden | Status shows "waiting" ([`streamDidBecomeInactive`](https://developer.apple.com/documentation/screencapturekit/scstreamdelegate/streamdidbecomeinactive(_:)), macOS 15.2+) |
| Hardware encoder session invalidated | Encoder is rebuilt and the buffer restarts |
| Low disk space | Saving needs 2× the estimated clip size plus 500 MB free, otherwise it's refused with a message |
| Crash mid-save | Clips are written to a hidden `.partial` file and renamed when done. Leftovers are removed at launch. |
| Quit | Stops capture and waits up to 15 s for in-flight saves |

## What has been verified

On a MacBook Air M1 (8 GB) running macOS 27.2:

| Check | Result |
| --- | --- |
| `cargo test --workspace` | 19 tests pass. The pipeline test encodes synthetic 720p frames with H.264 and HEVC, writes clips with a 440 Hz tone, and checks durations with fast and precise trims and thumbnails. |
| `selftest`, real capture | Display and window capture, H.264 and HEVC, system audio, a clip saved while capture continued, fast and precise trims |
| Tauri app | Builds and bundles as `.app`/`.dmg`, forwards `--save-clip`/`--toggle-capture` to the running instance, and retries correctly while the screen is locked |
| UI | Onboarding and the clip grid were checked in the browser against the mock backend |

For reference, the earlier Swift version measured about 6% of one core and 30 MB of memory (88 MB peak while saving) at 1080p60 H.264
with a 30 s buffer. The Rust backend uses the same encoder settings and buffer design but hasn't been profiled separately yet.

**Not yet verified end-to-end:** saving through the full Tauri app UI with the hotkey, the editor UI, microphone capture (needs an
interactive permission prompt), and fullscreen games.

## Known limitations

- **macOS 15 minimum,** because microphone capture through the same stream ([`captureMicrophone`](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/capturemicrophone)) needs it.
- **Apple Silicon builds only** in CI for now.
- **Not notarized.** Notarization needs an Apple Developer account. Add `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`, and a signing identity to CI to enable it.
- **Fullscreen games:** use display capture. A game's window ID can change when it switches between windowed and fullscreen.
- **Protected (DRM) content** may record as black. **HDR** is captured as SDR (BT.709).
- **Precise trims re-encode to H.264,** even if the source is HEVC.
- **Built-in clip buffering in ScreenCaptureKit** ([`SCClipBufferingOutput`](https://developer.apple.com/documentation/screencapturekit/scclipbufferingoutput), macOS 27) isn't used: its header caps clips at 15 s.
- **Memory grows with buffer length and quality;** Settings shows an estimate. On an 8 GB Mac, 30–60 s at 1080p is a sensible ceiling.
