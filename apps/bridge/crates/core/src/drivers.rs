//! Which driver drives a printer. The only place that names driver crates
//! (ADR-0018); nothing here knows a brand's protocol, only which crate to
//! build for a `driver` name, and for the network drivers (ADR-0045) their
//! mDNS service type, default port and read-only identification.

use std::net::Ipv4Addr;
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use refab_driver::{PrinterDriver, TokioClock};
use refab_driver_marlin_usb::serial::{PortInfo, is_printer_board};
use refab_driver_marlin_usb::{MarlinConfig, MarlinDriver, SerialConfig, SerialTransport};
use refab_driver_moonraker::{
    ApiKey as MoonrakerKey, MoonrakerConfig, MoonrakerDriver, NetConfig, UserCaps, identify_at,
};
use refab_driver_octoprint::{ApiKey as OctoPrintKey, OctoPrintConfig, OctoPrintDriver};
use refab_protocol::commands::Connection;
use refab_protocol::events::{PrinterDiscovered, TransportKind};
use refab_protocol::{DriverName, PrinterId, Secret};

use crate::network::{self, IdentityGuard, NetFailure, code, mdns};
use crate::registry::PrinterConfig;

/// The default USB baud rate when `printer.add` names none.
pub const DEFAULT_BAUD: u32 = 115_200;

/// What a driver's read-only identification learned (no key sent).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identified {
    /// The printer said it needs an API key.
    pub needs_key: bool,
    /// Its stable identity, for a driver that reports one.
    pub identity: Option<String>,
    /// The name it reports (a host name), if any.
    pub name: Option<String>,
    /// The model it reports, if any.
    pub model: Option<String>,
}

/// A network service an mDNS answer named, before identification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceFound {
    /// The driver its service type belongs to.
    pub driver: DriverName,
    /// The mDNS instance name.
    pub instance: String,
    /// A private address of it (from the answer).
    pub host: String,
    /// Its port (SRV).
    pub port: u16,
}

/// Builds drivers. [`StandardDrivers`] in the bridge; tests wire simulators.
pub trait DriverFactory: Send + Sync + 'static {
    /// Whether this bridge has the driver `name`.
    fn supports(&self, name: &DriverName) -> bool;

    /// A driver for `printer` (not connected yet). `access_code` is the
    /// printer's stored secret, for drivers that need one.
    fn create(
        &self,
        printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String>;

    /// [`DriverFactory::create`], for a driver that also enforces the
    /// person's temperature caps itself (G-07, ADR-0050): the bridge core
    /// keeps `caps` current from every `config.sync`, and the Moonraker
    /// driver reads it at each check. Drivers that do not take it ignore it
    /// (the gate enforces the caps for every driver).
    fn create_with_caps(
        &self,
        printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
        caps: &UserCaps,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        let _ = caps;
        self.create(printer, config, access_code)
    }

    /// Printers this bridge can see now on USB (`discovery.scan`).
    fn discover(&self) -> Vec<PrinterDiscovered>;

    /// M2: the drivers that reach printers over the network, in the order
    /// a probe tries them. None by default.
    fn network_drivers(&self) -> Vec<DriverName> {
        Vec::new()
    }

    /// M2: a network driver's port when none is given.
    fn default_port(&self, driver: &DriverName, tls: bool) -> Option<u16> {
        let _ = (driver, tls);
        None
    }

    /// M2: identify the printer at `host:port` with `driver`'s read-only
    /// request, without a key. The address was checked
    /// ([`network::check_address`]); the transport checks it again.
    fn identify(
        &self,
        driver: &DriverName,
        host: &str,
        port: u16,
        tls: bool,
    ) -> BoxFuture<'static, Result<Identified, NetFailure>> {
        let _ = (driver, host, port, tls);
        async { Err(NetFailure::new(code::NOT_A_PRINTER, "no network drivers")) }.boxed()
    }

    /// M2: the network services one-shot mDNS finds on the PC's private
    /// interfaces (inside `networks`, IPv4 CIDRs, when set). Never a sweep.
    fn browse(&self, networks: &[String]) -> BoxFuture<'static, Vec<ServiceFound>> {
        let _ = networks;
        async { Vec::new() }.boxed()
    }
}

/// The drivers shipped: `marlin_usb`, and from M2 `moonraker` and
/// `octoprint` on the private local network.
#[derive(Clone, Copy, Debug, Default)]
pub struct StandardDrivers;

const MARLIN_USB: &str = "marlin_usb";
const MOONRAKER: &str = "moonraker";
const OCTOPRINT: &str = "octoprint";

