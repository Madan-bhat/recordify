use std::path::Path;

use recordify_core::{
    mix, partial_path, CaptureError, ClipPlan, EncodedFrame, AUDIO_BITRATE, CHANNELS, SAMPLE_RATE,
};

use crate::boxes::{identity_matrix, Writer};
use crate::h264::{avcc_nals, build_avcc, find_sps_pps, nal_type, to_avcc};

const VIDEO_TIMESCALE: u32 = 90_000;
const AUDIO_TIMESCALE: u32 = SAMPLE_RATE as u32;

struct Sample {
    data: Vec<u8>,
    duration: u32,
    cts: i32,
    keyframe: bool,
}

fn secs_to_ticks(secs: f64, timescale: u32) -> u64 {
    (secs * f64::from(timescale)).round().max(0.0) as u64
}

fn write_clip_bytes(plan: &ClipPlan<EncodedFrame>) -> Result<Vec<u8>, CaptureError> {
    if plan.video.is_empty() {
        return Err(CaptureError::new("Nothing has been recorded yet."));
    }

    let first = &plan.video[0];
    let width = first.width.max(2);
    let height = first.height.max(2);
    let annex_b = first.annex_b;

    let avcc = first
        .codec_config
        .clone()
        .or_else(|| {
            let refs: Vec<&[u8]> = plan.video.iter().map(|f| f.data.as_slice()).collect();
            let (sps, pps) = find_sps_pps(&refs, annex_b)?;
            build_avcc(&sps, &pps)
        })
        .ok_or_else(|| CaptureError::new("Clip video is missing H.264 SPS/PPS."))?;

    // Drop parameter-set-only NALs from samples; keep them in avcC.
    let mut video_samples = Vec::with_capacity(plan.video.len());
    for (i, frame) in plan.video.iter().enumerate() {
        let avcc_data = to_avcc(&frame.data, frame.annex_b || annex_b);
        let mut filtered = Vec::new();
        for nal in avcc_nals(&avcc_data) {
            let t = nal_type(nal);
            if t == 7 || t == 8 {
                continue;
            }
            let len = nal.len() as u32;
            filtered.extend_from_slice(&len.to_be_bytes());
            filtered.extend_from_slice(nal);
        }
        if filtered.is_empty() {
            continue;
        }
        let next_pts = plan.video.get(i + 1).map(|f| f.pts_secs).unwrap_or(frame.pts_secs + frame.duration_secs.max(1.0 / 60.0));
        let dur = secs_to_ticks((next_pts - frame.pts_secs).max(1.0 / 120.0), VIDEO_TIMESCALE) as u32;
        let cts_secs = frame.pts_secs - plan.start;
        video_samples.push(Sample {
            data: filtered,
            duration: dur.max(1),
            cts: secs_to_ticks(cts_secs, VIDEO_TIMESCALE) as i32,
            keyframe: frame.keyframe,
        });
    }
    if video_samples.is_empty() {
        return Err(CaptureError::new("Nothing has been recorded yet."));
    }
    // Rewrite CTS relative to the first kept sample so the edit list can hide lead-in cleanly.
    let base_cts = video_samples[0].cts;
    for s in &mut video_samples {
        s.cts -= base_cts;
    }

    let mixed = mix(&plan.audio, plan.start, plan.end, 480);
    let audio_samples = pcm_samples(&mixed);

    let mut mdat = Writer::new();
    let mdat_header = mdat.start_box(b"mdat");
    let mut video_offsets = Vec::with_capacity(video_samples.len());
    let mut audio_offsets = Vec::with_capacity(audio_samples.len());
    for s in &video_samples {
        video_offsets.push(mdat.len() as u64);
        mdat.write_bytes(&s.data);
    }
    for s in &audio_samples {
        audio_offsets.push(mdat.len() as u64);
        mdat.write_bytes(&s.data);
    }
    mdat.finish_box(mdat_header);
    let mdat_bytes = mdat.into_bytes();

    let video_duration: u64 = video_samples.iter().map(|s| u64::from(s.duration)).sum();
    let audio_duration: u64 = audio_samples.iter().map(|s| u64::from(s.duration)).sum();
    let movie_timescale = VIDEO_TIMESCALE;
    let movie_duration = video_duration;

    let mut out = Writer::new();
    // ftyp
    {
        let b = out.start_box(b"ftyp");
        out.write_fourcc(b"isom");
        out.write_u32(0x200);
        out.write_fourcc(b"isom");
        out.write_fourcc(b"iso2");
        out.write_fourcc(b"avc1");
        out.write_fourcc(b"mp41");
        out.finish_box(b);
    }

    let moov = out.start_box(b"moov");
    {
        let mvhd = out.full_box(b"mvhd", 0, 0);
        out.write_u32(0); // creation
        out.write_u32(0); // modification
        out.write_u32(movie_timescale);
        out.write_u32(movie_duration as u32);
        out.write_u32(0x00010000); // rate
        out.write_u16(0x0100); // volume
        out.write_u16(0);
        out.write_u32(0);
        out.write_u32(0);
        for v in identity_matrix() {
            out.write_i32(v);
        }
        for _ in 0..6 {
            out.write_u32(0);
        }
        out.write_u32(3); // next track id (video=1, audio=2)
        out.finish_box(mvhd);
    }

    write_video_track(
        &mut out,
        &video_samples,
        &video_offsets,
        mdat_bytes.len() as u64, // placeholder adjusted below — offsets are relative to file start after moov
        width,
        height,
        video_duration,
        &avcc,
        plan.start,
        plan.starts_on_keyframe,
        first.pts_secs,
    );

    if !audio_samples.is_empty() {
        write_audio_track(&mut out, &audio_samples, &audio_offsets, audio_duration);
    }
    out.finish_box(moov);

    // Fix chunk offsets: they were recorded as offsets into mdat payload relative to mdat start+8.
    // Rebuild with correct absolute offsets now that we know moov size.
    let moov_end = out.len() as u64;
    let mdat_data_start = moov_end + 8;
    let mut fixed = Writer::new();
    {
        let b = fixed.start_box(b"ftyp");
        fixed.write_fourcc(b"isom");
        fixed.write_u32(0x200);
        fixed.write_fourcc(b"isom");
        fixed.write_fourcc(b"iso2");
        fixed.write_fourcc(b"avc1");
        fixed.write_fourcc(b"mp41");
        fixed.finish_box(b);
    }
    let moov2 = fixed.start_box(b"moov");
    {
        let mvhd = fixed.full_box(b"mvhd", 0, 0);
        fixed.write_u32(0);
        fixed.write_u32(0);
        fixed.write_u32(movie_timescale);
        fixed.write_u32(movie_duration as u32);
        fixed.write_u32(0x00010000);
        fixed.write_u16(0x0100);
        fixed.write_u16(0);
        fixed.write_u32(0);
        fixed.write_u32(0);
        for v in identity_matrix() {
            fixed.write_i32(v);
        }
        for _ in 0..6 {
            fixed.write_u32(0);
        }
        fixed.write_u32(if audio_samples.is_empty() { 2 } else { 3 });
        fixed.finish_box(mvhd);
    }
    let video_abs: Vec<u64> = video_offsets.iter().map(|o| mdat_data_start + (*o - 8)).collect();
    write_video_track(
        &mut fixed,
        &video_samples,
        &video_abs,
        0,
        width,
        height,
        video_duration,
        &avcc,
        plan.start,
        plan.starts_on_keyframe,
        first.pts_secs,
    );
    if !audio_samples.is_empty() {
        let audio_abs: Vec<u64> = audio_offsets.iter().map(|o| mdat_data_start + (*o - 8)).collect();
        write_audio_track(&mut fixed, &audio_samples, &audio_abs, audio_duration);
    }
    fixed.finish_box(moov2);
    fixed.write_bytes(&mdat_bytes);

    let _ = AUDIO_BITRATE; // documented parity with macOS AAC bitrate when we add AAC later
    Ok(fixed.into_bytes())
}

