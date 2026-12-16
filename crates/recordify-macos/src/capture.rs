use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{kCGColorSpaceSRGB, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2};
use objc2_core_media::{CMClock, CMSampleBuffer, CMTime};
use objc2_core_video::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamFrameInfoStatus, SCStreamOutput,
    SCStreamOutputType,
};
use recordify_core::{
    AudioNormalizer, AudioSource, BufferStats, CaptureError, CaptureEvent, CaptureInfo, CaptureSettings, CaptureSource,
    ClipPlan, EventHandler, ReplayBuffer,
};

use crate::app_audio::AppAudioCapture;
use crate::audio::chunk_from_sample;
use crate::cf;
use crate::encoder::{is_keyframe, VideoEncoder};
use crate::error;
use crate::sources::make_filter;

/// A compressed video sample held in the replay buffer.
#[derive(Clone)]
pub struct VideoSample(pub CFRetained<CMSampleBuffer>);

// Encoded sample buffers are immutable once emitted; CF retain/release is thread-safe.
unsafe impl Send for VideoSample {}
unsafe impl Sync for VideoSample {}

impl VideoSample {
    pub fn pts(&self) -> CMTime {
        unsafe { self.0.presentation_time_stamp() }
    }
}

struct EncoderParams {
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
    settings: CaptureSettings,
}

pub(crate) struct Shared {
    buffer: ReplayBuffer<VideoSample>,
    encoder: Mutex<Option<VideoEncoder>>,
    params: Mutex<Option<EncoderParams>>,
    system_audio: Mutex<AudioNormalizer>,
    microphone: Mutex<AudioNormalizer>,
    events: Mutex<Option<EventHandler>>,
    running: AtomicBool,
}

impl Shared {
    fn make_encoder(self: &Arc<Self>, p: &EncoderParams) -> Result<VideoEncoder, CaptureError> {
        let weak: Weak<Shared> = Arc::downgrade(self);
        VideoEncoder::new(
            p.width,
            p.height,
            p.fps,
            p.bitrate,
            p.settings.codec,
            Box::new(move |sample| {
                let Some(shared) = weak.upgrade() else { return };
                let retained = unsafe { CFRetained::retain(std::ptr::NonNull::from(sample)) };
                let time = unsafe { sample.presentation_time_stamp().seconds() };
                let bytes = unsafe { sample.total_sample_size() };
                shared.buffer.push_video(VideoSample(retained), time, is_keyframe(sample), bytes);
            }),
        )
        .map_err(|e| CaptureError::new(e.to_string()))
    }

    fn emit(&self, event: CaptureEvent) {
        let handler = self.events.lock().unwrap().clone();
        if let Some(handler) = handler {
            handler(event);
        }
    }

    fn finish_encoder(&self) {
        if let Some(mut encoder) = self.encoder.lock().unwrap().take() {
            encoder.finish();
        }
    }

    fn handle_video(self: &Arc<Self>, sample: &CMSampleBuffer) {
        let Some(attachments) = (unsafe { sample.sample_attachments_array(false) }) else { return };
        let key: &CFType = unsafe { &*(SCStreamFrameInfoStatus as *const NSString as *const CFType) };
        let status = cf::first_attachment_i64(&attachments, key).map(|v| SCFrameStatus(v as isize));
        if !matches!(status, Some(SCFrameStatus::Complete | SCFrameStatus::Started)) {
            return;
        }
        let Some(image) = (unsafe { sample.image_buffer() }) else { return };
        let (pts, duration) = unsafe { (sample.presentation_time_stamp(), sample.duration()) };

        let mut guard = self.encoder.lock().unwrap();
        let Some(encoder) = guard.as_ref() else { return };
        if encoder.encode(&image, pts, duration) {
            return;
        }
        // The hardware encoder can be torn down underneath us (for example around sleep); rebuild it.
        log::warn!("encoder session invalidated; recreating");
        if let Some(mut old) = guard.take() {
            old.finish();
        }
        self.buffer.clear();
        let params = self.params.lock().unwrap();
        *guard = params.as_ref().and_then(|p| self.make_encoder(p).ok());
    }

    pub(crate) fn handle_audio(&self, sample: &CMSampleBuffer, source: AudioSource) {
        let normalizer = match source {
            AudioSource::System => &self.system_audio,
            AudioSource::Microphone => &self.microphone,
        };
        if let Some(chunk) = chunk_from_sample(sample, &mut normalizer.lock().unwrap()) {
            self.buffer.push_audio(chunk, source);
        }
    }
}

struct HandlerIvars {
    shared: Arc<Shared>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RecordifyStreamHandler"]
    #[ivars = HandlerIvars]
    struct StreamHandler;

