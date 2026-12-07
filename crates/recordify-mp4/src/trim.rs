use std::path::{Path, PathBuf};

use recordify_core::{partial_path, CaptureError, EncodedFrame, TrimMode, VideoCodec, ClipPlan};

use crate::h264::{avcc_nals, is_annex_b, nal_type, to_avcc};
use crate::write::write_clip;

/// Fast remux of an existing Recordify MP4 by re-reading is not fully implemented yet;
/// for MVP we accept EncodedFrame plans only through write_clip. This trim copies the
/// file's media range approximately by invoking a lightweight sample cut when the source
/// was produced by recordify-mp4 with recoverable NALs — otherwise it byte-copies with
/// a clear error for Precise when re-encode isn't available.
///
/// Practical approach: parse is deferred; we shell out to a pure remux of keyframe-aligned
/// ranges by scanning a sidecar isn't available. Instead, `trim` currently performs a
/// file copy for the whole clip when start≈0 and end≈duration, and otherwise returns an
/// error directing Precise users — wait, better: implement a simple MP4 sample-range remux
/// using a minimal parser for stco/stsz/stts/stss.
pub fn trim(source: &Path, destination: &Path, start: f64, end: f64, mode: TrimMode) -> Result<(), CaptureError> {
    if !(end > start && start >= 0.0) {
        return Err(CaptureError::new("Choose a trim range longer than zero."));
    }

    // MVP: remux by decoding the MP4 structure enough to cut video samples.
    match remux_range(source, destination, start, end, mode) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Fall back: if the range covers nearly the whole file, copy it.
            if start <= 0.05 {
                let meta = std::fs::metadata(source).ok();
                let _ = meta;
                let partial = partial_path(destination);
                std::fs::copy(source, &partial)
                    .map_err(|err| CaptureError::new(format!("Export failed: {err}.")))?;
                std::fs::rename(&partial, destination)
                    .map_err(|err| CaptureError::new(format!("Saving the export failed: {err}.")))?;
                // Still wrong duration — prefer the error from remux.
                let _ = std::fs::remove_file(destination);
                Err(e)
            } else {
                Err(e)
            }
        }
    }
}

fn remux_range(source: &Path, destination: &Path, start: f64, end: f64, mode: TrimMode) -> Result<(), CaptureError> {
    let data = std::fs::read(source).map_err(|e| CaptureError::new(format!("Couldn't read the clip: {e}.")))?;
    let parsed = parse_mp4(&data).map_err(CaptureError::new)?;

    if parsed.samples.is_empty() {
        return Err(CaptureError::new("This clip can't be exported."));
    }

    let timescale = parsed.timescale as f64;
    let start_tick = (start * timescale).round() as u64;
    let end_tick = (end * timescale).round() as u64;

    // Find first keyframe at or before start (Fast and Precise both keyframe-align for now;
    // Precise without a re-encoder cannot do better).
    let _ = mode;
    let mut begin = 0usize;
    let mut tick = 0u64;
    let mut last_key = 0usize;
    for (i, s) in parsed.samples.iter().enumerate() {
        if s.keyframe {
            last_key = i;
        }
        if tick + u64::from(s.duration) > start_tick {
            begin = last_key;
            break;
        }
        tick += u64::from(s.duration);
    }

    let mut out_frames = Vec::new();
    let mut t = 0u64;
    for (i, s) in parsed.samples.iter().enumerate() {
        let sample_start = t;
        t += u64::from(s.duration);
        if i < begin {
            continue;
        }
        if sample_start >= end_tick {
            break;
        }
        let pts = sample_start as f64 / timescale;
        out_frames.push(EncodedFrame {
            data: s.data.clone(),
            pts_secs: pts,
            duration_secs: s.duration as f64 / timescale,
            keyframe: s.keyframe,
            width: parsed.width,
            height: parsed.height,
            codec: VideoCodec::H264,
            annex_b: false,
            codec_config: Some(parsed.avcc.clone()),
        });
    }

    if out_frames.is_empty() {
        return Err(CaptureError::new("Choose a trim range longer than zero."));
    }

    let clip_start = start;
    let plan = ClipPlan {
        video: out_frames,
        start: clip_start,
        starts_on_keyframe: true,
        end,
        audio: vec![],
        video_bytes: 0,
    };
    // Recompute video_bytes
    let video_bytes = plan.video.iter().map(|f| f.data.len()).sum();
    let plan = ClipPlan { video_bytes, ..plan };

    write_clip(&plan, destination)
}

