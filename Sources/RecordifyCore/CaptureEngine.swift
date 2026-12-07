import AVFoundation
import CoreMedia
import Foundation
import OSLog
import ScreenCaptureKit
import VideoToolbox

public enum CaptureEvent: Sendable {
    /// The stream stopped on its own. `error` is nil only for a clean stop.
    case stopped(error: Error?)
    /// The captured window closed or was hidden (macOS 15.2+).
    case sourceInactive
    case sourceActive
}

public struct ActiveCaptureInfo: Sendable, Equatable {
    public let width: Int
    public let height: Int
    public let bitrate: Int
    public let hardwareEncoder: Bool
}

/// Owns the ScreenCaptureKit stream, the encoder, and the replay buffer.
/// `start` and `stop` must be called from the main actor; sample callbacks run on private queues.
public final class CaptureEngine: NSObject, @unchecked Sendable {
    public let buffer = ReplayBuffer()
    public var onEvent: (@MainActor (CaptureEvent) -> Void)?

    private let log = Logger(subsystem: "dev.recordify.Recordify", category: "capture")
    private let videoQueue = DispatchQueue(label: "recordify.capture.video", qos: .userInteractive)
    private let audioQueue = DispatchQueue(label: "recordify.capture.audio", qos: .userInitiated)
    private let micQueue = DispatchQueue(label: "recordify.capture.mic", qos: .userInitiated)

    private var stream: SCStream?
    private var settings = CaptureSettings()

    // Touched only on videoQueue.
    private var encoder: VideoEncoder?
    private var encoderFactory: (() throws -> VideoEncoder)?

    // Touched only on their own queues.
    private let systemAudio = AudioSampleConverter()
    private let microphone = AudioSampleConverter()

    public override init() {}

    public var isRunning: Bool { stream != nil }

    @MainActor
    public func start(filter: SCContentFilter, settings: CaptureSettings) async throws -> ActiveCaptureInfo {
        await stop()
        self.settings = settings

        let scale = Double(filter.pointPixelScale)
        let size = settings.outputSize(
            nativeWidth: filter.contentRect.width * scale,
            nativeHeight: filter.contentRect.height * scale
        )
        let bitrate = settings.bitrate(width: size.width, height: size.height)

        let buffer = self.buffer
        buffer.reset()
        buffer.configure(retention: settings.bufferSeconds, framesPerSecond: settings.framesPerSecond)

        let factory = {
            try VideoEncoder(
                width: size.width, height: size.height,
                framesPerSecond: settings.framesPerSecond, bitrate: bitrate, codec: settings.codec
            ) { buffer.appendVideo($0) }
        }
        let encoder = try factory()
        let hardware = encoder.isHardwareAccelerated
        videoQueue.sync {
            self.encoder = encoder
            self.encoderFactory = factory
        }

        let config = SCStreamConfiguration()
        config.width = size.width
        config.height = size.height
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(settings.framesPerSecond))
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        config.colorMatrix = CGDisplayStream.yCbCrMatrix_ITU_R_709_2
        config.colorSpaceName = CGColorSpace.sRGB
        config.queueDepth = 5
        config.showsCursor = settings.showsCursor
        config.scalesToFit = true
        config.preservesAspectRatio = true
        config.capturesAudio = settings.captureSystemAudio
        config.sampleRate = Int(AudioFormat.sampleRate)
        config.channelCount = AudioFormat.channels
        config.excludesCurrentProcessAudio = true
        config.captureMicrophone = settings.captureMicrophone
        config.streamName = "Recordify"

        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        do {
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: videoQueue)
            if settings.captureSystemAudio {
                try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: audioQueue)
            }
            if settings.captureMicrophone {
                try stream.addStreamOutput(self, type: .microphone, sampleHandlerQueue: micQueue)
            }
            try await stream.startCapture()
        } catch {
            videoQueue.sync { tearDownEncoder() }
            throw error
        }
        self.stream = stream
        log.info("Capture started \(size.width)x\(size.height) @\(settings.framesPerSecond)fps \(bitrate)bps hw=\(hardware)")
        return ActiveCaptureInfo(width: size.width, height: size.height, bitrate: bitrate, hardwareEncoder: hardware)
    }

    /// Stops capture and flushes the encoder. Buffered footage stays available for saving.
    @MainActor
    public func stop() async {
        guard let stream else { return }
        self.stream = nil
        do {
            try await stream.stopCapture()
        } catch {
            log.error("stopCapture failed: \(error.localizedDescription)")
        }
        videoQueue.sync { tearDownEncoder() }
    }

    /// ScreenCaptureKit stamps samples on the host clock (verified by `recordify-selftest`).
    public func snapshot() -> ClipSnapshot? {
        let now = isRunning ? CMClockGetTime(CMClockGetHostTimeClock()).seconds : nil
        return buffer.snapshot(duration: settings.bufferSeconds, now: now)
    }

    private func tearDownEncoder() {
        encoder?.finish()
        encoder = nil
        encoderFactory = nil
    }

    private func handleVideo(_ sampleBuffer: CMSampleBuffer) {
        guard let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false)
                as? [[SCStreamFrameInfo: Any]],
              let rawStatus = attachments.first?[.status] as? Int,
              let status = SCFrameStatus(rawValue: rawStatus),
              status == .complete || status == .started,
              let pixelBuffer = sampleBuffer.imageBuffer,
              let encoder
        else { return }

        let result = encoder.encode(
            pixelBuffer,
            presentationTime: sampleBuffer.presentationTimeStamp,
            duration: sampleBuffer.duration
        )
        if result == kVTInvalidSessionErr {
            // The hardware encoder can be torn down underneath us (for example around sleep); rebuild it.
            log.error("Encoder session invalidated; recreating")
            encoder.finish()
            buffer.reset()
            self.encoder = try? encoderFactory?()
        }
    }
}

extension CaptureEngine: SCStreamOutput {
    public func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard sampleBuffer.isValid else { return }
        switch type {
        case .screen:
            handleVideo(sampleBuffer)
        case .audio:
            if let chunk = systemAudio.chunk(from: sampleBuffer) { buffer.appendAudio(chunk, from: .system) }
        case .microphone:
            if let chunk = microphone.chunk(from: sampleBuffer) { buffer.appendAudio(chunk, from: .microphone) }
        @unknown default:
            break
        }
    }
}

extension CaptureEngine: SCStreamDelegate {
    public func stream(_ stream: SCStream, didStopWithError error: Error) {
        log.error("Stream stopped: \(error.localizedDescription)")
        Task { @MainActor in
            guard self.stream === stream else { return }
            self.stream = nil
            self.videoQueue.sync { self.tearDownEncoder() }
            self.onEvent?(.stopped(error: error))
        }
    }

    public func streamDidBecomeInactive(_ stream: SCStream) {
        Task { @MainActor in self.onEvent?(.sourceInactive) }
    }

    public func streamDidBecomeActive(_ stream: SCStream) {
        Task { @MainActor in self.onEvent?(.sourceActive) }
    }
}
