import CoreGraphics
import CoreMedia
import VideoToolbox

public enum VideoCodec: String, CaseIterable, Codable, Sendable, Identifiable {
    case h264
    case hevc

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .h264: "H.264 (most compatible)"
        case .hevc: "HEVC (smaller files)"
        }
    }

    var codecType: CMVideoCodecType {
        switch self {
        case .h264: kCMVideoCodecType_H264
        case .hevc: kCMVideoCodecType_HEVC
        }
    }

    var profileLevel: CFString {
        switch self {
        case .h264: kVTProfileLevel_H264_High_AutoLevel
        case .hevc: kVTProfileLevel_HEVC_Main_AutoLevel
        }
    }

    /// Largest frame width the encoder is asked to handle. H.264 hardware encoders top out at 4096.
    var maxWidth: Int {
        switch self {
        case .h264: 4096
        case .hevc: 8192
        }
    }
}

public enum VideoQuality: String, CaseIterable, Codable, Sendable, Identifiable {
    case low
    case medium
    case high

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .low: "Low"
        case .medium: "Medium"
        case .high: "High"
        }
    }

    /// Average bits per pixel per frame, tuned for H.264. HEVC gets roughly a third less.
    var bitsPerPixel: Double {
        switch self {
        case .low: 0.05
        case .medium: 0.08
        case .high: 0.12
        }
    }
}

public struct CaptureSettings: Equatable, Sendable {
    public var bufferSeconds: Double
    public var framesPerSecond: Int
    /// Output height cap in pixels; `nil` captures at the source's native pixel size.
    public var maxHeight: Int?
    public var codec: VideoCodec
    public var quality: VideoQuality
    public var captureSystemAudio: Bool
    public var captureMicrophone: Bool
    public var showsCursor: Bool

    public init(
        bufferSeconds: Double = 30,
        framesPerSecond: Int = 60,
        maxHeight: Int? = 1080,
        codec: VideoCodec = .h264,
        quality: VideoQuality = .medium,
        captureSystemAudio: Bool = true,
        captureMicrophone: Bool = false,
        showsCursor: Bool = true
    ) {
        self.bufferSeconds = bufferSeconds
        self.framesPerSecond = framesPerSecond
        self.maxHeight = maxHeight
        self.codec = codec
        self.quality = quality
        self.captureSystemAudio = captureSystemAudio
        self.captureMicrophone = captureMicrophone
        self.showsCursor = showsCursor
    }

    public func bitrate(width: Int, height: Int) -> Int {
        var bps = Double(width * height * framesPerSecond) * quality.bitsPerPixel
        if codec == .hevc { bps *= 0.65 }
        return Int(min(max(bps, 2_000_000), 50_000_000))
    }

    /// Scales a native pixel size down to the configured height cap, keeping aspect ratio and even dimensions.
    public func outputSize(nativeWidth: Double, nativeHeight: Double) -> (width: Int, height: Int) {
        guard nativeWidth > 0, nativeHeight > 0 else { return (1920, 1080) }
        var scale = 1.0
        if let maxHeight, nativeHeight > Double(maxHeight) {
            scale = Double(maxHeight) / nativeHeight
        }
        if nativeWidth * scale > Double(codec.maxWidth) {
            scale = Double(codec.maxWidth) / nativeWidth
        }
        func even(_ v: Double) -> Int { max(2, Int(v.rounded(.down)) & ~1) }
        return (even(nativeWidth * scale), even(nativeHeight * scale))
    }
}
