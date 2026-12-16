//! WASAPI capture for system loopback and microphone.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use recordify_core::{
    AudioNormalizer, AudioSource, CaptureError, InputLayout, PcmChunk, SampleFormat, CHANNELS,
    SAMPLE_RATE,
};
use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eRender, AudioCategory_Communications,
    AudioClientProperties, IAudioCaptureClient, IAudioClient, IAudioClient2, IAudioSessionControl,
    IAudioSessionControl2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, EDataFlow, ERole, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use super::capture::{host_time_now, Shared};

const NS100_PER_SEC: i64 = 10_000_000;
const WAVE_FORMAT_PCM: u16 = 0x0001;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
// KSDATAFORMAT_SUBTYPE_PCM {00000001-0000-0010-8000-00aa00389b71}
const SUBTYPE_PCM: GUID = GUID::from_u128(0x0000_0001_0000_0010_8000_00aa00389b71);

/// Match echoclip's micwatch: only probe the Communications voice-call stream after 10 s of
/// exact digital zeros on the main mic, and only switch if that stream hears signal while the
/// main stream still has only zeros 2 s later.
const MIC_ZERO_SECS: u64 = 10;
const MIC_VOICE_CONFIRM_MS: u64 = 2_000;

pub fn spawn(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    source: AudioSource,
) -> Result<(), CaptureError> {
    let name = match source {
        AudioSource::System => "recordify-audio-system",
        AudioSource::Microphone => "recordify-audio-mic",
    };
    let label = match source {
        AudioSource::System => "System audio",
        AudioSource::Microphone => "Microphone",
    };
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            if let Err(e) = run_capture(shared.clone(), stop, source) {
                log::warn!("{name}: {e}");
                if let Ok(guard) = shared.lock() {
                    if let Some(handler) = guard.handler.clone() {
                        handler(recordify_core::CaptureEvent::Warning(format!(
                            "{label} couldn't start: {e}"
                        )));
                    }
                }
            }
        })
        .map_err(|e| CaptureError::new(format!("Couldn't start audio capture: {e}")))?;
    Ok(())
}

/// Opens the default mic briefly so Windows can show the privacy prompt.
pub fn probe_microphone() -> bool {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    match open_client(eCapture, eConsole, false) {
        Ok(opened) => {
            opened.close();
            true
        }
        Err(e) => {
            log::warn!("microphone probe failed: {e}");
            false
        }
    }
}

struct OpenedClient {
    client: IAudioClient,
    _device: IMMDevice,
    layout: InputLayout,
    frame_bytes: usize,
    event: Option<HANDLE>,
}

impl OpenedClient {
    fn close(self) {
        let _ = unsafe { self.client.Stop() };
        if let Some(ev) = self.event {
            let _ = unsafe { CloseHandle(ev) };
        }
    }
}

struct VoiceProbe {
    stop: Arc<AtomicBool>,
    /// ms after `started` when non-zero audio was first heard (+1; 0 = not yet).
    heard_at: Arc<AtomicU64>,
    /// When true, the probe pushes its captured chunks straight into the replay buffer.
    used: Arc<AtomicBool>,
    started: Instant,
}

/// Keeps packet timestamps contiguous across back-to-back WASAPI packets while re-anchoring on real gaps.
pub(super) struct StreamClock {
    next_start: Option<f64>,
}

impl StreamClock {
    pub(super) fn new() -> Self {
        Self { next_start: None }
    }

    pub(super) fn stamp(&mut self, frames: usize, sample_rate: f64) -> f64 {
        let dur = frames as f64 / sample_rate;
        let wall_start = host_time_now() - dur;
        let start = match self.next_start {
            Some(expected) if (wall_start - expected).abs() < 0.05 => expected,
            _ => wall_start,
        };
        self.next_start = Some(start + dur);
        start
    }
}

