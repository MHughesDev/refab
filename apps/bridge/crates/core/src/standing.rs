//! The bridge's own auto-approve records (M2, ADR-0047; bridge-hub protocol,
//! "Auto-approve at the bridge (M2)"), per printer, kept on disk beside the
//! dedupe store in `<data>/standing.v1.json`:
//! - the time of the last **interruption** the bridge saw (a fault pause, an
//!   error while a job was on the printer, a job it reported failed, an
//!   emergency stop, a cancel of a print that had started, a connection lost
//!   during a print, a `printer.update` of its connection), reported as
//!   `interrupted_at` in `printer.local_settings`;
//! - the times of the `standing` starts it acked `accepted` in the last 24
//!   hours, for the daily limit.
//!
//! The gate reads them ([`refab_gate::StandingRecords`]) and refuses a
//! standing token whose acknowledgment is not newer than the last
//! interruption, or when the daily count is reached. A file that cannot be
//! read at start fails closed: it counts as an interruption on every printer
//! at the bridge's start, and the count is unknown (standing tokens refused)
//! for the 24 hours after it. A write that fails keeps the record in memory,
//! so the bridge still acts on it until it stops.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use refab_gate::StandingRecords;
use refab_protocol::events::{LocalSettings, PrinterState};
use refab_protocol::{BridgeBody, PrinterId, Timestamp};
use serde::{Deserialize, Serialize};

use crate::local::LocalSettingsStore;
use crate::persist::{read_json, write_json};
use crate::sink::EventSink;
use crate::time::TimeSource;

/// Now in hub time: the bridge clock moved by the measured offset, when
/// known.
pub(crate) fn hub_now(time: &dyn TimeSource) -> Timestamp {
    let now = time.now();
    match time.clock_offset_s() {
        Some(o) => now.checked_add_seconds(o).unwrap_or(now),
        None => now,
    }
}

/// How long a standing start counts, s.
pub const WINDOW_S: i64 = 24 * 3600;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct PrinterRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interrupted_at: Option<Timestamp>,
    #[serde(default)]
    standing_starts: Vec<Timestamp>,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    v: u32,
    printers: BTreeMap<PrinterId, PrinterRecord>,
}

struct State {
    printers: BTreeMap<PrinterId, PrinterRecord>,
    /// The file could not be read at start: when the bridge started.
    lost_at: Option<Timestamp>,
}

/// The interruption record and standing-start count of every printer.
pub struct StandingStore {
    path: PathBuf,
    state: Mutex<State>,
}

