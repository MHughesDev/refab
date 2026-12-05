//! The scan engine (P1-26; ADR-0043; `worker-protocol.md`, "Adding,
//! updating and removing it"; `desktop-app.md`, Settings › Scanning): the
//! tray adds the engine pack from this version's GitHub release by itself
//! the first time a scan or a design from photos needs it (W-11, ADR-0060:
//! [`ScanEngine::add_if_wanted`]), updates it and removes it, each on a
//! person's press, never while a scan runs, and with no administrator
//! prompt.
//!
//! - [`BuiltIn`]: the file name, size and SHA-256 built into this app at
//!   compile time; the only thing the tray trusts. None in a development
//!   build, which then offers no download. The URL is made from them, the
//!   app's version and the build's repository, nothing else.
//! - [`download`]: the download, its size checked before the body and its
//!   SHA-256 while it streams; nothing is opened that does not match.
//! - [`unpack`]: the zip into a staging folder, every entry checked.
//! - [`check`]: `engine.json` and every program against the firewall
//!   rules' list.
//! - [`folder`]: `<install>\engines\`: what is installed, and the move into
//!   place (one rename, with the old pack put back on a failure).
//! - [`ScanEngine`]: one action at a time, with its progress, over the
//!   server's hold and reload ([`EngineServer`]).
//!
//! Everything but the shell's commands is plain Rust, tested on every
//! platform against temporary folders and a local HTTP server.

pub mod check;
pub mod download;
pub mod folder;
pub mod unpack;

mod built_in;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;

pub use built_in::{MAX_PACK_BYTES, check_built_in, pack_file_name};

use crate::commands::UiError;
use crate::http::{ApiError, TrayClient};

/// This app's version: the release the pack comes from.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The engine pack's programs, in `<install>\engines\alicevision\bin\`,
/// without `.exe`: exactly `tools/engine-pack/pack.toml`'s `programs`, the
/// list the workers' firewall rules cover (`services/api/src/workers/
/// firewall.rs`, `ENGINE_PROGRAMS`). `tests/engine_pack.rs` holds the three
/// equal.
pub const ENGINE_PROGRAMS: &[&str] = &[
    "aliceVision_cameraInit",
    "aliceVision_featureExtraction",
    "aliceVision_imageMatching",
    "aliceVision_featureMatching",
    "aliceVision_tracksBuilding",
    "aliceVision_relativePoseEstimating",
    "aliceVision_sfmBootstrapping",
    "aliceVision_sfmExpanding",
    "aliceVision_incrementalSfM",
    "aliceVision_sfmColorizing",
    "aliceVision_sfmTransform",
    "aliceVision_intrinsicsTransforming",
    "aliceVision_exportImages",
    "aliceVision_prepareDenseScene",
    "aliceVision_depthMapEstimation",
    "aliceVision_depthMapFiltering",
    "aliceVision_meshing",
    "aliceVision_meshFiltering",
    "aliceVision_texturing",
    "aliceVision_hardwareResources",
];

/// The hosts a download may be sent to or redirected to: GitHub's release
/// download and its release-asset hosts.
pub const ALLOWED_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// At most this many redirects.
pub const MAX_REDIRECTS: usize = 5;

/// The engine pack this build offers: the values `release.yml` built in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltIn {
    /// `Refab_X.Y.Z_engine-pack.zip`.
    pub file: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its SHA-256, 64 lower-case hex digits.
    pub sha256: String,
}

impl BuiltIn {
    /// The values built into this app, if any (`build.rs` has checked
    /// them; a value it let through that fails here gives none).
    pub fn from_build() -> Option<BuiltIn> {
        Self::from_values(
            option_env!("REFAB_ENGINE_PACK_FILE"),
            option_env!("REFAB_ENGINE_PACK_SIZE"),
            option_env!("REFAB_ENGINE_PACK_SHA256"),
            APP_VERSION,
        )
        .unwrap_or_else(|why| {
            tracing::error!(%why, "the engine pack's built-in values are bad: none offered");
            None
        })
    }

    /// The values for `version`, checked as `build.rs` checks them.
    pub fn from_values(
        file: Option<&str>,
        size: Option<&str>,
        sha256: Option<&str>,
        version: &str,
    ) -> Result<Option<BuiltIn>, String> {
        Ok(
            check_built_in(file, size, sha256, version)?.map(|(file, size, sha256)| BuiltIn {
                file,
                size,
                sha256,
            }),
        )
    }

