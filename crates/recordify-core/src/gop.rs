/// Rolling store of compressed video samples that is only ever cut at keyframes.
///
/// It always starts with a keyframe and keeps the newest keyframe at or before
/// `latest - retention`, so a full `retention` window can always be decoded. Trimming runs
/// when a keyframe arrives, so memory holds between `retention` and `retention` plus one
/// keyframe interval of video.
#[derive(Debug)]
pub struct GopRingBuffer<T> {
    pub retention: f64,
    entries: std::collections::VecDeque<Entry<T>>,
    total_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct Entry<T> {
    pub payload: T,
    pub time: f64,
    pub is_keyframe: bool,
    pub byte_count: usize,
}

impl<T> GopRingBuffer<T> {
    pub fn new(retention: f64) -> Self {
        Self { retention, entries: Default::default(), total_bytes: 0 }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn first_time(&self) -> Option<f64> {
        self.entries.front().map(|e| e.time)
    }

    pub fn last(&self) -> Option<&Entry<T>> {
        self.entries.back()
    }

    pub fn get(&self, index: usize) -> Option<&Entry<T>> {
        self.entries.get(index)
    }

    pub fn iter_from(&self, index: usize) -> impl Iterator<Item = &Entry<T>> {
        self.entries.range(index..)
    }

    pub fn push(&mut self, entry: Entry<T>) {
        if self.entries.is_empty() && !entry.is_keyframe {
            return;
        }
        if self.entries.back().is_some_and(|last| entry.time < last.time) {
            // Timestamps went backwards (clock discontinuity); start over from this keyframe.
            self.clear();
            if !entry.is_keyframe {
                return;
            }
        }
        let is_key = entry.is_keyframe;
        let time = entry.time;
        self.total_bytes += entry.byte_count;
        self.entries.push_back(entry);
        if is_key {
            self.trim(time);
        }
    }

    pub fn trim(&mut self, latest: f64) {
        let cutoff = latest - self.retention;
        let mut cut = 0;
        for (i, e) in self.entries.iter().enumerate() {
            if e.time > cutoff {
                break;
            }
            if e.is_keyframe {
                cut = i;
            }
        }
        for e in self.entries.drain(..cut) {
            self.total_bytes -= e.byte_count;
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    /// Index of the keyframe a clip starting at `window_start` should begin decoding from.
    pub fn start_index(&self, window_start: f64) -> Option<usize> {
        let mut best = None;
        for (i, e) in self.entries.iter().enumerate().filter(|(_, e)| e.is_keyframe) {
            if e.time <= window_start || best.is_none() {
                best = Some(i);
            }
            if e.time > window_start {
                break;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 30 fps with a keyframe every second, starting at t=100.
    fn filled(seconds: f64, retention: f64) -> GopRingBuffer<usize> {
        let mut b = GopRingBuffer::new(retention);
        for i in 0..(seconds * 30.0) as usize {
            b.push(Entry { payload: i, time: 100.0 + i as f64 / 30.0, is_keyframe: i % 30 == 0, byte_count: 1000 });
        }
        b
    }

    #[test]
    fn starts_on_keyframe() {
        let mut b = GopRingBuffer::new(5.0);
        b.push(Entry { payload: 0, time: 0.0, is_keyframe: false, byte_count: 10 });
        assert!(b.is_empty());
        b.push(Entry { payload: 1, time: 0.1, is_keyframe: true, byte_count: 10 });
        assert_eq!(b.len(), 1);
    }

    #[test]
    fn retains_at_least_retention_and_at_most_one_extra_gop() {
        let b = filled(60.0, 30.0);
        let span = b.last().unwrap().time - b.first_time().unwrap();
        assert!(span >= 30.0 - 1.0 / 30.0);
        assert!(span <= 31.0 + 1e-9);
        assert!(b.get(0).unwrap().is_keyframe);
        assert_eq!(b.total_bytes(), b.len() * 1000);
    }

    #[test]
    fn start_index_picks_keyframe_at_or_before_window() {
        let b = filled(20.0, 30.0);
        let i = b.start_index(105.5).unwrap();
        assert!(b.get(i).unwrap().is_keyframe);
        assert!((b.get(i).unwrap().time - 105.0).abs() < 1e-9);
        assert_eq!(b.start_index(50.0), Some(0));
    }

    #[test]
    fn clock_going_backwards_resets() {
        let mut b = filled(3.0, 30.0);
        b.push(Entry { payload: 0, time: 1.0, is_keyframe: true, byte_count: 5 });
        assert_eq!(b.len(), 1);
        assert_eq!(b.total_bytes(), 5);
    }
}
