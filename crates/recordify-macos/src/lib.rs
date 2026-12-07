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

pub use capture::{host_time_now, CaptureEngine, CaptureEvent, CaptureInfo, EventHandler, VideoSample};
pub use error::CaptureError;
pub use export::{trim, TrimMode};
pub use writer::{write_clip, AUDIO_BITRATE};
pub use sources::{list_sources, CaptureSource, SourceList, SourceOption};
