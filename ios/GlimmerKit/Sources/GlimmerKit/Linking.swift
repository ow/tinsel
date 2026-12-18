import CryptoKit
import Foundation

/// Linking the phone to a server. The phone makes up a secret and shows
/// the server's sign-in page a hash of it; once whoever is signed in there
/// approves, the phone trades the secret itself for a session. The session
/// never appears in an address.
public struct LinkRequest: Sendable {
    public let origin: URL
    let secret: String

    public init(origin: URL) {
        self.origin = origin
        var bytes = [UInt8](repeating: 0, count: 32)
        for i in bytes.indices { bytes[i] = UInt8.random(in: 0...255, using: &Self.generator) }
        secret = bytes.map { String(format: "%02x", $0) }.joined()
    }

    init(origin: URL, secret: String) {
        self.origin = origin
        self.secret = secret
    }

    nonisolated(unsafe) static var generator = SystemRandomNumberGenerator()

    public var challenge: String {
        SHA256.hash(data: Data(secret.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    /// The page to open in a sign-in sheet. It ends at `glimmer://linked`.
    public var page: URL {
        URL(string: GlimmerClient(origin: origin, token: nil).originHeader + "/auth/app?challenge=\(challenge)")!
    }

    public static let callbackScheme = "glimmer"

    public struct Linked: Decodable, Sendable {
        public var token: String
        public var user: String
    }

    /// Collects the session once the link was approved.
    public func claim(session: URLSession = .shared) async throws -> Linked {
        struct Claim: Encodable { var secret: String }
        return try await GlimmerClient(origin: origin, token: nil, session: session)
            .send("POST", "/api/auth/app-token", Claim(secret: secret))
    }
}
