//! The worker host (`worker-protocol.md`, "A run's life", "Limits", "Job
//! folder", "Retries and idempotency"): runs asked for by a service, queued
//! in their lane, each attempt a separate process in its own run folder,
//! outputs checked and stored, failures retried by the table, and every run
//! and attempt recorded in SQLite.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use refab_protocol::Timestamp;
use refab_protocol::worker::{
    CancelReason, Engine, ErrorCode, Gpu, JsonObject, Limits, Progress, Run, RunId, RunPath,
    RunResult, Task, TaskData, TaskParams, Tier, Version, Warning,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, broadcast, mpsc, watch};

use super::attempt::{AttemptEnd, AttemptEvent, AttemptSpec, Failure, Timing, run_attempt};
use super::compute::{self, ComputeStatus, Detection, WorkersView};
use super::detect::Detector;
use super::engine::EnginePack;
use super::engine_gate::{EngineGate, ScanRunning};
use super::firewall::{MISSING_MESSAGE, NetworkFence};
use super::limits::{self, Lane, MAX_OUTPUT_BYTES, MAX_QUEUED};
use super::tier::{self, Adapter, CudaNeeds, parse_tier, tier_str};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::clock::Clock;
use crate::db::{self, Db};
use crate::error::ServiceError;
use crate::files::FileStore;
use crate::ids;
use crate::principal::Person;

#[cfg(unix)]
use super::sys_unix as sys;
#[cfg(windows)]
use super::sys_windows as sys;

/// Detection takes at most this long; then the tier is `cpu`.
pub const DETECT_TIMEOUT: Duration = Duration::from_secs(5);
/// A failed attempt's folder is kept this long for diagnosis…
pub const KEEP_FAILED: Duration = Duration::from_secs(24 * 3600);
/// …and at most this many at a time.
pub const KEEP_FAILED_COUNT: usize = 5;
/// Worker logs are kept this long.
pub const KEEP_LOGS: Duration = Duration::from_secs(7 * 24 * 3600);
/// Before a run starts, the disk keeps this much free beyond `disk_mb`.
pub const DISK_RESERVE_MB: u64 = 1024;
/// At most this many attempts of one run (the first and two retries).
pub const MAX_ATTEMPTS: u32 = 3;
/// On server stop, running attempts get this long to answer `cancel`.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
/// The `draft` pipeline's working size, px on the long edge: what the CPU
/// run after a GPU failure gets (`photos-to-cad.md`, "Reconstruction").
pub const DRAFT_MAX_IMAGE_PX: u64 = 2000;

/// The worker program and its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerCommand {
    /// The program.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<String>,
}

impl WorkerCommand {
    /// The workers of the install in `install_dir` (`<install>\workers`,
    /// P1-05): the embeddable CPython with `-I -B -X utf8 -m refab_workers`.
    pub fn installed(install_dir: &Path) -> WorkerCommand {
        let python = install_dir.join("workers").join("python");
        let program = if cfg!(windows) {
            python.join("python.exe")
        } else {
            python.join("bin").join("python3")
        };
        WorkerCommand {
            program,
            args: ["-I", "-B", "-X", "utf8", "-m", "refab_workers"]
                .map(String::from)
                .to_vec(),
        }
    }
}

/// How the host is set up.
#[derive(Clone)]
pub struct HostConfig {
    /// The data folder: `work\` and `logs\workers\` are made in it.
    pub data_dir: PathBuf,
    /// The worker program.
    pub command: WorkerCommand,
    /// The engine pack's folder (`<install>\engines\alicevision`).
    pub engine_root: PathBuf,
    /// The waits.
    pub timing: Timing,
    /// The waits before the second and third attempts (10 s, 60 s).
    pub retry_delays: [Duration; 2],
    /// Lists the adapters.
    pub detector: Arc<dyn Detector>,
    /// Replaces every task's limits (tests only; never set in the product,
    /// where the limits are the spec's, in `limits`).
    pub limits: Option<Limits>,
    /// How a worker is kept off the network: Windows Firewall's rules,
    /// checked before every run (`worker-protocol.md`, "The firewall
    /// rules"); none on Linux and macOS.
    pub fence: NetworkFence,
}

impl HostConfig {
    /// The install's workers and engine pack, under `install_dir` (the
    /// folder holding the server's program), with the spec's waits.
    pub fn for_install(data_dir: &Path, install_dir: &Path, detector: Arc<dyn Detector>) -> Self {
        HostConfig {
            data_dir: data_dir.to_owned(),
            command: WorkerCommand::installed(install_dir),
            engine_root: install_dir.join("engines").join("alicevision"),
            timing: Timing::default(),
            retry_delays: [Duration::from_secs(10), Duration::from_secs(60)],
            detector,
            limits: None,
            fence: NetworkFence::for_install(install_dir),
        }
    }
}

/// An input file: one in the files store, copied to `path` under `in/`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputFile {
    /// `fil_…`.
    pub file_id: String,
    /// Where the worker finds it (`in/document.json`).
    pub path: RunPath,
}

/// One input of a run (`worker-protocol.md`, `run`'s `inputs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InputFiles {
    /// One file.
    File(InputFile),
    /// Files in order (a scan's photos).
    Files(Vec<InputFile>),
    /// Files by ID (a design's references).
    ById(BTreeMap<String, InputFile>),
}

impl InputFiles {
    fn each(&self) -> Vec<&InputFile> {
        match self {
            InputFiles::File(f) => vec![f],
            InputFiles::Files(list) => list.iter().collect(),
            InputFiles::ById(map) => map.values().collect(),
        }
    }
}

/// What a service asks for.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunRequest {
    /// The task.
    pub task: Task,
    /// Its inputs by name.
    pub inputs: BTreeMap<String, InputFiles>,
    /// Its params (for a reconstruction, without `pipeline`: the host
    /// chooses it).
    pub params: JsonObject,
    /// The design it belongs to, if any.
    #[serde(default)]
    pub design_id: Option<String>,
    /// `noop.echo` only (tests): its limits. Ignored for every other task.
    #[serde(default)]
    pub limits: Option<Limits>,
}

/// What the host decided for a run, kept with it.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Planned {
    request: RunRequest,
    tier: Tier,
    gpu: Option<Gpu>,
    cuda_index: Option<u32>,
    engine: Option<Engine>,
    limits: Limits,
    params: JsonObject,
    #[serde(default)]
    fallback_of: Option<RunId>,
}

/// Why a run was not queued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmitError {
    /// Too many runs wait (`busy`): try later.
    Busy,
    /// A scan needs the engine pack (`engine_missing`).
    EngineMissing,
    /// The request is not valid (`bad_request`).
    BadRequest(String),
    /// The server is stopping or the database failed, or the workers'
    /// firewall rules are missing (`unavailable`).
    Unavailable(String),
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubmitError::Busy => f.write_str("too many worker runs are waiting; try again later"),
            SubmitError::EngineMissing => f.write_str("the scan engine is not installed"),
            SubmitError::BadRequest(m) | SubmitError::Unavailable(m) => f.write_str(m),
        }
    }
}

impl From<SubmitError> for ServiceError {
    fn from(e: SubmitError) -> Self {
        match e {
            SubmitError::Busy => ServiceError::Conflict {
                code: "busy",
                message: e.to_string(),
            },
            SubmitError::EngineMissing => ServiceError::Conflict {
                code: "engine_missing",
                message: e.to_string(),
            },
            SubmitError::BadRequest(m) => ServiceError::BadRequest(m),
            SubmitError::Unavailable(m) => ServiceError::Unavailable(m),
        }
    }
}

/// A run's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Waiting for its lane (or its next attempt).
    Queued,
    /// Its process is starting.
    Starting,
    /// Its worker has its `run`.
    Running,
    /// Done, outputs stored.
    Succeeded,
    /// Ended with a code.
    Failed,
    /// Cancelled.
    Cancelled,
}

impl RunState {
    fn as_str(self) -> &'static str {
        match self {
            RunState::Queued => "queued",
            RunState::Starting => "starting",
            RunState::Running => "running",
            RunState::Succeeded => "succeeded",
            RunState::Failed => "failed",
            RunState::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Option<RunState> {
        Some(match s {
            "queued" => RunState::Queued,
            "starting" => RunState::Starting,
            "running" => RunState::Running,
            "succeeded" => RunState::Succeeded,
            "failed" => RunState::Failed,
            "cancelled" => RunState::Cancelled,
            _ => return None,
        })
    }

    /// Whether the run has ended.
    pub fn is_final(self) -> bool {
        matches!(
            self,
            RunState::Succeeded | RunState::Failed | RunState::Cancelled
        )
    }
}

/// An output kept in the files store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOutput {
    /// Its name in the task (`stl`, `render_iso`).
    pub name: String,
    /// `fil_…`.
    pub file_id: String,
    /// Its media type.
    pub media_type: String,
    /// Its SHA-256, hex.
    pub sha256: String,
    /// Its size.
    pub bytes: u64,
}

