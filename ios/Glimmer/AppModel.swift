import Foundation
import GlimmerKit
import Security

/// Which server the phone is linked to, and as whom.
@MainActor
final class AppModel: ObservableObject {
    @Published private(set) var client: GlimmerClient?
    @Published private(set) var user: String?
    /// The address last typed, to start from when linking again.
    @Published var address: String

    private let defaults = UserDefaults.standard

    init() {
        address = defaults.string(forKey: "address") ?? ""
        user = defaults.string(forKey: "user")
        if let origin = GlimmerClient.origin(from: address), let token = Keychain.read() {
            client = GlimmerClient(origin: origin, token: token)
        }
        #if DEBUG
            // For trying the screens in the simulator: start out linked.
            let env = ProcessInfo.processInfo.environment
            if let typed = env["GLIMMER_DEBUG_ADDRESS"], let origin = GlimmerClient.origin(from: typed),
                let token = env["GLIMMER_DEBUG_TOKEN"]
            {
                user = "Debug"
                client = GlimmerClient(origin: origin, token: token)
            }
        #endif
    }

    /// The tab to open on: the first, unless a debug run asks for another.
    var firstTab: Int {
        #if DEBUG
            return Int(ProcessInfo.processInfo.environment["GLIMMER_DEBUG_TAB"] ?? "") ?? 0
        #else
            return 0
        #endif
    }

    func linked(origin: URL, as linked: LinkRequest.Linked) {
        Keychain.write(linked.token)
        address = origin.absoluteString
        defaults.set(address, forKey: "address")
        defaults.set(linked.user, forKey: "user")
        user = linked.user
        client = GlimmerClient(origin: origin, token: linked.token)
    }

    /// Forgets the session here, and ends it on the server when it can.
    func unlink() {
        let old = client
        Keychain.write(nil)
        client = nil
        Task { try? await old?.unlink() }
    }

    /// Words for an error; a session the server no longer knows sends the
    /// phone back to linking.
    func explain(_ error: Error) -> String {
        if let error = error as? GlimmerError, error.signedOut {
            Keychain.write(nil)
            client = nil
            return "This phone is no longer linked."
        }
        return error.localizedDescription
    }
}

/// The session's token, kept in the keychain.
enum Keychain {
    private static let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "glimmer-session",
    ]

    static func read() -> String? {
        var query = query
        query[kSecReturnData as String] = true
        var found: AnyObject?
        guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess, let data = found as? Data
        else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func write(_ token: String?) {
        SecItemDelete(query as CFDictionary)
        guard let token else { return }
        var item = query
        item[kSecValueData as String] = Data(token.utf8)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
        SecItemAdd(item as CFDictionary, nil)
    }
}
