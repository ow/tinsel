import GlimmerKit
import SwiftUI

/// Home tab: every light with live status, active effect/brightness,
/// one-swipe Identify, and quick power toggles.
struct LightsScreen: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var live = LiveLightStatus()
    @State private var disabledControllers: Set<String> = []
    @State private var loadSequence = 0
    @State private var lights: [Light] = []
    @State private var effects: [Script] = []
    @State private var presets: [Preset] = []
    @State private var playlists: [Playlist] = []
    @State private var problem: String?
    @State private var loaded = false
    @State private var showingAdd = false
    @State private var toggleFeedback = 0
    @State private var masterBrightness: Double = 1.0
    @State private var identifyingDeviceId: String?

    var body: some View {
        NavigationStack {
            List {
                if let problem {
                    Section {
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .font(.subheadline)
                            .foregroundStyle(.red)
                    }
                }
                if lights.count > 1 {
                    let anyOn = lights.contains { light in
                        let single = lights.filter { $0.fixture.deviceId == light.fixture.deviceId }.count == 1
                        let avail = LightAvailability(
                            light: light, live: live,
                            disabled: disabledControllers.contains(light.fixture.deviceId),
                            singleLightController: single
                        )
                        return avail?.power ?? light.state.power
                    }
                    Section {
                        HStack(spacing: 12) {
                            NavigationLink {
                                LightDetailScreen(
                                    light: $lights[0],
                                    allLightIds: lights.map(\.id),
                                    effects: effects,
                                    presets: presets,
                                    playlists: playlists,
                                    live: live,
                                    controllerDisabled: false,
                                    singleLightController: false,
                                    initialApplyToAll: true,
                                    onUpdated: { Task { await load() } }
                                )
                            } label: {
                                HStack(spacing: 12) {
                                    Image(systemName: anyOn ? "lightbulb.2.fill" : "lightbulb.2")
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(anyOn ? Color.accentColor : Color.secondary)
                                        .frame(width: 34, height: 34)
                                        .background(
                                            anyOn ? Color.accentColor.opacity(0.15) : Color(uiColor: .tertiarySystemFill),
                                            in: Circle()
                                        )
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("All Lights")
                                            .font(.body.weight(.semibold))
                                        let onCount = lights.filter { $0.state.power }.count
                                        Text(onCount == 0 ? "All off" : "\(onCount) of \(lights.count) on")
                                            .font(.subheadline)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                .padding(.vertical, 2)
                            }
                            Toggle("Power for all lights", isOn: Binding(
                                get: { anyOn },
                                set: { on in
                                    toggleFeedback += 1
                                    for i in lights.indices { lights[i].state.power = on }
                                    Task { await setAll(on) }
                                }
                            ))
                            .labelsHidden()
                        }

                        if anyOn {
                            HStack(spacing: 10) {
                                Image(systemName: "sun.min")
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                                Slider(value: $masterBrightness, in: 0.05...1.0, step: 0.05) { editing in
                                    if !editing {
                                        for i in lights.indices {
                                            lights[i].state.power = true
                                            lights[i].state.brightness = masterBrightness
                                        }
                                        Task { await setAllBrightness(masterBrightness) }
                                    }
                                }
                                .accessibilityLabel("Master Brightness")
                                Image(systemName: "sun.max.fill")
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                                Text("\(Int((masterBrightness * 100).rounded()))%")
                                    .font(.footnote.monospacedDigit())
                                    .foregroundStyle(.secondary)
                                    .frame(width: 36, alignment: .trailing)
                            }
                            .padding(.vertical, 1)
                        }
                    }
                }
                if !lights.isEmpty {
                    Section {
                        ForEach($lights) { $light in
                            let singleLightController = lights.filter {
                                $0.fixture.deviceId == light.fixture.deviceId
                            }.count == 1
                            let availability = LightAvailability(
                                light: light,
                                live: live,
                                disabled: disabledControllers.contains(light.fixture.deviceId),
                                singleLightController: singleLightController
                            )
                            lightRow(
                                light: $light,
                                availability: availability,
                                singleLightController: singleLightController
                            )
                        }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .overlay {
                if !loaded && problem == nil {
                    ProgressView("Loading lights…")
                } else if loaded && lights.isEmpty && problem == nil {
                    ContentUnavailableView {
                        Label("No Lights Yet", systemImage: "lightbulb")
                    } description: {
                        Text("Add your Twinkly strings or LIFX bulbs to control them in Tinsel.")
                    } actions: {
                        Button("Add Lights") { showingAdd = true }
                            .buttonStyle(.borderedProminent)
                    }
                }
            }
            .safeAreaInset(edge: .top) {
                if loaded && live.connection != .live {
                    HStack(spacing: 6) {
                        Image(systemName: "wifi.exclamationmark")
                        Text(live.connection == .connecting ? "Connecting…" : "Reconnecting…")
                    }
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(.ultraThinMaterial, in: Capsule())
                    .padding(.top, 4)
                }
            }
            .navigationTitle("Lights")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Menu {
                        if let user = model.user {
                            Text("Signed in as \(user)")
                        }
                        Button("Unlink This Phone", systemImage: "rectangle.portrait.and.arrow.right", role: .destructive) {
                            model.unlink()
                        }
                    } label: {
                        Label("Account", systemImage: "person.crop.circle")
                            .labelStyle(.iconOnly)
                    }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button("Add Lights", systemImage: "plus") { showingAdd = true }
                        .labelStyle(.iconOnly)
                }
            }
            .sheet(isPresented: $showingAdd, onDismiss: { Task { await load() } }) {
                AddStringScreen()
            }
            .refreshable { await load() }
            .sensoryFeedback(.impact(weight: .light), trigger: toggleFeedback)
        }
        .task(id: scenePhase) {
            guard scenePhase == .active, let client = model.client else { return }
            await live.run(client: client, refresh: { await load() }, onSignedOut: { _ = model.explain($0) })
        }
    }

    @ViewBuilder
    private func lightRow(
        light: Binding<Light>,
        availability: LightAvailability?,
        singleLightController: Bool
    ) -> some View {
        let item = light.wrappedValue
        let isOn = availability?.power ?? item.state.power
        let lookName = activeLookName(for: item)
        let isIdentifying = identifyingDeviceId == item.fixture.deviceId

        HStack(spacing: 12) {
            NavigationLink {
                LightDetailScreen(
                    light: light,
                    allLightIds: lights.map(\.id),
                    effects: effects,
                    presets: presets,
                    playlists: playlists,
                    live: live,
                    controllerDisabled: disabledControllers.contains(item.fixture.deviceId),
                    singleLightController: singleLightController,
                    onUpdated: { Task { await load() } }
                )
            } label: {
                HStack(spacing: 12) {
                    statusBadge(
                        availability: availability,
                        fallbackOn: isOn,
                        lookName: lookName,
                        brightness: item.state.brightness,
                        identifying: isIdentifying
                    )
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.fixture.name)
                            .font(.body.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Text(isIdentifying ? "Flashing red…" : subtitle(for: item, availability: availability))
                            .font(.subheadline)
                            .foregroundStyle(isIdentifying ? .red : (availability == .unreachable ? .orange : .secondary))
                            .lineLimit(1)
                    }
                }
                .padding(.vertical, 2)
            }

            if availability?.canToggle != false {
                Toggle("Power for \(item.fixture.name)", isOn: Binding(
                    get: { availability?.power ?? item.state.power },
                    set: { on in
                        light.wrappedValue.state.power = on
                        toggleFeedback += 1
                        Task { await set(item.id, on) }
                    }
                ))
                .labelsHidden()
            }
        }
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            if availability != .disabled {
                Button("Identify", systemImage: "lightbulb.max.fill") {
                    Task { await identify(item.fixture.deviceId) }
                }
                .tint(.red)
            }
        }
        .contextMenu {
            if availability != .disabled {
                Button("Identify (Flash Red)", systemImage: "lightbulb.max.fill") {
                    Task { await identify(item.fixture.deviceId) }
                }
            }
        }
    }

    @ViewBuilder
    private func statusBadge(
        availability: LightAvailability?,
        fallbackOn: Bool,
        lookName: String,
        brightness: Double,
        identifying: Bool
    ) -> some View {
        let isLit: Bool = switch availability {
        case .on: true
        case .off, .unreachable, .disabled: false
        case .checking, .unknown, nil: fallbackOn
        }
        let symbol: String = switch availability {
        case .unreachable: "wifi.slash"
        case .disabled: "pause.fill"
        default: isLit || identifying ? "lightbulb.fill" : "lightbulb"
        }
        let tint: Color = if identifying {
            .red
        } else if availability == .unreachable {
            .orange
        } else if isLit {
            EffectPalette.tint(for: lookName)
        } else {
            .secondary
        }
        let bg: Color = (identifying || isLit || availability == .unreachable)
            ? tint.opacity(0.16)
            : Color(uiColor: .tertiarySystemFill)

        Image(systemName: symbol)
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(tint)
            .symbolEffect(.pulse.byLayer, isActive: identifying)
            .frame(width: 34, height: 34)
            .background(bg, in: Circle())
            .accessibilityHidden(true)
    }

    private func subtitle(for light: Light, availability: LightAvailability?) -> String {
        switch availability {
        case .off:
            return "Off"
        case .unreachable:
            return "Unreachable"
        case .disabled:
            return "Disabled"
        case .checking:
            return "Checking…"
        case .unknown:
            return "Status unavailable"
        case .on, nil:
            if availability == nil && !light.state.power {
                return "Off"
            }
            let active = activeLookName(for: light)
            let pct = Int((light.state.brightness * 100).rounded())
            return active.isEmpty ? "On · \(pct)%" : "\(active) · \(pct)%"
        }
    }

    private func activeLookName(for light: Light) -> String {
        if let playlistID = light.state.playlistId,
           let name = playlists.first(where: { $0.id == playlistID })?.name {
            return name
        }
        if let presetID = light.state.presetId,
           let name = presets.first(where: { $0.id == presetID })?.name {
            return name
        }
        return effects.first(where: { $0.id == light.state.look.scriptId })?.name ?? ""
    }

    private func load() async {
        guard let client = model.client else { return }
        loadSequence += 1
        let attempt = loadSequence
        do {
            let state = try await client.state()
            guard !Task.isCancelled, attempt == loadSequence else { return }
            lights = state.fixtures
            disabledControllers = Set(state.devices.filter { !$0.enabled }.map(\.id))
            effects = state.scripts
                .filter { $0.kind == "effect" }
                .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
            presets = (state.presets ?? [])
                .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
            playlists = (state.playlists ?? [])
                .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
            let lit = state.fixtures.filter { $0.state.power }
            if !lit.isEmpty {
                masterBrightness = lit.map(\.state.brightness).reduce(0, +) / Double(lit.count)
            }
            problem = nil
        } catch {
            guard !Task.isCancelled, attempt == loadSequence else { return }
            problem = model.explain(error)
        }
        loaded = true
    }

    private func set(_ light: String, _ on: Bool) async {
        do {
            try await model.client?.setPower(light: light, on: on)
        } catch {
            problem = model.explain(error)
            await load()
        }
    }

    private func setAll(_ on: Bool) async {
        let playbackBatch = UUID()
        guard let client = model.client else { return }
        for light in lights where !disabledControllers.contains(light.fixture.deviceId) {
            do {
                try await client.setPower(light: light.id, on: on, playbackBatch: playbackBatch)
            } catch {
                problem = model.explain(error)
            }
        }
        await load()
    }

    private func setAllBrightness(_ level: Double) async {
        guard let client = model.client else { return }
        for light in lights where !disabledControllers.contains(light.fixture.deviceId) {
            do {
                if !light.state.power {
                    try await client.setPower(light: light.id, on: true)
                }
                try await client.setBrightness(light: light.id, brightness: level)
            } catch {
                problem = model.explain(error)
            }
        }
        await load()
    }

    private func identify(_ device: String) async {
        identifyingDeviceId = device
        Task {
            try? await Task.sleep(for: .milliseconds(2200))
            if identifyingDeviceId == device {
                identifyingDeviceId = nil
            }
        }
        do {
            try await model.client?.identify(device: device)
        } catch {
            problem = model.explain(error)
        }
    }
}

