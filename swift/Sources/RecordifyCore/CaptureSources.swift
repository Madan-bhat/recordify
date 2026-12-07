import AppKit
import CoreGraphics
import Foundation
import ScreenCaptureKit

public enum CaptureSource: Codable, Equatable, Hashable, Sendable {
    case display(id: CGDirectDisplayID)
    /// Window IDs don't survive app relaunches, so the owning app is kept to find the window again.
    case window(id: CGWindowID, bundleID: String?, title: String?)
}

public struct CaptureSourceOption: Identifiable, Hashable, Sendable {
    public let source: CaptureSource
    public let name: String
    public let detail: String

    public var id: CaptureSource { source }
}

public enum CaptureSourceError: LocalizedError {
    case noDisplays
    case sourceUnavailable(String)

    public var errorDescription: String? {
        switch self {
        case .noDisplays: "No displays are available to capture."
        case .sourceUnavailable(let name): "\(name) is no longer available. Choose another source."
        }
    }
}

public enum CaptureSources {
    public static func fetch() async throws -> (displays: [CaptureSourceOption], windows: [CaptureSourceOption]) {
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
        let ownBundleID = Bundle.main.bundleIdentifier

        let displays = content.displays.enumerated().map { index, display in
            CaptureSourceOption(
                source: .display(id: display.displayID),
                name: displayName(for: display.displayID) ?? "Display \(index + 1)",
                detail: "\(display.width)×\(display.height) pt"
            )
        }

        let windows = content.windows
            .filter { window in
                isCapturable(window)
                    && window.owningApplication?.bundleIdentifier != ownBundleID
                    && window.owningApplication?.applicationName.isEmpty == false
            }
            .sorted { ($0.owningApplication?.applicationName ?? "") < ($1.owningApplication?.applicationName ?? "") }
            .map { window in
                let appName = window.owningApplication?.applicationName ?? "Unknown"
                let title = window.title ?? ""
                return CaptureSourceOption(
                    source: .window(id: window.windowID, bundleID: window.owningApplication?.bundleIdentifier, title: window.title),
                    name: title.isEmpty ? appName : "\(appName) — \(title)",
                    detail: "\(Int(window.frame.width))×\(Int(window.frame.height)) pt"
                )
            }
        return (displays, windows)
    }

    /// Builds a content filter, falling back to the main display or another window of the same app.
    public static func makeFilter(for source: CaptureSource?) async throws -> (filter: SCContentFilter, label: String) {
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
        let ownApps = content.applications.filter { $0.bundleIdentifier == Bundle.main.bundleIdentifier }

        switch source {
        case .window(let id, let bundleID, let title):
            let candidates = content.windows
                .filter { $0.owningApplication?.bundleIdentifier == bundleID && isCapturable($0) }
                .sorted { $0.frame.width * $0.frame.height > $1.frame.width * $1.frame.height }
            let match = content.windows.first { $0.windowID == id }
                ?? candidates.first { title != nil && $0.title == title }
                ?? candidates.first
            guard let window = match else {
                throw CaptureSourceError.sourceUnavailable(title ?? bundleID ?? "The selected window")
            }
            let name = window.owningApplication?.applicationName ?? "Window"
            return (SCContentFilter(desktopIndependentWindow: window), name)

        case .display(let id):
            if let display = content.displays.first(where: { $0.displayID == id }) {
                return (SCContentFilter(display: display, excludingApplications: ownApps, exceptingWindows: []),
                        displayName(for: id) ?? "Display")
            }
            fallthrough

        case nil:
            let mainID = CGMainDisplayID()
            guard let display = content.displays.first(where: { $0.displayID == mainID }) ?? content.displays.first else {
                throw CaptureSourceError.noDisplays
            }
            return (SCContentFilter(display: display, excludingApplications: ownApps, exceptingWindows: []),
                    displayName(for: display.displayID) ?? "Main display")
        }
    }

    /// Normal app windows only: skips menus, overlays, and tiny utility strips.
    private static func isCapturable(_ window: SCWindow) -> Bool {
        window.owningApplication != nil
            && window.windowLayer == 0
            && window.frame.width >= 200 && window.frame.height >= 150
    }

    private static func displayName(for id: CGDirectDisplayID) -> String? {
        NSScreen.screens.first {
            ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value == id
        }?.localizedName
    }
}
