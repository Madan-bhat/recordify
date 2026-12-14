import { useCallback, useEffect, useState } from "react";
import { ClipInfo } from "./api";
import { useClips, useConfig, useStatus, useToasts } from "./hooks";
import { Masthead, View } from "./components/Sidebar";
import { ClipsView } from "./components/ClipsView";
import { Editor } from "./components/Editor";
import { SettingsView } from "./components/SettingsView";
import { Onboarding } from "./components/Onboarding";
import { Toasts } from "./components/Toasts";
import { applyTheme } from "./theme";

export default function App() {
  const { toasts, push, dismiss } = useToasts();
  const showError = useCallback((text: string) => push({ text, isError: true }), [push]);
  const [config, updateConfig] = useConfig(showError);
  const status = useStatus();
  const [clips, refreshClips] = useClips();
  const [view, setView] = useState<View>("clips");
  const [editing, setEditing] = useState<ClipInfo | null>(null);
  const [rerunOnboarding, setRerunOnboarding] = useState(false);

  useEffect(() => {
    if (!config) return;
    applyTheme(config.theme);
    if (config.theme !== "system") return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = () => applyTheme("system");
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, [config?.theme]);

  if (!config || !status) return <div className="loading" />;

  if (!config.onboardingComplete || rerunOnboarding) {
    return (
      <>
        <Onboarding
          config={config}
          updateConfig={updateConfig}
          onError={showError}
          onDone={() => {
            setRerunOnboarding(false);
            setView("clips");
          }}
        />
        <Toasts toasts={toasts} onDismiss={dismiss} />
      </>
    );
  }

  return (
    <div className="app">
      <Masthead
        view={editing ? "clips" : view}
        onNavigate={(v) => {
          setEditing(null);
          setView(v);
        }}
        status={status}
        clipCount={clips?.length ?? 0}
      />
      <main className="content">
        {editing ? (
          <Editor
            key={editing.path}
            clip={editing}
            config={config}
            onClose={() => setEditing(null)}
            onChanged={(next) => {
              refreshClips();
              if (next) setEditing(next);
            }}
            onDeleted={() => {
              setEditing(null);
              refreshClips();
            }}
            onOpenSettings={() => {
              setEditing(null);
              setView("settings");
            }}
            toast={push}
          />
        ) : view === "clips" ? (
          <ClipsView clips={clips} status={status} config={config} onOpen={setEditing} toast={push} />
        ) : (
          <SettingsView
            config={config}
            status={status}
            updateConfig={updateConfig}
            onError={showError}
            onRerunOnboarding={() => setRerunOnboarding(true)}
          />
        )}
      </main>
      <Toasts toasts={toasts} onDismiss={dismiss} />
    </div>
  );
}
