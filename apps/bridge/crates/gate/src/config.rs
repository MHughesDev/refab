//! The settings the gate trusts: the last `config.sync`, parsed strictly
//! (gate rule 4). A settings object that fails
//! [`refab_config::sync::from_settings`] counts as not synced, so the bridge
//! never acts on incomplete or invalid data, and never loosens a limit with it.

use std::collections::BTreeMap;

use refab_config::sync::from_settings;
use refab_config::{ResolvedBridge, ResolvedPrinter};
use refab_protocol::PrinterId;
use refab_protocol::commands::ConfigSync;

/// What the last `config.sync` says about one printer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PrinterSettings<'a> {
    /// Parsed and valid.
    Synced(&'a ResolvedPrinter),
    /// Present but invalid (or the bridge part, or a duplicate entry, was):
    /// treated as not synced.
    NotSynced,
    /// Not in the sync: an unknown printer.
    Unknown,
}

/// The last `config.sync`, parsed for the gate. The bridge core builds it
/// when a `config.sync` command has passed the gate, and keeps the newest.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncedConfig {
    config_version: u64,
    bridge_valid: bool,
    printers: BTreeMap<PrinterId, Option<ResolvedPrinter>>,
}

impl SyncedConfig {
    /// Parse a `config.sync`. Every printer whose settings fail
    /// `from_settings`, or appear twice, is not synced; if the bridge
    /// settings fail, no printer is.
    pub fn from_sync(sync: &ConfigSync) -> Self {
        let bridge_valid = from_settings::<ResolvedBridge>(&sync.bridge).is_ok();
        let mut printers: BTreeMap<PrinterId, Option<ResolvedPrinter>> = BTreeMap::new();
        for entry in &sync.printers {
            let parsed = from_settings::<ResolvedPrinter>(&entry.settings).ok();
            if printers.contains_key(&entry.printer_id) {
                printers.insert(entry.printer_id.clone(), None);
            } else {
                printers.insert(entry.printer_id.clone(), parsed);
            }
        }
        SyncedConfig {
            config_version: sync.config_version,
            bridge_valid,
            printers,
        }
    }

    /// The `config_version` it came from.
    pub fn config_version(&self) -> u64 {
        self.config_version
    }

    /// Every printer it names: the whole set of the bridge's printers (G-07;
    /// bridge-hub protocol, "Delivery rules"). The bridge forgets any other.
    pub fn printer_ids(&self) -> impl Iterator<Item = &PrinterId> {
        self.printers.keys()
    }

    /// What it says about `printer`.
    pub fn printer(&self, printer: &PrinterId) -> PrinterSettings<'_> {
        match self.printers.get(printer) {
            None => PrinterSettings::Unknown,
            Some(_) if !self.bridge_valid => PrinterSettings::NotSynced,
            Some(None) => PrinterSettings::NotSynced,
            Some(Some(settings)) => PrinterSettings::Synced(settings),
        }
    }
}
