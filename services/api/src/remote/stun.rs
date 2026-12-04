//! A small STUN client (RFC 8489 Binding only) for the PC's public IPv4
//! address, and the NAT kind from two servers' answers.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;
const MAPPED_ADDRESS: u16 = 0x0001;

/// A Binding request with transaction ID `txid`.
pub fn request(txid: [u8; 12]) -> [u8; 20] {
    let mut out = [0u8; 20];
    out[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    // Length 0: no attributes.
    out[4..8].copy_from_slice(&COOKIE);
    out[8..20].copy_from_slice(&txid);
    out
}

/// The mapped address in a Binding success answer to `txid`, if `msg` is
/// one. Reads bounded fields only.
pub fn mapped_address(msg: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
    if msg.len() < 20 || msg[4..8] != COOKIE || &msg[8..20] != txid {
        return None;
    }
    if u16::from_be_bytes([msg[0], msg[1]]) != BINDING_SUCCESS {
        return None;
    }
    let len = usize::from(u16::from_be_bytes([msg[2], msg[3]]));
    let body = msg.get(20..20 + len)?;
    let mut plain = None;
    let mut i = 0;
    while i + 4 <= body.len() {
        let kind = u16::from_be_bytes([body[i], body[i + 1]]);
        let alen = usize::from(u16::from_be_bytes([body[i + 2], body[i + 3]]));
        let value = body.get(i + 4..i + 4 + alen)?;
        match kind {
            XOR_MAPPED_ADDRESS => return parse_addr(value, Some(txid)),
            MAPPED_ADDRESS => plain = parse_addr(value, None),
            _ => {}
        }
        i += 4 + alen.div_ceil(4) * 4;
    }
    plain
}

fn parse_addr(v: &[u8], xor: Option<&[u8; 12]>) -> Option<SocketAddr> {
    if v.len() < 4 {
        return None;
    }
    let mut port = u16::from_be_bytes([v[2], v[3]]);
    let mut mask = [0u8; 16];
    mask[..4].copy_from_slice(&COOKIE);
    if let Some(t) = xor {
        mask[4..].copy_from_slice(t);
        port ^= u16::from_be_bytes([COOKIE[0], COOKIE[1]]);
    }
    let unmask = |bytes: &[u8]| -> Vec<u8> {
        bytes
            .iter()
            .zip(mask.iter())
            .map(|(b, m)| if xor.is_some() { b ^ m } else { *b })
            .collect()
    };
    let ip = match v[1] {
        0x01 if v.len() >= 8 => {
            let b = unmask(&v[4..8]);
            IpAddr::V4(Ipv4Addr::new(b[0], b[1], b[2], b[3]))
        }
        0x02 if v.len() >= 20 => {
            let b: [u8; 16] = unmask(&v[4..20]).try_into().ok()?;
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// The kind of NAT, as the Windows app shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Nat {
    /// Reachable without hole punching (global IPv6 or a mapped port).
    Open,
    /// One outside port for every destination: hole punching works.
    Cone,
    /// A different outside port per destination.
    Symmetric,
    /// No STUN server answered.
    Unknown,
}

/// The NAT kind from the servers' answers (and whether the PC is reachable
/// directly anyway).
pub fn nat_kind(answers: &[SocketAddr], directly_reachable: bool) -> Nat {
    if directly_reachable {
        return Nat::Open;
    }
    match answers {
        [] => Nat::Unknown,
        [_] => Nat::Cone,
        [first, rest @ ..] if rest.iter().all(|a| a.port() == first.port()) => Nat::Cone,
        _ => Nat::Symmetric,
    }
}
