import AVFoundation
import CoreMedia
import Foundation

public enum ClipWriterError: LocalizedError {
    case cannotAddInput
    case writerFailed(Error?)
    case audioBufferCreationFailed(OSStatus)

    public var errorDescription: String? {
        switch self {
        case .cannotAddInput: "The clip file could not be configured."
        case .writerFailed(let error): "Writing the clip failed: \(error?.localizedDescription ?? "unknown error")."
        case .audioBufferCreationFailed(let status): "Preparing clip audio failed (OSStatus \(status))."
        }
    }
}

/// Writes a `ClipSnapshot` to an MP4: video is passed through untouched, audio is mixed and encoded to AAC.
public enum ClipWriter {
    public static let audioBitrate = 160_000

    public static func write(_ snapshot: ClipSnapshot, to url: URL) async throws {
        let partial = url.deletingLastPathComponent()
            .appendingPathComponent(".\(url.lastPathComponent).partial")
        try? FileManager.default.removeItem(at: partial)
        do {
            try await writeFile(snapshot, to: partial)
            if FileManager.default.fileExists(atPath: url.path) {
                try FileManager.default.removeItem(at: url)
            }
            try FileManager.default.moveItem(at: partial, to: url)
        } catch {
            try? FileManager.default.removeItem(at: partial)
            throw error
        }
    }

    private static func writeFile(_ snapshot: ClipSnapshot, to url: URL) async throws {
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = true

        let videoInput = AVAssetWriterInput(mediaType: .video, outputSettings: nil, sourceFormatHint: snapshot.videoFormat)
        videoInput.expectsMediaDataInRealTime = false
        guard writer.canAdd(videoInput) else { throw ClipWriterError.cannotAddInput }
        writer.add(videoInput)

        var audioInput: AVAssetWriterInput?
        var audioSamples: [CMSampleBuffer] = []
        if !snapshot.audioSources.isEmpty {
            let pcm = AudioMixer.mix(
                sources: snapshot.audioSources,
                from: snapshot.start.seconds,
                to: snapshot.end.seconds
            )
            let format = try makeLPCMFormat()
            audioSamples = try makeAudioSampleBuffers(pcm, start: snapshot.start, format: format)
            let input = AVAssetWriterInput(
                mediaType: .audio,
                outputSettings: [
                    AVFormatIDKey: kAudioFormatMPEG4AAC,
                    AVSampleRateKey: AudioFormat.sampleRate,
                    AVNumberOfChannelsKey: AudioFormat.channels,
                    AVEncoderBitRateKey: audioBitrate,
                ],
                sourceFormatHint: format
            )
            input.expectsMediaDataInRealTime = false
            guard writer.canAdd(input) else { throw ClipWriterError.cannotAddInput }
            writer.add(input)
            audioInput = input
        }

        guard writer.startWriting() else { throw ClipWriterError.writerFailed(writer.error) }
        writer.startSession(atSourceTime: snapshot.start)

        // Inputs are fed concurrently; AVAssetWriter stalls if one input runs far ahead of the other.
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await feed(videoInput, samples: snapshot.videoSamples, writer: writer, label: "video") }
            if let audioInput {
                let samples = audioSamples
                group.addTask { await feed(audioInput, samples: samples, writer: writer, label: "audio") }
            }
        }

        guard writer.status == .writing else {
            writer.cancelWriting()
            throw ClipWriterError.writerFailed(writer.error)
        }
        writer.endSession(atSourceTime: snapshot.end)
        await writer.finishWriting()
        guard writer.status == .completed else { throw ClipWriterError.writerFailed(writer.error) }
    }

    private static func feed(
        _ input: AVAssetWriterInput,
        samples: [CMSampleBuffer],
        writer: AVAssetWriter,
        label: String
    ) async {
        let queue = DispatchQueue(label: "recordify.writer.\(label)")
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let feeder = Feeder(input: input, samples: samples, writer: writer, continuation: continuation)
            input.requestMediaDataWhenReady(on: queue) { feeder.pump() }
        }
    }

    /// Mutable feed state, only touched on the input's serial request queue.
    private final class Feeder: @unchecked Sendable {
        let input: AVAssetWriterInput
        let samples: [CMSampleBuffer]
        let writer: AVAssetWriter
        let continuation: CheckedContinuation<Void, Never>
        var index = 0
        var finished = false

        init(input: AVAssetWriterInput, samples: [CMSampleBuffer], writer: AVAssetWriter,
             continuation: CheckedContinuation<Void, Never>) {
            self.input = input
            self.samples = samples
            self.writer = writer
            self.continuation = continuation
        }

        func pump() {
            guard !finished else { return }
            while input.isReadyForMoreMediaData {
                if index >= samples.count || writer.status != .writing || !input.append(samples[index]) {
                    finished = true
                    input.markAsFinished()
                    continuation.resume()
                    return
                }
                index += 1
            }
        }
    }

    static func makeLPCMFormat() throws -> CMAudioFormatDescription {
        var asbd = AudioStreamBasicDescription(
            mSampleRate: AudioFormat.sampleRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: UInt32(AudioFormat.channels * 4),
            mFramesPerPacket: 1,
            mBytesPerFrame: UInt32(AudioFormat.channels * 4),
            mChannelsPerFrame: UInt32(AudioFormat.channels),
            mBitsPerChannel: 32,
            mReserved: 0
        )
        var format: CMAudioFormatDescription?
        let status = CMAudioFormatDescriptionCreate(
            allocator: nil, asbd: &asbd, layoutSize: 0, layout: nil,
            magicCookieSize: 0, magicCookie: nil, extensions: nil, formatDescriptionOut: &format
        )
        guard status == noErr, let format else { throw ClipWriterError.audioBufferCreationFailed(status) }
        return format
    }

    static func makeAudioSampleBuffers(
        _ pcm: [Float],
        start: CMTime,
        format: CMAudioFormatDescription,
        framesPerBuffer: Int = 4800
    ) throws -> [CMSampleBuffer] {
        let channels = AudioFormat.channels
        let totalFrames = pcm.count / channels
        var buffers: [CMSampleBuffer] = []
        var frame = 0
        while frame < totalFrames {
            let count = min(framesPerBuffer, totalFrames - frame)
            let byteCount = count * channels * MemoryLayout<Float>.size

            var block: CMBlockBuffer?
            var status = CMBlockBufferCreateWithMemoryBlock(
                allocator: nil, memoryBlock: nil, blockLength: byteCount, blockAllocator: nil,
                customBlockSource: nil, offsetToData: 0, dataLength: byteCount,
                flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block
            )
            guard status == noErr, let block else { throw ClipWriterError.audioBufferCreationFailed(status) }
            status = pcm.withUnsafeBytes { raw in
                CMBlockBufferReplaceDataBytes(
                    with: raw.baseAddress! + frame * channels * MemoryLayout<Float>.size,
                    blockBuffer: block, offsetIntoDestination: 0, dataLength: byteCount
                )
            }
            guard status == noErr else { throw ClipWriterError.audioBufferCreationFailed(status) }

            let pts = start + CMTime(value: CMTimeValue(frame), timescale: CMTimeScale(AudioFormat.sampleRate))
            var sample: CMSampleBuffer?
            status = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                allocator: nil, dataBuffer: block, formatDescription: format,
                sampleCount: count, presentationTimeStamp: pts,
                packetDescriptions: nil, sampleBufferOut: &sample
            )
            guard status == noErr, let sample else { throw ClipWriterError.audioBufferCreationFailed(status) }
            buffers.append(sample)
            frame += count
        }
        return buffers
    }
}
