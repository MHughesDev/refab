//! The address rules for `assistant.base_url` (CLAUDE.md rule 4, ADR-0038;
//! safety-policy.md, "The Assistant's model").
//!
//! - **Saving** ([`check_base_url`]): an absolute `https` or `http` URL with
//!   a host, no user name or password, no query or fragment; `http` with an
//!   IP address only for a loopback or private-network one; no IP address
//!   under "Never"; not one of the server's own listeners. Saved without a
//!   trailing `/`.
//! - **Every connection** ([`resolve`]): the server resolves the host
//!   itself, once, checks every address it got and connects only to those
//!   (the HTTP client is given exactly these addresses and has no resolver
//!   of its own), so a name cannot change its answer between the check and
//!   the connection.
//!
//! The server still only connects out: nothing here opens a port.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use async_trait::async_trait;
use reqwest::Url;
use reqwest::header::HeaderValue;

/// The longest address.
pub const MAX_URL_CHARS: usize = 2048;

/// Why an address is refused (`detail.reason`).
pub mod reason {
    /// Not an absolute URL with a host.
    pub const NOT_A_URL: &str = "not_a_url";
    /// Not `https` or `http`.
    pub const SCHEME_NOT_ALLOWED: &str = "scheme_not_allowed";
    /// A user name or password in the URL.
    pub const CREDENTIALS_IN_URL: &str = "credentials_in_url";
    /// A query or a fragment.
    pub const QUERY_OR_FRAGMENT: &str = "query_or_fragment";
    /// `http` to an address that is not loopback or private-network.
    pub const HTTP_NEEDS_LOCAL_ADDRESS: &str = "http_needs_local_address";
    /// An address under "Never".
    pub const ADDRESS_NOT_ALLOWED: &str = "address_not_allowed";
    /// One of the server's own listeners.
    pub const OWN_ADDRESS: &str = "own_address";
}

/// The server's own listeners (loopback and local network): a model request
/// never goes to them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnListeners(pub Vec<SocketAddr>);

impl OwnListeners {
    /// From the server's configuration (`REFAB_LISTEN_ADDR`,
    /// `REFAB_LAN_ADDR`), as the server process reads it.
    pub fn from_env() -> Self {
        let mut own = Vec::new();
        if let Ok(config) = crate::app_config::AppConfig::from_env() {
            own.push(config.listen_addr);
            own.push(crate::listen::loopback_addr(config.listen_addr));
        }
        if let Ok(Some(lan)) = crate::listen::lan_addr_from_env() {
            own.push(lan);
        }
        OwnListeners(own)
    }

    /// Is `addr` (an address the URL names or resolves to) one of them? A
    /// listener on a loopback address answers on every loopback address of
    /// its family's port, so any loopback address on its port counts.
    pub fn contains(&self, addr: SocketAddr) -> bool {
        let ip = canonical(addr.ip());
        self.0.iter().any(|own| {
            let own_ip = canonical(own.ip());
            own.port() == addr.port()
                && (own_ip == ip || (own_ip.is_loopback() && ip.is_loopback()))
        })
    }
}