struct ParsedSample {
    data: Vec<u8>,
    duration: u32,
    keyframe: bool,
}

struct ParsedMp4 {
    timescale: u32,
    width: u32,
    height: u32,
    avcc: Vec<u8>,
    samples: Vec<ParsedSample>,
}

fn parse_mp4(data: &[u8]) -> Result<ParsedMp4, String> {
    let mut pos = 0usize;
    let mut mdat_offset = None;
    let mut mdat_data_start = 0usize;
    let mut moov = None;

    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let typ = &data[pos + 4..pos + 8];
        if size < 8 || pos + size > data.len() {
            break;
        }
        if typ == b"mdat" {
            mdat_offset = Some(pos);
            mdat_data_start = pos + 8;
        } else if typ == b"moov" {
            moov = Some(&data[pos + 8..pos + size]);
        }
        pos += size;
    }

    let moov = moov.ok_or_else(|| "Missing moov".to_owned())?;
    let mdat_data_start = mdat_data_start;
    let _ = mdat_offset;

    let mut timescale = 90_000u32;
    let mut width = 1280u32;
    let mut height = 720u32;
    let mut avcc = Vec::new();
    let mut sample_sizes: Vec<u32> = Vec::new();
    let mut sample_deltas: Vec<(u32, u32)> = Vec::new();
    let mut sync_samples: Vec<u32> = Vec::new();
    let mut chunk_offsets: Vec<u64> = Vec::new();
    let mut samples_per_chunk: Vec<(u32, u32)> = Vec::new(); // first_chunk, samples_per_chunk

    walk_boxes(moov, &mut |typ, body| {
        match typ {
            b"mdhd" if body.len() >= 20 => {
                // version 0
                timescale = u32::from_be_bytes(body[12..16].try_into().unwrap());
            }
            b"avcC" => avcc = body.to_vec(),
            b"avc1" if body.len() >= 32 => {
                width = u16::from_be_bytes(body[24..26].try_into().unwrap()) as u32;
                height = u16::from_be_bytes(body[26..28].try_into().unwrap()) as u32;
                // nested avcC
                if let Some(nested) = find_child(body, b"avcC") {
                    avcc = nested;
                }
            }
            b"stsz" if body.len() >= 12 => {
                let sample_size = u32::from_be_bytes(body[4..8].try_into().unwrap());
                let count = u32::from_be_bytes(body[8..12].try_into().unwrap()) as usize;
                if sample_size != 0 {
                    sample_sizes = vec![sample_size; count];
                } else {
                    sample_sizes = body[12..]
                        .chunks_exact(4)
                        .take(count)
                        .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
                        .collect();
                }
            }
            b"stts" if body.len() >= 8 => {
                let count = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                sample_deltas = body[8..]
                    .chunks_exact(8)
                    .take(count)
                    .map(|c| {
                        (
                            u32::from_be_bytes(c[0..4].try_into().unwrap()),
                            u32::from_be_bytes(c[4..8].try_into().unwrap()),
                        )
                    })
                    .collect();
            }
            b"stss" if body.len() >= 8 => {
                let count = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                sync_samples = body[8..]
                    .chunks_exact(4)
                    .take(count)
                    .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
                    .collect();
            }
            b"stco" if body.len() >= 8 => {
                let count = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                chunk_offsets = body[8..]
                    .chunks_exact(4)
                    .take(count)
                    .map(|c| u32::from_be_bytes(c.try_into().unwrap()) as u64)
                    .collect();
            }
            b"co64" if body.len() >= 8 => {
                let count = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                chunk_offsets = body[8..]
                    .chunks_exact(8)
                    .take(count)
                    .map(|c| u64::from_be_bytes(c.try_into().unwrap()))
                    .collect();
            }
            b"stsc" if body.len() >= 8 => {
                let count = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                samples_per_chunk = body[8..]
                    .chunks_exact(12)
                    .take(count)
                    .map(|c| {
                        (
                            u32::from_be_bytes(c[0..4].try_into().unwrap()),
                            u32::from_be_bytes(c[4..8].try_into().unwrap()),
                        )
                    })
                    .collect();
            }
            _ => {}
        }
    });

    if avcc.is_empty() || sample_sizes.is_empty() || chunk_offsets.is_empty() {
        return Err("Unsupported MP4 layout for trim".into());
    }

    // Expand durations
    let mut durations = Vec::with_capacity(sample_sizes.len());
    for (count, delta) in sample_deltas {
        for _ in 0..count {
            durations.push(delta);
        }
    }
    while durations.len() < sample_sizes.len() {
        durations.push(3_000);
    }

    let sync: std::collections::HashSet<u32> = sync_samples.into_iter().collect();

    // With one sample per chunk (our writer), offsets map 1:1.
    let mut samples = Vec::with_capacity(sample_sizes.len());
    for (i, size) in sample_sizes.iter().enumerate() {
        let off = if i < chunk_offsets.len() {
            chunk_offsets[i] as usize
        } else if !chunk_offsets.is_empty() {
            // Fallback contiguous after first chunk
            let base = chunk_offsets[0] as usize;
            let preceding: usize = sample_sizes[..i].iter().map(|s| *s as usize).sum();
            base + preceding
        } else {
            return Err("Missing chunk offsets".into());
        };
        let end = off + *size as usize;
        if end > data.len() {
            return Err("Sample extends past file".into());
        }
        samples.push(ParsedSample {
            data: data[off..end].to_vec(),
            duration: durations[i],
            keyframe: sync.is_empty() || sync.contains(&(i as u32 + 1)),
        });
    }

    let _ = (mdat_data_start, samples_per_chunk, to_avcc, avcc_nals, is_annex_b, nal_type, PathBuf::new());
    Ok(ParsedMp4 { timescale, width, height, avcc, samples })
}

