use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, RateControlMode, UsageType,
};
use openh264::formats::{RgbSliceU8, YUVBuffer};
use openh264::{OpenH264API, Timestamp};
use recordify_core::{CaptureError, EncodedFrame, VideoCodec, VideoQuality};

pub struct SoftEncoder {
    encoder: Encoder,
    width: u32,
    height: u32,
    fps: u32,
}

impl SoftEncoder {
    pub fn new(width: u32, height: u32, fps: u32, bitrate: u32, quality: VideoQuality) -> Result<Self, CaptureError> {
        let w = width & !1;
        let h = height & !1;
        let fps = fps.max(1);
        let api = OpenH264API::from_source();
        let config = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(false)
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .bitrate(BitRate::from_bps(bitrate.max(500_000)))
            .intra_frame_period(IntraFramePeriod::from_num_frames(fps))
            .complexity(match quality {
                VideoQuality::Low => Complexity::Low,
                VideoQuality::Medium => Complexity::Medium,
                VideoQuality::High => Complexity::High,
            });
        let encoder = Encoder::with_api_config(api, config)
            .map_err(|e| CaptureError::new(format!("Couldn't start the video encoder: {e}")))?;
        Ok(Self { encoder, width: w, height: h, fps })
    }

    pub fn encode_rgba(&mut self, rgba: &[u8], stride: usize, pts_secs: f64) -> Result<Option<EncodedFrame>, CaptureError> {
        let w = self.width as usize;
        let h = self.height as usize;
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let s = y * stride + x * 4;
                if s + 3 >= rgba.len() {
                    break;
                }
                let d = (y * w + x) * 3;
                rgb[d] = rgba[s];
                rgb[d + 1] = rgba[s + 1];
                rgb[d + 2] = rgba[s + 2];
            }
        }
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (w, h)));
        let ts = Timestamp::from_millis((pts_secs.max(0.0) * 1000.0) as u64);
        let bitstream = self
            .encoder
            .encode_at(&yuv, ts)
            .map_err(|e| CaptureError::new(format!("Encode failed: {e}")))?;
        let mut bytes = Vec::new();
        bitstream.write_vec(&mut bytes);
        if bytes.is_empty() {
            return Ok(None);
        }
        let keyframe = bytes.windows(5).any(|w| w[0..4] == [0, 0, 0, 1] && (w[4] & 0x1f) == 5)
            || bytes.windows(4).any(|w| w[0..3] == [0, 0, 1] && (w[3] & 0x1f) == 5);
        Ok(Some(EncodedFrame {
            data: bytes,
            pts_secs,
            duration_secs: 1.0 / f64::from(self.fps),
            keyframe,
            width: self.width,
            height: self.height,
            codec: VideoCodec::H264,
            annex_b: true,
            codec_config: None,
        }))
    }
}
