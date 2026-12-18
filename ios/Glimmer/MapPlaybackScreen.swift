import GlimmerKit
import SwiftUI

struct MapPlaybackScreen: View {
    let mapID: String

    @EnvironmentObject private var model: AppModel
    @State private var target: MapPlaybackTarget?
    @State private var catalogue: AppState?
    @State private var feedback: String?
    @State private var problem: String?
    @State private var sending = false
    @State private var confirmingActivation = false

    var body: some View {
        List {
            if let problem {
                Section {
                    Label(problem, systemImage: "exclamationmark.triangle.fill")
                        .font(.subheadline)
                        .foregroundStyle(.red)
                }
            }
            if let target, let catalogue {
                if !target.map.applied && !target.map.views.isEmpty {
                    Section {
                        Button("Enable 3D Spatial Map", systemImage: "cube.transparent") { confirmingActivation = true }
                            .disabled(sending)
                    } footer: {
                        Text("Turn on the 3D map so effects flow seamlessly across all strings in space.")
                    }
                }
                Section {
                    let effects = catalogue.scripts.filter { $0.kind == "effect" }
                        .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
                    NavigationLink {
                        EffectPicker(effects: effects, light: nil) { effect in
                            try await play(.effect(effect), target)
                        }
                        .safeAreaInset(edge: .bottom) {
                            if let feedback {
                                Label(feedback, systemImage: "checkmark.circle.fill")
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(.primary)
                                    .padding(.horizontal, 16)
                                    .padding(.vertical, 10)
                                    .background(.ultraThinMaterial, in: Capsule())
                                    .shadow(color: .black.opacity(0.15), radius: 8, y: 3)
                                    .padding(.bottom, 12)
                            }
                        }
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "sparkles")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.white)
                                .frame(width: 30, height: 30)
                                .background(Color.accentColor.gradient, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            Text("Browse Effects")
                                .font(.body.weight(.medium))
                        }
                        .padding(.vertical, 2)
                    }
                    if let playlists = catalogue.playlists, !playlists.isEmpty {
                        NavigationLink {
                            looks("Playlists", items: playlists.map(MapLook.playlist), target: target)
                        } label: {
                            Label("Playlists", systemImage: "music.note.list")
                        }
                        .disabled(!target.canSyncPlaylist)
                        if !target.canSyncPlaylist {
                            Text("Update your server to keep playlists in sync across mapped lights.")
                                .font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                    if let presets = catalogue.presets, !presets.isEmpty {
                        NavigationLink {
                            looks("Presets", items: presets.map(MapLook.preset), target: target)
                        } label: {
                            Label("Presets", systemImage: "bookmark")
                        }
                    }
                } header: {
                    Text("Playback")
                } footer: {
                    Text(target.map.applied
                         ? "Plays across all enabled lights in this space as one synchronized 3D canvas."
                         : "Plays across all enabled lights in this space together.")
                }
                .disabled(sending || target.lights.isEmpty)

                Section("Included Lights") {
                    ForEach(target.lights) { light in
                        Label(light.fixture.name, systemImage: "lightbulb.fill")
                    }
                    if target.lights.isEmpty {
                        Text("No enabled lights").foregroundStyle(.secondary)
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .overlay {
            if target == nil && problem == nil {
                ProgressView("Loading map…")
            }
        }
        .safeAreaInset(edge: .bottom) {
            if let feedback {
                Label(feedback, systemImage: "checkmark.circle.fill")
                    .font(.subheadline.weight(.medium))
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(.ultraThinMaterial, in: Capsule())
                    .shadow(color: .black.opacity(0.15), radius: 8, y: 3)
                    .padding(.bottom, 12)
            }
        }
        .navigationTitle(target?.map.name ?? "Mapped Space")
        .navigationBarTitleDisplayMode(.inline)
        .confirmationDialog("Use this map?", isPresented: $confirmingActivation, titleVisibility: .visible) {
            Button("Use Map") { Task { await activate() } }
        } message: {
            Text("If these lights are shared with another active map, Tinsel will switch them to this map.")
        }
        .task { await load() }
        .refreshable { await load() }
    }

    private func looks(_ title: String, items: [MapLook], target: MapPlaybackTarget) -> some View {
        List {
            if let feedback { Text(feedback).foregroundStyle(.secondary) }
            if let problem { Text(problem).foregroundStyle(.red) }
            Section(target.map.name) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    Button(item.name) {
                        Task { try? await play(item, target) }
                    }
                }
            }
            .disabled(sending)
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
    }

    private func load() async {
        guard let client = model.client, !sending else { return }
        do {
            let (target, catalogue) = try await client.mapPlaybackTarget(mapID: mapID)
            self.target = target
            self.catalogue = catalogue
            problem = nil
        } catch where !Task.isCancelled {
            problem = model.explain(error)
        } catch {}
    }

    private func activate() async {
        guard let client = model.client, !sending else { return }
        sending = true
        problem = nil
        do {
            _ = try await client.useMap(mapID, true)
            sending = false
            await load()
        } catch {
            sending = false
            problem = model.explain(error)
        }
    }

    private func play(_ look: MapLook, _ target: MapPlaybackTarget) async throws {
        guard let client = model.client, !sending else { throw CancellationError() }
        sending = true
        feedback = nil
        problem = nil
        defer { sending = false }
        do {
            let outcome = try await client.play(on: target, look: look)
            feedback = outcome.message
            if outcome.accepted != outcome.total { throw MapPartial(message: outcome.message) }
        } catch {
            feedback = nil
            problem = model.explain(error)
            throw error
        }
    }
}

private struct MapPartial: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}
