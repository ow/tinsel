import Foundation

/// SECDED extended Hamming binary code matching `backend/src/cameramap/binary.rs`.
///
/// Frame 0 is All-OFF, frame 1 is All-ON, and frames `2 ..< bits + 2` show one
/// bit of each LED's SECDED codeword. Minimum Hamming distance is 4: any single
/// bit error is corrected and any two-bit error is rejected.
public struct BinaryCodePlan: Sendable {
    public let leds: Int
    public let dataBits: Int
    public let parityBits: Int
    public let bits: Int
    /// Total frames in one round: All-OFF, All-ON, then one per bit.
    public var frames: Int { bits + 2 }

    private let words: [UInt32]
    private let valueToLed: [Int]

    private static func isPowerOfTwo(_ x: Int) -> Bool {
        x > 0 && (x & (x - 1)) == 0
    }

    public init(leds: Int) {
        self.leds = leds
        var d = 4
        while (1 << d) < leds + 4 {
            d += 1
        }
        var p = 3
        while (1 << p) < d + p + 1 {
            p += 1
        }
        self.dataBits = d
        self.parityBits = p
        let totalBits = 1 + p + d
        self.bits = totalBits

        let space = 1 << d
        let stride = (space / 3) | 1
        var words: [UInt32] = []
        words.reserveCapacity(leds)
        var valueToLed = [Int](repeating: -1, count: space)
        var k: UInt64 = 0
        while words.count < leds {
            let value = Int((k &* UInt64(stride) &+ 1) % UInt64(space))
            k += 1
            if value == 0 || value == space - 1 {
                continue
            }
            let word = Self.encodeValue(UInt32(value), dataBits: d, parityBits: p, totalBits: totalBits)
            let ones = word.nonzeroBitCount
            // Ensure no LED is within Hamming distance 1 of all-0 or all-1.
            if ones <= 1 || ones + 1 >= totalBits {
                continue
            }
            let led = words.count
            valueToLed[value] = led
            words.append(word)
        }
        self.words = words
        self.valueToLed = valueToLed
    }

    private static func encodeValue(_ value: UInt32, dataBits: Int, parityBits: Int, totalBits: Int) -> UInt32 {
        var word: UInt32 = 0
        var d = 0
        for pos in 1..<totalBits where !isPowerOfTwo(pos) {
            if d < dataBits && ((value >> d) & 1) != 0 {
                word |= 1 << pos
            }
            d += 1
        }
        for r in 0..<parityBits {
            let pPos = 1 << r
            var parity: UInt32 = 0
            for pos in 1..<totalBits where (pos & pPos) != 0 && ((word >> pos) & 1) != 0 {
                parity ^= 1
            }
            if parity != 0 {
                word |= 1 << pPos
            }
        }
        if (word.nonzeroBitCount & 1) != 0 {
            word |= 1
        }
        return word
    }

    public func word(for led: Int) -> UInt32 {
        words[led]
    }

    public func bit(led: Int, k: Int) -> Bool {
        ((words[led] >> k) & 1) != 0
    }

    /// Decodes a received `bits`-bit word with 1-bit error correction and 2-bit
    /// error detection. Returns `(led, corrected)` or `nil`.
    public func decodeWord(_ raw: UInt32) -> (led: Int, corrected: Bool)? {
        let mask: UInt32 = (1 << bits) - 1
        var word = raw & mask
        // Steady ambient lights (all-0 or all-1) must never error-correct into an LED.
        if word == 0 || word == mask {
            return nil
        }
        var syndrome = 0
        for r in 0..<parityBits {
            let pPos = 1 << r
            var parity: UInt32 = 0
            for pos in 1..<bits where (pos & pPos) != 0 && ((word >> pos) & 1) != 0 {
                parity ^= 1
            }
            if parity != 0 {
                syndrome |= pPos
            }
        }
        let overall = (word.nonzeroBitCount & 1) != 0
        let corrected: Bool
        switch (syndrome, overall) {
        case (0, false):
            corrected = false
        case (0, true):
            word ^= 1
            corrected = true
        case (let s, true) where s < bits:
            word ^= 1 << s
            corrected = true
        default:
            return nil
        }

        var value = 0
        var d = 0
        for pos in 1..<bits where !Self.isPowerOfTwo(pos) {
            if ((word >> pos) & 1) != 0 {
                value |= 1 << d
            }
            d += 1
        }
        guard value < valueToLed.count else { return nil }
        let led = valueToLed[value]
        return led >= 0 ? (led, corrected) : nil
    }
}
