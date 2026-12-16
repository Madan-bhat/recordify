import { convertFileSrc, invoke } from "@tauri-apps/api/core";

export type VideoCodec = "h264" | "hevc";
export type VideoQuality = "low" | "medium" | "high";
export type PermissionState = "granted" | "denied" | "notDetermined";
export type TrimMode = "fast" | "precise";

export interface CaptureSettings {
  bufferSeconds: number;
  framesPerSecond: number;
  maxHeight: number | null;
  codec: VideoCodec;
  quality: VideoQuality;
  captureSystemAudio: boolean;
  captureMicrophone: boolean;
  showsCursor: boolean;
  systemAudioApps: string[];
}

export interface AudioAppOption {
  id: string;
  name: string;
  active: boolean;
}

export type CaptureSource =
  | { kind: "display"; id: number }
  | { kind: "window"; id: number; bundleId: string | null; title: string | null }
  | { kind: "portal"; restoreToken: string | null };

export type Platform = "macos" | "windows" | "linux";

export type YoutubePrivacy = "private" | "unlisted" | "public";

export type YoutubeShortsMode = "off" | "auto" | "always";
export type ShareTarget = "discord" | "drive";
export type UiTheme = "light" | "dark" | "system";

export interface AppConfig {
  capture: CaptureSettings;
  source: CaptureSource | null;
  hotkey: string;
  saveDir: string;
  startCaptureAtLaunch: boolean;
  playSoundOnSave: boolean;
  onboardingComplete: boolean;
  openYoutubeStudioAfterUpload: boolean;
  youtubeAutoUpload: boolean;
  youtubeUploadPrivacy: YoutubePrivacy;
  youtubeShortsMode: YoutubeShortsMode;
  youtubeUploadThumbnail: boolean;
  privacyMode: boolean;
  overlayAvatarPath: string | null;
  overlaySizePercent: number;
  verticalShortsCapture: boolean;
  theme: UiTheme;
}

export interface YoutubeStatus {
  clientConfigured: boolean;
  connected: boolean;
  channelTitle: string | null;
  channelId: string | null;
}

export interface YoutubeUploadRequest {
  path: string;
  title: string;
  description: string;
  privacy: YoutubePrivacy;
  tags: string[];
  openStudio: boolean;
  trimStart?: number | null;
  trimEnd?: number | null;
  trimMode?: TrimMode | null;
  thumbnailPath?: string | null;
  shorts?: boolean | null;
}

export interface YoutubeQueueItem {
  id: string;
  path: string;
  title: string;
  description: string;
  privacy: string;
  tags: string[];
  thumbnailPath: string | null;
  status: "pending" | "uploading" | "done" | "failed";
  videoId: string | null;
  error: string | null;
  attempts: number;
  createdMs: number;
}

export interface YoutubeQueueSnapshot {
  pending: number;
  uploading: number;
  failed: number;
  items: YoutubeQueueItem[];
}

export interface ShareResult {
  target: ShareTarget;
  message: string;
  url: string | null;
}

export interface YoutubeUploadResult {
  videoId: string;
  studioUrl: string;
  watchUrl: string;
  uploadedPath: string;
}

export interface YoutubeBulkResult {
  uploaded: number;
  failed: number;
  skipped: number;
  items: { path: string; ok: boolean; videoId: string | null; error: string | null }[];
  stoppedReason: string | null;
}

export interface YoutubeUploadProgress {
  phase: string;
  bytesSent: number;
  totalBytes: number;
  percent: number;
}

export type Status =
  | { state: "idle" | "starting" | "recording" }
  | { state: "waiting" | "error"; message: string };

export interface CaptureInfo {
  width: number;
  height: number;
  bitrate: number;
  hardwareEncoder: boolean;
  sourceLabel: string;
}

export interface CaptureHealth {
  targetFps: number;
  resolution: string | null;
  encoder: string | null;
  bitrateMbps: number | null;
  privacyPaused: boolean;
  queuePending: number;
}

export interface StatusSnapshot {
  status: Status;
  info: CaptureInfo | null;
  stats: { bufferedSeconds: number; videoBytes: number; audioBytes: number };
  bufferSeconds: number;
  savesInFlight: number;
  hotkey: string;
  hotkeyRegistered: boolean;
  memoryEstimateBytes: number;
  health: CaptureHealth;
}

