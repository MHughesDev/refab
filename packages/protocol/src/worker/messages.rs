//! The messages on a worker's pipes (`worker-protocol.md`, "Messages"):
//! `hello`, `progress`, `result` and `error` from the worker; `run` and
//! `cancel` from the server. Each side ignores fields it does not know; an
//! unknown `type` or a `v` other than 1 is refused (a `protocol_error`).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

use super::names::{OutputName, RunId, RunPath, StageName, WarningCode};
use crate::ids::Sha256Hex;
use crate::time::Timestamp;

/// A JSON object: a task's `params` or `data`, or an error's `detail`.
pub type JsonObject = serde_json::Map<String, serde_json::Value>;

/// The protocol version, `v`: always 1 here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Version;

impl Version {
    /// The version this crate speaks.
    pub const V1: u64 = 1;
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(Self::V1)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match u64::deserialize(deserializer)? {
            Self::V1 => Ok(Version),
            _ => Err(de::Error::custom("unsupported worker protocol version")),
        }
    }
}

impl JsonSchema for Version {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "WorkerVersion".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "description": "The worker protocol version.", "type": "integer", "const": 1 })
    }
}

/// A task a worker runs (`worker-protocol.md`, "Tasks").
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[schemars(rename = "WorkerTask")]
pub enum Task {
    /// Tests only: echoes its params and can fail, sleep, allocate, write
    /// or try the network on request.
    #[serde(rename = "noop.echo")]
    NoopEcho,
    /// Photos to a scaled mesh, with the engine pack.
    #[serde(rename = "photogrammetry.reconstruct")]
    PhotogrammetryReconstruct,
    /// Clean, check the scale of and render a reconstructed mesh.
    #[serde(rename = "mesh.clean_scale")]
    MeshCleanScale,
    /// Repair and measure an uploaded mesh.
    #[serde(rename = "mesh.prepare")]
    MeshPrepare,
    /// Measurements on a mesh.
    #[serde(rename = "mesh.measure")]
    MeshMeasure,
    /// Repair and measure an uploaded STEP model.
    #[serde(rename = "cad.inspect")]
    CadInspect,
    /// Build a design document.
    #[serde(rename = "cad.build")]
    CadBuild,
}

impl Task {
    /// Every task, in the spec's order.
    pub const ALL: [Task; 7] = [
        Task::NoopEcho,
        Task::PhotogrammetryReconstruct,
        Task::MeshCleanScale,
        Task::MeshPrepare,
        Task::MeshMeasure,
        Task::CadInspect,
        Task::CadBuild,
    ];

    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Task::NoopEcho => "noop.echo",
            Task::PhotogrammetryReconstruct => "photogrammetry.reconstruct",
            Task::MeshCleanScale => "mesh.clean_scale",
            Task::MeshPrepare => "mesh.prepare",
            Task::MeshMeasure => "mesh.measure",
            Task::CadInspect => "cad.inspect",
            Task::CadBuild => "cad.build",
        }
    }
}

impl fmt::Display for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `hello` (worker → server, first, within 30 s of the start).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerHello")]
pub struct Hello {
    /// The protocol version, 1.
    pub v: Version,
    /// The `refab_workers` package version, recorded with the run.
    pub worker_version: String,
    /// The tasks this build can run.
    pub tasks: Vec<Task>,
}

/// The compute tier of an attempt (`photos-to-cad.md`, "Compute tiers").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerTier")]
pub enum Tier {
    /// An NVIDIA GPU with CUDA.
    Cuda,
    /// Another GPU (AMD, Intel).
    OtherGpu,
    /// The CPU.
    Cpu,
}

/// A GPU's maker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerGpuVendor")]
pub enum GpuVendor {
    /// NVIDIA.
    Nvidia,
    /// AMD.
    Amd,
    /// Intel.
    Intel,
    /// Any other.
    Other,
}

/// The GPU of a `cuda` or `other_gpu` attempt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerGpu")]
pub struct Gpu {
    /// Its maker.
    pub vendor: GpuVendor,
    /// Its name, as the driver reports it.
    pub name: String,
    /// Its PCI bus ID, as `CUDA_VISIBLE_DEVICES` names it.
    pub pci_bus_id: String,
    /// Its dedicated memory, MiB.
    pub vram_mb: u64,
    /// CUDA compute capability (`8.6`), for a CUDA GPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuda_compute_capability: Option<String>,
    /// The CUDA version the driver supports (`12.4`), for a CUDA GPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_cuda_version: Option<String>,
}

