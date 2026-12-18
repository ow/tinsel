import Foundation
import simd

/// One captured grayscale (Y-plane) frame from ARKit, with its camera pose and
/// optional LiDAR depth map.
public struct LumaFrame: Sendable {
    public var timestamp: TimeInterval
    public var width: Int
    public var height: Int
    /// Row-major 8-bit luminance (`width * height` bytes).
    public var luma: [UInt8]
    public var camera: CameraReport
    /// Optional LiDAR z-depth map in metres (`depthWidth * depthHeight` floats).
    public var depthWidth: Int
    public var depthHeight: Int
    public var depths: [Float]?

    public init(
        timestamp: TimeInterval,
        width: Int,
        height: Int,
        luma: [UInt8],
        camera: CameraReport,
        depthWidth: Int = 0,
        depthHeight: Int = 0,
        depths: [Float]? = nil
    ) {
        self.timestamp = timestamp
        self.width = width
        self.height = height
        self.luma = luma
        self.camera = camera
        self.depthWidth = depthWidth
        self.depthHeight = depthHeight
        self.depths = depths
    }
}

/// One decoded LED sighting ready to upload to `POST /api/maps/{id}/views`.
public struct DecodedSighting: Encodable, Sendable, Equatable {
    public var led: Int
    public var x: Float
    public var y: Float
    public var quality: Float
    public var depthM: Float?

    public init(led: Int, x: Float, y: Float, quality: Float, depthM: Float? = nil) {
        self.led = led
        self.x = x
        self.y = y
        self.quality = quality
        self.depthM = depthM
    }
}

/// The result of decoding one burst of frames on-device.
public struct DecodedAngle: Sendable {
    public var width: Int
    public var height: Int
    public var sightings: [DecodedSighting]
    public var referenceCamera: CameraReport
    public var drift: Float
    public var washedOut: Float
    public var correctedCount: Int
}

/// Decodes a burst of 60fps ARKit luma frames watching a cycling
/// `BinaryCodePlan` into sub-pixel LED sightings with 1-bit SECDED correction.
public enum BinaryDecoder {
    /// Minimum All-ON minus All-OFF luminance span to consider a pixel lit.
    private static let minSpan: Float = 20.0
    /// Minimum connected pixel area to accept an LED spot.
    private static let minArea: Int = 2
    /// Rival cluster weight threshold before an LED is dropped as ambiguous.
    private static let maxRivalRatio: Float = 0.5

    /// Computes the 3x3 homography mapping a pixel in `reference` to the pixel
    /// in `other` that looks along the same ray (pure camera rotation).
    public static func rotationHomography(
        reference: CameraReport,
        other: CameraReport,
        width: Int,
        height: Int
    ) -> simd_float3x3? {
        guard reference.session == other.session,
            reference.width > 0, other.width > 0,
            reference.fx > 0, other.fx > 0,
            reference.transform.count == 16, other.transform.count == 16
        else { return nil }

        func intrinsics(_ c: CameraReport) -> simd_float3x3 {
            let sx = Float(width) / c.width
            let sy = Float(height) / c.height
            return simd_float3x3(columns: (
                SIMD3(c.fx * sx, 0, 0),
                SIMD3(0, c.fy * sy, 0),
                SIMD3(c.cx * sx, c.cy * sy, 1)
            ))
        }

        // Convert ARKit camera-to-world (+x right, +y up, -z forward) to
        // pinhole world-to-camera (+x right, +y down, +z forward).
        func worldToCam(_ t: [Float]) -> simd_float3x3 {
            let right = SIMD3(t[0], t[1], t[2])
            let down = SIMD3(-t[4], -t[5], -t[6])
            let fwd = SIMD3(-t[8], -t[9], -t[10])
            return simd_float3x3(rows: [right, down, fwd])
        }

        let kRef = intrinsics(reference)
        let kOther = intrinsics(other)
        let rRef = worldToCam(reference.transform)
        let rOther = worldToCam(other.transform)
        return kOther * rOther * rRef.transpose * kRef.inverse
    }

