use std::sync::Arc;

pub const SAMPLE_RATE: f64 = 48_000.0;
pub const CHANNELS: usize = 2;

/// A run of 48 kHz interleaved stereo f32 samples, stamped with the capture-clock time of its first frame.
#[derive(Debug, Clone)]
pub struct PcmChunk {
    pub start: f64,
    pub samples: Arc<[f32]>,
}

impl PcmChunk {
    pub fn new(start: f64, samples: Vec<f32>) -> Self {
        Self { start, samples: samples.into() }
    }

    pub fn frame_count(&self) -> usize {
        self.samples.len() / CHANNELS
    }

    pub fn end(&self) -> f64 {
        self.start + self.frame_count() as f64 / SAMPLE_RATE
    }

    pub fn byte_count(&self) -> usize {
        self.samples.len() * std::mem::size_of::<f32>()
    }
}

/// Time-ordered audio chunks for one source.
#[derive(Debug, Default)]
pub struct AudioChunkStore {
    chunks: std::collections::VecDeque<PcmChunk>,
    total_bytes: usize,
}

impl AudioChunkStore {
    pub fn push(&mut self, chunk: PcmChunk) {
        if self.chunks.back().is_some_and(|last| chunk.start < last.start - 1.0) {
            self.clear();
        }
        self.total_bytes += chunk.byte_count();
        self.chunks.push_back(chunk);
    }

    pub fn trim_before(&mut self, cutoff: f64) {
        while self.chunks.front().is_some_and(|c| c.end() < cutoff) {
            let c = self.chunks.pop_front().unwrap();
            self.total_bytes -= c.byte_count();
        }
    }

    pub fn clear(&mut self) {
        self.chunks.clear();
        self.total_bytes = 0;
    }