export interface SourceOption {
  source: CaptureSource;
  name: string;
  detail: string;
}

export interface SourceList {
  displays: SourceOption[];
  windows: SourceOption[];
}

export interface ClipInfo {
  path: string;
  name: string;
  size: number;
  modifiedMs: number;
  duration: number | null;
  thumbnail: string | null;
  youtubeVideoId?: string | null;
  youtubeUploadedAtMs?: number | null;
}

export interface Permissions {
  screenRecording: PermissionState;
  microphone: PermissionState;
}

export interface Toast {
  text: string;
  isError: boolean;
}

export const api = {
  getPlatform: () => invoke<Platform>("get_platform"),
  getStatus: () => invoke<StatusSnapshot>("get_status"),
  getConfig: () => invoke<AppConfig>("get_config"),
  setConfig: (config: AppConfig) => invoke<AppConfig>("set_config", { config }),
  listSources: () => invoke<SourceList>("list_sources"),
  listAudioApps: () => invoke<AudioAppOption[]>("list_audio_apps"),
  startCapture: () => invoke<void>("start_capture"),
  stopCapture: () => invoke<void>("stop_capture"),
  saveClip: () => invoke<void>("save_clip"),
  listClips: () => invoke<ClipInfo[]>("list_clips"),
  deleteClip: (path: string) => invoke<void>("delete_clip", { path }),
  renameClip: (path: string, name: string) => invoke<string>("rename_clip", { path, name }),
  exportClip: (path: string, start: number, end: number, mode: TrimMode) =>
    invoke<string>("export_clip", { path, start, end, mode }),
  getPermissions: () => invoke<Permissions>("get_permissions"),
  requestScreenPermission: () => invoke<boolean>("request_screen_permission"),
  requestMicrophonePermission: () => invoke<boolean>("request_microphone_permission"),
  openPrivacySettings: (pane: "screen" | "microphone") => invoke<void>("open_privacy_settings", { pane }),
  revealClip: (path: string) => invoke<void>("reveal_clip", { path }),
  openClipsFolder: () => invoke<void>("open_clips_folder"),
  logsPath: () => invoke<string>("logs_path"),
  openLogsFolder: () => invoke<void>("open_logs_folder"),
  relaunch: () => invoke<void>("relaunch"),
  hideWindow: () => invoke<void>("hide_window"),
  pauseHotkey: () => invoke<void>("pause_hotkey"),
  resumeHotkey: () => invoke<void>("resume_hotkey"),
  captureHotkey: () => invoke<string>("capture_hotkey"),
  cancelHotkeyCapture: () => invoke<void>("cancel_hotkey_capture"),
  youtubeStatus: () => invoke<YoutubeStatus>("youtube_status"),
  youtubeConnect: () => invoke<YoutubeStatus>("youtube_connect"),
  youtubeDisconnect: () => invoke<YoutubeStatus>("youtube_disconnect"),
  youtubeUpload: (request: YoutubeUploadRequest) => invoke<YoutubeUploadResult>("youtube_upload", { request }),
  youtubeUploadMany: (paths: string[], privacy?: YoutubePrivacy, openStudio = false) =>
    invoke<YoutubeBulkResult>("youtube_upload_many", { paths, privacy, openStudio }),
  youtubeOpenStudio: (videoId: string, editor = false) =>
    invoke<void>("youtube_open_studio", { videoId, editor }),
  youtubeQueue: () => invoke<YoutubeQueueSnapshot>("youtube_queue"),
  youtubeQueueRetry: () => invoke<number>("youtube_queue_retry"),
  youtubeQueueClearFinished: () => invoke<void>("youtube_queue_clear_finished"),
  suggestYoutubeTitle: (path: string, shorts?: boolean | null) =>
    invoke<string>("suggest_youtube_title", { path, shorts }),
  shareClip: (path: string, target: ShareTarget) => invoke<ShareResult>("share_clip", { path, target }),
};

export const fileUrl = (path: string) =>
  import.meta.env.DEV && "__RECORDIFY_MOCK__" in window ? path : convertFileSrc(path);

export const isActive = (status: Status) =>
  status.state === "starting" || status.state === "recording" || status.state === "waiting";

export function errorText(error: unknown): string {
  return typeof error === "string" ? error : error instanceof Error ? error.message : String(error);
}
