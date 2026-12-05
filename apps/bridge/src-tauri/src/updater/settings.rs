//! The updater's one setting, `Check for updates daily` (on by default), in
//! `<data>\updater.json`. No secret is ever stored here.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// What is stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdaterSettings {
    /// Check at start-up (after 10 minutes) and then once a day.
    #[serde(default = "on")]
    pub check_daily: bool,
}

fn on() -> bool {
    true
}

impl Default for UpdaterSettings {
    fn default() -> Self {
        UpdaterSettings { check_daily: true }
    }
}

/// The settings file.
#[derive(Debug)]
pub struct UpdaterSettingsStore {
    path: Option<PathBuf>,
    current: Mutex<UpdaterSettings>,
}

impl UpdaterSettingsStore {
    /// Load `path`; missing or unreadable is the defaults.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let current = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        UpdaterSettingsStore {
            path: Some(path),
            current: Mutex::new(current),
        }
    }

    /// Kept in memory only (tests).
    pub fn in_memory(settings: UpdaterSettings) -> Self {
        UpdaterSettingsStore {
            path: None,
            current: Mutex::new(settings),
        }
    }

    /// The settings now.
    pub fn get(&self) -> UpdaterSettings {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Change and save (a temporary file, then renamed).
    pub fn update(&self, change: impl FnOnce(&mut UpdaterSettings)) -> io::Result<UpdaterSettings> {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = current.clone();
        change(&mut next);
        if let Some(path) = &self.path {
            write_atomic(path, &serde_json::to_vec_pretty(&next)?)?;
        }
        *current = next.clone();
        Ok(next)
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_by_default_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("updater.json");
        let store = UpdaterSettingsStore::open(&path);
        assert!(store.get().check_daily);
        store.update(|s| s.check_daily = false).unwrap();
        assert!(!UpdaterSettingsStore::open(&path).get().check_daily);
        fs::write(&path, b"{}").unwrap();
        assert!(UpdaterSettingsStore::open(&path).get().check_daily);
        fs::write(&path, b"garbage").unwrap();
        assert!(UpdaterSettingsStore::open(&path).get().check_daily);
    }
}
