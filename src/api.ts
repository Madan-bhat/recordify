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
}

export type CaptureSource =
  | { kind: "display"; id: number }
  | { kind: "window"; id: number; bundleId: string | null; title: string | null }
  | { kind: "portal"; restoreToken: string | null };

export type Platform = "macos" | "windows" | "linux";

export interface AppConfig {
  capture: CaptureSettings;
  source: CaptureSource | null;
  hotkey: string;
  saveDir: string;
  startCaptureAtLaunch: boolean;
  playSoundOnSave: boolean;
  onboardingComplete: boolean;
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

export interface StatusSnapshot {
  status: Status;
  info: CaptureInfo | null;
  stats: { bufferedSeconds: number; videoBytes: number; audioBytes: number };
  bufferSeconds: number;
  savesInFlight: number;
  hotkey: string;
  hotkeyRegistered: boolean;
  memoryEstimateBytes: number;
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
  relaunch: () => invoke<void>("relaunch"),
  hideWindow: () => invoke<void>("hide_window"),
};

export const fileUrl = (path: string) =>
  import.meta.env.DEV && "__RECORDIFY_MOCK__" in window ? path : convertFileSrc(path);

export const isActive = (status: Status) =>
  status.state === "starting" || status.state === "recording" || status.state === "waiting";

export function errorText(error: unknown): string {
  return typeof error === "string" ? error : error instanceof Error ? error.message : String(error);
}
