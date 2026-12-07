import { api, isActive, StatusSnapshot } from "../api";
import { formatBytes } from "../format";
import { Icon, Keycaps } from "./ui";

export type View = "clips" | "settings";

function statusText(s: StatusSnapshot): { label: string; tone: "live" | "idle" | "warn" | "error"; detail?: string } {
  switch (s.status.state) {
    case "recording":
      return { label: "Buffering", tone: "live" };
    case "starting":
      return { label: "Starting…", tone: "warn" };
    case "waiting":
      return { label: "Paused", tone: "warn", detail: s.status.message };
    case "error":
      return { label: "Stopped", tone: "error", detail: s.status.message };
    default:
      return { label: "Not buffering", tone: "idle" };
  }
}

export function Sidebar({
  view,
  onNavigate,
  status,
  clipCount,
}: {
  view: View;
  onNavigate: (v: View) => void;
  status: StatusSnapshot;
  clipCount: number;
}) {
  const active = isActive(status.status);
  const { label, tone, detail } = statusText(status);
  const fill = Math.min(1, status.stats.bufferedSeconds / Math.max(1, status.bufferSeconds));
  const canSave = status.stats.bufferedSeconds > 0.5;

  return (
    <aside className="sidebar">
      <div className="titlebar-space" data-tauri-drag-region />
      <div className="brand" data-tauri-drag-region>
        <img src="/logo.svg" alt="" width={26} height={26} />
        <span>Recordify</span>
      </div>
      <nav>
        <button className={view === "clips" ? "active" : ""} onClick={() => onNavigate("clips")}>
          <Icon name="clips" />
          <span>Clips</span>
          {clipCount > 0 && <span className="count">{clipCount}</span>}
        </button>
        <button className={view === "settings" ? "active" : ""} onClick={() => onNavigate("settings")}>
          <Icon name="settings" />
          <span>Settings</span>
        </button>
      </nav>

      <div className="capture-card">
        <div className="capture-head">
          <span className={`dot ${tone}`} />
          <span className="capture-label">{label}</span>
          {status.info && <span className="capture-source">{status.info.sourceLabel}</span>}
        </div>
        {detail && <div className="capture-detail">{detail}</div>}
        <div className="meter" title={`${status.stats.bufferedSeconds.toFixed(1)} of ${status.bufferSeconds} seconds buffered`}>
          <div className="meter-fill" style={{ width: `${fill * 100}%` }} />
        </div>
        <div className="meter-legend">
          <span>{active ? `${Math.floor(status.stats.bufferedSeconds)}s / ${status.bufferSeconds}s` : `${status.bufferSeconds}s buffer`}</span>
          {active && <span>{formatBytes(status.stats.videoBytes + status.stats.audioBytes)}</span>}
        </div>
        <button className="primary save-button" disabled={!canSave} onClick={() => api.saveClip()}>
          <Icon name="save" size={16} />
          {status.savesInFlight > 0 ? "Saving…" : "Save Clip"}
        </button>
        <div className="save-hint">
          <Keycaps hotkey={status.hotkey} />
          {!status.hotkeyRegistered && <span className="warn-text">Shortcut unavailable</span>}
        </div>
        <button className="ghost toggle-capture" onClick={() => (active ? api.stopCapture() : api.startCapture())}>
          <Icon name={active ? "stop" : "record"} size={14} />
          {active ? "Stop buffering" : "Start buffering"}
        </button>
      </div>
    </aside>
  );
}
