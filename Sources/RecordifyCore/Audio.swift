import AVFoundation
import CoreMedia
import Foundation

public enum AudioFormat {
    public static let sampleRate = 48_000.0
    public static let channels = 2
}

/// A run of 48 kHz interleaved stereo Float32 samples, stamped with the host-clock time of its first frame.
public struct PCMChunk: Sendable {
    public let start: Double
    public let samples: [Float]

    public init(start: Double, samples: [Float]) {
        self.start = start
        self.samples = samples
    }

    public var frameCount: Int { samples.count / AudioFormat.channels }
    public var end: Double { start + Double(frameCount) / AudioFormat.sampleRate }
    public var byteCount: Int { samples.count * MemoryLayout<Float>.size }
}

/// Time-ordered audio chunks for one source, trimmed to a retention window.
public struct AudioChunkStore {
    public private(set) var chunks: [PCMChunk] = []
    public private(set) var totalBytes = 0

    public init() {}

    public var lastEnd: Double? { chunks.last?.end }

    public mutating func append(_ chunk: PCMChunk) {
        if let last = chunks.last, chunk.start < last.start - 1 {
            removeAll()
        }
        chunks.append(chunk)
        totalBytes += chunk.byteCount
    }

    public mutating func trim(before cutoff: Double) {
        var cut = 0
        while cut < chunks.count, chunks[cut].end < cutoff { cut += 1 }
        guard cut > 0 else { return }
        for chunk in chunks[..<cut] { totalBytes -= chunk.byteCount }
        chunks.removeFirst(cut)
    }

    public mutating func removeAll() {
        chunks.removeAll(keepingCapacity: true)
        totalBytes = 0
    }
}

public enum AudioMixer {
    /// Mixes several sources onto one timeline from `start` to `end` (seconds on the capture clock).
    ///
    /// Each chunk is placed by its timestamp. A chunk whose timestamp lands within `jitterTolerance`
    /// frames of where the previous chunk ended is butted against it instead, so timestamp jitter
    /// doesn't produce clicks. Real gaps stay silent.
    public static func mix(
        sources: [[PCMChunk]],
        from start: Double,
        to end: Double,
        jitterTolerance: Int = 480
    ) -> [Float] {
        let channels = AudioFormat.channels
        let totalFrames = max(0, Int(((end - start) * AudioFormat.sampleRate).rounded()))
        var output = [Float](repeating: 0, count: totalFrames * channels)
        guard totalFrames > 0 else { return output }

        output.withUnsafeMutableBufferPointer { out in
            for chunks in sources {
                var cursor: Int?
                for chunk in chunks {
                    var position = Int(((chunk.start - start) * AudioFormat.sampleRate).rounded())
                    if let cursor, abs(position - cursor) <= jitterTolerance { position = cursor }
                    let frames = chunk.frameCount
                    cursor = position + frames
                    let first = max(0, position)
                    let last = min(totalFrames, position + frames)
                    guard first < last else { continue }
                    chunk.samples.withUnsafeBufferPointer { src in
                        for frame in first..<last {
                            let s = (frame - position) * channels
                            let d = frame * channels
                            for c in 0..<channels { out[d + c] += src[s + c] }
                        }
                    }
                }
            }
            if sources.count > 1 {
                for i in out.indices { out[i] = min(1, max(-1, out[i])) }
            }
        }
        return output
    }
}

/// Converts ScreenCaptureKit audio sample buffers (any rate, layout, or channel count) to `PCMChunk`s.
/// Not thread-safe: use one instance per source, on that source's queue.
public final class AudioSampleConverter {
    private var converter: AVAudioConverter?
    private var converterInput: AVAudioFormat?

    public init() {}

    public func chunk(from sampleBuffer: CMSampleBuffer) -> PCMChunk? {
        guard sampleBuffer.isValid,
              sampleBuffer.numSamples > 0,
              let description = sampleBuffer.formatDescription?.audioStreamBasicDescription
        else { return nil }
        var asbd = description
        guard let format = AVAudioFormat(streamDescription: &asbd) else { return nil }
        let start = sampleBuffer.presentationTimeStamp.seconds
        guard start.isFinite else { return nil }

        var result: PCMChunk?
        try? sampleBuffer.withAudioBufferList { bufferList, _ in
            guard let input = AVAudioPCMBuffer(pcmFormat: format, bufferListNoCopy: bufferList.unsafePointer)
            else { return }
            result = self.process(input, start: start)
        }
        return result
    }

    func process(_ input: AVAudioPCMBuffer, start: Double) -> PCMChunk? {
        let format = input.format
        let ready: AVAudioPCMBuffer
        if format.commonFormat == .pcmFormatFloat32, !format.isInterleaved, format.sampleRate == AudioFormat.sampleRate {
            ready = input
        } else {
            guard let converted = convert(input) else { return nil }
            ready = converted
        }
        return Self.interleaveToStereo(ready, start: start)
    }

    private func convert(_ input: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        let inputFormat = input.format
        guard let target = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: AudioFormat.sampleRate,
            channels: inputFormat.channelCount,
            interleaved: false
        ) else { return nil }

        if converter == nil || converterInput != inputFormat {
            converter = AVAudioConverter(from: inputFormat, to: target)
            converterInput = inputFormat
        }
        guard let converter else { return nil }

        let ratio = AudioFormat.sampleRate / inputFormat.sampleRate
        let capacity = AVAudioFrameCount(Double(input.frameLength) * ratio) + 64
        guard let output = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return nil }

        var consumed = false
        var error: NSError?
        let status = converter.convert(to: output, error: &error) { _, inputStatus in
            if consumed {
                inputStatus.pointee = .noDataNow
                return nil
            }
            consumed = true
            inputStatus.pointee = .haveData
            return input
        }
        guard status != .error, output.frameLength > 0 else { return nil }
        return output
    }

    static func interleaveToStereo(_ buffer: AVAudioPCMBuffer, start: Double) -> PCMChunk? {
        guard let channelData = buffer.floatChannelData else { return nil }
        let frames = Int(buffer.frameLength)
        let channelCount = Int(buffer.format.channelCount)
        guard frames > 0, channelCount > 0 else { return nil }
        let left = channelData[0]
        let right = channelCount > 1 ? channelData[1] : channelData[0]
        var samples = [Float](repeating: 0, count: frames * 2)
        samples.withUnsafeMutableBufferPointer { out in
            for i in 0..<frames {
                out[i * 2] = left[i]
                out[i * 2 + 1] = right[i]
            }
        }
        return PCMChunk(start: start, samples: samples)
    }
}
