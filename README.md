# Recordify

A lightweight Medal.tv–style instant-replay app for macOS. It runs in the menu bar, keeps the most recent
gameplay in memory, and saves it as an MP4 when you press a global shortcut (default **⌥⇧S**).

Native Swift + SwiftUI, Apple Silicon, no third-party dependencies, no accounts, no network access.

## Requirements

- macOS 15 Sequoia or later on Apple Silicon (developed and verified on macOS 27.2, MacBook Air M1, 8 GB).
- Xcode Command Line Tools with Swift 6 (`xcode-select --install`). Full Xcode isn't required.

## Build and run

```sh
scripts/build-app.sh          # builds and ad-hoc signs build/Recordify.app
open build/Recordify.app
```

On first launch:

1. Click **Start Capture**. macOS asks for Screen Recording permission. Allow it in
   **System Settings › Privacy & Security › Screen & System Audio Recording**.
2. Click **Relaunch** in the banner. macOS only applies a new Screen Recording permission after the app restarts.
3. Click **Start Capture**, play something, then press **⌥⇧S**. You'll hear a sound and the clip appears under **Clips**.

Clips are saved to `~/Movies/Recordify` by default.

> **Signing and permissions.** macOS stores privacy permissions per code signature. Ad-hoc signed builds get a new
> signature on every rebuild, so after rebuilding you may need to turn Recordify off and on again in
> Screen Recording settings (or remove it with `−` and re-add it). To avoid this, create a code-signing certificate once in
> **Keychain Access › Certificate Assistant › Create a Certificate…** (Identity type: Self-Signed Root,
> Certificate type: Code Signing), then build with `SIGN_IDENTITY="<certificate name>" scripts/build-app.sh`.

## Tests

```sh
swift test                                   # unit tests + encoder/writer pipeline test (no permissions needed)
swift run recordify-selftest                 # real ScreenCaptureKit capture → clip, prints CPU/memory/sync data
swift run recordify-selftest --window com.apple.Safari --buffer 10 --seconds 15
swift run recordify-selftest --codec hevc --height native --mic
```

`recordify-selftest` needs Screen Recording permission for the app that runs it, such as Terminal.

## Architecture

```
SCStream (ScreenCaptureKit)
 ├─ .screen      420v IOSurface frames ──► VideoEncoder (VTCompressionSession, hardware H.264/HEVC)
 │                                            └─► compressed CMSampleBuffers ──► GOPRingBuffer (RAM)
 ├─ .audio       system audio PCM ──┐
 └─ .microphone  mic PCM ───────────┴─► AudioSampleConverter (48 kHz stereo Float32) ──► AudioChunkStore (RAM)

Hotkey ─► ReplayBuffer.snapshot()  (lock held only to copy references)
            └─► ClipWriter (background task): AVAssetWriter, video passthrough + mixed AAC ─► .partial ─► rename to .mp4
```

| Module | Responsibility |
| --- | --- |
| `RecordifyCore/CaptureEngine` | Stream setup, sample routing, encoder lifecycle, stream delegate events |
| `RecordifyCore/VideoEncoder` | Real-time hardware encoder; no B-frames; keyframe at least every 1 s |
| `RecordifyCore/GOPRingBuffer` + `ReplayBuffer` | Thread-safe rolling store of compressed video and PCM audio |
| `RecordifyCore/Audio` | Format conversion, timeline mixing of system and microphone audio |
| `RecordifyCore/ClipWriter` | MP4 writing without re-encoding video |
| `Recordify/` | SwiftUI window, menu bar extra, hotkey, permissions, preferences, clip library |
| `RecordifySelfTest/` | Headless end-to-end capture check |

### Why this stack

- **ScreenCaptureKit** is Apple's supported screen and audio capture API on macOS. It can capture a display, an app, or a
  single window, and delivers IOSurface-backed `CMSampleBuffer`s ([ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit),
  [Capturing screen content in macOS](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos)).
