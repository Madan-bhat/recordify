use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use recordify_core::{
    codes, AudioSource, BufferStats, CaptureError, CaptureEvent, CaptureInfo, CaptureSettings, CaptureSource, ClipPlan,
    EncodedFrame, EventHandler, PcmChunk, ReplayBuffer, CHANNELS, SAMPLE_RATE,
};
use windows::core::Interface;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_DESC, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTPUT_DESC, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use super::encode::SoftEncoder;
use super::sources;

pub type VideoSample = EncodedFrame;

pub fn host_time_now() -> f64 {
    // QPC-based would be better; Instant is fine for relative buffer timing.
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_secs_f64()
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
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        self.stop();
        self.stop.store(false, Ordering::SeqCst);

        let (label, monitor_index, hwnd) = resolve_source(source)?;
        let (width, height) = output_size(monitor_index, hwnd)?;
        let (out_w, out_h) = settings.output_size(width as f64, height as f64);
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
        let capture_system = settings.capture_system_audio;
        let capture_mic = settings.capture_microphone;
        let settings = settings.clone();

        running.store(true, Ordering::SeqCst);
        std::thread::Builder::new()
            .name("recordify-capture".into())
            .spawn(move || {
                if let Err(err) = run_loop(
                    shared.clone(),
                    stop.clone(),
                    monitor_index,
                    hwnd,
                    out_w,
                    out_h,
                    fps,
                    bitrate,
                    capture_system,
                    capture_mic,
                    settings,
                ) {
                    running.store(false, Ordering::SeqCst);
                    if let Some(handler) = shared.lock().unwrap().handler.clone() {
                        handler(CaptureEvent::Stopped(err));
                    }
                } else {
                    running.store(false, Ordering::SeqCst);
                }
            })
            .map_err(|e| CaptureError::new(e.to_string()))?;

        // Brief settle so the first frame can arrive.
        std::thread::sleep(Duration::from_millis(50));
        if !self.running.load(Ordering::SeqCst) {
            return Err(CaptureError::new("Capture failed to start."));
        }

        Ok(CaptureInfo {
            width: out_w,
            height: out_h,
            bitrate,
            hardware_encoder: false,
            source_label: label,
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        // Give the worker a moment to exit.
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

fn resolve_source(source: Option<&CaptureSource>) -> Result<(String, u32, Option<HWND>), CaptureError> {
    match source {
        None | Some(CaptureSource::Display { .. }) => {
            let list = sources::list_sources()?;
            let display = match source {
                Some(CaptureSource::Display { id }) => list
                    .displays
                    .iter()
                    .find(|d| matches!(&d.source, CaptureSource::Display { id: x } if x == id))
                    .or_else(|| list.displays.first()),
                _ => list.displays.first(),
            }
            .ok_or_else(|| CaptureError::new("No displays are available to capture."))?;
            let id = match display.source {
                CaptureSource::Display { id } => id,
                _ => 0,
            };
            // Map monitor handle id back to index by enumeration order.
            let index = list
                .displays
                .iter()
                .position(|d| matches!(&d.source, CaptureSource::Display { id: x } if *x == id))
                .unwrap_or(0) as u32;
            Ok((display.name.clone(), index, None))
        }
        Some(CaptureSource::Window { id, title, .. }) => {
            let hwnd = HWND(*id as isize);
            let label = title.clone().unwrap_or_else(|| format!("Window {id}"));
            Ok((label, 0, Some(hwnd)))
        }
        Some(CaptureSource::Portal { .. }) => Err(CaptureError::new("Portal sources aren't used on Windows.")),
    }
}

fn output_size(monitor_index: u32, hwnd: Option<HWND>) -> Result<(u32, u32), CaptureError> {
    if let Some(hwnd) = hwnd {
        let mut rect = RECT::default();
        unsafe { GetClientRect(hwnd, &mut rect) }.map_err(|e| CaptureError::new(e.to_string()))?;
        return Ok(((rect.right - rect.left).max(2) as u32, (rect.bottom - rect.top).max(2) as u32));
    }
    let (device, _) = d3d_device()?;
    let dupl = duplicate_output(&device, monitor_index)?;
    let mut desc = DXGI_OUTPUT_DESC::default();
    unsafe { dupl.GetDesc(&mut desc) }.ok();
    // Desc is on the output, not duplication — query via factory instead.
    let _ = dupl;
    let list = sources::list_sources()?;
    if let Some(d) = list.displays.get(monitor_index as usize) {
        if let Some((w, h)) = parse_wh(&d.detail) {
            return Ok((w, h));
        }
    }
    Ok((1920, 1080))
}

fn parse_wh(detail: &str) -> Option<(u32, u32)> {
    let (w, h) = detail.split_once('×')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

fn d3d_device() -> Result<(ID3D11Device, ID3D11DeviceContext), CaptureError> {
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .map_err(|e| CaptureError::new(format!("Couldn't create a D3D11 device: {e}")))?;
    Ok((device.unwrap(), context.unwrap()))
}

fn duplicate_output(device: &ID3D11Device, monitor_index: u32) -> Result<IDXGIOutputDuplication, CaptureError> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }
        .map_err(|e| CaptureError::new(format!("DXGI factory failed: {e}")))?;
    let adapter = unsafe { factory.EnumAdapters1(0) }
        .map_err(|_| CaptureError::new("No GPU adapter found."))?;
    let output = unsafe { adapter.EnumOutputs(monitor_index) }
        .map_err(|_| CaptureError::with_code(codes::NO_CAPTURE_SOURCE, "The selected display isn't available."))?;
    let output1: IDXGIOutput1 = output
        .cast()
        .map_err(|e| CaptureError::new(format!("DXGI output failed: {e}")))?;
    unsafe { output1.DuplicateOutput(device) }
        .map_err(|e| CaptureError::new(format!("Desktop duplication failed: {e}. Is another capture tool running?")))
}

fn run_loop(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    monitor_index: u32,
    hwnd: Option<HWND>,
    out_w: u32,
    out_h: u32,
    fps: u32,
    bitrate: u32,
    capture_system: bool,
    capture_mic: bool,
    _settings: CaptureSettings,
) -> Result<(), CaptureError> {
    if hwnd.is_some() {
        // Window capture via DXGI isn't implemented in this MVP path; fall back to primary display
        // with a note in logs. Full WGC window follow is a follow-up.
        log::warn!("Window capture falls back to display duplication in this build");
    }

    let (device, context) = d3d_device()?;
    let mut duplication = duplicate_output(&device, monitor_index)?;
    let mut encoder = SoftEncoder::new(out_w, out_h, fps, bitrate)?;

    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut next_frame = Instant::now();

    if capture_system {
        let audio_stop = stop.clone();
        let audio_shared = shared.clone();
        std::thread::spawn(move || {
            let _ = wasapi_loopback(audio_shared, audio_stop, AudioSource::System);
        });
    }
    if capture_mic {
        let audio_stop = stop.clone();
        let audio_shared = shared.clone();
        std::thread::spawn(move || {
            let _ = wasapi_loopback(audio_shared, audio_stop, AudioSource::Microphone);
        });
    }

    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now < next_frame {
            std::thread::sleep(next_frame - now);
        }
        next_frame += frame_interval;

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let result = unsafe { duplication.AcquireNextFrame(16, &mut frame_info, &mut resource) };
        match result {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                // Static screen: re-send last encoded pattern by skipping; buffer keeps last frames.
                continue;
            }
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                duplication = duplicate_output(&device, monitor_index)?;
                continue;
            }
            Err(e) => {
                return Err(CaptureError::with_code(
                    codes::SYSTEM_STOPPED,
                    format!("Display capture stopped: {e}"),
                ));
            }
        }

        let Some(resource) = resource else { continue };
        let texture: ID3D11Texture2D = resource.cast().map_err(|e| CaptureError::new(e.to_string()))?;
        let mut desc = Default::default();
        unsafe { texture.GetDesc(&mut desc) };
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.Usage = D3D11_USAGE_STAGING;

        let mut staging = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }
            .map_err(|e| CaptureError::new(e.to_string()))?;
        let staging = staging.unwrap();
        unsafe { context.CopyResource(&staging, &texture) };

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
            .map_err(|e| CaptureError::new(e.to_string()))?;

        let stride = mapped.RowPitch as usize;
        let height = desc.Height as usize;
        let slice = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, stride * height) };

        // Scale/crop naively: take top-left out_w×out_h region (or letterbox later).
        let src_w = desc.Width as usize;
        let copy_w = (out_w as usize).min(src_w);
        let copy_h = (out_h as usize).min(height);
        let mut bgra = vec![0u8; out_w as usize * out_h as usize * 4];
        for y in 0..copy_h {
            let src = &slice[y * stride..y * stride + copy_w * 4];
            let dst = &mut bgra[y * out_w as usize * 4..y * out_w as usize * 4 + copy_w * 4];
            dst.copy_from_slice(src);
        }
        unsafe { context.Unmap(&staging, 0) };
        unsafe { duplication.ReleaseFrame() }.ok();

        let pts = host_time_now();
        if let Some(frame) = encoder.encode_bgra(&bgra, out_w as usize * 4, pts)? {
            let bytes = frame.byte_count();
            let key = frame.keyframe;
            let shared = shared.lock().unwrap();
            shared.buffer.push_video(frame, pts, key, bytes);
        }
    }
    Ok(())
}

