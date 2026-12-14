//! Minimal MP4 writer for Recordify's compressed rolling buffer.
//!
//! Video is H.264 (avc1) passthrough. Audio is AAC-LC (`mp4a`) so Chromium/WebView2
//! and common players can hear system sound and microphone in saved clips.

mod aac;
mod boxes;
mod h264;
mod trim;
mod write;

pub use trim::trim;
pub use write::write_clip;
