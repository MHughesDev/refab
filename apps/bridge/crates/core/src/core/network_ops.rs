//! The bridge core's part of network printers (ADR-0045; bridge-hub
//! protocol, "Network printers (M2)"): the network half of
//! `discovery.scan`, `discovery.probe`, and the check before a network
//! printer is added or its key or connection changes.
//!
//! Every address goes through [`network::check_address`] before a driver
//! sees it, and the transports check it again at every connection. Only
//! the drivers' read-only identification is ever sent to a found or typed
//! address, and only to services mDNS answered for or the one address a
//! person typed: there is no sweep. A key is stored with DPAPI before the
//! check and deleted when the check fails; it is never logged, reported or
//! put in a `result`.

use std::time::Duration;

use futures::StreamExt;
use refab_protocol::commands::{Connection, DiscoveryProbe, PrinterAdd, PrinterUpdate};
use refab_protocol::events::{DiscoverySource, PrinterDiscovered, TransportKind};
use refab_protocol::{BridgeBody, DriverName, MessageId, Outcome, PrinterId, Secret};

use super::BridgeCore;
use crate::drivers::{IDENTIFY_TIMEOUT, Identified, ServiceFound};
use crate::network::{self, NetFailure, code};
use crate::registry::PrinterConfig;

/// How long mDNS may take before identification starts.
const BROWSE_TIMEOUT: Duration = Duration::from_millis(3000);
/// Services identified at once during a scan.
const IDENTIFY_AT_ONCE: usize = 8;
/// Each driver tried by a probe may take this long.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// The add check (connect with the key, the identity) may take this long;
/// the server waits 10 s for its result.
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);

fn error(failure: &NetFailure) -> Outcome {
    Outcome::Error {
        code: failure.code.into(),
        message: failure.message.clone(),
    }
}

/// A found printer as reported.
fn report(
    driver: &DriverName,
    host: &str,
    port: u16,
    source: DiscoverySource,
    found: Option<&Identified>,
    fallback_name: Option<String>,
    command_id: Option<MessageId>,
) -> PrinterDiscovered {
    let identity = found.and_then(|f| f.identity.as_deref());
    PrinterDiscovered {
        discovery_key: network::discovery_key(driver.as_str(), identity, host, port),
        transport: TransportKind::Network,
        driver: Some(driver.clone()),
        name: found.and_then(|f| f.name.clone()).or(fallback_name),
        model: found.and_then(|f| f.model.clone()),
        address: Some(network::address(host, port)),
        source: Some(source),
        needs_key: Some(found.is_some_and(|f| f.needs_key)),
        checked: Some(found.is_some()),
        printer_board: None,
        command_id,
    }
}

/// Which failure a probe reports when no driver recognised the address:
/// something that answered beats a timeout, which beats nothing at all.
fn rank(code: &str) -> u8 {
    match code {
        code::NOT_A_PRINTER => 3,
        code::TIMEOUT => 2,
        _ => 1,
    }
}

impl BridgeCore {
    /// The bridge settings' discovery switch and networks (on, every
    /// private network, until a `config.sync` says otherwise).
    fn discovery_settings(&self) -> (bool, Vec<String>) {
        self.inner
            .bridge
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or((true, Vec::new()), |b| {
                (b.discovery.enabled, b.discovery.networks.clone())
            })
    }

    /// `discovery.scan`: the USB ports, then (when discovery is on) the
    /// services one-shot mDNS finds, each identified with its driver's
    /// read-only request, at most 8 at once, 2 s each. The `result` follows
    /// the last report. All of it runs on a task of its own, after the
    /// gate's lock is released (G-07: listing the ports never holds up a
    /// stop).
    pub(super) fn scan(&self, command_id: MessageId) {
        let core = self.clone();
        tokio::spawn(async move {
            let usb = crate::blocking::blocking(|| core.inner.drivers.discover());
            for found in usb {
                core.send(None, BridgeBody::PrinterDiscovered(found));
            }
            let (enabled, networks) = core.discovery_settings();
            if !enabled || core.inner.drivers.network_drivers().is_empty() {
                core.result(None, command_id, Outcome::Ok);
                return;
            }
            let services =
                tokio::time::timeout(BROWSE_TIMEOUT, core.inner.drivers.browse(&networks))
                    .await
                    .unwrap_or_default();
            let reports: Vec<Option<PrinterDiscovered>> = futures::stream::iter(services)
                .map(|s| core.identify_service(s))
                .buffer_unordered(IDENTIFY_AT_ONCE)
                .collect()
                .await;
            for r in reports.into_iter().flatten() {
                core.send(None, BridgeBody::PrinterDiscovered(r));
            }
            core.result(None, command_id, Outcome::Ok);
        });
    }

