//! SECDED extended Hamming binary code for fast on-device iOS light mapping.
//!
//! Frame 0 is all-OFF (dark baseline), frame 1 is all-ON (calibration and
//! centroid reference), and frames `2 .. bits + 2` each display one bit of
//! every LED's SECDED codeword as white (`[brightness; 3]`) or black.
//!
//! Extended Hamming has minimum distance 4: any single-bit corruption is
//! corrected and any two-bit corruption is rejected. Neither the all-zero nor
//! the all-one codeword is assigned, so steady ambient lights can never decode
//! as an LED.

use crate::model::SpaceMap;
use std::time::Instant;

/// How long each step of the binary code is displayed on the strings.
/// At 60 fps on iOS, 180 ms yields ~10 camera frames per step (enough to skip
/// transition frames and average the stable middle frames).
pub const STEP_MS: u64 = 180;

#[cfg(test)]
const NONE: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub struct BinaryCodePlan {
    leds: usize,
    data_bits: usize,
    #[cfg(test)]
    parity_bits: usize,
    /// Total bit frames: `1 + parity_bits + data_bits` (position 0 is overall parity).
    total_bits: usize,
    /// Each LED's full SECDED codeword (bit `k` is shown in bit frame `k`).
    words: Vec<u32>,
    /// Data value -> LED index (`NONE` for unassigned values).
    #[cfg(test)]
    value_to_led: Vec<u32>,
}

fn is_power_of_two(x: usize) -> bool {
    x > 0 && (x & (x - 1)) == 0
}

impl BinaryCodePlan {
    pub fn new(leds: usize) -> Self {
        let mut data_bits = 4usize;
        while (1usize << data_bits) < leds + 4 {
            data_bits += 1;
        }
        let mut parity_bits = 3usize;
        while (1usize << parity_bits) < data_bits + parity_bits + 1 {
            parity_bits += 1;
        }
        let total_bits = 1 + parity_bits + data_bits;
        let space = 1u32 << data_bits;
        // Odd stride near space/3 (alternating bits) gives adjacent LEDs on a
        // string high Hamming distance while visiting every value once.
        let stride = (space / 3) | 1;
        let mut words = Vec::with_capacity(leds);
        #[cfg(test)]
        let mut value_to_led = vec![NONE; space as usize];
        let mut k = 0u64;
        while words.len() < leds {
            let value = ((k * stride as u64 + 1) % space as u64) as u32;
            k += 1;
            if value == 0 || value == space - 1 {
                continue;
            }
            let word = Self::encode_value(value, data_bits, parity_bits, total_bits);
            let ones = word.count_ones() as usize;
            // Ensure no LED is within Hamming distance 1 of all-0 or all-1.
            if ones <= 1 || ones + 1 >= total_bits {
                continue;
            }
            #[cfg(test)]
            {
                let led = words.len() as u32;
                value_to_led[value as usize] = led;
            }
            words.push(word);
        }
        Self {
            leds,
            data_bits,
            #[cfg(test)]
            parity_bits,
            total_bits,
            words,
            #[cfg(test)]
            value_to_led,
        }
    }

    fn encode_value(value: u32, data_bits: usize, parity_bits: usize, total_bits: usize) -> u32 {
        let mut word = 0u32;
        let mut d = 0usize;
        for pos in 1..total_bits {
            if !is_power_of_two(pos) {
                if d < data_bits && ((value >> d) & 1) != 0 {
                    word |= 1u32 << pos;
                }
                d += 1;
            }
        }
        for r in 0..parity_bits {
            let p_pos = 1usize << r;
            let mut parity = 0u32;
            for pos in 1..total_bits {
                if (pos & p_pos) != 0 && ((word >> pos) & 1) != 0 {
                    parity ^= 1;
                }
            }
            if parity != 0 {
                word |= 1u32 << p_pos;
            }
        }
        if (word.count_ones() & 1) != 0 {
            word |= 1u32; // Position 0: overall even parity.
        }
        word
    }

    pub fn leds(&self) -> usize {
        self.leds
    }

    pub fn data_bits(&self) -> usize {
        self.data_bits
    }

    pub fn bits(&self) -> usize {
        self.total_bits
    }

    /// Total frames in one round: All-OFF, All-ON, then one per bit.
    pub fn frames(&self) -> usize {
        self.total_bits + 2
    }

    #[cfg(test)]
    pub fn word(&self, led: usize) -> u32 {
        self.words[led]
    }

    /// Whether `led` is lit in bit frame `k` (`0 .. self.bits()`).
    pub fn bit(&self, led: usize, k: usize) -> bool {
        ((self.words[led] >> k) & 1) != 0
    }