    /// Where this build's pack is: this version's release of the build's
    /// repository (the updater's, `REFAB_UPDATE_REPOSITORY` or Refab's own).
    pub fn url(&self) -> String {
        pack_url(
            crate::updater::release::repository(),
            APP_VERSION,
            &self.file,
        )
    }
}

/// `https://github.com/<repo>/releases/download/v<version>/<file>`.
pub fn pack_url(repository: &str, version: &str, file: &str) -> String {
    format!("https://github.com/{repository}/releases/download/v{version}/{file}")
}

/// A download may go to (or be redirected to) `url`: `https`, the default
/// port, one of [`ALLOWED_HOSTS`], no user name or password.
pub fn redirect_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|h| ALLOWED_HOSTS.contains(&h))
}

/// The HTTPS client for the download: GitHub's hosts only (each redirect
/// checked, at most [`MAX_REDIRECTS`]), no `Referer`, no cookies, the link's
/// TLS set-up (Windows' certificate store), a stall of 60 s ends it.
pub fn download_client() -> reqwest::Client {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else if redirect_allowed(attempt.url()) {
            attempt.follow()
        } else {
            attempt.error("a redirect away from GitHub")
        }
    });
    let builder = reqwest::Client::builder()
        .https_only(true)
        .redirect(policy)
        .referer(false)
        .user_agent("Refab")
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(download::STALL);
    let builder = match refab_bridge_core::link::cloud::tls_config() {
        Ok(tls) => builder.tls_backend_preconfigured(tls),
        Err(e) => {
            tracing::warn!(error = %e, "no TLS set-up for the scan engine's download");
            builder
        }
    };
    builder
        .build()
        .expect("the scan engine's HTTP client builds")
}

/// Why an action did not happen (or did not finish). The pack that was
/// there is still there, or none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackError {
    /// `not_offered`, `busy`, `installed`, `not_installed`, `mismatch`,
    /// `unreachable`, `bad_pack`, `scan_running`, `server_down`, `io`.
    pub code: &'static str,
    /// One line for the person.
    pub message: String,
}

impl PackError {
    /// An error with its line.
    pub fn new(code: &'static str, message: impl Into<String>) -> PackError {
        PackError {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn io(what: &str, e: &std::io::Error) -> PackError {
        PackError::new("io", format!("{what}: {e}"))
    }
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<PackError> for UiError {
    fn from(e: PackError) -> UiError {
        UiError {
            code: e.code.into(),
            message: e.message,
        }
    }
}

/// The server's side: hold the engine while the folder changes, then read
/// the manifest again (`POST /v1/compute/engine/hold`, `/reload`); and,
/// from W-11, whether a need wants the engine and the download's progress
/// for whoever asked (`GET /v1/compute`, `PUT /v1/compute/engine/progress`).
pub trait EngineServer: Send + Sync {
    /// Hold the engine: refused (`scan_running`) while a scan runs.
    fn hold(&self) -> impl Future<Output = Result<(), ApiError>> + Send;
    /// Read the manifest again; ends the hold.
    fn reload(&self) -> impl Future<Output = Result<(), ApiError>> + Send;
    /// A scan or a design from photos wants the engine.
    fn wanted(&self) -> impl Future<Output = Result<bool, ApiError>> + Send;
    /// The download's progress (`{step, done, total}`), or its end
    /// (`{step: "done"}`, `{step: "failed", message}`).
    fn progress(
        &self,
        report: serde_json::Value,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;
}

impl EngineServer for TrayClient {
    async fn hold(&self) -> Result<(), ApiError> {
        self.engine_hold().await
    }

    async fn reload(&self) -> Result<(), ApiError> {
        self.engine_reload().await
    }

    async fn wanted(&self) -> Result<bool, ApiError> {
        self.engine_wanted().await
    }

    async fn progress(&self, report: serde_json::Value) -> Result<(), ApiError> {
        self.engine_progress(report).await
    }
}

/// How often the tray reads whether the engine is wanted (W-11).
pub const WANTED_POLL: std::time::Duration = std::time::Duration::from_secs(10);

/// How often a download the tray started by itself reports its progress.
pub const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// What a press asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// `Add the scan engine`.
    Add,
    /// `Update the scan engine`.
    Update,
    /// `Remove the scan engine`.
    Remove,
}

/// Where an action is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Downloading (`done` of `total` bytes).
    Downloading,
    /// Unpacking and checking.
    Checking,
    /// Moving into place (or out, for a removal).
    Moving,
}

/// An action that is running.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Working {
    /// What.
    pub action: Action,
    /// Where it is.
    pub step: Step,
    /// Bytes downloaded so far.
    pub done: u64,
    /// The download's size.
    pub total: u64,
}

/// How the last action ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LastOutcome {
    /// It did what was asked.
    pub ok: bool,
    /// The line to show.
    pub message: String,
}

