import Foundation

/// An editable playlist, retaining fields the phone doesn't edit.
public struct EditablePlaylist: Decodable, Identifiable, Sendable {
    public enum Season: Equatable, Sendable {
        case annual(from: String, to: String)
        case holiday
    }

    public let id: String
    public var name: String
    public var shuffle: Bool
    public var entries: [EditablePlaylistEntry]
    public var season: Season?
    public var autoEnabled: Bool
    /// nil: all lights. An empty list is distinct from all.
    public var lights: Set<String>?
    private var original: [String: JSONValue]

    public init() {
        id = ""
        name = ""
        shuffle = false
        entries = []
        season = nil
        autoEnabled = false
        lights = nil
        original = [:]
    }

    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode([String: JSONValue].self)
        let fields = try JSONDecoder().decode(Fields.self, from: JSONEncoder().encode(raw))
        id = fields.id
        name = fields.name
        shuffle = fields.shuffle ?? false
        entries = fields.entries
        if case .object(let dates) = raw["season"] {
            if case .string(let from) = dates["from"], case .string(let to) = dates["to"] {
                season = .annual(from: from, to: to)
            } else {
                season = .holiday
            }
        } else {
            season = nil
        }
        autoEnabled = fields.autoEnabled ?? false
        lights = fields.lights.map(Set.init)
        original = raw
    }

    private struct Fields: Decodable {
        var id: String
        var name: String
        var entries: [EditablePlaylistEntry]
        var shuffle: Bool?
        var autoEnabled: Bool?
        var lights: [String]?
    }

    var requestBody: [String: JSONValue] {
        var body = original
        // These belong to the server, and aren't part of PlaylistBody.
        for key in ["id", "builtin", "removed", "sort"] { body.removeValue(forKey: key) }
        body["name"] = .string(name.trimmingCharacters(in: .whitespacesAndNewlines))
        body["shuffle"] = .bool(shuffle)
        body["entries"] = .array(entries.map { .object($0.requestBody) })
        body["autoEnabled"] = .bool(autoEnabled && season != nil)
        body["lights"] = lights.map { .array($0.sorted().map(JSONValue.string)) } ?? .null
        switch season {
        case .annual(let from, let to):
            body["season"] = .object(["from": .string(from), "to": .string(to)])
        case .holiday: break // Keep the exact holiday rule from the web editor.
        case nil: body["season"] = .null
        }
        return body
    }

    func hasSameOriginal(as other: Self) -> Bool { original == other.original }
}

public struct EditablePlaylistEntry: Decodable, Identifiable, Sendable {
    public let id = UUID()
    public let scriptId: String
    public let presetId: String?
    public var durationS: Double
    public var enabled: Bool
    private var original: [String: JSONValue]

    public init(scriptId: String, presetId: String? = nil) {
        self.scriptId = scriptId
        self.presetId = presetId
        durationS = 60
        enabled = true
        original = [:]
    }

    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode([String: JSONValue].self)
        let fields = try JSONDecoder().decode(Fields.self, from: JSONEncoder().encode(raw))
        scriptId = fields.scriptId
        presetId = fields.presetId
        durationS = fields.durationS ?? 60
        enabled = fields.enabled ?? true
        original = raw
    }

    var requestBody: [String: JSONValue] {
        var body = original
        body["scriptId"] = .string(scriptId)
        body["presetId"] = presetId.map(JSONValue.string) ?? .null
        body["durationS"] = .number(durationS)
        body["enabled"] = .bool(enabled)
        return body
    }

    private struct Fields: Decodable {
        var scriptId: String
        var presetId: String?
        var durationS: Double?
        var enabled: Bool?
    }
}

public struct PlaylistLibraryContext: Decodable, Sendable {
    public struct Preset: Decodable, Identifiable, Sendable {
        public let id: String
        public let name: String
        public let look: Light.State.Look
    }

    public let fixtures: [Light]
    public let scripts: [Script]
    public let presets: [Preset]?
}

public extension GlimmerClient {
    func playlistLibraryContext() async throws -> PlaylistLibraryContext { try await get("/api/state") }

    func editablePlaylists() async throws -> [EditablePlaylist] { try await get("/api/playlists") }

    func savePlaylist(_ playlist: EditablePlaylist) async throws -> EditablePlaylist {
        if playlist.id.isEmpty {
            return try await send("POST", "/api/playlists", playlist.requestBody)
        }
        // PUT replaces the whole record. Don't silently overwrite a web edit
        // made while this sheet was open, or recreate a deleted playlist.
        guard let current = try await editablePlaylists().first(where: { $0.id == playlist.id }),
            playlist.hasSameOriginal(as: current)
        else {
            throw GlimmerError(message: "This playlist changed. Close and reopen it to get the latest version.", status: 409)
        }
        return try await send("PUT", "/api/playlists/\(Self.escape(playlist.id))", playlist.requestBody)
    }
}
