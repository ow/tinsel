import Foundation

public struct MapPlaybackTarget: Sendable {
    public let map: MapDetail
    public let lights: [Light]
    public let canSyncPlaylist: Bool

    public var lightIDs: Set<String> { Set(lights.map(\.id)) }

    init(map: MapDetail, state: AppState) {
        self.map = map
        let mapped = Set(map.devices.map(\.deviceId))
        let enabled = Set(state.devices.filter(\.enabled).map(\.id)).intersection(mapped)
        lights = state.fixtures.filter { enabled.contains($0.fixture.deviceId) }
        // The previous server can still sync these lights if they already
        // happen to share a group. Never edit their manual groups as a side effect.
        canSyncPlaylist = state.mapPlaylistSync == true || Set(lights.map { $0.fixture.group ?? 0 }).count <= 1
    }
}

public enum MapLook: Sendable {
    case effect(Script)
    case preset(Preset)
    case playlist(Playlist)

    public var name: String {
        switch self {
        case .effect(let value): value.name
        case .preset(let value): value.name
        case .playlist(let value): value.name
        }
    }
}

public struct MapPlaybackResult: Sendable {
    public let accepted: Int
    public let total: Int
    public let unconfirmed: [String]

    public var message: String {
        if accepted == total {
            return "Sent to \(total) \(total == 1 ? "light" : "lights")."
        }
        let names = Array(unconfirmed.prefix(3)).formatted(.list(type: .and))
        return "Sent to \(accepted) of \(total) lights. No confirmation for \(names). Check their state before retrying."
    }
}

public extension GlimmerClient {
    func mapPlaybackTarget(mapID: String) async throws -> (MapPlaybackTarget, AppState) {
        let map = try await map(mapID)
        let state = try await state()
        return (MapPlaybackTarget(map: map, state: state), state)
    }

    func play(on target: MapPlaybackTarget, look: MapLook) async throws -> MapPlaybackResult {
        let (fresh, _) = try await mapPlaybackTarget(mapID: target.map.id)
        guard fresh.map.applied else {
            throw GlimmerError(message: "Use this map before playing on it.", status: 409)
        }
        guard fresh.lightIDs == target.lightIDs else {
            throw GlimmerError(message: "The map’s available lights changed. Refresh the map and try again.", status: 409)
        }
        guard !fresh.lights.isEmpty else {
            throw GlimmerError(message: "This map has no enabled lights.", status: 409)
        }
        if case .playlist = look, !fresh.canSyncPlaylist {
            throw GlimmerError(message: "This server can’t keep a playlist in step across this map yet. It needs the map playback update.", status: 409)
        }
        let playbackBatch = UUID()
        var accepted = 0
        var unconfirmed: [String] = []
        for light in fresh.lights {
            do {
                try Task.checkCancellation()
                switch look {
                case .effect(let effect): try await setEffect(light: light.id, scriptId: effect.id, playbackBatch: playbackBatch)
                case .preset(let preset): try await setPreset(light: light.id, presetId: preset.id, playbackBatch: playbackBatch)
                case .playlist(let playlist): try await setPlaylist(light: light.id, playlistId: playlist.id, playbackBatch: playbackBatch)
                }
                accepted += 1
            } catch let error as GlimmerError where error.signedOut {
                // Don't discard a partial result when some writes already succeeded.
                if accepted == 0 { throw error }
                let remaining = fresh.lights.drop(while: { $0.id != light.id })
                unconfirmed += remaining.map(\.fixture.name)
                break
            } catch {
                unconfirmed.append(light.fixture.name)
            }
        }
        return MapPlaybackResult(accepted: accepted, total: fresh.lights.count, unconfirmed: unconfirmed)
    }
}