    /// Warps `src` into reference image coordinates using bilinear sampling and
    /// adds the result into `accum`.
    private static func accumulateWarped(
        src: [UInt8],
        width: Int,
        height: Int,
        homography h: simd_float3x3?,
        into accum: inout [Float]
    ) {
        guard let h else {
            for i in 0..<(width * height) {
                accum[i] += Float(src[i])
            }
            return
        }
        let wF = Float(width - 1)
        let hF = Float(height - 1)
        let c0 = h.columns.0
        let c1 = h.columns.1
        let c2 = h.columns.2
        for y in 0..<height {
            let fy = Float(y) + 0.5
            let rowX = c1.x * fy + c2.x
            let rowY = c1.y * fy + c2.y
            let rowZ = c1.z * fy + c2.z
            let rowOff = y * width
            for x in 0..<width {
                let fx = Float(x) + 0.5
                let z = c0.z * fx + rowZ
                if abs(z) < 1e-6 { continue }
                let sx = (c0.x * fx + rowX) / z - 0.5
                let sy = (c0.y * fx + rowY) / z - 0.5
                if sx < 0 || sy < 0 || sx >= wF || sy >= hF { continue }
                let x0 = Int(sx)
                let y0 = Int(sy)
                let dx = sx - Float(x0)
                let dy = sy - Float(y0)
                let idx00 = y0 * width + x0
                let idx10 = idx00 + 1
                let idx01 = idx00 + width
                let idx11 = idx01 + 1
                let top = Float(src[idx00]) * (1 - dx) + Float(src[idx10]) * dx
                let bot = Float(src[idx01]) * (1 - dx) + Float(src[idx11]) * dx
                accum[rowOff + x] += top * (1 - dy) + bot * dy
            }
        }
    }

    /// Finds the timestamp `t1` of the All-OFF -> All-ON rising edge that has a
    /// complete round of frames following it.
    private static func findSyncEdge(
        frames: [LumaFrame],
        stepSec: TimeInterval,
        totalFrames: Int
    ) -> TimeInterval? {
        guard frames.count >= totalFrames + 2 else { return nil }
        let w = frames[0].width
        let h = frames[0].height
        let cell = 16
        let cw = max(1, w / cell)
        let ch = max(1, h / cell)
        let cellCount = cw * ch

        // Per-frame coarse cell maxima.
        var perFrame = [[UInt8]]()
        perFrame.reserveCapacity(frames.count)
        var cellMin = [UInt8](repeating: 255, count: cellCount)
        var cellMax = [UInt8](repeating: 0, count: cellCount)

        for frame in frames {
            var grid = [UInt8](repeating: 0, count: cellCount)
            for y in 0..<(ch * cell) {
                let gy = (y / cell) * cw
                let row = y * w
                for x in 0..<(cw * cell) {
                    let v = frame.luma[row + x]
                    let gi = gy + (x / cell)
                    if v > grid[gi] { grid[gi] = v }
                }
            }
            for i in 0..<cellCount {
                if grid[i] < cellMin[i] { cellMin[i] = grid[i] }
                if grid[i] > cellMax[i] { cellMax[i] = grid[i] }
            }
            perFrame.append(grid)
        }

        let activeCells = (0..<cellCount).filter { Int(cellMax[$0]) - Int(cellMin[$0]) >= 25 }
        guard activeCells.count >= 2 else { return nil }

        // Normalized lighting activity (0 = All-OFF, 1 = All-ON) per frame.
        let activity: [Float] = perFrame.map { grid in
            var sum: Float = 0
            for i in activeCells {
                let span = Float(Int(cellMax[i]) - Int(cellMin[i]))
                sum += Float(Int(grid[i]) - Int(cellMin[i])) / span
            }
            return sum / Float(activeCells.count)
        }

        let firstTime = frames.first!.timestamp
        let lastTime = frames.last!.timestamp
        let neededAfter = Double(totalFrames - 1) * stepSec * 0.90

        // Find the sharpest All-OFF (< 0.22) -> All-ON (> 0.68) rising edge that
        // has both a dark sample before it and a complete round after it.
        var bestEdge: (score: Float, time: TimeInterval)?
        for i in 1..<frames.count {
            guard activity[i] >= 0.65 else { continue }
            // Look back up to 1.2 * stepSec for the dark plateau.
            var darkIdx: Int?
            for j in stride(from: i - 1, through: 0, by: -1) {
                if frames[i].timestamp - frames[j].timestamp > stepSec * 1.2 { break }
                if activity[j] <= 0.25 {
                    darkIdx = j
                    break
                }
            }
            guard let d = darkIdx else { continue }
            let edgeTime = 0.5 * (frames[d].timestamp + frames[i].timestamp)
            guard edgeTime - firstTime >= stepSec * 0.25,
                lastTime - edgeTime >= neededAfter
            else { continue }

            let score = activity[i] - activity[d]
            if bestEdge == nil || score > bestEdge!.score {
                bestEdge = (score, edgeTime)
            }
        }
        return bestEdge?.time
    }

