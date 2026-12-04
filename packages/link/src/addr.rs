//! Which addresses a record may carry.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn v4_global(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(a == 0 // "this network", unspecified
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || (a == 100 && (b & 0xc0) == 64) // shared 100.64/10 (carrier NAT)
        || ip.is_multicast()
        || a >= 240) // reserved and broadcast
}

fn v6_global(ip: Ipv6Addr) -> bool {
    // Global unicast is 2000::/3; that leaves out unspecified, loopback,
    // IPv4-mapped, unique local, link-local and multicast addresses.
    (ip.segments()[0] & 0xe000) == 0x2000
}

/// Is `addr` a global unicast address, one a record may carry? Not
/// private, loopback, link-local, shared (100.64/10), multicast,
/// unspecified or reserved; for IPv6, only 2000::/3.
pub fn is_global(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(v4) => v4_global(v4),
        IpAddr::V6(v6) => v6_global(v6),
    }
}
