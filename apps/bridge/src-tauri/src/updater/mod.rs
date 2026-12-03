//! Updates of the Windows app (`releases.md`, "Updates"; ADR-0036): signed,
//! and never applied mid-print.
//!
//! - **Where from:** one endpoint built in at compile time, `latest.json` on
//!   the latest GitHub release ([`release::endpoint`]). The request is HTTPS
//!   out to GitHub; nothing listens and nothing about the user is sent.
//! - **Signed:** the public key is built in (`tauri.conf.json`); a manifest
//!   whose signature is not this key's, or names another version, is
//!   ignored, and a downloaded installer that does not verify is never run
//!   ([`signature`]). With the placeholder key, nothing is checked.
//! - **When it checks:** 10 minutes after start-up, then once a day, while
//!   `Check for updates daily` is on ([`settings`]); and on `Check now`.
//! - **What the person sees:** the state ([`UpdateStatus`]), in the PC panel
//!   and Settings → Updates. Nothing is downloaded or installed without
//!   `Install` or `Install when idle`, each a press in the window.
//! - **When it installs:** only while nothing is active ([`machine`]).
//!   `Install` while a printer is active is refused, with one line naming
//!   it; `Install when idle` waits for that, then installs once.
//! - **How:** download, verify, check again that nothing is active, ask the
//!   server to shut down cleanly and stop the bridge ([`Machine::shut_down`]),
//!   then run the installer passively ([`Source::install`]); the new
//!   version starts and migrates its database at start-up.
//!
//! The rules are here, over [`Source`] (the GitHub release, through
//! tauri-plugin-updater on Windows) and [`Machine`] (the host), so they are
//! tested on every platform.

pub mod machine;
pub mod release;
pub mod settings;
pub mod signature;
#[cfg(windows)]
pub mod tauri;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::commands::UiError;
pub use machine::HostMachine;
pub use release::Release;
use settings::UpdaterSettingsStore;
pub use signature::UpdateKey;

/// A boxed future, for the traits below.
pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Where updates come from.
pub trait Source: Send + Sync + 'static {
    /// Read `latest.json`: the release it announces, or `None` when it
    /// announces nothing newer. An error is for the log (never a secret).
    fn latest(&self) -> BoxFut<'_, Result<Option<Release>, String>>;

    /// Download the installer of `release`.
    fn download<'a>(&'a self, release: &'a Release) -> BoxFut<'a, Result<Vec<u8>, String>>;

    /// Run the installer passively. On Windows this does not return when it
    /// works: the app exits and the installer starts the new version. The
    /// server and the bridge were stopped before; when the installer cannot
    /// be started, the source brings Refab back (restarts the app) and
    /// returns the error.
    fn install(&self, release: &Release, installer: Vec<u8>) -> Result<(), String>;
}

/// What an install needs from the running app.
pub trait Machine: Send + Sync + 'static {
    /// Why an install must wait now (one line naming the printer), `None`
    /// when nothing is active, or an error when it cannot be told (then
    /// nothing is installed).
    fn busy(&self) -> BoxFut<'_, Result<Option<String>, String>>;

    /// Ask the server to shut down cleanly (it finishes its writes and
    /// exits) and stop the bridge (it disconnects the printers without
    /// sending anything). Returns once both have stopped.
    fn shut_down(&self) -> BoxFut<'_, ()>;
}

/// When checks run and how often a waiting install looks again.
#[derive(Clone, Debug)]
pub struct UpdateTiming {
    /// After start-up (or after `Check for updates daily` is turned on).
    pub first_check: Duration,
    /// Then this often.
    pub every: Duration,
    /// How often `Install when idle` looks at the printers.
    pub idle_poll: Duration,
}

impl Default for UpdateTiming {
    fn default() -> Self {
        UpdateTiming {
            first_check: Duration::from_secs(10 * 60),
            every: Duration::from_secs(24 * 60 * 60),
            idle_poll: Duration::from_secs(5),
        }
    }
}

/// The updater's configuration.
#[derive(Clone, Debug)]
pub struct UpdaterConfig {
    /// This app's version.
    pub current_version: String,
    /// The built-in key; `None` (the placeholder) turns updates off.
    pub key: Option<UpdateKey>,
    /// Timings.
    pub timing: UpdateTiming,
}

impl UpdaterConfig {
    /// This build: its version and its built-in key.
    pub fn for_this_build() -> Self {
        UpdaterConfig {
            current_version: env!("CARGO_PKG_VERSION").to_owned(),
            key: UpdateKey::built_in(),
            timing: UpdateTiming::default(),
        }
    }
}

