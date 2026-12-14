import { ReactNode, useEffect, useState } from "react";
import { api, CaptureSource, Platform, SourceList, SourceOption } from "../api";
import { hotkeyFromEvent, hotkeyParts } from "../format";

const paths: Record<string, ReactNode> = {
  clips: <path d="M4 6.5A2.5 2.5 0 0 1 6.5 4h11A2.5 2.5 0 0 1 20 6.5v11a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17.5v-11ZM10 9.2v5.6l4.6-2.8L10 9.2Z" />,
  settings: <path d="M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Zm8 3.5-.02-.64 1.77-1.4-1.9-3.3-2.12.78a8 8 0 0 0-1.1-.64L16.3 4.6h-3.8l-.34 2.2c-.39.18-.76.4-1.1.64l-2.12-.78-1.9 3.3 1.77 1.4a8 8 0 0 0 0 1.28l-1.77 1.4 1.9 3.3 2.12-.78c.34.25.71.46 1.1.64l.34 2.2h3.8l.33-2.2c.4-.18.77-.4 1.11-.64l2.12.78 1.9-3.3-1.77-1.4.02-.64Z" />,
  play: <path d="M8 5.5v13l10.5-6.5L8 5.5Z" />,
  pause: <path d="M7 5h3.5v14H7V5Zm6.5 0H17v14h-3.5V5Z" />,
  record: <circle cx="12" cy="12" r="6" />,
  stop: <rect x="6.5" y="6.5" width="11" height="11" rx="2" />,
  save: <path d="M12 4v10m0 0-4-4m4 4 4-4M5 18.5h14" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />,
  back: <path d="M14.5 6 8.5 12l6 6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />,
  trash: <path d="M9 4h6m-9 3h12m-1.5 0-.7 11.2a2 2 0 0 1-2 1.8H9.2a2 2 0 0 1-2-1.8L6.5 7m3.5 3.5v6m4-6v6" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />,
  folder: <path d="M3.5 7.5A2 2 0 0 1 5.5 5.5h4l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-10Z" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round" />,
  refresh: <path d="M19 12a7 7 0 1 1-2.05-4.95M19 5v4h-4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />,
  scissors: <path d="M8.5 8.5 19 19M8.5 15.5 19 5M9.5 6.5a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Zm0 11a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Z" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />,
  check: <path d="m5.5 12.5 4 4 9-9" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />,
  close: <path d="m7 7 10 10M17 7 7 17" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />,
  display: <path d="M4 5.5h16a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1Zm5 14.5h6m-3-3.5V20" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />,
  window: <path d="M4.5 5h15A1.5 1.5 0 0 1 21 6.5v11a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5v-11A1.5 1.5 0 0 1 4.5 5ZM3 9h18" fill="none" stroke="currentColor" strokeWidth="1.7" />,
  mic: <path d="M12 3.5a3 3 0 0 1 3 3V12a3 3 0 1 1-6 0V6.5a3 3 0 0 1 3-3ZM6.5 11.5a5.5 5.5 0 0 0 11 0M12 17v3.5" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />,
  speaker: <path d="M4 9.5h3l4.5-4v13L7 14.5H4v-5Zm11.5-.5a4 4 0 0 1 0 6m2.5-8.5a7.5 7.5 0 0 1 0 11" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />,
  keyboard: <path d="M3.5 6.5h17a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-17a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1ZM7 14h10M6.5 10h1m3 0h1m3 0h1m3 0h1" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />,
  shield: <path d="M12 3.5 19 6v5.5c0 4.2-2.9 7.6-7 9-4.1-1.4-7-4.8-7-9V6l7-2.5Z" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round" />,
  pencil: <path d="m14.5 5.5 4 4M4.5 19.5l1-4.5L16 4.5a1.4 1.4 0 0 1 2 0l1.5 1.5a1.4 1.4 0 0 1 0 2L9 18.5l-4.5 1Z" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round" />,
  finder: <path d="M4 5.5h16v13H4v-13Zm5 4v1.5m6-1.5v1.5M8.5 15c2 1.3 5 1.3 7 0" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />,
  youtube: (
    <path d="M22.5 8.2a2.7 2.7 0 0 0-1.9-1.9C18.9 6 12 6 12 6s-6.9 0-8.6.3A2.7 2.7 0 0 0 1.5 8.2 28 28 0 0 0 1.2 12a28 28 0 0 0 .3 3.8 2.7 2.7 0 0 0 1.9 1.9C5.1 18 12 18 12 18s6.9 0 8.6-.3a2.7 2.7 0 0 0 1.9-1.9 28 28 0 0 0 .3-3.8 28 28 0 0 0-.3-3.8ZM10 14.6V9.4L15.2 12 10 14.6Z" />
  ),
};

export function Icon({ name, size = 18 }: { name: keyof typeof paths | string; size?: number }) {
  return (
    <svg className="icon" width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden>
      {paths[name]}
    </svg>
  );
}

