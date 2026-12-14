export function formatDuration(seconds: number | null | undefined, precise = false): string {
  if (seconds == null || !Number.isFinite(seconds)) return "–:––";
  const total = Math.max(0, seconds);
  const m = Math.floor(total / 60);
  const s = total - m * 60;
  if (precise) return `${m}:${s.toFixed(2).padStart(5, "0")}`;
  return `${m}:${Math.floor(s).toString().padStart(2, "0")}`;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1e6) return `${Math.max(1, Math.round(bytes / 1e3))} KB`;
  if (bytes < 1e9) return `${(bytes / 1e6).toFixed(bytes < 1e7 ? 1 : 0)} MB`;
  return `${(bytes / 1e9).toFixed(1)} GB`;
}

export function formatRelative(ms: number): string {
  const diff = (Date.now() - ms) / 1000;
  if (diff < 60) return "Just now";
  if (diff < 3600) return `${Math.floor(diff / 60)} min ago`;
  const date = new Date(ms);
  const today = new Date();
  const time = date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (date.toDateString() === today.toDateString()) return `Today, ${time}`;
  const yesterday = new Date(today.getTime() - 86_400_000);
  if (date.toDateString() === yesterday.toDateString()) return `Yesterday, ${time}`;
  return date.toLocaleDateString([], { month: "short", day: "numeric", year: date.getFullYear() === today.getFullYear() ? undefined : "numeric" });
}

const SYMBOLS: Record<string, string> = {
  cmd: "⌘", command: "⌘", super: "⌘", cmdorctrl: "⌘", commandorcontrol: "⌘",
  ctrl: "⌃", control: "⌃", alt: "⌥", option: "⌥", shift: "⇧",
  space: "Space", enter: "↩", escape: "⎋", backspace: "⌫", tab: "⇥",
  arrowup: "↑", arrowdown: "↓", arrowleft: "←", arrowright: "→",
};

/** `Alt+Shift+KeyS` → `["⌥", "⇧", "S"]` */
export function hotkeyParts(hotkey: string): string[] {
  return hotkey
    .split("+")
    .map((part) => SYMBOLS[part.toLowerCase()] ?? part.replace(/^Key/, "").replace(/^Digit/, ""));
}

export const hotkeyLabel = (hotkey: string) => hotkeyParts(hotkey).join("");

const MODIFIER_CODES = new Set(["ShiftLeft", "ShiftRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight", "ControlLeft", "ControlRight"]);

/** Builds a global-shortcut string from a key event, or null while only modifiers are held. */
export function hotkeyFromEvent(e: KeyboardEvent): string | null {
  if (MODIFIER_CODES.has(e.code)) return null;
  const mods: string[] = [];
  if (e.metaKey) mods.push("Cmd");
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  const isFunctionKey = /^F\d{1,2}$/.test(e.code);
  if (mods.length === 0 && !isFunctionKey) return null;
  // Prefer `S` over `KeyS` — matches global-shortcut / RegisterHotKey forms.
  const key = e.code.replace(/^Key([A-Z])$/, "$1").replace(/^Digit([0-9])$/, "$1");
  return [...mods, key].join("+");
}
