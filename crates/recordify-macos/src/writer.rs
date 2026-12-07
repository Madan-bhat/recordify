use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{AVAssetWriter, AVAssetWriterInput, AVAssetWriterStatus, AVFileTypeMPEG4, AVMediaTypeAudio, AVMediaTypeVideo};
use objc2_avf_audio::{AVEncoderBitRateKey, AVFormatIDKey, AVNumberOfChannelsKey, AVSampleRateKey};
use objc2_core_audio_types::{
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
    AudioStreamBasicDescription,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    kCMBlockBufferAssureMemoryNowFlag, CMAudioFormatDescription, CMAudioFormatDescriptionCreate,
    CMAudioSampleBufferCreateReadyWithPacketDescriptions, CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use recordify_core::{mix, partial_path, ClipPlan, CHANNELS, SAMPLE_RATE};

use crate::capture::VideoSample;
use crate::error::CaptureError;

pub const AUDIO_BITRATE: u32 = 160_000;
const TIMESCALE: i32 = 600_000;
const AUDIO_FRAMES_PER_BUFFER: usize = 4800;
/// Mixer snaps chunk starts within this many frames (10 ms) of the previous chunk's end.
const JITTER_FRAMES: i64 = 480;

fn cm_time(seconds: f64) -> CMTime {
    unsafe { CMTime::with_seconds(seconds, TIMESCALE) }
}

fn lpcm_format() -> Result<CFRetained<CMAudioFormatDescription>, CaptureError> {
    let asbd = AudioStreamBasicDescription {
        mSampleRate: SAMPLE_RATE,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: (CHANNELS * 4) as u32,
        mFramesPerPacket: 1,
        mBytesPerFrame: (CHANNELS * 4) as u32,
        mChannelsPerFrame: CHANNELS as u32,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    let mut out: *const CMAudioFormatDescription = ptr::null();
    let status = unsafe {
        CMAudioFormatDescriptionCreate(
            None, NonNull::from(&asbd), 0, ptr::null(), 0, ptr::null(), None, NonNull::from(&mut out),
        )
    };
    NonNull::new(out as *mut CMAudioFormatDescription)
        .filter(|_| status == 0)
        .map(|p| unsafe { CFRetained::from_raw(p) })
        .ok_or_else(|| CaptureError::new(format!("Preparing clip audio failed (OSStatus {status}).")))
}

/// Wraps interleaved stereo PCM frames as an uncompressed audio sample buffer.
fn audio_sample(
    pcm: &[f32],
    first_frame: usize,
    start: f64,
    format: &CMAudioFormatDescription,
) -> Result<CFRetained<CMSampleBuffer>, CaptureError> {
    let frames = pcm.len() / CHANNELS;
    let bytes = pcm.len() * 4;
    let fail = |status: i32| CaptureError::new(format!("Preparing clip audio failed (OSStatus {status})."));
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None, ptr::null_mut(), bytes, None, ptr::null(), 0, bytes, kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        )
    };
    let block = NonNull::new(block).filter(|_| status == 0).ok_or_else(|| fail(status))?;
    let block = unsafe { CFRetained::from_raw(block) };
    let status = unsafe { CMBlockBuffer::replace_data_bytes(NonNull::from(pcm).cast(), &block, 0, bytes) };
    if status != 0 {
        return Err(fail(status));
    }
    let pts = unsafe { cm_time(start).add(CMTime::new(first_frame as i64, SAMPLE_RATE as i32)) };
    let mut sample: *mut CMSampleBuffer = ptr::null_mut();
    let status = unsafe {
        CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            None, &block, format, frames as isize, pts, ptr::null(), NonNull::from(&mut sample),
        )
    };
    NonNull::new(sample).filter(|_| status == 0).map(|p| unsafe { CFRetained::from_raw(p) }).ok_or_else(|| fail(status))
}

fn aac_settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys = unsafe { [AVFormatIDKey, AVSampleRateKey, AVNumberOfChannelsKey, AVEncoderBitRateKey] };
    let keys: Vec<&NSString> = keys.into_iter().map(|k| k.expect("AVFAudio settings keys")).collect();
    let values = [
        NSNumber::new_u32(kAudioFormatMPEG4AAC),
        NSNumber::new_f64(SAMPLE_RATE),
        NSNumber::new_u32(CHANNELS as u32),
        NSNumber::new_u32(AUDIO_BITRATE),
    ];
    let values: Vec<&AnyObject> = values.iter().map(|v| v.as_ref()).collect();
    NSDictionary::from_slices(&keys, &values)
}

