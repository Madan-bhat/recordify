//! WASAPI capture for system loopback and microphone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use recordify_core::{AudioNormalizer, AudioSource, CaptureError, InputLayout, SampleFormat};
use windows::core::GUID;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

use super::capture::{host_time_now, Shared};

const NS100_PER_SEC: i64 = 10_000_000;
const WAVE_FORMAT_PCM: u16 = 0x0001;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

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
    match open_client(false) {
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
    let (client, _device, format_ptr) = open_client(loopback)?;
    let (layout, frame_bytes) = unsafe { layout_from_wave(format_ptr)? };
    let capture: IAudioCaptureClient = unsafe { client.GetService::<IAudioCaptureClient>() }
        .map_err(|e| CaptureError::new(format!("Audio capture service failed: {e}")))?;
    unsafe { client.Start() }.map_err(|e| CaptureError::new(format!("Couldn't start audio capture: {e}")))?;

    let mut normalizer = AudioNormalizer::default();
    let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;

    while !stop.load(Ordering::SeqCst) {
        let packet = match unsafe { capture.GetNextPacketSize() } {
            Ok(n) => n,
            Err(_) => break,
        };
        if packet == 0 {
            std::thread::sleep(Duration::from_millis(5));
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
                let zeros = vec![0u8; frames as usize * frame_bytes];
                normalizer.process(layout, &[&zeros], frames as usize, start)
            } else {
                let bytes = unsafe { std::slice::from_raw_parts(data, frames as usize * frame_bytes) };
                normalizer.process(layout, &[bytes], frames as usize, start)
            };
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

fn open_client(loopback: bool) -> Result<(IAudioClient, IMMDevice, *mut WAVEFORMATEX), CaptureError> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| CaptureError::new(format!("Audio enumerator failed: {e}")))?;
    let flow = if loopback { eRender } else { eCapture };
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }.map_err(|e| {
        CaptureError::new(if loopback {
            format!("No playback device for system audio: {e}")
        } else {
            format!("No microphone found: {e}")
        })
    })?;

    // ~100ms buffer in 100-nanosecond units.
    let buffer_duration = NS100_PER_SEC / 10;
    let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

    // Prefer mix-format conversion; some Windows builds reject LOOPBACK|AUTOCONVERT — fall back.
    let flag_sets: &[u32] = if loopback {
        &[AUDCLNT_STREAMFLAGS_LOOPBACK | convert, AUDCLNT_STREAMFLAGS_LOOPBACK]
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
            return Err(CaptureError::new(format!("Unsupported extensible audio bits: {bits}")));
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
                return Err(CaptureError::new(format!("Unsupported audio format tag={tag} bits={bits}")));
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

// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {00000003-0000-0010-8000-00aa0030f1b5}
fn is_float_subtype(sub: GUID) -> bool {
    sub == GUID {
        data1: 0x0000_0003,
        data2: 0x0000,
        data3: 0x0010,
        data4: [0x80, 0x00, 0x00, 0xaa, 0x00, 0x30, 0xf1, 0xb5],
    }
}
