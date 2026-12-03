//! Which driver drives a printer. The only place that names driver crates
//! (ADR-0018); nothing here knows a brand's protocol, only which crate to
//! build for a `driver` name.

use refab_driver::{PrinterDriver, TokioClock};
use refab_driver_marlin_usb::{MarlinConfig, MarlinDriver, SerialConfig, SerialTransport};
use refab_protocol::commands::Connection;
use refab_protocol::events::{PrinterDiscovered, TransportKind};
use refab_protocol::{DriverName, PrinterId, Secret};

use crate::registry::PrinterConfig;

/// The default USB baud rate when `printer.add` names none.
pub const DEFAULT_BAUD: u32 = 115_200;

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

    /// Printers this bridge can see now (`discovery.scan`).
    fn discover(&self) -> Vec<PrinterDiscovered>;
}

/// The drivers shipped in v1: `marlin_usb`.
#[derive(Clone, Copy, Debug, Default)]
pub struct StandardDrivers;

const MARLIN_USB: &str = "marlin_usb";

impl DriverFactory for StandardDrivers {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == MARLIN_USB
    }

    fn create(
        &self,
        _printer: &PrinterId,
        config: &PrinterConfig,
        _access_code: Option<Secret>,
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
            (MARLIN_USB, Connection::Network { .. }) => {
                Err("marlin_usb needs a USB connection".into())
            }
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
        ports
            .into_iter()
            .filter(|p| p.usb_ids.is_some())
            .map(|p| PrinterDiscovered {
                discovery_key: format!("usb:{}", p.name),
                transport: TransportKind::Usb,
                driver: DriverName::parse(MARLIN_USB).ok(),
                name: p.product,
                model: None,
                address: Some(p.name),
                source: None,
                needs_key: None,
                checked: None,
                command_id: None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer() -> PrinterId {
        PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    #[test]
    fn standard_drivers_build_marlin_usb_only() {
        let f = StandardDrivers;
        assert!(f.supports(&DriverName::parse("marlin_usb").unwrap()));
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
        config.driver = DriverName::parse("bambu").unwrap();
        assert!(f.create(&printer(), &config, None).is_err());
        // Listing ports never panics, with or without any.
        let _ = f.discover();
    }
}
