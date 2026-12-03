//! Where the driver may talk to OctoPrint (spec: printer-driver-interface ›
//! `octoprint` specifics › Address; CLAUDE.md rule 4).
//!
//! Only `http` to a private-network address (ADR-0045): IPv4 10/8,
//! 172.16/12, 192.168/16 and IPv6 fc00::/7. Loopback, link-local, shared
//! (100.64/10), multicast, broadcast, unspecified and public addresses are
//! refused. The rule itself is `refab-driver`'s one address function
//! ([`check_printer_ip`]), shared with every network transport and the
//! bridge core; this module only applies it to OctoPrint's URLs, and refuses
//! the addresses the bridge core names as Refab's own listeners. An IP address is checked when the base URL is parsed; a name is
//! resolved by the driver itself at each connection and refused whole if
//! any address it resolves to is outside the ranges, and the connection
//! goes only to an address that was checked (no second lookup).
//!
//! Errors read `address_not_allowed: …`, the code the bridge reports.
//!
//! In this crate's own unit tests only (`cfg(test)`, never compiled into
//! the bridge), loopback is accepted as well, so the production transports
//! can be tested on real sockets on 127.0.0.1.

use std::fmt;
use std::net::{IpAddr, SocketAddr};

use refab_driver::transport::address::check_printer_ip;
use url::Url;

/// Why a base URL or a resolved address was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddressError {
    /// Not a URL at all.
    Invalid(String),
    /// Only `http` is supported.
    Scheme(String),
    /// User name, password, query or fragment in the base URL.
    Extra(&'static str),
    /// An address outside the private-network ranges.
    NotLocal(IpAddr),
    /// The name resolved to no address.
    NoAddress(String),
    /// The address and port of one of Refab's own server listeners.
    OwnServer(SocketAddr),
}

impl fmt::Display for AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AddressError::Invalid(why) => write!(f, "not a valid OctoPrint address: {why}"),
            AddressError::Scheme(s) => write!(
                f,
                "OctoPrint is reached over http on the local network, not `{s}`"
            ),
            AddressError::Extra(what) => write!(f, "the OctoPrint address may not contain {what}"),
            AddressError::NotLocal(ip) => write!(
                f,
                "{ERROR_ADDRESS_NOT_ALLOWED}: {ip} is not a private-network address; printers are reached only on the private local network"
            ),
            AddressError::NoAddress(host) => write!(f, "{host} resolved to no address"),
            AddressError::OwnServer(addr) => write!(
                f,
                "{ERROR_ADDRESS_NOT_ALLOWED}: {addr} is Refab's own server, not a printer"
            ),
        }
    }
}

impl std::error::Error for AddressError {}

/// The error code of a refused address.
pub const ERROR_ADDRESS_NOT_ALLOWED: &str = "address_not_allowed";

/// Is `ip` private-network (10/8, 172.16/12, 192.168/16, fc00::/7)? The
/// shared rule of ADR-0045, [`check_printer_ip`]; there is no other.
pub fn is_allowed(ip: IpAddr) -> bool {
    check_printer_ip(ip).is_ok()
}

/// An IPv4-mapped IPv6 address as its IPv4 address.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// Refuses an address that is one of `refused` (Refab's own listeners, as
/// the bridge core names them), compared with IPv4-mapped addresses as IPv4.
pub fn check_not_refused(addr: SocketAddr, refused: &[SocketAddr]) -> Result<(), AddressError> {
    let ip = canonical(addr.ip());
    if refused
        .iter()
        .any(|r| canonical(r.ip()) == ip && r.port() == addr.port())
    {
        return Err(AddressError::OwnServer(addr));
    }
    Ok(())
}

/// [`is_allowed`], plus loopback in this crate's unit tests only.
fn permitted(ip: IpAddr) -> bool {
    is_allowed(ip) || (cfg!(test) && ip.is_loopback())
}

/// Checks every resolved address; all of them must be allowed.
pub fn check_resolved(host: &str, addrs: &[SocketAddr]) -> Result<(), AddressError> {
    if addrs.is_empty() {
        return Err(AddressError::NoAddress(host.to_owned()));
    }
    match addrs.iter().find(|a| !permitted(a.ip())) {
        Some(bad) => Err(AddressError::NotLocal(bad.ip())),
        None => Ok(()),
    }
}

