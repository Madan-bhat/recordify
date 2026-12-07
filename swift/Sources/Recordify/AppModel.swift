import AppKit
import AVFoundation
import CoreMedia
import OSLog
import RecordifyCore
import ScreenCaptureKit
import SwiftUI

@MainActor
final class AppModel: ObservableObject {
    static let shared = AppModel()

    enum Status: Equatable {
        case idle
        case starting
        case recording
        case waiting(String)
        case error(String)
    }

    struct Banner: Equatable {
        let text: String
        let isError: Bool
    }

    @Published var prefs: Preferences {
        didSet { preferencesChanged(from: oldValue) }
    }
    @Published private(set) var status: Status = .idle
    @Published private(set) var stats = BufferStats(bufferedSeconds: 0, videoBytes: 0, audioBytes: 0)
    @Published private(set) var activeInfo: ActiveCaptureInfo?
    @Published private(set) var sourceLabel: String?
    @Published private(set) var displays: [CaptureSourceOption] = []
    @Published private(set) var windows: [CaptureSourceOption] = []
    @Published private(set) var savesInFlight = 0
    @Published private(set) var justSaved = false
    @Published private(set) var screenPermission = Permissions.screenRecordingGranted
    @Published private(set) var micPermission = Permissions.microphoneStatus
    @Published private(set) var hotKeyRegistered = true
    @Published var banner: Banner?

    let library: ClipLibrary

    private let engine = CaptureEngine()
    private let log = Logger(subsystem: "dev.recordify.Recordify", category: "app")
    private var statsTimer: Timer?
    private var restartTask: Task<Void, Never>?
    private var retryCount = 0
    private var startedAt: Date?
    private var resumeAfterWake = false
    private var lastSaveRequest = Date.distantPast
    private var bannerTask: Task<Void, Never>?
    private var observers: [NSObjectProtocol] = []

    var isCapturing: Bool {
        switch status {
        case .starting, .recording, .waiting: true
        case .idle, .error: false
        }
    }

    var canSave: Bool { stats.bufferedSeconds > 0.5 }

    var menuBarSymbol: String {
        if justSaved { return "checkmark.circle.fill" }
        switch status {
        case .recording: return "record.circle.fill"
        case .error: return "exclamationmark.circle"
        default: return "record.circle"
        }
    }

    private init() {
        let prefs = Preferences.load()
        self.prefs = prefs
        library = ClipLibrary(directory: prefs.saveDirectory)

        engine.onEvent = { [weak self] event in self?.handle(event) }
        HotKeyCenter.shared.onPress = { [weak self] in self?.saveClip() }
        registerHotKey()
        observeSystemEvents()

        try? FileManager.default.createDirectory(at: prefs.saveDirectory, withIntermediateDirectories: true)
        ClipStorage.removeStalePartials(in: prefs.saveDirectory)

        if prefs.startCaptureAtLaunch, screenPermission {
            Task { await startCapture() }
        }
    }

    // MARK: - Capture

    func toggleCapture() {
        Task { isCapturing ? await stopCapture() : await startCapture() }
    }

    func startCapture() async {
        restartTask?.cancel()
        refreshPermissions()
        guard screenPermission else {
            Permissions.requestScreenRecording()
            status = .error("Screen Recording permission is required.")
            return
        }
        if prefs.captureMicrophone, !(await Permissions.requestMicrophone()) {
            refreshPermissions()
            showBanner("Microphone access is off, so the microphone won't be recorded.", isError: true)
        }
        var settings = prefs.captureSettings
        settings.captureMicrophone = prefs.captureMicrophone && Permissions.microphoneStatus == .authorized

        status = .starting
        do {
            let (filter, label) = try await CaptureSources.makeFilter(for: prefs.source)
            activeInfo = try await engine.start(filter: filter, settings: settings)
            sourceLabel = label
            status = .recording
            startedAt = Date()
            startStatsTimer()
        } catch {
            log.error("Start failed: \(error.localizedDescription)")
            status = .error(Self.describe(error))
            activeInfo = nil
        }
    }

    func stopCapture() async {
        restartTask?.cancel()
        resumeAfterWake = false
        await engine.stop()
        status = .idle
        activeInfo = nil
        updateStats()
    }

    private func restartCaptureSoon(delay: Duration = .milliseconds(400)) {
        restartTask?.cancel()
        restartTask = Task {
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            await startCapture()
        }
    }

    private func handle(_ event: CaptureEvent) {
        switch event {
        case .stopped(let error):
            activeInfo = nil
            if let error, (error as NSError).code == SCStreamError.userStopped.rawValue {
                status = .idle
                showBanner("Capture was stopped from the macOS screen-sharing menu.", isError: false)
                return
            }
            if let startedAt, Date().timeIntervalSince(startedAt) > 60 { retryCount = 0 }
            let message = error.map(Self.describe) ?? "Capture stopped."
            guard retryCount < 3 else {
                status = .error(message)
                return
            }
            retryCount += 1
            status = .waiting("\(message) Retrying…")
            restartCaptureSoon(delay: .seconds(3))
        case .sourceInactive:
            status = .waiting("The captured window is closed or hidden.")
        case .sourceActive:
            status = .recording
        }
    }

    // MARK: - Saving

    func saveClip() {
        guard Date().timeIntervalSince(lastSaveRequest) > 0.75 else { return }
        lastSaveRequest = Date()

        guard let snapshot = engine.snapshot() else {
            NSSound.beep()
            showBanner(isCapturing ? "Nothing is buffered yet." : "Start capture first.", isError: true)
            return
        }
        let directory = prefs.saveDirectory
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try ClipStorage.checkSpace(for: snapshot.estimatedFileBytes, in: directory)
        } catch {
            NSSound.beep()
            showBanner(error.localizedDescription, isError: true)
            return
        }

