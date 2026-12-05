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
//! - **When it checks:** 10 minutes after start-up, then once a day (a
//!   stored `check_daily: false` from before W-11 is honoured,
//!   [`settings`]); and on `Check now`.
//! - **What the person sees:** one status line ([`UpdateStatus`]), in the
//!   PC panel and Settings → Updates.
//! - **When it installs (W-11, ADR-0060):** by itself, when
//!   `bridge.auto_update` is on ([`Machine::auto_update`], the server's
//!   `GET /v1/upkeep`): a signed newer version waits until nothing is active
//!   and no job is waiting or under way ([`machine`]: never mid-print, never
//!   while an approval or a bed-clear confirmation is pending), then
//!   installs once. When either cannot be read, nothing is installed and it
//!   looks again. With `bridge.auto_update` off nothing installs by itself.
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

    /// `bridge.auto_update` (W-11): whether updates install by themselves,
    /// or an error when it cannot be read (then nothing is installed).
    fn auto_update(&self) -> BoxFut<'_, Result<bool, String>>;

    /// Ask the server to shut down cleanly (it finishes its writes and
    /// exits) and stop the bridge (it disconnects the printers without
    /// sending anything). Returns once both have stopped.
    fn shut_down(&self) -> BoxFut<'_, ()>;
}

/// When checks run and how often a waiting install looks again.
#[derive(Clone, Debug)]
pub struct UpdateTiming {
    /// After start-up.
    pub first_check: Duration,
    /// Then this often.
    pub every: Duration,
    /// How often a waiting update looks at the printers and the jobs.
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
    /// A newer version, not installing by itself: `bridge.auto_update` is
    /// off, or the last try ended (a failed download waits for the next
    /// check).
    Available {
        /// The release.
        release: Release,
    },
    /// Installing by itself once nothing is active and no job waits.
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
    /// `Check for updates daily` as stored (no longer shown; W-11).
    pub check_daily: bool,
    /// `bridge.auto_update` as last read (W-11): `false` shows `Updates
    /// are off`.
    pub auto_update: bool,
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
    /// `bridge.auto_update` as last read.
    auto: AtomicBool,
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
                auto: AtomicBool::new(true),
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
            auto_update: self.inner.auto.load(Ordering::SeqCst),
            last_checked_ms: *self
                .inner
                .last_checked
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        }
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
                    self.set(UpdateState::Available {
                        release: release.clone(),
                    });
                    *self
                        .inner
                        .last_checked
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(now_ms());
                    // W-11: it installs by itself once nothing is active.
                    self.begin_wait(release).await;
                    return self.status();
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

    /// A signed newer version was found (the operation lock held): with
    /// `bridge.auto_update` on, wait until nothing is active, then install
    /// once; off, offer it only. When the setting cannot be read, it waits
    /// and reads it again.
    async fn begin_wait(&self, release: Release) {
        let reason = match self.inner.machine.auto_update().await {
            Ok(false) => {
                self.inner.auto.store(false, Ordering::SeqCst);
                tracing::info!(version = %release.version, "an update is available; updates are off");
                return;
            }
            Ok(true) => {
                self.inner.auto.store(true, Ordering::SeqCst);
                self.inner.machine.busy().await.unwrap_or_else(Some)
            }
            Err(why) => Some(why),
        };
        self.set(UpdateState::WaitingForIdle {
            release: release.clone(),
            reason,
        });
        tracing::info!(version = %release.version, "the update installs by itself when no printer is in use");
        if let Some(old) = self
            .inner
            .waiter
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            old.abort();
        }
        let me = self.clone();
        let task = tokio::spawn(async move { me.wait_then_install(release).await });
        *self.inner.waiter.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
    }

    async fn wait_then_install(&self, release: Release) {
        let waiting = |reason: Option<String>| UpdateState::WaitingForIdle {
            release: release.clone(),
            reason,
        };
        loop {
            tokio::time::sleep(self.inner.config.timing.idle_poll).await;
            let _op = self.inner.op.lock().await;
            if !matches!(self.state(), UpdateState::WaitingForIdle { .. }) {
                return;
            }
            match self.inner.machine.auto_update().await {
                Ok(true) => self.inner.auto.store(true, Ordering::SeqCst),
                Ok(false) => {
                    // Turned off while it waited: offered only.
                    self.inner.auto.store(false, Ordering::SeqCst);
                    self.set(UpdateState::Available {
                        release: release.clone(),
                    });
                    return;
                }
                Err(why) => {
                    self.set(waiting(Some(why)));
                    continue;
                }
            }
            match self.inner.machine.busy().await {
                Ok(None) => match self.install_locked(release.clone()).await {
                    Ok(_) => return,
                    // Something became active (a print during the
                    // download): wait again.
                    Err(e) if e.code == "printer_active" => self.set(waiting(Some(e.message))),
                    // Any other end: the wait is over (the state says why).
                    Err(_) => return,
                },
                Ok(Some(reason)) => self.set(waiting(Some(reason))),
                Err(why) => self.set(waiting(Some(why))),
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

    /// Why it must wait (something active, a job waiting, or it cannot be
    /// told).
    async fn busy_line(&self) -> Option<String> {
        match self.inner.machine.busy().await {
            Ok(None) => None,
            Ok(Some(reason)) => Some(reason),
            Err(why) => Some(why),
        }
    }

    /// The automatic checks: `first_check` after start-up, then every
    /// `every`, unless a stored `check_daily: false` from before W-11 says
    /// not to. Without a key nothing is scheduled.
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
            auto_update: true,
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