/// Native detail screen for a single light (with optional "All Lights" scope).
struct LightDetailScreen: View {
    @Binding var light: Light
    let allLightIds: [String]
    let effects: [Script]
    let presets: [Preset]
    let playlists: [Playlist]
    @ObservedObject var live: LiveLightStatus
    let controllerDisabled: Bool
    let singleLightController: Bool
    var initialApplyToAll: Bool = false
    let onUpdated: () -> Void

    @EnvironmentObject private var model: AppModel
    @Environment(\.scenePhase) private var phase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @StateObject private var stageGallery = EffectGallery()
    @State private var brightness: Double = 1.0
    @State private var draggingBrightness = false
    @State private var applyToAll = false
    @State private var initializedScope = false
    @State private var problem: String?
    @State private var showingSettings = false
    @State private var identifiedPulse = 0
    @State private var isIdentifying = false
    @State private var quickPickFeedback = 0

    private var targetIds: [String] {
        applyToAll && allLightIds.count > 1 ? allLightIds : [light.id]
    }

    private var currentEffectName: String {
        if let playlistID = light.state.playlistId,
           let name = playlists.first(where: { $0.id == playlistID })?.name {
            return name
        }
        if let presetID = light.state.presetId,
           let name = presets.first(where: { $0.id == presetID })?.name {
            return name
        }
        return effects.first(where: { $0.id == light.state.look.scriptId })?.name ?? ""
    }

