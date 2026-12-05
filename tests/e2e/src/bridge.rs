//! The bridge, as the tray hosts it (`apps/bridge/src-tauri/src/host.rs`):
//! the real bridge core with its gate, job cache and printer tasks, the real
//! link to the server over loopback, and the real `marlin_usb` driver, whose
//! serial port is the fake Marlin device instead of a COM port.
//!
//! Stores that are DPAPI files on Windows (the device key, access codes) are
//! in-memory stores kept across a bridge restart, so a restart finds them
//! as the PC's files would be found. Everything else (the dedupe store, the
//! printer registry, local settings, the job cache) is the core's own files
//! in its data folder.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use refab_bridge_core::drivers::{Identified, ServiceFound};
use refab_bridge_core::link::cloud::ApiBase;
use refab_bridge_core::link::{
    Clock, Cloud, DeviceKeyStore, Link, LinkConfig, LinkExit, LinkHandle, LinkStatus,
    MemoryKeyStore, SystemWallClock,
};
use refab_bridge_core::network::{NetFailure, code};
use refab_bridge_core::protocol::commands::Connection;
use refab_bridge_core::protocol::events::{Hello, PrinterDiscovered, PrinterState};
use refab_bridge_core::protocol::{
    DeviceId, DriverName, PairingCode, PrinterId, Secret, TokenKeySet,
};
use refab_bridge_core::registry::PrinterConfig;
use refab_bridge_core::secrets::MemoryAccessCodeStore;
use refab_bridge_core::{
    BridgeCore, CoreConfig, CoreDeps, DeferredSink, DriverFactory, HttpDownloader,
};
use refab_driver::PrinterDriver;
use refab_driver_marlin_usb::MarlinConfig;
use refab_driver_marlin_usb::sim::{self, FakeMarlinConfig, FakeMarlinHandle};
use tokio::task::JoinHandle;

use crate::net::NetPrinter;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `marlin_usb` printers on fake Marlin devices: each time the core builds
/// a driver (a printer added, a bridge restart) a new device is wired to it;
/// the newest per printer is kept for the test to script and read.
///
/// From M2 (M2-07) also `moonraker` and `octoprint` printers on the fakes
/// in [`crate::net`], each at the private address a test put it at.
pub struct SimDrivers {
    pub device: FakeMarlinConfig,
    devices: Mutex<BTreeMap<PrinterId, Vec<FakeMarlinHandle>>>,
    network: Mutex<BTreeMap<(String, u16), NetPrinter>>,
}

impl SimDrivers {
    pub fn new(device: FakeMarlinConfig) -> SimDrivers {
        SimDrivers {
            device,
            devices: Mutex::default(),
            network: Mutex::default(),
        }
    }

    /// Put a network printer at `host:port` on the "home network".
    pub fn put_network(&self, host: &str, port: u16, printer: NetPrinter) {
        lock(&self.network).insert((host.to_owned(), port), printer);
    }

    fn network_at(&self, host: &str, port: u16) -> Option<NetPrinter> {
        lock(&self.network).get(&(host.to_owned(), port)).cloned()
    }

    /// The printer's newest device.
    pub fn device(&self, printer: &PrinterId) -> FakeMarlinHandle {
        lock(&self.devices)[printer]
            .last()
            .expect("a device")
            .clone()
    }

    /// Every device the printer has had, oldest first.
    pub fn devices(&self, printer: &PrinterId) -> Vec<FakeMarlinHandle> {
        lock(&self.devices)
            .get(printer)
            .cloned()
            .unwrap_or_default()
    }
}

impl DriverFactory for SimDrivers {
    fn supports(&self, name: &DriverName) -> bool {
        matches!(name.as_str(), "marlin_usb" | "moonraker" | "octoprint")
    }