fn run_capture(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    source: AudioSource,
) -> Result<(), CaptureError> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let loopback = matches!(source, AudioSource::System);
    let is_mic = matches!(source, AudioSource::Microphone);

    let opened = if loopback {
        open_client(eRender, eConsole, true)?
    } else {
        open_client(eCapture, eConsole, false)?
    };
    let layout = opened.layout;
    let frame_bytes = opened.frame_bytes;
    let event = opened.event;

    log::info!(
        "audio: {:?} opened {:.0}Hz {}ch {:?} (event={})",
        source,
        layout.sample_rate,
        layout.channels,
        layout.format,
        event.is_some()
    );

    let capture: IAudioCaptureClient = unsafe { opened.client.GetService::<IAudioCaptureClient>() }
        .map_err(|e| CaptureError::new(format!("Audio capture service failed: {e}")))?;
    unsafe { opened.client.Start() }
        .map_err(|e| CaptureError::new(format!("Couldn't start audio capture: {e}")))?;

    let mut normalizer = AudioNormalizer::default();
    let mut clock = StreamClock::new();
    let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;

    // Echoclip micwatch state: only compare a Communications voice-call stream if the main
    // mic delivers 10 s of exact digital zeros.
    let need_frames = (layout.sample_rate as u64).saturating_mul(MIC_ZERO_SECS);
    let mut seen_frames: u64 = 0;
    let mut own_heard = false;
    let mut watch_active = is_mic;
    let mut probe: Option<VoiceProbe> = None;
    let mut switched_to_voice = false;

    while !stop.load(Ordering::SeqCst) {
        if let Some(ev) = event {
            let _ = unsafe { WaitForSingleObject(ev, 50) };
        }

        let mut drained_any = false;
        loop {
            let packet = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(_) => {
                    stop_probe(probe.take(), switched_to_voice);
                    opened.close();
                    return Ok(());
                }
            };
            if packet == 0 {
                break;
            }
            drained_any = true;

            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            if unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }.is_err()
            {
                stop_probe(probe.take(), switched_to_voice);
                opened.close();
                return Ok(());
            }

            if frames > 0 && frame_bytes > 0 {
                let n_frames = frames as usize;
                let start = clock.stamp(n_frames, layout.sample_rate);
                let silent = flags & silent_flag != 0 || data.is_null();
                let chunk = if silent {
                    let zeros = vec![0u8; n_frames * frame_bytes];
                    normalizer.process(layout, &[&zeros], n_frames, start)
                } else {
                    let bytes =
                        unsafe { std::slice::from_raw_parts(data, n_frames * frame_bytes) };
                    normalizer.process(layout, &[bytes], n_frames, start)
                };

                if watch_active {
                    seen_frames = seen_frames.saturating_add(frames as u64);
                    if let Some(ref c) = chunk {
                        if c.samples.iter().any(|&x| x != 0.0) {
                            own_heard = true;
                        }
                    }
                }

                if let Some(chunk) = chunk {
                    if let Ok(shared) = shared.lock() {
                        shared.buffer.push_audio(chunk, source);
                    }
                }
            }

            let _ = unsafe { capture.ReleaseBuffer(frames) };
        }

        if watch_active {
            if own_heard {
                if let Some(p) = probe.take() {
                    p.stop.store(true, Ordering::Relaxed);
                    log::info!("mic: signal arrived on main stream — closing Communications probe");
                }
                watch_active = false;
            } else {
                match &probe {
                    None if seen_frames >= need_frames => {
                        probe = Some(start_voice_probe(shared.clone(), stop.clone()));
                    }
                    Some(p) => {
                        let at = p.heard_at.load(Ordering::Relaxed);
                        if at > 0
                            && p.started.elapsed().as_millis() as u64
                                >= (at - 1) + MIC_VOICE_CONFIRM_MS
                        {
                            p.used.store(true, Ordering::Relaxed);
                            switched_to_voice = true;
                            log::info!(
                                "mic: Communications voice-call stream hears audio while main stream is all zeros — switching"
                            );
                            break;
                        }
                    }
                    None => {}
                }
            }
        }

        if !drained_any && event.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    stop_probe(probe.take(), switched_to_voice);
    opened.close();
    Ok(())
}

