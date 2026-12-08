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

    // Parse each trak separately so the audio track doesn't overwrite video sample tables.
    let mut video_track: Option<TrackTables> = None;
    let mut pos = 0usize;
    while pos + 8 <= moov.len() {
        let size = u32::from_be_bytes(moov[pos..pos + 4].try_into().unwrap()) as usize;
        if size < 8 || pos + size > moov.len() {
            break;
        }
        let typ = &moov[pos + 4..pos + 8];
        if typ == b"trak" {
            let tables = parse_track(&moov[pos + 8..pos + size]);
            if !tables.avcc.is_empty() {
                video_track = Some(tables);
            }
        }
        pos += size;
    }

    let track = video_track.ok_or_else(|| "Unsupported MP4 layout for trim".to_owned())?;
    if track.sample_sizes.is_empty() || track.chunk_offsets.is_empty() {
        return Err("Unsupported MP4 layout for trim".into());
    }

    // Expand durations
    let mut durations = Vec::with_capacity(track.sample_sizes.len());
    for (count, delta) in track.sample_deltas {
        for _ in 0..count {
            durations.push(delta);
        }
    }
    while durations.len() < track.sample_sizes.len() {
        durations.push(3_000);
    }

    let sync: std::collections::HashSet<u32> = track.sync_samples.into_iter().collect();

    // With one sample per chunk (our writer), offsets map 1:1.
    let mut samples = Vec::with_capacity(track.sample_sizes.len());
    for (i, size) in track.sample_sizes.iter().enumerate() {
        let off = if i < track.chunk_offsets.len() {
            track.chunk_offsets[i] as usize
        } else if !track.chunk_offsets.is_empty() {
            let base = track.chunk_offsets[0] as usize;
            let preceding: usize = track.sample_sizes[..i].iter().map(|s| *s as usize).sum();
            base + preceding
        } else {
            return Err("Missing chunk offsets".into());
        };
        // Chunk offsets are absolute file offsets (ftyp + mdat header + payload).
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

    let _ = (mdat_data_start, to_avcc, avcc_nals, is_annex_b, nal_type, PathBuf::new());
    Ok(ParsedMp4 {
        timescale: track.timescale,
        width: track.width,
        height: track.height,
        avcc: track.avcc,
        samples,
    })
}

struct TrackTables {
    timescale: u32,
    width: u32,
    height: u32,
    avcc: Vec<u8>,
    sample_sizes: Vec<u32>,
    sample_deltas: Vec<(u32, u32)>,
    sync_samples: Vec<u32>,
    chunk_offsets: Vec<u64>,
}

fn parse_track(trak: &[u8]) -> TrackTables {
    let mut timescale = 90_000u32;
    let mut width = 1280u32;
    let mut height = 720u32;
    let mut avcc = Vec::new();
    let mut sample_sizes: Vec<u32> = Vec::new();
    let mut sample_deltas: Vec<(u32, u32)> = Vec::new();
    let mut sync_samples: Vec<u32> = Vec::new();
    let mut chunk_offsets: Vec<u64> = Vec::new();

    walk_boxes(trak, &mut |typ, body| {
        match typ {
            b"mdhd" if body.len() >= 20 => {
                // version 0: version/flags(4) + creation(4) + modification(4) + timescale(4)
                timescale = u32::from_be_bytes(body[12..16].try_into().unwrap());
            }
            b"avcC" => avcc = body.to_vec(),
            b"avc1" if body.len() >= 32 => {
                width = u16::from_be_bytes(body[24..26].try_into().unwrap()) as u32;
                height = u16::from_be_bytes(body[26..28].try_into().unwrap()) as u32;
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
            _ => {}
        }
    });

    TrackTables {
        timescale,
        width,
        height,
        avcc,
        sample_sizes,
        sample_deltas,
        sync_samples,
        chunk_offsets,
    }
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
        // Body is always payload after size+type. Full-box parsers below expect
        // version/flags still present at the start of `body`.
        let body = &data[pos + 8..pos + size];
        visit(&typ, body);
        // Recurse into containers
        if matches!(
            &typ,
            b"trak" | b"mdia" | b"minf" | b"stbl" | b"dinf" | b"edts" | b"moov" | b"udta"
        ) {
            walk_boxes(body, visit);
        } else if &typ == b"stsd" && body.len() > 8 {
            // stsd: version/flags (4) + entry_count (4) + sample entries
            walk_boxes(&body[8..], visit);
        } else if &typ == b"avc1" {
            // VisualSampleEntry fixed header is 78 bytes before extension boxes.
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

#[cfg(test)]
mod tests {
    use super::*;
    use recordify_core::{ClipPlan, EncodedFrame, PcmChunk, TrimMode, VideoCodec, SAMPLE_RATE};
    use std::path::PathBuf;

    fn tone(seconds: f64) -> Vec<f32> {
        let n = (seconds * SAMPLE_RATE) as usize;
        let mut samples = Vec::with_capacity(n * 2);
        for i in 0..n {
            let t = i as f64 / SAMPLE_RATE;
            let s = (t * 440.0 * std::f64::consts::TAU).sin() as f32 * 0.2;
            samples.push(s);
            samples.push(s);
        }
        samples
    }

    fn fake_avcc() -> Vec<u8> {
        // Minimal AVCDecoderConfigurationRecord with tiny SPS/PPS placeholders.
        let sps = [0x67u8, 0x42, 0x00, 0x1e, 0xab, 0x40, 0xf0, 0x28, 0xd3, 0x70];
        let pps = [0x68u8, 0xce, 0x38, 0x80];
        let mut avcc = vec![0x01, 0x42, 0x00, 0x1e, 0xff, 0xe1, 0x00, sps.len() as u8];
        avcc.extend_from_slice(&sps);
        avcc.push(0x01);
        avcc.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(&pps);
        avcc
    }

    fn fake_frame(pts: f64, keyframe: bool) -> EncodedFrame {
        let nal_type = if keyframe { 0x65 } else { 0x41 };
        let nal = vec![nal_type, 0x88, 0x84, 0x00, 0x01, 0x02, 0x03, 0x04];
        let mut data = (nal.len() as u32).to_be_bytes().to_vec();
        data.extend_from_slice(&nal);
        EncodedFrame {
            data,
            pts_secs: pts,
            duration_secs: 1.0 / 30.0,
            keyframe,
            width: 320,
            height: 180,
            codec: VideoCodec::H264,
            annex_b: false,
            codec_config: Some(fake_avcc()),
        }
    }

    #[test]
    fn write_and_trim_round_trip() {
        let dir = std::env::temp_dir().join(format!("recordify-mp4-trim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        let mut video = Vec::new();
        for i in 0..60 {
            video.push(fake_frame(i as f64 / 30.0, i % 30 == 0));
        }
        let video_bytes = video.iter().map(|f| f.data.len()).sum();
        let plan = ClipPlan {
            video,
            start: 0.0,
            starts_on_keyframe: true,
            end: 2.0,
            audio: vec![vec![PcmChunk::new(0.0, tone(2.0))]],
            video_bytes,
        };
        write_clip(&plan, &clip).expect("write");
        assert!(clip.metadata().unwrap().len() > 100);

        let fast = dir.join("fast.mp4");
        trim(&clip, &fast, 0.2, 1.2, TrimMode::Fast).expect("fast trim");
        assert!(fast.metadata().unwrap().len() > 100);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = PathBuf::new();
    }
}
