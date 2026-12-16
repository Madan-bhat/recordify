//! Linux capture engine.
//!
//! Full xdg-desktop-portal + PipeWire frame dequeue is the intended path. Until that lands
//! against a stable ashpd API, Start Capture runs a software-encoded placeholder stream so the
//! app, CI bundles, and the OpenH264→MP4 pipeline stay exerciseable. Real portal capture will
//! replace the placeholder frame source without changing the public CaptureEngine API.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use recordify_core::{
    AudioAppOption, BufferStats, CaptureError, CaptureEvent, CaptureInfo, CaptureSettings, CaptureSource, ClipPlan,
    EncodedFrame, EventHandler, ReplayBuffer, SourceList, SourceOption,
};

use super::encode::SoftEncoder;

pub type VideoSample = EncodedFrame;

pub fn host_time_now() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

pub fn list_sources() -> Result<SourceList, CaptureError> {
    Ok(SourceList {
        displays: vec![SourceOption {
            source: CaptureSource::Portal { restore_token: None },
            name: "Screen or window…".to_owned(),
            detail: "System picker (portal) — coming soon; placeholder capture for now".to_owned(),
        }],
        windows: vec![],
    })
}

pub fn list_audio_apps() -> Result<Vec<AudioAppOption>, CaptureError> {
    Ok(Vec::new())
}

struct Shared {
    buffer: ReplayBuffer<EncodedFrame>,
    handler: Option<EventHandler>,
    buffer_seconds: f64,
}

pub struct CaptureEngine {
    shared: Arc<Mutex<Shared>>,
    running: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl CaptureEngine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared {
                buffer: ReplayBuffer::new(30.0, 60),
                handler: None,
                buffer_seconds: 30.0,
            })),
            running: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_event_handler(&self, handler: EventHandler) {
        self.shared.lock().unwrap().handler = Some(handler);
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn stats(&self) -> BufferStats {
        self.shared.lock().unwrap().buffer.stats()
    }

    pub fn start(&self, _source: Option<&CaptureSource>, settings: &CaptureSettings) -> Result<CaptureInfo, CaptureError> {
        self.stop();
        self.stop.store(false, Ordering::SeqCst);

        let (out_w, out_h) = settings.output_size(1920.0, 1080.0);
        let bitrate = settings.bitrate(out_w, out_h);
        {
            let mut shared = self.shared.lock().unwrap();
            shared.buffer = ReplayBuffer::new(settings.buffer_seconds, settings.frames_per_second);
            shared.buffer_seconds = settings.buffer_seconds;
        }

        let shared = self.shared.clone();
        let running = self.running.clone();
        let stop = self.stop.clone();
        let fps = settings.frames_per_second.max(1);
        let quality = settings.quality;

        running.store(true, Ordering::SeqCst);
        std::thread::Builder::new()
            .name("recordify-linux-capture".into())
            .spawn(move || {
                if let Err(err) = run_placeholder(shared.clone(), stop, out_w, out_h, fps, bitrate, quality) {
                    running.store(false, Ordering::SeqCst);
                    if let Some(handler) = shared.lock().unwrap().handler.clone() {
                        handler(CaptureEvent::Stopped(err));
                    }
                } else {
                    running.store(false, Ordering::SeqCst);
                }
            })
            .map_err(|e| CaptureError::new(e.to_string()))?;

        Ok(CaptureInfo {
            width: out_w,
            height: out_h,
            bitrate,
            hardware_encoder: false,
            source_label: "Screen (placeholder)".to_owned(),
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if !self.running.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn snapshot(&self) -> Option<ClipPlan<EncodedFrame>> {
        let shared = self.shared.lock().unwrap();
        let now = self.is_running().then(host_time_now);
        shared.buffer.snapshot(shared.buffer_seconds, now)
    }
}

fn run_placeholder(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
    quality: recordify_core::VideoQuality,
) -> Result<(), CaptureError> {
    let mut encoder = SoftEncoder::new(width, height, fps, bitrate, quality)?;
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut next = Instant::now();
    let stride = width as usize * 4;
    let mut frame_i = 0u32;

    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now < next {
            std::thread::sleep(next - now);
        }
        next += frame_interval;

        // Animated placeholder so saves produce non-empty visible video until portal PW lands.
        let mut rgba = vec![0u8; stride * height as usize];
        let shade = ((frame_i * 17) % 200) as u8;
        for px in rgba.chunks_exact_mut(4) {
            px[0] = shade;
            px[1] = 40;
            px[2] = 160;
            px[3] = 255;
        }
        frame_i = frame_i.wrapping_add(1);

        let pts = host_time_now();
        if let Some(frame) = encoder.encode_rgba(&rgba, stride, pts)? {
            let bytes = frame.byte_count();
            let key = frame.keyframe;
            shared.lock().unwrap().buffer.push_video(frame, pts, key, bytes);
        }
    }
    Ok(())
}
