import Foundation

/// Putting a new (or reset) Twinkly string on the home Wi-Fi without the
/// Twinkly app.
///
/// A string in setup mode opens its own network, `Twinkly_XXXXXX`, and
/// answers on 192.168.4.1. It is told the home network's name and password,
/// encrypted the way the Twinkly app does it: RC4 with a fixed secret XORed
/// with the string's own MAC address (the xled project documents this).
/// The same code runs in the server (`backend/src/onboard.rs`); the tests
/// hold both to the same results.
public enum TwinklySetup {
    /// Every string's setup network starts with this…
    public static let networkPrefix = "Twinkly_"
    /// …and has this password.
    public static let networkPassword = "Twinkly2019"
    public static let address = "192.168.4.1"

    static let legacyKey = Array("supersecretkey!!".utf8)
    static let currentKey: [UInt8] = [
        0x26, 0x80, 0xf5, 0x87, 0x9f, 0xee, 0x2c, 0x75, 0x11, 0xaa, 0x08, 0x15, 0x47, 0x44, 0x8e, 0x04,
        0x99, 0xcd, 0x68, 0x07, 0x6e, 0x09, 0x32, 0x62, 0x5d, 0xc4, 0xde, 0x7c, 0x38, 0x98, 0x9e, 0x88,
        0x80, 0xee, 0x2a, 0xb7, 0x33, 0x67, 0x8f, 0xa2, 0x0d, 0xcc, 0x85, 0xd8, 0x94, 0xcd, 0x94, 0x4f,
    ]

    static func rc4(key: [UInt8], _ data: [UInt8]) -> [UInt8] {
        var s = (0...255).map { UInt8($0) }
        var j: UInt8 = 0
        for i in 0..<256 {
            j = j &+ s[i] &+ key[i % key.count]
            s.swapAt(i, Int(j))
        }
        var i: UInt8 = 0
        j = 0
        return data.map { byte in
            i = i &+ 1
            j = j &+ s[Int(i)]
            s.swapAt(Int(i), Int(j))
            return byte ^ s[Int(s[Int(i)] &+ s[Int(j)])]
        }
    }

    /// Firmware 2.4.25 and later encrypt the network's name too, with the newer key.
    static func encryptsName(firmware: String) -> Bool {
        let parts = firmware.split(separator: ".").prefix(3).map { Int($0) ?? 0 }
        let v = parts + Array(repeating: 0, count: 3 - parts.count)
        return (v[0], v[1], v[2]) >= (2, 4, 25)
    }

    static func parse(mac: String) -> [UInt8]? {
        let parts = mac.split(whereSeparator: { $0 == ":" || $0 == "-" }).map { UInt8($0, radix: 16) }
        guard parts.count == 6, !parts.contains(nil) else { return nil }
        return parts.compactMap { $0 }
    }

    static func encrypt(_ value: String, mac: [UInt8], current: Bool) -> String {
        let secret = current ? currentKey : legacyKey
        let key = secret.enumerated().map { $1 ^ mac[$0 % 6] }
        var block = [UInt8](repeating: 0, count: 64)
        for (i, byte) in value.utf8.prefix(64).enumerated() { block[i] = byte }
        return Data(rc4(key: key, block)).base64EncodedString()
    }

    /// The body that tells the string which network to join.
    static func payload(mac: [UInt8], firmware: String, network: String, password: String) -> [String: Any] {
        var station: [String: Any] = ["dhcp": 1]
        if encryptsName(firmware: firmware) {
            station["encssid"] = encrypt(network, mac: mac, current: true)
            station["encpassword"] = encrypt(password, mac: mac, current: true)
        } else {
            station["ssid"] = network
            station["encpassword"] = encrypt(password, mac: mac, current: false)
        }
        return ["mode": 1, "station": station]
    }

    public struct Found: Sendable, Equatable {
        public var product: String
        public var leds: Int
        public var mac: String
        public var firmware: String
    }

    public struct Failure: LocalizedError {
        public var errorDescription: String?

        public init(errorDescription: String) {
            self.errorDescription = errorDescription
        }
    }

    static func json(_ request: URLRequest, _ session: URLSession) async throws -> [String: Any] {
        let (data, response) = try await session.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200,
            let object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { throw Failure(errorDescription: "The string didn't answer as a Twinkly does.") }
        if let code = object["code"] as? Int, code != 1000 {
            throw Failure(errorDescription: "The string refused (code \(code)).")
        }
        return object
    }

    static func url(_ base: String, _ path: String) -> URL { URL(string: "http://\(base)/xled/v1/\(path)")! }

    /// Asks the string in setup mode who it is. The phone has to be on the
    /// string's own network.
    public static func identify(at base: String = address, session: URLSession = .shared) async throws -> Found {
        var request = URLRequest(url: url(base, "gestalt"))
        request.timeoutInterval = 4
        let gestalt = try await json(request, session)
        var versionRequest = URLRequest(url: url(base, "fw/version"))
        versionRequest.timeoutInterval = 4
        let version = try await json(versionRequest, session)
        guard let mac = gestalt["mac"] as? String, parse(mac: mac) != nil else {
            throw Failure(errorDescription: "The string didn't say which string it is.")
        }
        return Found(
            product: gestalt["product_code"] as? String ?? "Twinkly",
            leds: gestalt["number_of_led"] as? Int ?? 0,
            mac: mac,
            firmware: version["version"] as? String ?? ""
        )
    }

    /// Tells the string which Wi-Fi to join. It leaves setup mode and its
    /// own network disappears.
    public static func join(
        _ string: Found, network: String, password: String,
        at base: String = address, session: URLSession = .shared
    ) async throws {
        guard let mac = parse(mac: string.mac) else {
            throw Failure(errorDescription: "The string didn't say which string it is.")
        }
        var request = URLRequest(url: url(base, "network/status"))
        request.httpMethod = "POST"
        request.timeoutInterval = 8
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(
            withJSONObject: payload(mac: mac, firmware: string.firmware, network: network, password: password))
        _ = try await json(request, session)
    }
}