/// The installed pack, as Settings › Scanning shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InstalledView {
    /// `engine.json`'s version.
    pub version: String,
    /// It came from this build's file (its `refab-pack.json` names the
    /// built-in SHA-256).
    pub from_this_build: bool,
}

/// `scan_engine`, the window's read (no secret, no path).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EngineStatus {
    /// This build offers a pack (it has the built-in values).
    pub offered: bool,
    /// The release file's name.
    pub file: Option<String>,
    /// Its size in bytes: the download's size.
    pub size: Option<u64>,
    /// The pack installed now, if any.
    pub installed: Option<InstalledView>,
    /// `Update the scan engine` is offered.
    pub update_offered: bool,
    /// The action running, if any.
    pub working: Option<Working>,
    /// How the last action ended, until the next starts.
    pub last: Option<LastOutcome>,
}

#[derive(Default)]
struct JobState {
    working: Option<(Action, Step)>,
    last: Option<LastOutcome>,
}

/// The scan engine of one install: one action at a time.
pub struct ScanEngine {
    engines: folder::EnginesDir,
    built_in: Option<BuiltIn>,
    url: String,
    http: reqwest::Client,
    job: Mutex<JobState>,
    done: AtomicU64,
}

impl std::fmt::Debug for ScanEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScanEngine")
            .field("engines", &self.engines)
            .field("built_in", &self.built_in)
            .finish_non_exhaustive()
    }
}

impl ScanEngine {
    /// The scan engine of the install in `install_dir` (the folder holding
    /// the tray's program): this build's values, this version's release
    /// URL, the GitHub-only client.
    pub fn for_install(install_dir: &Path) -> ScanEngine {
        let built_in = BuiltIn::from_build();
        let url = built_in.as_ref().map(BuiltIn::url).unwrap_or_default();
        ScanEngine::with_source(install_dir, built_in, url, download_client())
    }

    /// The same with the values, the URL and the client given (tests: a
    /// local HTTP server). The shell uses [`ScanEngine::for_install`].
    pub fn with_source(
        install_dir: &Path,
        built_in: Option<BuiltIn>,
        url: String,
        http: reqwest::Client,
    ) -> ScanEngine {
        ScanEngine {
            engines: folder::EnginesDir::new(install_dir),
            built_in,
            url,
            http,
            job: Mutex::new(JobState::default()),
            done: AtomicU64::new(0),
        }
    }

    /// The URL a download is read from.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// `<install>\engines\`.
    pub fn engines_dir(&self) -> &Path {
        self.engines.root()
    }

    /// What Settings › Scanning shows.
    pub fn status(&self) -> EngineStatus {
        let installed = self.engines.installed();
        let job = self.job.lock().expect("scan engine lock");
        let installed_view = installed.as_ref().map(|i| InstalledView {
            version: i.version.clone(),
            from_this_build: self
                .built_in
                .as_ref()
                .is_some_and(|b| i.sha256.as_deref() == Some(b.sha256.as_str())),
        });
        let update_offered =
            self.built_in.is_some() && installed_view.as_ref().is_some_and(|i| !i.from_this_build);
        EngineStatus {
            offered: self.built_in.is_some(),
            file: self.built_in.as_ref().map(|b| b.file.clone()),
            size: self.built_in.as_ref().map(|b| b.size),
            installed: installed_view,
            update_offered,
            working: job.working.map(|(action, step)| Working {
                action,
                step,
                done: self.done.load(Ordering::Relaxed),
                total: self.built_in.as_ref().map_or(0, |b| b.size),
            }),
            last: job.last.clone(),
        }
    }

    fn step(&self, step: Step) {
        if let Some(w) = self.job.lock().expect("scan engine lock").working.as_mut() {
            w.1 = step;
        }
    }