fn pcm_samples(pcm: &[f32]) -> Vec<Sample> {
    // Pack stereo interleaved f32 LE in ~100 ms chunks.
    const FRAMES: usize = SAMPLE_RATE as usize / 10;
    let mut samples = Vec::new();
    let mut i = 0;
    let frame_samples = CHANNELS;
    while i + frame_samples <= pcm.len() {
        let frames = ((pcm.len() - i) / frame_samples).min(FRAMES);
        let end = i + frames * frame_samples;
        let mut bytes = Vec::with_capacity((end - i) * 4);
        for &s in &pcm[i..end] {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        samples.push(Sample {
            data: bytes,
            duration: frames as u32,
            cts: 0,
            keyframe: true,
        });
        i = end;
    }
    samples
}

fn write_video_track(
    out: &mut Writer,
    samples: &[Sample],
    offsets: &[u64],
    _unused: u64,
    width: u32,
    height: u32,
    duration: u64,
    avcc: &[u8],
    plan_start: f64,
    starts_on_keyframe: bool,
    first_pts: f64,
) {
    let trak = out.start_box(b"trak");
    {
        let tkhd = out.full_box(b"tkhd", 0, 0x3);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u32(1); // track id
        out.write_u32(0);
        out.write_u32(duration as u32);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u16(0);
        for v in identity_matrix() {
            out.write_i32(v);
        }
        out.write_u32(width << 16);
        out.write_u32(height << 16);
        out.finish_box(tkhd);
    }

    // Hide lead-in before plan.start with an edit list when needed.
    let media_delay = if starts_on_keyframe {
        0.0
    } else {
        (plan_start - first_pts).max(0.0)
    };
    if media_delay > 0.001 {
        let edts = out.start_box(b"edts");
        let elst = out.full_box(b"elst", 0, 0);
        out.write_u32(1);
        let media_time = secs_to_ticks(media_delay, VIDEO_TIMESCALE) as u32;
        let segment = duration.saturating_sub(u64::from(media_time)) as u32;
        out.write_u32(segment.max(1));
        out.write_u32(media_time);
        out.write_u32(0x00010000);
        out.finish_box(elst);
        out.finish_box(edts);
    }

    let mdia = out.start_box(b"mdia");
    {
        let mdhd = out.full_box(b"mdhd", 0, 0);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u32(VIDEO_TIMESCALE);
        out.write_u32(duration as u32);
        out.write_u16(0x55c4); // und
        out.write_u16(0);
        out.finish_box(mdhd);
    }
    {
        let hdlr = out.full_box(b"hdlr", 0, 0);
        out.write_u32(0);
        out.write_fourcc(b"vide");
        out.write_u32(0);
        out.write_u32(0);
        out.write_u32(0);
        out.write_bytes(b"VideoHandler\0");
        out.finish_box(hdlr);
    }
    let minf = out.start_box(b"minf");
    {
        let vmhd = out.full_box(b"vmhd", 0, 1);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u16(0);
        out.finish_box(vmhd);
    }
    write_dinf(out);
    write_stbl_video(out, samples, offsets, width, height, avcc);
    out.finish_box(minf);
    out.finish_box(mdia);
    out.finish_box(trak);
}

fn write_audio_track(out: &mut Writer, samples: &[Sample], offsets: &[u64], duration: u64) {
    let trak = out.start_box(b"trak");
    {
        let tkhd = out.full_box(b"tkhd", 0, 0x3);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u32(2);
        out.write_u32(0);
        // Convert audio duration into movie timescale for tkhd.
        let movie_dur = (duration as u64 * u64::from(VIDEO_TIMESCALE) / u64::from(AUDIO_TIMESCALE)) as u32;
        out.write_u32(movie_dur);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u16(0x0100);
        out.write_u16(0);
        for v in identity_matrix() {
            out.write_i32(v);
        }
        out.write_u32(0);
        out.write_u32(0);
        out.finish_box(tkhd);
    }
    let mdia = out.start_box(b"mdia");
    {
        let mdhd = out.full_box(b"mdhd", 0, 0);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u32(AUDIO_TIMESCALE);
        out.write_u32(duration as u32);
        out.write_u16(0x55c4);
        out.write_u16(0);
        out.finish_box(mdhd);
    }
    {
        let hdlr = out.full_box(b"hdlr", 0, 0);
        out.write_u32(0);
        out.write_fourcc(b"soun");
        out.write_u32(0);
        out.write_u32(0);
        out.write_u32(0);
        out.write_bytes(b"SoundHandler\0");
        out.finish_box(hdlr);
    }
    let minf = out.start_box(b"minf");
    {
        let smhd = out.full_box(b"smhd", 0, 0);
        out.write_u16(0);
        out.write_u16(0);
        out.finish_box(smhd);
    }
    write_dinf(out);
    write_stbl_audio(out, samples, offsets);
    out.finish_box(minf);
    out.finish_box(mdia);
    out.finish_box(trak);
}

fn write_dinf(out: &mut Writer) {
    let dinf = out.start_box(b"dinf");
    let dref = out.full_box(b"dref", 0, 0);
    out.write_u32(1);
    let url = out.full_box(b"url ", 0, 1);
    out.finish_box(url);
    out.finish_box(dref);
    out.finish_box(dinf);
}

fn write_stbl_video(out: &mut Writer, samples: &[Sample], offsets: &[u64], width: u32, height: u32, avcc: &[u8]) {
    let stbl = out.start_box(b"stbl");
    {
        let stsd = out.full_box(b"stsd", 0, 0);
        out.write_u32(1);
        let avc1 = out.start_box(b"avc1");
        out.write_bytes(&[0; 6]);
        out.write_u16(1);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u32(0);
        out.write_u16(width as u16);
        out.write_u16(height as u16);
        out.write_u32(0x00480000);
        out.write_u32(0x00480000);
        out.write_u32(0);
        out.write_u16(1);
        out.write_bytes(&[0; 32]); // compressor name
        out.write_u16(0x0018);
        out.write_i16(-1); // VisualSampleEntry pre_defined (must be int16 so avcC stays aligned)
        {
            let avcc_box = out.start_box(b"avcC");
            out.write_bytes(avcc);
            out.finish_box(avcc_box);
        }
        out.finish_box(avc1);
        out.finish_box(stsd);
    }
    write_stts(out, samples);
    write_stss(out, samples);
    write_stsc(out, samples.len() as u32);
    write_stsz(out, samples);
    write_stco(out, offsets);
    // ctts optional — we use composition offsets of 0 relative progression; skip for simplicity
    let _ = samples.iter().map(|s| s.cts).sum::<i32>();
    out.finish_box(stbl);
}

fn write_stbl_audio(out: &mut Writer, samples: &[Sample], offsets: &[u64]) {
    let stbl = out.start_box(b"stbl");
    {
        let stsd = out.full_box(b"stsd", 0, 0);
        out.write_u32(1);
        // QuickTime float PCM
        let fl32 = out.start_box(b"fl32");
        out.write_bytes(&[0; 6]);
        out.write_u16(1);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u32(0);
        out.write_u16(CHANNELS as u16);
        out.write_u16(32);
        out.write_u16(0);
        out.write_u16(0);
        out.write_u32((SAMPLE_RATE as u32) << 16);
        out.finish_box(fl32);
        out.finish_box(stsd);
    }
    write_stts(out, samples);
    write_stsc(out, samples.len() as u32);
    write_stsz(out, samples);
    write_stco(out, offsets);
    out.finish_box(stbl);
}

fn write_stts(out: &mut Writer, samples: &[Sample]) {
    let stts = out.full_box(b"stts", 0, 0);
    // Run-length encode durations.
    let mut entries: Vec<(u32, u32)> = Vec::new();
    for s in samples {
        if let Some(last) = entries.last_mut() {
            if last.1 == s.duration {
                last.0 += 1;
                continue;
            }
        }
        entries.push((1, s.duration));
    }
    out.write_u32(entries.len() as u32);
    for (count, dur) in entries {
        out.write_u32(count);
        out.write_u32(dur);
    }
    out.finish_box(stts);
}

fn write_stss(out: &mut Writer, samples: &[Sample]) {
    let sync: Vec<u32> = samples
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.keyframe.then_some((i + 1) as u32))
        .collect();
    let stss = out.full_box(b"stss", 0, 0);
    out.write_u32(sync.len() as u32);
    for i in sync {
        out.write_u32(i);
    }
    out.finish_box(stss);
}

