use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
    pub token_type: String,
    pub scope: Option<String>,
    pub channel_title: Option<String>,
    pub channel_id: Option<String>,
}

impl StoredTokens {
    pub fn access_valid(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        !self.access_token.is_empty() && self.expires_at > now + 60
    }
}

pub fn token_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("youtube_tokens.json")
}

pub fn load_tokens(path: &Path) -> Option<StoredTokens> {
    let data = std::fs::read(path).ok()?;
    serde_json::from_slice(&data).ok()
}

pub fn save_tokens(path: &Path, tokens: &StoredTokens) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create config dir: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(tokens).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes).map_err(|e| format!("Couldn't save YouTube tokens: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("Couldn't save YouTube tokens: {e}"))
}

pub fn clear_tokens(path: &Path) {
    let _ = std::fs::remove_file(path);
}

pub fn expires_at_from_expires_in(expires_in: u64) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    now.saturating_add(expires_in)
}
