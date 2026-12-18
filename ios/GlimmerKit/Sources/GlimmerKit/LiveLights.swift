import Foundation

/// The server's last reading for a physical controller, keyed by device ID.
public struct LightDeviceStatus: Decodable, Sendable, Equatable {
    public let online: Bool
    public let output: String?
    public let mode: String?
    public let error: String?
    public let fixtureErrors: [String: String]?

    public enum ObservedPower: Equatable, Sendable { case on, off, unknown }

    /// Connection and power are independent. Idle is Glimmer's output state,
    /// not a reading of the physical controller.
    public var observedPower: ObservedPower {
        guard online else { return .unknown }
        switch mode?.lowercased() {
        case "off": return .off
        case "on", "movie", "playlist", "effect", "color", "demo": return .on
        default: return .unknown
        }
    }

    public var controlledExternally: Bool {
        online && output == "idle" && (observedPower == .on || mode == "rt")
    }
}

/// A text message on the live socket. Binary frames are for the web light mirror.
public enum LiveLightEvent: Equatable, Sendable {
    case status([String: LightDeviceStatus])
    case lightChanged(String)
    case configurationChanged

    public init?(text: String) {
        struct Envelope: Decodable {
            let type: String
            let status: [String: LightDeviceStatus]?
            let id: String?
        }
        guard let message = try? JSONDecoder().decode(Envelope.self, from: Data(text.utf8)) else {
            return nil
        }
        switch message.type {
        case "status":
            guard let status = message.status else { return nil }
            self = .status(status)
        case "state":
            guard let id = message.id else { return nil }
            self = .lightChanged(id)
        case "changed":
            self = .configurationChanged
        default:
            return nil
        }
    }
}

public extension GlimmerClient {
    /// Uses the same access token and HTTPS origin as the phone's REST calls.
    func lightStatusSocket() -> URLSessionWebSocketTask {
        var handshake = request("GET", "/api/live")
        var components = URLComponents(url: handshake.url!, resolvingAgainstBaseURL: false)!
        components.scheme = components.scheme == "https" ? "wss" : "ws"
        handshake.url = components.url!
        return session.webSocketTask(with: handshake)
    }
}

public extension GlimmerError {
    /// The websocket could not upgrade because the existing link has expired.
    static var sessionExpired: Self { Self(message: "This phone is no longer linked.", status: 401) }
}
