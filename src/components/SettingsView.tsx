import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useState } from "react";
import {
  api,
  AppConfig,
  AudioAppOption,
  CaptureSettings,
  Permissions,
  Platform,
  StatusSnapshot,
  YoutubeShortsMode,
  YoutubeStatus,
  errorText,
} from "../api";
import { formatBytes } from "../format";
import { HotkeyRecorder, Icon, Row, Segmented, SourcePicker, Toggle } from "./ui";

type Update = (change: (c: AppConfig) => AppConfig) => Promise<void>;

export const RESOLUTIONS = [
  { value: 720, label: "720p" },
  { value: 1080, label: "1080p" },
  { value: 1440, label: "1440p" },
  { value: 0, label: "Native" },
];

export function usePermissions() {
  const [permissions, setPermissions] = useState<Permissions | null>(null);
  useEffect(() => {
    const load = () => api.getPermissions().then(setPermissions);
    load();
    window.addEventListener("focus", load);
    const timer = setInterval(load, 2000);
    return () => {
      window.removeEventListener("focus", load);
      clearInterval(timer);
    };
  }, []);
  return permissions;
}

export async function chooseFolder(current: string): Promise<string | null> {
  const picked = await open({ directory: true, defaultPath: current, title: "Choose where to save clips" });
  return typeof picked === "string" ? picked : null;
}