/// The engine pack of a photogrammetry run, from its manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerEngine")]
pub struct Engine {
    /// The engine's name, `alicevision`.
    pub name: String,
    /// Its version.
    pub version: String,
    /// The absolute path of the pack: the one absolute path a message holds.
    pub root: String,
    /// Its programs' folder, relative to `root`.
    pub programs_dir: String,
}

/// A run's limits, for the worker's own planning (the host enforces them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerLimits")]
pub struct Limits {
    /// Time, seconds.
    pub time_s: u64,
    /// Memory of the whole process tree, MiB.
    pub memory_mb: u64,
    /// All outputs together, MiB.
    pub output_mb: u64,
    /// The run folder, MiB.
    pub disk_mb: u64,
}

/// One input of a run: a file, a list of files, or files by ID (a
/// `cad.build`'s `references`), each a path under `in/`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Input {
    /// One file.
    File(RunPath),
    /// Files in order (a scan's photos).
    Files(Vec<RunPath>),
    /// Files by ID (a design's references).
    ById(BTreeMap<String, RunPath>),
}

impl JsonSchema for Input {
    fn schema_name() -> Cow<'static, str> {
        "WorkerInput".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let path = generator.subschema_for::<RunPath>();
        json_schema!({
            "description": "One input: a path under in/, a list of them, or an object of them by ID.",
            "anyOf": [
                path,
                { "type": "array", "items": path },
                { "type": "object", "additionalProperties": path },
            ]
        })
    }
}

/// `run` (server → worker, once, answering `hello`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerRun")]
pub struct Run {
    /// The protocol version, 1.
    pub v: Version,
    /// The run.
    pub run_id: RunId,
    /// Which attempt this is, from 1.
    pub attempt: NonZeroU32,
    /// The task, one the worker listed in `hello`.
    pub task: Task,
    /// The compute tier of this attempt.
    pub tier: Tier,
    /// The GPU, for a `cuda` or `other_gpu` attempt; `null` otherwise.
    pub gpu: Option<Gpu>,
    /// The engine pack, for a photogrammetry run; `null` otherwise.
    pub engine: Option<Engine>,
    /// The run's limits.
    pub limits: Limits,
    /// When the time limit ends.
    pub deadline: Timestamp,
    /// Each input by name.
    pub inputs: BTreeMap<String, Input>,
    /// The task's parameters (each task lists its own).
    pub params: JsonObject,
}

/// Why a run is cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerCancelReason")]
pub enum CancelReason {
    /// A person cancelled, or abandoned the design.
    Person,
    /// A newer request replaced it.
    Superseded,
    /// The server is stopping.
    Shutdown,
}

/// `cancel` (server → worker). The worker answers `error` with code
/// `cancelled` and exits within 10 s.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerCancel")]
pub struct Cancel {
    /// The run.
    pub run_id: RunId,
    /// Why.
    pub reason: CancelReason,
}

/// A fraction from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Fraction(f64);

impl Fraction {
    /// From a float; `None` outside 0..=1.
    pub fn new(v: f64) -> Option<Self> {
        (0.0..=1.0).contains(&v).then_some(Self(v))
    }

    /// The fraction.
    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Fraction {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = f64::deserialize(deserializer)?;
        Self::new(v).ok_or_else(|| de::Error::custom("a fraction must be from 0 to 1"))
    }
}

impl JsonSchema for Fraction {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "WorkerFraction".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "number", "minimum": 0, "maximum": 1 })
    }
}

