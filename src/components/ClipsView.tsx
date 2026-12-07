import { useMemo, useState } from "react";
import { api, ClipInfo, errorText, fileUrl, StatusSnapshot, Toast } from "../api";
import { formatBytes, formatDuration, formatRelative } from "../format";
import { Icon, Keycaps } from "./ui";

export function ClipsView({
  clips,
  status,
  onOpen,
  toast,
}: {
  clips: ClipInfo[] | null;
  status: StatusSnapshot;
  onOpen: (clip: ClipInfo) => void;
  toast: (t: Toast) => void;
}) {
  const [query, setQuery] = useState("");
  const [brokenThumbs, setBrokenThumbs] = useState<Set<string>>(() => new Set());
  const filtered = useMemo(
    () => (clips ?? []).filter((c) => c.name.toLowerCase().includes(query.trim().toLowerCase())),
    [clips, query],
  );
  const totalBytes = (clips ?? []).reduce((sum, c) => sum + c.size, 0);

  const remove = async (clip: ClipInfo) => {
    try {
      await api.deleteClip(clip.path);
      toast({ text: `Moved “${clip.name}” to the Trash`, isError: false });
    } catch (e) {
      toast({ text: errorText(e), isError: true });
    }
  };

  return (
    <div className="page">
      <header className="page-header" data-tauri-drag-region>
        <div data-tauri-drag-region>
          <h1>Clips</h1>
          <p className="subtitle">
            {clips ? `${clips.length} clip${clips.length === 1 ? "" : "s"} · ${formatBytes(totalBytes)}` : "Loading…"}
          </p>
        </div>
        <div className="header-actions">
          <input className="search" placeholder="Search clips" value={query} onChange={(e) => setQuery(e.target.value)} />
          <button className="secondary" onClick={() => api.openClipsFolder()}>
            <Icon name="folder" size={16} /> Open Folder
          </button>
        </div>
      </header>

      {clips && clips.length === 0 ? (
        <div className="empty">
          <div className="empty-art">
            <Icon name="clips" size={40} />
          </div>
          <h2>No clips yet</h2>
          <p>
            Recordify keeps the last {status.bufferSeconds} seconds in memory. Press <Keycaps hotkey={status.hotkey} /> anytime
            to save them.
          </p>
          {status.status.state !== "recording" && (
            <button className="primary" onClick={() => api.startCapture()}>
              <Icon name="record" size={14} /> Start buffering
            </button>
          )}
        </div>
      ) : (
        <div className="grid">
          {filtered.map((clip) => (
            <article key={clip.path} className="card" onClick={() => onOpen(clip)}>
              <div className="thumb">
                {clip.thumbnail && !brokenThumbs.has(clip.path) ? (
                  <img
                    src={`${fileUrl(clip.thumbnail)}?v=${clip.modifiedMs}`}
                    alt=""
                    loading="lazy"
                    draggable={false}
                    onError={() => setBrokenThumbs((s) => new Set(s).add(clip.path))}
                  />
                ) : (
                  <div className="thumb-placeholder">
                    <Icon name="clips" size={28} />
                  </div>
                )}
                <span className="badge">{formatDuration(clip.duration)}</span>
                <div className="card-actions" onClick={(e) => e.stopPropagation()}>
                  <button className="icon-button" title="Show in Finder" onClick={() => api.revealClip(clip.path)}>
                    <Icon name="finder" size={15} />
                  </button>
                  <button className="icon-button danger" title="Move to Trash" onClick={() => remove(clip)}>
                    <Icon name="trash" size={15} />
                  </button>
                </div>
                <div className="play-overlay">
                  <Icon name="play" size={26} />
                </div>
              </div>
              <div className="card-body">
                <div className="card-title" title={clip.name}>
                  {clip.name}
                </div>
                <div className="card-meta">
                  {formatRelative(clip.modifiedMs)} · {formatBytes(clip.size)}
                </div>
              </div>
            </article>
          ))}
        </div>
      )}
    </div>
  );
}
