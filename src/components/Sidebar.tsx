import { useEffect, useState } from "react";
import { api, isActive, Platform, StatusSnapshot } from "../api";
import { Icon, Keycaps } from "./ui";

export type View = "clips" | "settings";

function statusLabel(s: StatusSnapshot): string {
  switch (s.status.state) {
    case "recording":
      return `Buffering · ${Math.floor(s.stats.bufferedSeconds)}s / ${s.bufferSeconds}s`;
    case "starting":
      return "Starting…";
    case "waiting":
      return s.status.message || "Paused";
    case "error":
      return s.status.message || "Stopped";
    default:
      return `Not buffering · ${s.bufferSeconds}s`;
  }
}

export function Masthead({
  view,
  onNavigate,
  status,
}: {
  view: View;
  onNavigate: (v: View) => void;
  status: StatusSnapshot;
  clipCount?: number;
}) {
  const active = isActive(status.status);
  const canSave = status.stats.bufferedSeconds > 0.5;
  const [platform, setPlatform] = useState<Platform | null>(null);

  useEffect(() => {
    api.getPlatform().then(setPlatform).catch(() => setPlatform(null));
  }, []);

  return (
    <header className={`masthead ${platform === "macos" ? "macos" : ""}`}>
      <div className="masthead-inner" data-tauri-drag-region>
        <div className="masthead-brand" data-tauri-drag-region>
          <img src="/logo.svg" alt="" width={22} height={22} />
          <span className="brand-name">Recordify</span>
        </div>

        <nav className="masthead-tabs" aria-label="Primary">
          <button
            type="button"
            role="tab"
            aria-selected={view === "clips"}
            className={view === "clips" ? "active" : ""}
            onClick={() => onNavigate("clips")}
          >
            Clips
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={view === "settings"}
            className={view === "settings" ? "active" : ""}
            onClick={() => onNavigate("settings")}
          >
            Settings
          </button>
        </nav>

        <div className="masthead-actions">
          <span className="status-mono" title={status.health.resolution ?? undefined}>
            {statusLabel(status)}
          </span>
          {!status.hotkeyRegistered && <span className="warn-text">Shortcut unavailable</span>}
          <button type="button" className="secondary" disabled={!canSave} onClick={() => api.saveClip()}>
            <Icon name="save" size={15} />
            {status.savesInFlight > 0 ? "Saving…" : "Save Clip"}
          </button>
          <button
            type="button"
            className="ghost compact"
            onClick={() => (active ? api.stopCapture() : api.startCapture())}
            title={active ? "Stop buffering" : "Start buffering"}
          >
            <Icon name={active ? "stop" : "record"} size={14} />
            {active ? "Stop" : "Start"}
          </button>
          <span className="hotkey-inline">
            <Keycaps hotkey={status.hotkey} />
          </span>
        </div>
      </div>
    </header>
  );
}

/** @deprecated use Masthead */
export const Sidebar = Masthead;
