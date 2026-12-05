//! Phone access: the server's local-network listener (`REFAB_LAN_ADDR`).
//!
//! From W-09 (ADR-0058) the tray turns it on by itself at a new install's
//! first start, on the private address of the PC's default route
//! ([`first_choice`]), else the PC's first private address, else it stays
//! off and each start tries again. A person can choose another of the PC's
//! private addresses at any time. The address is on port [`LAN_PORT`] and
//! kept for every later start (`supervision-channel.md`). Only private-network addresses
//! qualify (IPv4 10/8, 172.16/12, 192.168/16; IPv6 fc00::/7): never a
//! loopback, link-local, shared (100.64/10), unspecified or public address
//! (CLAUDE.md rule 4).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

/// The port of the local-network listener.
pub const LAN_PORT: u16 = 47101;

/// Whether `ip` is a private-network address the server may listen on for
/// phones.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.is_private(),
            None => (v6.segments()[0] & 0xfe00) == 0xfc00,
        },
    }
}

/// Keep the private addresses of `all`, without duplicates, IPv4 first.
pub fn private_only(all: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    for ip in all {
        if is_private(ip) && !out.contains(&ip) {
            out.push(ip);
        }
    }
    out.sort_by_key(|ip| (ip.is_ipv6(), *ip));
    out
}

/// This PC's private addresses, the choices for the phones' listener.
pub fn private_addresses() -> Vec<IpAddr> {
    match if_addrs::get_if_addrs() {
        Ok(ifaces) => private_only(ifaces.into_iter().map(|i| i.ip())),
        Err(e) => {
            tracing::warn!(error = %e, "cannot list the network interfaces");
            Vec::new()
        }
    }
}

/// The listener address for `ip`, or `None` when it is not private.
pub fn listener_for(ip: IpAddr) -> Option<SocketAddr> {
    is_private(ip).then_some(SocketAddr::new(ip, LAN_PORT))
}

/// The address to start the server with, from the one saved earlier:
/// kept while the PC still has it; otherwise the PC's only private address,
/// if it has exactly one; otherwise none (the person chooses again).
pub fn resolve_saved(saved: Option<SocketAddr>, available: &[IpAddr]) -> Option<SocketAddr> {
    let saved = saved?;
    if available.contains(&saved.ip()) && is_private(saved.ip()) {
        return Some(saved);
    }
    match available {
        [only] => listener_for(*only),
        _ => None,
    }
}

/// The PC's own address on its default route: the address the operating
/// system would send from to reach an outside address (the documentation
/// ranges 192.0.2.1 and 2001:db8::1). Connecting a UDP socket only picks
/// the route: nothing is sent. `None` when there is no route.
pub fn default_route_ip() -> Option<IpAddr> {
    let probe = |bind: SocketAddr, to: SocketAddr| -> Option<IpAddr> {
        let socket = UdpSocket::bind(bind).ok()?;
        socket.connect(to).ok()?;
        let ip = socket.local_addr().ok()?.ip();
        (!ip.is_unspecified()).then_some(ip)
    };
    probe(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 9),
    )
    .or_else(|| {
        probe(
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
            SocketAddr::new(
                IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
                9,
            ),
        )
    })
}

/// The phones' listener a first start turns on by itself (W-09): the
/// default route's address when it is one of the PC's private addresses,
/// else the first of them (IPv4 first), else none. Never a public address.
pub fn first_choice(default_route: Option<IpAddr>, available: &[IpAddr]) -> Option<SocketAddr> {
    let available = private_only(available.iter().copied());
    default_route
        .filter(|ip| available.contains(ip))
        .or_else(|| available.first().copied())
        .and_then(listener_for)
}

