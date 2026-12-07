import AppKit
import SwiftUI

@main
struct RecordifyApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @StateObject private var model = AppModel.shared

    var body: some Scene {
        Window("Recordify", id: "main") {
            MainView()
                .environmentObject(model)
                .environmentObject(model.library)
        }
        .defaultSize(width: 780, height: 620)

        MenuBarExtra {
            MenuBarView()
                .environmentObject(model)
        } label: {
            Image(systemName: model.menuBarSymbol)
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.activate()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Task { @MainActor in
            await AppModel.shared.prepareForTermination()
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}

struct MenuBarView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text(model.statusTitle)
        Button("Save Clip  \(model.prefs.hotKey.displayString)") { model.saveClip() }
            .disabled(!model.canSave)
        Button(model.isCapturing ? "Stop Capture" : "Start Capture") { model.toggleCapture() }
        Divider()
        Button("Open Recordify…") {
            openWindow(id: "main")
            NSApp.activate()
        }
        Button("Quit Recordify") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }
}

extension AppModel {
    var statusTitle: String {
        switch status {
        case .idle: "Not capturing"
        case .starting: "Starting…"
        case .recording: "Buffering \(Int(stats.bufferedSeconds.rounded())) of \(Int(prefs.bufferSeconds)) s"
        case .waiting(let reason): reason
        case .error(let message): message
        }
    }
}
