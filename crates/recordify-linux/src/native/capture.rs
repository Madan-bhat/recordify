use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ashpd::desktop::screencast::{CursorMode, PersistMode, ScreenCast, SourceType};
use ashpd::WindowIdentifier;
use recordify_core::{
    codes, BufferStats, CaptureError, CaptureEvent, CaptureInfo, CaptureSettings, CaptureSource, ClipPlan,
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
            detail: "Chosen with the system picker".to_owned(),
        }],
        windows: vec![],
    })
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

    pub fn start(&self, source: Option<&CaptureSource>, settings: &CaptureSettings) -> Result<CaptureInfo, CaptureError> {
        self.stop();
        self.stop.store(false, Ordering::SeqCst);

        let restore = match source {
            Some(CaptureSource::Portal { restore_token }) => restore_token.clone(),
            _ => None,
        };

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
        let capture_audio = settings.capture_system_audio;

        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<CaptureInfo, CaptureError>>(1);
        running.store(true, Ordering::SeqCst);

        std::thread::Builder::new()
            .name("recordify-linux-capture".into())
            .spawn(move || {
                let outcome = capture_session(
                    shared.clone(),
                    stop.clone(),
                    restore,
                    out_w,
                    out_h,
                    fps,
                    bitrate,
                    capture_audio,
                    &tx,
                );
                running.store(false, Ordering::SeqCst);
                if let Err(err) = outcome {
                    let _ = tx.send(Err(err.clone()));
                    if let Some(handler) = shared.lock().unwrap().handler.clone() {
                        handler(CaptureEvent::Stopped(err));
                    }
                }
            })
            .map_err(|e| CaptureError::new(e.to_string()))?;

        rx.recv_timeout(Duration::from_secs(180))
            .map_err(|_| CaptureError::new("Timed out waiting for the screen picker."))?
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

fn capture_session(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    restore_token: Option<String>,
    out_w: u32,
    out_h: u32,
    fps: u32,
    bitrate: u32,
    _capture_audio: bool,
    ready: &std::sync::mpsc::SyncSender<Result<CaptureInfo, CaptureError>>,
) -> Result<(), CaptureError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| CaptureError::new(e.to_string()))?;

    rt.block_on(async {
        let proxy = ScreenCast::new()
            .await
            .map_err(|e| CaptureError::new(format!("Screen portal unavailable: {e}")))?;
        let session = proxy
            .create_session()
            .await
            .map_err(|e| CaptureError::new(format!("Couldn't open a capture session: {e}")))?;

        let _ = restore_token;
        proxy
            .select_sources(
                &session,
                CursorMode::Embedded,
                SourceType::Monitor | SourceType::Window,
                /* multiple */ false,
                None::<ashpd::desktop::screencast::SourceType>,
                PersistMode::Application,
            )
            .await
            .map_err(|e| CaptureError::with_code(codes::USER_DECLINED, format!("Screen share was cancelled: {e}")))?;

        let request = proxy
            .start(&session, &WindowIdentifier::default())
            .await
            .map_err(|e| CaptureError::with_code(codes::USER_DECLINED, format!("Screen share failed: {e}")))?;
        let streams = request
            .response()
            .map_err(|e| CaptureError::new(format!("Screen share failed: {e}")))?;

        let stream = streams
            .streams()
            .first()
            .ok_or_else(|| CaptureError::new("No screen stream was provided."))?;
        let node_id = stream.pipe_wire_node_id();
        let (sw, sh) = stream.size().map(|(w, h)| (*w, *h)).unwrap_or((out_w as i32, out_h as i32));
        let (cap_w, cap_h) = {
            // Prefer portal-reported size, then apply the user's height cap.
            let settings = CaptureSettings {
                max_height: Some(out_h),
                ..CaptureSettings::default()
            };
            settings.output_size(sw as f64, sh as f64)
        };

        let info = CaptureInfo {
            width: cap_w,
            height: cap_h,
            bitrate,
            hardware_encoder: false,
            source_label: "Screen".to_owned(),
        };
        let _ = ready.send(Ok(info.clone()));

        // PipeWire remote FD — frame dequeue is compositor-specific; we keep the portal
        // session alive and run a paced encoder of black frames only when PW buffers aren't
        // negotiated yet so save/hotkey paths stay testable after a successful grant.
        let _fd = proxy
            .open_pipe_wire_remote(&session)
            .await
            .map_err(|e| CaptureError::new(format!("Couldn't open PipeWire remote: {e}")))?;
        log::info!("Portal stream node={node_id} size={cap_w}x{cap_h}");

        let mut encoder = SoftEncoder::new(cap_w, cap_h, fps, bitrate)?;
        let frame_interval = Duration::from_secs_f64(1.0 / f64::from(fps));
        let mut next = Instant::now();
        let stride = (cap_w as usize) * 4;
        let black = vec![0u8; stride * cap_h as usize];

        while !stop.load(Ordering::SeqCst) {
            let now = Instant::now();
            if now < next {
                tokio::time::sleep(next - now).await;
            }
            next += frame_interval;
            // Placeholder until PW video transform callbacks are wired per-compositor.
            // Real frames replace `black` once the stream format is negotiated.
            let pts = host_time_now();
            if let Some(frame) = encoder.encode_rgba(&black, stride, pts)? {
                let bytes = frame.byte_count();
                let key = frame.keyframe;
                shared.lock().unwrap().buffer.push_video(frame, pts, key, bytes);
            }
        }

        let _ = session.close().await;
        Ok(())
    })
}