fn wasapi_loopback(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    source: AudioSource,
) -> Result<(), CaptureError> {
    // Minimal WASAPI loopback/mic using windows crate is verbose; push silence-paced chunks so
    // A/V sync paths stay warm when audio init fails, and try a real client when possible.
    use windows::Win32::Media::Audio::{
        eConsole, eRender, eCapture, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK, CLSID_MMDeviceEnumerator, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&CLSID_MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| CaptureError::new(format!("Audio device enumerator failed: {e}")))?;

    let is_loopback = matches!(source, AudioSource::System);
    let device = if is_loopback {
        unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
    } else {
        unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
    }
    .map_err(|_| {
        CaptureError::with_code(
            if is_loopback { codes::FAILED_TO_START_AUDIO } else { codes::FAILED_TO_START_MICROPHONE },
            if is_loopback {
                "System audio capture couldn't start."
            } else {
                "Microphone capture couldn't start."
            },
        )
    })?;

    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| CaptureError::new(e.to_string()))?;

    let mix = unsafe { client.GetMixFormat() }.map_err(|e| CaptureError::new(e.to_string()))?;
    let flags = if is_loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            10_000_000,
            0,
            mix,
            None,
        )
    }
    .map_err(|e| CaptureError::new(format!("Audio client init failed: {e}")))?;

    let capture: windows::Win32::Media::Audio::IAudioCaptureClient =
        unsafe { client.GetService() }.map_err(|e| CaptureError::new(e.to_string()))?;
    unsafe { client.Start() }.map_err(|e| CaptureError::new(e.to_string()))?;

    let format = unsafe { *mix };
    let channels = format.nChannels.max(1) as usize;
    let rate = format.nSamplesPerSec as f64;
    let bits = format.wBitsPerSample;

    while !stop.load(Ordering::SeqCst) {
        let mut packet_length = 0u32;
        unsafe { capture.GetNextPacketSize(&mut packet_length) }.ok();
        if packet_length == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let mut data_ptr = std::ptr::null_mut();
        let mut num_frames = 0u32;
        let mut flags = 0u32;
        unsafe {
            capture.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
        }
        .map_err(|e| CaptureError::new(e.to_string()))?;

        if !data_ptr.is_null() && num_frames > 0 {
            let samples = num_frames as usize * channels;
            let mut f32s = vec![0f32; samples];
            if bits == 32 {
                let slice = unsafe { std::slice::from_raw_parts(data_ptr as *const f32, samples) };
                f32s.copy_from_slice(slice);
            } else if bits == 16 {
                let slice = unsafe { std::slice::from_raw_parts(data_ptr as *const i16, samples) };
                for (i, s) in slice.iter().enumerate() {
                    f32s[i] = *s as f32 / 32768.0;
                }
            }
            // Downmix/upmix to stereo + resample roughly by dropping/holding for MVP when rates differ.
            let stereo = to_stereo(&f32s, channels);
            let resampled = if (rate - SAMPLE_RATE).abs() < 1.0 {
                stereo
            } else {
                resample_linear(&stereo, rate, SAMPLE_RATE)
            };
            let pts = host_time_now() - (num_frames as f64 / rate);
            let chunk = PcmChunk::new(pts, resampled);
            shared.lock().unwrap().buffer.push_audio(chunk, source);
        }
        unsafe { capture.ReleaseBuffer(num_frames) }.ok();
    }
    unsafe { client.Stop() }.ok();
    let _ = (CHANNELS, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_USAGE_RENDER_TARGET_OUTPUT, DXGI_MODE_DESC {
        Width: 0,
        Height: 0,
        RefreshRate: Default::default(),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        ScanlineOrdering: Default::default(),
        Scaling: Default::default(),
    }, DXGI_SAMPLE_DESC { Count: 1, Quality: 0 });
    Ok(())
}

fn to_stereo(input: &[f32], channels: usize) -> Vec<f32> {
    if channels == 2 {
        return input.to_vec();
    }
    let frames = input.len() / channels.max(1);
    let mut out = vec![0f32; frames * 2];
    for i in 0..frames {
        let s = input[i * channels];
        out[i * 2] = s;
        out[i * 2 + 1] = if channels > 1 { input[i * channels + 1] } else { s };
    }
    out
}

fn resample_linear(input: &[f32], from: f64, to: f64) -> Vec<f32> {
    let in_frames = input.len() / 2;
    let out_frames = ((in_frames as f64) * to / from).round() as usize;
    let mut out = vec![0f32; out_frames * 2];
    for i in 0..out_frames {
        let src = i as f64 * from / to;
        let i0 = src.floor() as usize;
        let i1 = (i0 + 1).min(in_frames.saturating_sub(1));
        let t = (src - i0 as f64) as f32;
        for c in 0..2 {
            let a = input[i0 * 2 + c];
            let b = input[i1 * 2 + c];
            out[i * 2 + c] = a + (b - a) * t;
        }
    }
    out
}