    unsafe impl NSObjectProtocol for StreamHandler {}

    unsafe impl SCStreamOutput for StreamHandler {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if !unsafe { sample.is_valid() } {
                return;
            }
            let shared = &self.ivars().shared;
            match kind {
                SCStreamOutputType::Screen => shared.handle_video(sample),
                SCStreamOutputType::Audio => shared.handle_audio(sample, AudioSource::System),
                SCStreamOutputType::Microphone => shared.handle_audio(sample, AudioSource::Microphone),
                _ => {}
            }
        }
    }

    unsafe impl SCStreamDelegate for StreamHandler {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop(&self, _stream: &SCStream, error: &NSError) {
            let shared = &self.ivars().shared;
            let error = error::from_ns(error);
            log::warn!("stream stopped: {error}");
            if shared.running.swap(false, Ordering::SeqCst) {
                shared.finish_encoder();
                shared.emit(CaptureEvent::Stopped(error));
            }
        }

        #[unsafe(method(streamDidBecomeInactive:))]
        fn stream_did_become_inactive(&self, _stream: &SCStream) {
            self.ivars().shared.emit(CaptureEvent::SourceInactive);
        }

        #[unsafe(method(streamDidBecomeActive:))]
        fn stream_did_become_active(&self, _stream: &SCStream) {
            self.ivars().shared.emit(CaptureEvent::SourceActive);
        }
    }
);

impl StreamHandler {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(HandlerIvars { shared });
        unsafe { msg_send![super(this), init] }
    }
}

struct ActiveStream {
    stream: Retained<SCStream>,
    _handler: Retained<StreamHandler>,
    _queues: Vec<DispatchRetained<DispatchQueue>>,
    app_audio: Option<AppAudioCapture>,
}

// The stream is only started/stopped under the engine's mutex; SCStream itself is thread-safe.
unsafe impl Send for ActiveStream {}

/// Owns the ScreenCaptureKit stream, the encoder, and the replay buffer.
/// `start` and `stop` block until ScreenCaptureKit responds, so call them off the main thread.
pub struct CaptureEngine {
    shared: Arc<Shared>,
    stream: Mutex<Option<ActiveStream>>,
    buffer_seconds: Mutex<f64>,
}

impl Default for CaptureEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn wait_for_completion(start: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), CaptureError> {
    let (tx, rx) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |error: *mut NSError| {
        let result = if error.is_null() { Ok(()) } else { Err(error::from_ptr(error, "Capture failed.")) };
        let _ = tx.send(result);
    });
    start(&block);
    rx.recv_timeout(Duration::from_secs(15)).map_err(|_| CaptureError::new("ScreenCaptureKit didn't respond."))?
}

pub fn host_time_now() -> f64 {
    unsafe { CMClock::host_time_clock().time().seconds() }
}