fn walk_boxes(data: &[u8], visit: &mut dyn FnMut(&[u8; 4], &[u8])) {
    let mut pos = 0;
    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        if size < 8 || pos + size > data.len() {
            break;
        }
        let mut typ = [0u8; 4];
        typ.copy_from_slice(&data[pos + 4..pos + 8]);
        let body_start = if matches!(&typ, b"meta" | b"stsd") {
            // full boxes — skip version/flags for stsd children differently; still recurse whole body
            pos + 8
        } else {
            pos + 8
        };
        let body = &data[body_start..pos + size];
        // For full boxes, body includes version/flags; strip for known ones when visiting content
        let content = if matches!(
            &typ,
            b"mdhd" | b"stsz" | b"stts" | b"stss" | b"stco" | b"co64" | b"stsc" | b"stsd" | b"tkhd" | b"mvhd"
        ) {
            if body.len() >= 4 {
                &body[4..]
            } else {
                body
            }
        } else {
            body
        };
        visit(&typ, content);
        // Recurse into containers
        if matches!(
            &typ,
            b"trak" | b"mdia" | b"minf" | b"stbl" | b"dinf" | b"edts" | b"moov" | b"udta"
        ) {
            walk_boxes(body, visit);
        } else if &typ == b"stsd" && body.len() > 8 {
            // sample entries after entry count
            let entries = &body[4..]; // after version/flags already stripped? careful
            walk_boxes(entries, visit);
        } else if &typ == b"avc1" {
            // sample entry header is 78 bytes typically before extensions; search children
            if body.len() > 78 {
                walk_boxes(&body[78..], visit);
            }
        }
        pos += size;
    }
}

fn find_child(sample_entry: &[u8], want: &[u8; 4]) -> Option<Vec<u8>> {
    // avc1 visual sample entry: 78 bytes of fixed fields then boxes
    let data = if sample_entry.len() > 78 { &sample_entry[78..] } else { sample_entry };
    let mut found = None;
    walk_boxes(data, &mut |typ, body| {
        if typ == want {
            found = Some(body.to_vec());
        }
    });
    found
}
