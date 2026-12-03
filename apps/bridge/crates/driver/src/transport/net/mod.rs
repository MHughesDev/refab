//! Network transports shared by the Wi-Fi printer drivers (spec:
//! printer-driver-interface › Transport › Network transports). Compiled only
//! with the `net` feature.
//!
//! - [`HttpTransport`]: a [`RequestTransport`](super::RequestTransport) over
//!   plain HTTP/1.1 (hyper's client connection, one connection per request).
//! - [`WsTransport`]: a [`MessageTransport`](super::MessageTransport) over a
//!   plain WebSocket (tokio-tungstenite).
//!
//! Both check the printer's address before every connection
//! ([`super::address::check_printer_ip`]), connect to the address they
//! checked, never follow redirects, time out on the injected clock, and send
//! secret headers (an API key) without ever showing them in `Debug`.

mod http_transport;
mod ws_transport;

pub use http_transport::HttpTransport;
pub use ws_transport::WsTransport;

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use tokio::net::TcpStream;

use super::address::check_printer_ip;
use crate::clock::{ClockExt, SharedClock};
use crate::error::TransportError;

/// A network printer's address: an IP address or a local name, and a port.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    host: String,
    port: u16,
}

impl Endpoint {
    /// `host` is an IPv4 or IPv6 address (with or without brackets) or a
    /// name (letters, digits, `-` and `.`). Nothing is resolved here.
    pub fn new(host: impl Into<String>, port: u16) -> Result<Self, TransportError> {
        let host = host.into();
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        if bare.parse::<IpAddr>().is_ok() {
            return Ok(Endpoint {
                host: bare.to_owned(),
                port,
            });
        }
        let valid_name = !bare.is_empty()
            && bare.len() <= 253
            && bare
                .split('.')
                .all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-'))
            && bare
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
        if !valid_name || port == 0 {
            return Err(TransportError::Unavailable(format!(
                "not a printer address: {host}:{port}"
            )));
        }
        Ok(Endpoint {
            host: bare.to_ascii_lowercase(),
            port,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `host:port` as it goes in a `Host` header or URL (IPv6 in brackets).
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Endpoint({})", self.authority())
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.authority())
    }
}

/// Timeouts and limits of the network transports. The defaults are the
/// spec's.
#[derive(Clone, Debug, PartialEq)]
pub struct NetConfig {
    /// Resolving the name and opening the TCP connection.
    pub connect_timeout: Duration,
    /// A whole request and its response (and the WebSocket upgrade).
    pub request_timeout: Duration,
    /// Extra time for an upload: one second per this many bytes.
    pub upload_bytes_per_second: u64,
    /// The largest response body accepted.
    pub max_response_bytes: usize,
    /// How often the WebSocket pings.
    pub ping_interval: Duration,
    /// The WebSocket closes when nothing was heard for this long.
    pub idle_timeout: Duration,
    /// Addresses never connected to although private (ADR-0045): the
    /// bridge core puts Refab's own server listener here (its LAN address
    /// and port).
    pub refused_addresses: Vec<SocketAddr>,
    /// Tests only: also allow loopback, so a fake printer can listen on
    /// 127.0.0.1. Exists only with the `loopback-for-tests` feature, which
    /// only dev-dependencies turn on; the bridge never builds with it.
    #[cfg(any(test, feature = "loopback-for-tests"))]
    pub allow_loopback_for_tests: bool,
}

impl Default for NetConfig {
    fn default() -> Self {
        NetConfig {
            connect_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(30),
            upload_bytes_per_second: 256 * 1024,
            max_response_bytes: 16 * 1024 * 1024,
            ping_interval: Duration::from_secs(15),
            idle_timeout: Duration::from_secs(45),
            refused_addresses: Vec::new(),
            #[cfg(any(test, feature = "loopback-for-tests"))]
            allow_loopback_for_tests: false,
        }
    }
}

impl NetConfig {
    /// The time allowed for a request whose body is `upload_bytes` long.
    pub fn timeout_for_upload(&self, upload_bytes: u64) -> Duration {
        let rate = self.upload_bytes_per_second.max(1);
        self.request_timeout + Duration::from_secs(upload_bytes.div_ceil(rate))
    }

    /// A config for tests whose fake printer listens on 127.0.0.1.
    #[cfg(any(test, feature = "loopback-for-tests"))]
    pub fn loopback_for_tests() -> Self {
        NetConfig {
            allow_loopback_for_tests: true,
            ..NetConfig::default()
        }
    }

    /// Checks one address the transport is about to connect to.
    fn check(&self, addr: SocketAddr) -> Result<(), String> {
        let ip = canonical(addr.ip());
        if self
            .refused_addresses
            .iter()
            .any(|r| canonical(r.ip()) == ip && r.port() == addr.port())
        {
            return Err("Refab's own server".to_owned());
        }
        #[cfg(any(test, feature = "loopback-for-tests"))]
        if self.allow_loopback_for_tests && ip.is_loopback() {
            return Ok(());
        }
        check_printer_ip(ip).map_err(|why| why.to_string())
    }
}

/// An IPv4-mapped IPv6 address as its IPv4 address.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// Headers sent on every request (and the WebSocket upgrade) whose values
/// are secrets: never shown in `Debug`.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct SecretHeaders(Vec<(String, String)>);

impl SecretHeaders {
    pub(crate) fn push(&mut self, name: String, value: String) {
        self.0.push((name, value));
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

impl fmt::Debug for SecretHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.iter().map(|(k, _)| (k, "<redacted>")))
            .finish()
    }
}