/// An IPv4-mapped IPv6 address as its IPv4 address; any other as it is.
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// Never connected to, for any scheme: unspecified, multicast, broadcast,
/// link-local (and IPv4 `0.0.0.0/8`, "this network").
pub fn never(ip: IpAddr) -> bool {
    match canonical(ip) {
        IpAddr::V4(v4) => {
            v4.octets()[0] == 0 || v4.is_multicast() || v4.is_broadcast() || v4.is_link_local()
        }
        IpAddr::V6(v6) => {
            v6.is_unspecified() || v6.is_multicast() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// May `http` reach `ip`? Only loopback (127/8, `::1`) or private-network
/// (10/8, 172.16/12, 192.168/16, fc00::/7). Shared (100.64/10) and public
/// addresses need `https`.
pub fn local(ip: IpAddr) -> bool {
    match canonical(ip) {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(v6) => v6 == Ipv6Addr::LOCALHOST || (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// Check one address for `scheme`; `Err` is the reason.
pub fn check_ip(https: bool, ip: IpAddr) -> Result<(), &'static str> {
    if never(ip) {
        return Err(reason::ADDRESS_NOT_ALLOWED);
    }
    if !https && !local(ip) {
        return Err(reason::HTTP_NEEDS_LOCAL_ADDRESS);
    }
    Ok(())
}

/// The URL's host as an IP address, if it is one.
fn host_ip(url: &Url) -> Option<IpAddr> {
    // The URL parser has already turned every IPv4 spelling into dotted
    // form, and brackets an IPv6 address.
    let host = url.host_str()?;
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
        .parse()
        .ok()
}

/// Check an address a person saves; the normalized address (no trailing
/// `/`) or the reason it is refused.
pub fn check_base_url(raw: &str, own: &OwnListeners) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().count() > MAX_URL_CHARS {
        return Err(reason::NOT_A_URL);
    }
    let url = Url::parse(raw).map_err(|_| reason::NOT_A_URL)?;
    let https = match url.scheme() {
        "https" => true,
        "http" => false,
        _ => return Err(reason::SCHEME_NOT_ALLOWED),
    };
    if url.host_str().is_none_or(str::is_empty) {
        return Err(reason::NOT_A_URL);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(reason::CREDENTIALS_IN_URL);
    }
    if url.query().is_some() || url.fragment().is_some() || raw.contains('?') || raw.contains('#') {
        return Err(reason::QUERY_OR_FRAGMENT);
    }
    let port = url.port_or_known_default().ok_or(reason::NOT_A_URL)?;
    if let Some(ip) = host_ip(&url) {
        check_ip(https, ip)?;
        if own.contains(SocketAddr::new(ip, port)) {
            return Err(reason::OWN_ADDRESS);
        }
    } else if url.host_str() == Some("localhost")
        && own.contains(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))
    {
        return Err(reason::OWN_ADDRESS);
    }
    let normalized = url.as_str().trim_end_matches('/').to_owned();
    if normalized.chars().count() > MAX_URL_CHARS {
        return Err(reason::NOT_A_URL);
    }
    Ok(normalized)
}

/// The origin of an address: scheme, host (lower-case) and port, the
/// scheme's default made explicit (`https://openrouter.ai:443`). `None` if
/// it is not an `http` or `https` URL with a host.
pub fn origin(url: &str) -> Option<String> {
    let url = Url::parse(url.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())?
        .to_ascii_lowercase();
    let port = url.port_or_known_default()?;
    Some(format!("{}://{host}:{port}", url.scheme()))
}

/// Looks a host name up (the operating system's resolver in the server; a
/// fixed table in tests).
#[async_trait]
pub trait Resolver: Send + Sync + 'static {
    /// Every address `host` has.
    async fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>>;
}

/// The operating system's resolver.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemResolver;

#[async_trait]
impl Resolver for SystemResolver {
    async fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, port))
            .await?
            .map(|a| a.ip())
            .collect())
    }
}

/// Why a connection is not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The name was not found.
    Dns,
    /// The address rules refuse it.
    NotAllowed,
}

/// Where to connect: the host name (for TLS and the `Host` header) and the
/// checked addresses (none for an IP address, which is used as it is).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The URL's host, when it is a name.
    pub name: Option<String>,
    /// The checked addresses for that name, with the URL's port.
    pub addrs: Vec<SocketAddr>,
}

/// Check `url` for a connection now: resolve its host once and check every
/// address (a name with any refused address is refused whole).
pub async fn resolve(
    url: &Url,
    resolver: &Arc<dyn Resolver>,
    own: &OwnListeners,
) -> Result<Checked, Refused> {
    let https = match url.scheme() {
        "https" => true,
        "http" => false,
        _ => return Err(Refused::NotAllowed),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refused::NotAllowed);
    }
    let port = url.port_or_known_default().ok_or(Refused::NotAllowed)?;
    let ok = |ip: IpAddr| check_ip(https, ip).is_ok() && !own.contains(SocketAddr::new(ip, port));
    if let Some(ip) = host_ip(url) {
        return if ok(ip) {
            Ok(Checked {
                name: None,
                addrs: vec![SocketAddr::new(ip, port)],
            })
        } else {
            Err(Refused::NotAllowed)
        };
    }
    let host = url.host_str().ok_or(Refused::NotAllowed)?;
    let ips = resolver
        .lookup(host, port)
        .await
        .map_err(|_| Refused::Dns)?;
    if ips.is_empty() {
        return Err(Refused::Dns);
    }
    if !ips.iter().all(|ip| ok(*ip)) {
        return Err(Refused::NotAllowed);
    }
    Ok(Checked {
        name: Some(host.to_owned()),
        addrs: ips
            .into_iter()
            .map(|ip| SocketAddr::new(ip, port))
            .collect(),
    })
}

