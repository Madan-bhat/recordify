use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use recordify_core::{
    codes, AudioSource, BufferStats, CaptureError, CaptureEvent, CaptureInfo, CaptureSettings, CaptureSource,
    ClipPlan, EncodedFrame, EventHandler, ReplayBuffer, VideoQuality,
};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use super::encode::SoftEncoder;
use super::sources;

pub type VideoSample = EncodedFrame;

pub fn host_time_now() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

pub(super) struct Shared {
    pub(super) buffer: ReplayBuffer<EncodedFrame>,
    pub(super) handler: Option<EventHandler>,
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

        let (label, monitor_index) = resolve_source(source)?;
        let (width, height) = display_size(monitor_index)?;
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
        let quality = settings.quality;
        let vertical = settings.vertical_shorts;
        let overlay_path = settings.overlay_avatar_path.clone();
        let overlay_pct = settings.overlay_size_percent.clamp(8, 40);
        log::info!(
            "windows capture start {out_w}x{out_h} @{fps}fps {}bps quality={quality:?} vertical={vertical}",
            bitrate
        );

        if settings.capture_system_audio {
            if let Err(e) = super::audio::spawn(shared.clone(), stop.clone(), AudioSource::System) {
                log::warn!("system audio: {e}");
            }
        }
        if settings.capture_microphone {
            if let Err(e) = super::audio::spawn(shared.clone(), stop.clone(), AudioSource::Microphone) {
                log::warn!("microphone: {e}");
            }
        }

        running.store(true, Ordering::SeqCst);
        std::thread::Builder::new()
            .name("recordify-capture".into())
            .spawn(move || {
                let result = run_loop(
                    shared.clone(),
                    stop.clone(),
                    monitor_index,
                    out_w,
                    out_h,
                    fps,
                    bitrate,
                    quality,
                    vertical,
                    overlay_path,
                    overlay_pct,
                );
                stop.store(true, Ordering::SeqCst);
                running.store(false, Ordering::SeqCst);
                if let Err(err) = result {
                    if let Some(handler) = shared.lock().unwrap().handler.clone() {
                        handler(CaptureEvent::Stopped(err));
                    }
                }
            })
            .map_err(|e| CaptureError::new(e.to_string()))?;

        std::thread::sleep(Duration::from_millis(50));
        if !self.running.load(Ordering::SeqCst) {
            self.stop.store(true, Ordering::SeqCst);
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

fn resolve_source(source: Option<&CaptureSource>) -> Result<(String, u32), CaptureError> {
    // Displays only — avoid EnumWindows during start (can stall if a window is hung).
    let displays = sources::list_displays()?;
    match source {
        Some(CaptureSource::Window { title, .. }) => {
            // Window duplication via WGC is a follow-up; fall back to primary display.
            let label = title.clone().unwrap_or_else(|| "Window".into());
            Ok((format!("{label} (display)"), 0))
        }
        Some(CaptureSource::Display { id }) => {
            let (index, name) = displays
                .iter()
                .enumerate()
                .find(|(_, d)| matches!(&d.source, CaptureSource::Display { id: x } if x == id))
                .map(|(i, d)| (i as u32, d.name.clone()))
                .or_else(|| displays.first().map(|d| (0, d.name.clone())))
                .ok_or_else(|| CaptureError::new("No displays are available to capture."))?;
            Ok((name, index))
        }
        Some(CaptureSource::Portal { .. }) => Err(CaptureError::new("Portal sources aren't used on Windows.")),
        None => {
            let name = displays.first().map(|d| d.name.clone()).unwrap_or_else(|| "Primary Display".into());
            Ok((name, 0))
        }
    }
}

fn display_size(monitor_index: u32) -> Result<(u32, u32), CaptureError> {
    let displays = sources::list_displays()?;
    if let Some(d) = displays.get(monitor_index as usize) {
        if let Some((w, h)) = parse_wh(&d.detail) {
            return Ok((w.max(2), h.max(2)));
        }
    }
    // Never use GetClientRect(null) — that returns 0×0 and collapses output to 2×2.
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(2) as u32;
    let h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(2) as u32;
    Ok((w, h))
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
    let adapter = unsafe { factory.EnumAdapters1(0) }.map_err(|_| CaptureError::new("No GPU adapter found."))?;
    let output = unsafe { adapter.EnumOutputs(monitor_index) }
        .map_err(|_| CaptureError::with_code(codes::NO_CAPTURE_SOURCE, "The selected display isn't available."))?;
    let output1: IDXGIOutput1 = output.cast().map_err(|e| CaptureError::new(format!("DXGI output failed: {e}")))?;
    unsafe { output1.DuplicateOutput(device) }
        .map_err(|e| CaptureError::new(format!("Desktop duplication failed: {e}. Is another capture tool running?")))
}

fn run_loop(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    monitor_index: u32,
    out_w: u32,
    out_h: u32,
    fps: u32,
    bitrate: u32,
    quality: VideoQuality,
    vertical: bool,
    overlay_path: Option<std::path::PathBuf>,
    overlay_pct: u32,
) -> Result<(), CaptureError> {
    let (device, context) = d3d_device()?;
    let mut duplication = duplicate_output(&device, monitor_index)?;
    let mut encoder = SoftEncoder::new(out_w, out_h, fps, bitrate, quality)?;
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut next_frame = Instant::now();
    let mut last_bgra: Option<Vec<u8>> = None;
    let avatar = overlay_path.as_ref().and_then(|p| {
        let target_h = ((out_h as u64 * u64::from(overlay_pct)) / 100).max(16) as u32;
        match super::encode::load_avatar_rgba(p, target_h) {
            Some(v) => {
                log::info!("avatar overlay loaded {}×{} from {}", v.1, v.2, p.display());
                Some(v)
            }
            None => {
                log::warn!("couldn't load avatar overlay from {}", p.display());
                None
            }
        }
    });

    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now < next_frame {
            std::thread::sleep(next_frame - now);
        }
        next_frame += frame_interval;

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let result = unsafe { duplication.AcquireNextFrame(16, &mut frame_info, &mut resource) };
        let got_new = match result {
            Ok(()) => true,
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => false,
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                duplication = duplicate_output(&device, monitor_index)?;
                continue;
            }
            Err(e) => {
                return Err(CaptureError::with_code(codes::SYSTEM_STOPPED, format!("Display capture stopped: {e}")));
            }
        };

        if got_new {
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
            let src_w = desc.Width as usize;
            let mut scaled = if vertical {
                super::encode::scale_bgra_cover(
                    slice,
                    src_w,
                    height,
                    stride,
                    out_w as usize,
                    out_h as usize,
                )
            } else {
                super::encode::scale_bgra(
                    slice,
                    src_w,
                    height,
                    stride,
                    out_w as usize,
                    out_h as usize,
                )
            };
            if let Some((rgba, ow, oh)) = avatar.as_ref() {
                super::encode::blend_avatar_bgra(&mut scaled, out_w as usize, out_h as usize, rgba, *ow, *oh);
            }
            last_bgra = Some(scaled);
            unsafe { context.Unmap(&staging, 0) };
            let _ = unsafe { duplication.ReleaseFrame() };
        } else if last_bgra.is_none() {
            // No frame yet — wait for the first desktop update.
            continue;
        }

        let Some(bgra) = last_bgra.as_ref() else { continue };
        let pts = host_time_now();
        if let Some(frame) = encoder.encode_bgra(bgra, out_w as usize * 4, pts)? {
            let bytes = frame.byte_count();
            let key = frame.keyframe;
            shared.lock().unwrap().buffer.push_video(frame, pts, key, bytes);
        }
    }
    Ok(())
}
