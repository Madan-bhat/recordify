import AppKit
import AVFoundation
import CoreGraphics
import Darwin
import Foundation
import RecordifyCore

// Headless end-to-end check of the capture pipeline:
// capture the main display, keep a rolling buffer, save a clip mid-capture, then inspect the file.
//
//   recordify-selftest [--seconds 12] [--buffer 5] [--out /tmp/clip.mp4] [--codec h264|hevc]
//                      [--fps 60] [--height 1080|native] [--no-audio] [--mic] [--window <bundle id>]

func argument(_ name: String) -> String? {
    let args = CommandLine.arguments
    guard let i = args.firstIndex(of: name), i + 1 < args.count else { return nil }
    return args[i + 1]
}

func flag(_ name: String) -> Bool { CommandLine.arguments.contains(name) }

func footprintMB() -> Double {
    var info = task_vm_info_data_t()
    var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
    let result = withUnsafeMutablePointer(to: &info) {
        $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
            task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
        }
    }
    return result == KERN_SUCCESS ? Double(info.phys_footprint) / 1_048_576 : -1
}

func cpuSeconds() -> Double {
    var usage = rusage()
    getrusage(RUSAGE_SELF, &usage)
    return Double(usage.ru_utime.tv_sec) + Double(usage.ru_utime.tv_usec) / 1e6
        + Double(usage.ru_stime.tv_sec) + Double(usage.ru_stime.tv_usec) / 1e6
}

let seconds = Double(argument("--seconds") ?? "12") ?? 12
let bufferSeconds = Double(argument("--buffer") ?? "5") ?? 5
let output = URL(fileURLWithPath: argument("--out") ?? NSTemporaryDirectory() + "recordify-selftest.mp4")
let heightArg = argument("--height") ?? "1080"
let settings = CaptureSettings(
    bufferSeconds: bufferSeconds,
    framesPerSecond: Int(argument("--fps") ?? "60") ?? 60,
    maxHeight: heightArg == "native" ? nil : Int(heightArg),
    codec: VideoCodec(rawValue: argument("--codec") ?? "h264") ?? .h264,
    quality: .medium,
    captureSystemAudio: !flag("--no-audio"),
    captureMicrophone: flag("--mic"),
    showsCursor: true
)

// Window filters need a window-server connection, which a plain CLI only gets through AppKit.
_ = NSApplication.shared
print("Screen recording preflight: \(CGPreflightScreenCaptureAccess())")

let engine = CaptureEngine()
engine.onEvent = { event in print("Engine event: \(event)") }

do {
    let source = argument("--window").map { CaptureSource.window(id: 0, bundleID: $0, title: nil) }
    let (filter, label) = try await CaptureSources.makeFilter(for: source)
    let info = try await engine.start(filter: filter, settings: settings)
    print("Capturing \(label): \(info.width)x\(info.height), \(info.bitrate / 1000) kbps, hardware encoder: \(info.hardwareEncoder)")

    let cpuStart = cpuSeconds()
    let wallStart = Date()
    var peakFootprint = 0.0
    var savedDuringCapture = false

    for tick in 1...Int(seconds) {
        try await Task.sleep(for: .seconds(1))
        let stats = engine.buffer.stats()
        peakFootprint = max(peakFootprint, footprintMB())
        print(String(format: "t=%2ds buffered=%.2fs video=%.1fMB audio=%.1fMB footprint=%.0fMB",
                     tick, stats.bufferedSeconds, Double(stats.videoBytes) / 1e6,
                     Double(stats.audioBytes) / 1e6, footprintMB()))

        if !savedDuringCapture, Double(tick) >= seconds - 3 {
            savedDuringCapture = true
            guard let snapshot = engine.snapshot() else {
                print("FAIL: buffer empty, nothing to save"); exit(1)
            }
            let hostNow = CMClockGetTime(CMClockGetHostTimeClock()).seconds
            let lastVideo = snapshot.videoSamples.last!.presentationTimeStamp.seconds
            print(String(format: "Snapshot: %d video samples, %.2fs, audio sources=%d, host clock - last video PTS = %.3fs",
                         snapshot.videoSamples.count, snapshot.duration, snapshot.audioSources.count, hostNow - lastVideo))
            for (i, source) in snapshot.audioSources.enumerated() {
                if let first = source.first, let last = source.last {
                    print(String(format: "  audio source %d: %d chunks, first chunk - clip start = %.3fs, last end - last video PTS = %.3fs",
                                 i, source.count, first.start - snapshot.start.seconds, last.end - lastVideo))
                }
            }
            let before = engine.buffer.stats()
            let t0 = Date()
            try await ClipWriter.write(snapshot, to: output)
            let after = engine.buffer.stats()
            print(String(format: "Saved in %.2fs while capturing (buffer video bytes %d -> %d)",
                         Date().timeIntervalSince(t0), before.videoBytes, after.videoBytes))
        }
    }

    let cpu = cpuSeconds() - cpuStart
    let wall = Date().timeIntervalSince(wallStart)
    await engine.stop()
    print(String(format: "Average CPU: %.1f%% of one core, peak footprint %.0f MB", cpu / wall * 100, peakFootprint))

    let asset = AVURLAsset(url: output)
    let duration = try await asset.load(.duration).seconds
    let videoTracks = try await asset.loadTracks(withMediaType: .video)
    let audioTracks = try await asset.loadTracks(withMediaType: .audio)
    let size = (try? FileManager.default.attributesOfItem(atPath: output.path)[.size] as? Int) ?? 0
    print(String(format: "File: %@\n  duration %.2fs, %d video track(s), %d audio track(s), %.1f MB",
                 output.path, duration, videoTracks.count, audioTracks.count, Double(size) / 1e6))
    if let track = videoTracks.first {
        let dims = try await track.load(.naturalSize)
        let formats = try await track.load(.formatDescriptions)
        let codec = formats.first.map { CMFormatDescriptionGetMediaSubType($0) } ?? 0
        let fourCC = String(bytes: withUnsafeBytes(of: codec.bigEndian) { Array($0) }, encoding: .ascii) ?? "?"
        let fps = try await track.load(.nominalFrameRate)
        print(String(format: "  video %@ %.0fx%.0f, %.1f fps", fourCC, dims.width, dims.height, fps))
    }
    if let track = audioTracks.first {
        let reader = try AVAssetReader(asset: asset)
        let out = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMBitDepthKey: 32,
            AVLinearPCMIsFloatKey: true, AVLinearPCMIsNonInterleaved: false,
        ])
        reader.add(out)
        reader.startReading()
        var peak: Float = 0
        while let buffer = out.copyNextSampleBuffer(), let block = buffer.dataBuffer {
            let data = try block.dataBytes()
            data.withUnsafeBytes { raw in
                for v in raw.bindMemory(to: Float.self) { peak = max(peak, abs(v)) }
            }
        }
        print(String(format: "  audio peak level %.3f (0 = silence)", peak))
    }
    let expected = bufferSeconds
    if videoTracks.count == 1, abs(duration - expected) < 0.5 {
        print("PASS")
    } else {
        print("CHECK: expected ~\(expected)s with one video track")
        exit(2)
    }
} catch {
    print("FAIL: \(error.localizedDescription) (\(error))")
    await engine.stop()
    exit(1)
}
