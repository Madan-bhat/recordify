//! Synthetic encode → mux → trim path for CI (no live desktop required).
#![cfg(windows)]

use std::time::Duration;

use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod};
use openh264::formats::{RgbSliceU8, YUVBuffer};
use openh264::OpenH264API;
use recordify_core::{ClipPlan, EncodedFrame, PcmChunk, TrimMode, VideoCodec, SAMPLE_RATE};
use recordify_windows::{media, trim, write_clip};
use tempfile::tempdir;

fn tone(seconds: f64, hz: f64) -> Vec<f32> {
    let n = (seconds * SAMPLE_RATE) as usize;
    let mut samples = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = i as f64 / SAMPLE_RATE;
        let s = (t * hz * std::f64::consts::TAU).sin() as f32 * 0.2;
        samples.push(s);
        samples.push(s);
    }
    samples
}

fn encode_pattern(seconds: f64, fps: u32, width: u32, height: u32) -> Vec<EncodedFrame> {
    let api = OpenH264API::from_source();
    let config = EncoderConfig::new()
        .max_frame_rate(FrameRate::from_hz(fps as f32))
        .bitrate(BitRate::from_bps(2_000_000))
        .intra_frame_period(IntraFramePeriod::from_num_frames(fps));
    let mut encoder = Encoder::with_api_config(api, config).expect("encoder");
    let frames = (seconds * fps as f64).round() as u32;
    let mut out = Vec::new();
    for i in 0..frames {
        let mut rgb = vec![0u8; (width * height * 3) as usize];
        let shade = ((i * 17) % 255) as u8;
        for px in rgb.chunks_exact_mut(3) {
            px[0] = shade;
            px[1] = 40;
            px[2] = 200u8.wrapping_sub(shade);
        }
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (width as usize, height as usize)));
        let bitstream = encoder.encode(&yuv).expect("encode");
        let mut bytes = Vec::new();
        bitstream.write_vec(&mut bytes);
        let pts = i as f64 / fps as f64;
        out.push(EncodedFrame {
            data: bytes,
            pts_secs: pts,
            duration_secs: 1.0 / fps as f64,
            keyframe: i % fps == 0,
            width,
            height,
            codec: VideoCodec::H264,
            annex_b: true,
            codec_config: None,
        });
    }
    out
}

#[test]
fn encodes_writes_and_trims_h264_with_audio() {
    let dir = tempdir().unwrap();
    let clip = dir.path().join("clip.mp4");
    let video = encode_pattern(2.0, 30, 320, 180);
    let audio = vec![vec![PcmChunk::new(0.0, tone(2.0, 440.0))]];
    let video_bytes = video.iter().map(|f| f.data.len()).sum();
    let plan = ClipPlan {
        video,
        start: 0.0,
        starts_on_keyframe: true,
        end: 2.0,
        audio,
        video_bytes,
    };
    write_clip(&plan, &clip).expect("write");
    let duration = media::duration(&clip).expect("duration");
    assert!(duration > 1.5 && duration < 2.5, "duration={duration}");

    let fast = dir.path().join("fast.mp4");
    trim(&clip, &fast, 0.2, 1.2, TrimMode::Fast).expect("fast trim");
    assert!(fast.metadata().unwrap().len() > 100);

    let precise = dir.path().join("precise.mp4");
    trim(&clip, &precise, 0.2, 1.2, TrimMode::Precise).expect("precise trim");
    assert!(precise.metadata().unwrap().len() > 100);

    // Keep the test from racing the filesystem on slow runners.
    std::thread::sleep(Duration::from_millis(10));
}

#[test]
fn lists_displays_without_deadlocking() {
    // Regression: EnumDisplayMonitors used to re-lock a Mutex held by list_sources.
    let list = recordify_windows::list_sources().expect("list_sources");
    assert!(!list.displays.is_empty(), "expected at least one display");
}
