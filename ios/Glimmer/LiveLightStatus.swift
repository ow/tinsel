import Foundation
import GlimmerKit
import SwiftUI

/// One foreground subscription for the Lights tab. The socket only reads
/// controller telemetry and change notifications; the REST snapshot remains
/// the single source for light settings, power, and playback selections.
@MainActor
final class LiveLightStatus: ObservableObject {
    enum Connection {
        case connecting
        case live
        case reconnecting
    }

    @Published private(set) var connection: Connection = .connecting
    @Published private(set) var devices: [String: LightDeviceStatus] = [:]

    private var owner: UUID?
    private var socket: URLSessionWebSocketTask?
    private let clock = ContinuousClock()
    private var heartbeat: ContinuousClock.Instant?
    private var queuedRefresh: Task<Void, Never>?
    private var shouldRefreshAgain = false
    private typealias Refresh = @MainActor () async -> Void

    /// Call from `.task(id: scenePhase)` in the active scene only. Cancellation
    /// closes the socket even when URLSession is suspended waiting for traffic.
    func run(
        client: GlimmerClient,
        refresh: @escaping @MainActor () async -> Void,
        onSignedOut: @escaping @MainActor (GlimmerError) -> Void
    ) async {
        guard !Task.isCancelled else { return }
        let id = UUID()
        owner = id
        socket?.cancel(with: .goingAway, reason: nil)
        queuedRefresh?.cancel()
        queuedRefresh = nil
        shouldRefreshAgain = false
        devices = [:]
        connection = .connecting
        defer {
            if owner == id {
                owner = nil
                socket = nil
                queuedRefresh?.cancel()
                queuedRefresh = nil
                shouldRefreshAgain = false
            }
        }

        // Render immediately, even when the websocket upgrade is slow or blocked.
        scheduleRefresh(owner: id, action: refresh, immediate: true)
        var retry: Double = 1
        while !Task.isCancelled, owner == id {
            let current = client.lightStatusSocket()
            socket = current
            heartbeat = nil
            current.resume()
            do {
                try await withTaskCancellationHandler {
                    try await withThrowingTaskGroup(of: Void.self) { tasks in
                        tasks.addTask {
                            try await self.receive(current, owner: id, refresh: refresh)
                        }
                        tasks.addTask {
                            try await self.checkHeartbeat(owner: id)
                        }
                        defer {
                            current.cancel(with: .goingAway, reason: nil)
                            tasks.cancelAll()
                        }
                        _ = try await tasks.next()
                    }
                } onCancel: {
                    current.cancel(with: .goingAway, reason: nil)
                }
            } catch {
                guard !Task.isCancelled, owner == id else { break }
                if (current.response as? HTTPURLResponse)?.statusCode == 401 {
                    onSignedOut(.sessionExpired)
                    break
                }
            }

            guard !Task.isCancelled, owner == id else { break }
            if heartbeat != nil { retry = 1 }
            connection = .reconnecting
            devices = [:]
            // A proxy can block upgrades but still pass ordinary REST. Refresh
            // on failure as well so the app still works in that configuration.
            scheduleRefresh(owner: id, action: refresh, immediate: true)
            try? await Task.sleep(for: .seconds(retry))
            retry = min(15, retry * 2)
        }
    }

    private func receive(_ socket: URLSessionWebSocketTask, owner id: UUID, refresh: @escaping Refresh) async throws {
        while !Task.isCancelled, owner == id {
            let raw = try await socket.receive()
            try Task.checkCancellation()
            guard owner == id, case .string(let text) = raw, let event = LiveLightEvent(text: text) else { continue }
            switch event {
            case .status(let current):
                heartbeat = clock.now
                if devices != current { devices = current }
                if connection != .live {
                    connection = .live
                    // Catch up on edits made while the socket was connecting.
                    scheduleRefresh(owner: id, action: refresh, immediate: true)
                }
            case .lightChanged, .configurationChanged:
                scheduleRefresh(owner: id, action: refresh)
            }
        }
    }

    private func checkHeartbeat(owner id: UUID) async throws {
        let started = clock.now
        while !Task.isCancelled, owner == id {
            try await Task.sleep(for: .seconds(2))
            if (heartbeat ?? started).duration(to: clock.now) > .seconds(7) {
                throw URLError(.timedOut)
            }
        }
    }

    private func scheduleRefresh(owner id: UUID, action: @escaping Refresh, immediate: Bool = false) {
        if queuedRefresh != nil {
            // At most one in flight and one follow-up, even if several fixtures
            // change together. Keep notifications from starving a refresh.
            shouldRefreshAgain = true
            return
        }
        queuedRefresh = Task {
            if !immediate { try? await Task.sleep(for: .milliseconds(150)) }
            while !Task.isCancelled, self.owner == id {
                self.shouldRefreshAgain = false
                await action()
                guard self.owner == id, self.shouldRefreshAgain else { break }
                try? await Task.sleep(for: .milliseconds(150))
            }
            if self.owner == id { self.queuedRefresh = nil }
        }
    }
}
