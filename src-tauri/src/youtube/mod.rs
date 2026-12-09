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
use crate::controller::Controller;

pub use credentials::is_configured;
pub use oauth::connect;
pub use tokens::{clear_tokens, load_tokens, token_path};
pub use upload::{upload_video, UploadProgress, YoutubePrivacy};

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