/// The `Authorization` value for a key, marked sensitive (never logged by
/// the HTTP stack).
pub fn bearer(key: &str) -> Option<HeaderValue> {
    let mut v = HeaderValue::from_str(&format!("Bearer {key}")).ok()?;
    v.set_sensitive(true);
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own() -> OwnListeners {
        OwnListeners(vec![
            "127.0.0.1:47100".parse().unwrap(),
            "192.168.1.5:47101".parse().unwrap(),
        ])
    }

    #[test]
    fn saving_checks_every_rule() {
        let ok = [
            ("http://127.0.0.1:11434/v1/", "http://127.0.0.1:11434/v1"),
            ("http://192.168.1.20:1234/v1", "http://192.168.1.20:1234/v1"),
            ("http://10.0.0.2/v1", "http://10.0.0.2/v1"),
            ("http://[fd00::2]:8000/v1", "http://[fd00::2]:8000/v1"),
            ("http://[::1]:8000/v1", "http://[::1]:8000/v1"),
            (
                "https://openrouter.ai/api/v1",
                "https://openrouter.ai/api/v1",
            ),
            ("https://100.64.1.1/v1", "https://100.64.1.1/v1"),
            ("http://ollama.lan:11434/v1", "http://ollama.lan:11434/v1"),
            ("http://localhost:11434/v1", "http://localhost:11434/v1"),
        ];
        for (raw, want) in ok {
            assert_eq!(check_base_url(raw, &own()).as_deref(), Ok(want), "{raw}");
        }
        let refused = [
            ("ftp://example.com/v1", reason::SCHEME_NOT_ALLOWED),
            ("file:///etc/passwd", reason::SCHEME_NOT_ALLOWED),
            ("http://user:pw@192.168.1.2/v1", reason::CREDENTIALS_IN_URL),
            ("https://user@example.com/v1", reason::CREDENTIALS_IN_URL),
            ("https://example.com/v1?key=abc", reason::QUERY_OR_FRAGMENT),
            ("https://example.com/v1#x", reason::QUERY_OR_FRAGMENT),
            ("http://8.8.8.8/v1", reason::HTTP_NEEDS_LOCAL_ADDRESS),
            ("http://100.64.1.1/v1", reason::HTTP_NEEDS_LOCAL_ADDRESS),
            (
                "http://[::ffff:8.8.8.8]/v1",
                reason::HTTP_NEEDS_LOCAL_ADDRESS,
            ),
            ("http://169.254.169.254/latest", reason::ADDRESS_NOT_ALLOWED),
            (
                "https://169.254.169.254/latest",
                reason::ADDRESS_NOT_ALLOWED,
            ),
            ("http://0.0.0.0:11434/v1", reason::ADDRESS_NOT_ALLOWED),
            ("https://224.0.0.1/v1", reason::ADDRESS_NOT_ALLOWED),
            ("http://[fe80::1]/v1", reason::ADDRESS_NOT_ALLOWED),
            ("http://127.0.0.1:47100/v1", reason::OWN_ADDRESS),
            ("http://127.0.0.2:47100/v1", reason::OWN_ADDRESS),
            ("http://localhost:47100/v1", reason::OWN_ADDRESS),
            ("http://192.168.1.5:47101/v1", reason::OWN_ADDRESS),
            ("not a url", reason::NOT_A_URL),
            ("/v1/chat", reason::NOT_A_URL),
            ("", reason::NOT_A_URL),
        ];
        for (raw, why) in refused {
            assert_eq!(check_base_url(raw, &own()), Err(why), "{raw}");
        }
        let long = format!("https://example.com/{}", "a".repeat(2100));
        assert_eq!(check_base_url(&long, &own()), Err(reason::NOT_A_URL));
    }

    #[test]
    fn origins_are_scheme_host_and_port() {
        assert_eq!(
            origin("https://OpenRouter.ai/api/v1").as_deref(),
            Some("https://openrouter.ai:443")
        );
        assert_eq!(
            origin("http://127.0.0.1:11434/v1").as_deref(),
            Some("http://127.0.0.1:11434")
        );
        assert_eq!(
            origin("http://192.168.1.20/v1").as_deref(),
            Some("http://192.168.1.20:80")
        );
        assert_eq!(
            origin("http://[::1]:8000/v1").as_deref(),
            Some("http://[::1]:8000")
        );
        assert_eq!(origin("ftp://x/y"), None);
        // A path change keeps the origin; a port or scheme change does not.
        assert_eq!(origin("http://h:1/a"), origin("http://h:1/b"));
        assert_ne!(origin("http://h:1/a"), origin("http://h:2/a"));
        assert_ne!(origin("http://h/a"), origin("https://h/a"));
    }
}
