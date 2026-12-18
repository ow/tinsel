import GlimmerKit
import SwiftUI

/// Tasteful single-hue semantic tints and mood classification derived from
/// effect, preset, or playlist names — matching Apple Home's restrained,
/// single-tint icon language rather than neon gradients.
enum EffectPalette {
    static func tint(for name: String) -> Color {
        let lower = name.lowercased()
        if lower.contains("aurora") || lower.contains("northern") || lower.contains("polar") || lower.contains("borealis") || lower.contains("teal") || lower.contains("ocean") || lower.contains("aqua") {
            return .teal
        }
        if lower.contains("ember") || lower.contains("fire") || lower.contains("flame") || lower.contains("hearth") || lower.contains("candle") || lower.contains("warm") || lower.contains("cozy") || lower.contains("gold") || lower.contains("amber") {
            return .orange
        }
        if lower.contains("candy") || lower.contains("peppermint") || lower.contains("santa") || lower.contains("christmas") || lower.contains("holiday") || lower.contains("festive") || lower.contains("red") {
            return .red
        }
        if lower.contains("frost") || lower.contains("ice") || lower.contains("snow") || lower.contains("winter") || lower.contains("glacier") || lower.contains("blue") || lower.contains("cold") {
            return .cyan
        }
        if lower.contains("rainbow") || lower.contains("prism") || lower.contains("spectrum") || lower.contains("confetti") || lower.contains("party") || lower.contains("pink") || lower.contains("rose") {
            return .pink
        }
        if lower.contains("sunset") || lower.contains("sunrise") || lower.contains("dusk") || lower.contains("twilight") || lower.contains("peach") {
            return .orange
        }
        if lower.contains("forest") || lower.contains("pine") || lower.contains("tree") || lower.contains("emerald") || lower.contains("green") || lower.contains("moss") {
            return .green
        }
        if lower.contains("star") || lower.contains("galaxy") || lower.contains("cosmos") || lower.contains("nebula") || lower.contains("midnight") || lower.contains("violet") || lower.contains("purple") {
            return .indigo
        }
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return .orange
        }

        let palette: [Color] = [.orange, .teal, .indigo, .cyan, .pink, .mint]
        var hash = 5381
        for byte in lower.utf8 { hash = ((hash << 5) &+ hash) &+ Int(byte) }
        return palette[abs(hash) % palette.count]
    }
}

/// Compact mood filter categories for EffectPicker.
enum EffectMood: String, CaseIterable, Identifiable {
    case all = "All"
    case warm = "Warm"
    case holiday = "Holiday"
    case ambient = "Ambient"
    case kinetic = "Kinetic"

    var id: String { rawValue }

    func matches(_ script: Script) -> Bool {
        guard self != .all else { return true }
        let haystack = "\(script.name) \(script.description ?? "")".lowercased()
        switch self {
        case .all:
            return true
        case .warm:
            return ["warm", "ember", "fire", "flame", "candle", "gold", "amber", "cozy", "hearth", "sunset", "glow"].contains { haystack.contains($0) }
        case .holiday:
            return ["candy", "christmas", "holiday", "snow", "frost", "winter", "santa", "tree", "festive", "icicle", "peppermint", "holly", "tinsel"].contains { haystack.contains($0) }
        case .ambient:
            return ["aurora", "calm", "slow", "drift", "breathe", "gentle", "soft", "twilight", "ocean", "nebula", "star", "twinkle", "shimmer", "mist"].contains { haystack.contains($0) }
        case .kinetic:
            return ["chase", "wave", "pulse", "spark", "rainbow", "prism", "comet", "meteor", "confetti", "bounce", "sweep", "ripple", "strobe", "rain", "fast"].contains { haystack.contains($0) }
        }
    }
}

/// Native iOS-style overlapping swatch dots (like Apple Calendar/Photos) for
/// summarizing a playlist's color sequence without loud neon bars.
struct SwatchCluster: View {
    let colors: [Color]

    var body: some View {
        HStack(spacing: -4) {
            ForEach(Array(colors.prefix(4).enumerated()), id: \.offset) { _, color in
                Circle()
                    .fill(color.gradient)
                    .frame(width: 11, height: 11)
                    .overlay(
                        Circle()
                            .stroke(Color(uiColor: .secondarySystemGroupedBackground), lineWidth: 1.5)
                    )
            }
        }
        .accessibilityHidden(true)
    }
}

/// Subtle Apple-Camera-style corner viewfinder brackets for ARKit scanning.
struct ScanReticleOverlay: View {
    let ready: Bool
    let capturing: Bool

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var strokeColor: Color {
        if capturing { return .green }
        return ready ? .white.opacity(0.8) : .white.opacity(0.35)
    }

    var body: some View {
        GeometryReader { geo in
            let w = geo.size.width
            let h = geo.size.height
            let leg: CGFloat = 20
            let r: CGFloat = 8

            Path { p in
                p.move(to: CGPoint(x: 0, y: leg))
                p.addLine(to: CGPoint(x: 0, y: r))
                p.addQuadCurve(to: CGPoint(x: r, y: 0), control: CGPoint(x: 0, y: 0))
                p.addLine(to: CGPoint(x: leg, y: 0))

                p.move(to: CGPoint(x: w - leg, y: 0))
                p.addLine(to: CGPoint(x: w - r, y: 0))
                p.addQuadCurve(to: CGPoint(x: w, y: r), control: CGPoint(x: w, y: 0))
                p.addLine(to: CGPoint(x: w, y: leg))

                p.move(to: CGPoint(x: w, y: h - leg))
                p.addLine(to: CGPoint(x: w, y: h - r))
                p.addQuadCurve(to: CGPoint(x: w - r, y: h), control: CGPoint(x: w, y: h))
                p.addLine(to: CGPoint(x: w - leg, y: h))

                p.move(to: CGPoint(x: leg, y: h))
                p.addLine(to: CGPoint(x: r, y: h))
                p.addQuadCurve(to: CGPoint(x: 0, y: h - r), control: CGPoint(x: 0, y: h))
                p.addLine(to: CGPoint(x: 0, y: h - leg))
            }
            .stroke(strokeColor, style: StrokeStyle(lineWidth: 1.75, lineCap: .round))
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.25), value: ready)
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.25), value: capturing)
        }
        .accessibilityHidden(true)
    }
}
