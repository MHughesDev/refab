//! Bridge-local printer settings (owner `local`, ADR-0023): the "Allow
//! auto-approve" tick per printer.
//!
//! Stored in `<data>/local_settings.json`, a file nothing from the cloud
//! writes. Changed only through [`LocalSettingsStore::set_allow_auto_approve`]
//! with [`Actor::LocalTray`], which the tray UI calls (M1-06); `config.sync`
//! never reaches it (the protocol strips `LOCAL_ONLY_FIELDS` and the core
//! reads none of the sync's fields into it). Reported read-only in
//! `printer.local_settings` and the snapshot.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use refab_config::{Actor, LocalPrinterSettings, Refusal};
use refab_protocol::PrinterId;
use refab_protocol::events::LocalSettings;
use serde::{Deserialize, Serialize};

use crate::persist::{read_json, write_json};

#[derive(Default, Serialize, Deserialize)]
struct File {
    v: u32,
    printers: BTreeMap<PrinterId, LocalPrinterSettings>,
}

/// Why a local setting was not changed.
#[derive(Debug)]
pub enum LocalSettingsError {
    /// Not the tray on this PC.
    Refused(Refusal),
    /// The file could not be written; nothing changed.
    Io(io::Error),
}

impl std::fmt::Display for LocalSettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LocalSettingsError::Refused(r) => write!(f, "refused: {r:?}"),
            LocalSettingsError::Io(e) => write!(f, "cannot save local settings: {e}"),
        }
    }
}

impl std::error::Error for LocalSettingsError {}

/// The local settings of every printer, on disk.
pub struct LocalSettingsStore {
    path: PathBuf,
    printers: Mutex<BTreeMap<PrinterId, LocalPrinterSettings>>,
}

impl LocalSettingsStore {
    /// Open the store at `path`. A missing file is empty; an unreadable one
    /// is treated as empty too, which is the safe default (every tick off).
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let printers = match read_json::<File>(&path) {
            Ok(Some(file)) => file.printers,
            Ok(None) => BTreeMap::new(),
            Err(e) => {
                tracing::warn!(error = %e, "local settings unreadable; every tick is off");
                BTreeMap::new()
            }
        };
        LocalSettingsStore {
            path,
            printers: Mutex::new(printers),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PrinterId, LocalPrinterSettings>> {
        self.printers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The settings of `printer` (the defaults when never set: off).
    pub fn get(&self, printer: &PrinterId) -> LocalPrinterSettings {
        self.lock().get(printer).cloned().unwrap_or_default()
    }

    /// The protocol's read-only report for `printer`.
    pub fn report(&self, printer: &PrinterId) -> LocalSettings {
        LocalSettings {
            allow_auto_approve: self.get(printer).allow_auto_approve,
            // Filled in by the core from its standing records.
            interrupted_at: None,
        }
    }

    /// Tick or untick "Allow auto-approve". Only [`Actor::LocalTray`] may
    /// (refab-config refuses every other actor). Saved before it takes
    /// effect.
    pub fn set_allow_auto_approve(
        &self,
        actor: &Actor,
        printer: &PrinterId,
        on: bool,
    ) -> Result<(), LocalSettingsError> {
        let mut printers = self.lock();
        let mut settings = printers.get(printer).cloned().unwrap_or_default();
        settings
            .set_allow_auto_approve(actor, on)
            .map_err(LocalSettingsError::Refused)?;
        let mut next = printers.clone();
        next.insert(printer.clone(), settings);
        write_json(
            &self.path,
            &File {
                v: 1,
                printers: next.clone(),
            },
        )
        .map_err(LocalSettingsError::Io)?;
        *printers = next;
        Ok(())
    }

    /// Forget `printer` (it was removed).
    pub fn remove(&self, printer: &PrinterId) -> io::Result<()> {
        let mut printers = self.lock();
        if printers.remove(printer).is_some() {
            write_json(
                &self.path,
                &File {
                    v: 1,
                    printers: printers.clone(),
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use refab_protocol::AgentId;

    fn printer() -> PrinterId {
        PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    #[test]
    fn only_the_tray_sets_it_and_it_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local_settings.json");
        let store = LocalSettingsStore::open(&path);
        assert!(!store.get(&printer()).allow_auto_approve);

        let agent = Actor::Agent(AgentId::parse("agt_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap());
        for actor in [agent, Actor::System, Actor::Detection] {
            assert!(matches!(
                store.set_allow_auto_approve(&actor, &printer(), true),
                Err(LocalSettingsError::Refused(_))
            ));
        }
        assert!(!store.report(&printer()).allow_auto_approve);

        store
            .set_allow_auto_approve(&Actor::LocalTray, &printer(), true)
            .unwrap();
        assert!(store.report(&printer()).allow_auto_approve);
        let reopened = LocalSettingsStore::open(&path);
        assert!(reopened.get(&printer()).allow_auto_approve);

        reopened.remove(&printer()).unwrap();
        assert!(
            !LocalSettingsStore::open(&path)
                .get(&printer())
                .allow_auto_approve
        );
    }

    #[test]
    fn a_damaged_file_means_every_tick_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local_settings.json");
        std::fs::write(&path, b"{\"printers\": 7").unwrap();
        assert!(
            !LocalSettingsStore::open(&path)
                .get(&printer())
                .allow_auto_approve
        );
    }
}