fn stop_probe(probe: Option<VoiceProbe>, keep_running: bool) {
    if let Some(p) = probe {
        if !keep_running {
            p.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Echoclip `mic_voice`: opens the default Communications capture device with
/// `AudioCategory_Communications`, opts out of ducking so game volume stays untouched, and asks
/// Windows for 48 kHz stereo f32 via `AUTOCONVERTPCM`.
fn start_voice_probe(shared: Arc<Mutex<Shared>>, outer_stop: Arc<AtomicBool>) -> VoiceProbe {
    log::info!(
        "mic: 10s of exact zeros on main stream — probing Communications voice-call stream"
    );
    let probe = VoiceProbe {
        stop: Arc::new(AtomicBool::new(false)),
        heard_at: Arc::new(AtomicU64::new(0)),
        used: Arc::new(AtomicBool::new(false)),
        started: Instant::now(),
    };
    let probe_stop = probe.stop.clone();
    let heard_at = probe.heard_at.clone();
    let used = probe.used.clone();
    let started = probe.started;

    let _ = std::thread::Builder::new()
        .name("recordify-audio-mic-voice".into())
        .spawn(move || {
            if let Err(e) =
                run_voice_stream(shared, outer_stop, probe_stop, heard_at, used, started)
            {
                log::warn!("mic: Communications probe failed: {e}");
            }
        });
    probe
}

fn run_voice_stream(
    shared: Arc<Mutex<Shared>>,
    outer_stop: Arc<AtomicBool>,
    probe_stop: Arc<AtomicBool>,
    heard_at: Arc<AtomicU64>,
    used: Arc<AtomicBool>,
    started: Instant,
) -> Result<(), CaptureError> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| CaptureError::new(format!("Audio enumerator failed: {e}")))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eCapture, eCommunications)
            .map_err(|e| CaptureError::new(format!("No Communications mic: {e}")))?;
        let client: IAudioClient2 = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| CaptureError::new(format!("Activate IAudioClient2 failed: {e}")))?;
        let props = AudioClientProperties {
            cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
            eCategory: AudioCategory_Communications,
            ..Default::default()
        };
        let _ = client.SetClientProperties(&props);

        let rate = SAMPLE_RATE as u32;
        let ch = CHANNELS as u16;
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: ch,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(ch) * 4,
            nBlockAlign: ch * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                NS100_PER_SEC / 10,
                0,
                &fmt,
                None,
            )
            .map_err(|e| CaptureError::new(format!("Communications Initialize failed: {e}")))?;
        let ev = CreateEventW(None, false, false, PCWSTR::null())
            .map_err(|e| CaptureError::new(format!("CreateEventW failed: {e}")))?;
        if let Err(e) = client.SetEventHandle(ev) {
            let _ = CloseHandle(ev);
            return Err(CaptureError::new(format!("SetEventHandle failed: {e}")));
        }
        let cap: IAudioCaptureClient = match client.GetService() {
            Ok(c) => c,
            Err(e) => {
                let _ = CloseHandle(ev);
                return Err(CaptureError::new(format!("GetService failed: {e}")));
            }
        };
        // Opt out of Windows "turn other sounds down during calls" ducking.
        if let Ok(s2) = client
            .GetService::<IAudioSessionControl>()
            .and_then(|s| s.cast::<IAudioSessionControl2>())
        {
            let _ = s2.SetDuckingPreference(true);
        }
        if let Err(e) = client.Start() {
            let _ = CloseHandle(ev);
            return Err(CaptureError::new(format!("Communications Start failed: {e}")));
        }

        let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
        let mut clock = StreamClock::new();

        'run: while !outer_stop.load(Ordering::SeqCst) && !probe_stop.load(Ordering::Relaxed) {
            let _ = WaitForSingleObject(ev, 100);
            loop {
                match cap.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => break 'run,
                }
                let (mut ptr, mut frames, mut fl) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
                if cap
                    .GetBuffer(&mut ptr, &mut frames, &mut fl, None, None)
                    .is_err()
                {
                    break 'run;
                }
                if frames > 0 {
                    let n = frames as usize * CHANNELS;
                    let samples = if fl & silent_flag != 0 || ptr.is_null() {
                        vec![0.0f32; n]
                    } else {
                        let raw = std::slice::from_raw_parts(ptr, n * 4);
                        raw.chunks_exact(4)
                            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                            .collect()
                    };
                    if heard_at.load(Ordering::Relaxed) == 0 && samples.iter().any(|&v| v != 0.0) {
                        heard_at.store(started.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
                    }
                    if used.load(Ordering::Relaxed) {
                        let start = clock.stamp(frames as usize, SAMPLE_RATE);
                        let chunk = PcmChunk::new(start, samples);
                        if let Ok(shared) = shared.lock() {
                            shared.buffer.push_audio(chunk, AudioSource::Microphone);
                        }
                    }
                }
                let _ = cap.ReleaseBuffer(frames);
            }
        }

        let _ = client.Stop();
        let _ = CloseHandle(ev);
        Ok(())
    }
}