/// Resolves `host:port` and checks every address (names only; an IP address
/// needs no lookup), refusing Refab's own listeners in `refused`.
pub async fn resolve_checked(
    host: &str,
    port: u16,
    refused: &[SocketAddr],
) -> Result<Vec<SocketAddr>, ResolveError> {
    let host_only = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host_only.parse::<IpAddr>() {
        if !permitted(ip) {
            return Err(ResolveError::Refused(AddressError::NotLocal(ip)));
        }
        let addr = SocketAddr::new(ip, port);
        check_not_refused(addr, refused).map_err(ResolveError::Refused)?;
        return Ok(vec![addr]);
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host_only, port))
        .await
        .map_err(ResolveError::Lookup)?
        .collect();
    check_resolved(host_only, &addrs).map_err(ResolveError::Refused)?;
    for a in &addrs {
        check_not_refused(*a, refused).map_err(ResolveError::Refused)?;
    }
    Ok(addrs)
}

/// A failed lookup, or a refused address.
#[derive(Debug)]
pub enum ResolveError {
    Lookup(std::io::Error),
    Refused(AddressError),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::Lookup(e) => write!(f, "cannot resolve the OctoPrint host: {e}"),
            ResolveError::Refused(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ResolveError {}

/// A checked OctoPrint base URL: `http://host[:port][/prefix]`.
#[derive(Clone, PartialEq, Eq)]
pub struct BaseUrl {
    url: Url,
}

impl fmt::Debug for BaseUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BaseUrl({})", self.url)
    }
}

impl fmt::Display for BaseUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.url)
    }
}

impl BaseUrl {
    /// Parses and checks a base URL. A literal IP address must be loopback
    /// or private-network; a name is checked when it is resolved.
    pub fn parse(text: &str) -> Result<Self, AddressError> {
        let mut url = Url::parse(text.trim()).map_err(|e| AddressError::Invalid(e.to_string()))?;
        if url.scheme() != "http" {
            return Err(AddressError::Scheme(url.scheme().to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AddressError::Extra("a user name or password"));
        }
        if url.query().is_some() {
            return Err(AddressError::Extra("a query"));
        }
        if url.fragment().is_some() {
            return Err(AddressError::Extra("a fragment"));
        }
        match url.host() {
            Some(url::Host::Ipv4(ip)) => {
                if !permitted(IpAddr::V4(ip)) {
                    return Err(AddressError::NotLocal(IpAddr::V4(ip)));
                }
            }
            Some(url::Host::Ipv6(ip)) => {
                if !permitted(IpAddr::V6(ip)) {
                    return Err(AddressError::NotLocal(IpAddr::V6(ip)));
                }
            }
            Some(url::Host::Domain(d)) if !d.is_empty() => {}
            _ => return Err(AddressError::Invalid("no host".into())),
        }
        // A path prefix (OctoPrint behind a reverse proxy) is kept without
        // its trailing slash.
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&path);
        Ok(BaseUrl { url })
    }

    /// The host as written (a name, or an IP address; IPv6 without brackets).
    pub fn host(&self) -> String {
        match self.url.host() {
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            Some(h) => h.to_string(),
            None => String::new(),
        }
    }

    pub fn port(&self) -> u16 {
        self.url.port_or_known_default().unwrap_or(80)
    }

    /// Refuses a base URL whose IP address and port are one of Refab's own
    /// listeners (a name is checked when it is resolved).
    pub fn check_not_refused(&self, refused: &[SocketAddr]) -> Result<(), AddressError> {
        if let Ok(ip) = self.host().parse::<IpAddr>() {
            check_not_refused(SocketAddr::new(ip, self.port()), refused)?;
        }
        Ok(())
    }

    /// The full URL of an API `path` (starting with `/`).
    pub fn join(&self, path: &str) -> String {
        let base = self.url.as_str().trim_end_matches('/');
        format!("{base}{path}")
    }

