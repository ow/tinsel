import Foundation

/// What the app reads of the server's state. The server sends more; the
/// rest is ignored until a screen needs it.
public struct AppState: Decodable, Sendable {
    public var user: String
    public var devices: [Device]
    public var fixtures: [Light]
    public var scripts: [Script]
    public var presets: [Preset]?
    public var playlists: [Playlist]?
    public var mapPlaylistSync: Bool?
}

/// Space membership is by physical controller, but display names belong to Lights.
public struct SpaceString: Identifiable, Sendable {
    public let controller: Device
    public let lightNames: [String]
    public var id: String { controller.id }
    public var name: String { lightNames.isEmpty ? controller.name : lightNames.joined(separator: ", ") }
}

extension AppState {
    public var spaceStrings: [SpaceString] {
        let lightsByController = Dictionary(grouping: fixtures, by: { $0.fixture.deviceId })
        return devices.filter { $0.kind == "twinkly" }.map { controller in
            var seen = Set<String>()
            let names = (lightsByController[controller.id] ?? [])
                .map { $0.fixture.name.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty && seen.insert($0).inserted }
            return SpaceString(controller: controller, lightNames: names)
        }
    }
}

public struct Device: Decodable, Identifiable, Sendable, Equatable {
    public var id: String
    public var name: String
    public var ip: String
    public var kind: String
    public var enabled: Bool
    public var ledCount: Int
}

/// A light: all or part of a string, with what it is showing.
public struct Light: Decodable, Identifiable, Sendable {
    public struct Fixture: Decodable, Sendable {
        public var id: String
        public var name: String
        public var deviceId: String
        public var group: Int?
        public var seasonal: Bool?
    }

    public struct State: Decodable, Sendable {
        public struct Look: Decodable, Sendable {
            public var scriptId: String
        }

        public var power: Bool
        public var brightness: Double
        public var look: Look
        public var presetId: String?
        public var playlistId: String?
    }

    public var fixture: Fixture
    public var state: State
    public var layout: EffectPreviewLayout?
    public var id: String { fixture.id }
}

public struct EffectPreviewLayout: Decodable, Sendable {
    public let aspect: Double
    public let points: [[Double]]

    public static let curtain: Self = {
        let points: [[Double]] = (0..<625).map { index -> [Double] in
            let x = Double(index / 25) / 24.0
            let y = 1.0 - Double(index % 25) / 24.0
            return [x, y, 0.5]
        }
        return Self(aspect: 1, points: points)
    }()

    public var isUsable: Bool {
        !points.isEmpty && points.count <= 50_000 && aspect.isFinite && aspect > 0
            && points.allSatisfy { $0.count >= 2 && $0[0].isFinite && $0[1].isFinite }
    }

    /// A straight or uncalibrated string renders as a nearly invisible line in
    /// a thumbnail. Use the server's demo curtain for those browsing previews.
    public var isUsefulForGallery: Bool {
        guard isUsable else { return false }
        let x = points.map { $0[0] }
        let y = points.map { $0[1] }
        return (x.max()! - x.min()! > 0.15) && (y.max()! - y.min()! > 0.15)
    }
}

public struct Script: Decodable, Identifiable, Sendable {
    public var id: String
    public var kind: String
    public var name: String
    struct Meta: Decodable, Sendable { var description: String? }
    private var summary: String?
    private var meta: Meta?
    public var description: String? { meta?.description ?? summary }

    enum CodingKeys: String, CodingKey {
        case id, kind, name, meta
        case summary = "description"
    }
}

public struct Preset: Decodable, Identifiable, Sendable {
    public var id: String
    public var name: String
}

public struct Playlist: Decodable, Identifiable, Sendable {
    public var id: String
    public var name: String
}

/// A string found on the network.
public struct DiscoveredDevice: Decodable, Identifiable, Sendable, Equatable {
    public var ip: String
    public var name: String
    public var reportedName: String?
    public var product: String?
    public var productCode: String?
    public var leds: Int?
    public var id: String { ip }

    public var modelName: String {
        let code = (productCode ?? product)?.uppercased()
        // Compatibility with servers that still send the raw controller code.
        switch code {
        case "PLUS", "TWPLUS", "TWPLUSCTRL23": return "Twinkly Plus"
        case "TW3R", "TW3RD", "TW3RS", "TWKS", "TW3RD140SPP", "TW3RS200SPP": return "Twinkly Reindeer"
        default:
            if let product, product.hasPrefix("Twinkly ") { return product }
            return "Twinkly"
        }
    }

    public var displayName: String {
        for candidate in [reportedName, name].compactMap({ $0 }) {
            let value = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
            // Factory broadcast IDs aren't household names.
            if !value.isEmpty, value.caseInsensitiveCompare("Twinkly") != .orderedSame,
                !value.lowercased().hasPrefix("twinkly_"), value != ip, value != productCode
            {
                return value
            }
        }
        return modelName
    }

    /// Reserve names before submitting a batch. Two controllers often report
    /// the same default name, and the server derives its device ID from it.
    public static func suggestedNames(for devices: [DiscoveredDevice], avoiding reserved: [String]) -> [String: String] {
        var used = Set(reserved.map(slug))
        var names: [String: String] = [:]
        for device in devices where names[device.ip] == nil {
            let head = slug(device.displayName).isEmpty ? device.modelName : device.displayName
            var candidate = head
            var suffix = 2
            while !used.insert(slug(candidate)).inserted {
                candidate = "\(head) \(suffix)"
                suffix += 1
            }
            names[device.ip] = candidate
        }
        return names
    }

