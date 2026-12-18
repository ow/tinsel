import XCTest
@testable import GlimmerKit

final class MapPlaybackTests: XCTestCase {
    let client = GlimmerClient(origin: URL(string: "https://glimmer.example.com")!, token: "abc", session: Stub.session())

    private func map(applied: Bool = true) -> String {
        """
        {"id":"patio","name":"Patio","devices":[{"deviceId":"front","name":"Front","ledCount":150},
        {"deviceId":"back","name":"Back","ledCount":150},{"deviceId":"disabled","name":"Disabled","ledCount":150}],
        "ledCount":450,"views":[],"counts":{"crossed":0,"ray":0,"between":0,"flat":0,"unknown":450},"applied":\(applied)}
        """
    }

    private func state(sync: Bool, includeBack: Bool = true) -> String {
        func item(_ id: String, _ group: Int) -> String {
            #"{"fixture":{"id":"\#(id)","name":"\#(id)","deviceId":"\#(id)","group":\#(group)},"state":{"power":false,"brightness":1,"look":{"scriptId":"rainbow"}}}"#
        }
        let fixtures = [item("front", 0), item("disabled", 0), item("outside", 0)] + (includeBack ? [item("back", 2)] : [])
        let devices = ["front", "back", "disabled", "outside"].map { id in
            #"{"id":"\#(id)","name":"\#(id)","ip":"192.0.2.8","kind":"twinkly","enabled":\#(id != "disabled"),"ledCount":150}"#
        }
        return """
        {"user":"QA","mapPlaylistSync":\(sync),"devices":[\(devices.joined(separator: ","))],
        "fixtures":[\(fixtures.joined(separator: ","))],"scripts":[{"id":"rainbow","kind":"effect","name":"Rainbow"}],
        "playlists":[{"id":"winter","name":"Winter"}]}
        """
    }

    func testPlaylistTargetsOnlyEnabledMapMembersWithoutWritingGroups() async throws {
        let reply = #"{"power":true,"brightness":1,"look":{"scriptId":"rainbow"}}"#
        Stub.reset([
            "GET /api/maps/patio": (200, map()),
            "GET /api/state": (200, state(sync: true)),
            "POST /api/fixtures/front/state": (200, reply),
            "POST /api/fixtures/back/state": (200, reply),
        ])
        let (target, catalogue) = try await client.mapPlaybackTarget(mapID: "patio")
        XCTAssertEqual(target.lightIDs, ["front", "back"])
        let playlist = try XCTUnwrap(catalogue.playlists?.first)
        let result = try await client.play(on: target, look: .playlist(playlist))
        XCTAssertEqual(result.accepted, 2)
        XCTAssertEqual(result.total, 2)
        let commands = Stub.seen.filter { $0.httpMethod != "GET" }
        XCTAssertEqual(commands.map { $0.url!.path }, ["/api/fixtures/front/state", "/api/fixtures/back/state"])
        XCTAssertTrue(commands.allSatisfy { $0.httpMethod == "POST" })
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[4]) as? [String: Any])
        let second = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[5]) as? [String: Any])
        let batch = try XCTUnwrap(body["playbackBatch"] as? String)
        XCTAssertNotNil(UUID(uuidString: batch))
        XCTAssertEqual(second["playbackBatch"] as? String, batch)
        XCTAssertEqual(body["playlist"] as? String, "winter")
        XCTAssertEqual(body["power"] as? Bool, true)
    }

    func testPresetSendsThePlaybackBatchOnlyWhenSupplied() async throws {
        let reply = #"{"power":true,"brightness":1,"look":{"scriptId":"rainbow"}}"#
        Stub.reset(["POST /api/fixtures/front/state": (200, reply)])
        let batch = UUID()
        try await client.setPreset(light: "front", presetId: "dusk", playbackBatch: batch)
        try await client.setPreset(light: "front", presetId: "dusk")
        let first = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[0]) as? [String: Any])
        let second = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[1]) as? [String: Any])
        XCTAssertEqual(first["playbackBatch"] as? String, batch.uuidString)
        XCTAssertNil(second["playbackBatch"])
    }

    func testOlderServerDoesNotStartOutOfStepPlaylistAcrossManualGroups() async throws {
        Stub.reset(["GET /api/maps/patio": (200, map()), "GET /api/state": (200, state(sync: false))])
        let (target, catalogue) = try await client.mapPlaybackTarget(mapID: "patio")
        XCTAssertFalse(target.canSyncPlaylist)
        let playlist = try XCTUnwrap(catalogue.playlists?.first)
        do {
            _ = try await client.play(on: target, look: .playlist(playlist))
            XCTFail("Expected the old server's playlist to be rejected")
        } catch let error as GlimmerError {
            XCTAssertEqual(error.status, 409)
        }
        XCTAssertTrue(Stub.seen.allSatisfy { $0.httpMethod == "GET" })
    }

    func testMembershipChangesStopBeforeSendingCommands() async throws {
        Stub.reset(["GET /api/maps/patio": (200, map()), "GET /api/state": (200, state(sync: true))])
        let (target, catalogue) = try await client.mapPlaybackTarget(mapID: "patio")
        Stub.reset(["GET /api/maps/patio": (200, map()), "GET /api/state": (200, state(sync: true, includeBack: false))])
        do {
            _ = try await client.play(on: target, look: .effect(try XCTUnwrap(catalogue.scripts.first)))
            XCTFail("Expected changed membership to be rejected")
        } catch let error as GlimmerError {
            XCTAssertEqual(error.status, 409)
        }
        XCTAssertTrue(Stub.seen.allSatisfy { $0.httpMethod == "GET" })
    }
}
