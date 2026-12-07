import Foundation

/// Rolling store of compressed video samples that is only ever cut at keyframes.
///
/// It always starts with a keyframe and keeps the newest keyframe that is at or before
/// `latest - retention`, so a full `retention` window can be decoded at any moment. Trimming
/// runs when a keyframe arrives, so memory holds between `retention` and `retention` plus one
/// keyframe interval of video.
public struct GOPRingBuffer<Payload> {
    public struct Entry {
        public let payload: Payload
        public let time: Double
        public let isKeyframe: Bool
        public let byteCount: Int

        public init(payload: Payload, time: Double, isKeyframe: Bool, byteCount: Int) {
            self.payload = payload
            self.time = time
            self.isKeyframe = isKeyframe
            self.byteCount = byteCount
        }
    }

    public var retention: Double
    public private(set) var entries: [Entry] = []
    public private(set) var totalBytes = 0

    public init(retention: Double) {
        self.retention = retention
    }

    public var isEmpty: Bool { entries.isEmpty }
    public var firstTime: Double? { entries.first?.time }
    public var lastTime: Double? { entries.last?.time }

    public mutating func append(_ entry: Entry) {
        if entries.isEmpty, !entry.isKeyframe { return }
        if let last = entries.last, entry.time < last.time {
            // Timestamps went backwards (clock discontinuity); start over from this keyframe.
            removeAll()
            if !entry.isKeyframe { return }
        }
        entries.append(entry)
        totalBytes += entry.byteCount
        if entry.isKeyframe { trim(latest: entry.time) }
    }

    public mutating func trim(latest: Double) {
        let cutoff = latest - retention
        var cut = 0
        for (index, entry) in entries.enumerated() {
            if entry.time > cutoff { break }
            if entry.isKeyframe { cut = index }
        }
        guard cut > 0 else { return }
        for entry in entries[..<cut] { totalBytes -= entry.byteCount }
        entries.removeFirst(cut)
    }

    public mutating func removeAll() {
        entries.removeAll(keepingCapacity: true)
        totalBytes = 0
    }

    /// Index of the keyframe a clip starting at `windowStart` should begin decoding from.
    public func startIndex(forWindowStart windowStart: Double) -> Int? {
        var best: Int?
        for (index, entry) in entries.enumerated() where entry.isKeyframe {
            if entry.time <= windowStart || best == nil { best = index }
            if entry.time > windowStart { break }
        }
        return best
    }
}
