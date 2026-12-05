//! The USB watch (W-09, ADR-0058; desktop-app spec, "USB printers added as
//! they are found"): every 3 s the bridge lists its USB serial ports, the
//! same listing as `discovery.scan` (which opens no port), and reports them
//! (`printer.discovered`, no `command_id`) when the list changed and after
//! each connection to the server. The server decides what to add; the
//! bridge only reports. No port is opened and nothing is sent to a printer.

use std::sync::atomic::Ordering;
use std::time::Duration;

use refab_protocol::BridgeBody;
use refab_protocol::events::{PrinterDiscovered, TransportKind};
use tokio::task::JoinHandle;

use super::BridgeCore;

/// How often the ports are listed.
pub const USB_WATCH_EVERY: Duration = Duration::from_secs(3);

/// What the watch saw last, and whether the server has had it.
#[derive(Default)]
pub(crate) struct UsbWatch {
    last: Option<Vec<String>>,
    connected: bool,
}

impl UsbWatch {
    /// The reports owed now, given this listing and whether the bridge is
    /// connected: all of them when the list changed or the connection is
    /// new, none otherwise or while not connected.
    pub(crate) fn step(
        &mut self,
        mut found: Vec<PrinterDiscovered>,
        connected: bool,
    ) -> Vec<PrinterDiscovered> {
        found.retain(|d| d.transport == TransportKind::Usb && d.command_id.is_none());
        found.sort_by(|a, b| a.discovery_key.cmp(&b.discovery_key));
        let keys: Vec<String> = found.iter().map(|d| d.discovery_key.clone()).collect();
        let changed = self.last.as_ref() != Some(&keys);
        let reconnected = connected && !self.connected;
        self.connected = connected;
        if !connected {
            // Reported again once connected.
            self.last = None;
            return Vec::new();
        }
        self.last = Some(keys);
        if changed || reconnected {
            found
        } else {
            Vec::new()
        }
    }
}

impl BridgeCore {
    /// Start the USB watch: list the ports every [`USB_WATCH_EVERY`].
    pub fn watch_usb(&self) -> JoinHandle<()> {
        self.watch_usb_every(USB_WATCH_EVERY)
    }

    /// [`BridgeCore::watch_usb`] at `every` (tests).
    pub fn watch_usb_every(&self, every: Duration) -> JoinHandle<()> {
        let core = self.clone();
        tokio::spawn(async move {
            let mut watch = UsbWatch::default();
            let mut tick = tokio::time::interval(every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let connected = core.inner.cloud_connected.load(Ordering::SeqCst);
                // Listing opens no port (the drivers' `discover`).
                let found = if connected {
                    crate::blocking::blocking(|| core.inner.drivers.discover())
                } else {
                    Vec::new()
                };
                for d in watch.step(found, connected) {
                    core.send(None, BridgeBody::PrinterDiscovered(d));
                }
            }
        })
    }
}
