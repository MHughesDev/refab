//! Network printers on the private local network (ADR-0045; bridge-hub
//! protocol, "Network printers (M2)"). Brand-free: which drivers reach
//! printers over the network, and how each identifies one, is
//! [`crate::drivers`]'s.
//!
//! - [`check_address`]: the address rule before an address is handed to a
//!   driver, through `refab-driver`'s one address function
//!   ([`check_printer_ip`]), plus Refab's own listeners. A name is checked
//!   again by the transports on every connection (own lookup, every address
//!   checked, no second lookup).
//! - [`set_server_listeners`]: the addresses of Refab's own server, which
//!   are never a printer (the tray hands over the local-network listener).
//! - [`discovery_key`]: `net:<driver>:<sha256 of the identity>` for a
//!   printer that reports one, else `net:<driver>:<host>:<port>`.
//! - [`failure_code`]: a driver error as the code the bridge reports.
//! - [`IdentityGuard`]: a driver whose stored identity must match.
//! - [`mdns`]: one-shot mDNS from an ephemeral port.
//! - [`ConnectionChanges`]: when each printer's connection last changed.

mod changes;
mod guard;
pub mod mdns;

use std::net::{IpAddr, SocketAddr};
use std::sync::RwLock;

use refab_driver::transport::address::check_printer_ip;
use refab_driver::transport::net::Endpoint;
use refab_driver::{DriverError, TransportError};
use sha2::{Digest, Sha256};

pub use changes::ConnectionChanges;
pub use guard::IdentityGuard;

/// Codes a network refusal or failure is reported with (`result` codes,
/// and the printer's `error` state for those that stop a connection).
pub mod code {
    /// An address outside the private ranges, or Refab's own listener.
    pub const ADDRESS_NOT_ALLOWED: &str = "address_not_allowed";
    /// The printer answered with a redirect (never followed).
    pub const REDIRECT: &str = "redirect";
    /// Nothing answered.
    pub const UNREACHABLE: &str = "unreachable";
    /// No answer in time.
    pub const TIMEOUT: &str = "timeout";
    /// The printer needs an API key and none was given.
    pub const KEY_REQUIRED: &str = "key_required";
    /// The API key was refused.
    pub const KEY_REFUSED: &str = "key_refused";
    /// Another printer answers at the address.
    pub const DIFFERENT_PRINTER: &str = "different_printer";
    /// No driver recognised the answer.
    pub const NOT_A_PRINTER: &str = "not_a_printer";
}

/// A network refusal or failure, with its code. The message never holds a
/// key: drivers' errors never do, and nothing here adds one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetFailure {
    /// One of [`code`].
    pub code: &'static str,
    /// For the person.
    pub message: String,
}

