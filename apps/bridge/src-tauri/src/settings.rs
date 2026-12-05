//! The tray's own settings, in `<bridge folder>\tray.json`: the phones'
//! listener address a person chose, whether start-with-Windows was set up,
//! and whether closing the window keeps Refab running
//! (`desktop-app.md`, "Running in the background"), and Claude on this PC
//! (W-08: on or off, the installer's choice not yet applied), and the first
//! run (W-09: whether the welcome screen was finished, whether phone access
//! was turned on by itself). No secret is ever stored here.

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
    /// Claude on this PC (ADR-0057, W-08): the person wants Claude Code and
    /// Claude Desktop connected (the installer's checkbox or the switch).
    #[serde(default)]
    pub claude_on_this_pc: bool,
    /// The installer's choice, read from `claude-on-this-pc.choice` and not
    /// applied yet (it is applied once the server is ready).
    #[serde(default)]
    pub claude_pending: Option<bool>,
    /// Refab's entry was written to a Claude settings file and may still be
    /// there: while off, it is removed at start.
    #[serde(default)]
    pub claude_registered: bool,
    /// The welcome screen was finished (`first_run.done`, W-09): `false`
    /// for a new install, `true` for a file written before W-09 (an update
    /// never shows it).
    #[serde(default = "on")]
    pub first_run_done: bool,
    /// Phone access was turned on by itself at a first start (W-09), or
    /// this is a file from before W-09 (an update keeps what it had). Until
    /// then each start tries again.
    #[serde(default = "on")]
    pub phone_access_initialized: bool,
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
            claude_on_this_pc: false,
            claude_pending: None,
            claude_registered: false,
            first_run_done: false,
            phone_access_initialized: false,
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

    #[test]
    fn first_run_done_is_kept_and_old_settings_count_as_done() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tray.json");
        // A new install: the welcome screen shows, phone access not yet
        // turned on by itself.
        let store = SettingsStore::open(&path);
        assert!(!store.get().first_run_done);
        assert!(!store.get().phone_access_initialized);
        store.update(|s| s.first_run_done = true).unwrap();
        assert!(SettingsStore::open(&path).get().first_run_done);
        // A file from before W-09 (an update): done, and phone access left
        // as the person had it.
        fs::write(&path, br#"{"autostart_initialized": true}"#).unwrap();
        let old = SettingsStore::open(&path).get();
        assert!(old.first_run_done);
        assert!(old.phone_access_initialized);
        assert_eq!(old.lan_addr, None);
    }
}