impl CaptureEngine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                buffer: ReplayBuffer::new(30.0, 60),
                encoder: Mutex::new(None),
                params: Mutex::new(None),
                system_audio: Mutex::default(),
                microphone: Mutex::default(),
                events: Mutex::new(None),
                running: AtomicBool::new(false),
            }),
            stream: Mutex::new(None),
            buffer_seconds: Mutex::new(30.0),
        }
    }

    pub fn set_event_handler(&self, handler: EventHandler) {
        *self.shared.events.lock().unwrap() = Some(handler);
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::SeqCst)
    }

    pub fn stats(&self) -> BufferStats {
        self.shared.buffer.stats()
    }

    pub fn start(&self, source: Option<&CaptureSource>, settings: &CaptureSettings) -> Result<CaptureInfo, CaptureError> {
        self.stop();
        let mut slot = self.stream.lock().unwrap();
        let (filter, label) = make_filter(source)?;

        let scale = f64::from(unsafe { filter.pointPixelScale() });
        let rect = unsafe { filter.contentRect() };
        let (width, height) = settings.output_size(rect.size.width * scale, rect.size.height * scale);
        let bitrate = settings.bitrate(width, height);
        let fps = settings.frames_per_second.max(1);

        let shared = &self.shared;
        shared.buffer.clear();
        shared.buffer.configure(settings.buffer_seconds, fps);
        *shared.system_audio.lock().unwrap() = AudioNormalizer::default();
        *shared.microphone.lock().unwrap() = AudioNormalizer::default();
        *self.buffer_seconds.lock().unwrap() = settings.buffer_seconds;

        let params = EncoderParams { width, height, fps, bitrate, settings: settings.clone() };
        let encoder = shared.make_encoder(&params)?;
        let hardware_encoder = encoder.is_hardware_accelerated();
        *shared.encoder.lock().unwrap() = Some(encoder);
        *shared.params.lock().unwrap() = Some(params);

        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(width as usize);
            config.setHeight(height as usize);
            config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
            config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            config.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
            config.setColorSpaceName(kCGColorSpaceSRGB);
            config.setQueueDepth(5);
            config.setShowsCursor(settings.shows_cursor);
            config.setScalesToFit(true);
            if settings.vertical_shorts {
                // Center-crop the content filter's rect to 9:16 (points), then scale to output.
                let cw = rect.size.width;
                let ch = rect.size.height;
                let target_aspect = 9.0 / 16.0;
                let (crop_w, crop_h, ox, oy) = if cw / ch > target_aspect {
                    let crop_w = ch * target_aspect;
                    (crop_w, ch, (cw - crop_w) * 0.5, 0.0)
                } else {
                    let crop_h = cw / target_aspect;
                    (cw, crop_h, 0.0, (ch - crop_h) * 0.5)
                };
                let crop = CGRect {
                    origin: CGPoint { x: rect.origin.x + ox, y: rect.origin.y + oy },
                    size: CGSize { width: crop_w, height: crop_h },
                };
                config.setSourceRect(crop);
                config.setPreservesAspectRatio(true);
            } else {
                config.setPreservesAspectRatio(true);
            }
            let use_app_audio = settings.capture_system_audio && !settings.system_audio_apps.is_empty();
            config.setCapturesAudio(settings.capture_system_audio && !use_app_audio);
            config.setSampleRate(48_000);
            config.setChannelCount(2);
            config.setExcludesCurrentProcessAudio(true);
            config.setCaptureMicrophone(settings.capture_microphone);
            config.setStreamName(Some(&NSString::from_str("Recordify")));
        }

        let use_app_audio = settings.capture_system_audio && !settings.system_audio_apps.is_empty();
        let handler = StreamHandler::new(shared.clone());
        let delegate = ProtocolObject::<dyn SCStreamDelegate>::from_ref(&*handler);
        let output = ProtocolObject::<dyn SCStreamOutput>::from_ref(&*handler);
        let stream =
            unsafe { SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, Some(delegate)) };

        let mut outputs = vec![(SCStreamOutputType::Screen, "recordify.capture.video")];
        if settings.capture_system_audio && !use_app_audio {
            outputs.push((SCStreamOutputType::Audio, "recordify.capture.audio"));
        }
        if settings.capture_microphone {
            outputs.push((SCStreamOutputType::Microphone, "recordify.capture.mic"));
        }
        let mut queues = Vec::new();
        let result = (|| {
            for (kind, label) in outputs {
                let queue = DispatchQueue::new(label, None);
                unsafe { stream.addStreamOutput_type_sampleHandlerQueue_error(output, kind, Some(&queue)) }
                    .map_err(|e| error::from_ns(&e))?;
                queues.push(queue);
            }
            shared.running.store(true, Ordering::SeqCst);
            wait_for_completion(|done| unsafe { stream.startCaptureWithCompletionHandler(Some(done)) })
        })();
        if let Err(e) = result {
            shared.running.store(false, Ordering::SeqCst);
            shared.finish_encoder();
            return Err(e);
        }

        let app_audio = if use_app_audio {
            Some(AppAudioCapture::start(shared.clone(), settings.system_audio_apps.clone()))
        } else {
            None
        };

        log::info!("capture started {width}x{height} @{fps}fps {bitrate}bps hw={hardware_encoder}");
        *slot = Some(ActiveStream { stream, _handler: handler, _queues: queues, app_audio });
        Ok(CaptureInfo { width, height, bitrate, hardware_encoder, source_label: label })
    }

    /// Stops capture and flushes the encoder. Buffered footage stays available for saving.
    pub fn stop(&self) {
        let Some(mut active) = self.stream.lock().unwrap().take() else { return };
        if let Some(mut app_audio) = active.app_audio.take() {
            app_audio.stop();
        }
        let was_running = self.shared.running.swap(false, Ordering::SeqCst);
        if was_running {
            if let Err(e) = wait_for_completion(|done| unsafe { active.stream.stopCaptureWithCompletionHandler(Some(done)) })
            {
                log::warn!("stopCapture failed: {e}");
            }
        }
        self.shared.finish_encoder();
    }

    /// Plans a clip of the configured buffer length ending now. ScreenCaptureKit stamps samples on
    /// the host clock (verified by the self-test), so "now" is comparable with sample times.
    pub fn snapshot(&self) -> Option<ClipPlan<VideoSample>> {
        let now = self.is_running().then(host_time_now);
        self.shared.buffer.snapshot(*self.buffer_seconds.lock().unwrap(), now)
    }
}

impl Drop for CaptureEngine {
    fn drop(&mut self) {
        self.stop();
    }
}
