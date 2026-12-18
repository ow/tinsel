import XCTest

@testable import GlimmerKit

/// Answers requests from a table, and remembers what was asked.
final class Stub: URLProtocol {
    nonisolated(unsafe) static var answers: [String: (Int, String)] = [:]
    nonisolated(unsafe) static var seen: [URLRequest] = []
    nonisolated(unsafe) static var bodies: [Data] = []

    static func session() -> URLSession {
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [Stub.self]
        return URLSession(configuration: config)
    }

    static func reset(_ answers: [String: (Int, String)]) {
        Stub.answers = answers
        seen = []
        bodies = []
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}

    override func startLoading() {
        Stub.seen.append(request)
        var body = request.httpBody ?? Data()
        if let stream = request.httpBodyStream {
            stream.open()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while stream.hasBytesAvailable {
                let n = stream.read(&buffer, maxLength: buffer.count)
                if n <= 0 { break }
                body.append(buffer, count: n)
            }
        }
        Stub.bodies.append(body)
        let key = "\(request.httpMethod ?? "GET") \(request.url!.path)"
        let (status, text) = Stub.answers[key] ?? (404, #"{"message":"No such thing"}"#)
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil, headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(text.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
}

final class GlimmerKitTests: XCTestCase {
    let origin = URL(string: "https://glimmer.example.com")!

    func testAddressesAreReducedToTheServersOrigin() {
        XCTAssertEqual(GlimmerClient.origin(from: " glimmer.example.com/maps?x=1 ")?.absoluteString, "https://glimmer.example.com")
        XCTAssertEqual(GlimmerClient.origin(from: "http://192.0.2.5:3111/")?.absoluteString, "http://192.0.2.5:3111")
        XCTAssertNil(GlimmerClient.origin(from: "ftp://example.com"))
        XCTAssertNil(GlimmerClient.origin(from: "   "))
    }

    func testRequestsCarryTheSessionAndTheServersOwnOrigin() async throws {
        Stub.reset(["POST /api/fixtures/Front door/state": (200, #"{"power":true,"brightness":1,"look":{"scriptId":"aurora"}}"#)])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        try await client.setPower(light: "Front door", on: true)
        let request = try XCTUnwrap(Stub.seen.first)
        XCTAssertEqual(request.url?.absoluteString, "https://glimmer.example.com/api/fixtures/Front%20door/state")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer abc")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Origin"), "https://glimmer.example.com")
        XCTAssertEqual(String(decoding: Stub.bodies[0], as: UTF8.self), #"{"power":true}"#)
    }

    func testTheServersOwnWordsAreTheError() async {
        Stub.reset(["GET /api/state": (401, #"{"message":"Sign in first."}"#)])
        let client = GlimmerClient(origin: origin, token: "old", session: Stub.session())
        do {
            _ = try await client.state()
            XCTFail("should have thrown")
        } catch let error as GlimmerError {
            XCTAssertEqual(error.message, "Sign in first.")
            XCTAssertTrue(error.signedOut)
        } catch {
            XCTFail("\(error)")
        }
    }

    func testStateAndMapsAreReadWithWhateverElseTheServerSends() async throws {
        Stub.reset([
            "GET /api/state": (200, """
                {"user":"Sam","mapped":[],"devices":[{"id":"tree","name":"Tree","ip":"192.0.2.20","kind":"twinkly","enabled":true,"ledCount":250,"output":{}}],
                 "fixtures":[{"fixture":{"id":"Tree","name":"Tree","deviceId":"tree","start":0},"state":{"power":false,"brightness":0.8,"look":{"scriptId":"aurora","params":{}}},"layout":null}],
                 "scripts":[{"id":"aurora","kind":"effect","name":"Aurora","meta":{}}],"settings":{}}
                """),
            "GET /api/maps/map-1": (200, """
                {"id":"map-1","name":"Front yard","devices":[{"deviceId":"tree","name":"Tree","ledCount":250}],"ledCount":250,
                 "views":[{"id":"view-1","created":1,"width":1920,"height":1440,"seen":200,"agreed":180,"position":[0,0,1]}],
                 "counts":{"crossed":180,"ray":20,"between":50,"flat":0,"unknown":0},"applied":false,"problem":null,"spanM":6.5,
                 "leds":[[0.25,-0.5,0.1,0.92,"crossed",3],[0,0,0,0,"unknown",0]],
                 "world":{"session":"walk","toWorld":[1,0,0,0,0,1,0,0,0,0,1,0,2,3,4,1]}}
                """),
        ])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        let state = try await client.state()
        XCTAssertEqual(state.fixtures.first?.state.look.scriptId, "aurora")
        XCTAssertEqual(state.devices.first?.ledCount, 250)
        let map = try await client.map("map-1")
        XCTAssertEqual(map.counts.crossed, 180)
        XCTAssertEqual(map.views.first?.agreed, 180)
        XCTAssertEqual(map.spanM, 6.5)
        XCTAssertEqual(map.views.first?.position, [0, 0, 1])
        let led = try XCTUnwrap(map.leds?.first)
        XCTAssertEqual([led.x, led.y, led.z, led.confidence], [0.25, -0.5, 0.1, 0.92])
        XCTAssertTrue(led.placed)
        XCTAssertEqual(map.leds?.last?.placed, false)
        XCTAssertEqual(map.world?.toWorld.count, 16)
    }

    func testRenameUsesLatestFixtureAndKeepsItsOtherSettings() async throws {
        let source = #"{"id":"Front door","name":"Old","deviceId":"string","group":2,"seasonal":false,"start":50,"count":100,"layout":{"kind":"grid","strand":20,"zigzag":true},"transitions":{"on":[{"scriptId":"fade","durationMs":500,"params":{"samples":[0.125,null,true]}}]}}"#
        Stub.reset([
            "GET /api/state": (200, #"{"fixtures":[{"fixture":{"id":"other","name":"Never touched"}},{"fixture":\#(source),"state":{"power":true}}]}"#),
            "PUT /api/fixtures/Front door": (200, #"{"id":"Front door","name":"Porch","deviceId":"string","group":2,"seasonal":false}"#),
        ])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        let saved = try await client.updateLightSettings(light: "Front door", name: "  Porch  ")
        XCTAssertEqual(saved.id, "Front door")
        XCTAssertEqual(saved.name, "Porch")
        XCTAssertEqual(saved.group, 2)
        XCTAssertEqual(saved.seasonal, false)
        XCTAssertEqual(Stub.seen.map(\.httpMethod), ["GET", "PUT"])
        XCTAssertTrue(Stub.seen[1].url!.absoluteString.hasSuffix("/Front%20door"))
        XCTAssertEqual(Stub.seen[1].value(forHTTPHeaderField: "Authorization"), "Bearer abc")
        var expected = try JSONDecoder().decode([String: JSONValue].self, from: Data(source.utf8))
        expected["name"] = .string("Porch")
        let savedBody = try JSONDecoder().decode([String: JSONValue].self, from: Stub.bodies[1])
        XCTAssertEqual(savedBody, expected)
    }

    func testPlaylistEditsDoNotOverwriteTheLatestName() async throws {
        Stub.reset([
            "GET /api/state": (200, #"{"fixtures":[{"fixture":{"id":"front","name":"Renamed on web","deviceId":"string","group":2,"seasonal":true}}]}"#),
            "PUT /api/fixtures/front": (200, #"{"id":"front","name":"Renamed on web","deviceId":"string","group":0,"seasonal":false}"#),
        ])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        _ = try await client.updateLightSettings(light: "front", group: 0, seasonal: false)
        let body = try JSONDecoder().decode([String: JSONValue].self, from: Stub.bodies[1])
        XCTAssertEqual(body["name"], .string("Renamed on web"))
        XCTAssertEqual(body["group"], .integer(0))
        XCTAssertEqual(body["seasonal"], .bool(false))
    }

    func testMissingLightDoesNotSendAnUpdate() async throws {
        Stub.reset(["GET /api/state": (200, #"{"fixtures":[{"fixture":{"id":"other","name":"Keep"}}]}"#)])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        do {
            _ = try await client.updateLightSettings(light: "removed", name: "Porch")
            XCTFail("Expected an error")
        } catch let error as GlimmerError {
            XCTAssertEqual(error.status, 404)
            XCTAssertEqual(Stub.seen.count, 1)
        }
    }

    func testAMapIsMadeFromTheStringsItCovers() async throws {
        Stub.reset(["POST /api/maps": (200, """
            {"id":"map-2","name":"Front yard","devices":[],"ledCount":0,"views":[],
             "counts":{"crossed":0,"ray":0,"between":0,"flat":0,"unknown":0},"applied":false}
            """)])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        let map = try await client.createMap(name: "Front yard", strings: ["tree", "pillar"])
        XCTAssertEqual(map.id, "map-2")
        XCTAssertNil(map.leds)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[0]) as? [String: Any])
        XCTAssertEqual(sent["name"] as? String, "Front yard")
        XCTAssertEqual(sent["deviceIds"] as? [String], ["tree", "pillar"])
    }

    func testDecodedViewGoesWithSightingsAndCameraReport() async throws {
        Stub.reset([
            "POST /api/maps/map-1/views": (
                200,
                #"{"found":1,"strings":[{"name":"Tree","seen":1,"of":100}],"washedOut":0.02,"drift":1.5,"map":{"id":"map-1","name":"Yard","devices":[{"deviceId":"tree","name":"Tree","ledCount":100}],"ledCount":100,"views":[],"counts":{"crossed":0,"ray":0,"between":0,"flat":1,"unknown":99},"applied":false}}"#
            )
        ])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        let camera = CameraReport(
            fx: 700, fy: 700, cx: 480, cy: 360, width: 960, height: 720,
            transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0.5, 1.5, 2, 1],
            session: "walk", trackingNormal: true)
        let decoded = DecodedAngle(
            width: 960, height: 720,
            sightings: [DecodedSighting(led: 4, x: 320.5, y: 240.25, quality: 0.9, depthM: 2.3)],
            referenceCamera: camera, drift: 1.5, washedOut: 0.02, correctedCount: 0)
        let answer = try await client.addView(map: "map-1", decoded: decoded)
        XCTAssertEqual(answer.found, 1)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[0]) as? [String: Any])
        XCTAssertEqual(sent["width"] as? Int, 960)
        let camSent = try XCTUnwrap(sent["camera"] as? [String: Any])
        XCTAssertEqual(Set(camSent.keys), ["fx", "fy", "cx", "cy", "width", "height", "transform", "session", "trackingNormal"])
        XCTAssertEqual(camSent["trackingNormal"] as? Bool, true)
    }

    func testLinkingTradesTheSecretForASession() async throws {
        let link = LinkRequest(origin: origin, secret: "abc")
        // SHA-256 of "abc".
        XCTAssertEqual(link.challenge, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        XCTAssertEqual(link.page.absoluteString, "https://glimmer.example.com/auth/app?challenge=\(link.challenge)")
        XCTAssertNotEqual(LinkRequest(origin: origin).challenge, LinkRequest(origin: origin).challenge)
        Stub.reset(["POST /api/auth/app-token": (200, #"{"token":"t0","user":"Sam"}"#)])
        let linked = try await link.claim(session: Stub.session())
        XCTAssertEqual(linked.token, "t0")
        XCTAssertEqual(String(decoding: Stub.bodies[0], as: UTF8.self), #"{"secret":"abc"}"#)
        XCTAssertNil(Stub.seen[0].value(forHTTPHeaderField: "Authorization"))
    }
}

final class TwinklySetupTests: XCTestCase {
    func testRC4MatchesTheKnownVector() {
        XCTAssertEqual(
            TwinklySetup.rc4(key: Array("Key".utf8), Array("Plaintext".utf8)),
            [0xbb, 0xf3, 0x16, 0xe8, 0xd9, 0x40, 0xaf, 0x0a, 0xd3])
    }

    /// The same inputs through the server's implementation (`backend/src/onboard.rs`).
    func testCredentialsComeOutAsTheServerMakesThem() {
        let mac: [UInt8] = [0x5c, 0xcf, 0x7f, 0x33, 0xaa, 0xff]
        XCTAssertEqual(
            TwinklySetup.encrypt("Home Network", mac: mac, current: true),
            "W9fSZAhbxWamPKOrqutebsmJZrNwdMJPOzmXLk4+0cjUTgXS/J+nZ9icDcTNb5P2Kb6TZP2TCNxpQGtnjetMrg==")
        XCTAssertEqual(
            TwinklySetup.encrypt("correct horse", mac: mac, current: false),
            "TJ3MlisujqIdeQA3GEQ0BhIji2HGVk1NHU5vGCHfyclFdX6R8Nd9BSXVKS5nj2FXGU6SWv9CIzztfAvGgTGLUw==")
    }

    func testFirmwareDecidesHowTheNetworkIsNamed() {
        XCTAssertFalse(TwinklySetup.encryptsName(firmware: "2.4.22"))
        XCTAssertTrue(TwinklySetup.encryptsName(firmware: "2.4.25"))
        XCTAssertTrue(TwinklySetup.encryptsName(firmware: "2.11.0"))
        XCTAssertFalse(TwinklySetup.encryptsName(firmware: ""))
        let mac: [UInt8] = [0, 0x11, 0x22, 0x33, 0x44, 0x55]
        let old = TwinklySetup.payload(mac: mac, firmware: "2.4.22", network: "home", password: "pw")["station"] as? [String: Any]
        XCTAssertEqual(old?["ssid"] as? String, "home")
        XCTAssertNil(old?["encssid"])
        let new = TwinklySetup.payload(mac: mac, firmware: "2.11.0", network: "home", password: "pw")["station"] as? [String: Any]
        XCTAssertNil(new?["ssid"])
        XCTAssertEqual((new?["encssid"] as? String)?.count, 88)
    }

    func testAStringIsAskedWhoItIsAndToldTheNetwork() async throws {
        Stub.reset([
            "GET /xled/v1/gestalt": (200, #"{"product_code":"TWS250STP","number_of_led":250,"mac":"5c:cf:7f:33:aa:ff","code":1000}"#),
            "GET /xled/v1/fw/version": (200, #"{"version":"2.11.0","code":1000}"#),
            "POST /xled/v1/network/status": (200, #"{"code":1000}"#),
        ])
        let found = try await TwinklySetup.identify(session: Stub.session())
        XCTAssertEqual(found, .init(product: "TWS250STP", leds: 250, mac: "5c:cf:7f:33:aa:ff", firmware: "2.11.0"))
        XCTAssertEqual(Stub.seen[0].url?.absoluteString, "http://192.168.4.1/xled/v1/gestalt")
        try await TwinklySetup.join(found, network: "Home Network", password: "pw", session: Stub.session())
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[2]) as? [String: Any])
        XCTAssertEqual(sent["mode"] as? Int, 1)
        XCTAssertEqual(
            (sent["station"] as? [String: Any])?["encssid"] as? String,
            "W9fSZAhbxWamPKOrqutebsmJZrNwdMJPOzmXLk4+0cjUTgXS/J+nZ9icDcTNb5P2Kb6TZP2TCNxpQGtnjetMrg==")
    }

    func testARefusalIsAnError() async {
        Stub.reset([
            "GET /xled/v1/gestalt": (200, #"{"product_code":"X","number_of_led":1,"mac":"nonsense","code":1000}"#),
            "GET /xled/v1/fw/version": (200, #"{"version":"2.11.0","code":1000}"#),
        ])
        do {
            _ = try await TwinklySetup.identify(session: Stub.session())
            XCTFail("should have thrown")
        } catch {}
    }
}
