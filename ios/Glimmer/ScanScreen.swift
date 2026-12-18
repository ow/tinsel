import ARKit
import GlimmerKit
import SceneKit
import SwiftUI

/// What the camera sees, full screen.
struct CameraView: UIViewRepresentable {
    let session: ARSession
    /// A map built on this tracking session: its LEDs are drawn where the
    /// map has them, over the real lights.
    var placed: MapDetail?

    func makeUIView(context: Context) -> ARSCNView {
        let view = ARSCNView()
        view.session = session
        view.automaticallyUpdatesLighting = false
        return view
    }

    func updateUIView(_ view: ARSCNView, context: Context) {
        let root = view.scene.rootNode
        root.childNodes.filter { $0.name == "leds" }.forEach { $0.removeFromParentNode() }
        guard let placed, let world = placed.world, world.toWorld.count == 16, let leds = placed.leds else { return }
        let m = world.toWorld
        let node = LedCloud.node(of: leds, size: 0.01)
        node.simdTransform = simd_float4x4(
            SIMD4(m[0], m[1], m[2], m[3]), SIMD4(m[4], m[5], m[6], m[7]),
            SIMD4(m[8], m[9], m[10], m[11]), SIMD4(m[12], m[13], m[14], m[15]))
        root.addChildNode(node)
    }
}

/// Scanning a map from where the phone is: aim while the strings are lit
/// white, then hold still for ~3 seconds while the phone decodes the binary
/// pattern on-device at 60 fps.
struct ScanScreen: View {
    let map: MapDetail
    let client: GlimmerClient
    @ObservedObject var camera: Camera
    /// Called with the reading when a scan finished, nil when closed.
    let done: (AddViewResult?) -> Void

    private enum Phase: Equatable {
        case aiming
        case capturing(Double)
        case decoding
        case solving
    }

    @State private var scan: ScanStart?
    @State private var phase: Phase = .aiming
    @State private var result: AddViewResult?
    @State private var problem: String?
    /// The map as of the last scan here, when it was built on this run of
    /// tracking and so can be drawn over the camera picture.
    @State private var overlay: MapDetail?

    private static let scanBrightness = 100
    private static let scanDarkenStops = 2.0

    private var busy: Bool { phase != .aiming }

