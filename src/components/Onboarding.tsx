import { ReactNode, useEffect, useState } from "react";
import { api, AppConfig, Platform, errorText } from "../api";
import { Keycaps, HotkeyRecorder, Icon, Segmented, Toggle } from "./ui";
import { chooseFolder, usePermissions } from "./SettingsView";

type Update = (change: (c: AppConfig) => AppConfig) => Promise<void>;

const STEPS = ["welcome", "screen", "audio", "shortcut", "folder", "ready"] as const;
const STEP_KEY = "recordify.onboardingStep";

function Step({ icon, title, children, actions }: { icon: string; title: string; children: ReactNode; actions: ReactNode }) {
  return (
    <div className="step">
      <div className="step-icon">
        <Icon name={icon} size={30} />
      </div>
      <h1>{title}</h1>
      <div className="step-body">{children}</div>
      <div className="step-actions">{actions}</div>
    </div>
  );
}

export function Onboarding({
  config,
  updateConfig,
  onError,
  onDone,
}: {
  config: AppConfig;
  updateConfig: Update;
  onError: (text: string) => void;
  onDone: () => void;
}) {
  const [step, setStep] = useState(() => Math.min(Number(localStorage.getItem(STEP_KEY) ?? 0) || 0, STEPS.length - 1));
  const [requested, setRequested] = useState(false);
  const [platform, setPlatform] = useState<Platform>("macos");
  const permissions = usePermissions();
  const screenGranted = permissions?.screenRecording === "granted";
  const needsMacRelaunch = platform === "macos";

  useEffect(() => {
    api.getPlatform().then(setPlatform).catch(() => setPlatform("macos"));
  }, []);
  useEffect(() => localStorage.setItem(STEP_KEY, String(step)), [step]);
  const next = () => setStep((s) => Math.min(s + 1, STEPS.length - 1));
  const back = () => setStep((s) => Math.max(s - 1, 0));
  const backButton = (
    <button className="ghost" onClick={back}>
      Back
    </button>
  );
  const c = config.capture;

  const finish = async (start: boolean) => {
    localStorage.removeItem(STEP_KEY);
    await updateConfig((cfg) => ({ ...cfg, onboardingComplete: true }));
    if (start) {
      try {
        await api.startCapture();
      } catch (e) {
        onError(errorText(e));
      }
    }
    onDone();
  };

  let content: ReactNode;
  switch (STEPS[step]) {
    case "welcome":
      content = (
        <div className="step welcome">
          <img src="/logo.svg" alt="" width={96} height={96} />
          <h1>Welcome to Recordify</h1>
          <p className="lead">
            Instant replays for your desktop. Recordify quietly keeps the last few seconds of your screen, and one shortcut saves them as a
            clip.
          </p>
          <ul className="features">
            <li>
              <Icon name="record" size={16} /> Lives in the tray and buffers in the background
            </li>
            <li>
              <Icon name="check" size={16} /> Efficient encoding keeps CPU and memory use low
            </li>
            <li>
              <Icon name="shield" size={16} /> Clips stay on your computer. YouTube upload is optional
            </li>
          </ul>
          <div className="step-actions">
            <button className="primary large" onClick={next}>
              Get Started
            </button>
          </div>
        </div>
      );
      break;
    case "screen":
      content = (
        <Step
          icon="shield"
          title={platform === "linux" ? "Screen capture access" : "Allow Screen Recording"}
          actions={
            <>
              {backButton}
              {screenGranted || platform !== "macos" ? (
                <button className="primary" onClick={next}>
                  Continue
                </button>
              ) : (
                <>
                  <button className="ghost" onClick={next}>
                    Skip for Now
                  </button>
                  {requested && needsMacRelaunch ? (
                    <button className="primary" onClick={() => api.relaunch()}>
                      Relaunch Recordify
                    </button>
                  ) : (
                    <button
                      className="primary"
                      onClick={async () => {
                        const granted = await api.requestScreenPermission();
                        setRequested(true);
                        if (!granted) api.openPrivacySettings("screen");
                      }}
                    >
                      Allow Access
                    </button>
                  )}
                </>
              )}
            </>
          }
        >
          {platform === "macos" && (
            <p>
              macOS needs your permission before Recordify can see the screen. Footage is kept in memory and only written to disk when you
              save a clip.
            </p>
          )}
          {platform === "windows" && (
            <p>
              Windows lets Recordify capture your display with Desktop Duplication. Microphone access is requested separately when you turn
              it on. Footage stays in memory until you save a clip.
            </p>
          )}
          {platform === "linux" && (
            <p>
              On Linux, the system screen picker appears the first time you start buffering. Choose a display or window there. PipeWire
              provides the frames; nothing leaves your machine.
            </p>
          )}
          {platform === "macos" && screenGranted ? (
            <div className="callout ok">
              <Icon name="check" size={16} /> Screen Recording is allowed.
            </div>
          ) : platform === "macos" && requested ? (
            <div className="callout">
              Turn on <b>Recordify</b> under <b>Privacy &amp; Security › Screen &amp; System Audio Recording</b>, then relaunch. macOS only
              applies the change after a restart.
              <button className="link" onClick={() => api.openPrivacySettings("screen")}>
                Open System Settings
              </button>
            </div>
          ) : null}
        </Step>
      );
      break;
    case "audio":
      content = (
        <Step
          icon="speaker"
          title="Choose what you hear"
          actions={
            <>
              {backButton}
              <button className="primary" onClick={next}>
                Continue
              </button>
            </>
          }
        >
          <p>Clips can include sound from your apps and, if you like, your microphone.</p>
          <div className="choice-list">
            <label className="choice">
              <Icon name="speaker" />
              <div>
                <b>System audio</b>
                <span>Game, music, and app sound</span>
              </div>
              <Toggle
                checked={c.captureSystemAudio}
                onChange={(v) => updateConfig((cfg) => ({ ...cfg, capture: { ...cfg.capture, captureSystemAudio: v } }))}
              />
            </label>
            <label className="choice">
              <Icon name="mic" />
              <div>
                <b>Microphone</b>
                <span>{permissions?.microphone === "denied" ? "Access is off in System Settings" : "Your voice, mixed in"}</span>
              </div>
              <Toggle
                checked={c.captureMicrophone}
                onChange={async (v) => {
                  if (v && permissions?.microphone !== "granted") {
                    const ok = await api.requestMicrophonePermission();
                    if (!ok) {
                      onError("Microphone access is off. You can allow it in System Settings.");
                      api.openPrivacySettings("microphone");
                      return;
                    }
                  }
                  updateConfig((cfg) => ({ ...cfg, capture: { ...cfg.capture, captureMicrophone: v } }));
                }}
              />
            </label>
          </div>
        </Step>
      );
      break;
    case "shortcut":
      content = (
        <Step
          icon="keyboard"
          title="Pick your save shortcut"
          actions={
            <>
              {backButton}
              <button className="primary" onClick={next}>
                Continue
              </button>
            </>
          }
        >
          <p>Press it from any app, even in fullscreen games, to save what just happened.</p>
          <div className="center-block">
            <HotkeyRecorder value={config.hotkey} onChange={(hotkey) => updateConfig((cfg) => ({ ...cfg, hotkey }))} />
          </div>
          <p className="muted small-text">How far back should clips go?</p>
          <div className="center-block">
            <Segmented
              value={c.bufferSeconds}
              options={[15, 30, 60, 120].map((s) => ({ value: s, label: s < 60 ? `${s} sec` : `${s / 60} min` }))}
              onChange={(v) => updateConfig((cfg) => ({ ...cfg, capture: { ...cfg.capture, bufferSeconds: v } }))}
            />
          </div>
        </Step>
      );
      break;
    case "folder":
      content = (
        <Step
          icon="folder"
          title="Where should clips go?"
          actions={
            <>
              {backButton}
              <button className="primary" onClick={next}>
                Continue
              </button>
            </>
          }
        >
          <p>Clips are saved as MP4 files you can share anywhere.</p>
          <div className="folder-box">
            <Icon name="folder" />
            <span className="path">{config.saveDir}</span>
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
        </Step>
      );
      break;
    case "ready":
      content = (
        <Step
          icon="check"
          title="You're all set"
          actions={
            <>
              {backButton}
              <button className="ghost" onClick={() => finish(false)}>
                Not Now
              </button>
              <button className="primary" onClick={() => finish(true)} disabled={platform === "macos" && !screenGranted}>
                Start Buffering
              </button>
            </>
          }
        >
          <p>
            Recordify runs from the tray. Press <Keycaps hotkey={config.hotkey} /> to save the last {c.bufferSeconds} seconds. You can close
            this window anytime.
          </p>
          {platform === "macos" && !screenGranted && (
            <div className="callout">
              Screen Recording isn't allowed yet.{" "}
              <button className="link" onClick={() => setStep(1)}>
                Go back to fix it
              </button>
            </div>
          )}
        </Step>
      );
      break;
  }

  return (
    <div className="onboarding">
      <header className={`onboarding-bar ${platform === "macos" ? "macos" : ""}`} data-tauri-drag-region>
        <div className="onboarding-brand" data-tauri-drag-region>
          <img src="/logo.svg" alt="" width={20} height={20} />
          <span>Recordify</span>
        </div>
        <div className="progress" aria-label={`Onboarding step ${step + 1} of ${STEPS.length}`}>
          {STEPS.map((s, i) => (
            <span key={s} className={i === step ? "active" : i < step ? "done" : ""} />
          ))}
        </div>
        <span className="mono onboarding-step-count">
          {step + 1} / {STEPS.length}
        </span>
      </header>
      <div className="onboarding-body">{content}</div>
    </div>
  );
}
