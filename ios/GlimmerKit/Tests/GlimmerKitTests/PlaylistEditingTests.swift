import XCTest

@testable import GlimmerKit

final class PlaylistEditingTests: XCTestCase {
    private let origin = URL(string: "https://glimmer.example.com")!
    private let existing = ##"{"id":"holiday","name":"Holiday","shuffle":false,"transitions":[{"scriptId":"fade","durationMs":250,"params":{"n":2}}],"season":{"easter":[-2,1]},"lights":null,"autoEnabled":true,"builtin":true,"removed":["obsolete"],"sort":2,"entries":[{"scriptId":"spark","presetId":"happy","durationS":123.5,"enabled":true,"params":{"glow":0.42},"colors":["#ffffff"]}]}"##

    func testEditingPreservesHolidayRuleAndAdvancedEntryFields() async throws {
        Stub.reset([
            "GET /api/playlists": (200, "[\(existing)]"),
            "PUT /api/playlists/holiday": (200, existing),
        ])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        var playlist = try await XCTUnwrapPlaylist(client)
        XCTAssertEqual(playlist.season, .holiday)
        playlist.name = "  Updated  "
        playlist.entries[0].enabled = false
        playlist.entries[0].durationS = 25
        _ = try await client.savePlaylist(playlist)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[2]) as? [String: Any])
        XCTAssertEqual(sent["name"] as? String, "Updated")
        XCTAssertEqual((sent["season"] as? [String: [Int]])?["easter"], [-2, 1])
        XCTAssertTrue(sent["lights"] is NSNull)
        XCTAssertNil(sent["removed"])
        let transitions = try XCTUnwrap(sent["transitions"] as? [[String: Any]])
        XCTAssertEqual(transitions.first?["scriptId"] as? String, "fade")
        let entries = try XCTUnwrap(sent["entries"] as? [[String: Any]])
        XCTAssertEqual(entries.first?["presetId"] as? String, "happy")
        XCTAssertEqual(entries.first?["durationS"] as? Double, 25)
        XCTAssertEqual(entries.first?["enabled"] as? Bool, false)
        XCTAssertEqual(entries.first?["colors"] as? [String], ["#ffffff"])
        XCTAssertEqual((entries.first?["params"] as? [String: Double])?["glow"], 0.42)
    }

    func testCreateIncludesAnnualDateRangeAndTargetLightsButDoesNotPlay() async throws {
        Stub.reset(["POST /api/playlists": (200, existing)])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        var playlist = EditablePlaylist()
        playlist.name = "December"
        playlist.shuffle = true
        playlist.entries = [
            EditablePlaylistEntry(scriptId: "twinkle"),
            EditablePlaylistEntry(scriptId: "snow", presetId: "heavy-snow")
        ]
        playlist.season = .annual(from: "12-01", to: "01-06")
        playlist.autoEnabled = true
        playlist.lights = ["porch", "tree"]
        _ = try await client.savePlaylist(playlist)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: Stub.bodies[0]) as? [String: Any])
        XCTAssertEqual(sent["lights"] as? [String], ["porch", "tree"])
        XCTAssertEqual(sent["season"] as? [String: String], ["from": "12-01", "to": "01-06"])
        XCTAssertEqual(sent["autoEnabled"] as? Bool, true)
        XCTAssertEqual(sent["shuffle"] as? Bool, true)
        let entries = try XCTUnwrap(sent["entries"] as? [[String: Any]])
        XCTAssertEqual(entries.compactMap { $0["scriptId"] as? String }, ["twinkle", "snow"])
        XCTAssertEqual(entries.last?["presetId"] as? String, "heavy-snow")
        XCTAssertEqual(Stub.seen.map { $0.url?.path }, ["/api/playlists"])
    }

    func testDoesNotReplacePlaylistEditedElsewhere() async throws {
        Stub.reset(["GET /api/playlists": (200, "[\(existing)]")])
        let client = GlimmerClient(origin: origin, token: "abc", session: Stub.session())
        var playlist = try await XCTUnwrapPlaylist(client)
        playlist.shuffle = true
        Stub.reset(["GET /api/playlists": (200, "[\(existing.replacingOccurrences(of: "Holiday", with: "Web edit"))]")])
        do {
            _ = try await client.savePlaylist(playlist)
            XCTFail("Expected a conflict")
        } catch let error as GlimmerError {
            XCTAssertEqual(error.status, 409)
            XCTAssertEqual(Stub.seen.map(\.httpMethod), ["GET"])
        }
    }

    private func XCTUnwrapPlaylist(_ client: GlimmerClient) async throws -> EditablePlaylist {
        let list = try await client.editablePlaylists()
        return try XCTUnwrap(list.first)
    }
}
