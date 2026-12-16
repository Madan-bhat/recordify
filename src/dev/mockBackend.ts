// Dev-only stand-in for the Rust backend so the UI can be previewed in a regular browser:
//   npm run dev, then open http://localhost:1420 (?onboarding shows setup, ?idle stops capture).
// Sample media goes in public/__mock (git-ignored): clip.mp4 and thumb0-2.jpg.
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import type { AppConfig, ClipInfo, StatusSnapshot } from "../api";

const params = new URLSearchParams(location.search);
(window as unknown as { __RECORDIFY_MOCK__: boolean }).__RECORDIFY_MOCK__ = true;

let config: AppConfig = {
  capture: {
    bufferSeconds: 30,
    framesPerSecond: 60,
    maxHeight: 1080,
    codec: "h264",
    quality: "medium",
    captureSystemAudio: true,
    captureMicrophone: false,
    showsCursor: true,
    systemAudioApps: [],
  },
  source: null,
  hotkey: "Alt+Shift+KeyS",
  saveDir: "/Users/you/Movies/Recordify",
  startCaptureAtLaunch: true,
  playSoundOnSave: true,
  onboardingComplete: !params.has("onboarding"),
  openYoutubeStudioAfterUpload: true,
  youtubeAutoUpload: false,
  youtubeUploadPrivacy: "unlisted",
  youtubeShortsMode: "auto",
  youtubeUploadThumbnail: true,
  privacyMode: false,
  overlayAvatarPath: null,
  overlaySizePercent: 18,
  verticalShortsCapture: false,
  theme: "system",
};

let youtubeConnected = false;

let recording = !params.has("idle");
const startedAt = Date.now() - 12_000;
const now = Date.now();
let clips: ClipInfo[] = [
  ["Built-in Display 2026-12-07 at 11.53.22", 30, 4.8e7, 60_000],
  ["Grok Build 2026-12-07 at 10.12.04", 30, 3.1e7, 3_600_000],
  ["Ranked match clutch", 18.5, 2.2e7, 26 * 3_600_000],
  ["Built-in Display 2026-12-05 at 21.40.11", 30, 5.2e7, 50 * 3_600_000],
  ["Boss fight (edited)", 12.25, 1.4e7, 80 * 3_600_000],
].map(([name, duration, size, ago], i) => ({
  path: `/__mock/clip.mp4#${i}`,
  name: name as string,
  duration: duration as number,
  size: size as number,
  modifiedMs: now - (ago as number),
  thumbnail: `/__mock/thumb${i % 3}.jpg`,
  youtubeVideoId: i === 2 ? "dQw4w9WgXcQ" : null,
  youtubeUploadedAtMs: i === 2 ? now - 60_000 : null,
}));

function status(): StatusSnapshot {
  const buffered = recording ? Math.min(config.capture.bufferSeconds, (Date.now() - startedAt) / 1000) : 0;
  return {
    status: recording ? { state: "recording" } : { state: "idle" },
    info: recording ? { width: 1728, height: 1080, bitrate: 8_957_000, hardwareEncoder: true, sourceLabel: "Built-in Display" } : null,
    stats: { bufferedSeconds: buffered, videoBytes: buffered * 1.1e6, audioBytes: buffered * 3.8e5 },
    bufferSeconds: config.capture.bufferSeconds,
    savesInFlight: 0,
    hotkey: config.hotkey,
    hotkeyRegistered: true,
    memoryEstimateBytes: (config.capture.bufferSeconds + 1) * 1.5e6,
    health: {
      targetFps: config.capture.framesPerSecond,
      resolution: recording ? "1728×1080" : null,
      encoder: recording ? "Hardware" : null,
      bitrateMbps: recording ? 8.96 : null,
      privacyPaused: false,
      queuePending: 0,
    },
  };
}

const toast = (text: string, isError = false) => setTimeout(() => emit("toast", { text, isError }), 50);

