import Foundation
import XCTest
@testable import GlimmerKit

final class LiveLightsTests: XCTestCase {
    func testStatusReadsActualEnginePayloadAndIgnoresRenderData() throws {
        let event = try XCTUnwrap(LiveLightEvent(text: #"{"type":"status","status":{"controller":{"online":false,"mode":"rt","output":"idle","fps":0.0,"lateFrames":0,"error":"No reply","movie":null,"fixtureErrors":{"Front porch":"Effect failed"},"gestalt":null},"other":{"online":true,"output":"live"}}}"#))
        guard case .status(let devices) = event else { return XCTFail("expected device status") }
        XCTAssertEqual(devices["controller"]?.online, false)
        XCTAssertEqual(devices["controller"]?.error, "No reply")
        XCTAssertEqual(devices["controller"]?.fixtureErrors?["Front porch"], "Effect failed")
        XCTAssertEqual(devices["other"]?.online, true)
        XCTAssertEqual(devices["other"]?.output, "live")
        XCTAssertNil(devices["other"]?.fixtureErrors)
        XCTAssertNil(devices["unreported"])
    }

    func testAnOnlineIdleControllerCanBeOffOrPlayingOutsideGlimmer() throws {
        let event = try XCTUnwrap(LiveLightEvent(text: #"{"type":"status","status":{"off":{"online":true,"mode":"off","output":"idle"},"external":{"online":true,"mode":"movie","output":"idle"},"unknown":{"online":true,"mode":null,"output":"idle"},"glimmer":{"online":true,"mode":"movie","output":"movie"},"offline":{"online":false,"mode":"movie","output":"idle"}}}"#))
        guard case .status(let devices) = event else { return XCTFail("expected device status") }
        XCTAssertEqual(devices["off"]?.observedPower, .off)
        XCTAssertEqual(devices["off"]?.controlledExternally, false)
        XCTAssertEqual(devices["external"]?.observedPower, .on)
        XCTAssertEqual(devices["external"]?.controlledExternally, true)
        XCTAssertEqual(devices["unknown"]?.observedPower, .unknown)
        XCTAssertEqual(devices["glimmer"]?.controlledExternally, false)
        XCTAssertEqual(devices["offline"]?.observedPower, .unknown)
        XCTAssertEqual(devices["offline"]?.controlledExternally, false)
    }

    func testChangeNotificationsAndMalformedMessages() {
        XCTAssertEqual(LiveLightEvent(text: #"{"type":"state","id":"Front porch"}"#), .lightChanged("Front porch"))
        XCTAssertEqual(LiveLightEvent(text: #"{"type":"changed"}"#), .configurationChanged)
        XCTAssertEqual(LiveLightEvent(text: #"{"type":"status","status":{}}"#), .status([:]))
        XCTAssertNil(LiveLightEvent(text: #"{"type":"unknown"}"#))
        XCTAssertNil(LiveLightEvent(text: #"{"type":"status"}"#))
        XCTAssertNil(LiveLightEvent(text: #"{"type":"state","id":null}"#))
        XCTAssertNil(LiveLightEvent(text: "not JSON"))
    }

    func testSocketAuthUsesMatchingOriginForSecureAndLoopbackConnections() throws {
        for (origin, expected) in [
            ("https://glimmer.example.com:3111", "wss://glimmer.example.com:3111/api/live"),
            ("http://127.0.0.1:3111", "ws://127.0.0.1:3111/api/live"),
        ] {
            let client = GlimmerClient(origin: URL(string: origin)!, token: "test")
            let socket = client.lightStatusSocket()
            defer { socket.cancel() }
            let request = try XCTUnwrap(socket.originalRequest)
            XCTAssertEqual(request.url?.absoluteString, expected)
            XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer test")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Origin"), origin)
        }
    }
}