/// What the updater is doing, for the window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UpdateState {
    /// This build has no update key (the placeholder): nothing is checked.
    NotSetUp,
    /// Not checked since Refab started.
    NotChecked,
    /// Reading `latest.json`.
    Checking,
    /// No newer version.
    UpToDate,
    /// A newer version, offered with `Install` and `Install when idle`.
    Available {
        /// The release.
        release: Release,
    },
    /// `Install when idle`: waiting until nothing is active.
    WaitingForIdle {
        /// The release.
        release: Release,
        /// What it waits for (one line naming the printer), when known.
        reason: Option<String>,
    },
    /// Downloading the installer.
    Downloading {
        /// The release.
        release: Release,
    },
    /// Stopping the server and the bridge and starting the installer.
    Installing {
        /// The release.
        release: Release,
    },
    /// `Update could not be checked`, with one line.
    CouldNotCheck {
        /// The line (never a secret).
        message: String,
    },
    /// The installer could not be started; Refab was brought back.
    NotInstalled {
        /// The line (never a secret).
        message: String,
    },
}

/// Everything Settings → Updates and the PC panel show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UpdateStatus {
    /// This app's version.
    pub version: String,
    /// The state.
    #[serde(flatten)]
    pub state: UpdateState,
    /// `Check for updates daily`.
    pub check_daily: bool,
    /// When the last check finished, Unix milliseconds.
    pub last_checked_ms: Option<u64>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn refused(code: &str, message: impl Into<String>) -> UiError {
    UiError {
        code: code.into(),
        message: message.into(),
    }
}

struct Inner {
    config: UpdaterConfig,
    source: Arc<dyn Source>,
    machine: Arc<dyn Machine>,
    settings: UpdaterSettingsStore,
    state: Mutex<UpdateState>,
    last_checked: Mutex<Option<u64>>,
    /// One check or install at a time.
    op: tokio::sync::Mutex<()>,
    /// `check_daily`, for the schedule.
    daily: watch::Sender<bool>,
    waiter: Mutex<Option<JoinHandle<()>>>,
    /// Set once the server and the bridge were stopped for an install:
    /// nothing else is checked or installed after it.
    started: AtomicBool,
}

/// The updater. Cheap to clone.
#[derive(Clone)]
pub struct Updater {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Updater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Updater").finish_non_exhaustive()
    }
}

impl Updater {
    /// An updater; nothing runs until [`Updater::spawn_schedule`] or a
    /// call.
    pub fn new(
        config: UpdaterConfig,
        source: Arc<dyn Source>,
        machine: Arc<dyn Machine>,
        settings: UpdaterSettingsStore,
    ) -> Updater {
        let state = if config.key.is_some() {
            UpdateState::NotChecked
        } else {
            UpdateState::NotSetUp
        };
        let (daily, _) = watch::channel(settings.get().check_daily);
        Updater {
            inner: Arc::new(Inner {
                config,
                source,
                machine,
                settings,
                state: Mutex::new(state),
                last_checked: Mutex::new(None),
                op: tokio::sync::Mutex::new(()),
                daily,
                waiter: Mutex::new(None),
                started: AtomicBool::new(false),
            }),
        }
    }

