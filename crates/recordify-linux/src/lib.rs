//! Linux capture backend.

#[cfg(target_os = "linux")]
mod native;
#[cfg(target_os = "linux")]
pub use native::*;

#[cfg(not(target_os = "linux"))]
mod stub;
#[cfg(not(target_os = "linux"))]
pub use stub::*;

pub mod media;
pub mod permissions;

pub use recordify_core::{
    AudioAppOption, CaptureError, CaptureEvent, CaptureInfo, CaptureSource, EventHandler, PermissionState, SourceList,
    SourceOption, TrimMode, AUDIO_BITRATE,
};
pub use recordify_mp4::{trim, write_clip};