- **VideoToolbox** directly, rather than `AVAssetWriter` encoding, gives a long-lived real-time encoder whose compressed output we
  can keep in memory. It requires the hardware encoder via
  [`kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder`](https://developer.apple.com/documentation/videotoolbox/kvtvideoencoderspecification_requirehardwareacceleratedvideoencoder)
  ([`VTCompressionSession`](https://developer.apple.com/documentation/videotoolbox/vtcompressionsession)).
- **AVAssetWriter** writes clips with `outputSettings: nil` for video, so saving copies compressed data instead of re-encoding ([`AVAssetWriter`](https://developer.apple.com/documentation/avfoundation/avassetwriter)).
- **Carbon `RegisterEventHotKey`** gives a system-wide shortcut without asking for Accessibility or Input Monitoring
  permission (declared in the SDK header `HIToolbox/CarbonEvents.h`). It is old but still shipping API.
- **SwiftUI** `Window` + `MenuBarExtra` and an `LSUIElement` bundle make it a menu-bar app with an optional window.
- **SwiftPM** instead of an Xcode project keeps the build working with the Command Line Tools alone.

### Rolling buffer

- **Video is stored compressed only.** Each frame from ScreenCaptureKit goes straight into the hardware encoder and the raw
  frame is released. Only the encoded `CMSampleBuffer`s are kept, about 9 Mbps at 1080p60 Medium, so roughly 34 MB for 30 s of
  constantly changing content.
- **Frames are dropped one keyframe group at a time.** The encoder emits a keyframe at least every second and never reorders frames. When a keyframe
  arrives, everything before the newest keyframe that is at or before `now − bufferDuration` is dropped. The buffer therefore
  always starts with a decodable keyframe and holds between N and N+1 seconds.
- **Audio** is converted to 48 kHz stereo Float32 PCM and stored as timestamped chunks (about 11.5 MB per source per 30 s). It's
  encoded to AAC only when saving, so no audio encoder runs during capture.
- **Saving doesn't interrupt capture.** The hotkey takes the buffer lock just long to copy references to the
  sample buffers (no data is copied). Writing happens on a background task while capture keeps appending. Measured: 0.13–0.24 s to write a
  5 s clip and 0.19 s for a 30 s clip, with capture continuing throughout.

### Timestamps and sync

- ScreenCaptureKit stamps video, system audio, and microphone samples on the host clock. Measured with `recordify-selftest`, the latest
  video timestamp is 4–40 ms behind `CMClockGetHostTimeClock()`, and audio chunk edges line up with video to within about 15 ms.
- A clip covers `[end − duration, end]`, where `end` is the time of the save request. Video starts at the keyframe at or before the
  window start, and `startSession(atSourceTime:)` hides the extra lead-in frames. Per Apple's docs, samples earlier than the start time
  are written but not displayed ([`startSession(atSourceTime:)`](https://developer.apple.com/documentation/avfoundation/avassetwriter/startsession(atsourcetime:))).
  Clips are therefore exactly the requested length (verified: 3.00, 4.00, 5.00, and 30.00 s).
- Audio chunks are placed on the clip timeline by timestamp. Jitter under 10 ms is snapped to the previous chunk's end so
  it doesn't click, and real gaps stay silent. System audio and microphone are mixed into one AAC track.
- ScreenCaptureKit sends no frames while the screen is static. Video is therefore variable frame rate and the last frame holds until
  the save time.

### Interruptions and shutdown

| Situation | Behavior |
| --- | --- |
| Mac sleeps | Capture stops on `NSWorkspace.willSleepNotification` and restarts 3 s after wake. Pre-sleep footage is discarded. |
| Stream stopped by the system or an error | Retries up to 3 times, 3 s apart, then shows the error ([`SCStreamError.Code.systemStoppedStream`](https://developer.apple.com/documentation/screencapturekit/scstreamerror/code/systemstoppedstream)). |
| User stops sharing from the macOS menu bar | Treated as an intentional stop; no retry. |
| Captured window closed or hidden | Status shows "waiting" via [`streamDidBecomeInactive`](https://developer.apple.com/documentation/screencapturekit/scstreamdelegate/streamdidbecomeinactive(_:)) (macOS 15.2+). |
| Hardware encoder session invalidated | Encoder is rebuilt and the buffer restarts. |
| Low disk space | Before writing, checks [`volumeAvailableCapacityForImportantUsage`](https://developer.apple.com/documentation/foundation/urlresourcevalues/volumeavailablecapacityforimportantusage) for 2× the estimated size plus a 500 MB reserve, and refuses with a message if it isn't available. |
| Write failure or crash mid-save | Clips are written to a hidden `.partial` file and renamed on success. Leftover partial files are removed at launch. |
| Quit | `applicationShouldTerminate` stops capture and waits up to 15 s for in-flight saves. |

## macOS compatibility and known limitations

| Capability | Minimum macOS | Notes |
| --- | --- | --- |
| ScreenCaptureKit video | 12.3 | [Framework docs](https://developer.apple.com/documentation/screencapturekit) |
| System audio (`capturesAudio`) | 13.0 | [`capturesAudio`](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/capturesaudio) |
| Microphone via the stream (`captureMicrophone`, `.microphone` output) | **15.0** | [`captureMicrophone`](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/capturemicrophone), [`.microphone`](https://developer.apple.com/documentation/screencapturekit/scstreamoutputtype/microphone) |
| `SCContentFilter.contentRect` / `pointPixelScale` | 14.0 | From the SDK headers |
| Window closed/reopened delegate callbacks | 15.2 | Ignored on 15.0–15.1 |
| Apple's built-in [`SCClipBufferingOutput`](https://developer.apple.com/documentation/screencapturekit/scclipbufferingoutput) | **27.0** | Its header caps export at **15 seconds**, so it can't provide a configurable 30 s+ buffer. |

**macOS 15 is the minimum** so that microphone capture can use the same stream and clock as video. Supporting 13–14 would need a
separate `AVCaptureSession` for the microphone and clock alignment.

Known limitations:

- **Fullscreen games (not yet verified).** ScreenCaptureKit captures what the WindowServer composites. A game in native
  fullscreen runs in its own Space. Display capture is the recommended source for games because the window ID can change when a game
  switches between windowed and fullscreen. I haven't tested this with an actual game. The test steps below cover it.
- **Protected content** such as DRM video may appear black. This is enforced by the system.
- **Permission prompts.** Screen Recording permission only takes effect after relaunching. Recent macOS versions may also periodically
  ask you to reconfirm screen-recording access for apps that capture continuously. This is outside the app's control.
- **Window picker.** Apple recommends [`SCContentSharingPicker`](https://developer.apple.com/documentation/screencapturekit/sccontentsharingpicker)
  for choosing content. This MVP uses its own list from `SCShareableContent` so the choice can be saved and restored without a picker
  every launch.
- **HDR** content is captured as SDR (BT.709).
- **Memory grows with settings.** Estimated memory is shown in Settings. For example, 120 s at 1440p High is a few hundred MB. On an 8 GB Mac,
  30–60 s at 1080p is a sensible ceiling.
- **Microphone capture** compiles and uses the documented API, but hasn't been exercised end-to-end here because it needs an interactive
  permission prompt. See the test steps.

## Measured on MacBook Air M1 (8 GB), macOS 27.2

| Run | Result |
| --- | --- |
| Display, 1080p60 H.264, 30 s buffer, 40 s run (release build) | 6.4% of one core on average, about 30 MB footprint steady, 88 MB peak while saving; 30.00 s clip saved in 0.19 s |
| Display, native 2880×1800 HEVC, 4 s buffer | 10.3% of one core (debug build), hardware encoder, `hvc1` file |
| Single window (1818×1080), 3 s buffer | Exact 3.00 s clip, variable frame rate |
| System audio with a sound playing | Audio track peak 0.49 (non-silent) |

## Manual test checklist

1. **Permissions:** Fresh launch → Start Capture → system prompt → allow → Relaunch → status shows "Buffering N of 30 s".
2. **Saving during capture:** Play a video with sound and press ⌥⇧S several times. Each clip is about 30 s and has sound, and the status keeps
   counting with no gap.
3. **Hotkey from other apps:** Focus another app (and a game) and press ⌥⇧S. A clip is saved and the menu-bar icon flashes a checkmark.
4. **Change the hotkey:** Settings › Shortcut → click → press e.g. ⌃⌥R. The new combination saves clips and the old one doesn't. A combination
   another app already owns shows a red warning.
5. **Microphone:** Enable Record microphone → allow the prompt → speak while system audio plays. Both are in the clip.
6. **Window source:** Choose a window and move or resize it. Close the window and the status shows "waiting"; reopen it and capture resumes.
7. **Fullscreen game:** With the source set to Main display, start a game in fullscreen, play, and press the hotkey. Then try the game's window as
   the source in windowed mode.
8. **Sleep:** While capturing, close the lid for 1 minute and reopen it. Status shows paused, then capture restarts within about 3 s.
9. **Stop from the system:** Use the macOS screen-sharing menu-bar item to stop sharing. Status shows "Not capturing" with no retry loop.
10. **Low disk:** Choose a nearly full USB stick as the save location and press the hotkey. You get a "Not enough disk space" message and no partial file.
11. **Library:** Preview (double-click), Open, Show in Finder, and Delete (moves to Trash).
12. **Quit while saving:** Press the hotkey and immediately quit from the menu. The clip still finishes.
13. **Resource use:** Activity Monitor › Recordify during a game: CPU and Memory should stay near the measured values above.

## Project layout

```
Package.swift
Sources/RecordifyCore/      capture, encode, buffer, mix, write (no UI)
Sources/Recordify/          SwiftUI app, Info.plist
Sources/RecordifySelfTest/  headless end-to-end check
Tests/RecordifyCoreTests/   unit + pipeline tests
scripts/build-app.sh        builds and signs build/Recordify.app
```