    private var quickPickEffects: [Script] {
        var picks: [Script] = []
        if let active = effects.first(where: { $0.id == light.state.look.scriptId }) {
            picks.append(active)
        }
        for effect in effects where !picks.contains(where: { $0.id == effect.id }) {
            picks.append(effect)
            if picks.count >= 6 { break }
        }
        return picks
    }

    var body: some View {
        let availability = LightAvailability(
            light: light,
            live: live,
            disabled: controllerDisabled,
            singleLightController: singleLightController
        )
        let isOn = availability?.power ?? light.state.power
        let fixtureLayout = light.layout.flatMap { $0.isUsefulForGallery ? $0 : nil }
        let stageLayout = fixtureLayout ?? .curtain
        let activeScriptId = light.state.look.scriptId
        let tint = EffectPalette.tint(for: currentEffectName)

        List {
            if let problem {
                Section {
                    Label(problem, systemImage: "exclamationmark.triangle.fill")
                        .font(.subheadline)
                        .foregroundStyle(.red)
                }
            }

            // Live Preview + Native Controls
            Section {
                EffectAnimation(
                    layout: stageLayout,
                    tile: stageGallery.tile(activeScriptId),
                    brightness: isOn ? brightness : 0.0
                )
                .frame(height: 152)
                .accessibilityHidden(true)
                .listRowInsets(EdgeInsets())

                HStack(spacing: 12) {
                    Image(systemName: availability == .unreachable ? "wifi.slash" : (isOn ? "lightbulb.fill" : "lightbulb"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(availability == .unreachable ? .orange : (isOn ? tint : .secondary))
                        .frame(width: 34, height: 34)
                        .background(
                            (isOn || availability == .unreachable ? (availability == .unreachable ? Color.orange : tint).opacity(0.16) : Color(uiColor: .tertiarySystemFill)),
                            in: Circle()
                        )
                    VStack(alignment: .leading, spacing: 2) {
                        Text(availability?.statusTitle ?? (isOn ? "On" : "Off"))
                            .font(.body.weight(.semibold))
                        if !currentEffectName.isEmpty && isOn {
                            Text(currentEffectName)
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    Spacer()
                    if availability?.canToggle != false {
                        Toggle("Power", isOn: Binding(
                            get: { isOn },
                            set: { on in
                                light.state.power = on
                                Task { await setPower(on) }
                            }
                        ))
                        .labelsHidden()
                    }
                }
                .padding(.vertical, 2)

                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Brightness")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Text("\(Int((brightness * 100).rounded()))%")
                            .font(.subheadline.weight(.medium).monospacedDigit())
                            .foregroundStyle(.primary)
                    }
                    HStack(spacing: 10) {
                        Image(systemName: "sun.min")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                        Slider(value: $brightness, in: 0.05...1.0, step: 0.05) { editing in
                            draggingBrightness = editing
                            if !editing {
                                light.state.brightness = brightness
                                if !isOn { light.state.power = true }
                                Task {
                                    if !isOn { await setPower(true) }
                                    await setBrightness(brightness)
                                }
                            }
                        }
                        .tint(isOn ? tint : .accentColor)
                        .accessibilityLabel("Brightness")
                        Image(systemName: "sun.max.fill")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.vertical, 2)

                Button {
                    identifiedPulse += 1
                    isIdentifying = true
                    Task {
                        await identify()
                        try? await Task.sleep(for: .milliseconds(2100))
                        isIdentifying = false
                    }
                } label: {
                    Label(isIdentifying ? "Flashing Red…" : "Identify Light", systemImage: "lightbulb.max.fill")
                        .symbolEffect(.pulse.byLayer, isActive: isIdentifying)
                        .foregroundStyle(.red)
                }
                .disabled(controllerDisabled)
            }

            // Scope selector (only when multiple lights exist)
            if allLightIds.count > 1 {
                Section {
                    Picker("Apply Changes To", selection: $applyToAll) {
                        Text("This Light").tag(false)
                        Text("All \(allLightIds.count) Lights").tag(true)
                    }
                    .pickerStyle(.segmented)
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0))
                }
            }

            // Effects (Quick Pick + Browse All)
            Section("Effects") {
                if !quickPickEffects.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(quickPickEffects) { effect in
                                let selected = light.state.look.scriptId == effect.id
                                    && isOn
                                    && light.state.presetId == nil
                                    && light.state.playlistId == nil
                                if selected {
                                    Button(effect.name) {
                                        quickPickFeedback += 1
                                        Task { try? await pickEffect(effect) }
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .buttonBorderShape(.capsule)
                                    .controlSize(.small)
                                } else {
                                    Button(effect.name) {
                                        quickPickFeedback += 1
                                        Task { try? await pickEffect(effect) }
                                    }
                                    .buttonStyle(.bordered)
                                    .buttonBorderShape(.capsule)
                                    .controlSize(.small)
                                }
                            }
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 4)
                    }
                    .listRowInsets(EdgeInsets(top: 6, leading: 0, bottom: 6, trailing: 0))
                }

                NavigationLink {
                    EffectPicker(
                        effects: effects,
                        light: light,
                        choose: pickEffect
                    )
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "sparkles")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.white)
                            .frame(width: 30, height: 30)
                            .background(Color.accentColor.gradient, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Browse All Effects")
                                .font(.body.weight(.medium))
                            if !currentEffectName.isEmpty {
                                Text(currentEffectName)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                    .padding(.vertical, 2)
                }
            }

            if !presets.isEmpty {
                Section("Presets") {
                    ForEach(presets) { preset in
                        Button {
                            Task { await pickPreset(preset) }
                        } label: {
                            HStack {
                                Label(preset.name, systemImage: "bookmark")
                                    .foregroundStyle(.primary)
                                Spacer()
                                if light.state.presetId == preset.id {
                                    Image(systemName: "checkmark")
                                        .fontWeight(.semibold)
                                        .foregroundStyle(.tint)
                                }
                            }
                        }
                    }
                }
            }

            if !playlists.isEmpty {
                Section("Playlists") {
                    ForEach(playlists) { playlist in
                        Button {
                            Task { await pickPlaylist(playlist) }
                        } label: {
                            HStack {
                                Label(playlist.name, systemImage: "music.note.list")
                                    .foregroundStyle(.primary)
                                Spacer()
                                if light.state.playlistId == playlist.id {
                                    Image(systemName: "checkmark")
                                        .fontWeight(.semibold)
                                        .foregroundStyle(.tint)
                                }
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle(applyToAll ? "All Lights" : light.fixture.name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if !applyToAll {
                Button {
                    showingSettings = true
                } label: {
                    Label("Light Settings", systemImage: "gearshape").labelStyle(.iconOnly)
                }
            }
        }
        .sheet(isPresented: $showingSettings) {
            LightSettingsSheet(fixture: light.fixture) { saved in
                light.fixture = saved
            }
        }
        .sensoryFeedback(.impact(weight: .medium), trigger: identifiedPulse)
        .sensoryFeedback(.selection, trigger: quickPickFeedback)
        .onAppear {
            brightness = light.state.brightness
            if !initializedScope {
                applyToAll = initialApplyToAll
                initializedScope = true
            }
            stageGallery.show(activeScriptId, true)
        }
        .onChange(of: light.state.look.scriptId) { oldValue, newValue in
            stageGallery.show(oldValue, false)
            stageGallery.show(newValue, true)
        }
        .onChange(of: light.state.brightness) { _, value in
            if !draggingBrightness { brightness = value }
        }
        .task(id: "\(phase == .active)-\(light.id)-\(reduceMotion)-\(model.client?.origin.absoluteString ?? "")") {
            guard phase == .active, let client = model.client else { return }
            stageGallery.show(light.state.look.scriptId, true)
            await stageGallery.run(
                client: client,
                fixture: fixtureLayout == nil ? nil : light.id,
                pixels: stageLayout.points.count,
                still: reduceMotion
            )
        }
    }

    private func setPower(_ on: Bool) async {
        let playbackBatch = UUID()
        guard let client = model.client else { return }
        do {
            for id in targetIds {
                try await client.setPower(light: id, on: on, playbackBatch: playbackBatch)
            }
            problem = nil
            onUpdated()
        } catch {
            problem = model.explain(error)
        }
    }

    private func setBrightness(_ value: Double) async {
        guard let client = model.client else { return }
        do {
            for id in targetIds {
                try await client.setBrightness(light: id, brightness: value)
            }
            problem = nil
            onUpdated()
        } catch {
            problem = model.explain(error)
        }
    }

    private func pickEffect(_ effect: Script) async throws {
        let playbackBatch = UUID()
        guard let client = model.client else {
            throw CancellationError()
        }
        for id in targetIds {
            try await client.setEffect(light: id, scriptId: effect.id, playbackBatch: playbackBatch)
        }
        light.state.power = true
        light.state.look.scriptId = effect.id
        light.state.presetId = nil
        light.state.playlistId = nil
        problem = nil
        onUpdated()
    }

    private func pickPreset(_ preset: Preset) async {
        let playbackBatch = UUID()
        guard let client = model.client else { return }
        do {
            for id in targetIds {
                try await client.setPreset(light: id, presetId: preset.id, playbackBatch: playbackBatch)
            }
            light.state.power = true
            light.state.presetId = preset.id
            light.state.playlistId = nil
            problem = nil
            onUpdated()
        } catch {
            problem = model.explain(error)
        }
    }

    private func pickPlaylist(_ playlist: Playlist) async {
        let playbackBatch = UUID()
        guard let client = model.client else { return }
        do {
            for id in targetIds {
                try await client.setPlaylist(light: id, playlistId: playlist.id, playbackBatch: playbackBatch)
            }
            light.state.power = true
            light.state.playlistId = playlist.id
            light.state.presetId = nil
            problem = nil
            onUpdated()
        } catch {
            problem = model.explain(error)
        }
    }

    private func identify() async {
        do {
            try await model.client?.identify(device: light.fixture.deviceId)
            problem = nil
        } catch {
            problem = model.explain(error)
        }
    }
}

/// Basic settings apply to this light only, independent of the bulk controls.
private struct LightSettingsSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let fixture: Light.Fixture
    let onSaved: (Light.Fixture) -> Void
    @State private var name: String
    @State private var group: Int
    @State private var seasonal: Bool
    @State private var saving = false
    @State private var problem: String?

    init(fixture: Light.Fixture, onSaved: @escaping (Light.Fixture) -> Void) {
        self.fixture = fixture
        self.onSaved = onSaved
        _name = State(initialValue: fixture.name)
        _group = State(initialValue: fixture.group ?? 0)
        _seasonal = State(initialValue: fixture.seasonal ?? true)
    }

    private var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var editedName: String? { trimmedName == fixture.name ? nil : trimmedName }
    private var editedGroup: Int? { fixture.group.map { $0 != group } == true ? group : nil }
    private var editedSeasonal: Bool? { fixture.seasonal.map { $0 != seasonal } == true ? seasonal : nil }
    private var dirty: Bool { editedName != nil || editedGroup != nil || editedSeasonal != nil }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Name", text: $name, prompt: Text("Light name"))
                        .textInputAutocapitalization(.words)
                        .submitLabel(.done)
                        .onSubmit { save() }
                } footer: {
                    Text("Changes the name in Tinsel without changing how the light is identified by automations.")
                }
                if fixture.seasonal != nil {
                    Section("Playlists") {
                        Toggle("Follow seasonal playlists", isOn: $seasonal)
                    }
                }
                if let problem {
                    Section { Text(problem).foregroundStyle(.red) }
                }
            }
            .disabled(saving)
            .navigationTitle("Light Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView().accessibilityLabel("Saving")
                    } else {
                        Button("Save", action: save).disabled(!dirty || trimmedName.isEmpty)
                    }
                }
            }
        }
        .interactiveDismissDisabled(saving)
    }

    private func save() {
        guard !saving, dirty, !trimmedName.isEmpty, let client = model.client else { return }
        let edits = (editedName, editedGroup, editedSeasonal)
        saving = true
        problem = nil
        Task {
            defer { saving = false }
            do {
                let saved = try await client.updateLightSettings(
                    light: fixture.id, name: edits.0, group: edits.1, seasonal: edits.2
                )
                onSaved(saved)
                dismiss()
            } catch {
                problem = model.explain(error)
            }
        }
    }
}

