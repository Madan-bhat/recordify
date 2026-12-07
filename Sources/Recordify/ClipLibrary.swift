import AppKit
import AVFoundation
import RecordifyCore

struct Clip: Identifiable, Hashable {
    let url: URL
    let date: Date
    let size: Int64

    var id: URL { url }
    var name: String { url.deletingPathExtension().lastPathComponent }
}

@MainActor
final class ClipLibrary: ObservableObject {
    @Published private(set) var clips: [Clip] = []
    @Published private(set) var thumbnails: [URL: NSImage] = [:]
    @Published private(set) var durations: [URL: Double] = [:]

    var directory: URL {
        didSet {
            guard directory != oldValue else { return }
            watchDirectory()
            refresh()
        }
    }

    private var watcher: DispatchSourceFileSystemObject?

    init(directory: URL) {
        self.directory = directory
        watchDirectory()
        refresh()
    }

    func refresh() {
        let keys: [URLResourceKey] = [.creationDateKey, .fileSizeKey, .isRegularFileKey]
        let urls = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: keys, options: [.skipsHiddenFiles]
        )) ?? []
        clips = urls.compactMap { url -> Clip? in
            guard ClipStorage.videoExtensions.contains(url.pathExtension.lowercased()),
                  let values = try? url.resourceValues(forKeys: Set(keys)),
                  values.isRegularFile == true
            else { return nil }
            return Clip(url: url, date: values.creationDate ?? .distantPast, size: Int64(values.fileSize ?? 0))
        }
        .sorted { $0.date > $1.date }
    }

    func loadMetadata(for clip: Clip) async {
        guard thumbnails[clip.url] == nil else { return }
        let asset = AVURLAsset(url: clip.url)
        if let duration = try? await asset.load(.duration).seconds, duration.isFinite {
            durations[clip.url] = duration
        }
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.maximumSize = CGSize(width: 320, height: 180)
        if let image = try? await generator.image(at: CMTime(seconds: 0.5, preferredTimescale: 600)).image {
            thumbnails[clip.url] = NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height))
        }
    }

    func open(_ clip: Clip) {
        NSWorkspace.shared.open(clip.url)
    }

    func reveal(_ clip: Clip) {
        NSWorkspace.shared.activateFileViewerSelecting([clip.url])
    }

    func openFolder() {
        NSWorkspace.shared.open(directory)
    }

    /// Moves the clip to the Trash so a mistaken delete can be undone in Finder.
    func delete(_ clip: Clip) throws {
        try FileManager.default.trashItem(at: clip.url, resultingItemURL: nil)
        thumbnails[clip.url] = nil
        durations[clip.url] = nil
        refresh()
    }

    private func watchDirectory() {
        watcher?.cancel()
        watcher = nil
        let fd = Darwin.open(directory.path, O_EVTONLY)
        guard fd >= 0 else { return }
        let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd, eventMask: [.write, .delete, .rename], queue: .main)
        source.setEventHandler { [weak self] in
            MainActor.assumeIsolated { self?.refresh() }
        }
        source.setCancelHandler { close(fd) }
        source.resume()
        watcher = source
    }
}
