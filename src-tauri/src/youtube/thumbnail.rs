//! Set a custom YouTube thumbnail after upload (thumbnails.set).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use tauri::AppHandle;

use super::oauth::{ensure_access_token, http_client};
use super::tokens::token_path;
use super::upload::map_youtube_error;

pub fn set_thumbnail(app: &AppHandle, video_id: &str, image_path: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(image_path).map_err(|e| format!("Couldn't read the thumbnail: {e}"))?;
    if meta.len() == 0 {
        return Err("Thumbnail file is empty.".into());
    }
    if meta.len() > 2 * 1024 * 1024 {
        return Err("Thumbnail must be under 2 MB.".into());
    }

    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(image_path)
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .map_err(|e| format!("Couldn't read the thumbnail: {e}"))?;

    let content_type = match image_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "image/jpeg",
    };

    let tokens = ensure_access_token(&token_path(app))?;
    let client = http_client()?;
    let response = client
        .post("https://www.googleapis.com/upload/youtube/v3/thumbnails/set")
        .query(&[("videoId", video_id), ("uploadType", "media")])
        .bearer_auth(&tokens.access_token)
        .header("Content-Type", content_type)
        .body(bytes)
        .send()
        .map_err(|e| format!("Couldn't upload the thumbnail: {e}"))?;

    if !response.status().is_success() {
        let status = response.status().as_u16();
        let text = response.text().unwrap_or_default();
        // Verified channels only for custom thumbs — surface that clearly.
        if text.contains("forbidden") || text.contains("authenticatedUsers") || status == 403 {
            return Err(
                "YouTube rejected the custom thumbnail. Custom thumbs usually need a verified channel."
                    .into(),
            );
        }
        return Err(map_youtube_error(status, &text));
    }
    Ok(())
}