fn writer_error(writer: &AVAssetWriter) -> CaptureError {
    let detail = unsafe { writer.error() }.map(|e| e.localizedDescription().to_string());
    CaptureError::new(format!("Writing the clip failed: {}.", detail.as_deref().unwrap_or("unknown error")))
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// Writes a clip to MP4: video passes through untouched, audio is mixed and encoded to AAC.
/// Writes to a hidden `.partial` file first so a crash never leaves a truncated clip behind.
pub fn write_clip(plan: &ClipPlan<VideoSample>, path: &Path) -> Result<(), CaptureError> {
    let partial = partial_path(path);
    let _ = std::fs::remove_file(&partial);
    let result = write_file(plan, &partial).and_then(|()| {
        std::fs::rename(&partial, path).map_err(|e| CaptureError::new(format!("Saving the clip failed: {e}.")))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

struct Track<'a> {
    input: Retained<AVAssetWriterInput>,
    next: Box<dyn FnMut() -> Option<Result<CFRetained<CMSampleBuffer>, CaptureError>> + 'a>,
    pending: Option<CFRetained<CMSampleBuffer>>,
    done: bool,
}

impl Track<'_> {
    fn peek(&mut self) -> Result<Option<f64>, CaptureError> {
        if self.pending.is_none() && !self.done {
            match (self.next)() {
                Some(sample) => self.pending = Some(sample?),
                None => {
                    self.done = true;
                    unsafe { self.input.markAsFinished() };
                }
            }
        }
        Ok(self.pending.as_ref().map(|s| unsafe { s.presentation_time_stamp().seconds() }))
    }
}

fn write_file(plan: &ClipPlan<VideoSample>, path: &Path) -> Result<(), CaptureError> {
    let first = plan.video.first().ok_or_else(|| CaptureError::new("Nothing has been recorded yet."))?;
    let video_format: CFRetained<CMFormatDescription> =
        unsafe { first.0.format_description() }.ok_or_else(|| CaptureError::new("Clip video has no format."))?;

    let file_type = unsafe { AVFileTypeMPEG4 }.expect("AVFileTypeMPEG4");
    let writer = unsafe { AVAssetWriter::assetWriterWithURL_fileType_error(&file_url(path), file_type) }
        .map_err(|e| CaptureError::new(format!("Couldn't create the clip file: {}.", e.localizedDescription())))?;
    unsafe { writer.setShouldOptimizeForNetworkUse(true) };

    let add = |input: &AVAssetWriterInput| unsafe {
        input.setExpectsMediaDataInRealTime(false);
        if !writer.canAddInput(input) {
            return Err(CaptureError::new("The clip file could not be configured."));
        }
        writer.addInput(input);
        Ok(())
    };
    let video_input = unsafe {
        AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings_sourceFormatHint(
            AVMediaTypeVideo.expect("AVMediaTypeVideo"),
            None,
            Some(&video_format),
        )
    };
    add(&video_input)?;

    let mut video_iter = plan.video.iter();
    let mut tracks = vec![Track {
        input: video_input,
        next: Box::new(move || video_iter.next().map(|v| Ok(v.0.clone()))),
        pending: None,
        done: false,
    }];

    if !plan.audio.is_empty() {
        let pcm = mix(&plan.audio, plan.start, plan.end, JITTER_FRAMES);
        let format = lpcm_format()?;
        let settings = aac_settings();
        let audio_input = unsafe {
            AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings_sourceFormatHint(
                AVMediaTypeAudio.expect("AVMediaTypeAudio"),
                Some(&settings),
                Some(&format),
            )
        };
        add(&audio_input)?;
        let start = plan.start;
        let mut frame = 0usize;
        let total = pcm.len() / CHANNELS;
        tracks.push(Track {
            input: audio_input,
            next: Box::new(move || {
                if frame >= total {
                    return None;
                }
                let count = AUDIO_FRAMES_PER_BUFFER.min(total - frame);
                let slice = &pcm[frame * CHANNELS..(frame + count) * CHANNELS];
                let sample = audio_sample(slice, frame, start, &format);
                frame += count;
                Some(sample)
            }),
            pending: None,
            done: false,
        });
    }

    if !unsafe { writer.startWriting() } {
        return Err(writer_error(&writer));
    }
    unsafe { writer.startSessionAtSourceTime(cm_time(plan.start)) };

    // Feed in timestamp order from one thread. AVAssetWriter interleaves tracks and only reports
    // readiness for the track it needs next, so a track that isn't ready is skipped, not waited on.
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if unsafe { writer.status() } != AVAssetWriterStatus::Writing {
            break;
        }
        let mut order = Vec::new();
        for (i, track) in tracks.iter_mut().enumerate() {
            if let Some(t) = track.peek()? {
                order.push((t, i));
            }
        }
        if order.is_empty() {
            break;
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let ready = order.iter().find(|(_, i)| unsafe { tracks[*i].input.isReadyForMoreMediaData() });
        let Some(&(_, i)) = ready else {
            if Instant::now() > deadline {
                unsafe { writer.cancelWriting() };
                return Err(CaptureError::new("Writing the clip timed out."));
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        };
        let sample = tracks[i].pending.take().expect("peeked sample");
        if !unsafe { tracks[i].input.appendSampleBuffer(&sample) } {
            break;
        }
    }

    if unsafe { writer.status() } != AVAssetWriterStatus::Writing {
        let error = writer_error(&writer);
        unsafe { writer.cancelWriting() };
        return Err(error);
    }
    for track in tracks.iter().filter(|t| !t.done) {
        unsafe { track.input.markAsFinished() };
    }
    unsafe { writer.endSessionAtSourceTime(cm_time(plan.end)) };

    let (tx, rx) = mpsc::sync_channel(1);
    let done = RcBlock::new(move || {
        let _ = tx.send(());
    });
    unsafe { writer.finishWritingWithCompletionHandler(&done) };
    rx.recv_timeout(Duration::from_secs(60)).map_err(|_| CaptureError::new("Finishing the clip timed out."))?;
    if unsafe { writer.status() } != AVAssetWriterStatus::Completed {
        return Err(writer_error(&writer));
    }
    Ok(())
}
