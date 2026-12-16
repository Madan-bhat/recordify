use std::path::{Path, PathBuf};

use recordify_core::CaptureSettings;
use recordify_platform::CaptureSource;
use serde::{Deserialize, Serialize};

pub const DEFAULT_HOTKEY: &str = "Alt+Shift+S";

/// Normalize UI/`KeyboardEvent.code` forms (`Ctrl+Shift+KeyS`) to global-shortcut form (`Ctrl+Shift+S`).
pub fn normalize_hotkey(raw: &str) -> String {
    raw.split('+')
        .map(|part| {
            let p = part.trim();
            if let Some(rest) = p.strip_prefix("Key").filter(|r| r.len() == 1) {
                return rest.to_ascii_uppercase();
            }
            if let Some(rest) = p.strip_prefix("Digit").filter(|r| r.len() == 1 && r.chars().all(|c| c.is_ascii_digit())) {
                return rest.to_owned();
            }
            match p.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "super" | "meta" => "Cmd".into(),
                "ctrl" | "control" => "Ctrl".into(),
                "alt" | "option" => "Alt".into(),
                "shift" => "Shift".into(),
                "space" | "spacebar" => "Space".into(),
                other if other.starts_with('f') && other[1..].chars().all(|c| c.is_ascii_digit()) => {
                    format!("F{}", &other[1..])
                }
                _ => p.to_owned(),
            }
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("+")
}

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
    /// Default: open YouTube Studio after a successful upload.
    pub open_youtube_studio_after_upload: bool,
    /// When true and YouTube is connected, each saved clip uploads automatically.
    pub youtube_auto_upload: bool,
    /// Privacy used for auto-upload and bulk upload defaults: private | unlisted | public.
    pub youtube_upload_privacy: String,
    /// Shorts titles: `off` | `auto` (≤60s) | `always`.
    pub youtube_shorts_mode: String,
    /// Upload the local clip poster as a YouTube custom thumbnail when possible.
    pub youtube_upload_thumbnail: bool,
    /// Pause buffering when a sensitive window is focused (browsers/banking/password managers).
    pub privacy_mode: bool,
    /// Optional PNG/JPEG drawn on the capture (bottom-right). Webcam PIP is a follow-up.
    pub overlay_avatar_path: Option<PathBuf>,
    /// Overlay size as percent of frame height (8–40).
    pub overlay_size_percent: u32,
    /// Center-crop capture to 9:16 (Shorts). Fully applied on Windows; macOS uses matching output size.
    pub vertical_shorts_capture: bool,
    /// UI theme: `light` | `dark` | `system`.
    #[serde(default = "default_theme")]
    pub theme: String,
}

fn default_theme() -> String {
    "system".into()
}

fn default_save_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        return base.join("Videos").join("Recordify");
    }
    #[cfg(target_os = "linux")]
    {
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let videos = std::env::var_os("XDG_VIDEOS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| base.join("Videos"));
        return videos.join("Recordify");
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into());
        home.join("Movies").join("Recordify")
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            capture: CaptureSettings::default(),
            source: None,
            hotkey: DEFAULT_HOTKEY.to_owned(),
            save_dir: default_save_dir(),
            start_capture_at_launch: true,
            play_sound_on_save: true,
            onboarding_complete: false,
            open_youtube_studio_after_upload: true,
            youtube_auto_upload: false,
            youtube_upload_privacy: "unlisted".to_owned(),
            youtube_shorts_mode: "auto".to_owned(),
            youtube_upload_thumbnail: true,
            privacy_mode: false,
            overlay_avatar_path: None,
            overlay_size_percent: 18,
            vertical_shorts_capture: false,
            theme: default_theme(),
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
        let mut seen = std::collections::HashSet::new();
        c.system_audio_apps = c
            .system_audio_apps
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .collect();
        if self.hotkey.trim().is_empty() {
            self.hotkey = DEFAULT_HOTKEY.to_owned();
        } else {
            self.hotkey = normalize_hotkey(&self.hotkey);
        }
        let privacy = self.youtube_upload_privacy.trim().to_ascii_lowercase();
        self.youtube_upload_privacy = match privacy.as_str() {
            "private" | "public" | "unlisted" => privacy,
            _ => "unlisted".to_owned(),
        };
        let shorts = self.youtube_shorts_mode.trim().to_ascii_lowercase();
        self.youtube_shorts_mode = match shorts.as_str() {
            "off" | "always" | "auto" => shorts,
            _ => "auto".to_owned(),
        };
        self.overlay_size_percent = self.overlay_size_percent.clamp(8, 40);
        let theme = self.theme.trim().to_ascii_lowercase();
        self.theme = match theme.as_str() {
            "light" | "dark" | "system" => theme,
            _ => default_theme(),
        };
        if let Some(path) = &self.overlay_avatar_path {
            if path.as_os_str().is_empty() || !path.exists() {
                self.overlay_avatar_path = None;
            }
        }
        self
    }

    pub fn needs_capture_restart(&self, old: &Self) -> bool {
        self.source != old.source
            || self.capture != old.capture
            || self.overlay_avatar_path != old.overlay_avatar_path
            || self.overlay_size_percent != old.overlay_size_percent
            || self.vertical_shorts_capture != old.vertical_shorts_capture
    }

    /// Copy UI-level overlay / Shorts capture flags into the engine settings.
    pub fn capture_for_engine(&self) -> CaptureSettings {
        let mut capture = self.capture.clone();
        capture.overlay_avatar_path = self.overlay_avatar_path.clone();
        capture.overlay_size_percent = self.overlay_size_percent;
        capture.vertical_shorts = self.vertical_shorts_capture;
        capture
    }
}
