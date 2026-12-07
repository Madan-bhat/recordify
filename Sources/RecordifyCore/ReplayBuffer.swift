import CoreMedia
import Foundation

public enum AudioSource: CaseIterable, Sendable {
    case system
    case microphone
}

public struct BufferStats: Sendable, Equatable {
    public var bufferedSeconds: Double
    public var videoBytes: Int
    public var audioBytes: Int
    public var totalBytes: Int { videoBytes + audioBytes }

    public init(bufferedSeconds: Double, videoBytes: Int, audioBytes: Int) {
        self.bufferedSeconds = bufferedSeconds
        self.videoBytes = videoBytes
        self.audioBytes = audioBytes
    }
}

/// Everything needed to write one clip, taken from the buffer without copying sample data.
public struct ClipSnapshot {
    public let videoSamples: [CMSampleBuffer]
    public let videoFormat: CMFormatDescription
    public let start: CMTime
    public let end: CMTime
    public let audioSources: [[PCMChunk]]
    public let videoBytes: Int

    public var duration: Double { (end - start).seconds }

    public var estimatedFileBytes: Int {
        let audio = audioSources.isEmpty ? 0 : Int(duration * Double(ClipWriter.audioBitrate) / 8)
        return videoBytes + audio
    }
}

/// Thread-safe rolling buffer of compressed video and PCM audio.
public final class ReplayBuffer: @unchecked Sendable {
    private let lock = NSLock()
    private var video: GOPRingBuffer<CMSampleBuffer>
    private var audio: [AudioSource: AudioChunkStore] = [:]
    private var frameDuration: Double = 1.0 / 60

    public init(retention: Double = 30) {
        video = GOPRingBuffer(retention: retention)
    }

    public func configure(retention: Double, framesPerSecond: Int) {
        lock.withLock {
            video.retention = retention
            frameDuration = 1.0 / Double(max(framesPerSecond, 1))
        }
    }

    public func reset() {
        lock.withLock {
            video.removeAll()
            audio.removeAll()
        }
    }

    public func appendVideo(_ sampleBuffer: CMSampleBuffer) {
        let time = sampleBuffer.presentationTimeStamp.seconds
        guard time.isFinite else { return }
        let entry = GOPRingBuffer<CMSampleBuffer>.Entry(
            payload: sampleBuffer,
            time: time,
            isKeyframe: Self.isKeyframe(sampleBuffer),
            byteCount: sampleBuffer.totalSampleSize
        )
        lock.withLock {
            video.append(entry)
            if entry.isKeyframe { trimAudio(latest: time) }
        }
    }

    public func appendAudio(_ chunk: PCMChunk, from source: AudioSource) {
        lock.withLock {
            audio[source, default: AudioChunkStore()].append(chunk)
            if audio[source]!.chunks.count % 50 == 0 { trimAudio(latest: chunk.end) }
        }
    }

    public func stats() -> BufferStats {
        lock.withLock {
            let audioBytes = audio.values.reduce(0) { $0 + $1.totalBytes }
            guard let first = video.firstTime, let last = video.lastTime else {
                return BufferStats(bufferedSeconds: 0, videoBytes: 0, audioBytes: audioBytes)
            }
            let latest = max(last + frameDuration, latestAudioEnd(near: last) ?? 0)
            let seconds = min(video.retention, max(0, latest - first))
            return BufferStats(bufferedSeconds: seconds, videoBytes: video.totalBytes, audioBytes: audioBytes)
        }
    }

    /// Captures the newest `duration` seconds. Cheap: it only retains existing sample buffers.
    ///
    /// Pass `now` (on the capture clock) while capture is running so a clip still ends at the
    /// moment of the request when the screen hasn't changed recently and no new frames arrived.
    public func snapshot(duration: Double, now: Double? = nil) -> ClipSnapshot? {
        lock.withLock {
            guard let lastEntry = video.entries.last,
                  let format = lastEntry.payload.formatDescription
            else { return nil }

            let videoEnd = lastEntry.time + frameDuration
            var end = max(videoEnd, latestAudioEnd(near: lastEntry.time) ?? videoEnd)
            if let now, now > end, now - end < duration { end = now }
            let windowStart = end - duration
            guard let index = video.startIndex(forWindowStart: windowStart) else { return nil }

            let key = video.entries[index]
            let keyPTS = key.payload.presentationTimeStamp
            let timescale = keyPTS.timescale
            // Frames between the keyframe and windowStart are written but edited out of the timeline.
            let start = key.time >= windowStart ? keyPTS : CMTime(seconds: windowStart, preferredTimescale: timescale)
            let startSeconds = start.seconds

            let entries = video.entries[index...]
            let sources: [[PCMChunk]] = AudioSource.allCases.compactMap { source in
                guard let store = audio[source] else { return nil }
                return store.chunks.filter { $0.end > startSeconds }
            }
            return ClipSnapshot(
                videoSamples: entries.map(\.payload),
                videoFormat: format,
                start: start,
                end: CMTime(seconds: end, preferredTimescale: timescale),
                audioSources: sources,
                videoBytes: entries.reduce(0) { $0 + $1.byteCount }
            )
        }
    }

    // MARK: - Private (call with lock held)

    private func trimAudio(latest: Double) {
        let cutoff = latest - video.retention - 1
        for source in audio.keys { audio[source]?.trim(before: cutoff) }
    }

    /// Latest audio end time, ignored when it is implausibly far from the video clock.
    private func latestAudioEnd(near videoTime: Double) -> Double? {
        let ends = audio.values.compactMap(\.lastEnd).filter { abs($0 - videoTime) < video.retention }
        return ends.max()
    }

    static func isKeyframe(_ sampleBuffer: CMSampleBuffer) -> Bool {
        guard let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false)
                as? [[CFString: Any]],
              let first = attachments.first
        else { return true }
        return !(first[kCMSampleAttachmentKey_NotSync] as? Bool ?? false)
    }
}
