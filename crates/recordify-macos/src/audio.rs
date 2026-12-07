use std::ptr::{self, NonNull};

use objc2_core_audio_types::{AudioBuffer, AudioBufferList};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMSampleBuffer};
use recordify_core::{AudioNormalizer, InputLayout, PcmChunk, SampleFormat};

const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
const FLAG_IS_FLOAT: u32 = 1 << 0;
const FLAG_IS_NON_INTERLEAVED: u32 = 1 << 5;
const ASSURE_16_BYTE_ALIGNMENT: u32 = 1 << 0;

/// Copies a ScreenCaptureKit audio sample buffer into a normalized 48 kHz stereo chunk.
pub(crate) fn chunk_from_sample(sample: &CMSampleBuffer, normalizer: &mut AudioNormalizer) -> Option<PcmChunk> {
    let format = unsafe { sample.format_description() }?;
    let asbd = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref() }?;
    if asbd.mFormatID != LINEAR_PCM {
        return None;
    }
    let sample_format = match (asbd.mFormatFlags & FLAG_IS_FLOAT != 0, asbd.mBitsPerChannel) {
        (true, 32) => SampleFormat::F32,
        (false, 16) => SampleFormat::I16,
        (false, 32) => SampleFormat::I32,
        _ => return None,
    };
    let layout = InputLayout {
        sample_rate: asbd.mSampleRate,
        channels: asbd.mChannelsPerFrame as usize,
        interleaved: asbd.mFormatFlags & FLAG_IS_NON_INTERLEAVED == 0,
        format: sample_format,
    };
    let frames = usize::try_from(unsafe { sample.num_samples() }).ok()?;
    let start = unsafe { sample.presentation_time_stamp().seconds() };

    let mut needed = 0usize;
    unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            &mut needed, ptr::null_mut(), 0, None, None, ASSURE_16_BYTE_ALIGNMENT, ptr::null_mut(),
        );
    }
    if needed == 0 {
        return None;
    }
    // u64 storage keeps the AudioBufferList suitably aligned.
    let mut storage = vec![0u64; needed.div_ceil(8)];
    let list = storage.as_mut_ptr() as *mut AudioBufferList;
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    let status = unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            ptr::null_mut(), list, needed, None, None, ASSURE_16_BYTE_ALIGNMENT, &mut block,
        )
    };
    if status != 0 {
        return None;
    }
    // Owns the block buffer that backs the audio data for the rest of this function.
    let _block = NonNull::new(block).map(|b| unsafe { CFRetained::from_raw(b) });

    let count = unsafe { (*list).mNumberBuffers } as usize;
    let first = unsafe { ptr::addr_of!((*list).mBuffers) as *const AudioBuffer };
    let buffers: Vec<&[u8]> = (0..count)
        .filter_map(|i| unsafe {
            let b = &*first.add(i);
            (!b.mData.is_null()).then(|| std::slice::from_raw_parts(b.mData as *const u8, b.mDataByteSize as usize))
        })
        .collect();
    normalizer.process(layout, &buffers, frames, start)
}