/// A run's `result` column: a succeeded run's outputs, data and warnings,
/// or a failed run's `detail`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    outputs: Vec<StoredOutput>,
    #[serde(default)]
    data: JsonObject,
    #[serde(default)]
    warnings: Vec<Warning>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<JsonObject>,
}

/// The largest failed run's `detail` kept, as JSON; a larger one is
/// dropped (`worker-protocol.md`, "A run's life").
pub const MAX_DETAIL_BYTES: usize = 64 * 1024;

/// A failed run's `detail` as it is kept: none when it is over
/// [`MAX_DETAIL_BYTES`] as JSON.
pub(crate) fn kept_detail(detail: Option<JsonObject>) -> Option<JsonObject> {
    detail.filter(|d| serde_json::to_vec(d).is_ok_and(|b| b.len() <= MAX_DETAIL_BYTES))
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunOutcome {
    /// The run.
    pub run_id: RunId,
    /// Its task.
    pub task: Task,
    /// The tier it ran on.
    pub tier: Tier,
    /// `succeeded`, `failed` or `cancelled`.
    pub state: RunState,
    /// The code of a run that did not succeed.
    pub code: Option<ErrorCode>,
    /// One sentence for people.
    pub message: Option<String>,
    /// The stored outputs.
    pub outputs: Vec<StoredOutput>,
    /// The task's data.
    pub data: Option<JsonObject>,
    /// The worker's warnings.
    pub warnings: Vec<Warning>,
    /// A failed run's `detail` from the worker (`worker-protocol.md`,
    /// "Errors"), at most [`MAX_DETAIL_BYTES`] as JSON. The worker's words:
    /// whoever shows it treats it as untrusted text.
    pub detail: Option<JsonObject>,
    /// How many attempts it took.
    pub attempts: u32,
    /// The workers' version.
    pub worker_version: Option<String>,
    /// After `gpu_failed`: the CPU run that took its place.
    pub fallback_run_id: Option<RunId>,
}

/// What people and services can follow.
#[derive(Clone, Debug)]
pub enum RunEvent {
    /// A state change.
    State {
        /// The run.
        run_id: RunId,
        /// Its design.
        design_id: Option<String>,
        /// The new state.
        state: RunState,
    },
    /// A `progress` message (the app gets at most one every 2 s per design;
    /// the service that passes them on keeps that pace).
    Progress {
        /// The run.
        run_id: RunId,
        /// Its design.
        design_id: Option<String>,
        /// The message.
        progress: Progress,
    },
    /// The run ended.
    Finished(Box<RunOutcome>),
}

struct Live {
    hash: String,
    /// A `photogrammetry.reconstruct` run: the engine pack may not change
    /// while it is in the table (`engine_gate`).
    scan: bool,
    design_id: Option<String>,
    state: RunState,
    cancel: watch::Sender<Option<CancelReason>>,
    done: watch::Receiver<Option<RunOutcome>>,
}

struct ComputeState {
    detecting: bool,
    detection: Detection,
    pinned: Option<Tier>,
    engine: Option<EnginePack>,
}

/// The worker host. One per server.
pub struct WorkerHost {
    db: Db,
    files: Arc<FileStore>,
    clock: Arc<dyn Clock>,
    config: HostConfig,
    runs: Mutex<HashMap<RunId, Live>>,
    heavy: Arc<Semaphore>,
    light: Arc<Semaphore>,
    events: broadcast::Sender<RunEvent>,
    compute: Mutex<ComputeState>,
    /// The engine pack's hold and the scans being submitted. Taken before
    /// `runs` when both are needed.
    engine_gate: Mutex<EngineGate>,
    /// The engine wanted on first need, and the tray's download (W-11).
    need: Mutex<super::engine_need::EngineNeed>,
    detected: watch::Sender<bool>,
    stopping: AtomicBool,
    total_memory_mb: Option<u64>,
}

fn unavailable(e: impl std::fmt::Display) -> SubmitError {
    SubmitError::Unavailable(format!("worker host: {e}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Canonical JSON: keys sorted at every level, no spaces.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), canonical_json(&map[k])))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

/// A run's input hash (`worker-protocol.md`, "Retries and idempotency").
pub fn input_hash(
    task: Task,
    params: &JsonObject,
    tier: Tier,
    engine: Option<&Engine>,
    worker_version: &str,
    input_sha: &BTreeMap<String, Value>,
) -> String {
    let value = json!({
        "task": task,
        "params": params,
        "tier": tier,
        "engine": engine.map(|e| json!({"name": e.name, "version": e.version})),
        "worker_version": worker_version,
        "inputs": input_sha,
    });
    hex(&Sha256::digest(canonical_json(&value).as_bytes()))
}

fn now_ts(clock: &dyn Clock) -> i64 {
    db::ts(clock.now())
}

fn system_time_ago(t: SystemTime) -> Duration {
    SystemTime::now().duration_since(t).unwrap_or_default()
}

impl WorkerHost {
    /// Start the host: make its folders, read the pin and the engine pack,
    /// queue again the runs a stop left (`interrupted`), and detect the
    /// tier in the background. Never fails for the hardware.
    pub async fn start(
        db: Db,
        files: Arc<FileStore>,
        clock: Arc<dyn Clock>,
        config: HostConfig,
    ) -> Result<Arc<WorkerHost>, String> {
        let work = config.data_dir.join("work");
        let logs = config.data_dir.join("logs").join("workers");
        for dir in [&work, &logs] {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let pinned: Option<(Option<String>,)> =
            sqlx::query_as("SELECT pinned_tier FROM worker_host WHERE singleton = 1")
                .fetch_optional(db.pool())
                .await
                .map_err(|e| e.to_string())?;
        let pinned = pinned.and_then(|(p,)| p).and_then(|p| parse_tier(&p));
        let engine = read_engine(&config.engine_root);
        let (detected, _) = watch::channel(false);
        let host = Arc::new(WorkerHost {
            db,
            files,
            clock,
            heavy: Arc::new(Semaphore::new(Lane::Heavy.width())),
            light: Arc::new(Semaphore::new(Lane::Light.width())),
            events: broadcast::channel(256).0,
            compute: Mutex::new(ComputeState {
                detecting: false,
                detection: Detection::default(),
                pinned,
                engine,
            }),
            engine_gate: Mutex::new(EngineGate::default()),
            need: Mutex::default(),
            detected,
            stopping: AtomicBool::new(false),
            total_memory_mb: sys::total_memory_mb(),
            runs: Mutex::new(HashMap::new()),
            config,
        });
        prune_folder(&logs, KEEP_LOGS, usize::MAX, &[]);
        if let Err(e) = host.check_fence(None).await {
            tracing::warn!(problems = %e, "the workers' firewall rules are not in place: designs and scans are refused until the installer adds them");
        }
        host.detect();
        host.resume_after_restart().await?;
        Ok(host)
    }

    /// Follow every run's states, progress and ends.
    pub fn subscribe(&self) -> broadcast::Receiver<RunEvent> {
        self.events.subscribe()
    }

    /// Check that the worker program, and for a photogrammetry run every
    /// program of its engine pack, has its firewall rule in place
    /// (`worker-protocol.md`, "The check before runs"). `Err` lists the
    /// problems, for the log.
    async fn check_fence(&self, engine: Option<&Engine>) -> Result<(), String> {
        let fence = self.config.fence.clone();
        if matches!(fence, NetworkFence::Unchecked) {
            return Ok(());
        }
        let worker = self.config.command.program.clone();
        let programs_dir = engine.map(|e| Path::new(&e.root).join(&e.programs_dir));
        tokio::task::spawn_blocking(move || fence.check(&worker, programs_dir.as_deref()))
            .await
            .unwrap_or_else(|e| Err(format!("the check stopped: {e}")))
    }

    // ------------------------------------------------------------ compute

    /// The compute status now.
    pub fn compute_status(&self) -> ComputeStatus {
        let workers = self.workers_view();
        // The firewall is read outside the compute lock (G-06: read only).
        let firewall = compute::firewall_of(&self.config.fence);
        let c = self.compute.lock().expect("compute lock");
        compute::status(
            c.detecting,
            &c.detection,
            c.pinned,
            c.engine.as_ref(),
            workers,
        )
        .with_firewall(firewall)
    }

    fn workers_view(&self) -> WorkersView {
        let runs = self.runs.lock().expect("runs lock");
        let count = |f: fn(RunState) -> bool| runs.values().filter(|l| f(l.state)).count() as u32;
        WorkersView {
            running: count(|s| matches!(s, RunState::Starting | RunState::Running)),
            queued: count(|s| s == RunState::Queued),
        }
    }

    /// Detect the tier again (and read the engine pack again), in the
    /// background; a detection already running is joined. Returns the
    /// status with `detecting: true`.
    pub fn detect(self: &Arc<Self>) -> ComputeStatus {
        let start = {
            let mut c = self.compute.lock().expect("compute lock");
            let start = !c.detecting;
            c.detecting = true;
            start
        };
        if start {
            self.detected.send_replace(false);
            let host = self.clone();
            tokio::spawn(async move { host.run_detection().await });
        }
        self.compute_status()
    }

    async fn run_detection(self: Arc<Self>) {
        let engine = read_engine(&self.config.engine_root);
        let detector = self.config.detector.clone();
        let listed = tokio::time::timeout(
            DETECT_TIMEOUT,
            tokio::task::spawn_blocking(move || detector.adapters()),
        )
        .await;
        let adapters = match listed {
            Ok(Ok(Ok(list))) => Ok(list),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(e)) => Err(format!("detection stopped: {e}")),
            Err(_) => Err("detection took longer than 5 s".into()),
        };
        let needs = engine.as_ref().and_then(|e| e.cuda).unwrap_or_default();
        let detection = detection_from(adapters, &needs, self.clock.now());
        if let Some(e) = &detection.error {
            tracing::warn!(error = %e, "GPU detection failed; scans use the CPU tier");
        }
        tracing::info!(tier = tier_str(detection.tier), "compute tier detected");
        {
            let mut c = self.compute.lock().expect("compute lock");
            c.detection = detection;
            c.engine = engine;
            c.detecting = false;
        }
        self.detected.send_replace(true);
    }

    /// A scan or a design from photos needs the engine (W-11): with no pack
    /// installed it is marked wanted, for the tray to download. Returns the
    /// download's progress, if it runs.
    pub fn want_engine(&self) -> Option<super::engine_need::Adding> {
        let installed = self.compute.lock().expect("compute lock").engine.is_some();
        let mut need = self.need.lock().expect("engine need lock");
        if !installed && !need.wanted {
            need.wanted = true;
            tracing::info!("the scan engine is wanted: the tray adds it");
        }
        need.adding.clone()
    }

    /// Whether the engine is wanted and how its download goes.
    pub fn engine_need(&self) -> super::engine_need::EngineNeed {
        self.need.lock().expect("engine need lock").clone()
    }

    /// The tray's report on the download (`PUT /v1/compute/engine/progress`).
    pub fn engine_progress(
        &self,
        progress: &super::engine_need::Progress,
    ) -> Result<super::engine_need::EngineNeed, super::engine_need::BadStep> {
        let mut need = self.need.lock().expect("engine need lock");
        need.report(progress)?;
        match progress.step.as_str() {
            "done" => tracing::info!("the scan engine was added"),
            "failed" => tracing::warn!(
                why = progress.message.as_deref().unwrap_or(""),
                "the scan engine could not be added; tried again at the next need"
            ),
            _ => {}
        }
        Ok(need.clone())
    }

    /// Hold the engine pack for the tray (`POST /v1/compute/engine/hold`):
    /// refused while a scan is queued, starting, running or being
    /// submitted; while held, new scans are refused `busy`.
    pub fn hold_engine(&self) -> Result<ComputeStatus, ScanRunning> {
        {
            let mut gate = self.engine_gate.lock().expect("engine gate lock");
            let live = self.scans_live();
            gate.hold(std::time::Instant::now(), live)?;
        }
        tracing::info!("the engine pack is held for the tray");
        Ok(self.compute_status())
    }

    /// Read the engine pack's manifest again and end the hold
    /// (`POST /v1/compute/engine/reload`); then detect again, since the
    /// manifest names what CUDA needs. Refused while a scan is in the table
    /// or being submitted.
    pub fn reload_engine(self: &Arc<Self>) -> Result<ComputeStatus, ScanRunning> {
        {
            let mut gate = self.engine_gate.lock().expect("engine gate lock");
            if gate.submitting() > 0 || self.scans_live() > 0 {
                return Err(ScanRunning);
            }
            let engine = read_engine(&self.config.engine_root);
            tracing::info!(
                installed = engine.is_some(),
                "the engine pack's manifest was read again"
            );
            self.compute.lock().expect("compute lock").engine = engine;
            gate.release();
        }
        Ok(self.detect())
    }

    /// Scans in the table (queued, starting or running).
    fn scans_live(&self) -> usize {
        self.runs
            .lock()
            .expect("runs lock")
            .values()
            .filter(|l| l.scan && !l.state.is_final())
            .count()
    }

    /// Wait until no detection runs.
    pub async fn detection_done(&self) {
        let mut rx = self.detected.subscribe();
        let _ = rx.wait_for(|done| *done).await;
    }

    /// Set or remove a person's pin (`PUT /v1/compute/pin`): only
    /// `other_gpu`, `cpu` or none. Logged as `compute.pin_changed`.
    pub async fn set_pin(
        &self,
        person: &Person,
        tier: Option<Tier>,
    ) -> Result<ComputeStatus, ServiceError> {
        if tier == Some(Tier::Cuda) {
            return Err(ServiceError::BadRequest(
                "the pin is other_gpu, cpu or null".into(),
            ));
        }
        let old = self.compute.lock().expect("compute lock").pinned;
        let mut tx = self.db.write().await?;
        sqlx::query("UPDATE worker_host SET pinned_tier = ? WHERE singleton = 1")
            .bind(tier.map(tier_str))
            .execute(&mut *tx)
            .await?;
        activity::record(
            &mut tx,
            Entry::new(ActorRef::from(person), "compute.pin_changed", Outcome::Ok)
                .subject("compute")
                .detail(json!({"old": old.map(tier_str), "new": tier.map(tier_str)})),
        )
        .await?;
        tx.commit().await?;
        self.compute.lock().expect("compute lock").pinned = tier;
        Ok(self.compute_status())
    }

    // ------------------------------------------------------------ runs

    /// Ask for a run. A run with the same input hash that is queued or
    /// running is joined; one that succeeded and whose outputs are still
    /// stored is reused. Otherwise a new run is queued (`busy` when 20
    /// already wait).
    pub async fn submit(self: &Arc<Self>, request: RunRequest) -> Result<RunId, SubmitError> {
        self.submit_planned(request, None).await
    }

    async fn submit_planned(
        self: &Arc<Self>,
        request: RunRequest,
        fallback_of: Option<RunId>,
    ) -> Result<RunId, SubmitError> {
        if self.stopping.load(Ordering::Relaxed) {
            return Err(SubmitError::Unavailable("the server is stopping".into()));
        }
        // A scan holds a ticket until its run is in the table, so the engine
        // pack cannot change under it; while the tray holds the engine, a new
        // scan waits like one for a full queue (`busy`).
        let _ticket = if request.task == Task::PhotogrammetryReconstruct {
            Some(ScanTicket::begin(self).ok_or(SubmitError::Busy)?)
        } else {
            None
        };
        let planned = self.plan(request, fallback_of).await?;
        if let Err(e) = self.check_fence(planned.engine.as_ref()).await {
            tracing::warn!(problems = %e, "a worker run was refused: the workers' firewall rules are not in place");
            return Err(SubmitError::Unavailable(MISSING_MESSAGE.into()));
        }
        let input_sha = self.input_hashes(&planned.request).await?;
        let version = self.worker_version().await?;
        let hash = input_hash(
            planned.request.task,
            &planned.params,
            planned.tier,
            planned.engine.as_ref(),
            &version,
            &input_sha,
        );
        if let Some(id) = self.reusable(&hash).await? {
            return Ok(id);
        }
        let run_id = RunId::parse(&ids::new_id("wrk")).expect("a fresh ULID is valid");
        {
            let runs = self.runs.lock().expect("runs lock");
            if let Some((id, _)) = runs
                .iter()
                .find(|(_, l)| l.hash == hash && !l.state.is_final())
            {
                return Ok(id.clone());
            }
            if runs
                .values()
                .filter(|l| l.state == RunState::Queued)
                .count()
                >= MAX_QUEUED
            {
                return Err(SubmitError::Busy);
            }
        }
        let request_json = serde_json::to_string(&planned).map_err(unavailable)?;
        sqlx::query(
            "INSERT INTO worker_runs (run_id, task, design_id, tier, input_hash, state, request, fallback_of, created_at)
             VALUES (?, ?, ?, ?, ?, 'queued', ?, ?, ?)",
        )
        .bind(run_id.as_str())
        .bind(planned.request.task.as_str())
        .bind(planned.request.design_id.as_deref())
        .bind(tier_str(planned.tier))
        .bind(&hash)
        .bind(&request_json)
        .bind(planned.fallback_of.as_ref().map(RunId::as_str))
        .bind(now_ts(&*self.clock))
        .execute(self.db.pool())
        .await
        .map_err(unavailable)?;
        self.launch(run_id.clone(), hash, planned, 1, 0);
        Ok(run_id)
    }

    /// Choose the tier, GPU, engine, pipeline and limits.
    async fn plan(
        &self,
        request: RunRequest,
        fallback_of: Option<RunId>,
    ) -> Result<Planned, SubmitError> {
        let mut params = request.params.clone();
        let (tier, gpu, cuda_index, engine) = if request.task == Task::PhotogrammetryReconstruct {
            // Scans wait for a detection that is running.
            self.detection_done().await;
            let c = self.compute.lock().expect("compute lock");
            let Some(pack) = c.engine.as_ref() else {
                return Err(SubmitError::EngineMissing);
            };
            let effective = if fallback_of.is_some() {
                Tier::Cpu
            } else {
                tier::effective(c.detection.tier, c.pinned)
            };
            let (pipeline, tier) = pack.choose(effective);
            params.insert("pipeline".into(), Value::from(pipeline.as_str()));
            let gpu = (tier != Tier::Cpu)
                .then(|| c.detection.gpu.clone())
                .flatten();
            let cuda_index = gpu
                .as_ref()
                .filter(|_| tier == Tier::Cuda)
                .map(|g| cuda_index(&c.detection.adapters, g));
            (
                tier,
                gpu.as_ref().map(tier::run_gpu),
                cuda_index,
                Some(pack.run_engine()),
            )
        } else {
            (Tier::Cpu, None, None, None)
        };
        TaskParams::parse(request.task, &params)
            .map_err(|e| SubmitError::BadRequest(format!("params for {}: {e}", request.task)))?;
        for (name, input) in &request.inputs {
            if name.is_empty() || input.each().iter().any(|f| !f.path.is_under("in")) {
                return Err(SubmitError::BadRequest(format!(
                    "input {name} must name paths under in/"
                )));
            }
        }
        let split = params.get("split").is_some_and(|v| !v.is_null());
        let limits = match (request.task, request.limits) {
            (Task::NoopEcho, Some(l)) => l,
            _ => self.config.limits.unwrap_or_else(|| {
                limits::default_limits(request.task, tier, self.total_memory_mb, split)
            }),
        };
        Ok(Planned {
            request,
            tier,
            gpu,
            cuda_index,
            engine,
            limits,
            params,
            fallback_of,
        })
    }

    /// Each input's SHA-256 as the hash takes it; an input that is not in
    /// the files store is refused.
    async fn input_hashes(
        &self,
        request: &RunRequest,
    ) -> Result<BTreeMap<String, Value>, SubmitError> {
        let mut out = BTreeMap::new();
        for (name, input) in &request.inputs {
            let value = match input {
                InputFiles::File(f) => Value::from(self.file_sha(&f.file_id).await?),
                InputFiles::Files(list) => {
                    let mut shas = Vec::new();
                    for f in list {
                        shas.push(Value::from(self.file_sha(&f.file_id).await?));
                    }
                    Value::Array(shas)
                }
                InputFiles::ById(map) => {
                    let mut shas = serde_json::Map::new();
                    for (id, f) in map {
                        shas.insert(id.clone(), Value::from(self.file_sha(&f.file_id).await?));
                    }
                    Value::Object(shas)
                }
            };
            out.insert(name.clone(), value);
        }
        Ok(out)
    }

    async fn file_sha(&self, file_id: &str) -> Result<String, SubmitError> {
        let row: Option<(String,)> = sqlx::query_as("SELECT sha256 FROM files WHERE file_id = ?")
            .bind(file_id)
            .fetch_optional(self.db.pool())
            .await
            .map_err(unavailable)?;
        match row {
            Some((sha,)) if self.files.dir().join(file_id).is_file() => Ok(sha),
            _ => Err(SubmitError::BadRequest(format!(
                "input file {file_id} not found"
            ))),
        }
    }

    async fn worker_version(&self) -> Result<String, SubmitError> {
        let (v,): (String,) =
            sqlx::query_as("SELECT worker_version FROM worker_host WHERE singleton = 1")
                .fetch_one(self.db.pool())
                .await
                .map_err(unavailable)?;
        Ok(v)
    }

    /// A succeeded run with this hash whose outputs are all still stored.
    async fn reusable(&self, hash: &str) -> Result<Option<RunId>, SubmitError> {
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT run_id, result FROM worker_runs WHERE input_hash = ? AND state = 'succeeded'
             ORDER BY finished_at DESC LIMIT 5",
        )
        .bind(hash)
        .fetch_all(self.db.pool())
        .await
        .map_err(unavailable)?;
        'runs: for (run_id, result) in rows {
            let stored: Stored = result
                .and_then(|r| serde_json::from_str(&r).ok())
                .unwrap_or_default();
            for o in &stored.outputs {
                let present: Option<(String,)> =
                    sqlx::query_as("SELECT file_id FROM files WHERE file_id = ?")
                        .bind(&o.file_id)
                        .fetch_optional(self.db.pool())
                        .await
                        .map_err(unavailable)?;
                if present.is_none() || !self.files.dir().join(&o.file_id).is_file() {
                    continue 'runs;
                }
            }
            if let Ok(id) = RunId::parse(&run_id) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Track a run and start its task.
    fn launch(
        self: &Arc<Self>,
        run_id: RunId,
        hash: String,
        planned: Planned,
        attempt: u32,
        interrupted: u32,
    ) {
        let (cancel, cancel_rx) = watch::channel(None);
        let (done_tx, done) = watch::channel(None);
        self.runs.lock().expect("runs lock").insert(
            run_id.clone(),
            Live {
                hash,
                scan: planned.request.task == Task::PhotogrammetryReconstruct,
                design_id: planned.request.design_id.clone(),
                state: RunState::Queued,
                cancel,
                done,
            },
        );
        let host = self.clone();
        tokio::spawn(async move {
            let outcome = host
                .clone()
                .drive(run_id.clone(), planned, attempt, interrupted, cancel_rx)
                .await;
            if let Some(outcome) = outcome {
                let _ = host
                    .events
                    .send(RunEvent::Finished(Box::new(outcome.clone())));
                done_tx.send_replace(Some(outcome));
            }
            host.runs.lock().expect("runs lock").remove(&run_id);
        });
    }

    /// Cancel a run (queued or running). A cancelled run is never retried.
    pub fn cancel(&self, run_id: &RunId, reason: CancelReason) -> bool {
        let runs = self.runs.lock().expect("runs lock");
        match runs.get(run_id) {
            Some(live) => {
                live.cancel.send_replace(Some(reason));
                true
            }
            None => false,
        }
    }

    /// Cancel every queued and running run of a design (abandoning it, or a
    /// person's cancel). Returns how many.
    pub fn cancel_design(&self, design_id: &str, reason: CancelReason) -> usize {
        let runs = self.runs.lock().expect("runs lock");
        let mut n = 0;
        for live in runs
            .values()
            .filter(|l| l.design_id.as_deref() == Some(design_id))
        {
            live.cancel.send_replace(Some(reason));
            n += 1;
        }
        n
    }

    /// Wait for a run to end; a run that already ended is read from the
    /// database. `None` for an unknown run.
    pub async fn wait(&self, run_id: &RunId) -> Option<RunOutcome> {
        let live = self
            .runs
            .lock()
            .expect("runs lock")
            .get(run_id)
            .map(|l| l.done.clone());
        if let Some(mut done) = live
            && let Ok(outcome) = done.wait_for(Option::is_some).await
        {
            return outcome.clone();
        }
        self.outcome(run_id).await
    }

    /// A run's state now (live, or from the database).
    pub async fn state(&self, run_id: &RunId) -> Option<RunState> {
        if let Some(l) = self.runs.lock().expect("runs lock").get(run_id) {
            return Some(l.state);
        }
        let row: Option<(String,)> =
            sqlx::query_as("SELECT state FROM worker_runs WHERE run_id = ?")
                .bind(run_id.as_str())
                .fetch_optional(self.db.pool())
                .await
                .ok()?;
        row.and_then(|(s,)| RunState::parse(&s))
    }

    /// An ended run's outcome from the database.
    pub async fn outcome(&self, run_id: &RunId) -> Option<RunOutcome> {
        #[allow(clippy::type_complexity)]
        let row: Option<(String, String, String, Option<String>, Option<String>, i64, Option<String>, Option<String>, Option<String>)> =
            sqlx::query_as(
                "SELECT task, tier, state, outcome, message, attempts, worker_version, result, fallback_run_id
                 FROM worker_runs WHERE run_id = ?",
            )
            .bind(run_id.as_str())
            .fetch_optional(self.db.pool())
            .await
            .ok()?;
        let (task, tier, state, code, message, attempts, version, result, fallback) = row?;
        let state = RunState::parse(&state)?;
        if !state.is_final() {
            return None;
        }
        let stored: Option<Stored> = result.and_then(|r| serde_json::from_str(&r).ok());
        Some(RunOutcome {
            run_id: run_id.clone(),
            task: serde_json::from_value(Value::from(task)).ok()?,
            tier: parse_tier(&tier)?,
            state,
            code: code.and_then(|c| serde_json::from_value(Value::from(c)).ok()),
            message,
            outputs: stored
                .as_ref()
                .map(|s| s.outputs.clone())
                .unwrap_or_default(),
            data: stored
                .as_ref()
                .filter(|_| state == RunState::Succeeded)
                .map(|s| s.data.clone()),
            warnings: stored
                .as_ref()
                .map(|s| s.warnings.clone())
                .unwrap_or_default(),
            detail: stored
                .and_then(|s| s.detail)
                .filter(|_| state != RunState::Succeeded),
            attempts: attempts as u32,
            worker_version: version,
            fallback_run_id: fallback.and_then(|f| RunId::parse(&f).ok()),
        })
    }

    /// Stop: cancel (`shutdown`) every running attempt, wait up to 5 s,
    /// then end what is left. Runs keep their stored state, so the next
    /// start finds them `interrupted` (or still queued).
    pub async fn shutdown(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        {
            let runs = self.runs.lock().expect("runs lock");
            for live in runs.values() {
                live.cancel.send_replace(Some(CancelReason::Shutdown));
            }
        }
        let until = tokio::time::Instant::now() + SHUTDOWN_GRACE;
        while !self.runs.lock().expect("runs lock").is_empty()
            && tokio::time::Instant::now() < until
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    // ------------------------------------------------------------ the run's task

    fn set_state(&self, run_id: &RunId, state: RunState) {
        let design_id = {
            let mut runs = self.runs.lock().expect("runs lock");
            let Some(live) = runs.get_mut(run_id) else {
                return;
            };
            live.state = state;
            live.design_id.clone()
        };
        let _ = self.events.send(RunEvent::State {
            run_id: run_id.clone(),
            design_id,
            state,
        });
    }

    async fn store_state(&self, run_id: &RunId, state: RunState) {
        let r = sqlx::query("UPDATE worker_runs SET state = ? WHERE run_id = ?")
            .bind(state.as_str())
            .bind(run_id.as_str())
            .execute(self.db.pool())
            .await;
        if let Err(e) = r {
            tracing::error!(error = %e, "could not record a worker run's state");
        }
        self.set_state(run_id, state);
    }

    /// Wait for the lane; the cancel's reason when cancelled while waiting.
    async fn wait_lane(
        &self,
        lane: Lane,
        cancel: &mut watch::Receiver<Option<CancelReason>>,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, CancelReason> {
        let sem = match lane {
            Lane::Heavy => self.heavy.clone(),
            Lane::Light => self.light.clone(),
        };
        if let Some(r) = *cancel.borrow() {
            return Err(r);
        }
        tokio::select! {
            permit = sem.acquire_owned() => Ok(permit.expect("the lane is never closed")),
            r = cancel.wait_for(Option::is_some) => Err(r.ok().and_then(|r| *r).unwrap_or(CancelReason::Shutdown)),
        }
    }

    async fn wait_retry(
        &self,
        delay: Duration,
        cancel: &mut watch::Receiver<Option<CancelReason>>,
    ) -> Result<(), CancelReason> {
        tokio::select! {
            () = tokio::time::sleep(delay) => Ok(()),
            r = cancel.wait_for(Option::is_some) => Err(r.ok().and_then(|r| *r).unwrap_or(CancelReason::Shutdown)),
        }
    }

    /// Run attempts until the run ends. `None` when the server stops (the
    /// run keeps its stored state for the next start).
    async fn drive(
        self: Arc<Self>,
        run_id: RunId,
        planned: Planned,
        mut attempt: u32,
        mut interrupted: u32,
        mut cancel: watch::Receiver<Option<CancelReason>>,
    ) -> Option<RunOutcome> {
        let lane = limits::lane(planned.request.task);
        let mut version: Option<String> = None;
        loop {
            let permit = match self.wait_lane(lane, &mut cancel).await {
                Ok(p) => p,
                Err(CancelReason::Shutdown) => return None,
                Err(_) => {
                    return Some(
                        self.finish(
                            &run_id,
                            &planned,
                            attempt.saturating_sub(1),
                            version,
                            Err(Failure::host(
                                ErrorCode::Cancelled,
                                "The run was cancelled.",
                            )),
                        )
                        .await,
                    );
                }
            };
            let end = self
                .attempt(&run_id, &planned, attempt, cancel.clone())
                .await;
            drop(permit);
            if end.worker_version.is_some() {
                version.clone_from(&end.worker_version);
            }
            match (end.cancelled, &end.outcome) {
                (Some(CancelReason::Shutdown), Err(_)) => return None,
                (Some(_), Err(_)) => {
                    return Some(
                        self.finish(&run_id, &planned, attempt, version, end.outcome)
                            .await,
                    );
                }
                _ => {}
            }
            let failure = match end.outcome {
                Ok(result) => {
                    return Some(
                        self.succeed(&run_id, &planned, attempt, version, result)
                            .await,
                    );
                }
                Err(f) => f,
            };
            let retry = (failure.retryable
                && failure.code != ErrorCode::Interrupted
                && attempt < MAX_ATTEMPTS)
                || (failure.code == ErrorCode::Interrupted && interrupted == 0);
            if failure.code == ErrorCode::Interrupted {
                interrupted += 1;
            }
            if retry {
                let delay = self.config.retry_delays[(attempt as usize - 1).min(1)];
                attempt += 1;
                self.store_state(&run_id, RunState::Queued).await;
                if let Err(r) = self.wait_retry(delay, &mut cancel).await {
                    if r == CancelReason::Shutdown {
                        return None;
                    }
                    return Some(
                        self.finish(
                            &run_id,
                            &planned,
                            attempt - 1,
                            version,
                            Err(Failure::host(
                                ErrorCode::Cancelled,
                                "The run was cancelled.",
                            )),
                        )
                        .await,
                    );
                }
                continue;
            }
            return Some(
                self.finish(&run_id, &planned, attempt, version, Err(failure))
                    .await,
            );
        }
    }

    /// One attempt: the folder, the inputs, the process, and its records.
    async fn attempt(
        &self,
        run_id: &RunId,
        planned: &Planned,
        attempt: u32,
        cancel: watch::Receiver<Option<CancelReason>>,
    ) -> AttemptEnd {
        let folder = format!("{run_id}.{attempt}");
        let run_dir = self.config.data_dir.join("work").join(&folder);
        let log_path = self
            .config
            .data_dir
            .join("logs")
            .join("workers")
            .join(format!("{folder}.log"));
        let started = now_ts(&*self.clock);
        self.store_state(run_id, RunState::Starting).await;
        let r = sqlx::query(
            "INSERT OR REPLACE INTO worker_attempts (run_id, attempt, tier, started_at) VALUES (?, ?, ?, ?)",
        )
        .bind(run_id.as_str())
        .bind(attempt)
        .bind(tier_str(planned.tier))
        .bind(started)
        .execute(self.db.pool())
        .await;
        let r2 = sqlx::query(
            "UPDATE worker_runs SET attempts = ?, started_at = coalesce(started_at, ?) WHERE run_id = ?",
        )
        .bind(attempt)
        .bind(started)
        .bind(run_id.as_str())
        .execute(self.db.pool())
        .await;
        if let Err(e) = r.and(r2) {
            tracing::error!(error = %e, "could not record a worker attempt");
        }

        let host_failure = |code, message: &str| AttemptEnd {
            worker_version: None,
            outcome: Err(Failure::host(code, message)),
            cancelled: None,
        };
        // Checked again as each attempt starts: a run queued earlier, or
        // resumed after a restart, never runs without its rules.
        if let Err(e) = self.check_fence(planned.engine.as_ref()).await {
            tracing::warn!(problems = %e, "a worker attempt was ended: the workers' firewall rules are not in place");
            return self
                .end_attempt(
                    run_id,
                    attempt,
                    host_failure(ErrorCode::Internal, MISSING_MESSAGE),
                )
                .await;
        }
        let need = planned.limits.disk_mb + DISK_RESERVE_MB;
        if sys::free_disk_mb(&self.config.data_dir).is_some_and(|free| free < need) {
            return self
                .end_attempt(
                    run_id,
                    attempt,
                    host_failure(
                        ErrorCode::DiskFull,
                        "The PC's disk does not have enough free space for this run.",
                    ),
                )
                .await;
        }
        let run = match self
            .prepare_folder(run_id, planned, attempt, &run_dir)
            .await
        {
            Ok(run) => run,
            Err(e) => {
                tracing::error!(error = %e, "could not prepare a worker run folder");
                return self
                    .end_attempt(
                        run_id,
                        attempt,
                        host_failure(
                            ErrorCode::Crashed,
                            "The run's folder could not be prepared.",
                        ),
                    )
                    .await;
            }
        };
        let spec = AttemptSpec {
            program: self.config.command.program.clone(),
            args: self.config.command.args.clone(),
            run_dir: run_dir.clone(),
            log_path,
            env: self.worker_env(run_id, planned, &run_dir),
            run,
            timing: self.config.timing,
        };
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let mut task = std::pin::pin!(run_attempt(spec, cancel, events_tx));
        let end = loop {
            tokio::select! {
                end = &mut task => break end,
                Some(event) = events_rx.recv() => self.on_event(run_id, planned, attempt, event).await,
            }
        };
        while let Ok(event) = events_rx.try_recv() {
            self.on_event(run_id, planned, attempt, event).await;
        }
        let end = self.end_attempt(run_id, attempt, end).await;
        if end.outcome.is_err() {
            // Kept for diagnosis (24 h, at most 5).
            prune_folder(
                &self.config.data_dir.join("work"),
                KEEP_FAILED,
                KEEP_FAILED_COUNT,
                &self.live_folders(),
            );
        }
        end
    }

    async fn end_attempt(&self, run_id: &RunId, attempt: u32, end: AttemptEnd) -> AttemptEnd {
        let code = match (&end.outcome, end.cancelled) {
            (Err(_), Some(CancelReason::Shutdown)) => None,
            (Ok(_), _) => Some("result".to_owned()),
            (Err(f), _) => Some(code_str(f.code)),
        };
        if let Some(code) = code {
            let r = sqlx::query(
                "UPDATE worker_attempts SET outcome = ?, worker_version = ?, finished_at = ? WHERE run_id = ? AND attempt = ?",
            )
            .bind(code)
            .bind(end.worker_version.as_deref())
            .bind(now_ts(&*self.clock))
            .bind(run_id.as_str())
            .bind(attempt)
            .execute(self.db.pool())
            .await;
            if let Err(e) = r {
                tracing::error!(error = %e, "could not record a worker attempt's end");
            }
        }
        end
    }

    fn live_folders(&self) -> Vec<String> {
        let runs = self.runs.lock().expect("runs lock");
        runs.keys().map(|id| id.to_string()).collect()
    }

    async fn on_event(&self, run_id: &RunId, planned: &Planned, attempt: u32, event: AttemptEvent) {
        match event {
            AttemptEvent::Running { worker_version } => {
                self.on_hello(run_id, planned, &worker_version).await;
                let r = sqlx::query("UPDATE worker_attempts SET worker_version = ? WHERE run_id = ? AND attempt = ?")
                    .bind(&worker_version)
                    .bind(run_id.as_str())
                    .bind(attempt)
                    .execute(self.db.pool())
                    .await;
                if let Err(e) = r {
                    tracing::error!(error = %e, "could not record a worker version");
                }
                self.store_state(run_id, RunState::Running).await;
            }
            AttemptEvent::Progress(progress) => {
                let design_id = planned.request.design_id.clone();
                let _ = self.events.send(RunEvent::Progress {
                    run_id: run_id.clone(),
                    design_id,
                    progress,
                });
            }
        }
    }

    /// Record the workers' version; if it is not the one the hash was
    /// computed with, compute the run's hash again with it.
    async fn on_hello(&self, run_id: &RunId, planned: &Planned, version: &str) {
        let Ok(known) = self.worker_version().await else {
            return;
        };
        if known == version {
            return;
        }
        let r = sqlx::query("UPDATE worker_host SET worker_version = ? WHERE singleton = 1")
            .bind(version)
            .execute(self.db.pool())
            .await;
        if let Err(e) = r {
            tracing::error!(error = %e, "could not record the workers' version");
            return;
        }
        let Ok(input_sha) = self.input_hashes(&planned.request).await else {
            return;
        };
        let hash = input_hash(
            planned.request.task,
            &planned.params,
            planned.tier,
            planned.engine.as_ref(),
            version,
            &input_sha,
        );
        let _ = sqlx::query("UPDATE worker_runs SET input_hash = ? WHERE run_id = ?")
            .bind(&hash)
            .bind(run_id.as_str())
            .execute(self.db.pool())
            .await;
        if let Some(live) = self.runs.lock().expect("runs lock").get_mut(run_id) {
            live.hash = hash;
        }
    }

    /// The run folder: `in\` (inputs copied, read-only), `out\`, `tmp\`
    /// and `run.json`. Returns the `run` message.
    async fn prepare_folder(
        &self,
        run_id: &RunId,
        planned: &Planned,
        attempt: u32,
        run_dir: &Path,
    ) -> Result<Run, String> {
        remove_folder(run_dir);
        for sub in ["in", "out", "tmp"] {
            tokio::fs::create_dir_all(run_dir.join(sub))
                .await
                .map_err(|e| e.to_string())?;
        }
        let mut inputs = BTreeMap::new();
        for (name, input) in &planned.request.inputs {
            for f in input.each() {
                let to = run_dir.join(f.path.as_str());
                if let Some(parent) = to.parent() {
                    tokio::fs::create_dir_all(parent)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                let from = self.files.dir().join(&f.file_id);
                if !ids::is_id(&f.file_id, "fil") {
                    return Err(format!("bad input file ID for {name}"));
                }
                tokio::fs::copy(&from, &to)
                    .await
                    .map_err(|e| format!("input {name}: {e}"))?;
                let mut perms = tokio::fs::metadata(&to)
                    .await
                    .map_err(|e| e.to_string())?
                    .permissions();
                perms.set_readonly(true);
                tokio::fs::set_permissions(&to, perms)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            let value = match input {
                InputFiles::File(f) => refab_protocol::worker::Input::File(f.path.clone()),
                InputFiles::Files(list) => refab_protocol::worker::Input::Files(
                    list.iter().map(|f| f.path.clone()).collect(),
                ),
                InputFiles::ById(map) => refab_protocol::worker::Input::ById(
                    map.iter()
                        .map(|(k, f)| (k.clone(), f.path.clone()))
                        .collect(),
                ),
            };
            inputs.insert(name.clone(), value);
        }
        let now = self.clock.now();
        let deadline = now
            .checked_add_seconds(i64::try_from(planned.limits.time_s).unwrap_or(i64::MAX))
            .unwrap_or(now);
        let run = Run {
            v: Version,
            run_id: run_id.clone(),
            attempt: NonZeroU32::new(attempt).unwrap_or(NonZeroU32::MIN),
            task: planned.request.task,
            tier: planned.tier,
            gpu: planned.gpu.clone(),
            engine: planned.engine.clone(),
            limits: planned.limits,
            deadline,
            inputs,
            params: planned.params.clone(),
        };
        let mut json = serde_json::to_vec_pretty(&refab_protocol::worker::HostMessage::Run(
            Box::new(run.clone()),
        ))
        .map_err(|e| e.to_string())?;
        json.push(b'\n');
        tokio::fs::write(run_dir.join("run.json"), json)
            .await
            .map_err(|e| e.to_string())?;
        Ok(run)
    }

    /// The worker's whole environment, built from nothing.
    fn worker_env(
        &self,
        run_id: &RunId,
        planned: &Planned,
        run_dir: &Path,
    ) -> Vec<(String, String)> {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let mut path: Vec<String> = Vec::new();
        if let Some(dir) = self.config.command.program.parent() {
            path.push(dir.display().to_string());
        }
        if let Some(engine) = &planned.engine {
            path.push(
                Path::new(&engine.root)
                    .join(&engine.programs_dir)
                    .display()
                    .to_string(),
            );
        }
        let mut env = Vec::new();
        if cfg!(windows) {
            if let Ok(root) = std::env::var("SystemRoot") {
                path.push(format!("{root}\\System32"));
                env.push(("SystemRoot".to_owned(), root));
            }
        } else {
            path.push("/usr/bin".into());
            path.push("/bin".into());
        }
        let tmp = run_dir.join("tmp").display().to_string();
        env.push(("PATH".into(), path.join(sep)));
        env.push(("TEMP".into(), tmp.clone()));
        env.push(("TMP".into(), tmp));
        env.push(("PYTHONUTF8".into(), "1".into()));
        env.push(("REFAB_WORKER_RUN".into(), run_id.to_string()));
        if planned.tier == Tier::Cuda {
            env.push(("CUDA_DEVICE_ORDER".into(), "PCI_BUS_ID".into()));
            env.push((
                "CUDA_VISIBLE_DEVICES".into(),
                planned.cuda_index.unwrap_or(0).to_string(),
            ));
        }
        env
    }

    /// Check the outputs, store them, and record the run `succeeded`; an
    /// output or `data` that fails its checks fails the run
    /// (`protocol_error`) and nothing is stored.
    async fn succeed(
        self: &Arc<Self>,
        run_id: &RunId,
        planned: &Planned,
        attempt: u32,
        version: Option<String>,
        result: RunResult,
    ) -> RunOutcome {
        let run_dir = self
            .config
            .data_dir
            .join("work")
            .join(format!("{run_id}.{attempt}"));
        let task = planned.request.task;
        let limits = planned.limits;
        let checked = {
            let run_dir = run_dir.clone();
            let result = result.clone();
            tokio::task::spawn_blocking(move || check_outputs(task, &run_dir, &result, &limits))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        };
        let checked = match checked {
            Ok(c) if TaskData::parse(task, &result.data).is_ok() => c,
            Ok(_) => {
                return self
                    .finish(
                        run_id,
                        planned,
                        attempt,
                        version,
                        Err(Failure::host(
                            ErrorCode::ProtocolError,
                            "The worker's result data does not match its task.",
                        )),
                    )
                    .await;
            }
            Err(e) => {
                tracing::warn!(error = %e, "a worker's outputs failed their checks");
                return self
                    .finish(
                        run_id,
                        planned,
                        attempt,
                        version,
                        Err(Failure::host(
                            ErrorCode::ProtocolError,
                            "The worker's outputs failed their checks.",
                        )),
                    )
                    .await;
            }
        };
        match self
            .store_outputs(run_id, planned, attempt, &version, &result, checked)
            .await
        {
            Ok(outcome) => {
                remove_folder(&run_dir);
                self.set_state(run_id, RunState::Succeeded);
                outcome
            }
            Err(e) => {
                tracing::error!(error = %e, "could not store a worker run's outputs");
                self.finish(
                    run_id,
                    planned,
                    attempt,
                    version,
                    Err(Failure::host(
                        ErrorCode::Crashed,
                        "The run's outputs could not be stored.",
                    )),
                )
                .await
            }
        }
    }

    async fn store_outputs(
        &self,
        run_id: &RunId,
        planned: &Planned,
        attempt: u32,
        version: &Option<String>,
        result: &RunResult,
        checked: Vec<Checked>,
    ) -> Result<RunOutcome, String> {
        let mut outputs = Vec::new();
        let mut copied = Vec::new();
        let stored = async {
            for c in &checked {
                let file_id = ids::new_id("fil");
                let to = self.files.dir().join(&file_id);
                let part = to.with_extension("part");
                tokio::fs::copy(&c.path, &part).await.map_err(|e| e.to_string())?;
                tokio::fs::rename(&part, &to).await.map_err(|e| e.to_string())?;
                copied.push(file_id.clone());
                outputs.push(StoredOutput {
                    name: c.name.clone(),
                    file_id,
                    media_type: c.media_type.clone(),
                    sha256: c.sha256.clone(),
                    bytes: c.bytes,
                });
            }
            let stored = Stored {
                outputs: outputs.clone(),
                data: result.data.clone(),
                warnings: result.warnings.clone(),
                detail: None,
            };
            let mut tx = self.db.write().await.map_err(|e| e.to_string())?;
            for (o, c) in outputs.iter().zip(&checked) {
                sqlx::query(
                    "INSERT INTO files (file_id, kind, name, content_type, size_bytes, sha256,
                                        created_by_kind, created_by_id, created_at)
                     VALUES (?, ?, ?, ?, ?, ?, 'system', ?, unixepoch())",
                )
                .bind(&o.file_id)
                .bind(limits::file_kind(&o.media_type))
                .bind(&c.file_name)
                .bind(&o.media_type)
                .bind(o.bytes as i64)
                .bind(&o.sha256)
                .bind(run_id.as_str())
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
            sqlx::query(
                "UPDATE worker_runs SET state = 'succeeded', outcome = NULL, message = NULL, attempts = ?,
                        worker_version = ?, result = ?, finished_at = ? WHERE run_id = ?",
            )
            .bind(attempt)
            .bind(version.as_deref())
            .bind(serde_json::to_string(&stored).map_err(|e| e.to_string())?)
            .bind(now_ts(&*self.clock))
            .bind(run_id.as_str())
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
            activity::record(&mut tx, finished_entry(run_id, planned, "succeeded"))
                .await
                .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())?;
            Ok::<_, String>(stored)
        }
        .await;
        let stored = match stored {
            Ok(s) => s,
            Err(e) => {
                for id in copied {
                    self.files.remove(&id).await;
                }
                return Err(e);
            }
        };
        Ok(RunOutcome {
            run_id: run_id.clone(),
            task: planned.request.task,
            tier: planned.tier,
            state: RunState::Succeeded,
            code: None,
            message: None,
            outputs: stored.outputs,
            data: Some(stored.data),
            warnings: stored.warnings,
            detail: None,
            attempts: attempt,
            worker_version: version.clone(),
            fallback_run_id: None,
        })
    }

    /// Record a run that did not succeed: `cancelled`, or `failed` with its
    /// code (and, after `gpu_failed` on a GPU tier, the one CPU run that
    /// takes its place).
    async fn finish(
        self: &Arc<Self>,
        run_id: &RunId,
        planned: &Planned,
        attempt: u32,
        version: Option<String>,
        outcome: Result<RunResult, Failure>,
    ) -> RunOutcome {
        let failure = match outcome {
            Err(f) => f,
            Ok(_) => Failure::host(ErrorCode::ProtocolError, "unexpected"),
        };
        let state = if failure.code == ErrorCode::Cancelled {
            RunState::Cancelled
        } else {
            RunState::Failed
        };
        let mut fallback = None;
        if failure.retry_on_cpu
            && failure.code == ErrorCode::GpuFailed
            && planned.tier != Tier::Cpu
            && planned.fallback_of.is_none()
        {
            let mut request = planned.request.clone();
            request.params.remove("pipeline");
            // The CPU run is `draft`: photos at the draft working size, not
            // the full pipeline's (`photos-to-cad.md`, "Reconstruction").
            if let Some(px) = request.params.get_mut("max_image_px")
                && px.as_u64().is_none_or(|p| p > DRAFT_MAX_IMAGE_PX)
            {
                *px = Value::from(DRAFT_MAX_IMAGE_PX);
            }
            match Box::pin(self.submit_planned(request, Some(run_id.clone()))).await {
                Ok(id) => fallback = Some(id),
                Err(e) => {
                    tracing::warn!(error = %e, "the CPU run after a GPU failure was not queued")
                }
            }
        }
        let code = code_str(failure.code);
        let detail = kept_detail(failure.detail);
        let result = detail.as_ref().and_then(|d| {
            serde_json::to_string(&Stored {
                detail: Some(d.clone()),
                ..Stored::default()
            })
            .ok()
        });
        let r = async {
            let mut tx = self.db.write().await?;
            sqlx::query(
                "UPDATE worker_runs SET state = ?, outcome = ?, message = ?, attempts = ?, worker_version = ?,
                        fallback_run_id = ?, result = ?, finished_at = ? WHERE run_id = ?",
            )
            .bind(state.as_str())
            .bind(&code)
            .bind(&failure.message)
            .bind(attempt)
            .bind(version.as_deref())
            .bind(fallback.as_ref().map(RunId::as_str))
            .bind(&result)
            .bind(now_ts(&*self.clock))
            .bind(run_id.as_str())
            .execute(&mut *tx)
            .await?;
            activity::record(&mut tx, finished_entry(run_id, planned, &code)).await?;
            tx.commit().await
        }
        .await;
        if let Err(e) = r {
            tracing::error!(error = %e, "could not record a worker run's end");
        }
        self.set_state(run_id, state);
        RunOutcome {
            run_id: run_id.clone(),
            task: planned.request.task,
            tier: planned.tier,
            state,
            code: Some(failure.code),
            message: Some(failure.message),
            outputs: Vec::new(),
            data: None,
            warnings: Vec::new(),
            detail,
            attempts: attempt,
            worker_version: version,
            fallback_run_id: fallback,
        }
    }

    /// At start: runs a stop left `starting` or `running` were
    /// `interrupted` and are tried once more; `queued` ones are queued again.
    async fn resume_after_restart(self: &Arc<Self>) -> Result<(), String> {
        let rows: Vec<(String, String, String, String, i64)> = sqlx::query_as(
            "SELECT run_id, state, input_hash, request, attempts FROM worker_runs
             WHERE state IN ('queued', 'starting', 'running') ORDER BY created_at, run_id",
        )
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| e.to_string())?;
        for (run_id, state, hash, request, attempts) in rows {
            let Ok(id) = RunId::parse(&run_id) else {
                continue;
            };
            let Ok(planned) = serde_json::from_str::<Planned>(&request) else {
                tracing::error!(run = %run_id, "a stored worker run cannot be read; it is failed");
                let _ = sqlx::query("UPDATE worker_runs SET state = 'failed', outcome = 'interrupted' WHERE run_id = ?")
                    .bind(&run_id)
                    .execute(self.db.pool())
                    .await;
                continue;
            };
            let attempts = u32::try_from(attempts).unwrap_or(0);
            if state == "queued" {
                self.launch(id, hash, planned, attempts + 1, 0);
                continue;
            }
            // The attempt that was cut short.
            let _ = sqlx::query(
                "UPDATE worker_attempts SET outcome = 'interrupted', finished_at = ? WHERE run_id = ? AND attempt = ?",
            )
            .bind(now_ts(&*self.clock))
            .bind(&run_id)
            .bind(attempts.max(1))
            .execute(self.db.pool())
            .await;
            let (before,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM worker_attempts WHERE run_id = ? AND outcome = 'interrupted'",
            )
            .bind(&run_id)
            .fetch_one(self.db.pool())
            .await
            .map_err(|e| e.to_string())?;
            if before > 1 {
                let outcome = self
                    .finish(
                        &id,
                        &planned,
                        attempts.max(1),
                        None,
                        Err(Failure::host(
                            ErrorCode::Interrupted,
                            "The server stopped during the run.",
                        )),
                    )
                    .await;
                let _ = self.events.send(RunEvent::Finished(Box::new(outcome)));
            } else {
                let _ = sqlx::query("UPDATE worker_runs SET state = 'queued' WHERE run_id = ?")
                    .bind(&run_id)
                    .execute(self.db.pool())
                    .await;
                self.launch(id, hash, planned, attempts.max(1) + 1, 1);
            }
        }
        prune_folder(
            &self.config.data_dir.join("work"),
            KEEP_FAILED,
            KEEP_FAILED_COUNT,
            &[],
        );
        Ok(())
    }
}

fn code_str(code: ErrorCode) -> String {
    match serde_json::to_value(code) {
        Ok(Value::String(s)) => s,
        _ => "internal".into(),
    }
}

fn finished_entry(run_id: &RunId, planned: &Planned, outcome: &str) -> Entry {
    let subject = planned
        .request
        .design_id
        .clone()
        .unwrap_or_else(|| run_id.to_string());
    Entry::new(ActorRef::system(), "worker.run_finished", Outcome::Ok)
        .subject(subject)
        .detail(json!({"run_id": run_id, "task": planned.request.task, "outcome": outcome}))
}

fn read_engine(root: &Path) -> Option<EnginePack> {
    match EnginePack::read(root) {
        Ok(pack) => Some(pack),
        Err(e) => {
            tracing::info!(reason = %e, "no engine pack: scans are off");
            None
        }
    }
}

/// What a detection gives: the tier from the adapters, or `cpu` and the
/// error.
pub fn detection_from(
    adapters: Result<Vec<Adapter>, String>,
    needs: &CudaNeeds,
    at: Timestamp,
) -> Detection {
    match adapters {
        Ok(list) => {
            let (tier, gpu) = tier::classify(&list, needs);
            Detection {
                tier,
                gpu,
                adapters: list.into_iter().filter(Adapter::is_hardware).collect(),
                at: Some(at),
                error: None,
            }
        }
        Err(e) => Detection {
            tier: Tier::Cpu,
            gpu: None,
            adapters: Vec::new(),
            at: Some(at),
            error: Some(e),
        },
    }
}

/// The index CUDA gives `gpu` with `CUDA_DEVICE_ORDER=PCI_BUS_ID`: its place
/// among the NVIDIA GPUs NVML saw, by PCI bus ID.
fn cuda_index(adapters: &[Adapter], gpu: &Adapter) -> u32 {
    let mut ids: Vec<&str> = adapters
        .iter()
        .filter(|a| a.vendor_id == tier::VENDOR_NVIDIA && a.cuda_compute_capability.is_some())
        .filter_map(|a| a.pci_bus_id.as_deref())
        .collect();
    ids.sort_unstable();
    gpu.pci_bus_id
        .as_deref()
        .and_then(|id| ids.iter().position(|x| *x == id))
        .unwrap_or(0) as u32
}

/// An output that passed its checks.
#[derive(Clone, Debug)]
pub struct Checked {
    name: String,
    path: PathBuf,
    file_name: String,
    media_type: String,
    sha256: String,
    bytes: u64,
}

/// Check every output (`worker-protocol.md`, "Checking outputs"): a regular
/// file (not a link or a reparse point) under `out/`, named by the task,
/// with its media type, size and SHA-256, at most 512 MiB, all together
/// within `output_mb`, each name once.
pub fn check_outputs(
    task: Task,
    run_dir: &Path,
    result: &RunResult,
    limits: &Limits,
) -> Result<Vec<Checked>, String> {
    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    let mut out = Vec::new();
    for o in &result.outputs {
        let name = o.name.as_str();
        if !seen.insert(name.to_owned()) {
            return Err(format!("output {name} is named twice"));
        }
        if !limits::output_allowed(task, name) {
            return Err(format!("{task} has no output {name}"));
        }
        if !o.path.is_under("out") {
            return Err(format!("output {name} is not under out/"));
        }
        if limits::media_type(task, name, o.path.as_str()) != Some(o.media_type.as_str()) {
            return Err(format!("output {name} has the wrong media type"));
        }
        // Every segment, the file included, must be a plain folder or file.
        let mut path = run_dir.to_owned();
        for segment in o.path.as_str().split('/') {
            path.push(segment);
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|_| format!("output {name} is missing"))?;
            if meta.file_type().is_symlink() || is_reparse_point(&meta) {
                return Err(format!("output {name} is a link"));
            }
        }
        let meta =
            std::fs::symlink_metadata(&path).map_err(|_| format!("output {name} is missing"))?;
        if !meta.is_file() {
            return Err(format!("output {name} is not a file"));
        }
        if meta.len() != o.bytes || o.bytes > MAX_OUTPUT_BYTES {
            return Err(format!("output {name} has the wrong size"));
        }
        total += o.bytes;
        if total > limits.output_mb.saturating_mul(1024 * 1024) {
            return Err("the outputs are over output_mb".into());
        }
        let sha = sha256_file(&path).map_err(|e| format!("output {name}: {e}"))?;
        if sha != o.sha256.as_str() {
            return Err(format!("output {name} has the wrong SHA-256"));
        }
        let file_name = o
            .path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or(name)
            .to_owned();
        out.push(Checked {
            name: name.to_owned(),
            path,
            file_name,
            media_type: o.media_type.clone(),
            sha256: sha,
            bytes: o.bytes,
        });
    }
    Ok(out)
}

#[cfg(windows)]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_: &std::fs::Metadata) -> bool {
    false
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

/// Remove the entries of `dir` older than `keep_for`, and beyond the newest
/// `keep_count`, except those whose name starts with one of `live`.
fn prune_folder(dir: &Path, keep_for: Duration, keep_count: usize, live: &[String]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut old: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            !live.iter().any(|l| name.starts_with(l.as_str()))
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    old.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (i, (modified, path)) in old.into_iter().enumerate() {
        if i >= keep_count || system_time_ago(modified) > keep_for {
            if path.is_dir() {
                remove_folder(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// Remove a run folder, read-only inputs included.
fn remove_folder(dir: &Path) {
    if dir.exists() {
        make_writable(dir);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Inputs are copied read-only; make them writable so the folder can go
/// (Windows refuses to delete a read-only file).
fn make_writable(dir: &Path) {
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(e.path());
            } else if meta.permissions().readonly() {
                let mut p = meta.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                p.set_readonly(false);
                let _ = std::fs::set_permissions(e.path(), p);
            }
        }
    }
}

/// A scan being submitted (`engine_gate`): counted from before it is
/// planned until its run is in the table or it is refused.
struct ScanTicket<'a>(&'a WorkerHost);

impl<'a> ScanTicket<'a> {
    fn begin(host: &'a WorkerHost) -> Option<ScanTicket<'a>> {
        let counted = host
            .engine_gate
            .lock()
            .expect("engine gate lock")
            .begin_scan(std::time::Instant::now());
        // Made only when counted: a ticket dropped while the gate's lock is
        // held would wait on that lock.
        counted.then(|| ScanTicket(host))
    }
}

impl Drop for ScanTicket<'_> {
    fn drop(&mut self) {
        self.0
            .engine_gate
            .lock()
            .expect("engine gate lock")
            .end_scan();
    }
}
