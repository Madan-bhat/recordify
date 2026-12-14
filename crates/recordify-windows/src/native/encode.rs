use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Level, Profile, QpRange,
    RateControlMode, UsageType,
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
        // Replay buffer is not a live call — NonRealTime spends more cycles for sharper screen text.
        // QP max is the real quality lever; Complexity alone barely changes perceived detail.
        let (complexity, qp, profile) = match quality {
            VideoQuality::Low => (Complexity::Low, QpRange::new(22, 40), Profile::Main),
            VideoQuality::Medium => (Complexity::Medium, QpRange::new(16, 34), Profile::High),
            VideoQuality::High => (Complexity::High, QpRange::new(10, 26), Profile::High),
        };
        let config = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentNonRealTime)
            .rate_control_mode(RateControlMode::Timestamp)
            .skip_frames(false)
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .bitrate(BitRate::from_bps(bitrate.max(500_000)))
            .intra_frame_period(IntraFramePeriod::from_num_frames(fps))
            .complexity(complexity)
            .qp(qp)
            .profile(profile)
            .level(Level::Level_4_1)
            .adaptive_quantization(false)
            .background_detection(false)
            .scene_change_detect(true);
        let encoder = Encoder::with_api_config(api, config)
            .map_err(|e| CaptureError::new(format!("Couldn't start the video encoder: {e}")))?;
        Ok(Self { encoder, width: w, height: h, fps })
    }

    pub fn encode_bgra(&mut self, bgra: &[u8], stride: usize, pts_secs: f64) -> Result<Option<EncodedFrame>, CaptureError> {
        let w = self.width as usize;
        let h = self.height as usize;
        if bgra.len() < stride.saturating_mul(h) {
            return Err(CaptureError::new("Captured frame was too small."));
        }
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let s = y * stride + x * 4;
                let d = (y * w + x) * 3;
                rgb[d] = bgra[s + 2];
                rgb[d + 1] = bgra[s + 1];
                rgb[d + 2] = bgra[s];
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

/// Nearest-neighbor scale of a BGRA frame into `out_w`×`out_h` (tightly packed).
pub fn scale_bgra(src: &[u8], src_w: usize, src_h: usize, src_stride: usize, out_w: usize, out_h: usize) -> Vec<u8> {
    scale_bgra_region(src, src_w, src_h, src_stride, 0, 0, src_w, src_h, out_w, out_h)
}

/// Center-crops the source to the output aspect ratio, then scales (cover-fit).
pub fn scale_bgra_cover(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    src_stride: usize,
    out_w: usize,
    out_h: usize,
) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || out_w == 0 || out_h == 0 {
        return vec![0u8; out_w.saturating_mul(out_h).saturating_mul(4)];
    }
    let src_aspect = src_w as f64 / src_h as f64;
    let out_aspect = out_w as f64 / out_h as f64;
    let (cw, ch, ox, oy) = if src_aspect > out_aspect {
        let cw = ((src_h as f64 * out_aspect).round() as usize).max(1).min(src_w);
        let ox = (src_w - cw) / 2;
        (cw, src_h, ox, 0)
    } else {
        let ch = ((src_w as f64 / out_aspect).round() as usize).max(1).min(src_h);
        let oy = (src_h - ch) / 2;
        (src_w, ch, 0, oy)
    };
    scale_bgra_region(src, src_w, src_h, src_stride, ox, oy, cw, ch, out_w, out_h)
}