    /// One service mDNS found: identified, or reported unchecked when it
    /// did not answer in time. Not reported when it is not a printer or its
    /// address is refused.
    async fn identify_service(&self, s: ServiceFound) -> Option<PrinterDiscovered> {
        if network::check_address(&s.host, s.port).is_err() {
            return None;
        }
        let identified = tokio::time::timeout(
            IDENTIFY_TIMEOUT,
            self.inner
                .drivers
                .identify(&s.driver, &s.host, s.port, false),
        )
        .await;
        let name = Some(s.instance.clone());
        match identified {
            Ok(Ok(found)) => Some(report(
                &s.driver,
                &s.host,
                s.port,
                DiscoverySource::Mdns,
                Some(&found),
                name,
                None,
            )),
            Ok(Err(f)) if f.code == code::NOT_A_PRINTER || f.code == code::ADDRESS_NOT_ALLOWED => {
                tracing::debug!(service = %s.instance, code = f.code, "mDNS service not reported");
                None
            }
            _ => Some(report(
                &s.driver,
                &s.host,
                s.port,
                DiscoverySource::Mdns,
                None,
                name,
                None,
            )),
        }
    }

    /// `discovery.probe`: the one address a person typed, with each
    /// driver's read-only identification and nothing else.
    pub(super) fn probe(&self, command_id: MessageId, probe: DiscoveryProbe) {
        let core = self.clone();
        tokio::spawn(async move {
            let outcome = core.probe_now(&command_id, &probe).await;
            core.result(None, command_id, outcome);
        });
    }

    async fn probe_now(&self, command_id: &MessageId, probe: &DiscoveryProbe) -> Outcome {
        let available = self.inner.drivers.network_drivers();
        let drivers: Vec<DriverName> = match &probe.driver {
            Some(d) if available.contains(d) => vec![d.clone()],
            Some(d) => {
                return error(&NetFailure::new(
                    code::NOT_A_PRINTER,
                    format!("{} is not a network driver of this bridge", d.as_str()),
                ));
            }
            None => available,
        };
        let mut last = NetFailure::new(code::NOT_A_PRINTER, "no driver recognised the answer");
        let mut last_rank = 0;
        for driver in drivers {
            let Some(port) = probe
                .port
                .or_else(|| self.inner.drivers.default_port(&driver, probe.tls))
            else {
                continue;
            };
            if let Err(refused) = network::check_address(&probe.host, port) {
                tracing::info!(code = refused.code, "probe refused: address not allowed");
                return error(&refused);
            }
            let identified = tokio::time::timeout(
                PROBE_TIMEOUT,
                self.inner
                    .drivers
                    .identify(&driver, &probe.host, port, probe.tls),
            )
            .await;
            let failure = match identified {
                Ok(Ok(found)) => {
                    tracing::info!(driver = driver.as_str(), "probe: printer identified");
                    self.send(
                        None,
                        BridgeBody::PrinterDiscovered(report(
                            &driver,
                            &probe.host,
                            port,
                            DiscoverySource::Typed,
                            Some(&found),
                            None,
                            Some(command_id.clone()),
                        )),
                    );
                    return Outcome::Ok;
                }
                Ok(Err(f)) => f,
                Err(_) => NetFailure::new(code::TIMEOUT, "the address did not answer in time"),
            };
            if failure.code == code::ADDRESS_NOT_ALLOWED || failure.code == code::REDIRECT {
                return error(&failure);
            }
            if rank(failure.code) >= last_rank {
                last_rank = rank(failure.code);
                last = failure;
            }
        }
        error(&last)
    }