fn write_stsc(out: &mut Writer, sample_count: u32) {
    let stsc = out.full_box(b"stsc", 0, 0);
    // One chunk per sample keeps offsets simple.
    out.write_u32(1);
    out.write_u32(1);
    out.write_u32(1);
    out.write_u32(1);
    let _ = sample_count;
    out.finish_box(stsc);
}

fn write_stsz(out: &mut Writer, samples: &[Sample]) {
    let stsz = out.full_box(b"stsz", 0, 0);
    out.write_u32(0); // variable size
    out.write_u32(samples.len() as u32);
    for s in samples {
        out.write_u32(s.data.len() as u32);
    }
    out.finish_box(stsz);
}

fn write_stco(out: &mut Writer, offsets: &[u64]) {
    // Use co64 for safety.
    let co64 = out.full_box(b"co64", 0, 0);
    out.write_u32(offsets.len() as u32);
    for o in offsets {
        out.write_u64(*o);
    }
    out.finish_box(co64);
}

pub fn write_clip(plan: &ClipPlan<EncodedFrame>, path: &Path) -> Result<(), CaptureError> {
    let bytes = write_clip_bytes(plan)?;
    let partial = partial_path(path);
    std::fs::write(&partial, &bytes).map_err(|e| CaptureError::new(format!("Couldn't create the clip file: {e}.")))?;
    std::fs::rename(&partial, path).map_err(|e| CaptureError::new(format!("Saving the clip failed: {e}.")))?;
    Ok(())
}
