//! Per-clip metadata that isn't in the video file (YouTube upload state, etc.).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipUploadRecord {
    pub video_id: String,
    pub uploaded_at_ms: u64,
    pub watch_url: Option<String>,
    pub studio_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadIndex {
    /// Keyed by canonical clip path.
    #[serde(default)]
    by_path: HashMap<String, ClipUploadRecord>,
}

pub fn index_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("clip_uploads.json")
}

fn load(path: &Path) -> UploadIndex {
    let Ok(data) = std::fs::read(path) else {
        return UploadIndex::default();
    };
    serde_json::from_slice(&data).unwrap_or_default()
}

fn save(path: &Path, index: &UploadIndex) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec_pretty(index) {
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn record_upload(app: &AppHandle, clip_path: &Path, video_id: &str) {
    let path = index_path(app);
    let mut index = load(&path);
    let key = clip_path.to_string_lossy().into_owned();
    index.by_path.insert(
        key,
        ClipUploadRecord {
            video_id: video_id.to_owned(),
            uploaded_at_ms: now_ms(),
            watch_url: Some(crate::youtube::watch_url(video_id)),
            studio_url: Some(crate::youtube::studio_edit_url(video_id)),
        },
    );
    save(&path, &index);
}

pub fn all_uploads(app: &AppHandle) -> HashMap<String, ClipUploadRecord> {
    load(&index_path(app)).by_path
}

pub fn rename_path(app: &AppHandle, from: &Path, to: &Path) {
    let path = index_path(app);
    let mut index = load(&path);
    let from_key = from.to_string_lossy().into_owned();
    if let Some(rec) = index.by_path.remove(&from_key) {
        index.by_path.insert(to.to_string_lossy().into_owned(), rec);
        save(&path, &index);
    }
}

pub fn remove_path(app: &AppHandle, clip_path: &Path) {
    let path = index_path(app);
    let mut index = load(&path);
    if index.by_path.remove(clip_path.to_string_lossy().as_ref()).is_some() {
        save(&path, &index);
    }
}