/// The phones' listener at this start: the saved one ([`resolve_saved`])
/// once phone access was set up; at a first start, [`first_choice`]. The
/// second value is `true` when this start turned phone access on by
/// itself (to be saved).
pub fn at_start(
    initialized: bool,
    saved: Option<SocketAddr>,
    default_route: Option<IpAddr>,
    available: &[IpAddr],
) -> (Option<SocketAddr>, bool) {
    if initialized {
        return (resolve_saved(saved, available), false);
    }
    match first_choice(default_route, available) {
        Some(addr) => (Some(addr), true),
        None => (None, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn only_private_addresses_qualify() {
        for ok in [
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.1",
            "192.168.1.20",
            "fd12::1",
            "fc00::1",
        ] {
            assert!(is_private(ip(ok)), "{ok}");
        }
        for bad in [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.1.1",
            "100.64.0.1",
            "172.32.0.1",
            "8.8.8.8",
            "::",
            "::1",
            "fe80::1",
            "2001:db8::1",
        ] {
            assert!(!is_private(ip(bad)), "{bad}");
        }
        assert_eq!(
            private_only([
                ip("127.0.0.1"),
                ip("fd12::1"),
                ip("192.168.1.20"),
                ip("8.8.8.8"),
                ip("192.168.1.20"),
                ip("10.0.0.5"),
            ]),
            [ip("10.0.0.5"), ip("192.168.1.20"), ip("fd12::1")]
        );
        assert_eq!(
            listener_for(ip("192.168.1.20")).unwrap().to_string(),
            "192.168.1.20:47101"
        );
        assert_eq!(listener_for(ip("8.8.8.8")), None);
    }

    #[test]
    fn a_saved_address_is_kept_only_while_the_pc_has_it() {
        let saved = Some("192.168.1.20:47101".parse().unwrap());
        assert_eq!(resolve_saved(None, &[ip("192.168.1.20")]), None);
        assert_eq!(
            resolve_saved(saved, &[ip("10.0.0.5"), ip("192.168.1.20")]),
            saved
        );
        // The address changed and there is one choice: take it.
        assert_eq!(
            resolve_saved(saved, &[ip("192.168.1.33")]),
            Some("192.168.1.33:47101".parse().unwrap())
        );
        // Several choices: the person chooses again.
        assert_eq!(
            resolve_saved(saved, &[ip("10.0.0.5"), ip("192.168.1.33")]),
            None
        );
        assert_eq!(resolve_saved(saved, &[]), None);
    }

    #[test]
    fn first_start_picks_the_default_routes_private_address() {
        let available = [ip("10.0.0.5"), ip("192.168.1.20"), ip("fd12::1")];
        assert_eq!(
            at_start(false, None, Some(ip("192.168.1.20")), &available),
            (Some("192.168.1.20:47101".parse().unwrap()), true)
        );
        // The default route is not one of them (a VPN, say): the first
        // private address, IPv4 first.
        assert_eq!(
            at_start(false, None, Some(ip("100.64.3.4")), &available),
            (Some("10.0.0.5:47101".parse().unwrap()), true)
        );
        assert_eq!(
            first_choice(None, &[ip("fd12::1"), ip("192.168.1.20")]),
            Some("192.168.1.20:47101".parse().unwrap())
        );
        // Once set up, the saved address, never a new choice.
        let saved = Some("10.0.0.5:47101".parse().unwrap());
        assert_eq!(
            at_start(true, saved, Some(ip("192.168.1.20")), &available),
            (saved, false)
        );
        // Turned off by a person after it was set up: stays off.
        assert_eq!(
            at_start(true, None, Some(ip("192.168.1.20")), &available),
            (None, false)
        );
        // The route lookup sends nothing and answers an address or none.
        let _ = default_route_ip();
    }

    #[test]
    fn first_start_never_picks_a_public_address() {
        for public in ["8.8.8.8", "203.0.113.9", "2a00:1450::1"] {
            // Even when the default route's address is public and listed.
            let available = [ip(public), ip("127.0.0.1"), ip("169.254.1.1")];
            assert_eq!(first_choice(Some(ip(public)), &available), None);
            let (addr, _) = at_start(
                false,
                None,
                Some(ip(public)),
                &[ip(public), ip("192.168.1.20")],
            );
            assert_eq!(addr, Some("192.168.1.20:47101".parse().unwrap()));
        }
    }

    #[test]
    fn first_start_without_a_private_address_leaves_phone_access_off() {
        assert_eq!(at_start(false, None, None, &[]), (None, false));
        assert_eq!(
            at_start(false, None, Some(ip("8.8.8.8")), &[ip("8.8.8.8")]),
            (None, false)
        );
    }
}
