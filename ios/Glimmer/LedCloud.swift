import GlimmerKit
import SceneKit
import SwiftUI

/// A map's LEDs as dots in space, coloured by how sure each one's place is:
/// red for a guess through amber to green for pinned down, as the lights
/// themselves show it.
enum LedCloud {
    enum Style: Equatable {
        case luminous
        case confidence
    }

    static func color(confidence: Float) -> SIMD3<Float> {
        let c = min(max(confidence, 0), 1)
        return c < 0.5 ? SIMD3(1, c * 2 * 0.85, 0.15) : SIMD3(2 - c * 2, 0.85, 0.15)
    }

    static func luminousColor(led: MapLed, minY: Float, maxY: Float) -> SIMD3<Float> {
        let span = max(0.001, maxY - minY)
        let t = min(max((led.y - minY) / span, 0), 1)
        // Cyan -> Emerald -> Violet -> Rose spatial gradient
        let stops: [SIMD3<Float>] = [
            SIMD3(0.14, 0.82, 0.94),
            SIMD3(0.22, 0.88, 0.64),
            SIMD3(0.54, 0.56, 0.98),
            SIMD3(0.95, 0.45, 0.74),
        ]
        let scaled = t * Float(stops.count - 1)
        let i = min(stops.count - 2, Int(scaled))
        let f = scaled - Float(i)
        return stops[i] * (1 - f) + stops[i + 1] * f
    }

    /// A node with one dot per placed LED, in the map's own coordinates.
    /// `size` is each dot's width in the node's units.
    static func node(of leds: [MapLed], size: CGFloat, style: Style = .confidence) -> SCNNode {
        let placed = leds.filter(\.placed)
        let points = placed.map { SCNVector3($0.x, $0.y, $0.z) }
        let minY = placed.map(\.y).min() ?? -1
        let maxY = placed.map(\.y).max() ?? 1
        let colors = placed.flatMap { led -> [Float] in
            let c = style == .luminous
                ? luminousColor(led: led, minY: minY, maxY: maxY)
                : color(confidence: led.confidence)
            return [c.x, c.y, c.z]
        }
        let colorSource = SCNGeometrySource(
            data: colors.withUnsafeBufferPointer { Data(buffer: $0) },
            semantic: .color, vectorCount: placed.count, usesFloatComponents: true,
            componentsPerVector: 3, bytesPerComponent: MemoryLayout<Float>.size,
            dataOffset: 0, dataStride: 3 * MemoryLayout<Float>.size)
        let element = SCNGeometryElement(indices: (0..<Int32(placed.count)).map { $0 }, primitiveType: .point)
        element.pointSize = size
        element.minimumPointScreenSpaceRadius = 2
        element.maximumPointScreenSpaceRadius = 9
        let geometry = SCNGeometry(sources: [SCNGeometrySource(vertices: points), colorSource], elements: [element])
        let material = SCNMaterial()
        material.lightingModel = .constant
        material.diffuse.contents = UIColor.white
        // Drawn over whatever is behind, so a dot shows through the real
        // light it sits on.
        material.readsFromDepthBuffer = false
        geometry.materials = [material]
        let node = SCNNode(geometry: geometry)
        node.name = "leds"
        return node
    }
}

/// The map in space, to turn with a finger: every LED as a dot, and a white
/// marker where each camera stood.
struct MapSpaceView: UIViewRepresentable {
    let map: MapDetail
    var style: LedCloud.Style = .luminous

    func makeUIView(context: Context) -> SCNView {
        let view = SCNView()
        view.scene = SCNScene()
        view.backgroundColor = UIColor(red: 0.04, green: 0.05, blue: 0.08, alpha: 1)
        view.allowsCameraControl = true
        view.defaultCameraController.interactionMode = .orbitTurntable
        let eye = SCNNode()
        eye.camera = SCNCamera()
        eye.camera?.zNear = 0.01
        eye.camera?.fieldOfView = 40
        // A little to the side and above, so depth shows before it is turned.
        eye.position = SCNVector3(0.9, 0.45, 1.7)
        eye.look(at: SCNVector3(0, 0, 0))
        view.scene?.rootNode.addChildNode(eye)
        view.pointOfView = eye
        return view
    }

    func updateUIView(_ view: SCNView, context: Context) {
        guard let root = view.scene?.rootNode else { return }
        root.childNodes.filter { $0.name == "leds" || $0.name == "camera" }.forEach { $0.removeFromParentNode() }
        root.addChildNode(LedCloud.node(of: map.leds ?? [], size: 0.012, style: style))
        for angle in map.views {
            guard let p = angle.position, p.count == 3 else { continue }
            // Cameras stand well outside the lights: drawn pulled in to the
            // edge of the view, in the direction they were.
            let at = SIMD3<Float>(p[0], p[1], p[2])
            let reach = simd_length(at)
            let pulled = reach > 0.95 ? at * (0.95 / reach) : at
            let marker = SCNNode(geometry: SCNSphere(radius: 0.018))
            marker.geometry?.firstMaterial?.lightingModel = .constant
            marker.geometry?.firstMaterial?.diffuse.contents = UIColor.white
            marker.position = SCNVector3(pulled)
            marker.name = "camera"
            root.addChildNode(marker)
        }
    }
}