    /// Check that `action` can start now, and mark it running.
    fn begin(&self, action: Action) -> Result<(), PackError> {
        let installed = self.engines.installed().is_some();
        let mut job = self.job.lock().expect("scan engine lock");
        if job.working.is_some() {
            return Err(PackError::new(
                "busy",
                "The scan engine is already being changed.",
            ));
        }
        match action {
            Action::Add | Action::Update if self.built_in.is_none() => {
                return Err(PackError::new(
                    "not_offered",
                    "This build of Refab does not offer the scan engine. Each release on GitHub has it.",
                ));
            }
            Action::Add if installed => {
                return Err(PackError::new(
                    "installed",
                    "The scan engine is already added.",
                ));
            }
            Action::Update | Action::Remove if !installed => {
                return Err(PackError::new(
                    "not_installed",
                    "The scan engine is not added.",
                ));
            }
            _ => {}
        }
        job.working = Some((
            action,
            if action == Action::Remove {
                Step::Moving
            } else {
                Step::Downloading
            },
        ));
        job.last = None;
        self.done.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn finish(&self, outcome: &Result<String, PackError>) {
        let mut job = self.job.lock().expect("scan engine lock");
        job.working = None;
        job.last = Some(match outcome {
            Ok(line) => LastOutcome {
                ok: true,
                message: line.clone(),
            },
            Err(e) => LastOutcome {
                ok: false,
                message: e.message.clone(),
            },
        });
    }

    /// Start `action` in the background (the shell's commands, after the
    /// press): refused at once when it cannot start; otherwise the status,
    /// with the action running. `server` is the running server's client.
    pub fn start<S: EngineServer + 'static>(
        self: &Arc<Self>,
        action: Action,
        server: Option<S>,
    ) -> Result<EngineStatus, PackError> {
        self.begin(action)?;
        let engine = self.clone();
        tokio::spawn(async move {
            let outcome = engine.perform(action, server.as_ref()).await;
            engine.log(action, &outcome);
            engine.finish(&outcome);
        });
        Ok(self.status())
    }

    /// W-11 (ADR-0060 item 3): when a scan or a design from photos wants
    /// the engine, no pack is installed, this build offers one and nothing
    /// runs, the same `Add` as the press, without one; its progress goes to
    /// the server for whoever asked, and its end clears the want (a failed
    /// download waits for the next need). `None` when nothing was started.
    /// Reading never downloads anything by itself.
    pub async fn add_if_wanted<S: EngineServer>(
        &self,
        server: &S,
    ) -> Option<Result<String, PackError>> {
        {
            let job = self.job.lock().expect("scan engine lock");
            if self.built_in.is_none() || job.working.is_some() {
                return None;
            }
        }
        if self.engines.installed().is_some() || !server.wanted().await.unwrap_or(false) {
            return None;
        }
        tracing::info!("the scan engine is wanted: adding it");
        let run = self.run(Action::Add, Some(server));
        tokio::pin!(run);
        let outcome = loop {
            tokio::select! {
                outcome = &mut run => break outcome,
                () = tokio::time::sleep(PROGRESS_EVERY) => {
                    if let Some(w) = self.status().working {
                        let _ = server
                            .progress(serde_json::json!({
                                "step": w.step,
                                "done": w.done,
                                "total": w.total,
                            }))
                            .await;
                    }
                }
            }
        };
        let end = match &outcome {
            Ok(_) => serde_json::json!({"step": "done"}),
            Err(e) => serde_json::json!({"step": "failed", "message": e.message}),
        };
        if let Err(e) = server.progress(end).await {
            tracing::warn!(code = %e.code, "the scan engine's end was not reported");
        }
        Some(outcome)
    }

    /// Run `action` to its end: the line to show, or why not.
    pub async fn run<S: EngineServer>(
        &self,
        action: Action,
        server: Option<&S>,
    ) -> Result<String, PackError> {
        self.begin(action)?;
        let outcome = self.perform(action, server).await;
        self.log(action, &outcome);
        self.finish(&outcome);
        outcome
    }

    fn log(&self, action: Action, outcome: &Result<String, PackError>) {
        match outcome {
            Ok(_) => tracing::info!(?action, "the scan engine was changed"),
            Err(e) => {
                tracing::warn!(?action, code = e.code, reason = %e.message, "the scan engine was not changed")
            }
        }
    }

