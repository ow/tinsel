import GlimmerKit
import SwiftUI

struct EffectPicker: View {
    let effects: [Script]
    let light: Light?
    var addingToPlaylist = false
    let choose: (Script) async throws -> Void

    @EnvironmentObject private var model: AppModel
    @Environment(\.scenePhase) private var phase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var typeSize
    @StateObject private var gallery = EffectGallery()
    @State private var query = ""
    @State private var mood: EffectMood = .all
    @State private var applying: String?
    @State private var lastPicked: String?
    @State private var problem: String?

    private var availableMoods: [EffectMood] {
        let nonEmpty = EffectMood.allCases.filter { candidate in
            candidate == .all || effects.contains(where: candidate.matches)
        }
        return nonEmpty.count > 1 ? nonEmpty : []
    }

    private var results: [Script] {
        let byMood = mood == .all ? effects : effects.filter(mood.matches)
        let search = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !search.isEmpty else { return byMood }
        return byMood.filter {
            $0.name.localizedCaseInsensitiveContains(search)
                || ($0.description?.localizedCaseInsensitiveContains(search) ?? false)
        }
    }

    var body: some View {
        let fixtureLayout = light?.layout.flatMap { $0.isUsefulForGallery ? $0 : nil }
        let layout = fixtureLayout ?? .curtain
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let problem {
                    HStack(spacing: 10) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.red)
                        Text(problem)
                            .font(.subheadline)
                            .foregroundStyle(.primary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
                    .background(.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                if !availableMoods.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(availableMoods) { item in
                                if mood == item {
                                    Button(item.rawValue) {
                                        withAnimation(.snappy(duration: 0.2)) { mood = item }
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .buttonBorderShape(.capsule)
                                    .controlSize(.small)
                                } else {
                                    Button(item.rawValue) {
                                        withAnimation(.snappy(duration: 0.2)) { mood = item }
                                    }
                                    .buttonStyle(.bordered)
                                    .buttonBorderShape(.capsule)
                                    .controlSize(.small)
                                }
                            }
                        }
                        .padding(.vertical, 2)
                    }
                }
                if gallery.delayed {
                    Label("Live previews are reconnecting. You can still tap any effect.", systemImage: "wifi.exclamationmark")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 4)
                }
                if results.isEmpty {
                    if effects.isEmpty {
                        ContentUnavailableView(
                            "No Effects",
                            systemImage: "sparkles",
                            description: Text("Effects from your server will appear here.")
                        )
                        .padding(.top, 40)
                    } else {
                        ContentUnavailableView.search(text: query)
                            .padding(.top, 40)
                    }
                } else {
                    LazyVGrid(
                        columns: Array(
                            repeating: GridItem(.flexible(), spacing: 14),
                            count: typeSize.isAccessibilitySize ? 1 : 2
                        ),
                        spacing: 14
                    ) {
                        ForEach(results) { effect in
                            card(effect, layout: layout)
                        }
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
        }
        .background(Color(uiColor: .systemGroupedBackground))
        .navigationTitle(addingToPlaylist ? "Add Effect" : "Effects")
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search effects")
        .sensoryFeedback(.selection, trigger: lastPicked)
        .task(
            id: PreviewSession(
                active: phase == .active,
                fixture: fixtureLayout == nil ? nil : light?.id,
                pixels: layout.points.count,
                still: reduceMotion,
                origin: model.client?.origin
            )
        ) {
            guard phase == .active, let client = model.client else { return }
            await gallery.run(
                client: client,
                fixture: fixtureLayout == nil ? nil : light?.id,
                pixels: layout.points.count,
                still: reduceMotion
            )
        }
    }

    private struct PreviewSession: Hashable {
        let active: Bool
        let fixture: String?
        let pixels: Int
        let still: Bool
        let origin: URL?
    }

