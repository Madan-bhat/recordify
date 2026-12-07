//! macOS capture backend: ScreenCaptureKit capture, VideoToolbox hardware encoding, and
//! AVFoundation clip writing and trimming, all through `objc2` bindings.
#![cfg(target_os = "macos")]

mod audio;
mod capture;
mod cf;
pub mod encoder;
mod error;
mod export;
pub mod media;
pub mod permissions;
mod sources;
mod writer;

pub use capture::{host_time_now, CaptureEngine, VideoSample};
pub use export::trim;
pub use recordify_core::{
    CaptureError, CaptureEvent, CaptureInfo, CaptureSource, EventHandler, PermissionState, SourceList, SourceOption,
    TrimMode, AUDIO_BITRATE,
};
pub use sources::list_sources;
pub use writer::write_clip;
