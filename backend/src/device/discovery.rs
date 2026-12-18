//! Network discovery for Twinkly devices.
//!
//! The discovery protocol (xled-docs): a UDP broadcast of `0x01discover` on
//! port 5555; each device answers with its own IP in reverse octets, the
//! two bytes `OK`, and its device id (`Twinkly_XXXXXX`), NUL-terminated.
//! Used from the "Add a device" screen so the user can tap a device instead
//! of hand-typing its IP.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A device found on the network. `product`, `product_code` and `leds` stay
/// `None` until [`enrich`] has read the device's gestalt.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredDevice {
    pub ip: String,
    /// The device id from the discovery reply (`Twinkly_XXXXXX`).
    pub name: String,
    /// Friendly product name, e.g. "Twinkly Plus".
    pub product: Option<String>,
    /// Raw product code, e.g. "TW3R".
    pub product_code: Option<String>,
    pub leds: Option<u32>,
}

const DISCOVERY_PORT: u16 = 5555;
const REQUEST: &[u8] = b"\x01discover";

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Browse the network for Twinkly devices with the default settings.
pub fn discover_default() -> Result<Vec<DiscoveredDevice>, String> {
    let timeout = env("GLIMMER_DISCOVER_TIMEOUT_SECS")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(3);
    let target = env("GLIMMER_DISCOVER_TARGET").unwrap_or("255.255.255.255".into());
    Ok(discover(&target, timeout))
}

/// Broadcast `REQUEST` on port 5555 to `target` (and to the local /24
/// broadcast, which some networks deliver where 255.255.255.255 is not),
/// and collect the replies for up to `timeout` seconds.
fn discover(target: &str, timeout_secs: u64) -> Vec<DiscoveredDevice> {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => {
            let _ = s.set_broadcast(true);
            s
        }
        Err(e) => {
            tracing::warn!("discovery: cannot bind UDP socket: {e}");
            return Vec::new();
        }
    };
    // macOS: a bounded read timeout so a quiet network can't hang the
    // request; `WouldBlock`/`TimedOut` are handled below.
    let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));

    // 255.255.255.255 plus the machine's own /24 broadcast.
    let mut targets: Vec<std::net::SocketAddr> = Vec::new();
    if let Ok(ip) = target.parse::<IpAddr>() {
        targets.push(std::net::SocketAddr::new(ip, DISCOVERY_PORT));
    } else if let Ok(addresses) =
        std::net::ToSocketAddrs::to_socket_addrs(&(target, DISCOVERY_PORT))
        && let Some(address) = addresses.into_iter().find(std::net::SocketAddr::is_ipv4)
    {
        // A configured unicast relay can expose the Studio's LAN broadcast
        // to a container without giving it host networking.
        targets.push(address);
    } else {
        targets.push(std::net::SocketAddr::new(
            IpAddr::V4(Ipv4Addr::BROADCAST),
            DISCOVERY_PORT,
        ));
    }
    if let Some(local) = local_ipv4() {
        let [a, b, c, ..] = local.octets();
        let subnet = (Ipv4Addr::new(a, b, c, 255), DISCOVERY_PORT).into();
        if !targets.contains(&subnet) {
            targets.push(subnet);
        }
    }

    for t in &targets {
        if let Err(e) = socket.send_to(REQUEST, t) {
            tracing::warn!("discovery: send to {t}: {e}");
        }
    }

    let mut found: Vec<DiscoveredDevice> = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    let mut buf = [0u8; 512];
    while std::time::Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((n, _from)) => {
                if let Some(dev) = parse_response(&buf[..n])
                    && !found.iter().any(|d| d.ip == dev.ip)
                {
                    found.push(dev);
                }
            }
            Err(e) => match e.kind() {
                std::io::ErrorKind::WouldBlock => continue,
                std::io::ErrorKind::TimedOut => break,
                other => {
                    tracing::warn!("discovery: recv failed: {other}");
                    break;
                }
            },
        }
    }
    found
}

/// The local IPv4 address the default route uses (via a probe socket), so
/// the machine's own /24 broadcast can be included.
fn local_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // No datagram is actually sent; the OS still picks the outgoing
    // interface, so `local_addr` reveals the route's local end.
    let _ = socket.send_to(b"", "8.8.8.8:80");
    match socket.local_addr().ok()? {
        std::net::SocketAddr::V4(v4) => Some(*v4.ip()),
        _ => None,
    }
}

/// A discovery reply: reversed IP octets, `OK`, then the device id.
pub fn parse_response(buf: &[u8]) -> Option<DiscoveredDevice> {
    if buf.len() < 7 {
        return None;
    }
    let [a, b, c, d] = [buf[3], buf[2], buf[1], buf[0]];
    if &buf[4..6] != b"OK" {
        return None;
    }
    let id = std::str::from_utf8(&buf[6..]).ok()?.trim_end_matches('\0');
    Some(DiscoveredDevice {
        ip: format!("{a}.{b}.{c}.{d}"),
        name: id.to_string(),
        product: None,
        product_code: None,
        leds: None,
    })
}

/// Best-effort: read each device's gestalt so the UI can show
/// "Twinkly Plus · 1000 LEDs" instead of a bare IP. A device that doesn't
/// answer keeps its discovery name only.
pub fn enrich(mut found: Vec<DiscoveredDevice>) -> Result<Vec<DiscoveredDevice>, String> {
    for d in found.iter_mut() {
        let Ok(g) = crate::device::Client::new(&d.ip).gestalt() else {
            continue;
        };
        d.product = g
            .product_code
            .as_deref()
            .and_then(friendly_product)
            .map(str::to_string)
            .or_else(|| g.product_code.clone());
        d.product_code = g.product_code;
        d.leds = Some(g.number_of_led as u32);
    }
    Ok(found)
}

/// A human product name for a Twinkly product code, if one is known.
pub fn friendly_product(code: &str) -> Option<&'static str> {
    Some(match code {
        // The reindeer set ships under several retail SKUs.
        "TW3R" | "TW3RD" | "TW3RS" | "TWKS" => "Twinkly Reindeer",
        "ICL" | "ICE" => "Twinkly Icicles",
        "PILLAR" => "Twinkly Pillars",
        "PLUS" | "TWPLUS" => "Twinkly Plus",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(ip: Ipv4Addr, id: &str) -> Vec<u8> {
        let o = ip.octets();
        let mut buf = Vec::new();
        buf.extend_from_slice(&[o[3], o[2], o[1], o[0]]);
        buf.extend_from_slice(b"OK");
        buf.extend_from_slice(id.as_bytes());
        buf.push(0);
        buf
    }

    #[test]
    fn parses_a_reply() {
        let dev = parse_response(&reply(Ipv4Addr::new(192, 168, 0, 57), "Twinkly_33AAFF")).unwrap();
        assert_eq!(dev.ip, "192.168.0.57");
        assert_eq!(dev.name, "Twinkly_33AAFF");
        assert!(dev.product.is_none());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_response(b"OK").is_none());
        assert!(parse_response(&[1, 2, 3, 4, 5, 6, 7]).is_none());
        assert!(parse_response(&[]).is_none());
    }

    #[test]
    fn friendly_names() {
        assert_eq!(friendly_product("TW3RS"), Some("Twinkly Reindeer"));
        assert_eq!(friendly_product("TWKS"), Some("Twinkly Reindeer"));
        assert_eq!(friendly_product("ICL"), Some("Twinkly Icicles"));
        assert_eq!(friendly_product("PILLAR"), Some("Twinkly Pillars"));
        assert_eq!(friendly_product("FAKE210"), None);
    }
}
