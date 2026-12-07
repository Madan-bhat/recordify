import Testing
@testable import RecordifyCore

struct GOPRingBufferTests {
    /// 30 fps frames with a keyframe every second, starting at t=100.
    func filled(seconds: Double, retention: Double) -> GOPRingBuffer<Int> {
        var buffer = GOPRingBuffer<Int>(retention: retention)
        let frames = Int(seconds * 30)
        for i in 0..<frames {
            buffer.append(.init(payload: i, time: 100 + Double(i) / 30, isKeyframe: i % 30 == 0, byteCount: 1000))
        }
        return buffer
    }

    @Test func startsOnKeyframeAndDropsLeadingDeltaFrames() {
        var buffer = GOPRingBuffer<Int>(retention: 5)
        buffer.append(.init(payload: 0, time: 0, isKeyframe: false, byteCount: 10))
        #expect(buffer.isEmpty)
        buffer.append(.init(payload: 1, time: 0.1, isKeyframe: true, byteCount: 10))
        #expect(buffer.entries.count == 1)
    }

    @Test func retainsAtLeastRetentionAndAtMostOneExtraGOP() {
        let buffer = filled(seconds: 60, retention: 30)
        let span = buffer.lastTime! - buffer.firstTime!
        #expect(span >= 30 - 1.0 / 30)
        #expect(span <= 31 + 1e-9)
        #expect(buffer.entries.first!.isKeyframe)
        #expect(buffer.totalBytes == buffer.entries.count * 1000)
    }

    @Test func startIndexPicksKeyframeAtOrBeforeWindowStart() {
        let buffer = filled(seconds: 20, retention: 30)
        let index = buffer.startIndex(forWindowStart: 105.5)!
        #expect(buffer.entries[index].isKeyframe)
        #expect(buffer.entries[index].time == 105)
        // Window earlier than anything buffered: start from the first keyframe.
        #expect(buffer.startIndex(forWindowStart: 50) == 0)
    }

    @Test func clockGoingBackwardsResets() {
        var buffer = filled(seconds: 3, retention: 30)
        buffer.append(.init(payload: -1, time: 1, isKeyframe: true, byteCount: 5))
        #expect(buffer.entries.count == 1)
        #expect(buffer.totalBytes == 5)
    }
}

struct AudioMixerTests {
    func tone(_ value: Float, start: Double, frames: Int) -> PCMChunk {
        PCMChunk(start: start, samples: [Float](repeating: value, count: frames * 2))
    }

    @Test func placesChunksByTimestampAndLeavesGapsSilent() {
        let chunks = [tone(0.5, start: 10, frames: 4800), tone(0.5, start: 10.5, frames: 4800)]
        let out = AudioMixer.mix(sources: [chunks], from: 10, to: 11)
        #expect(out.count == 48_000 * 2)
        #expect(out[0] == 0.5)
        #expect(out[4799 * 2] == 0.5)
        #expect(out[4800 * 2] == 0) // gap between 10.1s and 10.5s
        #expect(out[24_000 * 2] == 0.5)
    }

    @Test func absorbsTimestampJitterWithoutOverlap() {
        // Second chunk is stamped 2 frames early; it should be butted against the first, not summed.
        let a = tone(0.25, start: 0, frames: 1024)
        let b = tone(0.25, start: 1022.0 / 48_000, frames: 1024)
        let out = AudioMixer.mix(sources: [[a, b]], from: 0, to: 2048.0 / 48_000)
        #expect(out.allSatisfy { $0 == 0.25 })
    }

    @Test func mixesTwoSourcesAndClamps() {
        let system = [tone(0.8, start: 0, frames: 480)]
        let mic = [tone(0.8, start: 0, frames: 480)]
        let out = AudioMixer.mix(sources: [system, mic], from: 0, to: 0.01)
        #expect(out.allSatisfy { $0 == 1 })
    }

    @Test func trimsChunksBeforeWindow() {
        let chunk = tone(0.5, start: 9, frames: 96_000) // 9s..11s
        let out = AudioMixer.mix(sources: [[chunk]], from: 10, to: 10.5)
        #expect(out.count == 24_000 * 2)
        #expect(out.allSatisfy { $0 == 0.5 })
    }
}

struct CaptureSettingsTests {
    @Test func outputSizeCapsHeightAndStaysEven() {
        let s = CaptureSettings(maxHeight: 1080)
        let size = s.outputSize(nativeWidth: 2940, nativeHeight: 1912)
        #expect(size.height == 1080)
        #expect(size.width % 2 == 0)
        #expect(abs(Double(size.width) / Double(size.height) - 2940.0 / 1912.0) < 0.01)
    }

    @Test func h264WidthIsLimited() {
        let s = CaptureSettings(maxHeight: nil, codec: .h264)
        #expect(s.outputSize(nativeWidth: 6016, nativeHeight: 3384).width <= 4096)
    }
}
