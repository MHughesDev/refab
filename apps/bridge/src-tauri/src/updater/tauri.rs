//! The GitHub release, through tauri-plugin-updater (Windows only).
//!
//! The plugin reads the one built-in endpoint ([`super::release::endpoint`])
//! and the public key and passive install mode from `tauri.conf.json`
//! (`plugins.updater`). It verifies the download with that key itself, and
//! [`super::Updater`] verifies it again before anything is stopped. The
//! window has no updater permission: only these Rust calls reach the
//! plugin.

use std::sync::Mutex;

use tauri::{AppHandle, Url};
use tauri_plugin_updater::{Update, UpdaterExt as _};

use super::release::{self, Release};
use super::{BoxFut, Source};

/// The latest GitHub release, for this app.
pub struct TauriSource {
    app: AppHandle,
    /// The plugin's view of the release last announced, for its download
    /// and install.
    pending: Mutex<Option<Update>>,
}

impl TauriSource {
    /// Over the app.
    pub fn new(app: AppHandle) -> Self {
        TauriSource {
            app,
            pending: Mutex::new(None),
        }
    }

    fn pending_for(&self, release: &Release) -> Result<Update, String> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|u| u.version == release.version && u.signature == release.signature)
            .ok_or_else(|| "no update is pending for that version".to_owned())
    }

    async fn check(&self) -> Result<Option<Release>, String> {
        let endpoint = Url::parse(&release::endpoint()).map_err(|e| e.to_string())?;
        let updater = self
            .app
            .updater_builder()
            .endpoints(vec![endpoint])
            .map_err(|e| e.to_string())?
            .build()
            .map_err(|e| e.to_string())?;
        let found = updater.check().await.map_err(|e| e.to_string())?;
        let release = found.as_ref().map(|u| Release {
            version: u.version.clone(),
            notes: u.body.clone().unwrap_or_default(),
            pub_date: u.raw_json["pub_date"].as_str().map(str::to_owned),
            url: u.download_url.to_string(),
            signature: u.signature.clone(),
        });
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = found;
        Ok(release)
    }

    async fn fetch(&self, release: &Release) -> Result<Vec<u8>, String> {
        let update = self.pending_for(release)?;
        // The plugin checks the signature as it finishes.
        update
            .download(|_, _| {}, || {})
            .await
            .map_err(|e| e.to_string())
    }
}

impl Source for TauriSource {
    fn latest(&self) -> BoxFut<'_, Result<Option<Release>, String>> {
        Box::pin(self.check())
    }

    fn download<'a>(&'a self, release: &'a Release) -> BoxFut<'a, Result<Vec<u8>, String>> {
        Box::pin(self.fetch(release))
    }

    fn install(&self, release: &Release, installer: Vec<u8>) -> Result<(), String> {
        let result = self
            .pending_for(release)
            .and_then(|u| u.install(installer).map_err(|e| e.to_string()));
        // `install` exits the app once the installer runs (passively; it
        // starts the new version). Reaching here means it did not: the
        // server and the bridge were already stopped, so Refab starts again
        // as it was.
        if let Err(e) = &result {
            tracing::error!(error = %e, "the installer did not start; restarting Refab");
            self.app.restart();
        }
        result
    }
}
