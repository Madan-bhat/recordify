import AVFoundation
import CoreMedia
import CoreVideo
import Foundation
import Testing
@testable import RecordifyCore

/// Exercises encoder -> replay buffer -> clip writer with synthetic frames (no screen permission needed).
struct PipelineTests {
    func makePixelBuffer(width: Int, height: Int, luma: UInt8) -> CVPixelBuffer {
        var buffer: CVPixelBuffer?
        let attrs: [CFString: Any] = [kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary]
        CVPixelBufferCreate(nil, width, height, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, attrs as CFDictionary, &buffer)
        let pb = buffer!
        CVPixelBufferLockBaseAddress(pb, [])
        for plane in 0..<2 {
            let base = CVPixelBufferGetBaseAddressOfPlane(pb, plane)!
            let bytes = CVPixelBufferGetBytesPerRowOfPlane(pb, plane) * CVPixelBufferGetHeightOfPlane(pb, plane)
            memset(base, Int32(plane == 0 ? luma : 128), bytes)
        }
        CVPixelBufferUnlockBaseAddress(pb, [])
        return pb
    }

    /// CI virtual machines may not expose a hardware encoder.
    static let hasHardwareEncoder: Bool = {
        guard let encoder = try? VideoEncoder(width: 640, height: 360, framesPerSecond: 30, bitrate: 2_000_000, codec: .h264, output: { _ in })
        else { return false }
        return encoder.isHardwareAccelerated
    }()

    @Test(.enabled(if: hasHardwareEncoder, "Requires a hardware video encoder"), arguments: [VideoCodec.h264, .hevc])
    func encodesBuffersAndWritesTrimmedClip(codec: VideoCodec) async throws {
        let fps = 30
        let retention = 3.0
        let buffer = ReplayBuffer()
        buffer.configure(retention: retention, framesPerSecond: fps)
        let encoder = try VideoEncoder(width: 640, height: 360, framesPerSecond: fps, bitrate: 2_000_000, codec: codec) {
            buffer.appendVideo($0)
        }
        #expect(encoder.isHardwareAccelerated)

        // 6 seconds of video and audio on a host-like clock starting at t=1000s.
        let base = 1000.0
        for i in 0..<(6 * fps) {
            let pts = CMTime(seconds: base + Double(i) / Double(fps), preferredTimescale: 1_000_000_000)
            encoder.encode(makePixelBuffer(width: 640, height: 360, luma: UInt8(16 + i % 200)),
                           presentationTime: pts, duration: CMTime(value: 1, timescale: CMTimeScale(fps)))
        }
        encoder.finish()
        for i in 0..<60 { // 100 ms chunks
            buffer.appendAudio(PCMChunk(start: base + Double(i) * 0.1, samples: [Float](repeating: 0.1, count: 9600)), from: .system)
        }

        let stats = buffer.stats()
        #expect(stats.bufferedSeconds <= retention + 0.01)
        #expect(stats.bufferedSeconds >= retention - 0.1)

        let snapshot = try #require(buffer.snapshot(duration: retention))
        #expect(abs(snapshot.duration - retention) < 0.05)
        #expect(ReplayBuffer.isKeyframe(snapshot.videoSamples[0]))

        let url = FileManager.default.temporaryDirectory.appendingPathComponent("recordify-test-\(codec.rawValue).mp4")
        try await ClipWriter.write(snapshot, to: url)
        defer { try? FileManager.default.removeItem(at: url) }

        let asset = AVURLAsset(url: url)
        let duration = try await asset.load(.duration).seconds
        #expect(abs(duration - retention) < 0.1)
        #expect(try await asset.loadTracks(withMediaType: .video).count == 1)
        #expect(try await asset.loadTracks(withMediaType: .audio).count == 1)

        // The file must actually decode from its first frame.
        let generator = AVAssetImageGenerator(asset: asset)
        generator.requestedTimeToleranceBefore = .zero
        generator.requestedTimeToleranceAfter = .zero
        _ = try await generator.image(at: .zero)
        _ = try await generator.image(at: CMTime(seconds: retention - 0.2, preferredTimescale: 600))
        #expect(!FileManager.default.fileExists(atPath: url.deletingLastPathComponent()
            .appendingPathComponent(".\(url.lastPathComponent).partial").path))
    }
}
