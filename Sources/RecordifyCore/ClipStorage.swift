import Foundation

public enum ClipStorageError: LocalizedError {
    case insufficientSpace(available: Int64, needed: Int64)

    public var errorDescription: String? {
        switch self {
        case .insufficientSpace(let available, let needed):
            let f = ByteCountFormatter()
            return "Not enough disk space: \(f.string(fromByteCount: available)) free, about \(f.string(fromByteCount: needed)) needed."
        }
    }
}

public enum ClipStorage {
    /// Free space kept in reserve so saving a clip never fills the disk completely.
    public static let reserveBytes: Int64 = 500 * 1024 * 1024

    public static let videoExtensions: Set<String> = ["mp4", "mov", "m4v"]

    public static func availableBytes(at directory: URL) -> Int64? {
        let values = try? directory.resourceValues(forKeys: [
            .volumeAvailableCapacityForImportantUsageKey, .volumeAvailableCapacityKey,
        ])
        if let important = values?.volumeAvailableCapacityForImportantUsage, important > 0 { return important }
        return values?.volumeAvailableCapacity.map(Int64.init)
    }

    public static func checkSpace(for bytes: Int, in directory: URL) throws {
        guard let available = availableBytes(at: directory) else { return }
        let needed = Int64(bytes) * 2 + reserveBytes
        if available < needed {
            throw ClipStorageError.insufficientSpace(available: available, needed: needed)
        }
    }

    public static func newClipURL(in directory: URL, label: String?, date: Date = Date()) -> URL {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd 'at' HH.mm.ss"
        let safeLabel = (label ?? "Clip")
            .components(separatedBy: CharacterSet(charactersIn: "/:\\"))
            .joined(separator: "-")
        let base = "\(safeLabel) \(formatter.string(from: date))"
        var url = directory.appendingPathComponent(base).appendingPathExtension("mp4")
        var n = 2
        while FileManager.default.fileExists(atPath: url.path) {
            url = directory.appendingPathComponent("\(base) \(n)").appendingPathExtension("mp4")
            n += 1
        }
        return url
    }

    /// Deletes `.partial` files left behind by a crash or force-quit during a save.
    public static func removeStalePartials(in directory: URL) {
        let items = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
        for item in items where item.lastPathComponent.hasPrefix(".") && item.pathExtension == "partial" {
            try? FileManager.default.removeItem(at: item)
        }
    }
}
