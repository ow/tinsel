import GlimmerKit
import SwiftUI

struct PlaylistLibraryScreen: View {
    @EnvironmentObject private var model: AppModel
    @State private var playlists: [EditablePlaylist] = []
    @State private var effects: [Script] = []
    @State private var presets: [PlaylistLibraryContext.Preset] = []
    @State private var lights: [Light.Fixture] = []
    @State private var editor: EditablePlaylist?
    @State private var loaded = false
    @State private var problem: String?
    @State private var playingToast: String?
    @State private var playFeedback = 0

    var body: some View {
        NavigationStack {
            List {
                if let problem {
                    Section {
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .font(.subheadline)
                            .foregroundStyle(.red)
                        Button("Try Again") { Task { await load() } }
                    }
                } else if !playlists.isEmpty {
                    Section {
                        ForEach(playlists) { playlist in
                            HStack(spacing: 12) {
                                Button {
                                    editor = playlist
                                } label: {
                                    HStack(spacing: 12) {
                                        Image(systemName: playlist.autoEnabled ? "calendar" : "music.note.list")
                                            .font(.subheadline.weight(.semibold))
                                            .foregroundStyle(Color.accentColor)
                                            .frame(width: 34, height: 34)
                                            .background(Color.accentColor.opacity(0.14), in: Circle())
                                        VStack(alignment: .leading, spacing: 3) {
                                            HStack(spacing: 6) {
                                                Text(playlist.name)
                                                    .font(.body.weight(.medium))
                                                    .foregroundStyle(.primary)
                                                    .lineLimit(1)
                                                if playlist.autoEnabled {
                                                    Text("Seasonal")
                                                        .font(.caption2.weight(.semibold))
                                                        .foregroundStyle(.secondary)
                                                        .padding(.horizontal, 6)
                                                        .padding(.vertical, 2)
                                                        .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
                                                }
                                            }
                                            HStack(spacing: 7) {
                                                SwatchCluster(colors: playlistColors(for: playlist))
                                                Text(playlistSubtitle(for: playlist))
                                                    .font(.subheadline)
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(1)
                                            }
                                        }
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(.vertical, 2)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityHint(playlist.autoEnabled ? "Seasonal schedule is on" : "")

                                if !lights.isEmpty {
                                    Button {
                                        playFeedback += 1
                                        Task { await playPlaylist(playlist) }
                                    } label: {
                                        Image(systemName: "play.fill")
                                            .font(.caption.weight(.semibold))
                                    }
                                    .buttonStyle(.bordered)
                                    .buttonBorderShape(.circle)
                                    .controlSize(.small)
                                    .accessibilityLabel("Play \(playlist.name) on all lights")
                                }
                            }
                        }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .overlay {
                if !loaded && problem == nil {
                    ProgressView("Loading playlists…")
                } else if loaded && playlists.isEmpty && problem == nil {
                    ContentUnavailableView {
                        Label("No Playlists", systemImage: "music.note.list")
                    } description: {
                        Text("Create a playlist to cycle through effects and presets automatically.")
                    } actions: {
                        Button("New Playlist") { editor = EditablePlaylist() }
                            .buttonStyle(.borderedProminent)
                    }
                }
            }
            .navigationTitle("Playlists")
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button("New Playlist", systemImage: "plus") { editor = EditablePlaylist() }
                        .disabled(!loaded || problem != nil)
                }
            }
            .sheet(item: $editor) { playlist in
                PlaylistEditor(playlist: playlist, effects: effects, presets: presets, lights: lights) { saved in
                    if let index = playlists.firstIndex(where: { $0.id == saved.id }) {
                        playlists[index] = saved
                    } else {
                        playlists.append(saved)
                    }
                    // Also refresh any server-derived names/state the editor uses.
                    Task { await load() }
                }
            }
            .task { await load() }
            .refreshable { await load() }
            .sensoryFeedback(.impact(weight: .light), trigger: playFeedback)
            .safeAreaInset(edge: .bottom) {
                if let playingToast {
                    Label(playingToast, systemImage: "checkmark.circle.fill")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(.primary)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .background(.ultraThinMaterial, in: Capsule())
                        .shadow(color: .black.opacity(0.14), radius: 8, y: 3)
                        .padding(.bottom, 12)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
        }
    }

    private func playlistColors(for playlist: EditablePlaylist) -> [Color] {
        if playlist.entries.isEmpty {
            return [EffectPalette.tint(for: playlist.name)]
        }
        let names: [String] = playlist.entries.prefix(4).map { entry in
            if let presetID = entry.presetId,
               let preset = presets.first(where: { $0.id == presetID }) {
                return preset.name
            }
            if let effect = effects.first(where: { $0.id == entry.scriptId }) {
                return effect.name
            }
            return entry.scriptId
        }
        return names.map { EffectPalette.tint(for: $0) }
    }

    private func playlistSubtitle(for playlist: EditablePlaylist) -> String {
        let count = playlist.entries.count == 1 ? "1 effect" : "\(playlist.entries.count) effects"
        return playlist.shuffle ? "\(count) · Shuffle" : count
    }

    private func playPlaylist(_ playlist: EditablePlaylist) async {
        guard let client = model.client, !playlist.id.isEmpty else { return }
        var played = 0
        for light in lights {
            do {
                try await client.setPlaylist(light: light.id, playlistId: playlist.id)
                played += 1
            } catch {
                problem = model.explain(error)
            }
        }
        if played > 0 {
            withAnimation(.snappy(duration: 0.22)) {
                playingToast = "Playing \(playlist.name)"
            }
            try? await Task.sleep(for: .seconds(2.2))
            withAnimation(.easeOut(duration: 0.25)) {
                if playingToast == "Playing \(playlist.name)" {
                    playingToast = nil
                }
            }
        }
    }

    private func load() async {
        guard let client = model.client else { return }
        do {
            async let list = client.editablePlaylists()
            async let snapshot = client.playlistLibraryContext()
            let (newPlaylists, state) = try await (list, snapshot)
            playlists = newPlaylists
            effects = state.scripts.filter { $0.kind == "effect" }
                .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
            presets = state.presets ?? []
            lights = state.fixtures.map(\.fixture)
            problem = nil
        } catch {
            problem = model.explain(error)
        }
        loaded = true
    }
}

private struct PlaylistEditor: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State var playlist: EditablePlaylist
    let effects: [Script]
    let presets: [PlaylistLibraryContext.Preset]
    let lights: [Light.Fixture]
    let onSaved: (EditablePlaylist) -> Void
    @State private var choosingEffect = false
    @State private var choosingPreset = false
    @State private var saving = false
    @State private var problem: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Name", text: $playlist.name, prompt: Text("Playlist name"))
                        .textInputAutocapitalization(.words)
                    Toggle("Shuffle", isOn: $playlist.shuffle)
                }
                Section {
                    ForEach(Array(playlist.entries.enumerated()), id: \.element.id) { index, entry in
                        NavigationLink {
                            entryDetails(index)
                        } label: {
                            LabeledContent(effectName(entry), value: durationLabel(entry))
                        }
                        .contextMenu {
                            Button("Move Up", systemImage: "arrow.up") { playlist.entries.swapAt(index, index - 1) }
                                .disabled(index == 0)
                            Button("Move Down", systemImage: "arrow.down") { playlist.entries.swapAt(index, index + 1) }
                                .disabled(index == playlist.entries.count - 1)
                            Button("Remove", systemImage: "trash", role: .destructive) {
                                playlist.entries.remove(at: index)
                            }
                        }
                    }
                    .onDelete { playlist.entries.remove(atOffsets: $0) }
                    .onMove { playlist.entries.move(fromOffsets: $0, toOffset: $1) }
                    Button("Add Effect", systemImage: "plus") { choosingEffect = true }
                        .disabled(effects.isEmpty)
                    if !presets.isEmpty {
                        Button("Add Preset", systemImage: "bookmark") { choosingPreset = true }
                    }
                } header: {
                    HStack {
                        Text("Effects")
                        Spacer()
                        if playlist.entries.count > 1 { EditButton().textCase(nil) }
                    }
                }
                scheduleSection
                if let problem {
                    Section { Label(problem, systemImage: "exclamationmark.circle").foregroundStyle(.red) }
                }
            }
            .disabled(saving)
            .navigationTitle(playlist.id.isEmpty ? "New Playlist" : "Edit Playlist")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving { ProgressView().accessibilityLabel("Saving playlist") }
                    else {
                        Button("Save", action: save)
                            .disabled(playlist.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || playlist.entries.isEmpty)
                    }
                }
            }
            .navigationDestination(isPresented: $choosingEffect) {
                EffectPicker(effects: effects, light: nil, addingToPlaylist: true) { effect in
                    playlist.entries.append(EditablePlaylistEntry(scriptId: effect.id))
                    choosingEffect = false
                }
            }
            .navigationDestination(isPresented: $choosingPreset) {
                List(presets) { preset in
                    Button(preset.name) {
                        playlist.entries.append(EditablePlaylistEntry(
                            scriptId: preset.look.scriptId, presetId: preset.id
                        ))
                        choosingPreset = false
                    }
                }
                .navigationTitle("Add Preset")
            }
        }
        .interactiveDismissDisabled(saving)
    }

    @ViewBuilder private var scheduleSection: some View {
        Section {
            if playlist.season == .holiday {
                LabeledContent("Season", value: "Holiday dates")
            } else {
                Toggle("Set annual dates", isOn: Binding(
                    get: { playlist.season != nil },
                    set: {
                        playlist.season = $0 ? .annual(from: "12-01", to: "12-31") : nil
                        if !$0 { playlist.autoEnabled = false }
                    }
                ))
            }
            if case .annual(let from, let to) = playlist.season {
                AnnualDateRow(title: "From", value: from) { playlist.season = .annual(from: $0, to: to) }
                AnnualDateRow(title: "Through", value: to) { playlist.season = .annual(from: from, to: $0) }
            }
            if playlist.season != nil {
                Toggle("Start Automatically", isOn: $playlist.autoEnabled)
                if playlist.autoEnabled {
                    Toggle("All Lights", isOn: Binding(
                        get: { playlist.lights == nil },
                        set: { playlist.lights = $0 ? nil : Set(lights.map(\.id)) }
                    ))
                    if playlist.lights != nil {
                        ForEach(lights, id: \.id) { light in
                            Toggle(light.name, isOn: Binding(
                                get: { playlist.lights?.contains(light.id) ?? false },
                                set: { on in
                                    if on { playlist.lights?.insert(light.id) }
                                    else { playlist.lights?.remove(light.id) }
                                }
                            ))
                        }
                    }
                }
            }
        } header: {
            Text("Seasonal Schedule")
        } footer: {
            Text(scheduleFooter)
        }
    }

    private var scheduleFooter: String {
        let base = "Repeats yearly without turning lights on or off. A new schedule starts with the next window if the current one has already begun."
        return playlist.season == .holiday ? "Edit holiday dates on the web. " + base : base
    }

    private func effectName(_ entry: EditablePlaylistEntry) -> String {
        if let id = entry.presetId, let preset = presets.first(where: { $0.id == id }) { return preset.name }
        return effects.first(where: { $0.id == entry.scriptId })?.name ?? entry.scriptId
    }

    private func durationLabel(_ entry: EditablePlaylistEntry) -> String {
        if !entry.enabled { return "Skipped" }
        return "\(entry.durationS.formatted()) sec"
    }

    private func entryDetails(_ index: Int) -> some View {
        Form {
            if playlist.entries.indices.contains(index) {
                let entry = playlist.entries[index]
                Section {
                    Toggle("Play This Effect", isOn: $playlist.entries[index].enabled)
                    TextField("Seconds", value: $playlist.entries[index].durationS, format: .number)
                        .keyboardType(.decimalPad)
                } footer: {
                    Text("An effect can play for 1 second to 24 hours.")
                }
                .navigationTitle(effectName(entry))
            }
        }
        .navigationBarTitleDisplayMode(.inline)
    }

    private func save() {
        guard !saving, let client = model.client else { return }
        guard playlist.entries.allSatisfy({ (1...86_400).contains($0.durationS) }) else {
            problem = "Each effect needs a duration of 1 second to 24 hours."
            return
        }
        saving = true
        problem = nil
        Task {
            defer { saving = false }
            do {
                onSaved(try await client.savePlaylist(playlist))
                dismiss()
            } catch {
                problem = model.explain(error)
            }
        }
    }
}

private struct AnnualDateRow: View {
    let title: String
    let value: String
    let onChange: (String) -> Void

    private static let days = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    private var parts: [Int] { value.split(separator: "-").compactMap { Int($0) } }
    private var month: Int { parts.first.flatMap { (1...12).contains($0) ? $0 : nil } ?? 1 }
    private var day: Int { min(parts.last ?? 1, Self.days[month - 1]) }

    var body: some View {
        LabeledContent(title) {
            Picker("\(title) Month", selection: Binding(get: { month }, set: { set(month: $0, day: day) })) {
                ForEach(1...12, id: \.self) { Text(Calendar(identifier: .gregorian).shortMonthSymbols[$0 - 1]).tag($0) }
            }
            Picker("\(title) Day", selection: Binding(get: { day }, set: { set(month: month, day: $0) })) {
                ForEach(1...Self.days[month - 1], id: \.self) { Text("\($0)").tag($0) }
            }
        }
    }

    private func set(month: Int, day: Int) {
        onChange(String(format: "%02d-%02d", month, min(day, Self.days[month - 1])))
    }
}