fn open_client(flow: EDataFlow, role: ERole, loopback: bool) -> Result<OpenedClient, CaptureError> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| CaptureError::new(format!("Audio enumerator failed: {e}")))?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }.map_err(|e| {
        CaptureError::new(if loopback {
            format!("No playback device for system audio: {e}")
        } else {
            format!("No microphone found: {e}")
        })
    })?;

    let buffer_duration = NS100_PER_SEC / 10;
    let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    let mut last_err = String::new();

    // 1. Native mix format first (cleanest path; matches cpal/echoclip).
    //    Use event-driven capture for mic, polling for loopback.
    let native_flags: &[u32] = if loopback {
        &[AUDCLNT_STREAMFLAGS_LOOPBACK]
    } else {
        &[AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 0]
    };

    for &flags in native_flags {
        let client: IAudioClient = unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
            .map_err(|e| CaptureError::new(format!("Couldn't activate audio device: {e}")))?;
        let format = unsafe { client.GetMixFormat() }
            .map_err(|e| CaptureError::new(format!("Couldn't read mix format: {e}")))?;
        let parsed = unsafe { layout_from_wave(format) };
        let Ok((layout, frame_bytes)) = parsed else {
            if let Err(e) = parsed {
                last_err = e.to_string();
            }
            free_format(format);
            break; // fall through to AUTOCONVERTPCM f32 below
        };

        let init = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                buffer_duration,
                0,
                format,
                None,
            )
        };
        free_format(format);
        match init {
            Ok(()) => {
                if let Some(opened) =
                    attach_event_if_needed(client, device.clone(), layout, frame_bytes, flags)
                {
                    return Ok(opened);
                }
                last_err = "SetEventHandle failed".into();
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
    }

    // 2. Fallback: ask Windows WASAPI to convert directly to 48 kHz stereo 32-bit float
    //    (covers 24-bit packed mics or unusual native mix formats).
    let rate = SAMPLE_RATE as u32;
    let ch = CHANNELS as u16;
    let f32_fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: ch,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * u32::from(ch) * 4,
        nBlockAlign: ch * 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let f32_layout = InputLayout {
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS,
        interleaved: true,
        format: SampleFormat::F32,
    };
    let f32_frame_bytes = CHANNELS * 4;
    let fallback_flags: &[u32] = if loopback {
        &[AUDCLNT_STREAMFLAGS_LOOPBACK | convert]
    } else {
        &[AUDCLNT_STREAMFLAGS_EVENTCALLBACK | convert, convert]
    };

    for &flags in fallback_flags {
        let client: IAudioClient = unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
            .map_err(|e| CaptureError::new(format!("Couldn't activate audio device: {e}")))?;
        let init = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                buffer_duration,
                0,
                &f32_fmt,
                None,
            )
        };
        match init {
            Ok(()) => {
                if let Some(opened) =
                    attach_event_if_needed(client, device.clone(), f32_layout, f32_frame_bytes, flags)
                {
                    return Ok(opened);
                }
                last_err = "SetEventHandle failed".into();
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
    }

    Err(CaptureError::new(format!(
        "Couldn't initialize audio capture: {last_err}"
    )))
}

fn attach_event_if_needed(
    client: IAudioClient,
    device: IMMDevice,
    layout: InputLayout,
    frame_bytes: usize,
    flags: u32,
) -> Option<OpenedClient> {
    let event = if flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK != 0 {
        let ev = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok()?;
        if unsafe { client.SetEventHandle(ev) }.is_err() {
            let _ = unsafe { CloseHandle(ev) };
            return None;
        }
        Some(ev)
    } else {
        None
    };
    Some(OpenedClient {
        client,
        _device: device,
        layout,
        frame_bytes,
        event,
    })
}

fn free_format(format: *mut WAVEFORMATEX) {
    if !format.is_null() {
        unsafe { CoTaskMemFree(Some(format as *const _ as *const _)) };
    }
}

unsafe fn layout_from_wave(format: *mut WAVEFORMATEX) -> Result<(InputLayout, usize), CaptureError> {
    if format.is_null() {
        return Err(CaptureError::new("Audio mix format was null."));
    }
    // WAVEFORMATEX and WAVEFORMATEXTENSIBLE are #[repr(C, packed(1))] — read unaligned copies.
    let fmt = std::ptr::read_unaligned(format);
    let (sample_format, channels, rate, block_align) = if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE {
        let ext = std::ptr::read_unaligned(format as *const WAVEFORMATEXTENSIBLE);
        let base = ext.Format;
        let sub = ext.SubFormat;
        let bits = base.wBitsPerSample;
        let sample_format = if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
            SampleFormat::F32
        } else if sub == SUBTYPE_PCM && bits == 16 {
            SampleFormat::I16
        } else if sub == SUBTYPE_PCM && bits == 32 {
            SampleFormat::I32
        } else {
            return Err(CaptureError::new(format!(
                "Unsupported extensible audio format bits={bits} sub={sub:?}"
            )));
        };
        (
            sample_format,
            base.nChannels as usize,
            f64::from(base.nSamplesPerSec),
            base.nBlockAlign as usize,
        )
    } else {
        let sample_format = match (fmt.wFormatTag, fmt.wBitsPerSample) {
            (WAVE_FORMAT_IEEE_FLOAT, 32) => SampleFormat::F32,
            (WAVE_FORMAT_PCM, 16) => SampleFormat::I16,
            (WAVE_FORMAT_PCM, 32) => SampleFormat::I32,
            (tag, bits) => {
                return Err(CaptureError::new(format!(
                    "Unsupported audio format tag={tag} bits={bits}"
                )));
            }
        };
        (
            sample_format,
            fmt.nChannels as usize,
            f64::from(fmt.nSamplesPerSec),
            fmt.nBlockAlign as usize,
        )
    };
    let frame_bytes = block_align.max(channels.saturating_mul(sample_format.bytes()));
    Ok((
        InputLayout {
            sample_rate: rate,
            channels: channels.max(1),
            interleaved: true,
            format: sample_format,
        },
        frame_bytes,
    ))
}
