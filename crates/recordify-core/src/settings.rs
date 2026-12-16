use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
}

impl VideoCodec {
    /// H.264 hardware encoders top out at 4096 pixels wide.
    pub fn max_width(self) -> u32 {
        match self {
            VideoCodec::H264 => 4096,
            VideoCodec::Hevc => 8192,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VideoQuality {
    Low,
    #[default]
    Medium,
    High,
}

impl VideoQuality {
    /// Average bits per pixel per frame for screen capture.
    /// Higher than camera-oriented defaults — UI text/edges need more bits, and Low/High
    /// must diverge enough to be obvious on software H.264 (Windows/Linux).
    fn bits_per_pixel(self) -> f64 {
        match self {
            // Tuned for software H.264 (Windows/Linux OpenH264 caps out ~25 Mbps).
            VideoQuality::Low => 0.08,
            VideoQuality::Medium => 0.14,
            VideoQuality::High => 0.20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureSettings {
    pub buffer_seconds: f64,
    pub frames_per_second: u32,
    /// Output height cap in pixels; `None` captures at the source's native pixel size.
    pub max_height: Option<u32>,
    pub codec: VideoCodec,
    pub quality: VideoQuality,
    pub capture_system_audio: bool,
    /// When non-empty and `capture_system_audio` is true, capture audio only from these app IDs
    /// (lowercase exe names on Windows). Empty captures all system audio.
    #[serde(default)]
    pub system_audio_apps: Vec<String>,
    pub capture_microphone: bool,
    pub shows_cursor: bool,
    /// Optional avatar image composited onto each frame (Windows today).
    #[serde(default)]
    pub overlay_avatar_path: Option<PathBuf>,
    /// Overlay height as percent of frame height (8–40).
    #[serde(default = "default_overlay_size")]
    pub overlay_size_percent: u32,
    /// Center-crop capture to 9:16 for Shorts.
    #[serde(default)]
    pub vertical_shorts: bool,
}

fn default_overlay_size() -> u32 {
    18
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            buffer_seconds: 30.0,
            frames_per_second: 60,
            max_height: Some(1080),
            codec: VideoCodec::H264,
            quality: VideoQuality::Medium,
            capture_system_audio: true,
            system_audio_apps: Vec::new(),
            capture_microphone: false,
            shows_cursor: true,
            overlay_avatar_path: None,
            overlay_size_percent: default_overlay_size(),
            vertical_shorts: false,
        }
    }
}

impl CaptureSettings {
    pub fn bitrate(&self, width: u32, height: u32) -> u32 {
        let mut bps = f64::from(width) * f64::from(height) * f64::from(self.frames_per_second)
            * self.quality.bits_per_pixel();
        if self.codec == VideoCodec::Hevc {
            bps *= 0.65;
        }
        bps.clamp(2_000_000.0, 50_000_000.0) as u32
    }

    /// Scales a native pixel size down to the height cap, keeping aspect ratio and even dimensions.
    /// When `vertical_shorts` is on, returns a 9:16 frame that fits inside the height cap.
    pub fn output_size(&self, native_width: f64, native_height: f64) -> (u32, u32) {
        if self.vertical_shorts {
            return self.vertical_output_size(native_width, native_height);
        }
        if native_width <= 0.0 || native_height <= 0.0 {
            return (1920, 1080);
        }
        let mut scale = 1.0;
        if let Some(max) = self.max_height {
            if native_height > f64::from(max) {
                scale = f64::from(max) / native_height;
            }
        }
        let max_width = f64::from(self.codec.max_width());
        if native_width * scale > max_width {
            scale = max_width / native_width;
        }
        let even = |v: f64| ((v.floor() as u32) & !1).max(2);
        (even(native_width * scale), even(native_height * scale))
    }

    /// 9:16 output sized to the height cap (or source height if smaller).
    pub fn vertical_output_size(&self, _native_width: f64, native_height: f64) -> (u32, u32) {
        let even = |v: f64| ((v.floor() as u32) & !1).max(2);
        let mut h = if native_height > 0.0 { native_height } else { 1920.0 };
        if let Some(max) = self.max_height {
            h = h.min(f64::from(max));
        }
        // Cap portrait width for H.264 as well.
        let mut w = h * 9.0 / 16.0;
        let max_width = f64::from(self.codec.max_width());
        if w > max_width {
            w = max_width;
            h = w * 16.0 / 9.0;
        }
        (even(w), even(h))
    }

    /// Rough in-memory size of a full buffer, for display in settings.
    pub fn estimated_buffer_bytes(&self, native_width: f64, native_height: f64) -> u64 {
        let (w, h) = self.output_size(native_width, native_height);
        let video = f64::from(self.bitrate(w, h));
        let sources = u32::from(self.capture_system_audio) + u32::from(self.capture_microphone);
        let audio = f64::from(sources) * 48_000.0 * 2.0 * 32.0;
        ((video + audio) * (self.buffer_seconds + 1.0) / 8.0) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_caps_height_and_stays_even() {
        let s = CaptureSettings { max_height: Some(1080), ..Default::default() };
        let (w, h) = s.output_size(2940.0, 1912.0);
        assert_eq!(h, 1080);
        assert_eq!(w % 2, 0);
        assert!((f64::from(w) / f64::from(h) - 2940.0 / 1912.0).abs() < 0.01);
    }

    #[test]
    fn h264_width_is_limited() {
        let s = CaptureSettings { max_height: None, codec: VideoCodec::H264, ..Default::default() };
        assert!(s.output_size(6016.0, 3384.0).0 <= 4096);
    }

    #[test]
    fn bitrate_is_clamped() {
        let s = CaptureSettings::default();
        assert_eq!(s.bitrate(16, 16), 2_000_000);
        assert_eq!(s.bitrate(8000, 8000), 50_000_000);
    }

    #[test]
    fn quality_spreads_bitrate_at_1080p60() {
        let base = CaptureSettings {
            frames_per_second: 60,
            max_height: Some(1080),
            ..Default::default()
        };
        let (w, h) = (1920u32, 1080u32);
        let low = CaptureSettings {
            quality: VideoQuality::Low,
            ..base.clone()
        }
        .bitrate(w, h);
        let medium = CaptureSettings {
            quality: VideoQuality::Medium,
            ..base.clone()
        }
        .bitrate(w, h);
        let high = CaptureSettings {
            quality: VideoQuality::High,
            ..base
        }
        .bitrate(w, h);
        assert!(low < medium && medium < high, "{low} < {medium} < {high}");
        // High should be clearly above Low (screen bpp spread), not a tiny bump.
        assert!(high >= low * 2, "high {high} should be ≥ 2× low {low}");
    }

    #[test]
    fn vertical_shorts_is_9_16() {
        let s = CaptureSettings {
            vertical_shorts: true,
            max_height: Some(1920),
            ..Default::default()
        };
        let (w, h) = s.output_size(1920.0, 1080.0);
        assert_eq!(h % 2, 0);
        assert_eq!(w % 2, 0);
        assert!((f64::from(w) / f64::from(h) - 9.0 / 16.0).abs() < 0.02);
    }
}