mockIPC(
  (cmd, args) => {
    const a = args as Record<string, unknown>;
    switch (cmd) {
      case "get_platform":
        return "macos";
      case "get_status":
        return status();
      case "get_config":
        return config;
      case "set_config":
        config = a.config as AppConfig;
        return config;
      case "list_sources":
        return {
          displays: [{ source: { kind: "display", id: 1 }, name: "Built-in Display", detail: "1728×1117 pt" }],
          windows: [
            { source: { kind: "window", id: 10, bundleId: "com.apple.Safari", title: "Docs" }, name: "Safari — Docs", detail: "1200×800 pt" },
            { source: { kind: "window", id: 11, bundleId: "com.valve.steam", title: null }, name: "Steam", detail: "1280×720 pt" },
          ],
        };
      case "list_audio_apps":
        return [
          { id: "discord.exe", name: "Discord", active: true },
          { id: "spotify.exe", name: "Spotify", active: true },
          { id: "chrome.exe", name: "Chrome", active: false },
          { id: "valorant-win64-shipping.exe", name: "VALORANT", active: false },
        ];
      case "start_capture":
        recording = true;
        return;
      case "stop_capture":
        recording = false;
        return;
      case "save_clip":
        toast("Saved Built-in Display 2026-12-07 at 12.30.00.mp4");
        return;
      case "list_clips":
        return clips;
      case "delete_clip":
        clips = clips.filter((c) => c.path !== a.path);
        setTimeout(() => emit("clips-changed"), 10);
        return;
      case "rename_clip":
        return `/__mock/${a.name}.mp4`;
      case "export_clip":
        return new Promise((resolve) => setTimeout(() => resolve("/__mock/clip (edited).mp4"), 600));
      case "get_permissions":
        return { screenRecording: params.has("nopermission") ? "denied" : "granted", microphone: "notDetermined" };
      case "request_screen_permission":
        return false;
      case "request_microphone_permission":
        return true;
      case "plugin:dialog|open":
        return "/Users/you/Desktop/Clips";
      case "youtube_status":
        return {
          clientConfigured: true,
          connected: youtubeConnected,
          channelTitle: youtubeConnected ? "Demo Channel" : null,
          channelId: youtubeConnected ? "UCdemo" : null,
        };
      case "youtube_connect":
        youtubeConnected = true;
        return {
          clientConfigured: true,
          connected: true,
          channelTitle: "Demo Channel",
          channelId: "UCdemo",
        };
      case "youtube_disconnect":
        youtubeConnected = false;
        return {
          clientConfigured: true,
          connected: false,
          channelTitle: null,
          channelId: null,
        };
      case "youtube_upload":
        return new Promise((resolve) =>
          setTimeout(
            () =>
              resolve({
                videoId: "dQw4w9WgXcQ",
                studioUrl: "https://studio.youtube.com/video/dQw4w9WgXcQ/edit",
                watchUrl: "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                uploadedPath: "/__mock/clip.mp4",
              }),
            900,
          ),
        );
      case "youtube_upload_many": {
        const paths = (a.paths as string[]) ?? [];
        return new Promise((resolve) =>
          setTimeout(
            () =>
              resolve({
                uploaded: paths.length,
                failed: 0,
                skipped: 0,
                stoppedReason: null,
                items: paths.map((path) => ({ path, ok: true, videoId: "dQw4w9WgXcQ", error: null })),
              }),
            700,
          ),
        );
      }
      case "youtube_open_studio":
        return;
      case "youtube_queue":
        return { pending: 0, uploading: 0, failed: 0, items: [] };
      case "youtube_queue_retry":
        return 0;
      case "youtube_queue_clear_finished":
        return;
      case "suggest_youtube_title":
        return "Demo clip · Mar 14, 2026 3:22 PM";
      case "share_clip":
        return { target: a.target, message: "Shared (mock)", url: null };
      case "pause_hotkey":
      case "resume_hotkey":
      case "cancel_hotkey_capture":
        return;
      case "capture_hotkey":
        return "Alt+Shift+S";
      case "logs_path":
        return "/tmp/recordify.log";
      case "open_logs_folder":
        return;
      default:
        return;
    }
  },
  { shouldMockEvents: true },
);
