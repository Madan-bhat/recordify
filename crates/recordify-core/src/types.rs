//! Shared capture API types used by every platform backend and by the Tauri app.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::settings::VideoCodec;

/// Bitrate used when encoding mixed PCM to AAC on save.
pub const AUDIO_BITRATE: u32 = 160_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureError {
    /// Platform-specific error code when one exists (for example an SCStreamError on macOS).
    pub code: Option<isize>,
    pub message: String,
}

impl CaptureError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { code: None, message: message.into() }
    }

    pub fn with_code(code: isize, message: impl Into<String>) -> Self {
        Self { code: Some(code), message: message.into() }
    }

    pub fn is_user_stopped(&self) -> bool {
        self.code == Some(codes::USER_STOPPED)
    }

    pub fn is_permission_denied(&self) -> bool {
        matches!(self.code, Some(codes::USER_DECLINED | codes::MISSING_ENTITLEMENTS | codes::PERMISSION_DENIED))
    }
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CaptureError {}

/// Shared error codes. macOS maps SCStreamError values onto the first group.
pub mod codes {
    pub const USER_DECLINED: isize = -3801;
    pub const MISSING_ENTITLEMENTS: isize = -3803;
    pub const NO_CAPTURE_SOURCE: isize = -3815;
    pub const USER_STOPPED: isize = -3817;
    pub const FAILED_TO_START_AUDIO: isize = -3818;
    pub const FAILED_TO_START_MICROPHONE: isize = -3820;
    pub const SYSTEM_STOPPED: isize = -3821;
    /// Generic permission denial on Windows/Linux.
    pub const PERMISSION_DENIED: isize = -3900;
    pub const UNSUPPORTED: isize = -3901;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrimMode {
    /// Copy samples without re-encoding (keyframe-aligned).
    Fast,
    /// Re-encode for frame-accurate cuts.
    Precise,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CaptureSource {
    Display { id: u32 },
    /// Window IDs don't survive relaunches; `bundle_id` is an app id (bundle id / exe name).
    #[serde(rename_all = "camelCase")]
    Window { id: u32, bundle_id: Option<String>, title: Option<String> },
    /// Linux xdg-desktop-portal restore token, when the portal supports persistence.
    #[serde(rename_all = "camelCase")]
    Portal { restore_token: Option<String> },
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceOption {
    pub source: CaptureSource,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SourceList {
    pub displays: Vec<SourceOption>,
    pub windows: Vec<SourceOption>,
}

/// An application that can be selected for per-app audio capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioAppOption {
    /// Stable identifier (lowercase exe name on Windows, e.g. `discord.exe`).
    pub id: String,
    /// Human-readable display name (e.g. `Discord`).
    pub name: String,
    /// True when the app currently has an active audio playback session.
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInfo {
    pub width: u32,
    pub height: u32,
    pub bitrate: u32,
    pub hardware_encoder: bool,
    pub source_label: String,
}

#[derive(Debug, Clone)]
pub enum CaptureEvent {
    Stopped(CaptureError),
    SourceInactive,
    SourceActive,
    /// Non-fatal issue (for example WASAPI failed to open). Capture may continue without audio.
    Warning(String),
}

pub type EventHandler = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

/// One compressed video access unit, platform-independent.
#[derive(Debug, Clone)]
pub struct EncodedFrame {
    /// Length-prefixed AVCC NAL units (4-byte big-endian lengths), or Annex-B if `annex_b`.
    pub data: Vec<u8>,
    pub pts_secs: f64,
    pub duration_secs: f64,
    pub keyframe: bool,
    pub width: u32,
    pub height: u32,
    pub codec: VideoCodec,
    pub annex_b: bool,
    /// AVCDecoderConfigurationRecord / HEVCDecoderConfigurationRecord bytes when known.
    pub codec_config: Option<Vec<u8>>,
}

impl EncodedFrame {
    pub fn byte_count(&self) -> usize {
        self.data.len()
    }
}
