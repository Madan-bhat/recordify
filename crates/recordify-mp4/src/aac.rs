//! AAC-LC encode for MP4 (`mp4a`) so clips play with audio in Chromium/WebView2.

use recordify_core::{CaptureError, AUDIO_BITRATE, CHANNELS, SAMPLE_RATE};
use soundkit_aac_lc::{AacLcEncoder, AacLcEncoderConfig};

use crate::write::Sample;

const AAC_FRAME_SAMPLES: u32 = 1024;

pub struct AacTrack {
    pub samples: Vec<Sample>,
    pub audio_specific_config: [u8; 2],
    pub duration_samples: u64,
}

pub fn encode_aac(pcm: &[f32]) -> Result<AacTrack, CaptureError> {
    if pcm.is_empty() {
        return Ok(AacTrack {
            samples: Vec::new(),
            audio_specific_config: [0; 2],
            duration_samples: 0,
        });
    }
    let config = AacLcEncoderConfig {
        sample_rate: SAMPLE_RATE as u32,
        channels: CHANNELS as u8,
        bitrate_bps: AUDIO_BITRATE,
    };
    let mut encoder = AacLcEncoder::new(config)
        .map_err(|e| CaptureError::new(format!("Couldn't start AAC encoder: {e}")))?;
    let audio_specific_config = encoder.audio_specific_config();

    let mut adts = Vec::new();
    encoder
        .push_f32_adts(pcm, &mut adts)
        .map_err(|e| CaptureError::new(format!("AAC encode failed: {e}")))?;
    encoder
        .flush_adts(&mut adts)
        .map_err(|e| CaptureError::new(format!("AAC flush failed: {e}")))?;

    let frames = split_adts(&adts)?;
    let samples: Vec<Sample> = frames
        .into_iter()
        .map(|data| Sample {
            data,
            duration: AAC_FRAME_SAMPLES,
            cts: 0,
            keyframe: true,
        })
        .collect();
    let duration_samples = u64::from(AAC_FRAME_SAMPLES) * samples.len() as u64;
    Ok(AacTrack {
        samples,
        audio_specific_config,
        duration_samples,
    })
}

fn split_adts(stream: &[u8]) -> Result<Vec<Vec<u8>>, CaptureError> {
    let mut frames = Vec::new();
    let mut i = 0;
    while i + 7 <= stream.len() {
        if stream[i] != 0xff || stream[i + 1] & 0xf0 != 0xf0 {
            return Err(CaptureError::new("AAC stream was missing an ADTS sync word."));
        }
        let len = ((stream[i + 3] as usize & 0x03) << 11)
            | ((stream[i + 4] as usize) << 3)
            | ((stream[i + 5] as usize) >> 5);
        if len < 7 || i + len > stream.len() {
            return Err(CaptureError::new("AAC ADTS frame length was invalid."));
        }
        frames.push(stream[i + 7..i + len].to_vec());
        i += len;
    }
    if frames.is_empty() && !stream.is_empty() {
        return Err(CaptureError::new("AAC encoder produced no frames."));
    }
    Ok(frames)
}

/// Minimal ES Descriptor (`esds`) for AAC-LC with a 2-byte AudioSpecificConfig.
pub fn write_esds(out: &mut crate::boxes::Writer, asc: &[u8; 2], avg_bitrate: u32) {
    let esds = out.full_box(b"esds", 0, 0);
    // ES_Descriptor tag=3
    let es = describe(3, {
        let mut body = Vec::new();
        body.extend_from_slice(&0u16.to_be_bytes()); // ES_ID
        body.push(0); // flags
        // DecoderConfigDescriptor tag=4
        let mut dec = Vec::new();
        dec.push(0x40); // objectTypeIndication: Audio ISO/IEC 14496-3
        dec.push(0x15); // streamType AudioStream << 2 | upStream=0 | reserved=1
        dec.extend_from_slice(&[0, 0, 0]); // bufferSizeDB
        dec.extend_from_slice(&avg_bitrate.to_be_bytes()); // maxBitrate
        dec.extend_from_slice(&avg_bitrate.to_be_bytes()); // avgBitrate
        // DecoderSpecificInfo tag=5
        let mut dsi = Vec::new();
        dsi.extend_from_slice(asc);
        dec.extend(tag(5, &dsi));
        body.extend(tag(4, &dec));
        // SLConfigDescriptor tag=6, predefined=2
        body.extend(tag(6, &[2]));
        body
    });
    out.write_bytes(&es);
    out.finish_box(esds);
}

fn tag(kind: u8, contents: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + contents.len());
    out.push(kind);
    let len = contents.len();
    if len < 128 {
        out.push(len as u8);
    } else if len < 256 {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    }
    out.extend_from_slice(contents);
    out
}

fn describe(kind: u8, contents: Vec<u8>) -> Vec<u8> {
    tag(kind, &contents)
}
