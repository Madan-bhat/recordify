import { listen } from "@tauri-apps/api/event";
import { useEffect, useMemo, useState } from "react";
import {
  api,
  AppConfig,
  ClipInfo,
  errorText,
  fileUrl,
  StatusSnapshot,
  Toast,
  YoutubeUploadProgress,
} from "../api";
import { formatBytes, formatDuration, formatRelative } from "../format";
import { Icon, Keycaps } from "./ui";

export function ClipsView({
  clips,
  status,
  config,
  onOpen,
  toast,
}: {
  clips: ClipInfo[] | null;
  status: StatusSnapshot;
  config: AppConfig;
  onOpen: (clip: ClipInfo) => void;
  toast: (t: Toast) => void;
}) {
  const [query, setQuery] = useState("");
  const [brokenThumbs, setBrokenThumbs] = useState<Set<string>>(() => new Set());
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [selecting, setSelecting] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [bulkProgress, setBulkProgress] = useState<string | null>(null);
  const filtered = useMemo(
    () => (clips ?? []).filter((c) => c.name.toLowerCase().includes(query.trim().toLowerCase())),
    [clips, query],
  );
  const totalBytes = (clips ?? []).reduce((sum, c) => sum + c.size, 0);
  const allFilteredSelected = filtered.length > 0 && filtered.every((c) => selected.has(c.path));

  useEffect(() => {
    if (!uploading) return;
    const unlisten = listen<YoutubeUploadProgress>("youtube-upload-progress", (event) => {
      const p = event.payload;
      if (p.phase.startsWith("bulk:")) {
        setBulkProgress(p.phase.slice("bulk:".length));
      } else if (p.totalBytes > 0) {
        setBulkProgress(`${Math.round(p.percent)}%`);
      }
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, [uploading]);

  const toggle = (path: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const selectAllFiltered = () => {
    setSelected((prev) => {
      const next = new Set(prev);
      for (const clip of filtered) next.add(clip.path);
      return next;
    });
  };

  const clearSelection = () => setSelected(new Set());

  const remove = async (clip: ClipInfo) => {
    try {
      await api.deleteClip(clip.path);
      setSelected((prev) => {
        const next = new Set(prev);
        next.delete(clip.path);
        return next;
      });
      toast({ text: `Moved “${clip.name}” to the Trash`, isError: false });
    } catch (e) {
      toast({ text: errorText(e), isError: true });
    }
  };

  const bulkUpload = async () => {
    const paths = [...selected];
    if (!paths.length) return;
    if (paths.length > 20) {
      const ok = window.confirm(
        `Upload ${paths.length} clips to YouTube?\n\nYour Google Cloud project defaults to about 100 API uploads per day (shared across every channel that uses this app). YouTube also has a separate per-channel daily cap that isn’t published. Extra clips may fail until tomorrow or until you raise quota.`,
      );
      if (!ok) return;
    }
    setUploading(true);
    setBulkProgress(`0/${paths.length}`);
    try {
      const result = await api.youtubeUploadMany(paths, config.youtubeUploadPrivacy, config.openYoutubeStudioAfterUpload);
      const skipped = result.skipped ?? 0;
      const parts = [`Uploaded ${result.uploaded}`];
      if (result.failed) parts.push(`failed ${result.failed}`);
      if (skipped) parts.push(`skipped ${skipped}`);
      const detail = result.stoppedReason ? ` — ${result.stoppedReason}` : "";
      const firstError = result.items.find((i) => !i.ok && i.error && !i.error.startsWith("Skipped:"))?.error;
      toast({
        text: `${parts.join(", ")}${detail}${!result.stoppedReason && firstError ? ` — ${firstError}` : ""}`,
        isError: result.uploaded === 0,
      });
      setSelected(new Set());
      setSelecting(false);
    } catch (e) {
      toast({ text: errorText(e), isError: true });
    } finally {
      setUploading(false);
      setBulkProgress(null);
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
          {selecting ? (
            <>
              <button
                className="secondary"
                disabled={!filtered.length || uploading}
                onClick={() => (allFilteredSelected ? clearSelection() : selectAllFiltered())}
              >
                {allFilteredSelected ? "Deselect all" : "Select all"}
              </button>
              <button className="secondary" disabled={!selected.size || uploading} onClick={bulkUpload}>
                <Icon name="youtube" size={16} />
                {uploading
                  ? `Uploading ${bulkProgress ?? "…"}`
                  : `Upload ${selected.size || ""}`.trim()}
              </button>
              <button
                className="secondary"
                disabled={uploading}
                onClick={() => {
                  setSelecting(false);
                  setSelected(new Set());
                }}
              >
                Cancel
              </button>
            </>
          ) : (
            <>
              <button
                className="secondary"
                disabled={!clips?.length}
                onClick={() => setSelecting(true)}
                title="Select clips to upload to YouTube"
              >
                <Icon name="youtube" size={16} /> Bulk upload
              </button>
              <button className="secondary" onClick={() => api.openClipsFolder()}>
                <Icon name="folder" size={16} /> Open Folder
              </button>
            </>
          )}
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
          {filtered.map((clip) => {
            const isSelected = selected.has(clip.path);
            return (
              <article
                key={clip.path}
                className={`card ${selecting && isSelected ? "selected" : ""}`}
                onClick={() => (selecting ? toggle(clip.path) : onOpen(clip))}
              >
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
                  {selecting && (
                    <label className="select-check" onClick={(e) => e.stopPropagation()}>
                      <input type="checkbox" checked={isSelected} onChange={() => toggle(clip.path)} />
                    </label>
                  )}
                  <span className="badge">{formatDuration(clip.duration)}</span>
                  {!selecting && (
                    <div className="card-actions" onClick={(e) => e.stopPropagation()}>
                      <button className="icon-button" title="Show in Finder" onClick={() => api.revealClip(clip.path)}>
                        <Icon name="finder" size={15} />
                      </button>
                      <button className="icon-button danger" title="Move to Trash" onClick={() => remove(clip)}>
                        <Icon name="trash" size={15} />
                      </button>
                    </div>
                  )}
                  {!selecting && (
                    <div className="play-overlay">
                      <Icon name="play" size={26} />
                    </div>
                  )}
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
            );
          })}
        </div>
      )}
    </div>
  );
}
