//! Encodes synthetic frames with the hardware encoder, writes a clip, and trims it. Covers
//! everything after ScreenCaptureKit, so it runs on CI machines without Screen Recording access.
#![cfg(target_os = "macos")]

use std::ptr::{self, NonNull};
use std::sync::Arc;

use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMTime, CMSampleBuffer};
use objc2_core_video::{
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, CVPixelBuffer, CVPixelBufferCreate,
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use recordify_core::{AudioSource, PcmChunk, ReplayBuffer, VideoCodec};
use recordify_macos::encoder::{is_keyframe, VideoEncoder};
use recordify_macos::{media, trim, write_clip, TrimMode, VideoSample};

const W: usize = 1280;
const H: usize = 720;
const FPS: i32 = 30;

fn frame(index: usize) -> CFRetained<CVPixelBuffer> {
    let mut out: *mut CVPixelBuffer = ptr::null_mut();
    let status = unsafe {
        CVPixelBufferCreate(None, W, H, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, None, NonNull::from(&mut out))
    };
    assert_eq!(status, 0, "CVPixelBufferCreate");
    let buffer = unsafe { CFRetained::from_raw(NonNull::new(out).unwrap()) };
    unsafe { CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) };
    for (plane, rows, value) in [(0, H, None), (1, H / 2, Some(128u8))] {
        let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, plane) as *mut u8;
        let stride = CVPixelBufferGetBytesPerRowOfPlane(&buffer, plane);
        for y in 0..rows {
            let row = unsafe { std::slice::from_raw_parts_mut(base.add(y * stride), W) };
            for (x, px) in row.iter_mut().enumerate() {
                *px = value.unwrap_or(((x + y + index * 8) % 220 + 16) as u8);
            }
        }
    }
    unsafe { CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) };
    buffer
}

fn encode_seconds(codec: VideoCodec, seconds: usize, start: f64) -> Arc<ReplayBuffer<VideoSample>> {
    let buffer = Arc::new(ReplayBuffer::new(60.0, FPS as u32));
    let sink = buffer.clone();
    let mut encoder = VideoEncoder::new(
        W as u32,
        H as u32,
        FPS as u32,
        4_000_000,
        codec,
        Box::new(move |sample: &CMSampleBuffer| {
            let time = unsafe { sample.presentation_time_stamp().seconds() };
            let bytes = unsafe { sample.total_sample_size() };
            let retained = unsafe { CFRetained::retain(NonNull::from(sample)) };
            sink.push_video(VideoSample(retained), time, is_keyframe(sample), bytes);
        }),
    )
    .expect("hardware encoder");
    assert!(encoder.is_hardware_accelerated(), "expected a hardware encoder");
    for i in 0..seconds * FPS as usize {
        let pts = unsafe { CMTime::with_seconds(start + i as f64 / f64::from(FPS), 600_000) };
        assert!(encoder.encode(&frame(i), pts, unsafe { CMTime::new(1, FPS) }));
    }
    encoder.finish();
    buffer
}

fn tone(start: f64, seconds: f64) -> PcmChunk {
    let frames = (seconds * 48_000.0) as usize;
    let samples = (0..frames)
        .flat_map(|i| {
            let v = (i as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.25;
            [v, v]
        })
        .collect();
    PcmChunk::new(start, samples)
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("recordify-pipeline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn encodes_writes_and_trims_h264_with_audio() {
    let start = 5_000.0;
    let buffer = encode_seconds(VideoCodec::H264, 4, start);
    buffer.push_audio(tone(start, 4.0), AudioSource::System);

    let plan = buffer.snapshot(2.5, None).expect("buffered video");
    assert!((plan.duration() - 2.5).abs() < 1e-6);
    let clip = temp("clip.mp4");
    write_clip(&plan, &clip).expect("write clip");
    let duration = media::duration(&clip).expect("readable clip");
    assert!((duration - 2.5).abs() < 0.05, "clip duration {duration}");

    for (mode, name) in [(TrimMode::Fast, "fast.mp4"), (TrimMode::Precise, "precise.mp4")] {
        let out = temp(name);
        trim(&clip, &out, 0.5, 1.5, mode).expect("trim");
        let d = media::duration(&out).expect("readable trim");
        assert!((d - 1.0).abs() < 0.05, "{name} duration {d}");
    }
    let thumb = temp("thumb.jpg");
    media::write_thumbnail(&clip, &thumb, 320.0).expect("thumbnail");
    assert!(std::fs::metadata(&thumb).unwrap().len() > 1000);
    let _ = std::fs::remove_dir_all(clip.parent().unwrap());
}

#[test]
fn encodes_hevc_without_audio() {
    let buffer = encode_seconds(VideoCodec::Hevc, 2, 100.0);
    let plan = buffer.snapshot(1.0, None).expect("buffered video");
    assert!(plan.audio.is_empty());
    let clip = temp("hevc.mp4");
    write_clip(&plan, &clip).expect("write clip");
    let duration = media::duration(&clip).expect("readable clip");
    assert!((duration - 1.0).abs() < 0.05, "clip duration {duration}");
    let _ = std::fs::remove_file(clip);
}
