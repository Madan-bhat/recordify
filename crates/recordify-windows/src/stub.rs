//! Non-Windows stub so the crate typechecks in a macOS/Linux workspace build.

use std::sync::{Arc, Mutex};

use recordify_core::{
    codes, AudioAppOption, BufferStats, CaptureError, CaptureInfo, CaptureSettings, CaptureSource, ClipPlan,
    EncodedFrame, EventHandler, ReplayBuffer, SourceList,
};

pub type VideoSample = EncodedFrame;

pub struct CaptureEngine {
    buffer: ReplayBuffer<EncodedFrame>,
    handler: Mutex<Option<EventHandler>>,
    running: Mutex<bool>,
}

impl CaptureEngine {
    pub fn new() -> Self {
        Self {
            buffer: ReplayBuffer::new(30.0, 60),
            handler: Mutex::new(None),
            running: Mutex::new(false),
        }
    }

    pub fn set_event_handler(&self, handler: EventHandler) {
        *self.handler.lock().unwrap() = Some(handler);
    }

    pub fn is_running(&self) -> bool {
        *self.running.lock().unwrap()
    }

    pub fn stats(&self) -> BufferStats {
        self.buffer.stats()
    }

    pub fn start(&self, _source: Option<&CaptureSource>, _settings: &CaptureSettings) -> Result<CaptureInfo, CaptureError> {
        Err(CaptureError::with_code(
            codes::UNSUPPORTED,
            "The Windows capture backend only runs on Windows.",
        ))
    }

    pub fn stop(&self) {
        *self.running.lock().unwrap() = false;
    }

    pub fn snapshot(&self) -> Option<ClipPlan<EncodedFrame>> {
        None
    }
}

pub fn list_sources() -> Result<SourceList, CaptureError> {
    Ok(SourceList::default())
}

pub fn list_audio_apps() -> Result<Vec<AudioAppOption>, CaptureError> {
    Ok(Vec::new())
}

pub fn host_time_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

// Silence unused import in stub builds.
#[allow(dead_code)]
fn _keep(arc: Arc<()>) {
    let _ = arc;
}
