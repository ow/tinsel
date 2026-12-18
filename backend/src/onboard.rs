//! WiFi onboarding for a brand-new Twinkly, without the Twinkly app.
//!
//! A factory-fresh device (or one after a hardware reset) opens a WPA2
//! access point `Twinkly_xxxx` (password `Twinkly2019`) on the static IP
//! 192.168.4.1. Onboarding = read the device's gestalt (MAC + firmware
//! version), then POST the RC4-encrypted WiFi credentials to
//! `http://192.168.4.1/xled/v1/network/status` (unauthenticated). The
//! device joins the network, gets a DHCP address, and then shows up in
//! discovery.
//!
//! The encryption (xled-docs, "WiFi setup encryption"): the key is a fixed
//! secret XORed with the device's MAC address repeated to the secret's
//! length. The SSID and password are each right-padded with zero bytes to
//! 64 bytes, RC4-encrypted with that key, and base64-encoded.
//!
//! * firmware ≤ 2.4.22 — 16-byte legacy key `supersecretkey!!`; the SSID is
//!   sent in clear and only the password is encrypted.
//! * firmware ≥ 2.4.25 — 48-byte current key; the SSID is also encrypted
//!   (`encrypts_ssid`).

use base64::{Engine as _, engine::general_purpose::STANDARD};

/// The 16-byte legacy key (firmware ≤ 2.4.22).
const LEGACY_KEY: &[u8; 16] = b"supersecretkey!!";

/// The 48-byte current key (firmware ≥ 2.4.25), from the xled-docs
/// "WiFi setup encryption" page.
const CURRENT_KEY: &[u8; 48] = &[
    0x26, 0x80, 0xf5, 0x87, 0x9f, 0xee, 0x2c, 0x75, 0x11, 0xaa, 0x08, 0x15, 0x47, 0x44, 0x8e, 0x04,
    0x99, 0xcd, 0x68, 0x07, 0x6e, 0x09, 0x32, 0x62, 0x5d, 0xc4, 0xde, 0x7c, 0x38, 0x98, 0x9e, 0x88,
    0x80, 0xee, 0x2a, 0xb7, 0x33, 0x67, 0x8f, 0xa2, 0x0d, 0xcc, 0x85, 0xd8, 0x94, 0xcd, 0x94, 0x4f,
];

/// Whether this firmware version encrypts the SSID as well as the password
/// (2.4.25 and up; the boundary firmware 2.4.22 is still legacy).
pub fn encrypts_ssid(fw: &str) -> bool {
    let v = parse_version(fw);
    (v.0, v.1, v.2) >= (2, 4, 25)
}

fn parse_version(fw: &str) -> (u32, u32, u32) {
    let mut parts = [0u32; 3];
    for (i, p) in fw.split('.').take(3).enumerate() {
        parts[i] = p.parse().unwrap_or(0);
    }
    (parts[0], parts[1], parts[2])
}

/// RC4 stream cipher (KSA + PRGA).
///
/// Pitfall: the keystream byte is `S[S[i] + S[j]]` — the *values* of the
/// swapped entries — not `S[i + j]` (the indices). Verified against the
/// known vector `rc4("Key", "Plaintext") = BBF316E8D940AF0AD3` in `tests`.
pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    // The KSA runs 256 times (not once per key byte); `key[i mod len]`
    // re-uses short keys — iterating only the key length gives a different,
    // wrong S-box.
    let klen = key.len().max(1);
    for i in 0..256usize {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % klen]);
        s.swap(i, j as usize);
    }
    let mut i = 0u8;
    // The PRGA starts from a fresh (i, j) — the KSA's final `j` is not
    // carried into the stream (RFC 6229 / the original description).
    j = 0u8;
    data.iter()
        .map(|&b| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(s[i as usize]);
            s.swap(i as usize, j as usize);
            let k = s[i as usize].wrapping_add(s[j as usize]);
            b ^ s[k as usize]
        })
        .collect()
}

