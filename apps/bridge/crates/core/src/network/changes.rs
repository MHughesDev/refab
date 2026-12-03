//! When each printer's connection last changed (`printer.update` with a
//! connection), on disk beside the other bridge files
//! (`<data>/connection_changes.json`).
//!
//! A connection change is one of the interruptions auto-approve's record
//! counts (bridge-hub protocol, "Auto-approve at the bridge (M2)"). That
//! record, and the `interrupted_at` field it is reported in, are M2-06's;
//! this is only what network connection changes add, kept apart so the
//! record can read it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use refab_protocol::{PrinterId, Timestamp};

use crate::persist::{read_json, write_json};

/// The time of each printer's last connection change.
pub struct ConnectionChanges {
    path: PathBuf,
    times: Mutex<BTreeMap<PrinterId, Timestamp>>,
}

impl std::fmt::Debug for ConnectionChanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionChanges").finish_non_exhaustive()
    }
}

impl ConnectionChanges {
    /// The record at `path` (empty when missing or unreadable).
    pub fn open(path: PathBuf) -> Self {
        let times = read_json::<BTreeMap<PrinterId, Timestamp>>(&path)
            .ok()
            .flatten()
            .unwrap_or_default();
        ConnectionChanges {
            path,
            times: Mutex::new(times),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PrinterId, Timestamp>> {
        self.times.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The printer's connection changed at `at`.
    pub fn record(&self, printer: &PrinterId, at: Timestamp) {
        let mut times = self.lock();
        times.insert(printer.clone(), at);
        if let Err(e) = write_json(&self.path, &*times) {
            tracing::warn!(error = %e, "cannot save the connection change");
        }
    }

    /// The last change of the printer's connection, if any.
    pub fn last(&self, printer: &PrinterId) -> Option<Timestamp> {
        self.lock().get(printer).copied()
    }

    /// Forget a removed printer.
    pub fn forget(&self, printer: &PrinterId) {
        let mut times = self.lock();
        if times.remove(printer).is_some() {
            let _ = write_json(&self.path, &*times);
        }
    }
}
