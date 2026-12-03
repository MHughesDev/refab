//! Where the bridge may connect to a network printer (spec:
//! printer-driver-interface › Transport › Printer addresses; CLAUDE.md
//! rule 4).
//!
//! One pure function, [`check_printer_ip`], shared by the bridge core (on an
//! address a person typed) and the network transports (again at every
//! connection, on every address a name resolves to). No I/O here.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Why an address is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressRefusal {
    /// 127/8 or `::1`: this PC itself, where Refab's own server listens.
    Loopback,
    /// `0.0.0.0` or `::`.
    Unspecified,
    /// `255.255.255.255`.
    Broadcast,
    Multicast,
    /// 169.254/16 or fe80::/10.
    LinkLocal,
    /// 100.64/10 (carrier-grade NAT).
    Shared,
    /// Documentation and benchmarking ranges, and other reserved space.
    Reserved,
    /// Anything on the public internet.
    Public,
}

impl fmt::Display for AddressRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AddressRefusal::Loopback => "this PC's own (loopback) address",
            AddressRefusal::Unspecified => "an unspecified address",
            AddressRefusal::Broadcast => "a broadcast address",
            AddressRefusal::Multicast => "a multicast address",
            AddressRefusal::LinkLocal => "a link-local address",
            AddressRefusal::Shared => "a shared (carrier-grade NAT) address",
            AddressRefusal::Reserved => "a reserved address",
            AddressRefusal::Public => "a public address",
        })
    }
}

impl std::error::Error for AddressRefusal {}

/// Checks that `ip` is somewhere a printer may be (ADR-0045): a
/// private-network address, IPv4 10/8, 172.16/12, 192.168/16 or IPv6
/// unique-local fc00::/7. An IPv4-mapped IPv6 address is checked as its
/// IPv4 address. Everything else, loopback included, is refused with the
/// reason.
pub fn check_printer_ip(ip: IpAddr) -> Result<(), AddressRefusal> {
    match ip {
        IpAddr::V4(v4) => check_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => check_v4(v4),
            None => check_v6(v6),
        },
    }
}

/// `true` when [`check_printer_ip`] allows `ip`.
pub fn is_printer_ip_allowed(ip: IpAddr) -> bool {
    check_printer_ip(ip).is_ok()
}

fn check_v4(ip: Ipv4Addr) -> Result<(), AddressRefusal> {
    let o = ip.octets();
    if ip.is_private() {
        return Ok(());
    }
    Err(if ip.is_loopback() {
        AddressRefusal::Loopback
    } else if ip.is_unspecified() || o[0] == 0 {
        AddressRefusal::Unspecified
    } else if ip.is_broadcast() {
        AddressRefusal::Broadcast
    } else if ip.is_multicast() {
        AddressRefusal::Multicast
    } else if ip.is_link_local() {
        AddressRefusal::LinkLocal
    } else if o[0] == 100 && (o[1] & 0xc0) == 64 {
        AddressRefusal::Shared
    } else if ip.is_documentation()
        // 198.18/15 benchmarking, 192.0.0/24 protocol assignments, 240/4.
        || (o[0] == 198 && (o[1] & 0xfe) == 18)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || o[0] >= 240
    {
        AddressRefusal::Reserved
    } else {
        AddressRefusal::Public
    })
}

fn check_v6(ip: Ipv6Addr) -> Result<(), AddressRefusal> {
    let seg = ip.segments();
    if (seg[0] & 0xfe00) == 0xfc00 {
        return Ok(());
    }
    Err(if ip.is_loopback() {
        AddressRefusal::Loopback
    } else if ip.is_unspecified() {
        AddressRefusal::Unspecified
    } else if ip.is_multicast() {
        AddressRefusal::Multicast
    } else if (seg[0] & 0xffc0) == 0xfe80 {
        AddressRefusal::LinkLocal
    } else if seg[0] == 0x2001 && seg[1] == 0x0db8 {
        AddressRefusal::Reserved
    } else {
        AddressRefusal::Public
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(s: &str) -> Result<(), AddressRefusal> {
        check_printer_ip(s.parse().unwrap())
    }

    #[test]
    fn allows_private_networks_only() {
        for ok in [
            "10.0.0.5",
            "10.255.255.254",
            "172.16.0.1",
            "172.31.255.1",
            "192.168.1.50",
            "fd12:3456::1",
            "fc00::1",
            "::ffff:192.168.1.20",
        ] {
            assert_eq!(check(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn refuses_public_addresses() {
        for public in [
            "8.8.8.8",
            "1.1.1.1",
            "172.32.0.1",
            "172.15.255.255",
            "11.0.0.1",
            "193.168.1.1",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert_eq!(check(public), Err(AddressRefusal::Public), "{public}");
        }
    }

    #[test]
    fn refuses_special_ranges_with_their_reason() {
        let cases = [
            ("127.0.0.1", AddressRefusal::Loopback),
            ("127.8.9.10", AddressRefusal::Loopback),
            ("::1", AddressRefusal::Loopback),
            ("::ffff:127.0.0.1", AddressRefusal::Loopback),
            ("0.0.0.0", AddressRefusal::Unspecified),
            ("0.1.2.3", AddressRefusal::Unspecified),
            ("::", AddressRefusal::Unspecified),
            ("255.255.255.255", AddressRefusal::Broadcast),
            ("224.0.0.1", AddressRefusal::Multicast),
            ("ff02::1", AddressRefusal::Multicast),
            ("169.254.169.254", AddressRefusal::LinkLocal),
            ("169.254.1.1", AddressRefusal::LinkLocal),
            ("fe80::1", AddressRefusal::LinkLocal),
            ("100.64.0.1", AddressRefusal::Shared),
            ("100.127.255.254", AddressRefusal::Shared),
            ("192.0.2.1", AddressRefusal::Reserved),
            ("198.51.100.1", AddressRefusal::Reserved),
            ("203.0.113.9", AddressRefusal::Reserved),
            ("198.18.0.1", AddressRefusal::Reserved),
            ("240.0.0.1", AddressRefusal::Reserved),
            ("2001:db8::1", AddressRefusal::Reserved),
            ("::ffff:169.254.169.254", AddressRefusal::LinkLocal),
        ];
        for (ip, why) in cases {
            assert_eq!(check(ip), Err(why), "{ip}");
            assert!(!is_printer_ip_allowed(ip.parse().unwrap()));
        }
    }
}