    var body: some View {
        ZStack(alignment: .bottom) {
            CameraView(session: camera.session, placed: overlay).ignoresSafeArea()
            ScanReticleOverlay(
                ready: camera.hint == nil && scan != nil,
                capturing: {
                    if case .capturing = phase { return true }
                    return false
                }()
            )
            .allowsHitTesting(false)
            .padding(.horizontal, 24)
            .padding(.top, 76)
            .padding(.bottom, 168)
            VStack(spacing: 12) {
                if let result {
                    summary(result)
                } else {
                    controls
                }
            }
            .padding()
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20))
            .padding()
        }
        .overlay(alignment: .topLeading) {
            if Camera.supportsLiDAR {
                Label("LiDAR", systemImage: "dot.radiowaves.left.and.right")
                    .font(.caption.weight(.medium))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(.ultraThinMaterial, in: Capsule())
                    .padding()
            }
        }
        .overlay(alignment: .topTrailing) {
            closeButton.padding()
        }
        .task {
            camera.startIfNeeded()
            if map.world?.session == camera.tracking {
                overlay = map
            }
            await aim()
        }
        // Keep the aiming lights alive if the user takes a while to frame.
        .task(id: !busy && result == nil) {
            while !busy && result == nil {
                try? await Task.sleep(for: .seconds(60))
                if !Task.isCancelled && !busy && result == nil { await aim() }
            }
        }
        .onDisappear {
            // A finished scan leaves the strings showing its confidence colours.
            if result == nil { Task { try? await client.stopScan(map: map.id) } }
        }
    }

    @ViewBuilder private var closeButton: some View {
        let close = Button {
            done(result)
        } label: {
            Label("Close Scan", systemImage: "xmark")
                .labelStyle(.iconOnly)
                .frame(minWidth: 44, minHeight: 44)
        }
        if #available(iOS 26.0, *) {
            close.buttonStyle(.glass).buttonBorderShape(.circle)
        } else {
            close.buttonStyle(.plain).background(.regularMaterial, in: Circle())
        }
    }

    @ViewBuilder private var controls: some View {
        if let problem {
            Text(problem).foregroundStyle(.red).font(.callout)
        }
        if let hint = camera.hint {
            Text(hint).font(.callout)
        } else if !busy {
            Text(map.views.isEmpty
                ? "Fit as many of the lights in the picture as you can."
                : "Move a few steps round from an earlier angle, keeping many of the same lights in view.")
                .font(.callout)
        }
        if case .capturing(let progress) = phase {
            ProgressView(value: progress)
                .tint(.accentColor)
        }
        Button {
            Task { await run() }
        } label: {
            Text(label).frame(maxWidth: .infinity)
        }
        .buttonStyle(.borderedProminent)
        .disabled(scan == nil || busy || camera.hint != nil)
    }

    private var label: String {
        switch phase {
        case .aiming: "Scan from here"
        case .capturing: "Hold still… reading lights"
        case .decoding: "Decoding on device…"
        case .solving: "Working out 3D map…"
        }
    }

    @ViewBuilder private func summary(_ result: AddViewResult) -> some View {
        let found = result.found
        Text(found > 0 ? "That angle saw \(found) of \(map.ledCount) LEDs." : "No lights could be made out.")
            .font(.headline)
        ForEach(result.strings, id: \.name) { string in
            Text("\(string.name): \(string.seen) of \(string.of)").font(.callout).foregroundStyle(.secondary)
        }
        if found == 0 {
            Text("Check that the strings flashed and fill a good part of the picture, and hold steady during the burst.")
                .font(.callout).foregroundStyle(.orange)
        } else if overlay != nil {
            Text("The dots show where the map now has each LED: green is pinned down, red and amber need another angle.")
                .font(.callout).foregroundStyle(.secondary)
        } else {
            Text("The lights now show how sure the map is of each LED, red to green. Walk a few steps to the side and scan another angle.")
                .font(.callout).foregroundStyle(.secondary)
        }
        HStack {
            Button("Another angle") {
                self.result = nil
                Task { await aim() }
            }
            .buttonStyle(.bordered)
            Button("Done") { done(result) }.buttonStyle(.borderedProminent)
        }
    }

    /// Lights the strings dim white for aiming.
    private func aim() async {
        do {
            scan = try await client.startScan(map: map.id, brightness: Self.scanBrightness)
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }

    private func run() async {
        guard let scan else { return }
        phase = .capturing(0)
        problem = nil
        await camera.steady(true, darker: Self.scanDarkenStops)
        defer {
            phase = .aiming
            Task { await camera.steady(false) }
        }
        do {
            // Start recording slightly before `beginScan` so HTTP latency can
            // never cause us to miss step 0 (All-OFF) -> step 1 (All-ON).
            let roundSec = Double(scan.frames * scan.stepMs) / 1000.0
            let burstSec = roundSec + 0.85
            let burstTask = Task {
                await camera.recordBurst(durationSeconds: burstSec) { progress in
                    Task { @MainActor in
                        if case .capturing = phase {
                            phase = .capturing(progress)
                        }
                    }
                }
            }
            try? await Task.sleep(for: .milliseconds(60))
            do {
                try await client.beginScan(map: map.id, scan: scan.scanId)
            } catch {
                burstTask.cancel()
                throw error
            }
            let frames = await burstTask.value
            // Restore auto-exposure immediately so ARKit stays locked while decoding.
            await camera.steady(false)

            phase = .decoding
            let ledCount = scan.ledCount
            let stepMs = scan.stepMs
            let decoded: DecodedAngle? = await Task.detached(priority: .userInitiated) {
                let plan = BinaryCodePlan(leds: ledCount)
                return BinaryDecoder.decode(plan: plan, stepMs: stepMs, frames: frames)
            }.value

            guard let decoded, !decoded.sightings.isEmpty else {
                try? await client.stopScan(map: map.id)
                problem = "Couldn't read the light pattern. Hold still for the full burst and make sure the lights are clearly visible."
                await aim()
                return
            }

            phase = .solving
            let answer = try await client.addView(map: map.id, decoded: decoded)
            result = answer
            if answer.map.world?.session == camera.tracking {
                overlay = answer.map
            }
        } catch {
            problem = error.localizedDescription
            await aim()
        }
    }
}