    pub fn last_end(&self) -> Option<f64> {
        self.chunks.back().map(PcmChunk::end)
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn chunks_ending_after(&self, time: f64) -> Vec<PcmChunk> {
        self.chunks.iter().filter(|c| c.end() > time).cloned().collect()
    }
}

/// Mixes several sources onto one timeline from `start` to `end`.
///
/// Chunks are placed by timestamp. A chunk landing within `jitter_tolerance` frames of where the
/// previous chunk ended is butted against it instead, so timestamp jitter doesn't produce clicks;
/// real gaps stay silent.
pub fn mix(sources: &[Vec<PcmChunk>], start: f64, end: f64, jitter_tolerance: i64) -> Vec<f32> {
    let total = ((end - start) * SAMPLE_RATE).round().max(0.0) as i64;
    let mut out = vec![0f32; total as usize * CHANNELS];
    for chunks in sources {
        let mut cursor: Option<i64> = None;
        for chunk in chunks {
            let mut pos = ((chunk.start - start) * SAMPLE_RATE).round() as i64;
            if let Some(c) = cursor {
                if (pos - c).abs() <= jitter_tolerance {
                    pos = c;
                }
            }
            let frames = chunk.frame_count() as i64;
            cursor = Some(pos + frames);
            let first = pos.max(0);
            let last = (pos + frames).min(total);
            for frame in first..last {
                let s = ((frame - pos) as usize) * CHANNELS;
                let d = frame as usize * CHANNELS;
                for ch in 0..CHANNELS {
                    out[d + ch] += chunk.samples[s + ch];
                }
            }
        }
    }
    for v in &mut out {
        *v = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    F32,
    I16,
    I32,
}

impl SampleFormat {
    pub fn bytes(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::F32 | SampleFormat::I32 => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputLayout {
    pub sample_rate: f64,
    pub channels: usize,
    pub interleaved: bool,
    pub format: SampleFormat,
}

/// Converts audio of any common PCM layout to 48 kHz stereo `PcmChunk`s, keeping resampler
/// state between calls so chunk boundaries stay continuous. Use one per source.
#[derive(Debug, Default)]
pub struct AudioNormalizer {
    layout: Option<InputLayout>,
    resampler: LinearResampler,
}

impl AudioNormalizer {
    /// `buffers` holds one buffer when interleaved, otherwise one per channel.
    pub fn process(&mut self, layout: InputLayout, buffers: &[&[u8]], frames: usize, start: f64) -> Option<PcmChunk> {
        if frames == 0 || layout.channels == 0 || !start.is_finite() {
            return None;
        }
        if self.layout != Some(layout) {
            self.layout = Some(layout);
            self.resampler = LinearResampler::default();
        }
        let stereo = to_stereo(layout, buffers, frames)?;
        let samples = if (layout.sample_rate - SAMPLE_RATE).abs() < 0.5 {
            stereo
        } else {
            self.resampler.process(&stereo, layout.sample_rate / SAMPLE_RATE)
        };
        (!samples.is_empty()).then(|| PcmChunk::new(start, samples))
    }
}

fn read_sample(bytes: &[u8], index: usize, format: SampleFormat) -> Option<f32> {
    let n = format.bytes();
    let raw = bytes.get(index * n..index * n + n)?;
    Some(match format {
        SampleFormat::F32 => f32::from_ne_bytes(raw.try_into().ok()?),
        SampleFormat::I16 => f32::from(i16::from_ne_bytes(raw.try_into().ok()?)) / 32_768.0,
        SampleFormat::I32 => i32::from_ne_bytes(raw.try_into().ok()?) as f32 / 2_147_483_648.0,
    })
}

/// Mono is duplicated to both channels; 5.1/7.1 surround is downmixed to stereo; otherwise first two channels.
fn to_stereo(layout: InputLayout, buffers: &[&[u8]], frames: usize) -> Option<Vec<f32>> {
    let right_channel = if layout.channels > 1 { 1 } else { 0 };
    let mut out = Vec::with_capacity(frames * CHANNELS);
    for f in 0..frames {
        let (l, r) = if layout.channels >= 6 {
            let ch = |c: usize| -> f32 {
                if c >= layout.channels {
                    return 0.0;
                }
                if layout.interleaved {
                    buffers
                        .first()
                        .and_then(|b| read_sample(b, f * layout.channels + c, layout.format))
                        .unwrap_or(0.0)
                } else {
                    buffers
                        .get(c)
                        .and_then(|b| read_sample(b, f, layout.format))
                        .unwrap_or(0.0)
                }
            };
            // Windows surround order: FL FR FC LFE BL BR [SL SR]. Fold center & rear/side, drop LFE.
            let sl = ch(4) + ch(6);
            let sr = ch(5) + ch(7);
            (ch(0) + 0.707 * ch(2) + 0.5 * sl, ch(1) + 0.707 * ch(2) + 0.5 * sr)
        } else if layout.interleaved {
            let buf = buffers.first()?;
            (
                read_sample(buf, f * layout.channels, layout.format)?,
                read_sample(buf, f * layout.channels + right_channel, layout.format)?,
            )
        } else {
            (
                read_sample(buffers.first()?, f, layout.format)?,
                read_sample(buffers.get(right_channel)?, f, layout.format)?,
            )
        };
        out.push(l);
        out.push(r);
    }
    Some(out)
}

/// Streaming linear-interpolation resampler for interleaved stereo.
#[derive(Debug, Default)]
struct LinearResampler {
    previous: Option<[f32; 2]>,
    /// Read position in input frames, relative to `previous` (index 0).
    position: f64,
}

impl LinearResampler {
    /// `step` is input frames advanced per output frame (input rate / output rate).
    fn process(&mut self, input: &[f32], step: f64) -> Vec<f32> {
        let frames = input.len() / 2;
        if frames == 0 {
            return Vec::new();
        }
        let prev = self.previous.unwrap_or([input[0], input[1]]);
        if self.previous.is_none() {
            self.position = 1.0;
        }
        // Frame 0 is the last frame of the previous call; frames 1..=n are this input.
        let frame = |i: usize| -> [f32; 2] {
            if i == 0 { prev } else { [input[(i - 1) * 2], input[(i - 1) * 2 + 1]] }
        };
        let mut out = Vec::with_capacity(((frames as f64 / step) as usize + 2) * 2);
        while self.position < frames as f64 {
            let i = self.position.floor() as usize;
            let t = (self.position - i as f64) as f32;
            let (a, b) = (frame(i), frame(i + 1));
            out.push(a[0] + (b[0] - a[0]) * t);
            out.push(a[1] + (b[1] - a[1]) * t);
            self.position += step;
        }
        self.position -= frames as f64;
        self.previous = Some(frame(frames));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(v: f32, start: f64, frames: usize) -> PcmChunk {
        PcmChunk::new(start, vec![v; frames * 2])
    }

    #[test]
    fn places_chunks_by_timestamp_and_leaves_gaps_silent() {
        let out = mix(&[vec![tone(0.5, 10.0, 4800), tone(0.5, 10.5, 4800)]], 10.0, 11.0, 480);
        assert_eq!(out.len(), 96_000);
        assert_eq!(out[0], 0.5);
        assert_eq!(out[4799 * 2], 0.5);
        assert_eq!(out[4800 * 2], 0.0);
        assert_eq!(out[24_000 * 2], 0.5);
    }

    #[test]
    fn absorbs_jitter_without_overlap() {
        let a = tone(0.25, 0.0, 1024);
        let b = tone(0.25, 1022.0 / 48_000.0, 1024);
        let out = mix(&[vec![a, b]], 0.0, 2048.0 / 48_000.0, 480);
        assert!(out.iter().all(|&v| v == 0.25));
    }

    #[test]
    fn mixes_two_sources_and_clamps() {
        let out = mix(&[vec![tone(0.8, 0.0, 480)], vec![tone(0.8, 0.0, 480)]], 0.0, 0.01, 480);
        assert!(out.iter().all(|&v| v == 1.0));
    }

    #[test]
    fn normalizes_mono_i16_to_stereo() {
        let mut n = AudioNormalizer::default();
        let layout = InputLayout { sample_rate: 48_000.0, channels: 1, interleaved: true, format: SampleFormat::I16 };
        let data: Vec<u8> = [16_384i16, -16_384].iter().flat_map(|s| s.to_ne_bytes()).collect();
        let c = n.process(layout, &[&data], 2, 1.0).unwrap();
        assert_eq!(&*c.samples, &[0.5, 0.5, -0.5, -0.5]);
    }

    #[test]
    fn resamples_44k1_to_48k_continuously() {
        let mut n = AudioNormalizer::default();
        let layout = InputLayout { sample_rate: 44_100.0, channels: 2, interleaved: false, format: SampleFormat::F32 };
        let plane: Vec<u8> = vec![0.25f32; 441].iter().flat_map(|s| s.to_ne_bytes()).collect();
        let mut total = 0;
        for i in 0..100 {
            let c = n.process(layout, &[&plane, &plane], 441, i as f64 / 100.0).unwrap();
            assert!(c.samples.iter().all(|&v| (v - 0.25).abs() < 1e-6));
            total += c.frame_count();
        }
        // One second of 44.1 kHz input should yield ~48000 output frames.
        assert!((total as i64 - 48_000).abs() <= 2, "{total}");
    }

    #[test]
    fn sanitizes_nan_and_clamps_single_source() {
        let dirty = PcmChunk::new(0.0, vec![f32::NAN, f32::INFINITY, 2.5, -2.5]);
        let out = mix(&[vec![dirty]], 0.0, 2.0 / SAMPLE_RATE, 480);
        assert_eq!(out, vec![0.0, 0.0, 1.0, -1.0]);
    }
}
