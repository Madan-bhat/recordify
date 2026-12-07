import AVKit
import SwiftUI

struct ClipsView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var library: ClipLibrary
    @StateObject private var selection = ViewState<Clip.ID?>(nil)
    @StateObject private var previewing = ViewState<Clip?>(nil)
    @StateObject private var pendingDelete = ViewState<Clip?>(nil)

    private var selectedClip: Clip? { library.clips.first { $0.id == selection.value } }

    var body: some View {
        VStack(spacing: 8) {
            if library.clips.isEmpty {
                ContentUnavailableView(
                    "No Clips Yet",
                    systemImage: "film",
                    description: Text("While capturing, press \(model.prefs.hotKey.displayString) to save the last \(Int(model.prefs.bufferSeconds)) seconds.")
                )
            } else {
                List(library.clips, selection: $selection.value) { clip in
                    ClipRow(clip: clip)
                        .task { await library.loadMetadata(for: clip) }
                }
                .contextMenu(forSelectionType: Clip.ID.self) { ids in
                    if let clip = library.clips.first(where: { ids.contains($0.id) }) {
                        Button("Preview") { previewing.value = clip }
                        Button("Open") { library.open(clip) }
                        Button("Show in Finder") { library.reveal(clip) }
                        Divider()
                        Button("Move to Trash", role: .destructive) { pendingDelete.value = clip }
                    }
                } primaryAction: { ids in
                    previewing.value = library.clips.first { ids.contains($0.id) }
                }
                .onDeleteCommand { pendingDelete.value = selectedClip }
            }

            HStack {
                Button("Preview") { previewing.value = selectedClip }.disabled(selectedClip == nil)
                Button("Open") { selectedClip.map(library.open) }.disabled(selectedClip == nil)
                Button("Show in Finder") { selectedClip.map(library.reveal) }.disabled(selectedClip == nil)
                Button("Delete", role: .destructive) { pendingDelete.value = selectedClip }.disabled(selectedClip == nil)
                Spacer()
                Button("Open Folder") { library.openFolder() }
            }
        }
        .sheet(item: $previewing.value) { clip in
            ClipPreview(clip: clip)
        }
        .confirmationDialog(
            "Move “\(pendingDelete.value?.name ?? "")” to the Trash?",
            isPresented: Binding(get: { pendingDelete.value != nil }, set: { if !$0 { pendingDelete.value = nil } })
        ) {
            Button("Move to Trash", role: .destructive) {
                if let clip = pendingDelete.value {
                    do { try library.delete(clip) } catch { model.showBanner(error.localizedDescription, isError: true) }
                }
                pendingDelete.value = nil
            }
        }
        .onAppear { library.refresh() }
    }
}

struct ClipRow: View {
    @EnvironmentObject private var library: ClipLibrary
    let clip: Clip

    var body: some View {
        HStack(spacing: 12) {
            Group {
                if let image = library.thumbnails[clip.url] {
                    Image(nsImage: image).resizable().aspectRatio(contentMode: .fill)
                } else {
                    Rectangle().fill(.quaternary)
                        .overlay(Image(systemName: "film").foregroundStyle(.secondary))
                }
            }
            .frame(width: 112, height: 63)
            .clipShape(RoundedRectangle(cornerRadius: 6))

            VStack(alignment: .leading, spacing: 3) {
                Text(clip.name).lineLimit(1)
                Text(subtitle).font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 2)
    }

    private var subtitle: String {
        var parts = [clip.date.formatted(date: .abbreviated, time: .shortened)]
        if let duration = library.durations[clip.url] {
            parts.append(Duration.seconds(duration).formatted(.time(pattern: .minuteSecond)))
        }
        parts.append(ByteCountFormatter.string(fromByteCount: clip.size, countStyle: .file))
        return parts.joined(separator: " • ")
    }
}

struct ClipPreview: View {
    @EnvironmentObject private var library: ClipLibrary
    @Environment(\.dismiss) private var dismiss
    let clip: Clip
    @StateObject private var player = ViewState<AVPlayer?>(nil)

    var body: some View {
        VStack(spacing: 12) {
            VideoPlayer(player: player.value)
                .frame(minWidth: 720, minHeight: 405)
            HStack {
                Text(clip.name).font(.headline).lineLimit(1)
                Spacer()
                Button("Show in Finder") { library.reveal(clip) }
                Button("Open") { library.open(clip) }
                Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding()
        .onAppear {
            let player = AVPlayer(url: clip.url)
            self.player.value = player
            player.play()
        }
        .onDisappear { player.value?.pause() }
    }
}
