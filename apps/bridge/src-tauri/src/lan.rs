//! Phone access: the server's local-network listener (`REFAB_LAN_ADDR`).
//!
//! It is off until a person first asks the tray to pair a phone. The tray
//! then sets it to one of this PC's private addresses, chosen by the person
//! when there are several, on port [`LAN_PORT`], and keeps it for every
//! later start (`supervision-channel.md`). Only private-network addresses
//! qualify (IPv4 10/8, 172.16/12, 192.168/16; IPv6 fc00::/7): never a
//! loopback, link-local, shared (100.64/10), unspecified or public address
//! (CLAUDE.md rule 4).

use std::net::{IpAddr, SocketAddr};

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
}