impl NetFailure {
    /// A failure with `code`.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        NetFailure {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for NetFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

static SERVER_LISTENERS: RwLock<Vec<SocketAddr>> = RwLock::new(Vec::new());

/// The addresses and ports of Refab's own server listeners (the local
/// network listener; loopback is refused anyway). Never a printer.
pub fn set_server_listeners(addrs: Vec<SocketAddr>) {
    *SERVER_LISTENERS.write().unwrap_or_else(|e| e.into_inner()) = addrs;
}

/// What [`set_server_listeners`] set.
pub fn server_listeners() -> Vec<SocketAddr> {
    SERVER_LISTENERS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// An IPv4-mapped IPv6 address as its IPv4 address.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// Checks a printer address before it goes to a driver: the shape (an IP
/// address or a name, a port), an IP address against the private ranges
/// ([`check_printer_ip`]) and Refab's own listeners. A name passes here
/// and is checked by the transport at every connection, on every address
/// it resolves to. Returns the endpoint to connect to.
pub fn check_address(host: &str, port: u16) -> Result<Endpoint, NetFailure> {
    let endpoint = Endpoint::new(host, port).map_err(|_| {
        NetFailure::new(
            code::ADDRESS_NOT_ALLOWED,
            "not a printer address: an IP address or a local name, and a port",
        )
    })?;
    if let Ok(ip) = endpoint.host().parse::<IpAddr>() {
        let ip = canonical(ip);
        check_printer_ip(ip).map_err(|why| {
            NetFailure::new(
                code::ADDRESS_NOT_ALLOWED,
                format!(
                    "{endpoint} is {why}; printers are reached only on the private local network"
                ),
            )
        })?;
        if server_listeners()
            .iter()
            .any(|l| canonical(l.ip()) == ip && l.port() == port)
        {
            return Err(NetFailure::new(
                code::ADDRESS_NOT_ALLOWED,
                format!("{endpoint} is Refab's own server, not a printer"),
            ));
        }
    }
    Ok(endpoint)
}

/// The discovery key of a network printer: built from the identity it
/// reports when it reports one (so the key follows it to a new address),
/// else from its driver, host (lower case) and port.
pub fn discovery_key(driver: &str, identity: Option<&str>, host: &str, port: u16) -> String {
    match identity {
        Some(id) => format!("net:{driver}:{}", identity_hash(id)),
        None => {
            let host = host.trim_start_matches('[').trim_end_matches(']');
            let host = host.to_ascii_lowercase();
            if host.contains(':') {
                format!("net:{driver}:[{host}]:{port}")
            } else {
                format!("net:{driver}:{host}:{port}")
            }
        }
    }
}

/// SHA-256 (hex) of an identity, as it appears in a discovery key.
pub fn identity_hash(identity: &str) -> String {
    let digest = Sha256::digest(identity.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The identity hash a discovery key of `driver` names, if it is built
/// from an identity.
pub fn expected_identity(discovery_key: Option<&str>, driver: &str) -> Option<String> {
    let rest = discovery_key?.strip_prefix("net:")?.strip_prefix(driver)?;
    let hash = rest.strip_prefix(':')?;
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_owned())
}

/// `host:port`, IPv6 in brackets.
pub fn address(host: &str, port: u16) -> String {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The code of a network driver error.
pub fn failure_code(e: &DriverError) -> &'static str {
    match e {
        DriverError::Printer { code: c, .. } => match c.as_str() {
            code::ADDRESS_NOT_ALLOWED => code::ADDRESS_NOT_ALLOWED,
            code::REDIRECT => code::REDIRECT,
            code::KEY_REQUIRED => code::KEY_REQUIRED,
            code::KEY_REFUSED => code::KEY_REFUSED,
            code::DIFFERENT_PRINTER => code::DIFFERENT_PRINTER,
            code::NOT_A_PRINTER => code::NOT_A_PRINTER,
            _ => code::UNREACHABLE,
        },
        DriverError::Timeout(_) => code::TIMEOUT,
        DriverError::Transport(TransportError::Unavailable(m))
            if m.contains("refused to connect") =>
        {
            code::ADDRESS_NOT_ALLOWED
        }
        DriverError::Transport(TransportError::Protocol(m)) if m.starts_with(code::REDIRECT) => {
            code::REDIRECT
        }
        DriverError::Protocol(_) => code::NOT_A_PRINTER,
        _ => code::UNREACHABLE,
    }
}

/// Codes that stop a network printer's connection: shown as its `error`
/// state, and every command but a stop-direction one is refused.
pub fn is_connection_refusal(code: &str) -> bool {
    matches!(
        code,
        code::ADDRESS_NOT_ALLOWED
            | code::REDIRECT
            | code::KEY_REQUIRED
            | code::KEY_REFUSED
            | code::DIFFERENT_PRINTER
    )
}

/// Whether `ip` is a private address of this PC that discovery may use,
/// inside `networks` (IPv4 CIDRs) when any are set.
pub fn discovery_interface(ip: IpAddr, networks: &[String]) -> bool {
    let IpAddr::V4(v4) = ip else { return false };
    if check_printer_ip(ip).is_err() {
        return false;
    }
    if networks.is_empty() {
        return true;
    }
    networks.iter().any(|n| {
        let Some((base, bits)) = n.split_once('/') else {
            return false;
        };
        let (Ok(base), Ok(bits)) = (base.parse::<std::net::Ipv4Addr>(), bits.parse::<u32>()) else {
            return false;
        };
        if bits > 32 {
            return false;
        }
        let mask = if bits == 0 {
            0
        } else {
            u32::MAX << (32 - bits)
        };
        u32::from(base) & mask == u32::from(v4) & mask
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_address_refused_unless_private() {
        for ok in [
            "192.168.1.50",
            "10.0.0.7",
            "172.16.4.4",
            "fd12::50",
            "[fd12::50]",
            "voron.local",
            "octopi",
        ] {
            assert!(check_address(ok, 7125).is_ok(), "{ok}");
        }
        for bad in [
            "8.8.8.8",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.251",
            "0.0.0.0",
            "::ffff:8.8.8.8",
            "fe80::1",
            "255.255.255.255",
            "::1",
            "http://192.168.1.5",
            "192.168.1.5/x",
            "user@192.168.1.5",
        ] {
            let err = check_address(bad, 7125).unwrap_err();
            assert_eq!(err.code, code::ADDRESS_NOT_ALLOWED, "{bad}");
        }
        // Refab's own local-network listener is never a printer.
        set_server_listeners(vec!["192.168.1.20:47101".parse().unwrap()]);
        assert!(check_address("192.168.1.20", 47101).is_err());
        assert!(check_address("::ffff:192.168.1.20", 47101).is_err());
        assert!(check_address("192.168.1.20", 7125).is_ok());
        set_server_listeners(Vec::new());
    }

    #[test]
    fn discovery_keys_follow_the_identity() {
        let a = discovery_key("moonraker", Some("cpu:1"), "192.168.1.5", 7125);
        let b = discovery_key("moonraker", Some("cpu:1"), "192.168.1.9", 7125);
        assert_eq!(a, b);
        assert_eq!(
            expected_identity(Some(&a), "moonraker"),
            Some(identity_hash("cpu:1"))
        );
        assert_eq!(
            discovery_key("octoprint", None, "OctoPi.local", 80),
            "net:octoprint:octopi.local:80"
        );
        assert_eq!(
            discovery_key("octoprint", None, "fd00::5", 80),
            "net:octoprint:[fd00::5]:80"
        );
        assert_eq!(
            expected_identity(Some("net:octoprint:octopi.local:80"), "octoprint"),
            None
        );
        assert_eq!(expected_identity(Some(&a), "octoprint"), None);
    }

    #[test]
    fn failure_codes() {
        let refused = DriverError::Transport(TransportError::Unavailable(
            "refused to connect to 8.8.8.8:80: a public address".into(),
        ));
        assert_eq!(failure_code(&refused), code::ADDRESS_NOT_ALLOWED);
        let down = DriverError::Transport(TransportError::Unavailable("cannot connect".into()));
        assert_eq!(failure_code(&down), code::UNREACHABLE);
        assert_eq!(
            failure_code(&DriverError::Timeout("x".into())),
            code::TIMEOUT
        );
        let key = DriverError::Printer {
            code: "key_refused".into(),
            message: "401".into(),
        };
        assert_eq!(failure_code(&key), code::KEY_REFUSED);
    }

    #[test]
    fn discovery_interfaces_are_private_and_in_networks() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(discovery_interface(ip("192.168.1.20"), &[]));
        assert!(!discovery_interface(ip("8.8.8.8"), &[]));
        assert!(!discovery_interface(ip("127.0.0.1"), &[]));
        assert!(!discovery_interface(ip("fd00::1"), &[]), "IPv4 mDNS only");
        let nets = vec!["10.0.0.0/8".to_owned()];
        assert!(discovery_interface(ip("10.1.2.3"), &nets));
        assert!(!discovery_interface(ip("192.168.1.20"), &nets));
    }
}
