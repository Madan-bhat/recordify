//! Platform-independent pieces of Recordify: settings math, the keyframe-aligned replay buffer,
//! audio normalization and mixing, shared capture API types, and clip file housekeeping.

pub mod audio;
pub mod gop;
pub mod replay;
pub mod settings;
pub mod storage;
pub mod types;

pub use audio::{mix, AudioNormalizer, InputLayout, PcmChunk, SampleFormat, CHANNELS, SAMPLE_RATE};
pub use replay::{AudioSource, BufferStats, ClipPlan, ReplayBuffer};
pub use settings::{CaptureSettings, VideoCodec, VideoQuality};
pub use storage::{check_space, new_clip_path, partial_path, remove_stale_partials, VIDEO_EXTENSIONS};
pub use types::{
    codes, AudioAppOption, CaptureError, CaptureEvent, CaptureInfo, CaptureSource, EncodedFrame, EventHandler,
    PermissionState, SourceList, SourceOption, TrimMode, AUDIO_BITRATE,
};