    fn create(
        &self,
        printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        if let Connection::Network { host, port, tls } = &config.connection {
            // The bridge core checked the address before asking; the fake
            // is found by it.
            if *tls {
                return Err("unreachable: https is not supported yet".into());
            }
            let port = port
                .or_else(|| self.default_port(&config.driver, false))
                .unwrap_or(80);
            return match self.network_at(host, port) {
                Some(p) => p.create(config, access_code),
                None => Err(format!("unreachable: nothing answers at {host}:{port}")),
            };
        }
        let sim::Wired { driver, device } = sim::wire(self.device.clone(), MarlinConfig::default());
        lock(&self.devices)
            .entry(printer.clone())
            .or_default()
            .push(device);
        Ok(Box::new(driver))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }

    fn network_drivers(&self) -> Vec<DriverName> {
        ["moonraker", "octoprint"]
            .iter()
            .filter_map(|d| DriverName::parse(d).ok())
            .collect()
    }

    fn default_port(&self, driver: &DriverName, tls: bool) -> Option<u16> {
        match (driver.as_str(), tls) {
            ("moonraker", _) => Some(refab_driver_moonraker::DEFAULT_PORT),
            ("octoprint", false) => Some(80),
            ("octoprint", true) => Some(443),
            _ => None,
        }
    }

    fn identify(
        &self,
        driver: &DriverName,
        host: &str,
        port: u16,
        _tls: bool,
    ) -> BoxFuture<'static, Result<Identified, NetFailure>> {
        let found = self.network_at(host, port);
        let driver = driver.as_str().to_owned();
        async move {
            match found {
                Some(p) => p.identify(&driver).await,
                None => Err(NetFailure::new(
                    code::UNREACHABLE,
                    "nothing answers at this address",
                )),
            }
        }
        .boxed()
    }

    /// The one-shot mDNS scan: every fake printer advertises itself.
    fn browse(&self, _networks: &[String]) -> BoxFuture<'static, Vec<ServiceFound>> {
        let found: Vec<ServiceFound> = lock(&self.network)
            .iter()
            .filter_map(|((host, port), p)| {
                Some(ServiceFound {
                    driver: DriverName::parse(p.driver_name()).ok()?,
                    instance: format!("{} on {host}", p.driver_name()),
                    host: host.clone(),
                    port: *port,
                })
            })
            .collect();
        async move { found }.boxed()
    }
}

/// The link's timings in these tests: the spec's backoff and heartbeat
/// shortened so a reconnect takes about a second, and the first `pong`
/// (which makes the clock offset known) comes a second after connecting.
pub fn link_config() -> LinkConfig {
    let mut config = LinkConfig::new(Hello {
        bridge_version: "0.0.0-e2e".into(),
        os: std::env::consts::OS.into(),
        capabilities: vec!["usb".into()],
    });
    config.backoff_min = Duration::from_millis(200);
    config.backoff_max = Duration::from_millis(800);
    config.ping_interval = Duration::from_millis(500);
    config.silence_timeout = Duration::from_secs(5);
    config
}

/// The bridge.
pub struct Bridge {
    pub dir: PathBuf,
    identity: Arc<MemoryKeyStore>,
    codes: Arc<MemoryAccessCodeStore>,
    pub drivers: Arc<SimDrivers>,
    pub clock: Clock,
    pub core: BridgeCore,
    sink: Arc<DeferredSink>,
    api: SocketAddr,
    link: Option<(LinkHandle, JoinHandle<LinkExit>)>,
}

fn start_core(
    dir: &PathBuf,
    identity: &Arc<MemoryKeyStore>,
    codes: &Arc<MemoryAccessCodeStore>,
    drivers: &Arc<SimDrivers>,
    clock: &Clock,
) -> (BridgeCore, Arc<DeferredSink>) {
    let sink = Arc::new(DeferredSink::new());
    let core = BridgeCore::start(
        CoreConfig::new(dir),
        CoreDeps {
            identity: identity.clone(),
            access_codes: codes.clone(),
            time: Arc::new(clock.clone()),
            sink: sink.clone(),
            drivers: drivers.clone(),
            downloader: Arc::new(HttpDownloader::new().expect("downloader")),
            power: refab_bridge_core::keep_awake::platform_power(),
        },
    )
    .expect("the bridge core starts");
    (core, sink)
}

