//! The tray's own settings, in `<bridge folder>\tray.json`: the phones'
//! listener address a person chose, whether start-with-Windows was set up,
//! and whether closing the window keeps Refab running
//! (`desktop-app.md`, "Running in the background"). No secret is ever
//! stored here.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// What is stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraySettings {
    /// The phones' listener (`REFAB_LAN_ADDR`), once a person turned phone
    /// access on.
    #[serde(default)]
    pub lan_addr: Option<SocketAddr>,
    /// Start with Windows was turned on at the first start.
    #[serde(default)]
    pub autostart_initialized: bool,
    /// Closing the window hides it and Refab keeps running
    /// (`keep_running_when_closed`, on by default).
    #[serde(default = "on")]
    pub keep_running_when_closed: bool,
}

fn on() -> bool {
    true
}

impl Default for TraySettings {
    fn default() -> Self {
        TraySettings {
            lan_addr: None,
            autostart_initialized: false,
            keep_running_when_closed: true,
        }
    }
}

/// The settings file.
#[derive(Debug)]
pub struct SettingsStore {
    path: PathBuf,
    current: Mutex<TraySettings>,
}

impl SettingsStore {
    /// Load `path`; missing or unreadable is the defaults.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let current = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        SettingsStore {
            path,
            current: Mutex::new(current),
        }
    }

    /// The settings now.
    pub fn get(&self) -> TraySettings {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Change and save (written to a temporary file, then renamed).
    pub fn update(&self, change: impl FnOnce(&mut TraySettings)) -> io::Result<()> {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = current.clone();
        change(&mut next);
        write_atomic(&self.path, &serde_json::to_vec_pretty(&next)?)?;
        *current = next;
        Ok(())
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
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tray.json");
        let store = SettingsStore::open(&path);
        assert_eq!(store.get(), TraySettings::default());
        store
            .update(|s| s.lan_addr = Some("192.168.1.20:47101".parse().unwrap()))
            .unwrap();
        let again = SettingsStore::open(&path);
        assert_eq!(
            again.get().lan_addr.unwrap().to_string(),
            "192.168.1.20:47101"
        );
        // A file from before the setting existed keeps running when closed.
        fs::write(&path, br#"{"autostart_initialized": true}"#).unwrap();
        assert!(SettingsStore::open(&path).get().keep_running_when_closed);
        fs::write(&path, b"garbage").unwrap();
        assert_eq!(SettingsStore::open(&path).get(), TraySettings::default());
    }
}
