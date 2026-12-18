import ARKit
import GlimmerKit

/// The phone's camera while a map is scanned. ARKit runs it, so every frame
/// comes with calibrated intrinsics, metric 6-DoF pose (y up), and—on Pro
/// iPhones—LiDAR scene depth, persisted across multiple angles in one session.
// Mutable capture state is only touched on `queue`; @Published properties only on main.
final class Camera: NSObject, ObservableObject, ARSessionDelegate, @unchecked Sendable {
    let session = ARSession()
    /// What to tell the person holding the phone, when tracking isn't ready.
    @Published private(set) var hint: String? = "Starting the camera…"
    @Published private(set) var trackingNormal = false

    static var supported: Bool { ARWorldTrackingConfiguration.isSupported }
    static var supportsLiDAR: Bool { ARWorldTrackingConfiguration.supportsFrameSemantics(.sceneDepth) }

    private let queue = DispatchQueue(label: "glimmer.camera")
    /// Names this run of tracking: positions only compare within it.
    private(set) var tracking = UUID().uuidString
    private var running = false
    private var device: AVCaptureDevice? { ARWorldTrackingConfiguration.configurableCaptureDeviceForPrimaryCamera }

    private struct BurstRecorder {
        let startTime: TimeInterval
        let duration: TimeInterval
        let targetWidth: Int
        let onProgress: @Sendable (Double) -> Void
        var frames: [LumaFrame]
        let continuation: CheckedContinuation<[LumaFrame], Never>
    }
    private var recorder: BurstRecorder?

    /// Starts the ARKit session if it isn't already running, keeping the same
    /// tracking session UUID across multiple angles of a map.
    func startIfNeeded() {
        guard Self.supported else {
            hint = "This device can't track its position, which scanning needs."
            return
        }
        guard !running else { return }
        running = true
        session.delegate = self
        session.delegateQueue = queue
        tracking = UUID().uuidString
        let config = ARWorldTrackingConfiguration()
        config.worldAlignment = .gravity
        if Self.supportsLiDAR {
            config.frameSemantics.insert(.sceneDepth)
        }
        session.run(config, options: [.resetTracking, .removeExistingAnchors])
    }

    func stop() {
        guard running else { return }
        running = false
        Task { await steady(false) }
        session.pause()
        queue.async {
            if let rec = self.recorder {
                self.recorder = nil
                rec.continuation.resume(returning: rec.frames)
            }
        }
    }

    /// Holds exposure, white balance and focus still for a short scan burst
    /// (`darker` stops under auto-exposure, preferring low ISO first), or hands
    /// them back to ARKit immediately after the burst.
    func steady(_ on: Bool, darker stops: Double = 0) async {
        guard let device else { return }
        guard (try? device.lockForConfiguration()) != nil else { return }

        if device.isWhiteBalanceModeSupported(on ? .locked : .continuousAutoWhiteBalance) {
            device.whiteBalanceMode = on ? .locked : .continuousAutoWhiteBalance
        }
        if device.isFocusModeSupported(on ? .locked : .continuousAutoFocus) {
            device.focusMode = on ? .locked : .continuousAutoFocus
        }

        if on, device.isExposureModeSupported(.custom) {
            let format = device.activeFormat
            let factor = pow(2.0, max(0.0, stops))
            var iso = Double(device.iso)
            var seconds = CMTimeGetSeconds(device.exposureDuration)
            let minISO = Double(format.minISO)
            let maxISO = Double(format.maxISO)
            let minDur = CMTimeGetSeconds(format.minExposureDuration)
            let maxDur = CMTimeGetSeconds(format.maxExposureDuration)

            // Prefer cutting ISO first for cleaner, lower-noise luma frames,
            // then shorten shutter duration for any remaining stops.
            let isoDrop = min(factor, max(1.0, iso / minISO))
            iso /= isoDrop
            let remFactor = factor / isoDrop
            seconds /= remFactor

            let clampedSeconds = min(max(seconds, minDur), maxDur)
            let range = CMTimeRange(start: format.minExposureDuration, end: format.maxExposureDuration)
            let targetDuration = CMTimeClampToRange(
                CMTime(seconds: clampedSeconds, preferredTimescale: 1_000_000),
                range: range
            )
            let targetISO = Float(min(max(iso, minISO), maxISO))

            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                device.setExposureModeCustom(duration: targetDuration, iso: targetISO) { _ in
                    continuation.resume()
                }
            }
            device.unlockForConfiguration()
            // Wait ~2 camera frames so the new exposure is active in ARFrame.
            try? await Task.sleep(for: .milliseconds(100))
            return
        }