fn scale_bgra_region(
    src: &[u8],
    _src_w: usize,
    _src_h: usize,
    src_stride: usize,
    ox: usize,
    oy: usize,
    cw: usize,
    ch: usize,
    out_w: usize,
    out_h: usize,
) -> Vec<u8> {
    let mut out = vec![0u8; out_w.saturating_mul(out_h).saturating_mul(4)];
    if cw == 0 || ch == 0 || out_w == 0 || out_h == 0 {
        return out;
    }
    // 1:1 copy path.
    if cw == out_w && ch == out_h {
        for y in 0..out_h {
            let s = (oy + y) * src_stride + ox * 4;
            let d = y * out_w * 4;
            let row = out_w * 4;
            if s + row <= src.len() && d + row <= out.len() {
                out[d..d + row].copy_from_slice(&src[s..s + row]);
            }
        }
        return out;
    }

    // Bilinear — nearest-neighbor made downscaled UI look soft even at High bitrate.
    let x_scale = cw as f64 / out_w as f64;
    let y_scale = ch as f64 / out_h as f64;
    let max_x = cw.saturating_sub(1);
    let max_y = ch.saturating_sub(1);
    for y in 0..out_h {
        let sy = (y as f64 + 0.5) * y_scale - 0.5;
        let sy0 = sy.floor().max(0.0) as usize;
        let sy1 = (sy0 + 1).min(max_y);
        let fy = (sy - sy0 as f64).clamp(0.0, 1.0);
        let iy = 1.0 - fy;
        for x in 0..out_w {
            let sx = (x as f64 + 0.5) * x_scale - 0.5;
            let sx0 = sx.floor().max(0.0) as usize;
            let sx1 = (sx0 + 1).min(max_x);
            let fx = (sx - sx0 as f64).clamp(0.0, 1.0);
            let ix = 1.0 - fx;

            let p = |px: usize, py: usize| {
                let i = (oy + py) * src_stride + (ox + px) * 4;
                if i + 4 <= src.len() {
                    [src[i], src[i + 1], src[i + 2], src[i + 3]]
                } else {
                    [0, 0, 0, 255]
                }
            };
            let a = p(sx0, sy0);
            let b = p(sx1, sy0);
            let c = p(sx0, sy1);
            let d4 = p(sx1, sy1);
            let d = (y * out_w + x) * 4;
            for ch_i in 0..4 {
                let top = a[ch_i] as f64 * ix + b[ch_i] as f64 * fx;
                let bot = c[ch_i] as f64 * ix + d4[ch_i] as f64 * fx;
                out[d + ch_i] = (top * iy + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// RGBA overlay (straight alpha) blended onto BGRA in the bottom-right corner.
pub fn blend_avatar_bgra(
    bgra: &mut [u8],
    frame_w: usize,
    frame_h: usize,
    rgba: &[u8],
    overlay_w: usize,
    overlay_h: usize,
) {
    if overlay_w == 0 || overlay_h == 0 || frame_w == 0 || frame_h == 0 {
        return;
    }
    if rgba.len() < overlay_w * overlay_h * 4 || bgra.len() < frame_w * frame_h * 4 {
        return;
    }
    let margin = (frame_h / 40).max(8);
    let dest_x = frame_w.saturating_sub(overlay_w + margin);
    let dest_y = frame_h.saturating_sub(overlay_h + margin);
    for y in 0..overlay_h {
        for x in 0..overlay_w {
            let si = (y * overlay_w + x) * 4;
            let a = rgba[si + 3] as u16;
            if a == 0 {
                continue;
            }
            let dx = dest_x + x;
            let dy = dest_y + y;
            if dx >= frame_w || dy >= frame_h {
                continue;
            }
            let di = (dy * frame_w + dx) * 4;
            let inv = 255 - a;
            // BGRA destination, RGBA source.
            bgra[di] = ((bgra[di] as u16 * inv + rgba[si + 2] as u16 * a) / 255) as u8;
            bgra[di + 1] = ((bgra[di + 1] as u16 * inv + rgba[si + 1] as u16 * a) / 255) as u8;
            bgra[di + 2] = ((bgra[di + 2] as u16 * inv + rgba[si] as u16 * a) / 255) as u8;
        }
    }
}

/// Load and resize an avatar image to `target_h` tall (width keeps aspect), RGBA.
pub fn load_avatar_rgba(path: &std::path::Path, target_h: u32) -> Option<(Vec<u8>, usize, usize)> {
    let img = image::open(path).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || target_h < 2 {
        return None;
    }
    let target_h = target_h & !1;
    let target_w = (((u64::from(w) * u64::from(target_h)) / u64::from(h)) as u32).max(2) & !1;
    let resized = image::imageops::resize(&img, target_w, target_h, image::imageops::FilterType::Triangle);
    Some((resized.into_raw(), target_w as usize, target_h as usize))
}
