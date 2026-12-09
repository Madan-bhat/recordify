import { PointerEvent as ReactPointerEvent, useCallback, useEffect, useRef, useState } from "react";
import { api, AppConfig, ClipInfo, errorText, fileUrl, Toast, TrimMode } from "../api";
import { formatBytes, formatDuration, formatRelative } from "../format";
import { Icon, Segmented } from "./ui";
import { YoutubeUploadSheet } from "./YoutubeUploadSheet";

const MIN_LENGTH = 0.2;
const FRAME = 1 / 60;

type Drag = "in" | "out" | "seek" | null;

export function Editor({
  clip,
  config,
  onClose,
  onChanged,
  onDeleted,
  onOpenSettings,
  toast,
}: {
  clip: ClipInfo;
  config: AppConfig;
  onClose: () => void;
  onChanged: (next: ClipInfo | null) => void;
  onDeleted: () => void;
  onOpenSettings: () => void;
  toast: (t: Toast) => void;
}) {
  const video = useRef<HTMLVideoElement>(null);
  const track = useRef<HTMLDivElement>(null);
  const drag = useRef<Drag>(null);
  const [duration, setDuration] = useState(clip.duration ?? 0);
  const [range, setRange] = useState<[number, number]>([0, clip.duration ?? 0]);
  const [current, setCurrent] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [mode, setMode] = useState<TrimMode>("fast");
  const [exporting, setExporting] = useState(false);
  const [name, setName] = useState(clip.name);
  const [loadError, setLoadError] = useState(false);
  const [youtubeOpen, setYoutubeOpen] = useState(false);
  const rangeRef = useRef(range);
  rangeRef.current = range;

  const trimmed = duration > 0 && (range[0] > 0.01 || range[1] < duration - 0.01);

  // Smooth playhead and loop playback inside the trim range.
  useEffect(() => {
    let frame = 0;
    const tick = () => {
      const v = video.current;
      if (v) {
        const [start, end] = rangeRef.current;
        if (!v.paused && v.currentTime >= end - 0.01) v.currentTime = start;
        setCurrent(v.currentTime);
      }
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, []);

  const seek = useCallback((t: number) => {
    const v = video.current;
    if (!v) return;
    v.currentTime = Math.max(0, Math.min(t, v.duration || t));
    setCurrent(v.currentTime);
  }, []);

  const togglePlay = useCallback(() => {
    const v = video.current;
    if (!v) return;
    if (v.paused) {
      const [start, end] = rangeRef.current;
      if (v.currentTime < start || v.currentTime >= end - 0.02) v.currentTime = start;
      v.play();
    } else {
      v.pause();
    }
  }, []);

  const setIn = useCallback((t: number) => setRange(([, end]) => [Math.max(0, Math.min(t, end - MIN_LENGTH)), end]), []);
  const setOut = useCallback(
    (t: number) => setRange(([start]) => [start, Math.min(duration, Math.max(t, start + MIN_LENGTH))]),
    [duration],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement) return;
      const v = video.current;
      if (!v) return;
      if (e.code === "Space") {
        e.preventDefault();
        togglePlay();
      } else if (e.key === "i") setIn(v.currentTime);
      else if (e.key === "o") setOut(v.currentTime);
      else if (e.key === "ArrowLeft") seek(v.currentTime - (e.shiftKey ? 1 : FRAME));
      else if (e.key === "ArrowRight") seek(v.currentTime + (e.shiftKey ? 1 : FRAME));
      else if (e.key === "Escape") onClose();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [togglePlay, setIn, setOut, seek, onClose]);

  const timeAt = (clientX: number) => {
    const rect = track.current!.getBoundingClientRect();
    return Math.max(0, Math.min(1, (clientX - rect.left) / rect.width)) * duration;
  };

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!duration) return;
    const target = (e.target as HTMLElement).dataset.handle as Drag | undefined;
    drag.current = target ?? "seek";
    (e.currentTarget as HTMLDivElement).setPointerCapture(e.pointerId);
    onPointerMove(e);
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    const t = timeAt(e.clientX);
    if (drag.current === "in") {
      setIn(t);
      seek(Math.min(t, rangeRef.current[1] - MIN_LENGTH));
    } else if (drag.current === "out") {
      setOut(t);
      seek(Math.max(t, rangeRef.current[0] + MIN_LENGTH));
    } else seek(t);
  };
  const onPointerUp = () => {
    drag.current = null;
  };

  const exportClip = async () => {
    setExporting(true);
    video.current?.pause();
    try {
      const path = await api.exportClip(clip.path, range[0], range[1], mode);
      toast({ text: `Exported ${path.split("/").pop()}`, isError: false });
      onChanged(null);
    } catch (e) {
      toast({ text: errorText(e), isError: true });
    } finally {
      setExporting(false);
    }
  };

  const commitName = async () => {
    const trimmedName = name.trim();
    if (!trimmedName || trimmedName === clip.name) {
      setName(clip.name);
      return;
    }
    try {
      const path = await api.renameClip(clip.path, trimmedName);
      const newName = path.split("/").pop()!.replace(/\.[^.]+$/, "");
      onChanged({ ...clip, path, name: newName });
    } catch (e) {
      setName(clip.name);
      toast({ text: errorText(e), isError: true });
    }
  };

  const remove = async () => {
    try {
      await api.deleteClip(clip.path);
      toast({ text: `Moved “${clip.name}” to the Trash`, isError: false });
      onDeleted();
    } catch (e) {
      toast({ text: errorText(e), isError: true });
    }
  };

  const pct = (t: number) => `${duration ? (t / duration) * 100 : 0}%`;

  return (
    <div className="page editor">
      <header className="page-header" data-tauri-drag-region>
        <div className="editor-title">
          <button className="icon-button" title="Back to clips (Esc)" onClick={onClose}>
            <Icon name="back" />
          </button>
          <div>
            <input
              className="name-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              onBlur={commitName}
              onKeyDown={(e) => {
                if (e.key === "Enter") (e.target as HTMLInputElement).blur();
                if (e.key === "Escape") {
                  setName(clip.name);
                  (e.target as HTMLInputElement).blur();
                }
              }}
              spellCheck={false}
            />
            <p className="subtitle">
              {formatRelative(clip.modifiedMs)} · {formatBytes(clip.size)} · {formatDuration(duration, true)}
            </p>
          </div>
        </div>
        <div className="header-actions">
          <button className="secondary" onClick={() => setYoutubeOpen(true)}>
            <Icon name="youtube" size={16} /> YouTube
          </button>
          <button className="secondary" onClick={() => api.revealClip(clip.path)}>
            <Icon name="finder" size={16} /> Show in Finder
          </button>
          <button className="secondary danger" onClick={remove}>
            <Icon name="trash" size={16} /> Delete
          </button>
        </div>
      </header>

      {youtubeOpen && (
        <YoutubeUploadSheet
          clip={clip}
          config={config}
          range={range}
          trimmed={trimmed}
          trimMode={mode}
          onClose={() => setYoutubeOpen(false)}
          onToast={toast}
          onOpenSettings={onOpenSettings}
        />
      )}

      <div className="player">
        {loadError ? (
          <div className="player-error">This clip can't be played.</div>
        ) : (
          <video
            ref={video}
            src={fileUrl(clip.path)}
            preload="auto"
            onClick={togglePlay}
            onLoadedMetadata={(e) => {
              const d = e.currentTarget.duration;
              if (Number.isFinite(d)) {
                setDuration(d);
                setRange(([start, end]) => [start, end > 0 && end <= d ? end : d]);
              }
            }}
            onPlay={() => setPlaying(true)}
            onPause={() => setPlaying(false)}
            onError={() => setLoadError(true)}
          />
        )}
      </div>

      <div className="transport">
        <button className="play-button" onClick={togglePlay} title="Play/Pause (Space)">
          <Icon name={playing ? "pause" : "play"} size={20} />
        </button>
        <div className="time">
          {formatDuration(current, true)} <span className="muted">/ {formatDuration(duration, true)}</span>
        </div>
        <div
          className="timeline"
          ref={track}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
        >
          <div className="timeline-track" />
          <div className="timeline-dim" style={{ left: 0, width: pct(range[0]) }} />
          <div className="timeline-dim" style={{ left: pct(range[1]), right: 0 }} />
          <div className="timeline-range" style={{ left: pct(range[0]), width: `calc(${pct(range[1])} - ${pct(range[0])})` }}>
            <div className="handle in" data-handle="in" title="Drag to set start (I)" />
            <div className="handle out" data-handle="out" title="Drag to set end (O)" />
          </div>
          <div className="playhead" style={{ left: pct(current) }} />
        </div>
      </div>

      <div className="trim-bar">
        <div className="trim-fields">
          <button className="secondary small" onClick={() => setIn(current)} title="Set start at playhead (I)">
            Start {formatDuration(range[0], true)}
          </button>
          <button className="secondary small" onClick={() => setOut(current)} title="Set end at playhead (O)">
            End {formatDuration(range[1], true)}
          </button>
          <span className="muted">Length {formatDuration(range[1] - range[0], true)}</span>
          {trimmed && (
            <button className="link" onClick={() => setRange([0, duration])}>
              Reset
            </button>
          )}
        </div>
        <div className="export-controls">
          <Segmented
            value={mode}
            onChange={setMode}
            options={[
              { value: "fast", label: "Fast" },
              { value: "precise", label: "Precise" },
            ]}
          />
          <button className="primary" disabled={!trimmed || exporting} onClick={exportClip}>
            <Icon name="scissors" size={16} />
            {exporting ? "Exporting…" : "Export Trim"}
          </button>
        </div>
      </div>
      <p className="hint">
        {mode === "fast"
          ? "Fast copies the video without re-encoding. It's instant, but a few apps that ignore MP4 edit lists may show up to a second of extra footage at the start."
          : "Precise re-encodes the trimmed range so every player starts on the exact frame. Takes a few seconds."}{" "}
        The original clip is kept.
      </p>
    </div>
  );
}
