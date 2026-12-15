//! WASAPI capture for system loopback and microphone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use recordify_core::{AudioNormalizer, AudioSource, CaptureError, InputLayout, SampleFormat};
use windows::core::GUID;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, EDataFlow, ERole, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

use super::capture::{host_time_now, Shared};

const NS100_PER_SEC: i64 = 10_000_000;
const WAVE_FORMAT_PCM: u16 = 0x0001;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// Switch to Communications endpoint after this long of only silence on the Console mic.
const MIC_SILENCE_SWITCH: Duration = Duration::from_secs(3);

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
        Ok((client, _device, format)) => {
            let _ = unsafe { client.Stop() };
            free_format(format);
            true
        }
        Err(e) => {
            log::warn!("microphone probe failed: {e}");
            false
        }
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

    let (mut client, mut _device, mut format_ptr) = if loopback {
        open_client(eRender, eConsole, true)?
    } else {
        open_client(eCapture, eConsole, false)?
    };
    let (mut layout, mut frame_bytes) = unsafe { layout_from_wave(format_ptr)? };
    let mut capture: IAudioCaptureClient = unsafe { client.GetService::<IAudioCaptureClient>() }
        .map_err(|e| CaptureError::new(format!("Audio capture service failed: {e}")))?;
    unsafe { client.Start() }
        .map_err(|e| CaptureError::new(format!("Couldn't start audio capture: {e}")))?;

    let mut normalizer = AudioNormalizer::default();
    let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
    let mut silence_since: Option<Instant> = None;
    let mut tried_comms = false;

    while !stop.load(Ordering::SeqCst) {
        let packet = match unsafe { capture.GetNextPacketSize() } {
            Ok(n) => n,
            Err(_) => break,
        };
        if packet == 0 {
            std::thread::sleep(Duration::from_millis(5));
            if is_mic && !tried_comms {
                if silence_since.is_none() {
                    silence_since = Some(Instant::now());
                }
                if silence_since
                    .map(|t| t.elapsed() >= MIC_SILENCE_SWITCH)
                    .unwrap_or(false)
                {
                    if try_switch_comms(
                        &mut client,
                        &mut _device,
                        &mut format_ptr,
                        &mut capture,
                        &mut layout,
                        &mut frame_bytes,
                        &mut normalizer,
                    ) {
                        tried_comms = true;
                        silence_since = None;
                    } else {
                        tried_comms = true;
                    }
                }
            }
            continue;
        }

        let mut data: *mut u8 = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        if unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }.is_err() {
            break;
        }

        if frames > 0 && frame_bytes > 0 {
            let start = host_time_now() - f64::from(frames) / layout.sample_rate;
            let silent = flags & silent_flag != 0;
            let chunk = if silent || data.is_null() {
                if is_mic && !tried_comms {
                    if silence_since.is_none() {
                        silence_since = Some(Instant::now());
                    }
                }
                let zeros = vec![0u8; frames as usize * frame_bytes];
                normalizer.process(layout, &[&zeros], frames as usize, start)
            } else {
                let bytes =
                    unsafe { std::slice::from_raw_parts(data, frames as usize * frame_bytes) };
                let has_signal = bytes.iter().any(|&b| b != 0);
                if has_signal {
                    silence_since = None;
                } else if is_mic && !tried_comms && silence_since.is_none() {
                    silence_since = Some(Instant::now());
                }
                normalizer.process(layout, &[bytes], frames as usize, start)
            };

            if is_mic
                && !tried_comms
                && silence_since
                    .map(|t| t.elapsed() >= MIC_SILENCE_SWITCH)
                    .unwrap_or(false)
            {
                let _ = unsafe { capture.ReleaseBuffer(frames) };
                if try_switch_comms(
                    &mut client,
                    &mut _device,
                    &mut format_ptr,
                    &mut capture,
                    &mut layout,
                    &mut frame_bytes,
                    &mut normalizer,
                ) {
                    tried_comms = true;
                    silence_since = None;
                } else {
                    tried_comms = true;
                }
                continue;
            }

            if let Some(chunk) = chunk {
                if let Ok(mut shared) = shared.lock() {
                    shared.buffer.push_audio(chunk, source);
                }
            }
        }

        let _ = unsafe { capture.ReleaseBuffer(frames) };
    }

    let _ = unsafe { client.Stop() };
    free_format(format_ptr);
    Ok(())
}

