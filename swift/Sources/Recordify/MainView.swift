import RecordifyCore
import SwiftUI

struct MainView: View {
    @EnvironmentObject private var model: AppModel
    @StateObject private var tab = ViewState(Tab.clips)

    enum Tab { case clips, settings }

    var body: some View {
        VStack(spacing: 0) {
            StatusHeader()
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            if !model.screenPermission {
                PermissionBanner()
            }
            if let banner = model.banner {
                BannerView(banner: banner)
            }
            Divider()
            TabView(selection: $tab.value) {
                ClipsView()
                    .tabItem { Label("Clips", systemImage: "film.stack") }
                    .tag(Tab.clips)
                SettingsView()
                    .tabItem { Label("Settings", systemImage: "gearshape") }
                    .tag(Tab.settings)
            }
            .padding(12)
        }
        .frame(minWidth: 640, minHeight: 520)
        .animation(.default, value: model.banner)
    }
}

struct StatusHeader: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        HStack(spacing: 12) {
            Circle()
                .fill(statusColor)
                .frame(width: 10, height: 10)
            VStack(alignment: .leading, spacing: 2) {
                Text(model.statusTitle).font(.headline).lineLimit(2)
                Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer()
            if model.savesInFlight > 0 {
                ProgressView().controlSize(.small)
            }
            Button(model.isCapturing ? "Stop" : "Start Capture") { model.toggleCapture() }
            Button {
                model.saveClip()
            } label: {
                Label("Save Clip (\(model.prefs.hotKey.displayString))", systemImage: "square.and.arrow.down")
            }
            .buttonStyle(.borderedProminent)
            .disabled(!model.canSave)
        }
    }

    private var statusColor: Color {
        switch model.status {
        case .recording: .red
        case .starting, .waiting: .orange
        case .error: .yellow
        case .idle: .secondary
        }
    }

    private var detail: String {
        var parts: [String] = []
        if let label = model.sourceLabel, model.isCapturing { parts.append(label) }
        if let info = model.activeInfo {
            parts.append("\(info.width)×\(info.height) @ \(model.prefs.framesPerSecond) fps")
            parts.append(info.hardwareEncoder ? "hardware encoder" : "software encoder")
        }
        if model.stats.totalBytes > 0 {
            parts.append("\(ByteCountFormatter.string(fromByteCount: Int64(model.stats.totalBytes), countStyle: .memory)) in memory")
        }
        if parts.isEmpty { return "Press Start Capture, then \(model.prefs.hotKey.displayString) to save the last \(Int(model.prefs.bufferSeconds)) seconds." }
        return parts.joined(separator: " • ")
    }
}

struct PermissionBanner: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        HStack {
            Image(systemName: "lock.shield").foregroundStyle(.orange)
            Text("Recordify needs Screen Recording permission. After allowing it in System Settings, relaunch Recordify.")
                .font(.callout)
            Spacer()
            Button("Allow…") { model.requestScreenPermission() }
            Button("Relaunch") { model.relaunch() }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(.orange.opacity(0.12))
    }
}

struct BannerView: View {
    let banner: AppModel.Banner

    var body: some View {
        HStack {
            Image(systemName: banner.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(banner.isError ? .red : .green)
            Text(banner.text).font(.callout).lineLimit(2)
            Spacer()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 6)
        .background((banner.isError ? Color.red : Color.green).opacity(0.08))
        .transition(.opacity)
    }
}