private enum LightAvailability {
    case on, off, checking, unknown, disabled, unreachable

    var power: Bool? {
        switch self {
        case .on: true
        case .off: false
        default: nil
        }
    }

    var canToggle: Bool { power != nil }

    var statusTitle: String {
        switch self {
        case .on: "On"
        case .off: "Off"
        case .checking: "Checking…"
        case .unknown: "Status Unknown"
        case .disabled: "Disabled"
        case .unreachable: "Unreachable"
        }
    }

    @MainActor
    init?(light: Light, live: LiveLightStatus, disabled: Bool, singleLightController: Bool) {
        if disabled { self = .disabled; return }
        guard live.connection == .live, let status = live.devices[light.fixture.deviceId] else { return nil }
        if !status.online {
            self = status.error == nil ? .checking : .unreachable
        } else if status.observedPower == .off {
            self = .off
        } else if status.output == "live" || status.output == "movie" {
            self = light.state.power ? .on : .off
        } else if status.observedPower == .on && singleLightController {
            self = .on
        } else {
            // Online & idle with `mode` nil or `rt` (e.g. freshly polled Twinkly
            // or split string): trust the server's fixture power state rather
            // than showing "Status unknown" and hiding the power toggle.
            self = light.state.power ? .on : .off
        }
    }
}
