//! The USB watch (W-09): ports reported when the list changes and after
//! each connection, and nothing opened.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_driver::PrinterDriver;
use refab_protocol::events::{PrinterDiscovered, TransportKind};
use refab_protocol::{BridgeBody, DriverName, PrinterId, Secret};

use super::Harness;
use crate::drivers::DriverFactory;
use crate::registry::PrinterConfig;

/// Ports the test plugs in; records every driver made (none expected).
#[derive(Default)]
struct Ports {
    ports: Mutex<Vec<String>>,
    listed: Mutex<usize>,
    created: Mutex<usize>,
}

impl Ports {
    fn plug(&self, port: &str) {
        self.ports.lock().unwrap().push(port.to_owned());
    }
}

impl DriverFactory for Ports {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == "marlin_usb"
    }

    fn create(
        &self,
        _printer: &PrinterId,
        _config: &PrinterConfig,
        _access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        *self.created.lock().unwrap() += 1;
        Err("the watch must open no port".into())
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        *self.listed.lock().unwrap() += 1;
        self.ports
            .lock()
            .unwrap()
            .iter()
            .map(|p| PrinterDiscovered {
                discovery_key: format!("usb:{p}"),
                transport: TransportKind::Usb,
                driver: DriverName::parse("marlin_usb").ok(),
                name: None,
                model: None,
                address: Some(p.clone()),
                source: None,
                needs_key: None,
                checked: None,
                printer_board: Some(true),
                command_id: None,
            })
            .collect()
    }
}

fn reported(h: &Harness) -> Vec<String> {
    h.sink
        .sent()
        .into_iter()
        .filter_map(|(_, b)| match b {
            BridgeBody::PrinterDiscovered(d) => Some(d.discovery_key),
            _ => None,
        })
        .collect()
}

async fn ticks(n: u32) {
    for _ in 0..n {
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    tokio::task::yield_now().await;
}

#[tokio::test(start_paused = true)]
async fn usb_watch_reports_new_ports_and_opens_none() {
    let ports = Arc::new(Ports::default());
    let h = Harness::new(ports.clone());
    ports.plug("COM3");
    let watch = h.core.watch_usb();

    // Not connected: nothing reported.
    ticks(2).await;
    assert!(reported(&h).is_empty());

    // Connected: the list once, then nothing while it stays the same.
    h.core.set_cloud_connected(true);
    ticks(1).await;
    assert_eq!(reported(&h), ["usb:COM3"]);
    ticks(3).await;
    assert_eq!(reported(&h), ["usb:COM3"]);

    // A port plugged in: the list again.
    ports.plug("COM4");
    ticks(1).await;
    assert_eq!(reported(&h), ["usb:COM3", "usb:COM3", "usb:COM4"]);

    // A new connection: the list again, once.
    h.core.set_cloud_connected(false);
    ticks(1).await;
    h.core.set_cloud_connected(true);
    ticks(3).await;
    assert_eq!(reported(&h).len(), 5, "{:?}", reported(&h));

    // Listed every 3 s, never opened, and nothing else sent.
    assert!(*ports.listed.lock().unwrap() >= 5);
    assert_eq!(*ports.created.lock().unwrap(), 0);
    assert!(
        h.sink
            .sent()
            .iter()
            .all(|(p, b)| p.is_none() && matches!(b, BridgeBody::PrinterDiscovered(_))),
        "{:?}",
        h.sink.sent()
    );
    watch.abort();
}