    private static func sampleDepth(
        x: Float,
        y: Float,
        width: Int,
        height: Int,
        frame: LumaFrame
    ) -> Float? {
        guard let depths = frame.depths, frame.depthWidth > 0, frame.depthHeight > 0 else {
            return nil
        }
        let dx = Int((x / Float(width)) * Float(frame.depthWidth))
        let dy = Int((y / Float(height)) * Float(frame.depthHeight))
        var samples: [Float] = []
        samples.reserveCapacity(9)
        for oy in -1...1 {
            for ox in -1...1 {
                let sx = dx + ox
                let sy = dy + oy
                guard sx >= 0, sy >= 0, sx < frame.depthWidth, sy < frame.depthHeight else { continue }
                let d = depths[sy * frame.depthWidth + sx]
                if d.isFinite && d > 0.15 && d < 25.0 {
                    samples.append(d)
                }
            }
        }
        guard !samples.isEmpty else { return nil }
        samples.sort()
        return samples[samples.count / 2]
    }

    /// Decodes a burst of frames into sub-pixel LED sightings.
    public static func decode(
        plan: BinaryCodePlan,
        stepMs: Int,
        frames: [LumaFrame]
    ) -> DecodedAngle? {
        guard !frames.isEmpty else { return nil }
        let width = frames[0].width
        let height = frames[0].height
        guard width >= 32, height >= 32 else { return nil }
        let stepSec = Double(stepMs) / 1000.0

        guard let t1 = findSyncEdge(frames: frames, stepSec: stepSec, totalFrames: plan.frames) else {
            return nil
        }

        // Bucket stable middle frames for each step (skipping first 28% and last
        // 15% of each step to avoid UDP/rolling-shutter transition frames).
        var buckets = [[Int]](repeating: [], count: plan.frames)
        for (idx, frame) in frames.enumerated() {
            let dt = frame.timestamp - t1
            if dt < 0 {
                // Step 0 (All-OFF) precedes t1.
                if dt >= -stepSec * 0.80 && dt <= -stepSec * 0.18 {
                    buckets[0].append(idx)
                }
            } else {
                let s = Int(floor(dt / stepSec)) + 1
                if s >= 1 && s < plan.frames {
                    let frac = (dt - Double(s - 1) * stepSec) / stepSec
                    if frac >= 0.28 && frac <= 0.85 {
                        buckets[s].append(idx)
                    }
                }
            }
        }

        // Fallback: if a bucket is empty (e.g. lower frame rate), pick the
        // single frame closest to that step's midpoint.
        for s in 0..<plan.frames where buckets[s].isEmpty {
            let target = s == 0
                ? t1 - 0.5 * stepSec
                : t1 + (Double(s - 1) + 0.55) * stepSec
            if let nearest = frames.indices.min(by: {
                abs(frames[$0].timestamp - target) < abs(frames[$1].timestamp - target)
            }), abs(frames[nearest].timestamp - target) < stepSec * 0.45 {
                buckets[s] = [nearest]
            } else {
                return nil
            }
        }

        // Reference frame is the middle of Step 1 (All-ON).
        let refIdx = buckets[1][buckets[1].count / 2]
        let refFrame = frames[refIdx]
        let pixelCount = width * height

        // Gyro-warp and average each step into reference coordinates.
        var stepAvg = [[Float]]()
        stepAvg.reserveCapacity(plan.frames)
        var maxDrift: Float = 0

        for s in 0..<plan.frames {
            var accum = [Float](repeating: 0, count: pixelCount)
            let count = Float(buckets[s].count)
            for idx in buckets[s] {
                let h = (idx == refIdx) ? nil : rotationHomography(
                    reference: refFrame.camera,
                    other: frames[idx].camera,
                    width: width,
                    height: height
                )
                if let h {
                    // Measure image-centre displacement in pixels as drift.
                    let cx = Float(width) * 0.5
                    let cy = Float(height) * 0.5
                    let p = h * SIMD3(cx, cy, 1)
                    if abs(p.z) > 1e-6 {
                        let d = hypot(p.x / p.z - cx, p.y / p.z - cy)
                        if d > maxDrift { maxDrift = d }
                    }
                }
                accumulateWarped(
                    src: frames[idx].luma,
                    width: width,
                    height: height,
                    homography: h,
                    into: &accum
                )
            }
            if count > 1 {
                let inv = 1.0 / count
                for i in 0..<pixelCount { accum[i] *= inv }
            }
            stepAvg.append(accum)
        }

        let offImg = stepAvg[0]
        let onImg = stepAvg[1]

        // Per-pixel SECDED binary decoding.
        var labels = [Int32](repeating: -1, count: pixelCount)
        var weights = [Float](repeating: 0, count: pixelCount)
        var litPixels = 0
        var saturatedPixels = 0
        var correctedPixels = 0

        for p in 0..<pixelCount {
            let off = offImg[p]
            let on = onImg[p]
            let span = on - off
            if span < minSpan { continue }
            litPixels += 1
            if on >= 252 { saturatedPixels += 1 }

            var word: UInt32 = 0
            var minMargin: Float = 1.0
            var secondMargin: Float = 1.0
            for k in 0..<plan.bits {
                let v = (stepAvg[k + 2][p] - off) / span
                if v >= 0.5 {
                    word |= 1 << k
                }
                let m = min(1.0, abs(v - 0.5) * 2.0)
                if m < minMargin {
                    secondMargin = minMargin
                    minMargin = m
                } else if m < secondMargin {
                    secondMargin = m
                }
            }
            guard let (led, corrected) = plan.decodeWord(word) else { continue }
            if corrected { correctedPixels += 1 }
            labels[p] = Int32(led)
            let margin = corrected ? secondMargin * 0.65 : max(minMargin, 0.15)
            weights[p] = span * max(margin, 0.1)
        }

        // Connected-component clustering per LED -> sub-pixel centroids.
        struct Spot {
            var area: Int = 0
            var weight: Double = 0
            var x: Double = 0
            var y: Double = 0
        }
        var spots = [[Spot]](repeating: [], count: plan.leds)
        var stack: [Int] = []
        stack.reserveCapacity(64)

        for start in 0..<pixelCount {
            let led = labels[start]
            if led < 0 { continue }
            labels[start] = -1
            stack.append(start)
            var spot = Spot()
            while let p = stack.popLast() {
                let x = p % width
                let y = p / width
                let wt = Double(weights[p])
                spot.area += 1
                spot.weight += wt
                spot.x += wt * Double(x)
                spot.y += wt * Double(y)
                let y0 = max(0, y - 1)
                let y1 = min(height - 1, y + 1)
                let x0 = max(0, x - 1)
                let x1 = min(width - 1, x + 1)
                for yy in y0...y1 {
                    let row = yy * width
                    for xx in x0...x1 {
                        let q = row + xx
                        if labels[q] == led {
                            labels[q] = -1
                            stack.append(q)
                        }
                    }
                }
            }
            if spot.area >= minArea {
                spots[Int(led)].append(spot)
            }
        }

        var sightings: [DecodedSighting] = []
        sightings.reserveCapacity(plan.leds)
        for (led, found) in spots.enumerated() where !found.isEmpty {
            let sorted = found.sorted { $0.weight > $1.weight }
            let best = sorted[0]
            let rival = sorted.count > 1 ? Float(sorted[1].weight / best.weight) : 0
            if rival > maxRivalRatio { continue }
            let cx = Float(best.x / best.weight) + 0.5
            let cy = Float(best.y / best.weight) + 0.5
            let sizeScore = min(1.0, max(0.3, Float(best.area) / Float(3 * minArea)))
            let depth = sampleDepth(x: cx, y: cy, width: width, height: height, frame: refFrame)
            sightings.append(DecodedSighting(
                led: led,
                x: cx,
                y: cy,
                quality: sizeScore * (1.0 - rival),
                depthM: depth
            ))
        }

        return DecodedAngle(
            width: width,
            height: height,
            sightings: sightings,
            referenceCamera: refFrame.camera,
            drift: maxDrift,
            washedOut: Float(saturatedPixels) / Float(max(1, litPixels)),
            correctedCount: correctedPixels
        )
    }
}