export function Toggle({ checked, onChange, disabled }: { checked: boolean; onChange: (v: boolean) => void; disabled?: boolean }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      className={`toggle ${checked ? "on" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span />
    </button>
  );
}

export function Segmented<T extends string | number>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
}) {
  return (
    <div className="segmented">
      {options.map((o) => (
        <button key={String(o.value)} className={o.value === value ? "active" : ""} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

export function Row({ title, detail, children }: { title: string; detail?: ReactNode; children: ReactNode }) {
  return (
    <div className="row">
      <div className="row-text">
        <div className="row-title">{title}</div>
        {detail && <div className="row-detail">{detail}</div>}
      </div>
      <div className="row-control">{children}</div>
    </div>
  );
}

export function Keycaps({ hotkey }: { hotkey: string }) {
  return (
    <span className="keycaps">
      {hotkeyParts(hotkey).map((k, i) => (
        <kbd key={i}>{k}</kbd>
      ))}
    </span>
  );
}

export function HotkeyRecorder({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const [recording, setRecording] = useState(false);
  const [platform, setPlatform] = useState<Platform | null>(null);

  useEffect(() => {
    api.getPlatform().then(setPlatform).catch(() => setPlatform(null));
  }, []);

  useEffect(() => {
    if (!recording || platform === null) return;
    let cancelled = false;
    const assigned = { current: false };
    const finish = (hotkey: string | null) => {
      if (cancelled) return;
      if (hotkey) {
        assigned.current = true;
        onChange(hotkey); // setConfig re-registers the new shortcut
      }
      setRecording(false);
    };

    void api.pauseHotkey().catch(() => {});

    // Windows: native poll — WebView2 eats many Ctrl+Shift+* chords before keydown fires.
    if (platform === "windows") {
      void api
        .captureHotkey()
        .then((hotkey) => finish(hotkey))
        .catch(() => finish(null));
      return () => {
        cancelled = true;
        void api.cancelHotkeyCapture().catch(() => {});
        if (!assigned.current) void api.resumeHotkey().catch(() => {});
      };
    }

    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape" && !e.metaKey && !e.altKey && !e.ctrlKey && !e.shiftKey) {
        finish(null);
        return;
      }
      const hotkey = hotkeyFromEvent(e);
      if (hotkey) finish(hotkey);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("keyup", onKey, true);
    return () => {
      cancelled = true;
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("keyup", onKey, true);
      if (!assigned.current) void api.resumeHotkey().catch(() => {});
    };
  }, [recording, onChange, platform]);

  return (
    <button
      className={`hotkey-recorder ${recording ? "recording" : ""}`}
      onClick={() => {
        if (recording) {
          void api.cancelHotkeyCapture().catch(() => {});
          setRecording(false);
        } else {
          setRecording(true);
        }
      }}
    >
      {recording ? <span className="muted">Press a shortcut… (Esc to cancel)</span> : <Keycaps hotkey={value} />}
    </button>
  );
}

const sameSource = (a: CaptureSource | null, b: CaptureSource | null) => {
  if (!a || !b) return a === b;
  if (a.kind === "display" && b.kind === "display") return a.id === b.id;
  if (a.kind === "window" && b.kind === "window") return a.id === b.id || (a.bundleId === b.bundleId && a.title === b.title);
  if (a.kind === "portal" && b.kind === "portal") return a.restoreToken === b.restoreToken;
  return false;
};

export function SourcePicker({
  value,
  onChange,
  onError,
}: {
  value: CaptureSource | null;
  onChange: (s: CaptureSource | null) => void;
  onError: (text: string) => void;
}) {
  const [sources, setSources] = useState<SourceList | null>(null);
  const [loading, setLoading] = useState(false);
  const load = () => {
    setLoading(true);
    api
      .listSources()
      .then(setSources)
      .catch((e) => onError(String(e)))
      .finally(() => setLoading(false));
  };
  useEffect(load, []);

  const options: SourceOption[] = [...(sources?.displays ?? []), ...(sources?.windows ?? [])];
  const selectedIndex = options.findIndex((o) => sameSource(o.source, value));
  const missing = value && selectedIndex < 0 && sources;
  return (
    <div className="source-picker">
      <select
        value={value === null ? "main" : selectedIndex >= 0 ? String(selectedIndex) : "missing"}
        onChange={(e) => {
          const v = e.target.value;
          if (v === "main") onChange(null);
          else if (v !== "missing") onChange(options[Number(v)].source);
        }}
      >
        <option value="main">Main display / system picker</option>
        {missing && (
          <option value="missing">
            {value.kind === "window"
              ? (value.title ?? value.bundleId ?? "Window")
              : value.kind === "portal"
                ? "Screen (portal)"
                : "Display"}{" "}
            (unavailable)
          </option>
        )}
        {sources && sources.displays.length > 0 && (
          <optgroup label="Displays">
            {sources.displays.map((o, i) => (
              <option key={`d${i}`} value={String(i)}>
                {o.name} — {o.detail}
              </option>
            ))}
          </optgroup>
        )}
        {sources && sources.windows.length > 0 && (
          <optgroup label="Windows">
            {sources.windows.map((o, i) => (
              <option key={`w${i}`} value={String(sources.displays.length + i)}>
                {o.name}
              </option>
            ))}
          </optgroup>
        )}
      </select>
      <button className="icon-button" title="Refresh list" onClick={load} disabled={loading}>
        <span className={loading ? "spin" : ""}>
          <Icon name="refresh" size={16} />
        </span>
      </button>
    </div>
  );
}
