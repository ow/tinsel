//! Realtime frames over UDP port 7777, protocol version 3 (Gen II firmware
//! 2.4.14 and later): `0x03`, the 8-byte token, two zero bytes, the fragment
//! number, then up to 900 bytes of frame data.

use std::net::{SocketAddr, UdpSocket};

pub const PORT: u16 = 7777;
pub const FRAGMENT: usize = 900;

/// Splits a frame into v3 datagrams.
pub fn packets(token: &[u8; 8], frame: &[u8]) -> Vec<Vec<u8>> {
    frame
        .chunks(FRAGMENT)
        .enumerate()
        .map(|(i, chunk)| {
            let mut packet = Vec::with_capacity(12 + chunk.len());
            packet.push(0x03);
            packet.extend_from_slice(token);
            packet.extend_from_slice(&[0, 0, i as u8]);
            packet.extend_from_slice(chunk);
            packet
        })
        .collect()
}

pub struct Sender {
    socket: UdpSocket,
}

impl Sender {
    /// `ip` may carry an HTTP port (`host:port`, used by test doubles); UDP always goes to 7777.
    pub fn new(ip: &str) -> std::io::Result<Self> {
        let host = match ip.rsplit_once(':') {
            Some((h, port)) if !h.contains(':') && port.parse::<u16>().is_ok() => h,
            _ => ip,
        };
        let addr: SocketAddr = format!("{host}:{PORT}")
            .parse()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        let socket = UdpSocket::bind(if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        socket.connect(addr)?;
        Ok(Self { socket })
    }

    /// Return the locally accepted packet count even on a partial frame.
    pub fn send(&self, token: &[u8; 8], frame: &[u8]) -> Result<usize, (usize, std::io::Error)> {
        transmit(packets(token, frame), |packet| self.socket.send(packet))
    }
}

fn transmit(
    datagrams: Vec<Vec<u8>>,
    mut send: impl FnMut(&[u8]) -> std::io::Result<usize>,
) -> Result<usize, (usize, std::io::Error)> {
    for (sent, packet) in datagrams.iter().enumerate() {
        if send(packet).map_err(|e| (sent, e))? != packet.len() {
            return Err((sent, std::io::ErrorKind::WriteZero.into()));
        }
    }
    Ok(datagrams.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_fragment_failure_preserves_first_local_send() {
        let mut attempts = 0;
        let (sent, error) = transmit(packets(&[0; 8], &[0; 2200]), |packet| {
            attempts += 1;
            if attempts == 2 {
                Err(std::io::ErrorKind::WouldBlock.into())
            } else {
                Ok(packet.len())
            }
        })
        .unwrap_err();
        assert_eq!((attempts, sent), (2, 1));
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn fragments_large_frames() {
        let token = [1, 2, 3, 4, 5, 6, 7, 8];
        let frame: Vec<u8> = (0..2250).map(|i| i as u8).collect();
        let packets = packets(&token, &frame);
        assert_eq!(
            packets.iter().map(Vec::len).collect::<Vec<_>>(),
            [912, 912, 462]
        );
        assert_eq!(&packets[1][..12], &[3, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 1]);
        assert_eq!(packets[2][12], frame[1800]);
    }
}
