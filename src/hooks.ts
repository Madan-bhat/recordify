import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, AppConfig, ClipInfo, errorText, StatusSnapshot, Toast } from "./api";

function useTauriEvent<T>(name: string, handler: (payload: T) => void) {
  const ref = useRef(handler);
  ref.current = handler;
  useEffect(() => {
    const unlisten = listen<T>(name, (e) => ref.current(e.payload));
    return () => {
      unlisten.then((f) => f());
    };
  }, [name]);
}

/** Live capture status: refreshed on backend events and polled while the window is visible. */
export function useStatus(): StatusSnapshot | null {
  const [status, setStatus] = useState<StatusSnapshot | null>(null);
  const refresh = useCallback(() => {
    api.getStatus().then(setStatus).catch(() => {});
  }, []);
  useTauriEvent("status-changed", refresh);
  useEffect(() => {
    refresh();
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") refresh();
    }, 500);
    return () => clearInterval(timer);
  }, [refresh]);
  return status;
}

export function useConfig(onError: (text: string) => void) {
  const [config, setConfig] = useState<AppConfig | null>(null);
  const latest = useRef<AppConfig | null>(null);
  useEffect(() => {
    api.getConfig().then((c) => {
      latest.current = c;
      setConfig(c);
    });
  }, []);
  const update = useCallback(
    async (change: (c: AppConfig) => AppConfig) => {
      if (!latest.current) return;
      const next = change(latest.current);
      latest.current = next;
      setConfig(next);
      try {
        const saved = await api.setConfig(next);
        latest.current = saved;
        setConfig(saved);
      } catch (e) {
        onError(errorText(e));
        const fresh = await api.getConfig();
        latest.current = fresh;
        setConfig(fresh);
      }
    },
    [onError],
  );
  return [config, update] as const;
}

export interface ToastItem extends Toast {
  id: number;
}

export function useToasts() {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const nextId = useRef(1);
  const push = useCallback((toast: Toast) => {
    const id = nextId.current++;
    setToasts((list) => [...list.slice(-3), { ...toast, id }]);
    setTimeout(() => setToasts((list) => list.filter((t) => t.id !== id)), toast.isError ? 7000 : 3500);
  }, []);
  useTauriEvent<Toast>("toast", push);
  const dismiss = useCallback((id: number) => setToasts((list) => list.filter((t) => t.id !== id)), []);
  return { toasts, push, dismiss };
}

export function useClips() {
  const [clips, setClips] = useState<ClipInfo[] | null>(null);
  const refresh = useCallback(() => {
    api.listClips().then(setClips).catch(() => setClips([]));
  }, []);
  useTauriEvent("clips-changed", refresh);
  useEffect(refresh, [refresh]);
  useEffect(() => {
    const onFocus = () => refresh();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refresh]);
  return [clips, refresh] as const;
}
