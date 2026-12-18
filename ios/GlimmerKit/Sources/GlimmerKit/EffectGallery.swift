import Foundation

/// A frame from the same renderer the web effect gallery uses.
public struct EffectGalleryFrame: Equatable, Sendable {
    public let scriptID: String
    public let rgb: [UInt8]

    public init?(_ data: Data, pixels: Int) {
        guard pixels > 0, pixels <= 50_000, let length = data.first, length > 0,
              data.count == 1 + Int(length) + pixels * 3
        else { return nil }
        let id = data.dropFirst().prefix(Int(length))
        guard let scriptID = String(bytes: id, encoding: .utf8), !scriptID.isEmpty else { return nil }
        self.scriptID = scriptID
        rgb = Array(data.dropFirst(1 + Int(length)))
    }
}

public extension GlimmerClient {
    /// Read-only. The server renders RGB frames in memory, not on the lights.
    func effectGallerySocket() -> URLSessionWebSocketTask {
        var request = request("GET", "/api/gallery")
        var components = URLComponents(url: request.url!, resolvingAgainstBaseURL: false)!
        components.scheme = components.scheme == "https" ? "wss" : "ws"
        request.url = components.url
        return session.webSocketTask(with: request)
    }

    static func effectGalleryJob(for fixtureID: String?) throws -> String {
        struct Job: Encodable { let kind = "effect"; var fixtureId: String? }
        return String(decoding: try JSONEncoder().encode(Job(fixtureId: fixtureID)), as: UTF8.self)
    }

    static func effectGalleryVisible(_ ids: [String]) throws -> String {
        struct Visible: Encodable { var visible: [String] }
        return String(decoding: try JSONEncoder().encode(Visible(visible: ids)), as: UTF8.self)
    }
}