/// mDNS service types and the driver each belongs to. `_http._tcp` is never
/// browsed: it would make the bridge probe every web server (ADR-0045).
pub const SERVICE_TYPES: &[(&str, &str)] = &[
    ("_moonraker._tcp.local", MOONRAKER),
    ("_octoprint._tcp.local", OCTOPRINT),
];

/// The network drivers' read-only detection requests, exactly as their
/// drivers name them (`printer-driver-interface.md`, "Detection"). The
/// gate's own list (`refab_gate::DETECTION_QUERIES`) holds the serial
/// queries; the bridge core lets these through under the same rule (idle,
/// no job) until the gate's list carries them.
pub fn is_network_query(line: &str) -> bool {
    refab_driver_moonraker::DETECTION_QUERIES.contains(&line)
}

/// A network driver's printer-query request (`printer.query`): the gate's
/// list (`refab_gate::PRINTER_QUERY_LINES`) holds the serial lines; the
/// bridge core lets these read-only requests through under the same rule
/// (idle or paused).
pub fn is_network_printer_query(line: &str) -> bool {
    refab_driver_moonraker::QUERY_REQUESTS.contains(&line)
}

/// Each identification request may take this long.
pub const IDENTIFY_TIMEOUT: Duration = Duration::from_secs(2);

fn tls_unsupported() -> NetFailure {
    NetFailure::new(
        code::UNREACHABLE,
        "this bridge reaches printers over http only; https is not supported yet",
    )
}

/// The refused addresses for the transports: Refab's own listeners.
fn net_config() -> NetConfig {
    NetConfig {
        refused_addresses: network::server_listeners(),
        ..NetConfig::default()
    }
}

fn octoprint_url(host: &str, port: u16) -> String {
    format!("http://{}", network::address(host, port))
}

/// The Moonraker driver, guarded by its stored identity when its discovery
/// key names one.
pub fn moonraker_driver(config: &PrinterConfig, driver: MoonrakerDriver) -> Box<dyn PrinterDriver> {
    match network::expected_identity(config.discovery_key.as_deref(), MOONRAKER) {
        Some(hash) => Box::new(IdentityGuard::new(driver, hash, |d: &MoonrakerDriver| {
            d.identity().map(str::to_owned)
        })),
        None => Box::new(driver),
    }
}

impl DriverFactory for StandardDrivers {
    fn supports(&self, name: &DriverName) -> bool {
        matches!(name.as_str(), MARLIN_USB | MOONRAKER | OCTOPRINT)
    }

    /// A driver whose caps are unknown until set: a Moonraker printer built
    /// this way refuses any heat (the bridge core uses `create_with_caps`).
    fn create(
        &self,
        printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        self.create_with_caps(printer, config, access_code, &UserCaps::new())
    }

    fn create_with_caps(
        &self,
        _printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
        caps: &UserCaps,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        match (config.driver.as_str(), &config.connection) {
            (MARLIN_USB, Connection::Usb { port, baud }) => {
                let transport =
                    SerialTransport::new(SerialConfig::new(port, baud.unwrap_or(DEFAULT_BAUD)));
                Ok(Box::new(MarlinDriver::new(
                    Box::new(transport),
                    TokioClock::shared(),
                    MarlinConfig::default(),
                )))
            }
            (MOONRAKER, Connection::Network { host, port, tls }) => {
                if *tls {
                    return Err(tls_unsupported().to_string());
                }
                let endpoint = network::check_address(
                    host,
                    port.unwrap_or(refab_driver_moonraker::DEFAULT_PORT),
                )
                .map_err(|e| e.to_string())?;
                let key = access_code.map(|c| MoonrakerKey::new(c.expose()));
                let driver = MoonrakerDriver::over_network_with(
                    endpoint,
                    key,
                    TokioClock::shared(),
                    MoonrakerConfig {
                        user_caps: Some(caps.clone()),
                        ..MoonrakerConfig::default()
                    },
                    net_config(),
                );
                Ok(moonraker_driver(config, driver))
            }
            (OCTOPRINT, Connection::Network { host, port, tls }) => {
                if *tls {
                    return Err(tls_unsupported().to_string());
                }
                let port = port.unwrap_or(80);
                network::check_address(host, port).map_err(|e| e.to_string())?;
                let key = OctoPrintKey::new(access_code.as_ref().map_or("", |c| c.expose()));
                let config = OctoPrintConfig {
                    refused_addresses: network::server_listeners(),
                    ..OctoPrintConfig::default()
                };
                OctoPrintDriver::for_address(
                    &octoprint_url(host, port),
                    key,
                    TokioClock::shared(),
                    config,
                )
                .map(|d| Box::new(d) as Box<dyn PrinterDriver>)
                .map_err(|e| e.to_string())
            }
            (MARLIN_USB, Connection::Network { .. }) => {
                Err("marlin_usb needs a USB connection".into())
            }
            (MOONRAKER | OCTOPRINT, Connection::Usb { .. }) => Err(format!(
                "{} needs a network connection",
                config.driver.as_str()
            )),
            (other, _) => Err(format!("no driver named {other}")),
        }
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        let ports = match refab_driver_marlin_usb::serial::list_ports() {
            Ok(ports) => ports,
            Err(e) => {
                tracing::warn!(error = %e, "cannot list serial ports");
                return Vec::new();
            }
        };
        ports.into_iter().filter_map(usb_report).collect()
    }

