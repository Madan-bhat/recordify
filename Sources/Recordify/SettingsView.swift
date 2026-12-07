import AppKit
import Carbon.HIToolbox
import RecordifyCore
import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        Form {
            Section {
                HStack {
                    Picker("Source", selection: $model.prefs.source) {
                        Text("Main display").tag(CaptureSource?.none)
                        if let saved = savedSourceMissingFromList {
                            Text(saved).tag(model.prefs.source)
                        }
                        if !model.displays.isEmpty {
                            Section("Displays") {
                                ForEach(model.displays) { option in
                                    Text("\(option.name) (\(option.detail))").tag(Optional(option.source))
                                }
                            }
                        }
                        if !model.windows.isEmpty {
                            Section("Windows") {
                                ForEach(model.windows) { option in
                                    Text(option.name).tag(Optional(option.source))
                                }
                            }
                        }
                    }
                    Button {
                        Task { await model.refreshSources() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .help("Refresh displays and windows")
                }
            } header: {
                Text("Capture")
            } footer: {
                Text("For fullscreen games, capturing the display is the most reliable choice. Changing capture settings restarts the buffer.")
                    .foregroundStyle(.secondary)
            }

            Section("Replay buffer") {
                LabeledContent("Keep last") {
                    HStack {
                        Slider(value: $model.prefs.bufferSeconds, in: 10...120, step: 5)
                        Text("\(Int(model.prefs.bufferSeconds)) s").monospacedDigit().frame(width: 44, alignment: .trailing)
                    }
                }
                LabeledContent("Estimated memory", value: estimatedMemory)
            }

            Section("Video") {
                Picker("Resolution", selection: $model.prefs.resolution) {
                    ForEach(ResolutionOption.allCases) { Text($0.displayName).tag($0) }
                }
                Picker("Frame rate", selection: $model.prefs.framesPerSecond) {
                    Text("30 fps").tag(30)
                    Text("60 fps").tag(60)
                }
                Picker("Quality", selection: $model.prefs.quality) {
                    ForEach(VideoQuality.allCases) { Text($0.displayName).tag($0) }
                }
                Picker("Codec", selection: $model.prefs.codec) {
                    ForEach(VideoCodec.allCases) { Text($0.displayName).tag($0) }
                }
                Toggle("Show mouse cursor", isOn: $model.prefs.showsCursor)
            }

            Section {
                Toggle("Record system audio", isOn: $model.prefs.captureSystemAudio)
                Toggle("Record microphone", isOn: $model.prefs.captureMicrophone)
            } header: {
                Text("Audio")
            } footer: {
                if model.prefs.captureMicrophone, model.micPermission == .denied || model.micPermission == .restricted {
                    HStack {
                        Text("Microphone access is denied.").foregroundStyle(.red)
                        Button("Open System Settings") { Permissions.openMicrophoneSettings() }
                    }
                }
            }

            Section {
                LabeledContent("Save clip") {
                    HotKeyRecorder(hotKey: $model.prefs.hotKey)
                }
            } header: {
                Text("Shortcut")
            } footer: {
                if !model.hotKeyRegistered {
                    Text("This shortcut is already in use by another app. Choose a different one.").foregroundStyle(.red)
                }
            }

            Section("Storage") {
                LabeledContent("Save clips to") {
                    HStack {
                        Text(model.prefs.saveDirectory.path(percentEncoded: false))
                            .lineLimit(1).truncationMode(.middle)
                            .foregroundStyle(.secondary)
                        Button("Choose…") { model.chooseSaveDirectory() }
                    }
                }
                if let free = ClipStorage.availableBytes(at: model.prefs.saveDirectory) {
                    LabeledContent("Free space", value: ByteCountFormatter.string(fromByteCount: free, countStyle: .file))
                }
            }

            Section("General") {
                Toggle("Start capturing when Recordify opens", isOn: $model.prefs.startCaptureAtLaunch)
                Toggle("Play a sound when a clip is saved", isOn: $model.prefs.playSoundOnSave)
            }

            Section("Permissions") {
                LabeledContent("Screen Recording") {
                    HStack {
                        Text(model.screenPermission ? "Allowed" : "Not allowed")
                            .foregroundStyle(model.screenPermission ? .green : .red)
                        if !model.screenPermission {
                            Button("Allow…") { model.requestScreenPermission() }
                        }
                        Button("Open Settings") { Permissions.openScreenRecordingSettings() }
                    }
                }
                LabeledContent("Microphone") {
                    HStack {
                        Text(micStatusText).foregroundStyle(model.micPermission == .authorized ? .green : .secondary)
                        Button("Open Settings") { Permissions.openMicrophoneSettings() }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .task { await model.refreshSources() }
    }

    private var savedSourceMissingFromList: String? {
        guard let source = model.prefs.source else { return nil }
        let known = (model.displays + model.windows).contains { $0.source == source }
        guard !known else { return nil }
        switch source {
        case .display: return "Saved display (not connected)"
        case .window(_, let bundleID, let title): return "Saved window: \(title ?? bundleID ?? "unknown")"
        }
    }

    private var estimatedMemory: String {
        let height = Double(model.prefs.resolution.maxHeight ?? 1600)
        let size = model.prefs.captureSettings.outputSize(nativeWidth: height * 16 / 10, nativeHeight: height)
        let videoBps = Double(model.prefs.captureSettings.bitrate(width: size.width, height: size.height))
        let audioSources = (model.prefs.captureSystemAudio ? 1 : 0) + (model.prefs.captureMicrophone ? 1 : 0)
        let audioBps = Double(audioSources) * 48_000 * 2 * 32
        let bytes = (videoBps + audioBps) * (model.prefs.bufferSeconds + 1) / 8
        return "≈ " + ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .memory)
    }

    private var micStatusText: String {
        switch model.micPermission {
        case .authorized: "Allowed"
        case .denied: "Denied"
        case .restricted: "Restricted"
        case .notDetermined: "Not requested"
        @unknown default: "Unknown"
        }
    }
}

struct HotKeyRecorder: View {
    @EnvironmentObject private var model: AppModel
    @Binding var hotKey: HotKey
    @StateObject private var monitor = ViewState<Any?>(nil)

    private var isRecording: Bool { monitor.value != nil }

    var body: some View {
        Button(isRecording ? "Type shortcut… (Esc to cancel)" : hotKey.displayString) {
            isRecording ? stop() : start()
        }
        .onDisappear { stop() }
    }

    private func start() {
        HotKeyCenter.shared.unregister()
        monitor.value = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            if Int(event.keyCode) == kVK_Escape {
                stop()
            } else if let newKey = HotKey(event: event) {
                hotKey = newKey
                stop()
            } else {
                NSSound.beep()
            }
            return nil
        }
    }

    private func stop() {
        guard let active = monitor.value else { return }
        NSEvent.removeMonitor(active)
        monitor.value = nil
        model.registerHotKey()
    }
}