/// The per-device key: the secret XORed with the MAC address repeated to
/// the secret's length.
fn key_for(mac: &[u8; 6], secret: &[u8]) -> Vec<u8> {
    secret
        .iter()
        .enumerate()
        .map(|(i, &k)| k ^ mac[i % 6])
        .collect()
}

/// Encrypt one of the SSID or the password: right-pad to 64 bytes, RC4 with
/// the key chosen by `current`, base64.
pub fn encrypt_wifi(mac: &[u8; 6], value: &str, current: bool) -> String {
    let secret: &[u8] = if current { CURRENT_KEY } else { LEGACY_KEY };
    let mut block = [0u8; 64];
    let n = value.len().min(64);
    block[..n].copy_from_slice(&value.as_bytes()[..n]);
    STANDARD.encode(rc4(&key_for(mac, secret), &block))
}

/// The JSON body for `POST /xled/v1/network/status`.
///
/// Legacy firmware (≤ 2.4.22) gets the SSID in clear and an RC4-encrypted
/// password; current firmware (≥ 2.4.25) gets both encrypted.
pub fn build_payload(
    mac: &[u8; 6],
    ssid: &str,
    password: &str,
    encrypt_ssid: bool,
) -> serde_json::Value {
    let station = if encrypt_ssid {
        serde_json::json!({
            "dhcp": 1,
            "encssid": encrypt_wifi(mac, ssid, true),
            "encpassword": encrypt_wifi(mac, password, true),
        })
    } else {
        serde_json::json!({
            "dhcp": 1,
            "ssid": ssid,
            "encpassword": encrypt_wifi(mac, password, false),
        })
    };
    serde_json::json!({ "mode": 1, "station": station })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Known RC4 vector from the classic Wikipedia example.
    #[test]
    fn rc4_known_vector() {
        assert_eq!(
            rc4(b"Key", b"Plaintext"),
            vec![0xbb, 0xf3, 0x16, 0xe8, 0xd9, 0x40, 0xaf, 0x0a, 0xd3]
        );
    }

    #[test]
    fn rc4_is_a_stream_cipher() {
        // Same key, longer plaintext: the first bytes are unchanged.
        let k = b"supersecretkey!!";
        let a = rc4(k, b"abc");
        let b = rc4(k, b"abcdef");
        assert_eq!(&a[..], &b[..3]);
        assert_eq!(b.len(), 6);
    }

    #[test]
    fn picks_key_by_firmware() {
        assert!(!encrypts_ssid("2.4.22"));
        assert!(!encrypts_ssid("2.4.24"));
        assert!(encrypts_ssid("2.4.25"));
        assert!(encrypts_ssid("2.5.6"));
        assert!(encrypts_ssid("2.11.0"));
        // Garbage firmware versions fall back to the legacy key.
        assert!(!encrypts_ssid(""));
    }

    #[test]
    fn wifi_field_shapes() {
        let mac = [0x5c, 0xcf, 0x7f, 0x33, 0xaa, 0xff];
        // 64 bytes encrypted -> 88 base64 chars.
        assert_eq!(encrypt_wifi(&mac, "home", true).len(), 88);
        assert_eq!(encrypt_wifi(&mac, "home", false).len(), 88);
        // Legacy key and current key differ for the same input.
        assert_ne!(
            encrypt_wifi(&mac, "home", true),
            encrypt_wifi(&mac, "home", false)
        );
        // Deterministic.
        assert_eq!(
            encrypt_wifi(&mac, "home", true),
            encrypt_wifi(&mac, "home", true)
        );
    }

    #[test]
    fn payload_shapes() {
        let mac = [0x00, 0x11, 0x22, 0x33, 0x44, 0x55];
        let legacy = build_payload(&mac, "home", "pw", false);
        assert_eq!(legacy["mode"], 1);
        assert_eq!(legacy["station"]["ssid"], "home");
        assert!(legacy["station"].get("encssid").is_none());
        assert!(legacy["station"]["encpassword"].as_str().is_some());

        let current = build_payload(&mac, "home", "pw", true);
        assert!(current["station"]["ssid"].is_null());
        assert!(current["station"]["encssid"].as_str().is_some());
    }
}