    fn network_drivers(&self) -> Vec<DriverName> {
        [MOONRAKER, OCTOPRINT]
            .iter()
            .filter_map(|d| DriverName::parse(d).ok())
            .collect()
    }

    fn default_port(&self, driver: &DriverName, tls: bool) -> Option<u16> {
        match driver.as_str() {
            MOONRAKER => Some(refab_driver_moonraker::DEFAULT_PORT),
            OCTOPRINT => Some(if tls { 443 } else { 80 }),
            _ => None,
        }
    }

    fn identify(
        &self,
        driver: &DriverName,
        host: &str,
        port: u16,
        tls: bool,
    ) -> BoxFuture<'static, Result<Identified, NetFailure>> {
        let driver = driver.as_str().to_owned();
        let host = host.to_owned();
        async move {
            if tls {
                return Err(tls_unsupported());
            }
            let endpoint = network::check_address(&host, port)?;
            match driver.as_str() {
                MOONRAKER => {
                    let found = identify_at(endpoint, TokioClock::shared(), net_config())
                        .await
                        .map_err(|e| NetFailure::new(network::failure_code(&e), e.to_string()))?;
                    Ok(Identified {
                        needs_key: found.needs_key,
                        identity: found.identity,
                        name: found.hostname,
                        model: None,
                    })
                }
                OCTOPRINT => {
                    let found = OctoPrintDriver::identify_address_with(
                        &octoprint_url(&host, port),
                        TokioClock::shared(),
                        IDENTIFY_TIMEOUT,
                        network::server_listeners(),
                    )
                    .await
                    .map_err(|e| NetFailure::new(network::failure_code(&e), e.to_string()))?;
                    Ok(Identified {
                        needs_key: found.needs_key,
                        identity: None,
                        name: None,
                        model: None,
                    })
                }
                other => Err(NetFailure::new(
                    code::NOT_A_PRINTER,
                    format!("{other} is not a network driver"),
                )),
            }
        }
        .boxed()
    }

    fn browse(&self, networks: &[String]) -> BoxFuture<'static, Vec<ServiceFound>> {
        let networks = networks.to_vec();
        async move {
            let interfaces: Vec<Ipv4Addr> = match if_addrs::get_if_addrs() {
                Ok(ifaces) => ifaces
                    .into_iter()
                    .map(|i| i.ip())
                    .filter(|ip| network::discovery_interface(*ip, &networks))
                    .filter_map(|ip| match ip {
                        std::net::IpAddr::V4(v4) => Some(v4),
                        std::net::IpAddr::V6(_) => None,
                    })
                    .collect(),
                Err(e) => {
                    tracing::warn!(error = %e, "cannot list the network interfaces");
                    Vec::new()
                }
            };
            let services: Vec<String> =
                SERVICE_TYPES.iter().map(|(s, _)| (*s).to_owned()).collect();
            let dest = std::net::SocketAddr::from((mdns::MDNS_GROUP_V4, mdns::MDNS_PORT));
            let scans = interfaces.into_iter().map(|ip| {
                let services = services.clone();
                async move {
                    let socket = mdns::ephemeral_socket(ip).ok()?;
                    mdns::one_shot(socket, dest, &services, mdns::SCAN_WINDOW)
                        .await
                        .ok()
                }
            });
            let found = futures::future::join_all(scans).await;
            services_found(found.into_iter().flatten().flatten())
        }
        .boxed()
    }
}

/// How a serial port is reported: USB ports only, each with the USB driver
/// (so `Add printer` lists it), and `printer_board` saying whether its USB
/// IDs are a known printer board or chip (only those are added by
/// themselves, W-09).
pub fn usb_report(p: PortInfo) -> Option<PrinterDiscovered> {
    let (vid, pid) = p.usb_ids?;
    Some(PrinterDiscovered {
        discovery_key: format!("usb:{}", p.name),
        transport: TransportKind::Usb,
        driver: DriverName::parse(MARLIN_USB).ok(),
        name: p.product,
        model: None,
        address: Some(p.name),
        source: None,
        needs_key: None,
        checked: None,
        printer_board: Some(is_printer_board(vid, pid)),
        command_id: None,
    })
}