    /// Connects to the printer `config` describes with `key`, checks the
    /// key is accepted and (for a printer known by its identity) that it is
    /// the one in the discovery key, then disconnects.
    async fn check_printer(
        &self,
        printer: &PrinterId,
        config: &PrinterConfig,
        key: Option<Secret>,
    ) -> Result<(), NetFailure> {
        if let Connection::Network { host, port, tls } = &config.connection {
            if *tls {
                return Err(NetFailure::new(
                    code::UNREACHABLE,
                    "this bridge reaches printers over http only; https is not supported yet",
                ));
            }
            let port = port
                .or_else(|| self.inner.drivers.default_port(&config.driver, *tls))
                .unwrap_or(80);
            network::check_address(host, port)?;
        }
        let mut driver = self
            .inner
            .drivers
            .create(printer, config, key)
            .map_err(|e| {
                if e.contains(code::ADDRESS_NOT_ALLOWED) {
                    NetFailure::new(code::ADDRESS_NOT_ALLOWED, e)
                } else {
                    NetFailure::new(code::UNREACHABLE, e)
                }
            })?;
        let connected = tokio::time::timeout(CHECK_TIMEOUT, driver.connect()).await;
        let _ = driver.disconnect().await;
        match connected {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(NetFailure::new(network::failure_code(&e), e.to_string())),
            Err(_) => Err(NetFailure::new(
                code::TIMEOUT,
                "the printer did not answer in time",
            )),
        }
    }

    /// `printer.add` of a network printer: store the key, check the printer,
    /// and only then keep it; otherwise forget it and delete the key.
    pub(super) fn add_network(&self, command_id: MessageId, printer: PrinterId, add: PrinterAdd) {
        let config = PrinterConfig {
            name: add.name,
            driver: add.driver,
            connection: add.connection,
            discovery_key: add.discovery_key,
        };
        let key = add.access_code;
        let core = self.clone();
        tokio::spawn(async move {
            if let Some(k) = &key
                && let Err(e) = core.inner.codes.set(&printer, k)
            {
                core.result(
                    Some(printer),
                    command_id,
                    Outcome::Error {
                        code: "printer_config".into(),
                        message: format!("the key could not be stored: {e}"),
                    },
                );
                return;
            }
            match core.check_printer(&printer, &config, key).await {
                Ok(()) => {
                    tracing::info!(printer = %printer, "network printer checked; added");
                    let outcome = match core.reinstall(&printer, &config).await {
                        Ok(()) => Outcome::Ok,
                        Err(message) => Outcome::Error {
                            code: "printer_config".into(),
                            message,
                        },
                    };
                    core.result(Some(printer), command_id, outcome);
                }
                Err(failure) => {
                    tracing::info!(printer = %printer, code = failure.code, "network printer check failed; nothing kept");
                    if let Err(e) = core.inner.codes.remove(&printer) {
                        tracing::warn!(printer = %printer, error = %e, "cannot delete the key");
                    }
                    core.result(Some(printer), command_id, error(&failure));
                }
            }
        });
    }

    /// `printer.update` of a network printer's key or connection. A new key
    /// is kept (the person typed it) and the driver rebuilt with it; the
    /// result says whether the printer accepts it. A new connection is used
    /// only if the printer there passes the same check as an add.
    pub(super) fn update_network(
        &self,
        command_id: MessageId,
        printer: PrinterId,
        update: PrinterUpdate,
        mut config: PrinterConfig,
    ) {
        let core = self.clone();
        tokio::spawn(async move {
            if let Some(k) = &update.access_code
                && let Err(e) = core.inner.codes.set(&printer, k)
            {
                core.result(
                    Some(printer),
                    command_id,
                    Outcome::Error {
                        code: "printer_config".into(),
                        message: format!("the key could not be stored: {e}"),
                    },
                );
                return;
            }
            let key = match core.inner.codes.get(&printer) {
                Ok(k) => k,
                Err(e) => {
                    core.result(
                        Some(printer),
                        command_id,
                        Outcome::Error {
                            code: "printer_config".into(),
                            message: e.to_string(),
                        },
                    );
                    return;
                }
            };
            if let Some(name) = update.name {
                config.name = name;
            }
            let moved = update.connection.is_some();
            if let Some(connection) = update.connection {
                config.connection = connection;
            }
            let checked = core.check_printer(&printer, &config, key).await;
            if moved && let Err(failure) = &checked {
                // The old connection stays.
                tracing::info!(printer = %printer, code = failure.code, "new connection refused; the old one stays");
                core.result(Some(printer), command_id, error(failure));
                return;
            }
            if moved {
                core.inner.changes.record(&printer, core.inner.time.now());
            }
            // Here the connection is unchanged or the new one passed: the
            // driver is rebuilt with the stored key either way.
            if let Err(message) = core.reinstall(&printer, &config).await {
                core.result(
                    Some(printer),
                    command_id,
                    Outcome::Error {
                        code: "printer_config".into(),
                        message,
                    },
                );
                return;
            }
            let outcome = match checked {
                Ok(()) => Outcome::Ok,
                Err(failure) => error(&failure),
            };
            core.result(Some(printer), command_id, outcome);
        });
    }
}