    @ViewBuilder
    private func card(_ effect: Script, layout: EffectPreviewLayout) -> some View {
        let selected = light?.state.look.scriptId == effect.id
            && light?.state.power == true
            && light?.state.presetId == nil
            && light?.state.playlistId == nil
        let isApplying = applying == effect.id

        let tile = Button {
            guard applying == nil else { return }
            applying = effect.id
            problem = nil
            Task {
                defer { applying = nil }
                do {
                    try await choose(effect)
                    lastPicked = "\(effect.id)-\(UUID().uuidString)"
                } catch is CancellationError {
                } catch {
                    problem = model.explain(error)
                }
            }
        } label: {
            VStack(alignment: .leading, spacing: 0) {
                EffectAnimation(layout: layout, tile: gallery.tile(effect.id))
                    .frame(height: 112)
                    .accessibilityHidden(true)
                    .overlay(alignment: .topTrailing) {
                        if isApplying {
                            ProgressView()
                                .controlSize(.small)
                                .tint(.white)
                                .frame(width: 26, height: 26)
                                .background(.ultraThinMaterial, in: Circle())
                                .padding(8)
                                .accessibilityHidden(true)
                        } else if selected {
                            Image(systemName: "checkmark.circle.fill")
                                .font(.title3)
                                .symbolRenderingMode(.palette)
                                .foregroundStyle(.white, Color.accentColor)
                                .padding(8)
                                .accessibilityHidden(true)
                        }
                    }

                VStack(alignment: .leading, spacing: 3) {
                    Text(effect.name)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if let desc = effect.description, !desc.isEmpty {
                        Text(desc)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 50, alignment: .topLeading)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
            }
            .background(Color(uiColor: .secondarySystemGroupedBackground))
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .strokeBorder(
                        selected ? Color.accentColor : Color.primary.opacity(0.08),
                        lineWidth: selected ? 2 : 0.75
                    )
            }
            .shadow(color: .black.opacity(0.05), radius: 5, y: 2)
        }
        .buttonStyle(.plain)
        .disabled(applying != nil)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityHint(
            effect.description ?? (addingToPlaylist
                ? "Adds this effect to the playlist."
                : "Applies this effect to the selected lights.")
        )

        if #available(iOS 18.0, *) {
            tile.onScrollVisibilityChange(threshold: 0.14) { gallery.show(effect.id, $0) }
                .onDisappear { gallery.show(effect.id, false) }
        } else {
            tile.onAppear { gallery.show(effect.id, true) }
                .onDisappear { gallery.show(effect.id, false) }
        }
    }
}

@MainActor
final class EffectTile: ObservableObject {
    @Published var rgb: [UInt8]?
}

@MainActor
final class EffectGallery: ObservableObject {
    @Published private(set) var delayed = false
    private var tiles: [String: EffectTile] = [:]
    private var visible: [String] = []
    private var socket: URLSessionWebSocketTask?
    private var enqueue: Task<Void, Never>?
    private var still = false
    private var generation = UUID()

    func tile(_ id: String) -> EffectTile {
        if let existing = tiles[id] { return existing }
        let new = EffectTile()
        tiles[id] = new
        return new
    }

    func show(_ id: String, _ shown: Bool) {
        let has = visible.contains(id)
        guard shown != has else { return }
        if shown { visible.append(id) }
        else { visible.removeAll { $0 == id } }
        updateVisibility()
    }

    private var requests: [String] {
        Array(visible.lazy.filter { !self.still || self.tiles[$0]?.rgb == nil }.prefix(12))
    }

    private func updateVisibility() {
        guard let socket else { return }
        enqueue?.cancel()
        enqueue = Task { [weak self] in
            do {
                try await Task.sleep(for: .milliseconds(75))
                guard let self, self.socket === socket else { return }
                try await socket.send(.string(GlimmerClient.effectGalleryVisible(self.requests)))
            } catch {}
        }
    }

    func run(client: GlimmerClient, fixture: String?, pixels: Int, still: Bool) async {
        let generation = UUID()
        self.generation = generation
        self.still = still
        var misses = 0
        while !Task.isCancelled && self.generation == generation {
            let socket = client.effectGallerySocket()
            socket.resume()
            do {
                try await withTaskCancellationHandler {
                    // Server defaults to rendering every effect unless visibility is sent first.
                    try await socket.send(.string(GlimmerClient.effectGalleryVisible(self.requests)))
                    try await socket.send(.string(GlimmerClient.effectGalleryJob(for: fixture)))
                    try Task.checkCancellation()
                    guard self.generation == generation else { return }
                    self.socket = socket
                    self.updateVisibility()
                    while !Task.isCancelled {
                        let message = try await socket.receive()
                        try Task.checkCancellation()
                        guard self.generation == generation else { break }
                        guard case .data(let data) = message,
                              let frame = EffectGalleryFrame(data, pixels: pixels),
                              self.visible.contains(frame.scriptID)
                        else { continue }
                        let tile = self.tile(frame.scriptID)
                        if !still || tile.rgb == nil { tile.rgb = frame.rgb }
                        if still { self.updateVisibility() }
                        misses = 0
                        self.delayed = false
                    }
                } onCancel: {
                    socket.cancel(with: .goingAway, reason: nil)
                }
            } catch {
                if !Task.isCancelled && self.generation == generation {
                    misses += 1
                    if misses >= 2 { delayed = true }
                }
            }
            socket.cancel(with: .goingAway, reason: nil)
            if self.socket === socket {
                enqueue?.cancel()
                self.socket = nil
            }
            if !Task.isCancelled && self.generation == generation {
                try? await Task.sleep(for: .seconds(min(8, max(2, 2 * misses))))
            }
        }
    }
}

