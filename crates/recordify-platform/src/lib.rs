//! Re-exports the capture backend for the current OS.

pub use recordify_core::{
    AudioAppOption, CaptureError, CaptureEvent, CaptureInfo, CaptureSource, EncodedFrame, EventHandler,
    PermissionState, SourceList, SourceOption, TrimMode, AUDIO_BITRATE,
};

#[cfg(target_os = "macos")]
pub use recordify_macos::{
    host_time_now, list_audio_apps, list_sources, media, permissions, trim, write_clip, CaptureEngine, VideoSample,
};

#[cfg(target_os = "windows")]
pub use recordify_windows::{
    host_time_now, list_audio_apps, list_sources, media, permissions, trim, write_clip, CaptureEngine, VideoSample,
};

#[cfg(target_os = "linux")]
pub use recordify_linux::{
    host_time_now, list_audio_apps, list_sources, media, permissions, trim, write_clip, CaptureEngine, VideoSample,
};

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
compile_error!("Recordify supports macOS, Windows, and Linux only.");