        if on, device.isExposureModeSupported(.locked) {
            device.exposureMode = .locked
        } else if !on, device.isExposureModeSupported(.continuousAutoExposure) {
            device.exposureMode = .continuousAutoExposure
        }
        device.unlockForConfiguration()
    }

    /// Captures a burst of raw Y-plane luma frames at ARKit's native frame rate
    /// (~30–60 fps) with calibrated intrinsics, 6-DoF poses, and optional LiDAR
    /// depth maps.
    func recordBurst(
        durationSeconds: Double,
        targetWidth: Int = 960,
        onProgress: @escaping @Sendable (Double) -> Void
    ) async -> [LumaFrame] {
        await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                queue.async {
                    if let existing = self.recorder {
                        self.recorder = nil
                        existing.continuation.resume(returning: existing.frames)
                    }
                    self.recorder = BurstRecorder(
                        startTime: 0,
                        duration: durationSeconds,
                        targetWidth: targetWidth,
                        onProgress: onProgress,
                        frames: [],
                        continuation: continuation
                    )
                }
            }
        } onCancel: {
            queue.async {
                if let rec = self.recorder {
                    self.recorder = nil
                    rec.continuation.resume(returning: rec.frames)
                }
            }
        }
    }

    func session(_ session: ARSession, didUpdate frame: ARFrame) {
        guard var rec = recorder else { return }
        let start = rec.startTime == 0 ? frame.timestamp : rec.startTime
        let elapsed = frame.timestamp - start
        if let lumaFrame = extractLuma(from: frame, targetWidth: rec.targetWidth) {
            rec.frames.append(lumaFrame)
        }
        let progress = min(1.0, max(0.0, elapsed / rec.duration))
        rec.onProgress(progress)

        if elapsed >= rec.duration {
            recorder = nil
            rec.continuation.resume(returning: rec.frames)
        } else {
            recorder = BurstRecorder(
                startTime: start,
                duration: rec.duration,
                targetWidth: rec.targetWidth,
                onProgress: rec.onProgress,
                frames: rec.frames,
                continuation: rec.continuation
            )
        }
    }

    private func extractLuma(from frame: ARFrame, targetWidth: Int) -> LumaFrame? {
        let buffer = frame.capturedImage
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }

        guard let base = CVPixelBufferGetBaseAddressOfPlane(buffer, 0) else { return nil }
        let srcW = CVPixelBufferGetWidthOfPlane(buffer, 0)
        let srcH = CVPixelBufferGetHeightOfPlane(buffer, 0)
        let bytesPerRow = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0)
        guard srcW >= 32, srcH >= 32 else { return nil }

        let ptr = base.assumingMemoryBound(to: UInt8.self)
        let step = max(1, srcW / targetWidth)
        let dstW = srcW / step
        let dstH = srcH / step
        var luma = [UInt8](repeating: 0, count: dstW * dstH)

        if step == 2 {
            // Fast 2x2 box average (reduces sensor noise while downscaling 1920 -> 960).
            for y in 0..<dstH {
                let row0 = (y * 2) * bytesPerRow
                let row1 = (y * 2 + 1) * bytesPerRow
                let dstRow = y * dstW
                for x in 0..<dstW {
                    let sx = x * 2
                    let sum = Int(ptr[row0 + sx]) + Int(ptr[row0 + sx + 1])
                        + Int(ptr[row1 + sx]) + Int(ptr[row1 + sx + 1])
                    luma[dstRow + x] = UInt8(sum >> 2)
                }
            }
        } else {
            for y in 0..<dstH {
                let srcRow = (y * step) * bytesPerRow
                let dstRow = y * dstW
                for x in 0..<dstW {
                    luma[dstRow + x] = ptr[srcRow + x * step]
                }
            }
        }

        // Extract optional LiDAR depth map (Float32 metres).
        var depthW = 0
        var depthH = 0
        var depths: [Float]? = nil
        if let depthBuf = frame.sceneDepth?.depthMap {
            CVPixelBufferLockBaseAddress(depthBuf, .readOnly)
            if let dBase = CVPixelBufferGetBaseAddress(depthBuf) {
                depthW = CVPixelBufferGetWidth(depthBuf)
                depthH = CVPixelBufferGetHeight(depthBuf)
                let dStride = CVPixelBufferGetBytesPerRow(depthBuf) / MemoryLayout<Float>.size
                let dPtr = dBase.assumingMemoryBound(to: Float.self)
                var out = [Float](repeating: 0, count: depthW * depthH)
                for y in 0..<depthH {
                    let sOff = y * dStride
                    let dOff = y * depthW
                    for x in 0..<depthW {
                        out[dOff + x] = dPtr[sOff + x]
                    }
                }
                depths = out
            }
            CVPixelBufferUnlockBaseAddress(depthBuf, .readOnly)
        }

        let k = frame.camera.intrinsics
        let t = frame.camera.transform
        let sx = Float(dstW) / Float(frame.camera.imageResolution.width)
        let sy = Float(dstH) / Float(frame.camera.imageResolution.height)
        let isNormal: Bool
        if case .normal = frame.camera.trackingState {
            isNormal = true
        } else {
            isNormal = false
        }

        let report = CameraReport(
            fx: k.columns.0.x * sx,
            fy: k.columns.1.y * sy,
            cx: k.columns.2.x * sx,
            cy: k.columns.2.y * sy,
            width: Float(dstW),
            height: Float(dstH),
            transform: [t.columns.0, t.columns.1, t.columns.2, t.columns.3].flatMap { [$0.x, $0.y, $0.z, $0.w] },
            session: tracking,
            trackingNormal: isNormal
        )

        return LumaFrame(
            timestamp: frame.timestamp,
            width: dstW,
            height: dstH,
            luma: luma,
            camera: report,
            depthWidth: depthW,
            depthHeight: depthH,
            depths: depths
        )
    }

    func session(_ session: ARSession, cameraDidChangeTrackingState camera: ARCamera) {
        let normal: Bool
        let hint: String?
        switch camera.trackingState {
        case .normal:
            normal = true
            hint = nil
        case .notAvailable:
            normal = false
            hint = "Starting the camera…"
        case .limited(.insufficientFeatures):
            normal = false
            hint = "It's too dark for the phone to tell where it is. A little light on the ground or a wall nearby helps."
        case .limited(.excessiveMotion):
            normal = false
            hint = "Move the phone more slowly."
        case .limited:
            normal = false
            hint = "Move the phone around a little so it can find its bearings."
        }
        DispatchQueue.main.async {
            self.trackingNormal = normal
            self.hint = hint
        }
    }

    func session(_ session: ARSession, didFailWithError error: Error) {
        DispatchQueue.main.async {
            self.trackingNormal = false
            self.hint = error.localizedDescription
        }
    }
}
