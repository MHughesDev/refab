//! The printers this bridge drives, and what each was doing, on disk
//! (`<data>/printers.json`).
//!
//! `printer.add` arrives once and is never re-sent, so the printer's
//! configuration must survive a restart. So must its job and pause reason: a
//! USB print the bridge was streaming when it stopped is reported after the
//! restart as a fault pause (`interrupted`), and a fault pause keeps its
//! reason (gate rule 8: resuming needs a person). Access codes are never in
//! this file; they are in the secret store.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use refab_protocol::commands::Connection;
use refab_protocol::events::PauseReason;
use refab_protocol::{DriverName, JobId, PrinterId, Sha256Hex};
use serde::{Deserialize, Serialize};

use crate::persist::{read_json, write_json};

/// How a printer is configured (from `printer.add` / `printer.update`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrinterConfig {
    /// Display name.
    pub name: String,
    /// The driver (`marlin_usb`, …).
    pub driver: DriverName,
    /// USB port or network host.
    pub connection: Connection,
    /// Stable key from discovery, if it came from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_key: Option<String>,
}

impl PrinterConfig {
    /// Whether the bridge streams jobs to it over USB.
    pub fn is_usb(&self) -> bool {
        matches!(self.connection, Connection::Usb { .. })
    }
}

/// The job a printer is running, as persisted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRecord {
    /// The job.
    pub job_id: JobId,
    /// Its G-code hash.
    pub gcode_sha256: Sha256Hex,
    /// Its pause reason while paused (or held after a fault).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<PauseReason>,
}

/// A prepared (downloaded, hash-checked) job, as persisted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedRecord {
    /// The job.
    pub job_id: JobId,
    /// Its G-code hash.
    pub gcode_sha256: Sha256Hex,
    /// The cached file.
    pub path: PathBuf,
}

/// One printer on disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrinterRecord {
    /// Its configuration.
    pub config: PrinterConfig,
    /// The job running (or held) when this was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobRecord>,
    /// The prepared job, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared: Option<PreparedRecord>,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    v: u32,
    printers: BTreeMap<PrinterId, PrinterRecord>,
}

/// Every printer, kept in memory and written through on each change.
pub struct Registry {
    path: PathBuf,
    printers: Mutex<BTreeMap<PrinterId, PrinterRecord>>,
}

impl Registry {
    /// Open `path`. A missing file is no printers. A damaged one is an
    /// error: the bridge must not forget printers (and their interrupted
    /// jobs) silently.
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let printers = read_json::<File>(&path)?
            .map(|f| f.printers)
            .unwrap_or_default();
        Ok(Registry {
            path,
            printers: Mutex::new(printers),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PrinterId, PrinterRecord>> {
        self.printers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Every printer.
    pub fn all(&self) -> BTreeMap<PrinterId, PrinterRecord> {
        self.lock().clone()
    }

    /// One printer.
    pub fn get(&self, printer: &PrinterId) -> Option<PrinterRecord> {
        self.lock().get(printer).cloned()
    }

    /// Change (or add, or with `None` remove) a printer and save.
    pub fn update(
        &self,
        printer: &PrinterId,
        change: impl FnOnce(Option<PrinterRecord>) -> Option<PrinterRecord>,
    ) -> io::Result<()> {
        let mut printers = self.lock();
        let mut next = printers.clone();
        if let Some(record) = change(next.remove(printer)) {
            next.insert(printer.clone(), record);
        }
        write_json(
            &self.path,
            &File {
                v: 1,
                printers: next.clone(),
            },
        )?;
        *printers = next;
        Ok(())
    }

    /// Change an existing printer's record and save; a printer that is gone
    /// is left alone.
    pub fn modify(&self, printer: &PrinterId, change: impl FnOnce(&mut PrinterRecord)) {
        let result = self.update(printer, |record| {
            record.map(|mut r| {
                change(&mut r);
                r
            })
        });
        if let Err(e) = result {
            tracing::warn!(printer = %printer, error = %e, "cannot save the printer registry");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer() -> PrinterId {
        PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    #[test]
    fn records_survive_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("printers.json");
        let registry = Registry::open(&path).unwrap();
        let config = PrinterConfig {
            name: "Ender 3".into(),
            driver: DriverName::parse("marlin_usb").unwrap(),
            connection: Connection::Usb {
                port: "COM3".into(),
                baud: Some(115_200),
            },
            discovery_key: None,
        };
        assert!(config.is_usb());
        registry
            .update(&printer(), |_| {
                Some(PrinterRecord {
                    config: config.clone(),
                    job: None,
                    prepared: None,
                })
            })
            .unwrap();
        registry.modify(&printer(), |r| {
            r.job = Some(JobRecord {
                job_id: JobId::parse("job_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
                gcode_sha256: Sha256Hex::parse(&"ab".repeat(32)).unwrap(),
                pause_reason: Some(PauseReason::Runout),
            })
        });
        let reopened = Registry::open(&path).unwrap();
        let record = reopened.get(&printer()).unwrap();
        assert_eq!(record.config, config);
        assert_eq!(record.job.unwrap().pause_reason, Some(PauseReason::Runout));
        reopened.update(&printer(), |_| None).unwrap();
        assert!(Registry::open(&path).unwrap().all().is_empty());

        std::fs::write(&path, b"nope").unwrap();
        assert!(Registry::open(&path).is_err());
    }
}