/// Web-parity dual-pass LED renderer: faint unlit base dots, soft additive
/// optical bloom behind lit LEDs, and full-saturation hue blended by brightness
/// over a deep midnight gradient (matching `src/components/Mirror.tsx`).
struct EffectAnimation: View {
    let layout: EffectPreviewLayout
    @ObservedObject var tile: EffectTile
    var brightness: Double = 1.0

    var body: some View {
        let dim = min(max(brightness, 0.0), 1.0)
        Canvas { context, size in
            let pad: Double = 14
            let fw = max(1, size.width - pad * 2)
            let fh = max(1, size.height - pad * 2)
            let origin = CGSize(width: pad, height: pad)
            let source = tile.rgb ?? []
            let total = max(1, layout.points.count)
            let step = max(1, (total + 599) / 600)
            let r = max(1.8, min(6.0, sqrt(fw * fh / Double(total)) * 0.34))
            let glowR = r * 2.2

            // Pass 1: subtle unlit LED grid so the fixture shape is always legible.
            for i in stride(from: 0, to: layout.points.count, by: step) {
                let p = layout.points[i]
                let x = origin.width + p[0] * fw
                let y = origin.height + (1 - p[1]) * fh
                let disc = Path(ellipseIn: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r))
                context.fill(disc, with: .color(.white.opacity(0.07)))
            }

            guard !source.isEmpty, dim > 0.01 else { return }

            // Pass 2: soft luminous glow bloom underneath lit LEDs.
            context.drawLayer { glowCtx in
                glowCtx.addFilter(.blur(radius: max(3.0, r * 1.4)))
                for i in stride(from: 0, to: layout.points.count, by: step) {
                    let offset = i * 3
                    guard offset + 2 < source.count else { continue }
                    let cr = Double(source[offset])
                    let cg = Double(source[offset + 1])
                    let cb = Double(source[offset + 2])
                    let peak = max(cr, cg, cb)
                    guard peak >= 2 else { continue }
                    let k = 1.0 / peak
                    let alpha = (peak / 255.0) * 0.85 * dim
                    let p = layout.points[i]
                    let x = origin.width + p[0] * fw
                    let y = origin.height + (1 - p[1]) * fh
                    let disc = Path(ellipseIn: CGRect(x: x - glowR, y: y - glowR, width: 2 * glowR, height: 2 * glowR))
                    glowCtx.fill(disc, with: .color(Color(red: cr * k, green: cg * k, blue: cb * k, opacity: alpha)))
                }
            }

            // Pass 3: crisp saturated LED cores.
            for i in stride(from: 0, to: layout.points.count, by: step) {
                let offset = i * 3
                guard offset + 2 < source.count else { continue }
                let cr = Double(source[offset])
                let cg = Double(source[offset + 1])
                let cb = Double(source[offset + 2])
                let peak = max(cr, cg, cb)
                guard peak >= 1 else { continue }
                let k = 1.0 / peak
                let alpha = (peak / 255.0) * dim
                let p = layout.points[i]
                let x = origin.width + p[0] * fw
                let y = origin.height + (1 - p[1]) * fh
                let disc = Path(ellipseIn: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r))
                context.fill(disc, with: .color(Color(red: cr * k, green: cg * k, blue: cb * k, opacity: alpha)))
            }
        }
        .background(
            LinearGradient(
                colors: [
                    Color(red: 0.04, green: 0.05, blue: 0.09),
                    Color(red: 0.02, green: 0.025, blue: 0.05)
                ],
                startPoint: .top,
                endPoint: .bottom
            )
        )
    }
}