    /// Decodes a received `total_bits`-bit word with 1-bit error correction
    /// and 2-bit error detection. Returns `(led, corrected)`.
    #[cfg(test)]
    pub fn decode_word(&self, mut word: u32) -> Option<(u32, bool)> {
        let mask = (1u32 << self.total_bits) - 1;
        word &= mask;
        // Steady ambient lights (all-0 or all-1) must never error-correct into an LED.
        if word == 0 || word == mask {
            return None;
        }
        let mut syndrome = 0usize;
        for r in 0..self.parity_bits {
            let p_pos = 1usize << r;
            let mut parity = 0u32;
            for pos in 1..self.total_bits {
                if (pos & p_pos) != 0 && ((word >> pos) & 1) != 0 {
                    parity ^= 1;
                }
            }
            if parity != 0 {
                syndrome |= p_pos;
            }
        }
        let overall = (word.count_ones() & 1) != 0;
        let corrected = match (syndrome, overall) {
            (0, false) => false,
            (0, true) => {
                // Single-bit error in overall parity bit (pos 0).
                word ^= 1u32;
                true
            }
            (s, true) if s < self.total_bits => {
                // Single-bit error at position `s`.
                word ^= 1u32 << s;
                true
            }
            _ => {
                // Two-bit error (or out-of-range syndrome): reject.
                return None;
            }
        };
        let mut value = 0u32;
        let mut d = 0usize;
        for pos in 1..self.total_bits {
            if !is_power_of_two(pos) {
                if ((word >> pos) & 1) != 0 {
                    value |= 1u32 << d;
                }
                d += 1;
            }
        }
        match self.value_to_led.get(value as usize) {
            Some(&led) if led != NONE => Some((led, corrected)),
            _ => None,
        }
    }
}

/// An active binary-code broadcast on a map's strings.
/// Starts in aiming mode (all strings dimly white) and switches to cycling
/// the SECDED frames when the phone begins a scan burst.
pub struct BinaryScan {
    pub id: String,
    pub map_id: String,
    strings: Vec<(String, usize)>,
    plan: BinaryCodePlan,
    brightness: u8,
    pub started: Instant,
    pub last_touch: Instant,
    pub cycling: bool,
}

impl BinaryScan {
    pub fn new(id: String, map: &SpaceMap, brightness: u8) -> Self {
        let now = Instant::now();
        Self {
            id,
            map_id: map.id.clone(),
            strings: map
                .devices
                .iter()
                .map(|d| (d.device_id.clone(), d.led_count))
                .collect(),
            plan: BinaryCodePlan::new(map.led_count()),
            brightness: brightness.max(8),
            started: now,
            last_touch: now,
            cycling: false,
        }
    }

    pub fn plan(&self) -> &BinaryCodePlan {
        &self.plan
    }

    pub fn devices(&self) -> impl Iterator<Item = &str> {
        self.strings.iter().map(|s| s.0.as_str())
    }

    pub fn start_cycle(&mut self) {
        self.started = Instant::now();
        self.last_touch = self.started;
        self.cycling = true;
    }

    /// Current step in the cycle: 0 = All-OFF, 1 = All-ON, 2.. = bit frames.
    pub fn step(&self) -> usize {
        (self.started.elapsed().as_millis() as u64 / STEP_MS) as usize % self.plan.frames()
    }

    /// Dim white on every LED while the user frames the shot.
    pub fn aim(&self) -> Vec<(String, Vec<[u8; 3]>)> {
        let v = self.brightness / 2;
        self.strings
            .iter()
            .map(|(id, n)| (id.clone(), vec![[v; 3]; *n]))
            .collect()
    }

    /// Colors for every string at `step`.
    pub fn colors(&self, step: usize) -> Vec<(String, Vec<[u8; 3]>)> {
        let mut led = 0;
        let b = self.brightness;
        self.strings
            .iter()
            .map(|(id, n)| {
                let colors = (0..*n)
                    .map(|_| {
                        let lit = match step {
                            0 => false,
                            1 => true,
                            k => self.plan.bit(led, k - 2),
                        };
                        led += 1;
                        if lit { [b, b, b] } else { [0, 0, 0] }
                    })
                    .collect();
                (id.clone(), colors)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_corrects_every_single_bit_error() {
        for leds in [1, 5, 24, 250, 600, 1500] {
            let plan = BinaryCodePlan::new(leds);
            for led in 0..leds {
                let w = plan.word(led);
                assert_eq!(plan.decode_word(w), Some((led as u32, false)));
                for bit in 0..plan.bits() {
                    let corrupted = w ^ (1u32 << bit);
                    assert_eq!(
                        plan.decode_word(corrupted),
                        Some((led as u32, true)),
                        "leds={leds} led={led} bit={bit}"
                    );
                }
            }
        }
    }

    #[test]
    fn rejects_all_two_bit_errors_and_constant_words() {
        let plan = BinaryCodePlan::new(300);
        // Steady ambient lights (all-0 or all-1) never decode to an LED.
        assert_eq!(plan.decode_word(0), None);
        assert_eq!(plan.decode_word((1u32 << plan.bits()) - 1), None);
        // Every 2-bit error is detected and rejected.
        for led in (0..300).step_by(7) {
            let w = plan.word(led);
            for a in 0..plan.bits() {
                for b in (a + 1)..plan.bits() {
                    let corrupted = w ^ (1u32 << a) ^ (1u32 << b);
                    assert_eq!(
                        plan.decode_word(corrupted),
                        None,
                        "led={led} bits=({a},{b})"
                    );
                }
            }
        }
    }

    #[test]
    fn neighbors_have_high_hamming_distance() {
        let plan = BinaryCodePlan::new(500);
        for led in 1..500 {
            let dist = (plan.word(led - 1) ^ plan.word(led)).count_ones();
            assert!(dist >= 4, "led {led} dist={dist}");
        }
    }

    #[test]
    fn deterministic_test_vectors_for_swift_parity() {
        // Known vectors verified identically in Swift BinaryCodeTests.
        let plan = BinaryCodePlan::new(250);
        assert_eq!(plan.data_bits(), 8);
        assert_eq!(plan.bits(), 13);
        assert_eq!(plan.frames(), 15);
        assert_eq!(plan.word(0), 0x000F); // value = 1
        assert_eq!(plan.decode_word(plan.word(1)), Some((1, false)));
    }
}