impl StandingStore {
    /// Open the store at `path`; `started_at` is the bridge's start (hub
    /// time where known). A missing file is empty; one that cannot be read
    /// is lost (see the module docs).
    pub fn open(path: impl Into<PathBuf>, started_at: Timestamp) -> Self {
        let path = path.into();
        let (printers, lost_at) = match read_json::<File>(&path) {
            Ok(Some(file)) => (file.printers, None),
            Ok(None) => (BTreeMap::new(), None),
            Err(e) => {
                tracing::warn!(error = %e, "the auto-approve records cannot be read; counted as an interruption now");
                (BTreeMap::new(), Some(started_at))
            }
        };
        StandingStore {
            path,
            state: Mutex::new(State { printers, lost_at }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, state: &State) {
        let file = File {
            v: 1,
            printers: state.printers.clone(),
        };
        if let Err(e) = write_json(&self.path, &file) {
            tracing::warn!(error = %e, "cannot save the auto-approve records; kept in memory");
        }
    }

    /// The last interruption on `printer`, as reported in
    /// `printer.local_settings`: its own record, or the bridge's start when
    /// the file was lost, whichever is later.
    pub fn interrupted_at(&self, printer: &PrinterId) -> Option<Timestamp> {
        let state = self.lock();
        let own = state.printers.get(printer).and_then(|r| r.interrupted_at);
        match (own, state.lost_at) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// Record an interruption on `printer` at `at`. Returns `true` when the
    /// reported time changed (the caller then reports it).
    pub fn record_interruption(&self, printer: &PrinterId, at: Timestamp) -> bool {
        let before = self.interrupted_at(printer);
        let mut state = self.lock();
        let record = state.printers.entry(printer.clone()).or_default();
        if record.interrupted_at.is_some_and(|t| t >= at) {
            return false;
        }
        record.interrupted_at = Some(at);
        self.save(&state);
        drop(state);
        self.interrupted_at(printer) != before
    }

    /// Record a `standing` start the bridge acked `accepted` on `printer`.
    pub fn record_standing_start(&self, printer: &PrinterId, at: Timestamp) {
        let mut state = self.lock();
        let record = state.printers.entry(printer.clone()).or_default();
        record
            .standing_starts
            .retain(|t| t.unix_seconds() > at.unix_seconds() - WINDOW_S);
        record.standing_starts.push(at);
        self.save(&state);
    }

    /// What the gate reads for `printer` at `now` (hub time).
    pub fn records(&self, printer: &PrinterId, now: Timestamp) -> StandingRecords {
        let interrupted_at = self.interrupted_at(printer);
        let state = self.lock();
        let since = now.unix_seconds() - WINDOW_S;
        let lost = state.lost_at.is_some_and(|t| t.unix_seconds() > since);
        let count = state.printers.get(printer).map_or(0, |r| {
            r.standing_starts
                .iter()
                .filter(|t| t.unix_seconds() > since)
                .count()
        });
        StandingRecords {
            interrupted_at,
            standing_starts_24h: (!lost).then(|| u32::try_from(count).unwrap_or(u32::MAX)),
        }
    }

    /// Forget `printer` (it was removed).
    pub fn remove(&self, printer: &PrinterId) {
        let mut state = self.lock();
        if state.printers.remove(printer).is_some() {
            self.save(&state);
        }
    }
}

/// Is this report of the bridge's an interruption (a fault pause, an error
/// while a job is on the printer, a failed job)?
fn is_interruption(body: &BridgeBody) -> bool {
    match body {
        BridgeBody::PrinterState(change) => match &change.state {
            PrinterState::Paused { reason } => reason.is_fault(),
            PrinterState::Error { .. } => change.job_id.is_some(),
            _ => false,
        },
        BridgeBody::JobFailed(_) => true,
        _ => false,
    }
}

/// The printer's local settings report: the tick, and the last
/// interruption.
pub(crate) fn report(
    local: &LocalSettingsStore,
    standing: &StandingStore,
    printer: &PrinterId,
) -> LocalSettings {
    let mut r = local.report(printer);
    r.interrupted_at = standing.interrupted_at(printer);
    r
}

/// The core's sink: every report goes on to the link, and each one that is
/// an interruption is recorded first; when the recorded time changes, a
/// fresh `printer.local_settings` follows the report.
pub(crate) struct RecordingSink {
    pub(crate) inner: Arc<dyn EventSink>,
    pub(crate) standing: Arc<StandingStore>,
    pub(crate) local: Arc<LocalSettingsStore>,
    pub(crate) time: Arc<dyn TimeSource>,
}

impl EventSink for RecordingSink {
    fn send(&self, printer_id: Option<PrinterId>, body: BridgeBody) {
        let changed = match &printer_id {
            Some(p) if is_interruption(&body) => {
                self.standing.record_interruption(p, hub_now(&*self.time))
            }
            _ => false,
        };
        self.inner.send(printer_id.clone(), body);
        if let (true, Some(p)) = (changed, printer_id) {
            let r = report(&self.local, &self.standing, &p);
            self.inner
                .send(Some(p), BridgeBody::PrinterLocalSettings(r));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer() -> PrinterId {
        PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    fn at(s: i64) -> Timestamp {
        Timestamp::from_unix_seconds(1_796_212_800 + s).unwrap()
    }

    #[test]
    fn records_survive_a_restart_and_count_24_hours() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("standing.v1.json");
        let store = StandingStore::open(&path, at(0));
        assert_eq!(
            store.records(&printer(), at(0)),
            StandingRecords {
                interrupted_at: None,
                standing_starts_24h: Some(0)
            }
        );
        assert!(store.record_interruption(&printer(), at(10)));
        assert!(
            !store.record_interruption(&printer(), at(5)),
            "never moves back"
        );
        store.record_standing_start(&printer(), at(20));
        store.record_standing_start(&printer(), at(30));
        let reopened = StandingStore::open(&path, at(100));
        let r = reopened.records(&printer(), at(100));
        assert_eq!(r.interrupted_at, Some(at(10)));
        assert_eq!(r.standing_starts_24h, Some(2));
        // A day after the first start, it no longer counts.
        let r = reopened.records(&printer(), at(20 + WINDOW_S));
        assert_eq!(r.standing_starts_24h, Some(1));
    }

    #[test]
    fn unreadable_file_is_an_interruption_at_start_and_an_unknown_count() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("standing.v1.json");
        std::fs::write(&path, b"{not json").unwrap();
        let store = StandingStore::open(&path, at(0));
        let r = store.records(&printer(), at(60));
        assert_eq!(r.interrupted_at, Some(at(0)));
        assert_eq!(r.standing_starts_24h, None);
        // Known again once the 24 hours before any start it lost are over.
        let r = store.records(&printer(), at(WINDOW_S));
        assert_eq!(r.standing_starts_24h, Some(0));
        assert_eq!(r.interrupted_at, Some(at(0)));
    }
}