/// `progress` (worker → server), also the heartbeat: at least every 30 s,
/// at most 4 a second.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerProgress")]
pub struct Progress {
    /// The run.
    pub run_id: RunId,
    /// The task's current stage.
    pub stage: StageName,
    /// The stage's position, from 1.
    pub stage_index: NonZeroU32,
    /// How many stages there are.
    pub stage_count: NonZeroU32,
    /// Done so far, for the whole run; never goes down.
    pub fraction: Fraction,
    /// One short sentence for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// A file the worker wrote under `out/`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerOutput")]
pub struct Output {
    /// One of the names the task lists.
    pub name: OutputName,
    /// Its path, under `out/`.
    pub path: RunPath,
    /// Its media type (`model/stl`).
    pub media_type: String,
    /// Its SHA-256.
    pub sha256: Sha256Hex,
    /// Its size.
    pub bytes: u64,
}

/// Something people should know that did not stop the run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerWarning")]
pub struct Warning {
    /// What (`multiple_solids`, `low_scale_confidence`).
    pub code: WarningCode,
    /// One plain sentence for people.
    pub message: String,
}

/// `result` (worker → server, last).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerResult")]
pub struct RunResult {
    /// The run.
    pub run_id: RunId,
    /// The files it wrote.
    pub outputs: Vec<Output>,
    /// The task's result data (each task lists its fields).
    pub data: JsonObject,
    /// Things people should know.
    pub warnings: Vec<Warning>,
}

/// How a run or attempt ended badly: codes a worker sends in `error`, and
/// outcomes the host records itself (`worker-protocol.md`, "Errors").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "WorkerErrorCode")]
pub enum ErrorCode {
    /// Worker: the `run` message is malformed or names a path outside the
    /// run folder.
    BadRequest,
    /// Host: the worker did not list the task.
    UnsupportedTask,
    /// Worker: an input is missing.
    InputMissing,
    /// Worker: an input is not the format the task needs.
    InputInvalid,
    /// Host or worker: no engine pack, or a program it lists is missing.
    EngineMissing,
    /// Worker: an engine program exited with an error.
    EngineFailed,
    /// Worker: a GPU stage failed; the CPU tier may succeed.
    GpuFailed,
    /// Worker: too few photos could be placed.
    TooFewPhotosRegistered,
    /// Worker: the scale card was not seen well enough.
    ScaleCardNotFound,
    /// Worker: the marker distances disagree.
    ScaleInconsistent,
    /// Worker: cleanup found nothing.
    MeshEmpty,
    /// Worker: the card's plane was not found.
    GroundNotFound,
    /// Worker: the mesh could not be made watertight.
    RepairFailed,
    /// Worker: the design document failed its checks.
    DesignInvalid,
    /// Worker: the CAD kernel could not build a feature.
    GeometryFailed,
    /// Worker: a selector matched nothing.
    SelectionEmpty,
    /// Worker: a selector matched too much.
    SelectionTooLarge,
    /// Worker: a referenced model is not usable.
    ReferenceInvalid,
    /// Worker: the result is not 1 to 16 valid solids.
    ResultNotSolid,
    /// Worker: the result is too large.
    ResultTooLarge,
    /// Worker or host: cancelled.
    Cancelled,
    /// Worker: anything else.
    Internal,
    /// Host: no `hello` in 30 s.
    StartTimeout,
    /// Host: no message in 120 s.
    Stalled,
    /// Host: the process ended without a last message.
    Crashed,
    /// Host: the server stopped during the run.
    Interrupted,
    /// Host: the time limit.
    TimedOut,
    /// Host: the memory limit.
    MemoryExceeded,
    /// Host: not enough free disk to start.
    DiskFull,
    /// Host: the run folder's limit.
    DiskExceeded,
    /// Host: a message or output that breaks the protocol.
    ProtocolError,
    /// Host: too many runs waiting.
    Busy,
}

impl ErrorCode {
    /// Whether a worker may send this code in `error` (the table's "From"
    /// column names the worker). A host-only code from a worker is a
    /// protocol error.
    pub fn sent_by_worker(self) -> bool {
        use ErrorCode::*;
        !matches!(
            self,
            UnsupportedTask
                | StartTimeout
                | Stalled
                | Crashed
                | Interrupted
                | TimedOut
                | MemoryExceeded
                | DiskFull
                | DiskExceeded
                | ProtocolError
                | Busy
        )
    }
}

/// `error` (worker → server, last).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WorkerError")]
pub struct RunError {
    /// The run.
    pub run_id: RunId,
    /// What went wrong.
    pub code: ErrorCode,
    /// One plain sentence for people: never a path outside the run folder,
    /// a stack trace or a secret.
    pub message: String,
    /// Whether the same run may succeed if tried again.
    pub retryable: bool,
    /// A GPU stage failed and the CPU tier may succeed.
    pub retry_on_cpu: bool,
    /// Code-specific detail: `{"errors": [...]}` for `design_invalid`
    /// (a design document refusal), `{"stage", "exit_code"}` for
    /// `engine_failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<JsonObject>,
}

/// A message from the worker (standard output).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schemars(rename = "WorkerMessage")]
pub enum WorkerMessage {
    /// First.
    Hello(Hello),
    /// Progress and heartbeat.
    Progress(Progress),
    /// Last, on success.
    Result(RunResult),
    /// Last, on failure.
    Error(RunError),
}

/// A message from the server to the worker (standard input).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schemars(rename = "WorkerHostMessage")]
pub enum HostMessage {
    /// The run, once, answering `hello`.
    Run(Box<Run>),
    /// Stop.
    Cancel(Cancel),
}
