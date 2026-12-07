import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

public enum VideoEncoderError: LocalizedError {
    case sessionCreationFailed(OSStatus)

    public var errorDescription: String? {
        switch self {
        case .sessionCreationFailed(let status):
            "Could not create a hardware video encoder (OSStatus \(status))."
        }
    }
}

/// Real-time hardware encoder. Not thread-safe: call `encode` and `finish` from one serial queue.
public final class VideoEncoder {
    public let width: Int
    public let height: Int
    public let bitrate: Int

    private var session: VTCompressionSession?
    private let output: (CMSampleBuffer) -> Void

    public init(
        width: Int,
        height: Int,
        framesPerSecond: Int,
        bitrate: Int,
        codec: VideoCodec,
        output: @escaping (CMSampleBuffer) -> Void
    ) throws {
        self.width = width
        self.height = height
        self.bitrate = bitrate
        self.output = output

        let spec: [CFString: Any] = [
            kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: true,
        ]
        var created: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: nil,
            width: Int32(width),
            height: Int32(height),
            codecType: codec.codecType,
            encoderSpecification: spec as CFDictionary,
            imageBufferAttributes: nil,
            compressedDataAllocator: nil,
            outputCallback: nil,
            refcon: nil,
            compressionSessionOut: &created
        )
        guard status == noErr, let created else {
            throw VideoEncoderError.sessionCreationFailed(status)
        }

        func set(_ key: CFString, _ value: CFTypeRef) {
            VTSessionSetProperty(created, key: key, value: value)
        }
        set(kVTCompressionPropertyKey_RealTime, kCFBooleanTrue)
        set(kVTCompressionPropertyKey_ProfileLevel, codec.profileLevel)
        // No B-frames: decode order equals presentation order, so any keyframe is a clean cut point.
        set(kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse)
        set(kVTCompressionPropertyKey_AverageBitRate, bitrate as CFNumber)
        set(kVTCompressionPropertyKey_DataRateLimits, [bitrate * 2 / 8, 1] as CFArray)
        set(kVTCompressionPropertyKey_ExpectedFrameRate, framesPerSecond as CFNumber)
        set(kVTCompressionPropertyKey_MaxKeyFrameInterval, framesPerSecond as CFNumber)
        set(kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, 1 as CFNumber)
        set(kVTCompressionPropertyKey_ColorPrimaries, kCMFormatDescriptionColorPrimaries_ITU_R_709_2)
        set(kVTCompressionPropertyKey_TransferFunction, kCMFormatDescriptionTransferFunction_ITU_R_709_2)
        set(kVTCompressionPropertyKey_YCbCrMatrix, kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2)
        VTCompressionSessionPrepareToEncodeFrames(created)
        session = created
    }

    deinit {
        if let session { VTCompressionSessionInvalidate(session) }
    }

    public var isHardwareAccelerated: Bool {
        guard let session else { return false }
        var value: CFBoolean?
        let status = withUnsafeMutablePointer(to: &value) { ptr in
            VTSessionCopyProperty(
                session,
                key: kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
                allocator: nil,
                valueOut: ptr
            )
        }
        return status == noErr && value == kCFBooleanTrue
    }

    /// Returns the encode status; `kVTInvalidSessionErr` means the encoder must be recreated.
    @discardableResult
    public func encode(_ pixelBuffer: CVPixelBuffer, presentationTime: CMTime, duration: CMTime) -> OSStatus {
        guard let session else { return kVTInvalidSessionErr }
        let output = self.output
        return VTCompressionSessionEncodeFrame(
            session,
            imageBuffer: pixelBuffer,
            presentationTimeStamp: presentationTime,
            duration: duration,
            frameProperties: nil,
            infoFlagsOut: nil
        ) { status, flags, sampleBuffer in
            guard status == noErr, !flags.contains(.frameDropped), let sampleBuffer else { return }
            output(sampleBuffer)
        }
    }

    /// Emits every pending frame, then tears the session down.
    public func finish() {
        guard let session else { return }
        VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
        VTCompressionSessionInvalidate(session)
        self.session = nil
    }
}