/// Resolves `endpoint` and checks every address it resolves to; returns the
/// address to connect to. A literal IP address is checked without a lookup.
///
/// The name is resolved here, by the system resolver, never through a proxy;
/// the caller connects to exactly the address returned.
pub(crate) async fn resolve_checked(
    endpoint: &Endpoint,
    clock: &SharedClock,
    config: &NetConfig,
) -> Result<SocketAddr, TransportError> {
    if let Ok(ip) = endpoint.host.parse::<IpAddr>() {
        let addr = SocketAddr::new(ip, endpoint.port);
        config.check(addr).map_err(|why| {
            TransportError::Unavailable(format!("refused to connect to {endpoint}: {why}"))
        })?;
        return Ok(addr);
    }
    let lookup = tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port));
    let addrs: Vec<SocketAddr> = clock
        .timeout(config.connect_timeout, lookup)
        .await
        .map_err(|_| TransportError::Unavailable(format!("looking up {endpoint} timed out")))?
        .map_err(|e| TransportError::Unavailable(format!("cannot resolve {endpoint}: {e}")))?
        .collect();
    let Some(first) = addrs.first().copied() else {
        return Err(TransportError::Unavailable(format!(
            "{endpoint} has no address"
        )));
    };
    // A name with any address outside the allowed set is refused whole.
    for a in &addrs {
        config.check(*a).map_err(|why| {
            TransportError::Unavailable(format!(
                "refused to connect to {endpoint}: it resolves to {why}"
            ))
        })?;
    }
    Ok(first)
}

/// Opens a TCP connection to the checked address.
pub(crate) async fn connect_checked(
    endpoint: &Endpoint,
    clock: &SharedClock,
    config: &NetConfig,
) -> Result<TcpStream, TransportError> {
    let addr = resolve_checked(endpoint, clock, config).await?;
    let stream = clock
        .timeout(config.connect_timeout, TcpStream::connect(addr))
        .await
        .map_err(|_| TransportError::Unavailable(format!("connecting to {endpoint} timed out")))?
        .map_err(|e| TransportError::Unavailable(format!("cannot connect to {endpoint}: {e}")))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TokioClock;

    #[test]
    fn endpoint_accepts_addresses_and_names() {
        assert_eq!(
            Endpoint::new("192.168.1.20", 7125).unwrap().authority(),
            "192.168.1.20:7125"
        );
        assert_eq!(
            Endpoint::new("[fd00::5]", 7125).unwrap().authority(),
            "[fd00::5]:7125"
        );
        assert_eq!(
            Endpoint::new("Voron.local", 80).unwrap().host(),
            "voron.local"
        );
        for bad in [
            "",
            "http://x",
            "a b",
            "x/y",
            "-x.local",
            "a..b",
            "user@host",
        ] {
            assert!(Endpoint::new(bad, 80).is_err(), "{bad}");
        }
        assert!(Endpoint::new("printer", 0).is_err());
    }

    #[tokio::test]
    async fn public_literal_is_refused_without_connecting() {
        let clock = TokioClock::shared();
        for host in ["8.8.8.8", "::ffff:8.8.8.8", "169.254.169.254", "100.64.0.1"] {
            let ep = Endpoint::new(host, 7125).unwrap();
            let err = connect_checked(&ep, &clock, &NetConfig::default())
                .await
                .unwrap_err();
            assert!(
                matches!(&err, TransportError::Unavailable(m) if m.contains("refused")),
                "{host}: {err}"
            );
        }
    }

    #[tokio::test]
    async fn loopback_is_refused_by_address_and_by_name() {
        let clock = TokioClock::shared();
        for host in ["127.0.0.1", "::1", "localhost"] {
            let ep = Endpoint::new(host, 7125).unwrap();
            let err = resolve_checked(&ep, &clock, &NetConfig::default())
                .await
                .unwrap_err();
            assert!(
                matches!(&err, TransportError::Unavailable(m) if m.contains("loopback")),
                "{host}: {err}"
            );
        }
        // Only the test-only config lets a fake printer on 127.0.0.1 through.
        let ep = Endpoint::new("localhost", 7125).unwrap();
        let addr = resolve_checked(&ep, &clock, &NetConfig::loopback_for_tests())
            .await
            .unwrap();
        assert!(addr.ip().is_loopback());
    }

    #[tokio::test]
    async fn refab_own_server_is_refused_even_on_a_private_address() {
        let clock = TokioClock::shared();
        let own: SocketAddr = "192.168.1.10:8787".parse().unwrap();
        let config = NetConfig {
            refused_addresses: vec![own],
            ..NetConfig::default()
        };
        for host in ["192.168.1.10", "::ffff:192.168.1.10"] {
            let ep = Endpoint::new(host, 8787).unwrap();
            let err = resolve_checked(&ep, &clock, &config).await.unwrap_err();
            assert!(
                matches!(&err, TransportError::Unavailable(m) if m.contains("own server")),
                "{err}"
            );
        }
        // Other hosts on the private network are fine.
        let ep = Endpoint::new("192.168.1.11", 8787).unwrap();
        assert!(resolve_checked(&ep, &clock, &config).await.is_ok());
    }

    #[test]
    fn upload_timeout_grows_with_size() {
        let c = NetConfig::default();
        assert_eq!(c.timeout_for_upload(0), Duration::from_secs(30));
        assert_eq!(
            c.timeout_for_upload(10 * 256 * 1024),
            Duration::from_secs(40)
        );
    }

    #[test]
    fn secret_headers_debug_is_redacted() {
        let mut h = SecretHeaders::default();
        h.push("X-Api-Key".into(), "very-secret".into());
        let shown = format!("{h:?}");
        assert!(!shown.contains("very-secret"));
        assert!(shown.contains("X-Api-Key"));
    }
}
