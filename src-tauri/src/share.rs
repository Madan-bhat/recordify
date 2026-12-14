//! Share clips to Discord (open + reveal) or Google Drive.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::clips;
use crate::controller::Controller;
use crate::youtube::oauth::{ensure_access_token, http_client};
use crate::youtube::tokens::token_path;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShareTarget {
    Discord,
    Drive,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareResult {
    pub target: ShareTarget,
    pub message: String,
    pub url: Option<String>,
}

pub fn share_clip(
    app: &AppHandle,
    controller: &Controller,
    path: &str,
    target: ShareTarget,
) -> Result<ShareResult, String> {
    let path = clips::resolve_in(&controller.clips_dir(), path)?;
    match target {
        ShareTarget::Discord => share_discord(&path),
        ShareTarget::Drive => share_drive(app, &path),
    }
}

fn share_discord(path: &Path) -> Result<ShareResult, String> {
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())?;
    // Best-effort open Discord desktop; user can drag the revealed file into a channel.
    let _ = tauri_plugin_opener::open_url("discord://-/channels/@me", None::<&str>);
    Ok(ShareResult {
        target: ShareTarget::Discord,
        message: "Opened Discord and revealed the clip — drag it into a channel.".into(),
        url: None,
    })
}

fn share_drive(app: &AppHandle, path: &Path) -> Result<ShareResult, String> {
    let tokens = ensure_access_token(&token_path(app))?;
    let client = http_client()?;
    let meta = std::fs::metadata(path).map_err(|e| format!("Couldn't read the clip: {e}"))?;
    let total = meta.len();
    if total == 0 {
        return Err("This clip is empty.".into());
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clip.mp4".into());

    let body = serde_json::json!({
        "name": name,
        "mimeType": "video/mp4"
    });

    let init = client
        .post("https://www.googleapis.com/upload/drive/v3/files")
        .query(&[("uploadType", "resumable")])
        .bearer_auth(&tokens.access_token)
        .header("Content-Type", "application/json; charset=UTF-8")
        .header("X-Upload-Content-Type", "video/mp4")
        .header("X-Upload-Content-Length", total.to_string())
        .json(&body)
        .send()
        .map_err(|e| format!("Couldn't start Google Drive upload: {e}"))?;

    if !init.status().is_success() {
        let status = init.status().as_u16();
        let text = init.text().unwrap_or_default();
        if status == 401 || status == 403 {
            return Err(
                "Google Drive needs permission. Sign out and Sign in with Google again to allow Drive uploads."
                    .into(),
            );
        }
        return Err(format!("Google Drive rejected the upload ({status}): {text}"));
    }

    let session = init
        .headers()
        .get("location")
        .or_else(|| init.headers().get("Location"))
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| "Google Drive did not return an upload session.".to_owned())?
        .to_owned();

    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read the clip: {e}"))?;
    let response = client
        .put(&session)
        .header("Content-Length", total.to_string())
        .header("Content-Type", "video/mp4")
        .body(bytes)
        .send()
        .map_err(|e| format!("Drive upload failed: {e}"))?;

    if !response.status().is_success() {
        let status = response.status().as_u16();
        let text = response.text().unwrap_or_default();
        return Err(format!("Drive upload failed ({status}): {text}"));
    }

    #[derive(serde::Deserialize)]
    struct DriveFile {
        id: Option<String>,
    }
    let file: DriveFile = response.json().map_err(|e| format!("Drive response unreadable: {e}"))?;
    let id = file.id.ok_or_else(|| "Drive did not return a file id.".to_owned())?;
    let url = format!("https://drive.google.com/file/d/{id}/view");
    let _ = tauri_plugin_opener::open_url(&url, None::<&str>);
    Ok(ShareResult {
        target: ShareTarget::Drive,
        message: "Uploaded to Google Drive.".into(),
        url: Some(url),
    })
}

/// Path used only so Drive scope lives next to YouTube tokens in the same OAuth client.
pub fn drive_scope() -> &'static str {
    "https://www.googleapis.com/auth/drive.file"
}