/// The services mDNS answers named, one per instance, at a private
/// address, with the driver of their service type. Answers with no port or
/// no private address are dropped.
pub fn services_found(
    instances: impl IntoIterator<Item = mdns::ServiceInstance>,
) -> Vec<ServiceFound> {
    let mut out: Vec<ServiceFound> = Vec::new();
    for inst in instances {
        let Some(driver) = SERVICE_TYPES
            .iter()
            .find(|(s, _)| *s == inst.service)
            .and_then(|(_, d)| DriverName::parse(d).ok())
        else {
            continue;
        };
        let Some(port) = inst.port else { continue };
        let Some(ip) = inst
            .addrs
            .iter()
            .find(|ip| refab_driver::transport::address::check_printer_ip(**ip).is_ok())
        else {
            continue;
        };
        let found = ServiceFound {
            driver,
            instance: inst.instance.clone(),
            host: ip.to_string(),
            port,
        };
        if !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer() -> PrinterId {
        PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    fn port(name: &str, usb_ids: Option<(u16, u16)>) -> PortInfo {
        PortInfo {
            name: name.into(),
            usb_ids,
            product: None,
        }
    }

    /// W-09: a CH340 is marked a printer board; a phone's modem port is
    /// not, and keeps its driver so `Add printer` still lists it; a port
    /// with no USB IDs is not reported.
    #[test]
    fn usb_report_marks_printer_boards() {
        let ch340 = usb_report(port("COM3", Some((0x1a86, 0x7523))));
        let ch340 = ch340.expect("a CH340 is reported");
        assert_eq!(ch340.printer_board, Some(true));
        assert_eq!(
            ch340.driver.as_ref().map(DriverName::as_str),
            Some("marlin_usb")
        );
        assert_eq!(ch340.address.as_deref(), Some("COM3"));
        let phone = usb_report(port("COM4", Some((0x04e8, 0x6860))));
        let phone = phone.expect("a phone's port is still reported");
        assert_eq!(phone.printer_board, Some(false));
        assert_eq!(
            phone.driver.as_ref().map(DriverName::as_str),
            Some("marlin_usb")
        );
        assert_eq!(phone.discovery_key, "usb:COM4");
        assert!(usb_report(port("COM1", None)).is_none());
    }

    #[tokio::test]
    async fn standard_drivers_build_each_driver_on_its_connection() {
        let f = StandardDrivers;
        for d in ["marlin_usb", "moonraker", "octoprint"] {
            assert!(f.supports(&DriverName::parse(d).unwrap()), "{d}");
        }
        assert!(!f.supports(&DriverName::parse("bambu").unwrap()));
        let mut config = PrinterConfig {
            name: "Ender".into(),
            driver: DriverName::parse("marlin_usb").unwrap(),
            connection: Connection::Usb {
                port: "COM_DOES_NOT_EXIST".into(),
                baud: None,
            },
            discovery_key: None,
        };
        assert!(f.create(&printer(), &config, None).is_ok());
        config.connection = Connection::Network {
            host: "192.168.1.2".into(),
            port: None,
            tls: false,
        };
        assert!(f.create(&printer(), &config, None).is_err());
        config.driver = DriverName::parse("moonraker").unwrap();
        assert!(f.create(&printer(), &config, None).is_ok());
        config.driver = DriverName::parse("octoprint").unwrap();
        assert!(
            f.create(&printer(), &config, Some(Secret::new("K")))
                .is_ok()
        );
        // A public address never becomes a driver.
        config.connection = Connection::Network {
            host: "8.8.8.8".into(),
            port: None,
            tls: false,
        };
        assert!(f.create(&printer(), &config, None).is_err());
        config.driver = DriverName::parse("bambu").unwrap();
        assert!(f.create(&printer(), &config, None).is_err());
        // Listing ports never panics, with or without any.
        let _ = f.discover();
        assert_eq!(
            f.default_port(&DriverName::parse("moonraker").unwrap(), false),
            Some(7125)
        );
    }

    #[test]
    fn services_found_keeps_known_types_at_private_addresses() {
        let inst = |service: &str, ip: &str, port: Option<u16>| mdns::ServiceInstance {
            service: service.into(),
            instance: "x".into(),
            target: None,
            port,
            addrs: vec![ip.parse().unwrap()],
        };
        let found = services_found([
            inst("_moonraker._tcp.local", "192.168.1.5", Some(7125)),
            inst("_octoprint._tcp.local", "8.8.8.8", Some(80)),
            inst("_http._tcp.local", "192.168.1.6", Some(80)),
            inst("_octoprint._tcp.local", "192.168.1.7", None),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].driver.as_str(), "moonraker");
        assert_eq!(found[0].host, "192.168.1.5");
    }
}
