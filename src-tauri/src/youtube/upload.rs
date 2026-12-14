use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use super::oauth::{ensure_access_token, http_client};
use super::tokens::token_path;
use super::{emit_progress, studio_edit_url, watch_url};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YoutubePrivacy {
    Private,
    Unlisted,
    Public,
}

impl YoutubePrivacy {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "private" => Self::Private,
            "public" => Self::Public,
            _ => Self::Unlisted,
        }
    }

    fn as_api(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Unlisted => "unlisted",
            Self::Public => "public",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadProgress {
    pub phase: String,
    pub bytes_sent: u64,
    pub total_bytes: u64,
    pub percent: f64,
}

#[derive(Debug, serde::Deserialize)]
struct VideoResource {
    id: Option<String>,
}

pub fn upload_video(
    app: &AppHandle,
    path: &Path,
    title: &str,
    description: &str,
    privacy: YoutubePrivacy,
    tags: &[String],
) -> Result<String, String> {
    let tokens = ensure_access_token(&token_path(app))?;
    let client = http_client()?;
    let meta = std::fs::metadata(path).map_err(|e| format!("Couldn't read the clip: {e}"))?;
    let total = meta.len();
    if total == 0 {
        return Err("This clip is empty.".into());
    }

    let title = title.trim();
    if title.is_empty() {
        return Err("Add a title before uploading.".into());
    }

    emit_progress(
        app,
        UploadProgress {
            phase: "starting".into(),
            bytes_sent: 0,
            total_bytes: total,
            percent: 0.0,
        },
    );

    let body = serde_json::json!({
        "snippet": {
            "title": title,
            "description": description,
            "tags": tags,
            "categoryId": "22"
        },
        "status": {
            "privacyStatus": privacy.as_api(),
            "selfDeclaredMadeForKids": false
        }
    });

    let init = client
        .post("https://www.googleapis.com/upload/youtube/v3/videos")
        .query(&[
            ("uploadType", "resumable"),
            ("part", "snippet,status"),
        ])
        .bearer_auth(&tokens.access_token)
        .header("Content-Type", "application/json; charset=UTF-8")
        .header("X-Upload-Content-Length", total.to_string())
        .header("X-Upload-Content-Type", "video/mp4")
        .json(&body)
        .send()
        .map_err(|e| format!("Couldn't start YouTube upload: {e}"))?;

    if !init.status().is_success() {
        let status = init.status();
        let text = init.text().unwrap_or_default();
        return Err(map_youtube_error(status.as_u16(), &text));
    }

    let session = init
        .headers()
        .get("location")
        .or_else(|| init.headers().get("Location"))
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| "YouTube did not return an upload session.".to_owned())?
        .to_owned();

    // Chunked PUT so we can report progress. 8 MiB is within Google's recommended range.
    const CHUNK: u64 = 8 * 1024 * 1024;
    let mut file = File::open(path).map_err(|e| format!("Couldn't open the clip: {e}"))?;
    let mut sent = 0u64;
    let mut last_response_body = String::new();

    while sent < total {
        let end = (sent + CHUNK).min(total);
        let len = end - sent;
        file.seek(SeekFrom::Start(sent))
            .map_err(|e| format!("Couldn't read the clip: {e}"))?;
        let mut buf = vec![0u8; len as usize];
        file.read_exact(&mut buf)
            .map_err(|e| format!("Couldn't read the clip: {e}"))?;

        let response = client
            .put(&session)
            .header("Content-Length", len.to_string())
            .header(
                "Content-Range",
                format!("bytes {sent}-{}/{total}", end - 1),
            )
            .header("Content-Type", "video/mp4")
            .body(buf)
            .send()
            .map_err(|e| format!("Upload failed: {e}"))?;

        let status = response.status().as_u16();
        let text = response.text().unwrap_or_default();
        if status == 308 {
            // Resume incomplete — advance to next chunk.
            sent = end;
        } else if (200..300).contains(&status) {
            sent = end;
            last_response_body = text;
        } else {
            return Err(map_youtube_error(status, &text));
        }

        emit_progress(
            app,
            UploadProgress {
                phase: "uploading".into(),
                bytes_sent: sent,
                total_bytes: total,
                percent: (sent as f64 / total as f64) * 100.0,
            },
        );
    }

    let video: VideoResource = serde_json::from_str(&last_response_body).map_err(|e| {
        format!("Upload finished but the response was unreadable: {e}. Body: {last_response_body}")
    })?;
    let video_id = video
        .id
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "YouTube did not return a video id.".to_owned())?;

    emit_progress(
        app,
        UploadProgress {
            phase: "done".into(),
            bytes_sent: total,
            total_bytes: total,
            percent: 100.0,
        },
    );

    let _ = (studio_edit_url(&video_id), watch_url(&video_id));
    Ok(video_id)
}

pub fn map_youtube_error(status: u16, body: &str) -> String {
    if body.contains("youtubeSignupRequired") {
        return "This Google account needs a YouTube channel before you can upload.".into();
    }
    if body.contains("quotaExceeded") || body.contains("dailyLimitExceeded") {
        return "YouTube API upload quota is exhausted for today (default is 100 videos.insert calls per Google Cloud project per day). Try again after midnight Pacific Time, or request a quota increase in Google Cloud.".into();
    }
    if body.contains("uploadLimitExceeded") {
        return "This channel has hit YouTube's upload limit for now.".into();
    }
    if status == 401 {
        return "YouTube sign-in expired. Disconnect and Sign in with Google again.".into();
    }
    if status == 403 {
        return format!("YouTube rejected the upload (403). {body}");
    }
    if status == 429 || status == 500 || status == 503 {
        return format!("YouTube is temporarily unavailable ({status}). Will retry shortly.");
    }
    format!("YouTube upload failed ({status}): {body}")
}

pub fn is_quota_or_limit_error(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("quota") || m.contains("upload limit") || m.contains("dailylimit")
}

pub fn is_auth_error(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("sign-in expired") || m.contains("disconnect and sign in") || m.contains("(401)")
}

pub fn is_transient_error(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("temporarily unavailable") || m.contains("(429)") || m.contains("(500)") || m.contains("(503)") || m.contains("timed out") || m.contains("connection")
}
