import GlimmerKit
import SwiftUI

struct MapsScreen: View {
    @EnvironmentObject private var model: AppModel
    @State private var maps: [MapSummary] = []
    @State private var problem: String?
    @State private var loaded = false
    @State private var adding = false
    @State private var path: [String] = []

    var body: some View {
        NavigationStack(path: $path) {
            List {
                if let problem {
                    Section {
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .font(.subheadline)
                            .foregroundStyle(.red)
                    }
                }
                if !maps.isEmpty {
                    Section {
                        ForEach(maps) { map in
                            NavigationLink(value: map.id) {
                                HStack(spacing: 12) {
                                    Image(systemName: map.applied ? "cube.transparent.fill" : "cube.transparent")
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(map.applied ? Color.accentColor : Color.secondary)
                                        .frame(width: 34, height: 34)
                                        .background(
                                            map.applied ? Color.accentColor.opacity(0.15) : Color(uiColor: .tertiarySystemFill),
                                            in: Circle()
                                        )
                                    VStack(alignment: .leading, spacing: 2) {
                                        HStack(spacing: 6) {
                                            Text(map.name)
                                                .font(.body.weight(.medium))
                                            if map.applied {
                                                Text("Active")
                                                    .font(.caption2.weight(.semibold))
                                                    .foregroundStyle(Color.accentColor)
                                                    .padding(.horizontal, 6)
                                                    .padding(.vertical, 2)
                                                    .background(Color.accentColor.opacity(0.14), in: Capsule())
                                            }
                                        }
                                        Text(map.devices.map(\.name).joined(separator: ", "))
                                            .font(.subheadline)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                    }
                                }
                                .padding(.vertical, 2)
                            }
                        }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .overlay {
                if !loaded && problem == nil {
                    ProgressView("Loading spaces…")
                } else if loaded && maps.isEmpty && problem == nil {
                    ContentUnavailableView {
                        Label("No Spaces Yet", systemImage: "cube.transparent")
                    } description: {
                        Text("Group strings into a space to play effects and playlists together—and optionally scan them in 3D.")
                    } actions: {
                        Button("New Space") { adding = true }
                            .buttonStyle(.borderedProminent)
                    }
                }
            }
            .navigationTitle("Spaces")
            .navigationDestination(for: String.self) { id in
                MapScreen(id: id) { Task { await load() } }
            }
            .toolbar {
                Button { adding = true } label: { Image(systemName: "plus") }
                    .accessibilityLabel("New Space")
            }
            .sheet(isPresented: $adding) {
                NewMapSheet { made in
                    adding = false
                    Task { await load() }
                    path = [made.id]
                }
            }
            .refreshable { await load() }
            .task { await load() }
            #if DEBUG
                // For trying the screens in the simulator.
                .onAppear {
                    let env = ProcessInfo.processInfo.environment
                    if let id = env["GLIMMER_DEBUG_MAP"], path.isEmpty { path = [id] }
                    if env["GLIMMER_DEBUG_NEW_MAP"] != nil { adding = true }
                }
            #endif
        }
    }

    private func statColumn(title: String, value: String) -> some View {
        VStack(spacing: 2) {
            Text(value)
                .font(.headline.monospacedDigit())
            Text(title)
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
    }

    private func load() async {
        do {
            maps = try await model.client?.maps() ?? []
            problem = nil
        } catch {
            problem = model.explain(error)
        }
        loaded = true
    }
}

/// How much of a map is known, in words.
func progress(of map: MapDetail) -> String {
    if map.views.isEmpty { return "Not scanned yet." }
    if map.counts.crossed == 0 {
        return "\(map.counts.flat) of \(map.ledCount) LEDs seen from one spot. Scan from another, a few steps to the side, to place them in space."
    }
    var text = "\(map.counts.crossed) of \(map.ledCount) LEDs placed in space"
    if map.counts.ray > 0 { text += ", \(map.counts.ray) seen from one spot only" }
    let rest = map.counts.between + map.counts.unknown
    if rest > 0 { text += ", \(rest) filled in from their neighbours" }
    return text + "."
}

/// Naming a new map and picking the strings it covers.
struct NewMapSheet: View {
    let made: (MapDetail) -> Void
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var strings: [SpaceString] = []
    @State private var picked: Set<String> = []
    @State private var problem: String?
    @State private var busy = false

    var body: some View {
        NavigationStack {
            Form {
                Section("Name") {
                    TextField("Front yard", text: $name)
                }
                Section {
                    ForEach(strings) { string in
                        let controller = string.controller
                        let usable = controller.enabled && controller.ledCount > 0
                        HStack(spacing: 12) {
                            Button {
                                Task {
                                    do {
                                        try await model.client?.identify(device: string.id)
                                    } catch {
                                        problem = model.explain(error)
                                    }
                                }
                            } label: {
                                Image(systemName: "lightbulb.max.fill")
                                    .foregroundStyle(usable ? .red : .secondary)
                            }
                            .buttonStyle(.borderless)
                            .disabled(!usable)
                            .accessibilityLabel("Identify \(string.name)")
                            Toggle(isOn: Binding(
                                get: { picked.contains(string.id) },
                                set: { on in if on { picked.insert(string.id) } else { picked.remove(string.id) } }
                            )) {
                                VStack(alignment: .leading) {
                                    Text(string.name)
                                    Text(!controller.enabled ? "Disabled" : controller.ledCount > 0
                                         ? "\(controller.ledCount) LEDs" + (string.lightNames.count > 1 ? " · Shared controller" : "")
                                         : "Not read yet")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            .disabled(!usable)
                        }
                    }
                    if strings.isEmpty {
                        Text("No Twinkly strings yet. Add one first.").foregroundStyle(.secondary)
                    }
                } header: {
                    Text("Strings")
                } footer: {
                    Text("Every string you want to act as one. They can't be changed once the map is scanned.")
                }
                if let problem {
                    Section { Text(problem).foregroundStyle(.red) }
                }
            }
            .navigationTitle("New Space")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Create") { Task { await create() } }
                        .disabled(busy || picked.isEmpty || name.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .task {
                do {
                    strings = try await model.client?.state().spaceStrings ?? []
                } catch {
                    problem = model.explain(error)
                }
            }
        }
    }

    private func create() async {
        busy = true
        defer { busy = false }
        do {
            // In the order the strings are listed.
            let ids = strings.map(\.id).filter(picked.contains)
            if let map = try await model.client?.createMap(name: name.trimmingCharacters(in: .whitespaces), strings: ids) {
                made(map)
            }
        } catch {
            problem = model.explain(error)
        }
    }
}

struct MapScreen: View {
    let id: String
    /// Called when the map was deleted or changed in a way the list shows.
    var changed: () -> Void = {}
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var deleting = false
    @State private var map: MapDetail?
    @State private var problem: String?
    @State private var scanning = false
    @State private var showing = false
    @State private var cloudStyle: LedCloud.Style = .luminous
    /// Kept on MapScreen so closing ScanScreen to inspect the 3D cloud and
    /// adding another angle preserves the same ARKit tracking session.
    @StateObject private var camera = Camera()

    var body: some View {
        List {
            if let problem {
                Section {
                    Label(problem, systemImage: "exclamationmark.triangle.fill")
                        .font(.subheadline)
                        .foregroundStyle(.red)
                }
            }
            if let map {
                let hasPlacedCloud = map.leds?.contains(where: \.placed) == true
                if hasPlacedCloud {
                    let placedCount = map.counts.crossed > 0 ? map.counts.crossed : map.counts.flat
                    Section {
                        MapSpaceView(map: map, style: cloudStyle)
                            .frame(height: 300)
                            .overlay(alignment: .topLeading) {
                                Text("\(placedCount)/\(map.ledCount) placed · \(map.views.count) \(map.views.count == 1 ? "angle" : "angles")")
                                    .font(.caption.weight(.medium).monospacedDigit())
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 5)
                                    .background(.ultraThinMaterial, in: Capsule())
                                    .padding(12)
                            }
                            .overlay(alignment: .topTrailing) {
                                if let span = map.spanM {
                                    Text(String(format: "%.1f m", span))
                                        .font(.caption.weight(.medium).monospacedDigit())
                                        .padding(.horizontal, 10)
                                        .padding(.vertical, 5)
                                        .background(.ultraThinMaterial, in: Capsule())
                                        .padding(12)
                                }
                            }
                            .listRowInsets(EdgeInsets())

                        Picker("Preview Style", selection: $cloudStyle) {
                            Text("Luminous").tag(LedCloud.Style.luminous)
                            Text("Confidence").tag(LedCloud.Style.confidence)
                        }
                        .pickerStyle(.segmented)
                    } footer: {
                        Text(cloudStyle == .confidence
                             ? "Drag to orbit, pinch to zoom. Green LEDs are pinned in 3D; red and amber benefit from another scan angle."
                             : "Drag to orbit, pinch to zoom. Switch to Confidence to inspect per-LED 3D accuracy.")
                    }
                }

                // Playback (always available for custom groups, upgraded by 3D map)
                Section("Playback") {
                    NavigationLink {
                        MapPlaybackScreen(mapID: id)
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "sparkles")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.white)
                                .frame(width: 30, height: 30)
                                .background(Color.accentColor.gradient, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Play Effects & Playlists")
                                    .font(.body.weight(.medium))
                                Text("\(map.devices.count) \(map.devices.count == 1 ? "string" : "strings") · \(map.ledCount) LEDs")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    if !map.views.isEmpty {
                        Toggle("Use 3D Spatial Map", isOn: Binding(get: { map.applied }, set: { on in Task { await use(on) } }))
                    }
                }

                // 3D Mapping & Angles
                Section {
                    if !map.views.isEmpty && !hasPlacedCloud {
                        HStack(spacing: 0) {
                            statColumn(
                                title: "Placed",
                                value: map.counts.crossed > 0
                                    ? "\(map.counts.crossed)/\(map.ledCount)"
                                    : "\(map.counts.flat)/\(map.ledCount)"
                            )
                            Divider().frame(height: 28)
                            statColumn(title: "Angles", value: "\(map.views.count)")
                            if let span = map.spanM {
                                Divider().frame(height: 28)
                                statColumn(title: "Span", value: String(format: "%.1f m", span))
                            }
                        }
                        .padding(.vertical, 4)
                    }
                    if let trouble = map.problem {
                        Label(trouble, systemImage: "exclamationmark.circle")
                            .font(.subheadline)
                            .foregroundStyle(.orange)
                    }
                    Button {
                        showing = false
                        scanning = true
                    } label: {
                        Label(map.views.isEmpty ? "Scan First Angle" : "Scan Another Angle", systemImage: "camera.viewfinder")
                            .fontWeight(.medium)
                    }
                    ForEach(Array(map.views.enumerated()), id: \.element.id) { index, view in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Angle \(index + 1)")
                                    .font(.body.weight(.medium))
                                Text(Date(timeIntervalSince1970: TimeInterval(view.created)), format: .dateTime.month().day().hour().minute())
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text("\(view.seen) LEDs")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                        }
                        .swipeActions {
                            Button("Remove", role: .destructive) { Task { await remove(view.id) } }
                        }
                    }
                    if !map.views.isEmpty {
                        Toggle("Show Confidence on Lights", isOn: Binding(get: { showing }, set: { on in Task { await show(on) } }))
                    }
                } header: {
                    Text("3D Mapping")
                } footer: {
                    Text(map.views.isEmpty
                         ? "Scan from 2 or more spots around the lights so effects animate across all strings in 3D space."
                         : "Hold steady for ~3 seconds per angle. Green LEDs are pinned down; swipe an angle to remove it.")
                }

                Section {
                    Button("Delete Space", role: .destructive) { deleting = true }
                }
            }
        }
        .listStyle(.insetGrouped)
        .overlay {
            if map == nil && problem == nil {
                ProgressView("Loading space…")
            }
        }
        .navigationTitle(map?.name ?? "Space")
        .navigationBarTitleDisplayMode(.inline)
        .confirmationDialog("Delete this space and its scans?", isPresented: $deleting, titleVisibility: .visible) {
            Button("Delete", role: .destructive) {
                Task {
                    do {
                        try await model.client?.deleteMap(id)
                        changed()
                        dismiss()
                    } catch {
                        problem = model.explain(error)
                    }
                }
            }
        }
        .refreshable { await load() }
        .task { await load() }
        .onDisappear { camera.stop() }
        .fullScreenCover(isPresented: $scanning) {
            if let map, let client = model.client {
                ScanScreen(map: map, client: client, camera: camera) { result in
                    if let latest = result?.map {
                        self.map = latest
                        showing = (result?.found ?? 0) > 0
                        changed()
                    }
                    scanning = false
                }
            }
        }
    }

    private func statColumn(title: String, value: String) -> some View {
        VStack(spacing: 2) {
            Text(value)
                .font(.headline.monospacedDigit())
            Text(title)
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
    }

    private func load() async {
        do {
            map = try await model.client?.map(id)
            problem = nil
        } catch {
            problem = model.explain(error)
        }
    }

    private func remove(_ angle: String) async {
        do {
            map = try await model.client?.removeAngle(map: id, view: angle)
            changed()
        } catch {
            problem = model.explain(error)
        }
    }

    private func show(_ on: Bool) async {
        do {
            try await model.client?.showQuality(map: id, on: on)
            showing = on
        } catch {
            problem = model.explain(error)
        }
    }

    private func use(_ on: Bool) async {
        do {
            map = try await model.client?.useMap(id, on)
        } catch {
            problem = model.explain(error)
        }
    }
}
