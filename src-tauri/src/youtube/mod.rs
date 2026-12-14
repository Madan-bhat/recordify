//! Optional YouTube upload via Google OAuth + YouTube Data API v3.
//!
//! Clips stay local by default. Connecting a Google account and uploading is opt-in
//! from Settings / the editor. After upload we can open the video in YouTube Studio.

mod credentials;
mod oauth;
mod tokens;
mod upload;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::clips;
use crate::controller::{Controller, Toast};

pub use credentials::is_configured;
pub use oauth::connect;
pub use tokens::{clear_tokens, load_tokens, token_path};
pub use upload::{upload_video, UploadProgress, YoutubePrivacy};
use upload::{is_auth_error, is_quota_or_limit_error, is_transient_error};

const YOUTUBE_UPLOAD_SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";
const YOUTUBE_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/youtube.readonly";

pub fn scopes() -> String {
    format!("{YOUTUBE_UPLOAD_SCOPE} {YOUTUBE_READONLY_SCOPE}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeStatus {
    pub client_configured: bool,
    pub connected: bool,
    pub channel_title: Option<String>,
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeUploadRequest {
    pub path: String,
    pub title: String,
    pub description: String,
    pub privacy: YoutubePrivacy,
    pub tags: Vec<String>,
    pub open_studio: bool,
    /// When set, trim to this range first (same modes as the editor), then upload the export.
    pub trim_start: Option<f64>,
    pub trim_end: Option<f64>,
    pub trim_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeUploadResult {
    pub video_id: String,
    pub studio_url: String,
    pub watch_url: String,
    pub uploaded_path: String,
}

pub fn status(app: &AppHandle) -> YoutubeStatus {
    let tokens = load_tokens(&token_path(app));
    YoutubeStatus {
        client_configured: is_configured(),
        connected: tokens.as_ref().map(|t| !t.refresh_token.is_empty()).unwrap_or(false),
        channel_title: tokens.as_ref().and_then(|t| t.channel_title.clone()),
        channel_id: tokens.as_ref().and_then(|t| t.channel_id.clone()),
    }
}

pub fn studio_edit_url(video_id: &str) -> String {
    format!("https://studio.youtube.com/video/{video_id}/edit")
}

pub fn studio_editor_url(video_id: &str) -> String {
    format!("https://studio.youtube.com/video/{video_id}/editor")
}

pub fn watch_url(video_id: &str) -> String {
    format!("https://www.youtube.com/watch?v={video_id}")
}

pub fn emit_progress(app: &AppHandle, progress: UploadProgress) {
    let _ = app.emit("youtube-upload-progress", progress);
}

pub fn resolve_upload_path(
    controller: &Controller,
    request: &YoutubeUploadRequest,
) -> Result<PathBuf, String> {
    let source = clips::resolve_in(&controller.clips_dir(), &request.path)?;
    match (request.trim_start, request.trim_end) {
        (Some(start), Some(end)) if end > start + 0.05 => {
            let mode = match request.trim_mode.as_deref() {
                Some("precise") => recordify_platform::TrimMode::Precise,
                _ => recordify_platform::TrimMode::Fast,
            };
            let stem = source
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Clip".into());
            let dir = source
                .parent()
                .ok_or_else(|| "Invalid clip path.".to_owned())?
                .to_path_buf();
            let target = clips::unique_path(&dir, &format!("{stem} (youtube-upload)"), "mp4");
            recordify_platform::trim(&source, &target, start, end, mode).map_err(|e| e.message)?;
            Ok(target)
        }
        _ => Ok(source),
    }
}

pub fn open_url(url: &str) -> Result<(), String> {
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Background upload after a local save. Skips quietly if YouTube isn't connected.
pub fn auto_upload_saved_clip(
    app: &AppHandle,
    path: &PathBuf,
    title: &str,
    privacy: &str,
    open_studio: bool,
) {
    if !status(app).connected {
        let _ = app.emit(
            "toast",
            Toast {
                text: "Auto-upload is on, but YouTube isn’t signed in.".into(),
                is_error: true,
            },
        );
        return;
    }
    let app = app.clone();
    let path = path.clone();
    let title = title
        .trim_end_matches(".mp4")
        .trim_end_matches(".MP4")
        .to_owned();
    let privacy = YoutubePrivacy::parse(privacy);
    std::thread::Builder::new()
        .name("recordify-yt-auto".into())
        .spawn(move || {
            let _ = app.emit(
                "toast",
                Toast {
                    text: format!("Uploading “{title}” to YouTube…"),
                    is_error: false,
                },
            );
            match upload_video(&app, &path, &title, "", privacy, &[]) {
                Ok(video_id) => {
                    let studio = studio_edit_url(&video_id);
                    if open_studio {
                        let _ = open_url(&studio);
                    }
                    let _ = app.emit(
                        "toast",
                        Toast {
                            text: format!("Uploaded “{title}” to YouTube"),
                            is_error: false,
                        },
                    );
                }
                Err(e) => {
                    let _ = app.emit(
                        "toast",
                        Toast {
                            text: e,
                            is_error: true,
                        },
                    );
                }
            }
        })
        .ok();
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeBulkItemResult {
    pub path: String,
    pub ok: bool,
    pub video_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeBulkResult {
    pub uploaded: u32,
    pub failed: u32,
    pub skipped: u32,
    pub items: Vec<YoutubeBulkItemResult>,
    /// Set when remaining uploads were aborted (quota, auth, …).
    pub stopped_reason: Option<String>,
}

pub fn upload_many(
    app: &AppHandle,
    controller: &Controller,
    paths: &[String],
    privacy: YoutubePrivacy,
    open_studio_first: bool,
) -> Result<YoutubeBulkResult, String> {
    if paths.is_empty() {
        return Err("Select at least one clip to upload.".into());
    }
    if !status(app).connected {
        return Err("Sign in with Google in Settings first.".into());
    }
    let mut items = Vec::with_capacity(paths.len());
    let mut uploaded = 0u32;
    let mut failed = 0u32;
    let mut skipped = 0u32;
    let mut first_id: Option<String> = None;
    let mut stopped_reason: Option<String> = None;
    let total = paths.len();

    for (index, raw) in paths.iter().enumerate() {
        if let Some(reason) = &stopped_reason {
            skipped += 1;
            items.push(YoutubeBulkItemResult {
                path: raw.clone(),
                ok: false,
                video_id: None,
                error: Some(format!("Skipped: {reason}")),
            });
            continue;
        }

        let path = match clips::resolve_in(&controller.clips_dir(), raw) {
            Ok(p) => p,
            Err(e) => {
                failed += 1;
                items.push(YoutubeBulkItemResult {
                    path: raw.clone(),
                    ok: false,
                    video_id: None,
                    error: Some(e),
                });
                continue;
            }
        };
        let mut title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("Clip {}", index + 1));
        // YouTube titles max out at 100 characters.
        if title.chars().count() > 100 {
            title = title.chars().take(100).collect();
        }
        emit_progress(
            app,
            UploadProgress {
                phase: format!("bulk:{}/{}", index + 1, total),
                bytes_sent: 0,
                total_bytes: 0,
                percent: (index as f64 / total as f64) * 100.0,
            },
        );

        let mut attempt: u32 = 0;
        let outcome = loop {
            attempt += 1;
            match upload_video(app, &path, &title, "", privacy, &[]) {
                Ok(video_id) => break Ok(video_id),
                Err(e) if attempt < 3 && is_transient_error(&e) => {
                    log::warn!("bulk upload retry {attempt} for {}: {e}", path.display());
                    std::thread::sleep(std::time::Duration::from_secs(2 * u64::from(attempt)));
                }
                Err(e) => break Err(e),
            }
        };

        match outcome {
            Ok(video_id) => {
                if first_id.is_none() {
                    first_id = Some(video_id.clone());
                }
                uploaded += 1;
                items.push(YoutubeBulkItemResult {
                    path: path.to_string_lossy().into_owned(),
                    ok: true,
                    video_id: Some(video_id),
                    error: None,
                });
            }
            Err(e) => {
                failed += 1;
                let abort = is_quota_or_limit_error(&e) || is_auth_error(&e);
                items.push(YoutubeBulkItemResult {
                    path: path.to_string_lossy().into_owned(),
                    ok: false,
                    video_id: None,
                    error: Some(e.clone()),
                });
                if abort {
                    stopped_reason = Some(e);
                }
            }
        }
    }

    if open_studio_first {
        if let Some(id) = first_id {
            let _ = open_url(&studio_edit_url(&id));
        }
    }

    Ok(YoutubeBulkResult {
        uploaded,
        failed,
        skipped,
        items,
        stopped_reason,
    })
}