    private static func slug(_ name: String) -> String {
        name.lowercased().unicodeScalars.split { scalar in
            !(scalar.value >= 97 && scalar.value <= 122 || scalar.value >= 48 && scalar.value <= 57)
        }.map { String(String.UnicodeScalarView($0)) }.joined(separator: "-")
    }
}

public struct MapString: Decodable, Sendable {
    public var deviceId: String
    public var name: String
    public var ledCount: Int
}

/// How many of a map's LEDs are known each way.
public struct FixCounts: Decodable, Sendable, Equatable {
    public var crossed: Int
    public var ray: Int
    public var between: Int
    public var flat: Int
    public var unknown: Int
}

public struct MapSummary: Decodable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var devices: [MapString]
    public var ledCount: Int
    public var views: Int
    public var counts: FixCounts
    public var applied: Bool
}

public struct MapView: Decodable, Identifiable, Sendable {
    public var id: String
    public var created: Int
    public var seen: Int
    public var agreed: Int
    /// Where the camera stood and which way it looked, in the map's own
    /// space, once the map could place this angle.
    public var position: [Float]?
    public var forward: [Float]?
}

/// One LED of a map. The server sends each as `[x, y, z, confidence, fix, views]`:
/// x right, y up, z towards the first camera, the whole map about one unit across.
public struct MapLed: Decodable, Sendable, Equatable {
    public var x: Float
    public var y: Float
    public var z: Float
    /// 0 (a guess) to 1 (pinned down).
    public var confidence: Float
    /// `crossed`, `ray`, `between`, `flat` or `unknown`.
    public var fix: String

    public var placed: Bool { fix != "unknown" }

    public init(from decoder: Decoder) throws {
        var values = try decoder.unkeyedContainer()
        x = try values.decode(Float.self)
        y = try values.decode(Float.self)
        z = try values.decode(Float.self)
        confidence = try values.decode(Float.self)
        fix = try values.decode(String.self)
    }
}

/// Where a map sits in one ARKit tracking session.
public struct MapWorld: Decodable, Sendable {
    public var session: String
    /// Map coordinates to that session's world, 16 numbers column by column.
    public var toWorld: [Float]
}

public struct MapDetail: Decodable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var devices: [MapString]
    public var ledCount: Int
    public var views: [MapView]
    public var counts: FixCounts
    public var applied: Bool
    public var problem: String?
    /// The longest side of the lights in metres, once a tracked scan has measured it.
    public var spanM: Double?
    /// Every LED of every string, in map order. Absent from older servers.
    public var leds: [MapLed]?
    public var world: MapWorld?
}

public struct ScanStart: Decodable, Sendable {
    public var scanId: String
    /// Total frames in one round (All-OFF, All-ON, plus one per SECDED bit).
    public var frames: Int
    /// Number of SECDED bit frames.
    public var bits: Int
    /// Number of data bits.
    public var dataBits: Int
    /// Total LEDs in the map.
    public var ledCount: Int
    /// Duration each step is displayed on the strings, in milliseconds.
    public var stepMs: Int
}

/// The server's answer after submitting one on-device decoded angle.
public struct AddViewResult: Decodable, Sendable {
    public struct StringCount: Decodable, Sendable {
        public var name: String
        public var seen: Int
        public var of: Int
    }

    public var found: Int
    public var strings: [StringCount]
    public var washedOut: Double?
    public var drift: Double?
    public var map: MapDetail
}

/// The camera's own account of a picture, as ARKit gives it, sent along
/// with decoded sightings so the map knows where the phone stood.
public struct CameraReport: Encodable, Sendable, Equatable {
    public var fx: Float
    public var fy: Float
    public var cx: Float
    public var cy: Float
    public var width: Float
    public var height: Float
    /// Camera to world, column by column.
    public var transform: [Float]
    /// One per tracking session: positions only compare within it.
    public var session: String
    /// Whether ARKit tracking was `.normal` (not `.limited`).
    public var trackingNormal: Bool

    public init(
        fx: Float, fy: Float, cx: Float, cy: Float, width: Float, height: Float,
        transform: [Float], session: String, trackingNormal: Bool = true
    ) {
        self.fx = fx
        self.fy = fy
        self.cx = cx
        self.cy = cy
        self.width = width
        self.height = height
        self.transform = transform
        self.session = session
        self.trackingNormal = trackingNormal
    }

    /// As the `X-Glimmer-Camera` header.
    public var header: String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        return String(decoding: (try? encoder.encode(self)) ?? Data(), as: UTF8.self)
    }
}

/// Round-trips settings this app doesn't edit, without pulling in the entire
/// server-side settings model. Preserve exact integers such as LED indices.
enum JSONValue: Codable, Equatable, Sendable {
    case string(String), integer(Int64), unsigned(UInt64), number(Double), bool(Bool), object([String: Self]), array([Self]), null

    init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        if value.decodeNil() { self = .null }
        else if let v = try? value.decode(Bool.self) { self = .bool(v) }
        else if let v = try? value.decode(Int64.self) { self = .integer(v) }
        else if let v = try? value.decode(UInt64.self) { self = .unsigned(v) }
        else if let v = try? value.decode(Double.self) { self = .number(v) }
        else if let v = try? value.decode(String.self) { self = .string(v) }
        else if let v = try? value.decode([String: Self].self) { self = .object(v) }
        else { self = .array(try value.decode([Self].self)) }
    }

    func encode(to encoder: Encoder) throws {
        var value = encoder.singleValueContainer()
        switch self {
        case .string(let v): try value.encode(v)
        case .integer(let v): try value.encode(v)
        case .unsigned(let v): try value.encode(v)
        case .number(let v): try value.encode(v)
        case .bool(let v): try value.encode(v)
        case .object(let v): try value.encode(v)
        case .array(let v): try value.encode(v)
        case .null: try value.encodeNil()
        }
    }
}