impl Bridge {
    /// Start the core on `dir` (not paired, not connected). `api` is where
    /// the bridge reaches the server (the proxy).
    pub fn start(dir: PathBuf, api: SocketAddr, device: FakeMarlinConfig) -> Bridge {
        let identity = Arc::new(MemoryKeyStore::new());
        let codes = Arc::new(MemoryAccessCodeStore::new());
        let drivers = Arc::new(SimDrivers::new(device));
        let clock = Clock::new(Arc::new(SystemWallClock));
        let (core, sink) = start_core(&dir, &identity, &codes, &drivers, &clock);
        Bridge {
            dir,
            identity,
            codes,
            drivers,
            clock,
            core,
            sink,
            api,
            link: None,
        }
    }

    fn cloud(&self) -> Cloud {
        let base = ApiBase::parse(&format!("http://{}", self.api)).expect("a loopback base");
        Cloud::new(base).expect("the link's client")
    }

    /// Pair as the tray pairs the bridge: a code from the server's
    /// supervision channel and the key set the tray read in `ready`.
    pub async fn pair(&self, code: &str, keys: &TokenKeySet) {
        let code = PairingCode::parse(code).expect("a pairing code");
        self.cloud()
            .pair(code, Some("E2E PC".into()), keys, self.identity.as_ref())
            .await
            .expect("the bridge pairs");
        self.core.reload_identity();
    }

    /// The paired device.
    pub fn device_id(&self) -> DeviceId {
        self.identity
            .load()
            .expect("the key store reads")
            .expect("paired")
            .device_id
    }

    /// Run the link (as the tray's `ensure_link`).
    pub fn connect(&mut self) {
        let (link, handle) = Link::new(
            self.cloud(),
            self.identity.clone(),
            Arc::new(self.core.clone()),
            Arc::new(self.core.clone()),
            {
                let mut c = link_config();
                c.clock = self.clock.clone();
                c
            },
        );
        self.sink.attach(Arc::new(handle.clone()));
        self.core.watch_link(handle.status());
        let task = tokio::spawn(link.run());
        self.link = Some((handle, task));
    }

    /// The link's status.
    pub fn link_status(&self) -> LinkStatus {
        self.link
            .as_ref()
            .map_or(LinkStatus::Idle, |(h, _)| h.status().borrow().clone())
    }

    /// Wait until the link is connected and has had a `pong` (the clock
    /// offset is known).
    pub async fn wait_connected(&self) {
        crate::wait_for(
            "the bridge link connected",
            Duration::from_secs(15),
            || async {
                (self.link_status() == LinkStatus::Connected && self.clock.hub_now().is_some())
                    .then_some(())
            },
        )
        .await;
    }

    /// Stop the link (the bridge closing its connection).
    pub async fn disconnect(&mut self) {
        if let Some((handle, task)) = self.link.take() {
            handle.stop();
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
        }
    }

    /// Restart the bridge: stop the link and every printer task, start a new
    /// core on the same data folder (nothing in memory survives; the device
    /// key and access codes come back from their stores) and connect again.
    pub async fn restart(&mut self) {
        self.disconnect().await;
        self.core.shutdown().await;
        let (core, sink) = start_core(
            &self.dir,
            &self.identity,
            &self.codes,
            &self.drivers,
            &self.clock,
        );
        self.core = core;
        self.sink = sink;
        self.connect();
    }

    /// The printer's state in the core's snapshot.
    pub fn printer_state(&self, printer: &PrinterId) -> Option<PrinterState> {
        self.core
            .snapshot_now()
            .printers
            .into_iter()
            .find(|p| &p.printer_id == printer)
            .map(|p| p.state)
    }

    /// The printer's newest fake device.
    pub fn device(&self, printer: &PrinterId) -> FakeMarlinHandle {
        self.drivers.device(printer)
    }
}
