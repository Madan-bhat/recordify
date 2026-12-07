use std::path::{Path, PathBuf};

use recordify_core::CaptureSettings;
use recordify_macos::CaptureSource;
use serde::{Deserialize, Serialize};

pub const DEFAULT_HOTKEY: &str = "Alt+Shift+S";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    pub capture: CaptureSettings,
    /// `None` captures the main display.
    pub source: Option<CaptureSource>,
    pub hotkey: String,
    pub save_dir: PathBuf,
    pub start_capture_at_launch: bool,
    pub play_sound_on_save: bool,
    pub onboarding_complete: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into());
        Self {
            capture: CaptureSettings::default(),
            source: None,
            hotkey: DEFAULT_HOTKEY.to_owned(),
            save_dir: home.join("Movies").join("Recordify"),
            start_capture_at_launch: true,
            play_sound_on_save: true,
            onboarding_complete: false,
        }
    }
}

impl AppConfig {
    pub fn load(path: &Path) -> Self {
        let Ok(data) = std::fs::read(path) else { return Self::default() };
        serde_json::from_slice::<Self>(&data)
            .map(Self::sanitized)
            .unwrap_or_else(|e| {
                log::warn!("ignoring unreadable settings: {e}");
                Self::default()
            })
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn sanitized(mut self) -> Self {
        let c = &mut self.capture;
        c.buffer_seconds = c.buffer_seconds.clamp(5.0, 300.0);
        c.frames_per_second = c.frames_per_second.clamp(15, 120);
        c.max_height = c.max_height.map(|h| h.clamp(360, 4320));
        if self.hotkey.trim().is_empty() {
            self.hotkey = DEFAULT_HOTKEY.to_owned();
        }
        self
    }

    pub fn needs_capture_restart(&self, old: &Self) -> bool {
        self.source != old.source || self.capture != old.capture
    }
}