fn try_switch_comms(
    client: &mut IAudioClient,
    device: &mut IMMDevice,
    format_ptr: &mut *mut WAVEFORMATEX,
    capture: &mut IAudioCaptureClient,
    layout: &mut InputLayout,
    frame_bytes: &mut usize,
    normalizer: &mut AudioNormalizer,
) -> bool {
    log::info!("mic: Console endpoint silent — trying Communications role");
    match open_client(eCapture, eCommunications, false) {
        Ok((new_client, new_device, new_format)) => match unsafe { layout_from_wave(new_format) } {
            Ok((new_layout, new_fb)) => {
                match unsafe { new_client.GetService::<IAudioCaptureClient>() } {
                    Ok(new_cap) => {
                        if unsafe { new_client.Start() }.is_err() {
                            free_format(new_format);
                            return false;
                        }
                        let _ = unsafe { client.Stop() };
                        free_format(*format_ptr);
                        *client = new_client;
                        *device = new_device;
                        *format_ptr = new_format;
                        *capture = new_cap;
                        *layout = new_layout;
                        *frame_bytes = new_fb;
                        *normalizer = AudioNormalizer::default();
                        log::info!("mic: switched to Communications endpoint");
                        true
                    }
                    Err(e) => {
                        log::warn!("mic: Communications capture service failed: {e}");
                        free_format(new_format);
                        false
                    }
                }
            }
            Err(e) => {
                log::warn!("mic: Communications format failed: {e}");
                free_format(new_format);
                false
            }
        },
        Err(e) => {
            log::warn!("mic: Communications endpoint unavailable: {e}");
            false
        }
    }
}

fn open_client(
    flow: EDataFlow,
    role: ERole,
    loopback: bool,
) -> Result<(IAudioClient, IMMDevice, *mut WAVEFORMATEX), CaptureError> {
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

    let flag_sets: &[u32] = if loopback {
        &[
            AUDCLNT_STREAMFLAGS_LOOPBACK | convert,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
        ]
    } else {
        &[convert]
    };

    let mut last_err = String::new();
    for &flags in flag_sets {
        let client: IAudioClient = unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
            .map_err(|e| CaptureError::new(format!("Couldn't activate audio device: {e}")))?;
        let format = unsafe { client.GetMixFormat() }
            .map_err(|e| CaptureError::new(format!("Couldn't read mix format: {e}")))?;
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
        match init {
            Ok(()) => return Ok((client, device, format)),
            Err(e) => {
                last_err = e.to_string();
                free_format(format);
            }
        }
    }

    Err(CaptureError::new(format!(
        "Couldn't initialize audio capture: {last_err}"
    )))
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
    let fmt = &*format;
    let (sample_format, channels, rate, block_align) = if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE {
        let ext = &*(format as *const WAVEFORMATEXTENSIBLE);
        let bits = ext.Format.wBitsPerSample;
        let sample_format = if is_float_subtype(ext.SubFormat) {
            SampleFormat::F32
        } else if bits == 16 {
            SampleFormat::I16
        } else if bits == 32 {
            SampleFormat::I32
        } else {
            return Err(CaptureError::new(format!(
                "Unsupported extensible audio bits: {bits}"
            )));
        };
        (
            sample_format,
            ext.Format.nChannels as usize,
            f64::from(ext.Format.nSamplesPerSec),
            ext.Format.nBlockAlign as usize,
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

fn is_float_subtype(sub: GUID) -> bool {
    sub == GUID {
        data1: 0x0000_0003,
        data2: 0x0000,
        data3: 0x0010,
        data4: [0x80, 0x00, 0x00, 0xaa, 0x00, 0x30, 0xf1, 0xb5],
    }
}
