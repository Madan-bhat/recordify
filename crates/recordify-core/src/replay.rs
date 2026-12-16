use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::Serialize;

use crate::audio::{AudioChunkStore, PcmChunk};
use crate::gop::{Entry, GopRingBuffer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSource {
    System = 0,
    Microphone = 1,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferStats {
    pub buffered_seconds: f64,
    pub video_bytes: usize,
    pub audio_bytes: usize,
}

/// Everything needed to write one clip. Video payloads are cloned handles, not copied data.
#[derive(Debug)]
pub struct ClipPlan<V> {
    pub video: Vec<V>,
    /// Clip start on the capture clock. Video before this (back to the first keyframe) is written but hidden.
    pub start: f64,
    /// True when `start` is exactly the first video sample's timestamp.
    pub starts_on_keyframe: bool,
    pub end: f64,
    pub audio: Vec<Vec<PcmChunk>>,
    pub video_bytes: usize,
}

impl<V> ClipPlan<V> {
    pub fn duration(&self) -> f64 {
        self.end - self.start
    }

    pub fn estimated_file_bytes(&self, audio_bitrate: u32) -> u64 {
        let audio = if self.audio.is_empty() { 0.0 } else { self.duration() * f64::from(audio_bitrate) / 8.0 };
        self.video_bytes as u64 + audio as u64
    }
}

struct Inner<V> {
    video: GopRingBuffer<V>,
    audio: [AudioChunkStore; 2],
    app_audio: BTreeMap<String, AudioChunkStore>,
    frame_duration: f64,
    audio_pushes: usize,
}

/// Thread-safe rolling buffer of compressed video and PCM audio.
pub struct ReplayBuffer<V> {
    inner: Mutex<Inner<V>>,
}

impl<V: Clone> ReplayBuffer<V> {
    pub fn new(retention: f64, frames_per_second: u32) -> Self {
        Self {
            inner: Mutex::new(Inner {
                video: GopRingBuffer::new(retention),
                audio: Default::default(),
                app_audio: BTreeMap::new(),
                frame_duration: 1.0 / f64::from(frames_per_second.max(1)),
                audio_pushes: 0,
            }),
        }
    }

    pub fn configure(&self, retention: f64, frames_per_second: u32) {
        let mut inner = self.inner.lock().unwrap();
        inner.video.retention = retention;
        inner.frame_duration = 1.0 / f64::from(frames_per_second.max(1));
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.video.clear();
        inner.audio.iter_mut().for_each(AudioChunkStore::clear);
        inner.app_audio.clear();
    }

    pub fn push_video(&self, payload: V, time: f64, is_keyframe: bool, byte_count: usize) {
        if !time.is_finite() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        inner.video.push(Entry { payload, time, is_keyframe, byte_count });
        if is_keyframe {
            inner.trim_audio(time);
        }
    }

    pub fn push_audio(&self, chunk: PcmChunk, source: AudioSource) {
        let mut inner = self.inner.lock().unwrap();
        let end = chunk.end();
        inner.audio[source as usize].push(chunk);
        inner.audio_pushes += 1;
        if inner.audio_pushes % 50 == 0 {
            inner.trim_audio(end);
        }
    }

    /// Push audio from one per-app loopback stream (keyed by process/app ID so multiple apps
    /// stay on independent timelines until `mix()` combines them).
    pub fn push_app_audio(&self, key: &str, chunk: PcmChunk) {
        let mut inner = self.inner.lock().unwrap();
        let end = chunk.end();
        inner.app_audio.entry(key.to_owned()).or_default().push(chunk);
        inner.audio_pushes += 1;
        if inner.audio_pushes % 50 == 0 {
            inner.trim_audio(end);
        }
    }

    pub fn stats(&self) -> BufferStats {
        let inner = self.inner.lock().unwrap();
        let audio_bytes: usize = inner
            .audio
            .iter()
            .chain(inner.app_audio.values())
            .map(AudioChunkStore::total_bytes)
            .sum();
        let (Some(first), Some(last)) = (inner.video.first_time(), inner.video.last().map(|e| e.time)) else {
            return BufferStats { buffered_seconds: 0.0, video_bytes: 0, audio_bytes };
        };
        let latest = (last + inner.frame_duration).max(inner.latest_audio_end(last).unwrap_or(0.0));
        BufferStats {
            buffered_seconds: (latest - first).clamp(0.0, inner.video.retention),
            video_bytes: inner.video.total_bytes(),
            audio_bytes,
        }
    }

    /// Plans a clip of the newest `duration` seconds. Pass `now` (capture clock) while capturing so
    /// the clip still ends at the request time when a static screen produced no new frames.
    pub fn snapshot(&self, duration: f64, now: Option<f64>) -> Option<ClipPlan<V>> {
        let inner = self.inner.lock().unwrap();
        let last = inner.video.last()?;
        let video_end = last.time + inner.frame_duration;
        let mut end = video_end.max(inner.latest_audio_end(last.time).unwrap_or(video_end));
        if let Some(now) = now {
            if now > end && now - end < duration {
                end = now;
            }
        }
        let window_start = end - duration;
        let index = inner.video.start_index(window_start)?;
        let key_time = inner.video.get(index)?.time;
        let starts_on_keyframe = key_time >= window_start;
        let start = if starts_on_keyframe { key_time } else { window_start };

        let mut video = Vec::with_capacity(inner.video.len() - index);
        let mut video_bytes = 0;
        for e in inner.video.iter_from(index) {
            video.push(e.payload.clone());
            video_bytes += e.byte_count;
        }
        let audio = inner
            .audio
            .iter()
            .chain(inner.app_audio.values())
            .filter(|s| !s.is_empty())
            .map(|s| s.chunks_ending_after(start))
            .filter(|v| !v.is_empty())
            .collect();
        Some(ClipPlan { video, start, starts_on_keyframe, end, audio, video_bytes })
    }
}

impl<V> Inner<V> {
    fn trim_audio(&mut self, latest: f64) {
        let cutoff = latest - self.video.retention - 1.0;
        self.audio.iter_mut().for_each(|s| s.trim_before(cutoff));
        self.app_audio.values_mut().for_each(|s| s.trim_before(cutoff));
        self.app_audio.retain(|_, s| !s.is_empty());
    }

    /// Latest audio end, ignored when implausibly far from the video clock.
    fn latest_audio_end(&self, video_time: f64) -> Option<f64> {
        self.audio
            .iter()
            .chain(self.app_audio.values())
            .filter_map(AudioChunkStore::last_end)
            .filter(|e| (e - video_time).abs() < self.video.retention)
            .reduce(f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(seconds: f64, retention: f64) -> ReplayBuffer<usize> {
        let b = ReplayBuffer::new(retention, 30);
        for i in 0..(seconds * 30.0) as usize {
            b.push_video(i, 1000.0 + i as f64 / 30.0, i % 30 == 0, 100);
        }
        for i in 0..(seconds * 10.0) as usize {
            b.push_audio(PcmChunk::new(1000.0 + i as f64 * 0.1, vec![0.1; 9600]), AudioSource::System);
        }
        b
    }

    #[test]
    fn snapshot_has_exact_duration_and_starts_on_keyframe() {
        let b = filled(10.0, 3.0);
        let plan = b.snapshot(3.0, None).unwrap();
        assert!((plan.duration() - 3.0).abs() < 1e-9);
        assert_eq!(plan.video[0] % 30, 0);
        assert!(plan.audio.len() == 1 && !plan.audio[0].is_empty());
        let stats = b.stats();
        assert!(stats.buffered_seconds <= 3.0 + 1e-9 && stats.buffered_seconds > 2.9);
    }

    #[test]
    fn snapshot_extends_to_now_on_static_screen() {
        let b = filled(5.0, 3.0);
        let last_audio = 1000.0 + 5.0;
        let plan = b.snapshot(3.0, Some(last_audio + 1.0)).unwrap();
        assert!((plan.end - (last_audio + 1.0)).abs() < 1e-9);
        assert!((plan.duration() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn empty_buffer_has_no_snapshot() {
        let b: ReplayBuffer<usize> = ReplayBuffer::new(3.0, 30);
        assert!(b.snapshot(3.0, None).is_none());
    }

    #[test]
    fn snapshot_keeps_multiple_app_audio_tracks_separate() {
        let b = ReplayBuffer::new(5.0, 30);
        for i in 0..90usize {
            b.push_video(i, 1000.0 + i as f64 / 30.0, i % 30 == 0, 100);
        }
        for i in 0..30usize {
            let t = 1000.0 + i as f64 * 0.1;
            b.push_app_audio("discord.exe:100", PcmChunk::new(t, vec![0.2; 9600]));
            b.push_app_audio("game.exe:200", PcmChunk::new(t, vec![0.3; 9600]));
            b.push_audio(PcmChunk::new(t, vec![0.1; 9600]), AudioSource::Microphone);
        }
        let plan = b.snapshot(2.0, None).unwrap();
        assert_eq!(plan.audio.len(), 3);
        let mixed = crate::audio::mix(&plan.audio, plan.start, plan.end, 240);
        assert!(mixed.iter().all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s)));
        // Overlapping 0.2 + 0.3 + 0.1 = 0.6 in the middle of the clip
        assert!((mixed[mixed.len() / 2] - 0.6).abs() < 1e-4);
    }
}
