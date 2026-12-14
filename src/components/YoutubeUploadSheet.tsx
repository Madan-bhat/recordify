import { listen } from "@tauri-apps/api/event";
import { useEffect, useMemo, useState } from "react";
import {
  api,
  AppConfig,
  ClipInfo,
  errorText,
  Toast,
  TrimMode,
  YoutubePrivacy,
  YoutubeStatus,
  YoutubeUploadProgress,
} from "../api";
import { Icon, Segmented } from "./ui";

export function YoutubeUploadSheet({
  clip,
  config,
  range,
  trimmed,
  trimMode,
  onClose,
  onToast,
  onOpenSettings,
}: {
  clip: ClipInfo;
  config: AppConfig;
  range: [number, number];
  trimmed: boolean;
  trimMode: TrimMode;
  onClose: () => void;
  onToast: (t: Toast) => void;
  onOpenSettings: () => void;
}) {
  const [status, setStatus] = useState<YoutubeStatus | null>(null);
  const [title, setTitle] = useState(clip.name);
  const [description, setDescription] = useState("");
  const [tags, setTags] = useState("");
  const [privacy, setPrivacy] = useState<YoutubePrivacy>(config.youtubeUploadPrivacy);
  const [uploadTrim, setUploadTrim] = useState(trimmed);
  const duration = uploadTrim ? Math.max(0, range[1] - range[0]) : clip.duration;
  const shortsDefault =
    config.youtubeShortsMode === "always" ||
    (config.youtubeShortsMode === "auto" && duration != null && duration <= 60);
  const [shorts, setShorts] = useState(shortsDefault);
  const [useThumb, setUseThumb] = useState(config.youtubeUploadThumbnail && !!clip.thumbnail);
  const [openStudio, setOpenStudio] = useState(config.openYoutubeStudioAfterUpload);
  const [openEditor, setOpenEditor] = useState(true);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<YoutubeUploadProgress | null>(null);
  const [resultId, setResultId] = useState<string | null>(null);

  useEffect(() => {
    api.youtubeStatus().then(setStatus).catch(() => setStatus(null));
    api.suggestYoutubeTitle(clip.path, shortsDefault)
      .then((t) => setTitle(t))
      .catch(() => setTitle(clip.name));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- seed once when the sheet opens
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen<YoutubeUploadProgress>("youtube-upload-progress", (event) => {
      setProgress(event.payload);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten?.();
  }, []);

  const canUpload = useMemo(
    () => !!status?.clientConfigured && !!status?.connected && title.trim().length > 0 && !busy,
    [status, title, busy],
  );

  const upload = async () => {
    setBusy(true);
    setProgress({ phase: "starting", bytesSent: 0, totalBytes: 0, percent: 0 });
    try {
      const tagList = tags
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean)
        .slice(0, 15);
      const result = await api.youtubeUpload({
        path: clip.path,
        title: title.trim(),
        description: description || (shorts ? "Captured with Recordify\n\n#Shorts" : "Captured with Recordify"),
        privacy,
        tags: tagList,
        openStudio: openStudio && !openEditor,
        trimStart: uploadTrim ? range[0] : null,
        trimEnd: uploadTrim ? range[1] : null,
        trimMode: uploadTrim ? trimMode : null,
        thumbnailPath: useThumb ? clip.thumbnail : null,
        shorts,
      });
      setResultId(result.videoId);
      if (openStudio && openEditor) {
        await api.youtubeOpenStudio(result.videoId, true);
      } else if (openStudio) {
        await api.youtubeOpenStudio(result.videoId, false);
      }
      onToast({ text: `Uploaded to YouTube · ${result.videoId}`, isError: false });
    } catch (e) {
      onToast({ text: errorText(e), isError: true });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="sheet-backdrop" onClick={onClose}>
      <div className="sheet" role="dialog" aria-labelledby="yt-upload-title" onClick={(e) => e.stopPropagation()}>
        <header className="sheet-header">
          <div>
            <h2 id="yt-upload-title">Upload to YouTube</h2>
            <p className="subtitle">
              {status?.connected
                ? `Signed in as ${status.channelTitle ?? "YouTube"}`
                : "Connect a channel in Settings first."}
            </p>
          </div>
          <button className="icon-button" onClick={onClose} title="Close">
            <Icon name="close" />
          </button>
        </header>

        {!status?.clientConfigured ? (
          <div className="sheet-body">
            <p className="sheet-note">YouTube upload isn’t available in this build.</p>
            <button className="secondary" onClick={onClose}>
              Close
            </button>
          </div>
        ) : !status.connected ? (
          <div className="sheet-body">
            <p className="sheet-note">
              Sign in with Google and allow Recordify to upload videos you choose. Nothing uploads until you confirm here.
            </p>
            <button
              className="primary"
              onClick={async () => {
                setBusy(true);
                try {
                  const next = await api.youtubeConnect();
                  setStatus(next);
                } catch (e) {
                  onToast({ text: errorText(e), isError: true });
                } finally {
                  setBusy(false);
                }
              }}
              disabled={busy}
            >
              <Icon name="youtube" size={16} /> {busy ? "Waiting for Google…" : "Sign in with Google"}
            </button>
            <button className="link" onClick={onOpenSettings}>
              Or manage this in Settings
            </button>
          </div>
        ) : resultId ? (
          <div className="sheet-body">
            <p className="sheet-note">Upload finished. Fine-tune title, thumbnails, and cuts in YouTube Studio.</p>
            <div className="button-row">
              <button className="secondary" onClick={() => api.youtubeOpenStudio(resultId, false)}>
                Open Studio
              </button>
              <button className="secondary" onClick={() => api.youtubeOpenStudio(resultId, true)}>
                Open Editor
              </button>
              <button className="primary" onClick={onClose}>
                Done
              </button>
            </div>
          </div>
        ) : (
          <div className="sheet-body">
            <label className="field">
              <span>Title</span>
              <input value={title} onChange={(e) => setTitle(e.target.value)} maxLength={100} spellCheck={false} />
              <button
                type="button"
                className="link"
                disabled={busy}
                onClick={async () => {
                  try {
                    setTitle(await api.suggestYoutubeTitle(clip.path, shorts));
                  } catch {
                    /* keep current */
                  }
                }}
              >
                Suggest title
              </button>
            </label>
            <label className="field">
              <span>Description</span>
              <textarea
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                rows={4}
                placeholder="Optional"
              />
            </label>
            <label className="field">
              <span>Tags</span>
              <input
                value={tags}
                onChange={(e) => setTags(e.target.value)}
                placeholder="comma, separated, tags"
                spellCheck={false}
              />
            </label>
            <div className="field">
              <span>Visibility</span>
              <Segmented
                value={privacy}
                onChange={setPrivacy}
                options={[
                  { value: "private", label: "Private" },
                  { value: "unlisted", label: "Unlisted" },
                  { value: "public", label: "Public" },
                ]}
              />
            </div>
            {trimmed && (
              <label className="check-row">
                <input type="checkbox" checked={uploadTrim} onChange={(e) => setUploadTrim(e.target.checked)} />
                <span>Upload the trimmed range only ({trimMode})</span>
              </label>
            )}
            <label className="check-row">
              <input
                type="checkbox"
                checked={shorts}
                onChange={async (e) => {
                  const next = e.target.checked;
                  setShorts(next);
                  try {
                    setTitle(await api.suggestYoutubeTitle(clip.path, next));
                  } catch {
                    /* keep */
                  }
                }}
              />
              <span>Shorts-ready title (#Shorts{duration != null && duration <= 60 ? ", under 60s" : ""})</span>
            </label>
            {clip.thumbnail && (
              <label className="check-row">
                <input type="checkbox" checked={useThumb} onChange={(e) => setUseThumb(e.target.checked)} />
                <span>Use clip thumbnail as YouTube custom thumb</span>
              </label>
            )}
            <label className="check-row">
              <input type="checkbox" checked={openStudio} onChange={(e) => setOpenStudio(e.target.checked)} />
              <span>Open YouTube Studio after upload</span>
            </label>
            {openStudio && (
              <label className="check-row indent">
                <input type="checkbox" checked={openEditor} onChange={(e) => setOpenEditor(e.target.checked)} />
                <span>Go straight to the Studio video editor</span>
              </label>
            )}
            {progress && busy && (
              <div className="upload-progress">
                <div className="upload-progress-bar" style={{ width: `${Math.min(100, progress.percent)}%` }} />
                <span>
                  {progress.phase === "starting"
                    ? "Preparing…"
                    : `Uploading ${Math.round(progress.percent)}%`}
                </span>
              </div>
            )}
            <div className="sheet-actions">
              <button className="secondary" onClick={onClose} disabled={busy}>
                Cancel
              </button>
              <button className="primary" disabled={!canUpload} onClick={upload}>
                <Icon name="youtube" size={16} />
                {busy ? "Uploading…" : "Upload"}
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
