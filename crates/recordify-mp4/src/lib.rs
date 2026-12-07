//! Minimal MP4 writer for Recordify's compressed rolling buffer.
//!
//! Video is H.264 (avc1) passthrough. Audio is interleaved stereo float PCM (`fl32`),
//! which VLC, mpv, and QuickTime play without an AAC encoder dependency.

mod boxes;
mod h264;
mod trim;
mod write;

pub use trim::trim;
pub use write::write_clip;
