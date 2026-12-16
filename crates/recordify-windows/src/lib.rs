//! Windows capture backend.

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::*;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::*;

pub mod media;
pub mod permissions;

pub use recordify_core::{
    AudioAppOption, CaptureError, CaptureEvent, CaptureInfo, CaptureSource, EventHandler, PermissionState, SourceList,
    SourceOption, TrimMode, AUDIO_BITRATE,
};
pub use recordify_mp4::{trim, write_clip};
