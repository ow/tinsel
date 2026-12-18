import Foundation

public struct GlimmerError: LocalizedError, Equatable {
    public var message: String
    public var status: Int
    public var errorDescription: String? { message }

    /// The session ended on the server: the phone has to be linked again.
    public var signedOut: Bool { status == 401 }
}

/// A Glimmer server, as the signed-in phone sees it.
public struct GlimmerClient: Sendable {
    public let origin: URL
    let token: String?
    let session: URLSession

    public init(origin: URL, token: String?, session: URLSession = .shared) {
        self.origin = origin
        self.token = token
        self.session = session
    }

    /// The address as the server knows itself: scheme, host and port, nothing after.
    public static func origin(from typed: String) -> URL? {
        var text = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "https://" + text }
        guard var parts = URLComponents(string: text), let host = parts.host, !host.isEmpty,
            parts.scheme == "https" || parts.scheme == "http"
        else { return nil }
        parts.path = ""
        parts.query = nil
        parts.fragment = nil
        return parts.url
    }

    var originHeader: String {
        var text = origin.absoluteString
        while text.hasSuffix("/") { text.removeLast() }
        return text
    }

    func request(_ method: String, _ path: String) -> URLRequest {
        var request = URLRequest(url: URL(string: originHeader + path)!)
        request.httpMethod = method
        // The server only takes changes from its own address.
        request.setValue(originHeader, forHTTPHeaderField: "Origin")
        if let token {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        return request
    }

    func run<T: Decodable>(_ request: URLRequest) async throws -> T {
        let (data, response) = try await session.data(for: request)
        try checkStatus(data, response)
        return try JSONDecoder().decode(T.self, from: data)
    }

    private func checkStatus(_ data: Data, _ response: URLResponse) throws {
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            let message =
                (try? JSONDecoder().decode(Problem.self, from: data))?.message
                ?? "The server answered \(status)."
            throw GlimmerError(message: message, status: status)
        }
    }

    func get<T: Decodable>(_ path: String) async throws -> T {
        try await run(request("GET", path))
    }

    func send<T: Decodable>(_ method: String, _ path: String, _ body: some Encodable) async throws -> T {
        var request = request(method, path)
        request.httpBody = try JSONEncoder().encode(body)
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        return try await run(request)
    }

    static func escape(_ id: String) -> String {
        id.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(.init(charactersIn: "-._~"))) ?? id
    }

    struct Empty: Codable {}
    struct Problem: Decodable { var message: String }
    struct Ok: Decodable {}

    // MARK: Lights

    public func state() async throws -> AppState { try await get("/api/state") }

    public func setPower(light: String, on: Bool, playbackBatch: UUID? = nil) async throws {
        struct Patch: Encodable { var power: Bool; var playbackBatch: UUID? }
        let _: Light.State = try await send("POST", "/api/fixtures/\(Self.escape(light))/state", Patch(power: on, playbackBatch: playbackBatch))
    }

    public func setBrightness(light: String, brightness: Double) async throws {
        struct Patch: Encodable { var brightness: Double }
        let _: Light.State = try await send("POST", "/api/fixtures/\(Self.escape(light))/state", Patch(brightness: brightness))
    }

    public func setEffect(light: String, scriptId: String, playbackBatch: UUID? = nil) async throws {
        struct Patch: Encodable {
            var scriptId: String
            var playbackBatch: UUID?
            var power = true
        }
        let _: Light.State = try await send("POST", "/api/fixtures/\(Self.escape(light))/state", Patch(scriptId: scriptId, playbackBatch: playbackBatch))
    }

    public func setPreset(light: String, presetId: String, playbackBatch: UUID? = nil) async throws {
        struct Patch: Encodable {
            var preset: String
            var playbackBatch: UUID?
            var power = true
        }
        let _: Light.State = try await send("POST", "/api/fixtures/\(Self.escape(light))/state", Patch(preset: presetId, playbackBatch: playbackBatch))
    }

    public func setPlaylist(light: String, playlistId: String, playbackBatch: UUID? = nil) async throws {
        struct Patch: Encodable {
            var playlist: String
            var playbackBatch: UUID?
            var power = true
        }
        let _: Light.State = try await send("POST", "/api/fixtures/\(Self.escape(light))/state", Patch(playlist: playlistId, playbackBatch: playbackBatch))
    }

    /// Change just the settings selected in the phone UI. The existing server
    /// endpoint takes a full fixture, so keep the current values for every
    /// other field, including ones this version of the app doesn't decode.
    public func updateLightSettings(
        light: String, name: String? = nil, group: Int? = nil, seasonal: Bool? = nil
    ) async throws -> Light.Fixture {
        let (data, response) = try await session.data(for: request("GET", "/api/state"))
        try checkStatus(data, response)
        struct Snapshot: Decodable {
            struct Row: Decodable { var fixture: [String: JSONValue] }
            var fixtures: [Row]
        }
        let state = try JSONDecoder().decode(Snapshot.self, from: data)
        guard var fixture = state.fixtures.first(where: { $0.fixture["id"] == .string(light) })?.fixture else {
            throw GlimmerError(message: "This light no longer exists.", status: 404)
        }
        if let name {
            let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !name.isEmpty else { throw GlimmerError(message: "Give the light a name.", status: 400) }
            fixture["name"] = .string(name)
        }
        if let group { fixture["group"] = .integer(Int64(group)) }
        if let seasonal { fixture["seasonal"] = .bool(seasonal) }
        return try await send("PUT", "/api/fixtures/\(Self.escape(light))", fixture)
    }

    // MARK: Strings

    /// Looks for strings on the server's network. Takes a few seconds.
    public func discover() async throws -> [DiscoveredDevice] {
        struct Found: Decodable { var devices: [DiscoveredDevice] }
        let found: Found = try await get("/api/devices/discover")
        return found.devices
    }

    public func addString(name: String, ip: String) async throws -> Device {
        struct New: Encodable {
            var name: String
            var ip: String
            var kind = "twinkly"
        }
        return try await send("POST", "/api/devices", New(name: name, ip: ip))
    }

    /// Briefly lights the entire string bright red so you can spot which physical string it is.
    public func identify(device: String) async throws {
        struct Flash: Encodable { var flash = true }
        let _: Ok = try await send("POST", "/api/devices/\(Self.escape(device))/identify", Flash())
    }

    // MARK: Maps

    public func maps() async throws -> [MapSummary] { try await get("/api/maps") }

    public func map(_ id: String) async throws -> MapDetail { try await get("/api/maps/\(Self.escape(id))") }

    /// A new map covering these strings (device ids), not scanned yet.
    public func createMap(name: String, strings: [String]) async throws -> MapDetail {
        struct New: Encodable {
            var name: String
            var deviceIds: [String]
        }
        return try await send("POST", "/api/maps", New(name: name, deviceIds: strings))
    }

    public func deleteMap(_ id: String) async throws {
        let _: Ok = try await run(request("DELETE", "/api/maps/\(Self.escape(id))"))
    }

    /// Removes one angle; the map is worked out again without it.
    public func removeAngle(map: String, view: String) async throws -> MapDetail {
        try await run(request("DELETE", "/api/maps/\(Self.escape(map))/views/\(Self.escape(view))"))
    }

    public func useMap(_ id: String, _ applied: Bool) async throws -> MapDetail {
        struct Edit: Encodable { var applied: Bool }
        return try await send("PUT", "/api/maps/\(Self.escape(id))", Edit(applied: applied))
    }

    /// Lights the map's strings white for aiming.
    public func startScan(map: String, brightness: Int) async throws -> ScanStart {
        struct Options: Encodable { var brightness: Int }
        return try await send("POST", "/api/maps/\(Self.escape(map))/scan", Options(brightness: brightness))
    }

    /// Begins cycling the SECDED binary code on the map's strings.
    public func beginScan(map: String, scan: String) async throws {
        let _: Ok = try await send("POST", "/api/maps/\(Self.escape(map))/scan/\(scan)/begin", Empty())
    }

    /// Submits one on-device decoded angle (sightings + ARKit pose + optional LiDAR depths).
    public func addView(map: String, decoded: DecodedAngle) async throws -> AddViewResult {
        struct Payload: Encodable {
            var width: Int
            var height: Int
            var sightings: [DecodedSighting]
            var camera: CameraReport
            var drift: Float
            var washedOut: Float
        }
        return try await send(
            "POST",
            "/api/maps/\(Self.escape(map))/views",
            Payload(
                width: decoded.width,
                height: decoded.height,
                sightings: decoded.sightings,
                camera: decoded.referenceCamera,
                drift: decoded.drift,
                washedOut: decoded.washedOut
            )
        )
    }

    /// Hands the strings back, whatever they were showing for the map.
    public func stopScan(map: String) async throws {
        let _: Ok = try await run(request("DELETE", "/api/maps/\(Self.escape(map))/scan"))
    }

    /// Shows on the strings how sure the map is of each LED, red to green.
    public func showQuality(map: String, on: Bool) async throws {
        struct Request: Encodable { var on: Bool }
        let _: Ok = try await send("POST", "/api/maps/\(Self.escape(map))/quality", Request(on: on))
    }

    // MARK: Linking

    /// Ends this phone's session on the server.
    public func unlink() async throws {
        let _: Ok = try await send("POST", "/api/auth/logout", Empty())
    }
}
