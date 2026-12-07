//! Headless end-to-end check of the capture pipeline: capture, keep a rolling buffer, save a clip
//! mid-capture, then trim it.
//!
//!   cargo run --release -p recordify-macos --example selftest -- [--seconds 12] [--buffer 5]
//!       [--out /tmp/clip.mp4] [--codec h264|hevc] [--fps 60] [--height 1080|native]
//!       [--no-audio] [--mic] [--window <bundle id>]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use recordify_core::{CaptureSettings, VideoCodec};
use recordify_macos::{host_time_now, list_sources, permissions, trim, write_clip, CaptureEngine, CaptureSource, TrimMode};

fn argument(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn flag(name: &str) -> bool {
    std::env::args().any(|a| a == name)
}

fn cpu_seconds() -> f64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    let t = |tv: libc::timeval| tv.tv_sec as f64 + tv.tv_usec as f64 / 1e6;
    t(usage.ru_utime) + t(usage.ru_stime)
}

fn max_rss_mb() -> f64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    usage.ru_maxrss as f64 / 1_048_576.0
}

fn main() {
    let seconds: u64 = argument("--seconds").and_then(|s| s.parse().ok()).unwrap_or(12);
    let buffer: f64 = argument("--buffer").and_then(|s| s.parse().ok()).unwrap_or(5.0);
    let output = PathBuf::from(argument("--out").unwrap_or_else(|| "/tmp/recordify-selftest.mp4".into()));
    let height = argument("--height").unwrap_or_else(|| "1080".into());
    let settings = CaptureSettings {
        buffer_seconds: buffer,
        frames_per_second: argument("--fps").and_then(|s| s.parse().ok()).unwrap_or(60),
        max_height: if height == "native" { None } else { height.parse().ok() },
        codec: if argument("--codec").as_deref() == Some("hevc") { VideoCodec::Hevc } else { VideoCodec::H264 },
        capture_system_audio: !flag("--no-audio"),
        capture_microphone: flag("--mic"),
        ..CaptureSettings::default()
    };

    // Window filters need a window-server connection, which a plain CLI only gets through AppKit.
    let mtm = objc2::MainThreadMarker::new().expect("main thread");
    let _app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    println!("Screen recording: {:?}, microphone: {:?}", permissions::screen_recording(), permissions::microphone());

    let sources = list_sources().unwrap_or_else(|e| fail(&e.to_string()));
    println!("{} display(s), {} window(s)", sources.displays.len(), sources.windows.len());
    let source = argument("--window").map(|bundle| {
        sources
            .windows
            .iter()
            .find(|w| matches!(&w.source, CaptureSource::Window { bundle_id: Some(b), .. } if *b == bundle))
            .map(|w| w.source.clone())
            .unwrap_or(CaptureSource::Window { id: 0, bundle_id: Some(bundle), title: None })
    });

    let engine = CaptureEngine::new();
    engine.set_event_handler(Arc::new(|event| println!("Engine event: {event:?}")));
    let info = engine.start(source.as_ref(), &settings).unwrap_or_else(|e| fail(&e.to_string()));
    println!(
        "Capturing {}: {}x{}, {} kbps, hardware encoder: {}",
        info.source_label, info.width, info.height, info.bitrate / 1000, info.hardware_encoder
    );

    let cpu_start = cpu_seconds();
    let wall_start = Instant::now();
    let mut saved = false;
    for tick in 1..=seconds {
        std::thread::sleep(Duration::from_secs(1));
        let s = engine.stats();
        println!(
            "t={tick:2}s buffered={:.2}s video={:.1}MB audio={:.1}MB maxrss={:.0}MB",
            s.buffered_seconds, s.video_bytes as f64 / 1e6, s.audio_bytes as f64 / 1e6, max_rss_mb()
        );
        if !saved && tick + 3 >= seconds {
            saved = true;
            let plan = engine.snapshot().unwrap_or_else(|| fail("buffer empty, nothing to save"));
            let last_video = plan.video.last().map(|v| unsafe { v.pts().seconds() }).unwrap_or(f64::NAN);
            println!(
                "Snapshot: {} video samples, {:.2}s, keyframe start: {}, audio sources={}, host clock - last video PTS = {:.3}s",
                plan.video.len(), plan.duration(), plan.starts_on_keyframe, plan.audio.len(), host_time_now() - last_video
            );
            for (i, chunks) in plan.audio.iter().enumerate() {
                if let (Some(first), Some(last)) = (chunks.first(), chunks.last()) {
                    println!(
                        "  audio source {i}: {} chunks, first chunk - clip start = {:.3}s, last end - last video PTS = {:.3}s",
                        chunks.len(), first.start - plan.start, last.end() - last_video
                    );
                }
            }
            let t0 = Instant::now();
            write_clip(&plan, &output).unwrap_or_else(|e| fail(&e.to_string()));
            println!("Saved {} in {:.2}s while capturing", output.display(), t0.elapsed().as_secs_f64());
        }
    }
    let cpu = cpu_seconds() - cpu_start;
    let wall = wall_start.elapsed().as_secs_f64();
    engine.stop();
    println!("Average CPU: {:.1}% of one core, max RSS {:.0} MB", cpu / wall * 100.0, max_rss_mb());

    for (mode, suffix) in [(TrimMode::Fast, "fast"), (TrimMode::Precise, "precise")] {
        let dest = output.with_file_name(format!("recordify-selftest-trim-{suffix}.mp4"));
        let t0 = Instant::now();
        match trim(&output, &dest, 1.0, buffer - 1.0, mode) {
            Ok(()) => println!("Trim {suffix}: {} in {:.2}s", dest.display(), t0.elapsed().as_secs_f64()),
            Err(e) => println!("Trim {suffix} FAILED: {e}"),
        }
    }
    println!("DONE");
}

fn fail(message: &str) -> ! {
    eprintln!("FAIL: {message}");
    std::process::exit(1);
}
