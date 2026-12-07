import Foundation
import RecordifyCore

enum ResolutionOption: String, CaseIterable, Codable, Identifiable {
    case p720, p1080, p1440, native

    var id: String { rawValue }

    var maxHeight: Int? {
        switch self {
        case .p720: 720
        case .p1080: 1080
        case .p1440: 1440
        case .native: nil
        }
    }

    var displayName: String {
        switch self {
        case .p720: "720p"
        case .p1080: "1080p"
        case .p1440: "1440p"
        case .native: "Native"
        }
    }
}

struct Preferences: Codable, Equatable {
    var source: CaptureSource?
    var bufferSeconds: Double = 30
    var resolution: ResolutionOption = .p1080
    var framesPerSecond: Int = 60
    var quality: VideoQuality = .medium
    var codec: VideoCodec = .h264
    var captureSystemAudio = true
    var captureMicrophone = false
    var showsCursor = true
    var hotKey: HotKey = .default
    var saveDirectoryPath: String = Preferences.defaultSaveDirectory.path
    var startCaptureAtLaunch = false
    var playSoundOnSave = true

    static let defaultSaveDirectory = FileManager.default.urls(for: .moviesDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("Recordify", isDirectory: true)

    var saveDirectory: URL { URL(fileURLWithPath: saveDirectoryPath, isDirectory: true) }

    var captureSettings: CaptureSettings {
        CaptureSettings(
            bufferSeconds: bufferSeconds,
            framesPerSecond: framesPerSecond,
            maxHeight: resolution.maxHeight,
            codec: codec,
            quality: quality,
            captureSystemAudio: captureSystemAudio,
            captureMicrophone: captureMicrophone,
            showsCursor: showsCursor
        )
    }

    /// Changing any of these requires restarting the stream (and therefore the buffer).
    func needsCaptureRestart(comparedTo other: Preferences) -> Bool {
        source != other.source || captureSettings != other.captureSettings
    }

    private static let key = "preferences.v1"

    static func load() -> Preferences {
        guard let data = UserDefaults.standard.data(forKey: key),
              let prefs = try? JSONDecoder().decode(Preferences.self, from: data)
        else { return Preferences() }
        return prefs
    }

    func save() {
        if let data = try? JSONEncoder().encode(self) {
            UserDefaults.standard.set(data, forKey: Self.key)
        }
    }
}