export function SettingsView({
  config,
  status,
  updateConfig,
  onError,
  onRerunOnboarding,
}: {
  config: AppConfig;
  status: StatusSnapshot;
  updateConfig: Update;
  onError: (text: string) => void;
  onRerunOnboarding: () => void;
}) {
  const permissions = usePermissions();
  const [platform, setPlatform] = useState<Platform>("macos");
  const [yt, setYt] = useState<YoutubeStatus | null>(null);
  const [ytBusy, setYtBusy] = useState(false);
  const selectedAudioApps = config.capture.systemAudioApps ?? [];
  const [audioSourceMode, setAudioSourceMode] = useState<"all" | "selected">(
    selectedAudioApps.length > 0 ? "selected" : "all",
  );
  const [audioApps, setAudioApps] = useState<AudioAppOption[]>([]);
  const [audioAppsLoading, setAudioAppsLoading] = useState(false);

  useEffect(() => {
    api.getPlatform().then(setPlatform).catch(() => undefined);
  }, []);
  useEffect(() => {
    api.youtubeStatus().then(setYt).catch(() => setYt(null));
  }, []);
  useEffect(() => {
    if (selectedAudioApps.length > 0) setAudioSourceMode("selected");
  }, [selectedAudioApps.length]);

  const refreshAudioApps = useCallback(async () => {
    setAudioAppsLoading(true);
    try {
      setAudioApps(await api.listAudioApps());
    } catch (e) {
      onError(errorText(e));
    } finally {
      setAudioAppsLoading(false);
    }
  }, [onError]);

  const supportsPerAppAudio = platform === "windows" || platform === "macos";

  useEffect(() => {
    if (supportsPerAppAudio && config.capture.captureSystemAudio && audioSourceMode === "selected") {
      refreshAudioApps();
    }
  }, [supportsPerAppAudio, config.capture.captureSystemAudio, audioSourceMode, refreshAudioApps]);

  const capture = (patch: Partial<CaptureSettings>) => updateConfig((c) => ({ ...c, capture: { ...c.capture, ...patch } }));
  const c = config.capture;

  const toggleAudioApp = (id: string) => {
    const normalized = id.toLowerCase();
    const exists = selectedAudioApps.includes(normalized);
    const next = exists
      ? selectedAudioApps.filter((a) => a !== normalized)
      : [...selectedAudioApps, normalized];
    capture({ systemAudioApps: next });
  };

  // Merge running apps with any saved apps that are currently closed so users can remove them.
  const offlineDisplayName = (id: string) => {
    const cleaned = id.replace(/^(exec|name):/i, "").replace(/\.exe$/i, "");
    if (!cleaned.includes(".")) return cleaned.charAt(0).toUpperCase() + cleaned.slice(1);
    const parts = cleaned.split(".").filter(Boolean);
    const tail = parts[parts.length - 1];
    const generic = new Set(["app", "client", "desktop", "mac", "macos", "helper"]);
    const chosen = generic.has(tail.toLowerCase()) && parts.length >= 2 ? parts[parts.length - 2] : tail;
    return chosen.charAt(0).toUpperCase() + chosen.slice(1);
  };
  const knownIds = new Set(audioApps.map((a) => a.id.toLowerCase()));
  const offlineSavedApps: (AudioAppOption & { running: boolean })[] = selectedAudioApps
    .filter((id) => !knownIds.has(id.toLowerCase()))
    .map((id) => ({
      id,
      name: offlineDisplayName(id),
      active: false,
      running: false,
    }));
  const mergedAudioApps: (AudioAppOption & { running: boolean })[] = [
    ...audioApps.map((a) => ({ ...a, running: true })),
    ...offlineSavedApps,
  ];

  return (
    <div className="page settings">
      <header className="page-header" data-tauri-drag-region>
        <div data-tauri-drag-region>
          <h1>Settings</h1>
          <p className="subtitle">Changes apply right away. Capture restarts if needed.</p>
        </div>
      </header>

      <section>
        <h2>Capture</h2>
        <div className="group">
          <Row title="Source" detail="Capture a whole display or follow a single window.">
            <SourcePicker value={config.source} onChange={(source) => updateConfig((cfg) => ({ ...cfg, source }))} onError={onError} />
          </Row>
          <Row
            title="Replay length"
            detail={`Keeps about ${formatBytes(status.memoryEstimateBytes)} of compressed video in memory.`}
          >
            <div className="slider">
              <input
                type="range"
                min={5}
                max={120}
                step={5}
                value={c.bufferSeconds}
                onChange={(e) => capture({ bufferSeconds: Number(e.target.value) })}
              />
              <span className="slider-value">{c.bufferSeconds}s</span>
            </div>
          </Row>
          <Row title="Resolution" detail="Output height. Native keeps every pixel but uses more memory.">
            <Segmented
              value={c.maxHeight ?? 0}
              options={RESOLUTIONS}
              onChange={(v) => capture({ maxHeight: v === 0 ? null : v })}
            />
          </Row>
          <Row title="Frame rate">
            <Segmented
              value={c.framesPerSecond}
              options={[
                { value: 30, label: "30 fps" },
                { value: 60, label: "60 fps" },
              ]}
              onChange={(v) => capture({ framesPerSecond: v })}
            />
          </Row>
          <Row title="Quality">
            <Segmented
              value={c.quality}
              options={[
                { value: "low", label: "Low" },
                { value: "medium", label: "Medium" },
                { value: "high", label: "High" },
              ]}
              onChange={(v) => capture({ quality: v })}
            />
          </Row>
          <Row
            title="Codec"
            detail={
              platform === "windows" || platform === "linux"
                ? "H.264 software encode on this platform."
                : "HEVC makes smaller files; H.264 plays everywhere."
            }
          >
            <Segmented
              value={platform === "macos" ? c.codec : "h264"}
              options={
                platform === "macos"
                  ? [
                      { value: "h264", label: "H.264" },
                      { value: "hevc", label: "HEVC" },
                    ]
                  : [{ value: "h264", label: "H.264" }]
              }
              onChange={(v) => capture({ codec: v })}
            />
          </Row>
          <Row title="Show cursor">
            <Toggle checked={c.showsCursor} onChange={(v) => capture({ showsCursor: v })} />
          </Row>
          {status.info && (
            <div className="info-line">
              Now capturing {status.info.sourceLabel} at {status.info.width}×{status.info.height},{" "}
              {(status.info.bitrate / 1e6).toFixed(1)} Mbps, {status.info.hardwareEncoder ? "hardware" : "software"} encoder.
            </div>
          )}
        </div>
      </section>

      <section>
        <h2>Audio</h2>
        <div className="group">
          <Row title="System audio" detail="Sound from apps, excluding Recordify itself.">
            <Toggle checked={c.captureSystemAudio} onChange={(v) => capture({ captureSystemAudio: v })} />
          </Row>
          {c.captureSystemAudio && supportsPerAppAudio && (
            <>
              <Row
                title="App audio filter"
                detail={
                  audioSourceMode === "all"
                    ? "Records desktop audio from every app."
                    : selectedAudioApps.length === 0
                      ? "Select at least one app below. Until an app is selected, all desktop audio is recorded."
                      : `Recording audio only from ${selectedAudioApps.length} selected ${
                          selectedAudioApps.length === 1 ? "app" : "apps"
                        }. Apps that open later attach automatically.`
                }
              >
                <Segmented
                  value={audioSourceMode}
                  options={[
                    { value: "all", label: "All apps" },
                    { value: "selected", label: "Selected apps" },
                  ]}
                  onChange={(mode) => {
                    setAudioSourceMode(mode);
                    if (mode === "all" && selectedAudioApps.length > 0) {
                      capture({ systemAudioApps: [] });
                    }
                  }}
                />
              </Row>
              {audioSourceMode === "selected" && (
                <div className="app-audio-picker">
                  <div className="app-audio-header">
                    <span className="app-audio-title">
                      Apps to record{" "}
                      {selectedAudioApps.length > 0 && (
                        <span className="app-audio-count">{selectedAudioApps.length} selected</span>
                      )}
                    </span>
                    <div className="button-row">
                      {selectedAudioApps.length > 0 && (
                        <button
                          type="button"
                          className="secondary small"
                          onClick={() => capture({ systemAudioApps: [] })}
                        >
                          Clear
                        </button>
                      )}
                      <button
                        type="button"
                        className="secondary small"
                        disabled={audioAppsLoading}
                        onClick={refreshAudioApps}
                        title="Refresh running apps"
                      >
                        <span className={audioAppsLoading ? "spin" : ""}>
                          <Icon name="refresh" size={14} />
                        </span>{" "}
                        Refresh
                      </button>
                    </div>
                  </div>
                  {mergedAudioApps.length === 0 ? (
                    <div className="app-audio-empty">
                      {audioAppsLoading
                        ? "Scanning running apps…"
                        : "No apps with audio or open windows found. Open an app or play audio, then click Refresh."}
                    </div>
                  ) : (
                    <div className="app-audio-grid">
                      {mergedAudioApps.map((app) => {
                        const checked = selectedAudioApps.includes(app.id.toLowerCase());
                        return (
                          <button
                            key={app.id}
                            type="button"
                            aria-pressed={checked}
                            className={`app-audio-item ${checked ? "selected" : ""}`}
                            onClick={() => toggleAudioApp(app.id)}
                          >
                            <span className={`app-audio-check ${checked ? "checked" : ""}`}>
                              {checked && <Icon name="check" size={12} />}
                            </span>
                            <span className="app-audio-meta">
                              <span className="app-audio-name">{app.name}</span>
                              <span className="app-audio-id">{app.id}</span>
                            </span>
                            {app.active ? (
                              <span className="app-audio-badge active" title="Currently playing audio">
                                Playing
                              </span>
                            ) : !app.running ? (
                              <span className="app-audio-badge offline" title="Will record once launched">
                                Not running
                              </span>
                            ) : null}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              )}
            </>
          )}
          <Row
            title="Microphone"
            detail={
              permissions?.microphone === "denied" ? (
                <span className="warn-text">
                  Microphone access is off.{" "}
                  <button className="link" onClick={() => api.openPrivacySettings("microphone")}>
                    Open System Settings
                  </button>
                </span>
              ) : (
                "Mixed into the clip with system audio."
              )
            }
          >
            <Toggle checked={c.captureMicrophone} onChange={(v) => capture({ captureMicrophone: v })} />
          </Row>
        </div>
      </section>

      <section>
        <h2>Appearance</h2>
        <div className="group">
          <Row title="Theme" detail="Dark keeps the same warm red accent on charcoal surfaces.">
            <Segmented
              value={config.theme}
              options={[
                { value: "system", label: "System" },
                { value: "light", label: "Light" },
                { value: "dark", label: "Dark" },
              ]}
              onChange={(theme) => updateConfig((cfg) => ({ ...cfg, theme }))}
            />
          </Row>
        </div>
      </section>

      <section>
        <h2>Shortcut</h2>
        <div className="group">
          <Row
            title="Save clip"
            detail={
              status.hotkeyRegistered ? (
                "Works from any app. Click to record a new shortcut."
              ) : (
                <span className="warn-text">This shortcut couldn't be registered. Try another one.</span>
              )
            }
          >
            <HotkeyRecorder value={config.hotkey} onChange={(hotkey) => updateConfig((cfg) => ({ ...cfg, hotkey }))} />
          </Row>
        </div>
      </section>

      <section>
        <h2>YouTube</h2>
        <div className="group">
          <Row
            title="Google account"
            detail={
              !yt?.clientConfigured
                ? "YouTube upload isn’t included in this build."
                : yt.connected
                  ? `Signed in as ${yt.channelTitle ?? "YouTube"}`
                  : "Sign in once. Recordify will ask Google for permission to upload videos you choose."
            }
          >
            <div className="button-row">
              {yt?.connected ? (
                <button
                  className="secondary"
                  disabled={ytBusy}
                  onClick={async () => {
                    setYtBusy(true);
                    try {
                      setYt(await api.youtubeDisconnect());
                    } finally {
                      setYtBusy(false);
                    }
                  }}
                >
                  Sign out
                </button>
              ) : (
                <button
                  className="secondary"
                  disabled={ytBusy || !yt?.clientConfigured}
                  onClick={async () => {
                    setYtBusy(true);
                    try {
                      setYt(await api.youtubeConnect());
                    } catch (e) {
                      onError(errorText(e));
                    } finally {
                      setYtBusy(false);
                    }
                  }}
                >
                  <Icon name="youtube" size={16} /> {ytBusy ? "Waiting for Google…" : "Sign in with Google"}
                </button>
              )}
            </div>
          </Row>
          <Row
            title="Auto-upload new clips"
            detail={
              yt?.connected
                ? "Every saved clip uploads to YouTube in the background using the privacy below."
                : "Sign in with Google first. Then new saves can upload automatically."
            }
          >
            <Toggle
              checked={config.youtubeAutoUpload}
              disabled={!yt?.connected}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, youtubeAutoUpload: v }))}
            />
          </Row>
          <Row title="Upload privacy" detail="Used for auto-upload and bulk upload from the Clips page.">
            <Segmented
              value={config.youtubeUploadPrivacy}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, youtubeUploadPrivacy: v }))}
              options={[
                { value: "private", label: "Private" },
                { value: "unlisted", label: "Unlisted" },
                { value: "public", label: "Public" },
              ]}
            />
          </Row>
          <Row
            title="Open Studio after upload"
            detail="After uploading from the editor, open the video in YouTube Studio."
          >
            <Toggle
              checked={config.openYoutubeStudioAfterUpload}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, openYoutubeStudioAfterUpload: v }))}
            />
          </Row>
          <Row
            title="Shorts titles"
            detail="Auto adds #Shorts when the clip is 60 seconds or shorter. Same daily upload quota as regular videos."
          >
            <Segmented
              value={config.youtubeShortsMode}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, youtubeShortsMode: v as YoutubeShortsMode }))}
              options={[
                { value: "off", label: "Off" },
                { value: "auto", label: "Auto" },
                { value: "always", label: "Always" },
              ]}
            />
          </Row>
          <Row
            title="Upload clip thumbnail"
            detail="After each upload, try to set the local poster as the YouTube custom thumbnail (verified channels)."
          >
            <Toggle
              checked={config.youtubeUploadThumbnail}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, youtubeUploadThumbnail: v }))}
            />
          </Row>
          {(status.health.queuePending > 0 || status.health.queuePending === 0) && (
            <Row
              title="Upload queue"
              detail={
                status.health.queuePending > 0
                  ? `${status.health.queuePending} clip(s) waiting or uploading. Survives relaunch.`
                  : "Bulk and auto-upload go through a persistent queue."
              }
            >
              <div className="button-row">
                <button
                  className="secondary"
                  onClick={async () => {
                    try {
                      await api.youtubeQueueRetry();
                    } catch (e) {
                      onError(errorText(e));
                    }
                  }}
                >
                  Retry failed
                </button>
                <button className="secondary" onClick={() => api.youtubeQueueClearFinished()}>
                  Clear finished
                </button>
              </div>
            </Row>
          )}
        </div>
      </section>

      <section>
        <h2>Privacy & overlay</h2>
        <div className="group">
          <Row
            title="Privacy mode"
            detail="Pause buffering when a banking, password-manager, or sign-in window is focused."
          >
            <Toggle
              checked={config.privacyMode}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, privacyMode: v }))}
            />
          </Row>
          <Row
            title="Capture for Shorts (9:16)"
            detail="Center-crops the buffer to vertical. Best with Shorts titles set to Auto or Always."
          >
            <Toggle
              checked={config.verticalShortsCapture}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, verticalShortsCapture: v }))}
            />
          </Row>
          <Row
            title="Avatar overlay"
            detail="PNG/JPEG drawn on each frame (bottom-right, Windows). Webcam picture-in-picture is next."
          >
            <div className="button-row">
              <button
                className="secondary"
                onClick={async () => {
                  const picked = await open({
                    multiple: false,
                    filters: [{ name: "Image", extensions: ["png", "jpg", "jpeg", "webp"] }],
                    title: "Choose an avatar image",
                  });
                  if (typeof picked === "string") {
                    updateConfig((cfg) => ({ ...cfg, overlayAvatarPath: picked }));
                  }
                }}
              >
                {config.overlayAvatarPath ? "Change…" : "Choose…"}
              </button>
              {config.overlayAvatarPath && (
                <button
                  className="secondary"
                  onClick={() => updateConfig((cfg) => ({ ...cfg, overlayAvatarPath: null }))}
                >
                  Clear
                </button>
              )}
            </div>
          </Row>
          {config.overlayAvatarPath && (
            <Row title="Overlay size" detail={<span className="path">{config.overlayAvatarPath}</span>}>
              <div className="slider">
                <input
                  type="range"
                  min={8}
                  max={40}
                  step={1}
                  value={config.overlaySizePercent}
                  onChange={(e) =>
                    updateConfig((cfg) => ({ ...cfg, overlaySizePercent: Number(e.target.value) }))
                  }
                />
                <span className="slider-value">{config.overlaySizePercent}%</span>
              </div>
            </Row>
          )}
        </div>
      </section>

      <section>
        <h2>Storage</h2>
        <div className="group">
          <Row title="Save clips to" detail={<span className="path">{config.saveDir}</span>}>
            <div className="button-row">
              <button className="secondary" onClick={() => api.openClipsFolder()}>
                Open
              </button>
              <button
                className="secondary"
                onClick={async () => {
                  const dir = await chooseFolder(config.saveDir);
                  if (dir) updateConfig((cfg) => ({ ...cfg, saveDir: dir }));
                }}
              >
                Change…
              </button>
            </div>
          </Row>
          <Row
            title="Logs"
            detail="Share recordify.log (and recordify.log.1 if present) when reporting capture or encode issues."
          >
            <button
              className="secondary"
              onClick={async () => {
                try {
                  await api.openLogsFolder();
                } catch (e) {
                  onError(errorText(e));
                }
              }}
            >
              Open folder
            </button>
          </Row>
        </div>
      </section>

      <section>
        <h2>General</h2>
        <div className="group">
          <Row title="Start buffering when Recordify opens">
            <Toggle
              checked={config.startCaptureAtLaunch}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, startCaptureAtLaunch: v }))}
            />
          </Row>
          <Row title="Play a sound when a clip is saved">
            <Toggle checked={config.playSoundOnSave} onChange={(v) => updateConfig((cfg) => ({ ...cfg, playSoundOnSave: v }))} />
          </Row>
          <Row
            title={platform === "linux" ? "Screen capture" : "Screen Recording"}
            detail={
              platform === "linux"
                ? "Linux asks via the system picker when buffering starts."
                : platform === "windows"
                  ? "Windows grants display capture automatically; mic is separate."
                  : permissions?.screenRecording === "granted"
                    ? "Allowed."
                    : "Not allowed. Recordify can't capture until you allow it and relaunch."
            }
          >
            {platform !== "macos" || permissions?.screenRecording === "granted" ? (
              <span className="pill ok">{platform === "macos" ? "Allowed" : "Ready"}</span>
            ) : (
              <div className="button-row">
                <button className="secondary" onClick={() => api.openPrivacySettings("screen")}>
                  Open Settings
                </button>
                <button className="secondary" onClick={() => api.relaunch()}>
                  Relaunch
                </button>
              </div>
            )}
          </Row>
          <Row title="Setup assistant" detail="Walk through permissions and basics again.">
            <button className="secondary" onClick={onRerunOnboarding}>
              Run Again
            </button>
          </Row>
        </div>
      </section>
    </div>
  );
}