    fn state(&self) -> UpdateState {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set(&self, state: UpdateState) {
        *self.inner.state.lock().unwrap_or_else(|e| e.into_inner()) = state;
    }

    /// The status.
    pub fn status(&self) -> UpdateStatus {
        UpdateStatus {
            version: self.inner.config.current_version.clone(),
            state: self.state(),
            check_daily: self.inner.settings.get().check_daily,
            last_checked_ms: *self
                .inner
                .last_checked
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        }
    }

    /// `Check for updates daily`, on or off (a press in the window).
    pub fn set_check_daily(&self, on: bool) -> Result<UpdateStatus, UiError> {
        self.inner
            .settings
            .update(|s| s.check_daily = on)
            .map_err(|e| refused("not_saved", format!("The setting could not be saved: {e}")))?;
        self.inner.daily.send_replace(on);
        Ok(self.status())
    }

    /// Read `latest.json` now (`Check now`, or the schedule). A check never
    /// downloads or installs anything, and does nothing while an install
    /// waits or runs.
    pub async fn check_now(&self) -> UpdateStatus {
        let Some(key) = self.inner.config.key.clone() else {
            return self.status();
        };
        let _op = self.inner.op.lock().await;
        if self.inner.started.load(Ordering::SeqCst)
            || matches!(
                self.state(),
                UpdateState::WaitingForIdle { .. }
                    | UpdateState::Downloading { .. }
                    | UpdateState::Installing { .. }
            )
        {
            return self.status();
        }
        self.set(UpdateState::Checking);
        let next = match self.inner.source.latest().await {
            Err(e) => {
                tracing::warn!(error = %e, "the update check failed");
                UpdateState::CouldNotCheck {
                    message: "Refab could not reach GitHub to look for updates.".into(),
                }
            }
            Ok(None) => UpdateState::UpToDate,
            Ok(Some(release))
                if !release::is_newer(&release.version, &self.inner.config.current_version) =>
            {
                // No downgrade through the updater.
                UpdateState::UpToDate
            }
            Ok(Some(release)) => match key.check_release(&release.signature, &release.version) {
                Ok(()) => {
                    tracing::info!(version = %release.version, "an update is available");
                    UpdateState::Available { release }
                }
                Err(e) => {
                    tracing::warn!(version = %release.version, error = %e, "an update's manifest was ignored");
                    UpdateState::CouldNotCheck {
                        message: format!("Version {} was ignored: {e}.", release.version),
                    }
                }
            },
        };
        self.set(next);
        *self
            .inner
            .last_checked
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(now_ms());
        self.status()
    }

    fn offered(&self) -> Result<Release, UiError> {
        match self.state() {
            UpdateState::Available { release } | UpdateState::WaitingForIdle { release, .. } => {
                Ok(release)
            }
            UpdateState::Downloading { .. } | UpdateState::Installing { .. } => Err(refused(
                "update_in_progress",
                "The update is already being installed.",
            )),
            _ => Err(refused("no_update", "There is no update to install.")),
        }
    }

    fn stop_waiting(&self) {
        if let Some(task) = self
            .inner
            .waiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
    }

    /// `Install`: now, unless a printer is active (then refused with one
    /// line naming it, and nothing is downloaded or stopped).
    pub async fn install(&self) -> Result<UpdateStatus, UiError> {
        self.offered()?;
        let _op = self.inner.op.lock().await;
        // Read again under the lock: a waiting install may have run. With
        // the lock held, a waiting install is asleep or queued for the
        // lock, never part-way through, so stopping it is safe.
        let release = self.offered()?;
        self.stop_waiting();
        self.install_locked(release).await
    }

    /// `Install when idle`: waits until nothing is active, then installs
    /// once.
    pub async fn install_when_idle(&self) -> Result<UpdateStatus, UiError> {
        let release = self.offered()?;
        let _op = self.inner.op.lock().await;
        if matches!(self.state(), UpdateState::WaitingForIdle { .. }) {
            return Ok(self.status());
        }
        let reason = self.inner.machine.busy().await.unwrap_or_else(Some);
        self.set(UpdateState::WaitingForIdle {
            release: release.clone(),
            reason,
        });
        tracing::info!(version = %release.version, "the update installs when no printer is in use");
        let me = self.clone();
        let task = tokio::spawn(async move { me.wait_then_install(release).await });
        *self.inner.waiter.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
        Ok(self.status())
    }

    /// `Don't wait`: back to offering the update.
    pub async fn cancel_wait(&self) -> UpdateStatus {
        let _op = self.inner.op.lock().await;
        self.stop_waiting();
        if let UpdateState::WaitingForIdle { release, .. } = self.state() {
            self.set(UpdateState::Available { release });
        }
        self.status()
    }

    async fn wait_then_install(&self, release: Release) {
        loop {
            tokio::time::sleep(self.inner.config.timing.idle_poll).await;
            let _op = self.inner.op.lock().await;
            if !matches!(self.state(), UpdateState::WaitingForIdle { .. }) {
                return;
            }
            match self.inner.machine.busy().await {
                Ok(None) => {
                    // Once: whatever the outcome, the wait is over.
                    let _ = self.install_locked(release).await;
                    return;
                }
                Ok(Some(reason)) => self.set(UpdateState::WaitingForIdle {
                    release: release.clone(),
                    reason: Some(reason),
                }),
                Err(why) => self.set(UpdateState::WaitingForIdle {
                    release: release.clone(),
                    reason: Some(why),
                }),
            }
        }
    }

    /// The install, with the operation lock held. On a refusal the update
    /// is offered again.
    async fn install_locked(&self, release: Release) -> Result<UpdateStatus, UiError> {
        let Some(key) = self.inner.config.key.clone() else {
            return Err(refused(
                "not_set_up",
                "Updates are not set up in this build.",
            ));
        };
        if self.inner.started.load(Ordering::SeqCst) {
            return Err(refused(
                "update_in_progress",
                "The update is already being installed.",
            ));
        }
        let available = UpdateState::Available {
            release: release.clone(),
        };
        if let Some(why) = self.busy_line().await {
            self.set(available);
            return Err(refused("printer_active", why));
        }

        self.set(UpdateState::Downloading {
            release: release.clone(),
        });
        let bytes = match self.inner.source.download(&release).await {
            Ok(bytes) => bytes,
            Err(e) => {
                tracing::warn!(error = %e, "the update could not be downloaded");
                self.set(available);
                return Err(refused(
                    "download_failed",
                    "The update could not be downloaded. Try again later.",
                ));
            }
        };
        if let Err(e) = key.verify_installer(&bytes, &release.signature, &release.version) {
            // Ignored: never run, and no longer offered.
            tracing::warn!(version = %release.version, error = %e, "a downloaded update did not verify; it is not installed");
            let message = format!(
                "The download of version {} was ignored: {e}.",
                release.version
            );
            self.set(UpdateState::CouldNotCheck {
                message: message.clone(),
            });
            return Err(refused("bad_signature", message));
        }
        // Again, right before anything stops: a print may have started
        // during the download.
        if let Some(why) = self.busy_line().await {
            self.set(available);
            return Err(refused("printer_active", why));
        }

        self.set(UpdateState::Installing {
            release: release.clone(),
        });
        self.inner.started.store(true, Ordering::SeqCst);
        tracing::info!(version = %release.version, "installing an update: stopping the server and the bridge");
        self.inner.machine.shut_down().await;
        tracing::info!(version = %release.version, "starting the installer");
        match self.inner.source.install(&release, bytes) {
            Ok(()) => Ok(self.status()),
            Err(e) => {
                tracing::error!(error = %e, "the installer could not be started");
                let message =
                    "The update could not be installed. Refab is starting again as it was."
                        .to_owned();
                self.set(UpdateState::NotInstalled {
                    message: message.clone(),
                });
                Err(refused("install_failed", message))
            }
        }
    }

    /// The refusal line when something is active (or cannot be told).
    async fn busy_line(&self) -> Option<String> {
        match self.inner.machine.busy().await {
            Ok(None) => None,
            Ok(Some(reason)) => Some(format!(
                "{reason} The update installs only while no printer is in use: choose Install when idle."
            )),
            Err(why) => Some(format!("{why} The update was not installed.")),
        }
    }

    /// The automatic checks: `first_check` after start-up (or after the
    /// setting is turned on), then every `every`, only while `Check for
    /// updates daily` is on. Without a key nothing is scheduled.
    pub fn spawn_schedule(&self) -> Option<JoinHandle<()>> {
        self.inner.config.key.as_ref()?;
        let me = self.clone();
        Some(tokio::spawn(async move { me.schedule().await }))
    }

    async fn schedule(&self) {
        let timing = self.inner.config.timing.clone();
        let mut daily = self.inner.daily.subscribe();
        loop {
            // Off: wait until it is turned on.
            if !*daily.borrow_and_update() {
                if daily.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let mut due = Instant::now() + timing.first_check;
            loop {
                tokio::select! {
                    () = tokio::time::sleep_until(due) => {
                        if !*daily.borrow() {
                            break;
                        }
                        self.check_now().await;
                        due = Instant::now() + timing.every;
                    }
                    changed = daily.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        if !*daily.borrow_and_update() {
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_reads_as_the_window_expects() {
        let release = Release {
            version: "0.2.0".into(),
            notes: "Faster".into(),
            pub_date: None,
            url: "https://example.invalid/x.exe".into(),
            signature: "sig".into(),
        };
        let status = UpdateStatus {
            version: "0.1.0".into(),
            state: UpdateState::Available { release },
            check_daily: true,
            last_checked_ms: Some(5),
        };
        let v = serde_json::to_value(&status).unwrap();
        assert_eq!(v["state"], "available");
        assert_eq!(v["release"]["version"], "0.2.0");
        // The URL and the signature stay in Rust.
        assert!(v["release"].get("url").is_none());
        assert!(v["release"].get("signature").is_none());
    }
}