    async fn perform<S: EngineServer>(
        &self,
        action: Action,
        server: Option<&S>,
    ) -> Result<String, PackError> {
        let server = server.ok_or_else(|| {
            PackError::new(
                "server_down",
                "The Refab server is not running, so nothing was changed.",
            )
        })?;
        let engines = self.engines.clone();
        blocking(move || engines.clean_leftovers()).await?;
        if action == Action::Remove {
            hold(server).await?;
            let engines = self.engines.clone();
            let taken = blocking(move || engines.take_out()).await;
            let reloaded = server.reload().await;
            let old = taken?;
            if let Some(old) = old {
                let _ = blocking(move || remove_all(&old)).await;
            }
            reloaded.map_err(reload_failed)?;
            return Ok("The scan engine is removed.".into());
        }
        let built_in = self.built_in.clone().ok_or_else(|| {
            PackError::new(
                "not_offered",
                "This build of Refab does not offer the scan engine.",
            )
        })?;
        let staging = self.prepare(&built_in).await?;
        let placed = self.place(server, &staging).await;
        if staging.exists() {
            let staged = staging.clone();
            let _ = blocking(move || remove_all(&staged)).await;
        }
        placed?;
        Ok(match action {
            Action::Update => "The scan engine is updated.".into(),
            _ => "The scan engine is added.".into(),
        })
    }

    /// Download, unpack and check: the staging folder, ready to move.
    async fn prepare(&self, built_in: &BuiltIn) -> Result<PathBuf, PackError> {
        let engines = self.engines.clone();
        blocking(move || {
            std::fs::create_dir_all(engines.root())
                .map_err(|e| PackError::io("cannot make the engines folder", &e))
        })
        .await?;
        let partial = self.engines.fresh(".download-", ".partial");
        download::download(&self.http, &self.url, built_in, &partial, &self.done).await?;
        self.step(Step::Checking);
        let staging = self.engines.fresh(".staging-", "");
        let (zip, dir, record) = (partial.clone(), staging.clone(), built_in.clone());
        let checked = blocking(move || {
            unpack::unpack(&zip, &dir, unpack::Limits::default())?;
            check::check_pack(&dir)?;
            folder::write_record(&dir, &record)
        })
        .await;
        let _ = std::fs::remove_file(&partial);
        if let Err(e) = checked {
            let dir = staging.clone();
            let _ = blocking(move || remove_all(&dir)).await;
            return Err(e);
        }
        Ok(staging)
    }

    /// Hold, move into place, reload.
    async fn place<S: EngineServer>(&self, server: &S, staging: &Path) -> Result<(), PackError> {
        self.step(Step::Moving);
        hold(server).await?;
        let (engines, staged) = (self.engines.clone(), staging.to_owned());
        let moved = blocking(move || engines.put_in_place(&staged, &mut folder::rename)).await;
        let reloaded = server.reload().await;
        if let Ok(Some(old)) = &moved {
            let old = old.clone();
            let _ = blocking(move || remove_all(&old)).await;
        }
        moved?;
        reloaded.map_err(reload_failed)
    }
}

async fn hold<S: EngineServer>(server: &S) -> Result<(), PackError> {
    server.hold().await.map_err(|e| match e.code.as_str() {
        "scan_running" => PackError::new(
            "scan_running",
            "A scan is running. Try again once it is done.",
        ),
        "unreachable" => PackError::new(
            "server_down",
            "The Refab server is not running, so nothing was changed.",
        ),
        _ => PackError::new(
            "server_down",
            format!(
                "The Refab server did not let the scan engine change: {}",
                e.message
            ),
        ),
    })
}

fn reload_failed(e: ApiError) -> PackError {
    PackError::new(
        "server_down",
        format!(
            "The scan engine's folder changed, but the Refab server did not read it again ({}). Restart Refab to use it.",
            e.message
        ),
    )
}

fn remove_all(path: &Path) -> Result<(), PackError> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::io("cannot remove an old folder", &e)),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, PackError> + Send + 'static,
) -> Result<T, PackError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| PackError::new("io", "the scan engine's work stopped"))?
}

/// A random name part: 16 hex digits.
pub(crate) fn random_hex() -> String {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).expect("the OS random source");
    hex(&bytes)
}

/// Lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