    /// The push socket's URL (`ws://…/sockjs/websocket`).
    pub fn push_url(&self) -> String {
        let http = self.join("/sockjs/websocket");
        format!("ws{}", http.trim_start_matches("http"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_ranges() {
        for ok in [
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.50",
            "fd12:3456::1",
            "fc00::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(is_allowed(ok.parse().unwrap()), "{ok} should be allowed");
        }
        for bad in [
            "127.0.0.1",
            "127.8.9.10",
            "::1",
            "224.0.0.251",
            "169.254.169.254",
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "255.255.255.255",
            "2001:4860::8888",
            "fe80::1",
            "::",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_allowed(bad.parse().unwrap()), "{bad} should be refused");
        }
    }

    #[test]
    fn base_url_rules() {
        assert!(BaseUrl::parse("http://192.168.1.20").is_ok());
        assert!(BaseUrl::parse("http://10.0.0.7:5000/").is_ok());
        assert!(BaseUrl::parse("http://[fd00::5]:8080/octoprint/").is_ok());
        assert!(BaseUrl::parse("http://octopi.local").is_ok());
        assert_eq!(
            BaseUrl::parse("https://192.168.1.20"),
            Err(AddressError::Scheme("https".into()))
        );
        assert!(matches!(
            BaseUrl::parse("http://8.8.8.8"),
            Err(AddressError::NotLocal(_))
        ));
        assert!(matches!(
            BaseUrl::parse("http://[::ffff:8.8.8.8]"),
            Err(AddressError::NotLocal(_))
        ));
        assert!(matches!(
            BaseUrl::parse("http://user:pw@192.168.1.20"),
            Err(AddressError::Extra(_))
        ));
        assert!(matches!(
            BaseUrl::parse("http://192.168.1.20/?apikey=x"),
            Err(AddressError::Extra(_))
        ));
        assert!(BaseUrl::parse("not a url").is_err());
    }

    #[test]
    fn joins_and_push_url() {
        let b = BaseUrl::parse("http://192.168.1.20:8080/octoprint/").unwrap();
        assert_eq!(
            b.join("/api/version"),
            "http://192.168.1.20:8080/octoprint/api/version"
        );
        assert_eq!(
            b.push_url(),
            "ws://192.168.1.20:8080/octoprint/sockjs/websocket"
        );
        assert_eq!(b.host(), "192.168.1.20");
        assert_eq!(b.port(), 8080);
        let b = BaseUrl::parse("http://[fd00::5]").unwrap();
        assert_eq!(b.host(), "fd00::5");
        assert_eq!(b.port(), 80);
        assert_eq!(b.join("/api/job"), "http://[fd00::5]/api/job");
    }

    #[test]
    fn resolved_names_are_refused_whole() {
        let local: SocketAddr = "192.168.1.2:80".parse().unwrap();
        let public: SocketAddr = "8.8.8.8:80".parse().unwrap();
        assert!(check_resolved("octopi.local", &[local]).is_ok());
        assert_eq!(
            check_resolved("evil.example", &[local, public]),
            Err(AddressError::NotLocal(public.ip()))
        );
        assert!(matches!(
            check_resolved("nothing", &[]),
            Err(AddressError::NoAddress(_))
        ));
    }

    #[tokio::test]
    async fn resolve_checked_literals_and_localhost() {
        assert!(resolve_checked("127.0.0.1", 80, &[]).await.is_ok());
        assert!(matches!(
            resolve_checked("8.8.8.8", 80, &[]).await,
            Err(ResolveError::Refused(_))
        ));
        assert!(matches!(
            resolve_checked("[2001:db8::1]", 80, &[]).await,
            Err(ResolveError::Refused(_))
        ));
        let addrs = resolve_checked("localhost", 80, &[]).await.unwrap();
        assert!(addrs.iter().all(|a| a.ip().is_loopback()));
    }

    #[tokio::test]
    async fn own_server_listener_is_refused() {
        let own: SocketAddr = "192.168.1.20:47101".parse().unwrap();
        assert!(matches!(
            resolve_checked("192.168.1.20", 47101, &[own]).await,
            Err(ResolveError::Refused(AddressError::OwnServer(_)))
        ));
        assert!(matches!(
            resolve_checked("::ffff:192.168.1.20", 47101, &[own]).await,
            Err(ResolveError::Refused(AddressError::OwnServer(_)))
        ));
        // Another port on the same PC is not the listener.
        assert!(resolve_checked("192.168.1.20", 80, &[own]).await.is_ok());
        let base = BaseUrl::parse("http://192.168.1.20:47101").unwrap();
        assert!(base.check_not_refused(&[own]).is_err());
        assert!(
            BaseUrl::parse("http://192.168.1.20")
                .unwrap()
                .check_not_refused(&[own])
                .is_ok()
        );
    }
}