        let url = ClipStorage.newClipURL(in: directory, label: sourceLabel)
        savesInFlight += 1
        let playSound = prefs.playSoundOnSave
        Task.detached(priority: .userInitiated) {
            do {
                try await ClipWriter.write(snapshot, to: url)
                await MainActor.run {
                    self.savesInFlight -= 1
                    if playSound { NSSound(named: "Glass")?.play() }
                    self.flashSaved()
                    self.showBanner("Saved \(url.lastPathComponent)", isError: false)
                    self.library.refresh()
                }
            } catch {
                await MainActor.run {
                    self.savesInFlight -= 1
                    NSSound.beep()
                    self.showBanner(error.localizedDescription, isError: true)
                }
            }
        }
    }

    private func flashSaved() {
        justSaved = true
        Task {
            try? await Task.sleep(for: .seconds(1.5))
            justSaved = false
        }
    }

    // MARK: - Preferences

    private func preferencesChanged(from old: Preferences) {
        guard prefs != old else { return }
        prefs.save()
        if prefs.hotKey != old.hotKey { registerHotKey() }
        if prefs.saveDirectoryPath != old.saveDirectoryPath {
            try? FileManager.default.createDirectory(at: prefs.saveDirectory, withIntermediateDirectories: true)
            library.directory = prefs.saveDirectory
        }
        if prefs.captureMicrophone, !old.captureMicrophone {
            Task {
                _ = await Permissions.requestMicrophone()
                refreshPermissions()
            }
        }
        if isCapturing, prefs.needsCaptureRestart(comparedTo: old) {
            retryCount = 0
            restartCaptureSoon()
        }
    }

    func registerHotKey() {
        hotKeyRegistered = HotKeyCenter.shared.register(prefs.hotKey)
    }

    func chooseSaveDirectory() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = prefs.saveDirectory
        panel.prompt = "Choose"
        NSApp.activate()
        if panel.runModal() == .OK, let url = panel.url {
            prefs.saveDirectoryPath = url.path
        }
    }

    func refreshSources() async {
        refreshPermissions()
        guard screenPermission else { return }
        do {
            (displays, windows) = try await CaptureSources.fetch()
        } catch {
            showBanner(Self.describe(error), isError: true)
        }
    }

    func refreshPermissions() {
        screenPermission = Permissions.screenRecordingGranted
        micPermission = Permissions.microphoneStatus
    }

    func requestScreenPermission() {
        if !Permissions.requestScreenRecording() {
            Permissions.openScreenRecordingSettings()
        }
        refreshPermissions()
    }

    /// macOS applies a newly granted Screen Recording permission only after the app relaunches.
    func relaunch() {
        let path = Bundle.main.bundlePath
        let task = Process()
        task.executableURL = URL(fileURLWithPath: "/bin/sh")
        task.arguments = ["-c", "sleep 1; /usr/bin/open \"\(path)\""]
        try? task.run()
        NSApp.terminate(nil)
    }

    // MARK: - System events

    private func observeSystemEvents() {
        let center = NSWorkspace.shared.notificationCenter
        observers.append(center.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.willSleep() }
        })
        observers.append(center.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.didWake() }
        })
        observers.append(NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshPermissions() }
        })
    }

    private func willSleep() {
        guard isCapturing else { return }
        Task {
            await stopCapture()
            resumeAfterWake = true
            status = .waiting("Paused while the Mac sleeps.")
        }
    }

    private func didWake() {
        guard resumeAfterWake else { return }
        resumeAfterWake = false
        // Footage from before sleep is discarded on restart; host time doesn't advance during sleep.
        restartCaptureSoon(delay: .seconds(3))
    }

    /// Stops capture and lets in-flight saves finish (bounded) before the app quits.
    func prepareForTermination() async {
        await engine.stop()
        let deadline = Date().addingTimeInterval(15)
        while savesInFlight > 0, Date() < deadline {
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    // MARK: - Helpers

    private func startStatsTimer() {
        statsTimer?.invalidate()
        statsTimer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.updateStats() }
        }
    }

    private func updateStats() {
        let newStats = engine.buffer.stats()
        if newStats != stats { stats = newStats }
    }

    func showBanner(_ text: String, isError: Bool) {
        banner = Banner(text: text, isError: isError)
        bannerTask?.cancel()
        bannerTask = Task {
            try? await Task.sleep(for: .seconds(isError ? 8 : 4))
            guard !Task.isCancelled else { return }
            banner = nil
        }
    }

    static func describe(_ error: Error) -> String {
        let nsError = error as NSError
        guard nsError.domain == SCStreamErrorDomain, let code = SCStreamError.Code(rawValue: nsError.code) else {
            return error.localizedDescription
        }
        switch code {
        case .userDeclined:
            return "Screen Recording permission was denied. Allow Recordify in System Settings › Privacy & Security."
        case .missingEntitlements:
            return "Recordify isn't allowed to record the screen. Check Screen Recording in System Settings."
        case .noCaptureSource:
            return "The selected display or window isn't available."
        case .systemStoppedStream:
            return "macOS stopped the capture."
        case .failedToStartAudioCapture:
            return "System audio capture couldn't start."
        case .failedToStartMicrophoneCapture:
            return "Microphone capture couldn't start."
        default:
            return error.localizedDescription
        }
    }
}
