//! STUN Binding (RFC 8489), only what learning the phone's public address
//! needs: a request with no attributes, and the mapped address out of a
//! success response. Fixed-size reads with bounds checks; any malformed
//! message is `None`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const MAPPED_ADDRESS: u16 = 0x0001;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;
const HEADER: usize = 20;

/// A Binding request with transaction ID `txid`.
pub fn request(txid: [u8; 12]) -> [u8; HEADER] {
    let mut out = [0u8; HEADER];
    out[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    // length 0: no attributes
    out[4..8].copy_from_slice(&COOKIE);
    out[8..20].copy_from_slice(&txid);
    out
}

/// The transaction ID of a STUN message, if it is one.
pub fn txid(message: &[u8]) -> Option<[u8; 12]> {
    if message.len() < HEADER || message[0] & 0xc0 != 0 || message[4..8] != COOKIE {
        return None;
    }
    let mut id = [0u8; 12];
    id.copy_from_slice(&message[8..20]);
    Some(id)
}

/// The mapped address in a Binding success response for `expected`
/// (XOR-MAPPED-ADDRESS, else MAPPED-ADDRESS).
pub fn mapped_address(message: &[u8], expected: &[u8; 12]) -> Option<SocketAddr> {
    if txid(message)? != *expected
        || u16::from_be_bytes([message[0], message[1]]) != BINDING_SUCCESS
    {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([message[2], message[3]]));
    let body = message.get(HEADER..HEADER.checked_add(length)?)?;
    let mut plain = None;
    let mut at = 0usize;
    while at + 4 <= body.len() {
        let kind = u16::from_be_bytes([body[at], body[at + 1]]);
        let len = usize::from(u16::from_be_bytes([body[at + 2], body[at + 3]]));
        let value = body.get(at + 4..at + 4 + len)?;
        match kind {
            XOR_MAPPED_ADDRESS => return address(value, Some(&message[4..20])),
            MAPPED_ADDRESS if plain.is_none() => plain = address(value, None),
            _ => {}
        }
        at += 4 + len.div_ceil(4) * 4;
    }
    plain
}

/// An address attribute's value; `xor` is the cookie and transaction ID
/// for XOR-MAPPED-ADDRESS.
fn address(value: &[u8], xor: Option<&[u8]>) -> Option<SocketAddr> {
    let family = *value.get(1)?;
    let mut port = u16::from_be_bytes([*value.get(2)?, *value.get(3)?]);
    let mask = |i: usize| xor.map_or(0, |x| x[i]);
    if xor.is_some() {
        port ^= 0x2112;
    }
    let ip = match family {
        0x01 => {
            let raw = value.get(4..8)?;
            IpAddr::V4(Ipv4Addr::new(
                raw[0] ^ mask(0),
                raw[1] ^ mask(1),
                raw[2] ^ mask(2),
                raw[3] ^ mask(3),
            ))
        }
        0x02 => {
            let raw = value.get(4..20)?;
            let mut b = [0u8; 16];
            for (i, x) in b.iter_mut().enumerate() {
                *x = raw[i] ^ mask(i);
            }
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 5769 §2.2: a sample IPv4 response (XOR-MAPPED-ADDRESS
    /// 192.0.2.1:32853), with its SOFTWARE, MESSAGE-INTEGRITY and
    /// FINGERPRINT attributes, which are skipped.
    const RFC5769_V4: &str = "0101003c2112a442b7e7a701bc34d686fa87dfae8022000b7465737420766563746f7220002000080001a147e112a643000800142b91f599fd9e90c38c7489f92af9ba53f06be7d780280004c07d4c96";
    /// RFC 5769 §2.3: IPv6, 2001:db8:1234:5678:11:2233:4455:6677 port 32853.
    const RFC5769_V6: &str = "010100482112a442b7e7a701bc34d686fa87dfae8022000b7465737420766563746f7220002000140002a1470113a9faa5d3f179bc25f4b5bed2b9d900080014a382954e4be67bf11784c97c8292c275bfe3ed4180280004c8fb0b4c";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    const TXID: [u8; 12] = [
        0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae,
    ];

    #[test]
    fn stun_reads_rfc5769_ipv4_response() {
        assert_eq!(
            mapped_address(&hex(RFC5769_V4), &TXID),
            Some("192.0.2.1:32853".parse().unwrap())
        );
    }

    #[test]
    fn stun_reads_rfc5769_ipv6_response() {
        assert_eq!(
            mapped_address(&hex(RFC5769_V6), &TXID),
            Some(
                "[2001:db8:1234:5678:11:2233:4455:6677]:32853"
                    .parse()
                    .unwrap()
            )
        );
    }

    #[test]
    fn stun_ignores_another_transaction() {
        let mut other = TXID;
        other[0] ^= 1;
        assert_eq!(mapped_address(&hex(RFC5769_V4), &other), None);
    }

    #[test]
    fn stun_request_is_classified_as_stun() {
        let r = request(TXID);
        assert_eq!(
            refab_remote_link::classify(&r),
            refab_remote_link::PacketKind::Stun
        );
        assert_eq!(txid(&r), Some(TXID));
    }

    #[test]
    fn stun_parser_survives_truncation() {
        let full = hex(RFC5769_V6);
        for n in 0..full.len() {
            let _ = mapped_address(&full[..n], &TXID);
        }
        let mut bad_len = full.clone();
        bad_len[3] = 0xff;
        assert_eq!(mapped_address(&bad_len, &TXID), None);
    }
}
