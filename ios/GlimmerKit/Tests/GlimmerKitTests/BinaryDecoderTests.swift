import XCTest
@testable import GlimmerKit

final class BinaryDecoderTests: XCTestCase {
    func testSECDEDParityAndErrorCorrection() {
        let plan = BinaryCodePlan(leds: 250)
        // Must match backend/src/cameramap/binary.rs deterministic test vectors.
        XCTAssertEqual(plan.dataBits, 8)
        XCTAssertEqual(plan.bits, 13)
        XCTAssertEqual(plan.frames, 15)
        XCTAssertEqual(plan.word(for: 0), 0x000F)

        // Constant ambient words (all-0 / all-1) must never decode.
        XCTAssertNil(plan.decodeWord(0))
        XCTAssertNil(plan.decodeWord((1 << plan.bits) - 1))

        // Every LED round-trips and corrects any 1-bit flip.
        for led in 0..<250 {
            let w = plan.word(for: led)
            let exact = plan.decodeWord(w)
            XCTAssertEqual(exact?.led, led)
            XCTAssertEqual(exact?.corrected, false)
            for b in 0..<plan.bits {
                let fixed = plan.decodeWord(w ^ (1 << b))
                XCTAssertEqual(fixed?.led, led, "led=\(led) bit=\(b)")
                XCTAssertEqual(fixed?.corrected, true)
            }
        }

        // 2-bit errors are rejected.
        for led in stride(from: 0, to: 250, by: 11) {
            let w = plan.word(for: led)
            for a in 0..<plan.bits {
                for b in (a + 1)..<plan.bits {
                    XCTAssertNil(plan.decodeWord(w ^ (1 << a) ^ (1 << b)))
                }
            }
        }
    }

    func testDecodesSyntheticBurstWithShakeNoiseAndBitFlip() {
        let ledCount = 60
        let plan = BinaryCodePlan(leds: ledCount)
        let width = 320
        let height = 240
        let focal: Float = 280
        let stepMs = 180
        let stepSec = Double(stepMs) / 1000.0

        // Lay out 60 LEDs in a 10x6 grid in camera coordinates.
        let truePositions: [(Float, Float)] = (0..<ledCount).map { i in
            let col = Float(i % 10)
            let row = Float(i / 10)
            return (40 + col * 26, 36 + row * 32)
        }

        // Simulate 30 fps capture starting partway through a cycle, with
        // small camera yaw wobble, sensor noise, saturated cores, LiDAR depth,
        // and one deliberately corrupted bit frame on LED 7.
        let fps = 30.0
        let totalSec = Double(plan.frames) * stepSec * 1.65
        let totalTicks = Int(totalSec * fps)
        var frames: [LumaFrame] = []
        frames.reserveCapacity(totalTicks)

        let depthW = 64
        let depthH = 48
        let fakeDepths = [Float](repeating: 2.5, count: depthW * depthH)

        for tick in 0..<totalTicks {
            let t = Double(tick) / fps
            // Start at step 4 so the decoder must find the All-OFF -> All-ON edge.
            let step = (4 + Int(t / stepSec)) % plan.frames
            let yaw = 0.015 * Float(sin(t * 2.1))
            let c = cos(yaw)
            let s = sin(yaw)
            // ARKit camera-to-world rotation around Y.
            let transform: [Float] = [
                c, 0, -s, 0,
                0, 1, 0, 0,
                s, 0, c, 0,
                0, 1.4, 0, 1
            ]
            let cam = CameraReport(
                fx: focal, fy: focal,
                cx: Float(width) / 2, cy: Float(height) / 2,
                width: Float(width), height: Float(height),
                transform: transform,
                session: "test-session",
                trackingNormal: true
            )

            // Horizontal shift caused by yaw around Y.
            let shiftX = focal * tan(yaw)
            var luma = [UInt8](repeating: 12, count: width * height)

            // Steady ambient lamp that stays bright in every frame.
            for dy in -2...2 {
                for dx in -2...2 {
                    let px = Int(15 + shiftX) + dx
                    let py = 15 + dy
                    if px >= 0, px < width, py >= 0, py < height {
                        luma[py * width + px] = 240
                    }
                }
            }

            if step > 0 {
                for i in 0..<ledCount {
                    var lit = (step == 1) ? true : plan.bit(led: i, k: step - 2)
                    // Corrupt bit 3 of LED 7 to exercise 1-bit SECDED correction.
                    if i == 7 && step == 5 {
                        lit = !lit
                    }
                    guard lit else { continue }
                    let cx = truePositions[i].0 + shiftX
                    let cy = truePositions[i].1
                    for dy in -2...2 {
                        for dx in -2...2 {
                            let px = Int(cx.rounded()) + dx
                            let py = Int(cy.rounded()) + dy
                            guard px >= 0, px < width, py >= 0, py < height else { continue }
                            let d2 = Float(dx * dx + dy * dy)
                            // Saturated core (255) + Gaussian falloff.
                            let val = min(255, Int(12 + 270 * exp(-d2 / 2.2)))
                            luma[py * width + px] = UInt8(max(Int(luma[py * width + px]), val))
                        }
                    }
                }
            }

            frames.append(LumaFrame(
                timestamp: t,
                width: width,
                height: height,
                luma: luma,
                camera: cam,
                depthWidth: depthW,
                depthHeight: depthH,
                depths: fakeDepths
            ))
        }

        let decoded = BinaryDecoder.decode(plan: plan, stepMs: stepMs, frames: frames)
        XCTAssertNotNil(decoded)
        guard let decoded else { return }
        XCTAssertEqual(decoded.sightings.count, ledCount, "should decode all \(ledCount) LEDs including 1-bit corrected LED 7")
        XCTAssertGreaterThan(decoded.correctedCount, 0)
        // Verify LED 7 was recovered with LiDAR depth.
        let led7 = decoded.sightings.first { $0.led == 7 }
        XCTAssertNotNil(led7)
        XCTAssertEqual(led7?.depthM ?? 0, 2.5, accuracy: 0.01)
    }
}
