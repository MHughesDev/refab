//! Slicing with the slicer the user installed (P1-10; job-lifecycle spec,
//! "Slicing"; mcp-tools spec, `slice` and `get_slice`; ADR-0028,
//! ADR-0031, ADR-0033; `licensing.md`).
//!
//! A model (an uploaded `mesh` or `cad` file, or an approved design
//! version's) becomes a print job in `draft`, moves to `slicing` at once,
//! and a background task runs the user's OrcaSlicer or PrusaSlicer,
//! unmodified, as a separate process through its command line, with a
//! profile made from the printer's effective profile. The G-code it writes
//! is stored as a new `gcode` file and the job moves to `ready`; from there
//! it is an ordinary job (the policy, the approval, the bridge's gate and
//! its G-code scan). Refab never bundles, downloads or changes a slicer.
//!
//! - [`locate`]: finding the slicer and asking it who it is;
//! - [`model`]: a model's bounding box and whether it fits;
//! - [`plan`]: the presets, the slicer's config files and command line;
//! - [`run`]: one slicer process, contained, with a time limit;
//! - this module: the service the tools, `POST /v1/jobs` and the design
//!   service call, and the run task with its retries.
//!
//! `AppState` does not carry the slicer's settings (its fields belong to
//! other packages), so they live in a registry by install ID, like the
//! worker host's. Without a registered [`SlicerConfig`], the defaults
//! apply: `REFAB_SLICER_PATH` if set (development), else the program the
//! person chose in Settings › Slicer (`slicer.json` in the data folder;
//! jobs-api spec, "Slicer"), else the standard places.

pub mod http;
pub mod locate;
pub mod model;
pub mod plan;
mod report;
pub mod run;

#[cfg(test)]
mod http_tests;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use refab_config::Quality;
use refab_policy::Action;
use refab_protocol::{JobId, PrinterId, Sha256Hex};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{Semaphore, watch};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::files::FileRecord;
use crate::jobs::{self, JobState, JobView, facts::PrinterCtx};
use crate::notifications::{self, EventKind, NewEvent};
use crate::principal::{Person, Principal};
use crate::state::AppState;

pub use locate::{Found, How, SlicerKind};
pub use run::{ProcessRunner, RunOutcome, RunSpec, Runner};

/// The slicer's settings for one install.
#[derive(Clone)]
pub struct SlicerConfig {
    /// The override (`REFAB_SLICER_PATH`, or a test's program), if any;
    /// then nothing else is tried, not even the person's choice.
    pub path: Option<PathBuf>,
    /// Look in the standard places when no program is given or chosen.
    pub search: bool,
    /// The time limit of one attempt.
    pub timeout: Duration,
    /// The waits before the second and third attempts after a crash.
    pub retry_delays: Vec<Duration>,
    /// Runs the processes.
    pub runner: Arc<dyn Runner>,
    /// Where run folders go; `None`: `slicing` next to the files folder.
    pub work_dir: Option<PathBuf>,
}

impl std::fmt::Debug for SlicerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlicerConfig")
            .field("path", &self.path)
            .field("search", &self.search)
            .field("timeout", &self.timeout)
            .field("retry_delays", &self.retry_delays)
            .field("work_dir", &self.work_dir)
            .finish_non_exhaustive()
    }
}

/// A time limit for people: `10 minutes`, `1 minute`, `30 seconds`.
fn limit_text(d: Duration) -> String {
    let secs = d.as_secs().max(1);
    match (secs % 60, secs / 60) {
        (0, 1) => "1 minute".to_owned(),
        (0, m) => format!("{m} minutes"),
        _ => format!("{secs} seconds"),
    }
}

/// The time limit of one attempt (job-lifecycle spec, "Slicing").
pub const TIMEOUT: Duration = Duration::from_secs(600);
/// The waits before the second and third attempts.
pub const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(30)];
/// The environment variable that overrides the slicer, for development.
pub const PATH_VAR: &str = "REFAB_SLICER_PATH";
/// The file in the data folder that keeps the person's choice.
pub const CHOICE_FILE: &str = "slicer.json";
/// How long a found slicer is trusted before it is asked again.
const FOUND_FOR: Duration = Duration::from_secs(60);

impl Default for SlicerConfig {
    fn default() -> Self {
        SlicerConfig {
            path: std::env::var_os(PATH_VAR)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            search: true,
            timeout: TIMEOUT,
            retry_delays: RETRY_DELAYS.to_vec(),
            runner: Arc::new(ProcessRunner),
            work_dir: None,
        }
    }
}

/// One install's slicing: its settings, the one-at-a-time gate, the runs
/// in this process and the slicer last found.
struct Slicing {
    config: SlicerConfig,
    gate: Semaphore,
    running: Mutex<HashMap<String, watch::Sender<bool>>>,
    found: tokio::sync::Mutex<Cached>,
}

/// What a search last found, and when.
type Cached = Option<(Instant, Option<(Found, How)>)>;

fn registry() -> &'static Mutex<HashMap<String, Arc<Slicing>>> {
    static REG: OnceLock<Mutex<HashMap<String, Arc<Slicing>>>> = OnceLock::new();
    REG.get_or_init(Default::default)
}

/// Use `config` for the install `install_id` from now on (the tray's
/// chosen program, or a test's fake slicer).
pub fn register(install_id: &str, config: SlicerConfig) {
    registry().lock().expect("slicing registry").insert(
        install_id.to_owned(),
        Arc::new(Slicing {
            config,
            gate: Semaphore::new(1),
            running: Mutex::default(),
            found: tokio::sync::Mutex::new(None),
        }),
    );
}

fn of(app: &AppState) -> Arc<Slicing> {
    let id = app.install.install_id.to_string();
    let mut reg = registry().lock().expect("slicing registry");
    reg.entry(id)
        .or_insert_with(|| {
            Arc::new(Slicing {
                config: SlicerConfig::default(),
                gate: Semaphore::new(1),
                running: Mutex::default(),
                found: tokio::sync::Mutex::new(None),
            })
        })
        .clone()
}

fn work_dir(app: &AppState, s: &Slicing) -> PathBuf {
    s.config.work_dir.clone().unwrap_or_else(|| {
        let files = app.files.dir();
        files
            .parent()
            .map_or_else(|| files.join("slicing"), |p| p.join("slicing"))
    })
}

/// The data folder: the files folder's parent.
fn data_dir(app: &AppState) -> PathBuf {
    let files = app.files.dir();
    files.parent().unwrap_or(files).to_path_buf()
}

/// The person's choice as `slicer.json` keeps it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    path: PathBuf,
}

/// The program the person chose, if any (an unreadable or relative entry
/// counts as none).
async fn read_choice(app: &AppState) -> Option<PathBuf> {
    let text = tokio::fs::read(data_dir(app).join(CHOICE_FILE))
        .await
        .ok()?;
    let choice: Choice = serde_json::from_slice(&text).ok()?;
    choice.path.is_absolute().then_some(choice.path)
}

/// Keep `path` as the person's choice, or forget it (`None`).
async fn write_choice(app: &AppState, path: Option<&Path>) -> Result<(), ServiceError> {
    let file = data_dir(app).join(CHOICE_FILE);
    let Some(path) = path else {
        return match tokio::fs::remove_file(&file).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ServiceError::internal(e)),
            _ => Ok(()),
        };
    };
    let text = serde_json::to_vec(&Choice {
        path: path.to_owned(),
    })
    .map_err(ServiceError::internal)?;
    let tmp = file.with_extension("json.tmp");
    tokio::fs::write(&tmp, text)
        .await
        .map_err(ServiceError::internal)?;
    tokio::fs::rename(&tmp, &file)
        .await
        .map_err(ServiceError::internal)
}

/// Ask again: the override, else the person's choice, else the standard
/// places.
async fn search(app: &AppState, s: &Slicing) -> Option<(Found, How)> {
    let chosen = read_choice(app).await;
    let given = match (&s.config.path, &chosen) {
        (Some(p), _) => Some((p.as_path(), How::Override)),
        (None, Some(p)) => Some((p.as_path(), How::Chosen)),
        (None, None) => None,
    };
    let candidates = if s.config.search && given.is_none() {
        locate::candidates(&|k: &str| std::env::var(k).ok())
    } else {
        Vec::new()
    };
    let scratch = work_dir(app, s).join("probe");
    let found = locate::find(s.config.runner.as_ref(), given, &candidates, &scratch).await;
    let _ = tokio::fs::remove_dir_all(&scratch).await;
    found
}

async fn find(app: &AppState, s: &Slicing, refresh: bool) -> Option<(Found, How)> {
    let mut cached = s.found.lock().await;
    if !refresh
        && let Some((at, found)) = cached.as_ref()
        && at.elapsed() < FOUND_FOR
    {
        return found.clone();
    }
    let found = search(app, s).await;
    *cached = Some((Instant::now(), found.clone()));
    found
}

/// The slicer found, as the API gives it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SlicerFound {
    /// Which one.
    pub kind: SlicerKind,
    /// Its name for people.
    pub name: &'static str,
    /// Its version, as its banner says.
    pub version: String,
    /// The program.
    pub path: PathBuf,
}

/// What the PC's slicer is (jobs-api spec, "Slicer"): the window's
/// Settings › Slicer and the phone's line.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SlicerStatus {
    /// The slicer found, if any.
    pub found: Option<SlicerFound>,
    /// How it was found; `None` with `found`.
    pub how: Option<How>,
    /// The program the person chose, if any.
    pub chosen: Option<PathBuf>,
    /// `REFAB_SLICER_PATH` (or a test's program) wins over everything.
    #[serde(rename = "override")]
    pub overridden: bool,
}

async fn view(app: &AppState, s: &Slicing, found: Option<(Found, How)>) -> SlicerStatus {
    let (found, how) = match found {
        Some((f, how)) => (
            Some(SlicerFound {
                kind: f.kind,
                name: f.kind.display(),
                version: f.version,
                path: f.path,
            }),
            Some(how),
        ),
        None => (None, None),
    };
    SlicerStatus {
        found,
        how,
        chosen: read_choice(app).await,
        overridden: s.config.path.is_some(),
    }
}

/// The slicer found now (`refresh`: ask again at once).
pub async fn status(app: &AppState, refresh: bool) -> SlicerStatus {
    let s = of(app);
    let found = find(app, &s, refresh).await;
    view(app, &s, found).await
}

/// Look for the slicer when the server starts (W-11, ADR-0060), in the
/// background, keeping the person's choice; the window and the phone then
/// show it at once. Refab never downloads or bundles a slicer.
pub fn find_at_start(app: &AppState) {
    let app = app.clone();
    tokio::spawn(async move {
        let found = status(&app, true).await;
        match &found.found {
            Some(f) => tracing::info!(slicer = f.name, version = %f.version, "slicer found"),
            None => tracing::info!("no slicer found"),
        }
    });
}

/// `POST /v1/slicer/find` (`Find again`, a person at the PC): forget the
/// person's choice and search again at once.
pub async fn find_again(app: &AppState, person: &Person) -> Result<SlicerStatus, ServiceError> {
    let s = of(app);
    let found = {
        let mut cached = s.found.lock().await;
        write_choice(app, None).await?;
        let found = search(app, &s).await;
        *cached = Some((Instant::now(), found.clone()));
        found
    };
    let detail = match &found {
        Some((f, how)) => json!({"kind": f.kind.as_str(), "version": f.version, "how": how}),
        None => json!({"found": false}),
    };
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(person), "slicer.found", Outcome::Ok).detail(detail),
    )
    .await?;
    Ok(view(app, &s, found).await)
}

/// The words for a program that is not a slicer (`desktop-app.md`).
pub const NOT_A_SLICER: &str = "That program is not OrcaSlicer or PrusaSlicer.";

/// `PUT /v1/slicer` (`Choose…`, a person at the PC): keep `path` as the
/// person's choice if its own `--help` names OrcaSlicer or PrusaSlicer;
/// anything else is `not_a_slicer` and nothing changes.
pub async fn choose(
    app: &AppState,
    person: &Person,
    path: PathBuf,
) -> Result<SlicerStatus, ServiceError> {
    if !path.is_absolute() {
        return Err(ServiceError::BadRequest(
            "path must be the program's full path".into(),
        ));
    }
    let s = of(app);
    let probed = {
        let mut cached = s.found.lock().await;
        let scratch = work_dir(app, &s).join("probe");
        let probed = locate::probe(s.config.runner.as_ref(), &path, &scratch).await;
        let _ = tokio::fs::remove_dir_all(&scratch).await;
        if let Some(found) = &probed {
            write_choice(app, Some(&path)).await?;
            *cached = if s.config.path.is_some() {
                None
            } else {
                Some((Instant::now(), Some((found.clone(), How::Chosen))))
            };
        }
        probed
    };
    let Some(found) = probed else {
        activity::record_alone(
            &app.db,
            Entry::new(
                ActorRef::from(person),
                "slicer.choose_refused",
                Outcome::Refused,
            )
            .detail(json!({"code": "not_a_slicer"})),
        )
        .await?;
        return Err(ServiceError::Conflict {
            code: "not_a_slicer",
            message: NOT_A_SLICER.into(),
        });
    };
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(person), "slicer.chosen", Outcome::Ok)
            .detail(json!({"kind": found.kind.as_str(), "version": found.version})),
    )
    .await?;
    let now = find(app, &s, false).await;
    Ok(view(app, &s, now).await)
}

// --- Requests -----------------------------------------------------------------

/// `slice` (mcp-tools spec): exactly one source, a design version or a
/// model file.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceRequest {
    /// The printer to slice for; exactly one of this and `printer`.
    #[serde(default)]
    pub printer_id: Option<PrinterId>,
    /// `best`: the router picks the printer before slicing (ADR-0046).
    #[serde(default)]
    pub printer: Option<jobs::Best>,
    /// A design (with `version`).
    #[serde(default)]
    pub design_id: Option<String>,
    /// The design's version.
    #[serde(default)]
    pub version: Option<u32>,
    /// One piece of a split version.
    #[serde(default)]
    pub piece: Option<u32>,
    /// An uploaded model file.
    #[serde(default)]
    pub file_id: Option<String>,
    /// The job's display name.
    #[serde(default)]
    pub name: Option<String>,
    /// A material Refab has presets for.
    #[serde(default)]
    pub material: Option<String>,
    /// `draft`, `standard`, `fine` or `strong`.
    #[serde(default)]
    pub quality: Option<String>,
}

/// Where the model came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// An uploaded model file.
    File,
    /// An approved design version (the design service checked it).
    DesignVersion {
        /// `dsn_…`.
        design_id: String,
        /// The version's number.
        version: u32,
        /// The piece of a split version; none for the whole part or plate.
        piece: Option<u32>,
        /// How many pieces the version is split into (0 without a split):
        /// with no `piece`, a split version's plate is sliced.
        pieces: u32,
    },
}

impl Source {
    /// The number of pieces, if this is the plate of a split version.
    fn plate_of(&self) -> Option<u32> {
        match self {
            Source::DesignVersion {
                piece: None,
                pieces,
                ..
            } if *pieces > 0 => Some(*pieces),
            _ => None,
        }
    }
}

/// A model to slice, its source already resolved and allowed: what the
/// design service (P1-09) hands over for an approved version.
#[derive(Clone, Debug)]
pub struct ModelSlice {
    /// The printer.
    pub printer_id: PrinterId,
    /// The model file (`mesh` or `cad`).
    pub model_file_id: String,
    /// Where it came from.
    pub source: Source,
    /// The job's display name; defaults to the file's name.
    pub name: Option<String>,
    /// Defaults to the printer's loaded material, then the install's.
    pub material: Option<String>,
    /// Defaults to the install's default quality.
    pub quality: Option<String>,
}

fn conflict(code: &'static str, message: impl Into<String>) -> ServiceError {
    ServiceError::Conflict {
        code,
        message: message.into(),
    }
}

fn missing(chosen: Option<&Path>) -> ServiceError {
    conflict(
        "slicer_missing",
        match chosen {
            Some(_) => {
                "the slicer chosen in Settings › Slicer on the PC did not answer; choose it again, or install OrcaSlicer or PrusaSlicer on the PC"
            }
            None => {
                "no slicer is installed on the PC: install OrcaSlicer or PrusaSlicer, then try again"
            }
        },
    )
}

/// `slice`: resolve the source, then [`slice_model`].
pub async fn slice(
    app: &AppState,
    who: &Principal,
    req: SliceRequest,
) -> Result<JobView, ServiceError> {
    let (file_id, source) = match (&req.design_id, req.version, &req.file_id) {
        (Some(d), Some(v), None) => {
            let (file, pieces) = design_model(app, d, v, req.piece).await?;
            (
                file,
                Source::DesignVersion {
                    design_id: d.clone(),
                    version: v,
                    piece: req.piece,
                    pieces,
                },
            )
        }
        (None, None, Some(f)) if req.piece.is_none() => (f.clone(), Source::File),
        _ => {
            return Err(ServiceError::BadRequest(
                "give exactly one source: design_id with version (and piece), or file_id".into(),
            ));
        }
    };
    let printer_id = match (req.printer_id, req.printer) {
        (Some(p), None) => p,
        (None, Some(jobs::Best::Best)) => {
            // The router picks before slicing, for the material asked for.
            let file = crate::files::get_file(app, who, &file_id).await?;
            let p = jobs::route::pick_for_model(app, who, &file, req.material.as_deref()).await?;
            let view = slice_model(
                app,
                who,
                ModelSlice {
                    printer_id: p,
                    model_file_id: file_id,
                    source,
                    name: req.name,
                    material: req.material,
                    quality: req.quality,
                },
            )
            .await?;
            jobs::route::mark_picked(app, &view.job_id, ActorRef::from(who)).await?;
            return jobs::view_of(app, &view.job_id).await;
        }
        _ => {
            return Err(ServiceError::BadRequest(
                "give exactly one of printer_id and printer: \"best\"".into(),
            ));
        }
    };
    slice_model(
        app,
        who,
        ModelSlice {
            printer_id,
            model_file_id: file_id,
            source,
            name: req.name,
            material: req.material,
            quality: req.quality,
        },
    )
    .await
}

/// A model's bounding box for routing (configuration spec, "Routing
/// rules", constraint 7), read as [`start_checked`] reads it: `None` for a
/// STEP model (the slicer measures it). An uploaded G-code file is never
/// routed (`routing_needs_a_model`); any other kind is `model_not_sliceable`.
pub(crate) async fn model_size(
    app: &AppState,
    who: &Principal,
    file: &FileRecord,
) -> Result<Option<[f64; 3]>, ServiceError> {
    match file.kind.as_str() {
        "gcode" => return Err(jobs::route::needs_a_model()),
        "mesh" | "cad" => {}
        other => {
            return Err(conflict(
                "model_not_sliceable",
                format!(
                    "a {other} file cannot be sliced: give an STL or 3MF (mesh) or a STEP (cad) file"
                ),
            ));
        }
    }
    let bytes = crate::files::content(app, who, &file.file_id).await?.1;
    let format = model::Format::detect(&file.kind, &file.name, &bytes).ok_or_else(|| {
        conflict(
            "model_not_sliceable",
            "the file is not a model Refab can slice",
        )
    })?;
    Ok(model::measure(format, &bytes)
        .map_err(|e| conflict("model_not_sliceable", e.to_string()))?
        .map(|s| [s.x, s.y, s.z]))
}

/// What job `job` was sliced with: the slicer, the material and the
/// quality (as its plan stores them), or `None` for a job Refab did not
/// slice.
pub(crate) async fn sliced_with(
    app: &AppState,
    job: &JobId,
) -> Result<Option<(SlicerKind, String, String)>, ServiceError> {
    let mut tx = app.db.read().await?;
    let row: Option<(String,)> = sqlx::query_as("SELECT plan FROM slices WHERE job_id = ?")
        .bind(job.as_str())
        .fetch_optional(&mut *tx)
        .await?;
    tx.rollback().await?;
    let Some((plan,)) = row else { return Ok(None) };
    let plan: plan::Plan = serde_json::from_str(&plan).map_err(ServiceError::internal)?;
    Ok(Some((plan.slicer, plan.settings.material, plan.quality)))
}

/// The model file of design `design` version `version`, if a person
/// approved that version (the design service, P1-09: `design_not_approved`
/// for any other): with `piece`, that piece's own STL (`no_such_piece` for
/// a piece the version does not have); else, for a split version, its
/// plate; else its STL, else its 3MF. With it, how many pieces the version
/// has (0 without a split). Whether the file is still the one the approval
/// recorded is checked for every source alike
/// ([`unapproved_design_output`]).
async fn design_model(
    app: &AppState,
    design: &str,
    version: u32,
    piece: Option<u32>,
) -> Result<(String, u32), ServiceError> {
    let v = crate::designs::approved_version(app, design, version).await?;
    let pieces = &v.v.pieces;
    let count = u32::try_from(pieces.len()).map_err(ServiceError::internal)?;
    let file = match piece {
        Some(n) => {
            let Some(p) = pieces
                .iter()
                .find(|p| p["index"].as_u64() == Some(u64::from(n)))
            else {
                return Err(conflict(
                    "no_such_piece",
                    if pieces.is_empty() {
                        format!(
                            "version {version} is not split into pieces: slice it without a piece"
                        )
                    } else {
                        format!(
                            "version {version} has pieces 1 to {}: give one of them",
                            pieces.len()
                        )
                    },
                ));
            };
            p["file_id"]
                .as_str()
                .map(str::to_owned)
                .ok_or(ServiceError::NotFound("piece's model file"))
        }
        None if !pieces.is_empty() => {
            v.v.files
                .plate
                .clone()
                .ok_or(ServiceError::NotFound("split version's plate"))
        }
        None => {
            v.v.files
                .stl
                .clone()
                .or_else(|| v.v.files.threemf.clone())
                .ok_or(ServiceError::NotFound("design version's model file"))
        }
    }?;
    Ok((file, count))
}

/// Slice `m` for its printer: the policy's Prepare check, then
/// [`start_checked`].
pub async fn slice_model(
    app: &AppState,
    who: &Principal,
    m: ModelSlice,
) -> Result<JobView, ServiceError> {
    let actor = jobs::facts::actor(app, who).await?;
    let ctx = jobs::ctx_of(app, &m.printer_id).await?;
    let decision = jobs::decide(
        app,
        &actor,
        Some(&m.printer_id),
        ctx.as_ref(),
        &Action::Prepare,
    )
    .await?;
    if !decision.is_allow() {
        return Err(jobs::refusal(&decision));
    }
    let Some(ctx) = ctx else {
        return Err(ServiceError::NotFound("printer"));
    };
    let file = crate::files::get_file(app, who, &m.model_file_id).await?;
    start_checked(
        app, who, &ctx, file, m.source, m.name, m.material, m.quality,
    )
    .await
}

/// Is `file` a design output that may not be sliced (photos-to-cad spec,
/// "Approval of a design version")? A file linked to a version as one of
/// its outputs may be sliced only if that version is approved and the
/// approval recorded the file's current hash for it. A file not linked but
/// with an output's hash (as built or as approved) is a copy: it may be
/// sliced only if an approved version recorded that hash. Any other file
/// is a plain upload.
pub(crate) async fn unapproved_design_output(
    app: &AppState,
    file: &FileRecord,
) -> Result<bool, ServiceError> {
    let mut tx = app.db.read().await?;
    let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT o.file_id, o.approved_sha256, v.state
           FROM design_outputs o LEFT JOIN design_versions v ON v.version_id = o.version_id
          WHERE o.file_id = ?1 OR o.built_sha256 = ?2 OR o.approved_sha256 = ?2",
    )
    .bind(&file.file_id)
    .bind(&file.sha256)
    .fetch_all(&mut *tx)
    .await?;
    tx.rollback().await?;
    let allowed = |(_, approved, state): &(String, Option<String>, Option<String>)| {
        state.as_deref() == Some("approved") && approved.as_deref() == Some(file.sha256.as_str())
    };
    if let Some(own) = rows.iter().find(|r| r.0 == file.file_id) {
        return Ok(!allowed(own));
    }
    Ok(!rows.is_empty() && !rows.iter().any(allowed))
}

/// The rest of the checks, once the policy allowed Prepare on `ctx`'s
/// printer and `file` was read as `who`; then the job, its slice record
/// and the run (job-lifecycle spec, "Slicing", in its order). The job
/// service's `queue` calls this for a model file.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_checked(
    app: &AppState,
    who: &Principal,
    ctx: &PrinterCtx,
    file: FileRecord,
    source: Source,
    name: Option<String>,
    material: Option<String>,
    quality: Option<String>,
) -> Result<JobView, ServiceError> {
    if !matches!(file.kind.as_str(), "mesh" | "cad") {
        return Err(conflict(
            "model_not_sliceable",
            format!(
                "a {} file cannot be sliced: give an STL or 3MF (mesh) or a STEP (cad) file",
                file.kind
            ),
        ));
    }
    // Every source alike: a design output reached by design and piece or
    // straight by `file_id` needs its version's approval, for this file as
    // it is now.
    if unapproved_design_output(app, &file).await? {
        return Err(conflict(
            "design_not_approved",
            match source {
                Source::File => {
                    "this file is a design's model, and its version is not approved for printing as it is now: a person approves the version in the 3D preview"
                }
                Source::DesignVersion { .. } => {
                    "the model is not the one the person approved: a person approves a version again"
                }
            },
        ));
    }
    let name = name.as_deref().unwrap_or(&file.name).trim().to_owned();
    if !(1..=255).contains(&name.chars().count()) {
        return Err(ServiceError::BadRequest(
            "name must be 1 to 255 characters".into(),
        ));
    }
    let install = {
        let mut tx = app.db.read().await?;
        let i = jobs::facts::install_settings(&mut tx).await;
        tx.rollback().await?;
        i?
    };
    let material_name = material
        .or_else(|| {
            ctx.settings
                .materials_loaded
                .iter()
                .min_by_key(|m| m.slot)
                .map(|m| m.material.clone())
        })
        .unwrap_or_else(|| install.default_material.clone());
    let material = plan::material(&material_name).ok_or_else(|| {
        ServiceError::BadRequest(format!(
            "Refab has no slicing preset for the material {:?}; it has {}",
            material_name.chars().take(32).collect::<String>(),
            plan::MATERIALS
                .iter()
                .map(|m| m.name)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    let quality_tier: Quality = match quality.as_deref() {
        Some(q) => plan::parse_quality(q).ok_or_else(|| {
            ServiceError::BadRequest(
                "quality must be one of draft, standard, fine and strong".into(),
            )
        })?,
        None => install.default_quality,
    };
    let preset = plan::quality(quality_tier);

    let s = of(app);
    // Searched again before each slice (W-11, ADR-0060): a slicer installed
    // or removed since the last look is seen now.
    let Some((found, _)) = find(app, &s, true).await else {
        let given = match &s.config.path {
            Some(p) => Some(p.clone()),
            None => read_choice(app).await,
        };
        return Err(missing(given.as_deref()));
    };
    let (settings, mut warnings) = plan::settings(&ctx.settings, material, preset)
        .map_err(|plan::Incomplete(why)| conflict("profile_incomplete", why))?;

    let bytes = crate::files::content(app, who, &file.file_id).await?.1;
    let format = model::Format::detect(&file.kind, &file.name, &bytes).ok_or_else(|| {
        conflict(
            "model_not_sliceable",
            "the file is not a model Refab can slice",
        )
    })?;
    let volume = [settings.bed_x_mm, settings.bed_y_mm, settings.height_mm];
    let turns = match model::measure(format, &bytes)
        .map_err(|e| conflict("model_not_sliceable", e.to_string()))?
    {
        Some(size) => {
            let turns = model::fit(size, volume).ok_or_else(|| match source.plate_of() {
                // The plate of a split version: each piece is its own
                // design output, approved with it, and may well fit.
                Some(n) => conflict(
                    "plate_too_large",
                    format!(
                        "the plate (all {n} pieces laid out, {:.1} × {:.1} × {:.1} mm) does not fit {} ({} × {} × {} mm): slice each piece on its own instead, with piece 1 to {n}, one job per piece",
                        size.x, size.y, size.z, ctx.name, volume[0], volume[1], volume[2]
                    ),
                ),
                None => conflict(
                    "model_too_large",
                    format!(
                        "the model ({:.1} × {:.1} × {:.1} mm) does not fit {} ({} × {} × {} mm) in any orientation: split it, or slice it for a larger printer",
                        size.x, size.y, size.z, ctx.name, volume[0], volume[1], volume[2]
                    ),
                ),
            })?;
            if !turns.is_empty() {
                warnings.push(format!(
                    "turned {} to fit the build volume",
                    turns
                        .iter()
                        .map(|t| match t {
                            model::Turn::X => "90° about X",
                            model::Turn::Y => "90° about Y",
                            model::Turn::Z => "90° about Z",
                        })
                        .collect::<Vec<_>>()
                        .join(", then ")
                ));
            }
            turns
        }
        None => {
            warnings.push(
                "a STEP model is measured by the slicer; the G-code is checked against the build volume".into(),
            );
            Vec::new()
        }
    };
    let plan = plan::Plan {
        slicer: found.kind,
        slicer_version: found.version.clone(),
        program: found.path.clone(),
        format,
        turns,
        quality: preset.name.to_owned(),
        profile: plan::profile_name(&settings, preset.name),
        settings,
        warnings,
    };
    let job = create(app, who, ctx, &file, &source, &name, &plan).await?;
    spawn(app, &s, &job);
    jobs::view_of(app, &job).await
}

/// The job in `draft`, its slice record, and `slicing`, in one transaction.
async fn create(
    app: &AppState,
    who: &Principal,
    ctx: &PrinterCtx,
    file: &FileRecord,
    source: &Source,
    name: &str,
    plan: &plan::Plan,
) -> Result<JobId, ServiceError> {
    let sha = Sha256Hex::parse(&file.sha256).map_err(ServiceError::internal)?;
    let job = JobId::parse(&crate::ids::new_id("job")).map_err(ServiceError::internal)?;
    let by = ActorRef::from(who);
    let now = app.clock.now().unix_seconds();
    let (design, version, piece) = match source {
        Source::File => (None, None, None),
        Source::DesignVersion {
            design_id,
            version,
            piece,
            ..
        } => (Some(design_id.as_str()), Some(*version), *piece),
    };
    let mut tx = app.db.write().await?;
    jobs::insert_draft(
        &mut tx,
        &job,
        &ctx.printer_id,
        &file.file_id,
        name,
        &sha,
        &jobs::gcode::GcodeFacts::default(),
        &by,
        now,
    )
    .await?;
    sqlx::query(
        "INSERT INTO slices (job_id, state, source_kind, design_id, version, piece, model_file_id,
                             model_sha256, slicer_name, slicer_version, profile, material, quality,
                             plan, warnings, created_at, updated_at)
         VALUES (?, 'slicing', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(job.as_str())
    .bind(if design.is_some() {
        "design_version"
    } else {
        "file"
    })
    .bind(design)
    .bind(version.map(i64::from))
    .bind(piece.map(i64::from))
    .bind(&file.file_id)
    .bind(sha.as_str())
    .bind(plan.slicer.as_str())
    .bind(&plan.slicer_version)
    .bind(&plan.profile)
    .bind(&plan.settings.material)
    .bind(&plan.quality)
    .bind(serde_json::to_string(plan).map_err(ServiceError::internal)?)
    .bind(serde_json::to_string(&plan.warnings).map_err(ServiceError::internal)?)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    // The profile the G-code is made with (ADR-0046, constraint 8): a
    // re-route may only move the job to a printer with the same one.
    sqlx::query("UPDATE jobs SET slice_profile_sha256 = ? WHERE job_id = ?")
        .bind(plan.profile_sha256().as_str())
        .bind(job.as_str())
        .execute(&mut *tx)
        .await?;
    jobs::start_slicing_in(&mut tx, &job, by.clone(), now).await?;
    activity::record(
        &mut tx,
        Entry::new(by, "slice.started", Outcome::Ok)
            .printer(&ctx.printer_id)
            .subject(job.as_str())
            .detail(json!({
                "model_file_id": file.file_id,
                "model_sha256": sha.as_str(),
                "slicer": plan.slicer.as_str(),
                "slicer_version": plan.slicer_version,
                "profile": plan.profile,
                "material": plan.settings.material,
                "quality": plan.quality,
                "turns": plan.turns,
            })),
    )
    .await?;
    tx.commit().await?;
    Ok(job)
}

// --- The run ------------------------------------------------------------------

/// Start the run task for `job` unless one runs in this process.
fn spawn(app: &AppState, s: &Arc<Slicing>, job: &JobId) {
    let rx = {
        let mut running = s.running.lock().expect("slicing runs");
        if running.contains_key(job.as_str()) {
            return;
        }
        let (tx, rx) = watch::channel(false);
        running.insert(job.as_str().to_owned(), tx);
        rx
    };
    let app = app.clone();
    let s = s.clone();
    let job = job.clone();
    tokio::spawn(async move {
        let outcome = run_job(&app, &s, &job, rx).await;
        s.running.lock().expect("slicing runs").remove(job.as_str());
        if let Err(e) = outcome {
            tracing::error!(job = %job, error = %e, "slicing failed inside the server");
            let _ = fail(&app, &job, "internal", "slicing failed inside the server").await;
        }
    });
}

/// A job still `slicing` with no run in this process (the server restarted)
/// is sliced again from the start (job-lifecycle spec, "Slicing").
pub(crate) fn ensure_running(app: &AppState, job: &JobId) {
    spawn(app, &of(app), job);
}

/// Stop `job`'s slicer: it was cancelled.
pub(crate) fn stop(app: &AppState, job: &JobId) {
    let s = of(app);
    if let Some(tx) = s.running.lock().expect("slicing runs").get(job.as_str()) {
        let _ = tx.send(true);
    }
}

/// The stored slice of a job.
struct SliceRow {
    state: String,
    model_file_id: String,
    model_sha256: String,
    plan: plan::Plan,
    attempts: i64,
}

async fn load_row(app: &AppState, job: &JobId) -> Result<Option<SliceRow>, ServiceError> {
    let mut tx = app.db.read().await?;
    let row: Option<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT state, model_file_id, model_sha256, plan, attempts FROM slices WHERE job_id = ?",
    )
    .bind(job.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    tx.rollback().await?;
    row.map(|(state, model_file_id, model_sha256, plan, attempts)| {
        Ok(SliceRow {
            state,
            model_file_id,
            model_sha256,
            plan: serde_json::from_str(&plan).map_err(ServiceError::internal)?,
            attempts,
        })
    })
    .transpose()
}

async fn job_state(app: &AppState, job: &JobId) -> Result<JobState, ServiceError> {
    Ok(jobs::load(app, job).await?.state)
}

/// How one attempt ended.
enum Attempt {
    /// G-code, read and checked.
    Done(Bytes),
    /// Worth another attempt (a crash, no output).
    Retry(&'static str, String),
    /// Final.
    Fail(&'static str, String),
    /// The job was cancelled.
    Cancelled,
}

async fn run_job(
    app: &AppState,
    s: &Slicing,
    job: &JobId,
    cancel: watch::Receiver<bool>,
) -> Result<(), ServiceError> {
    let _permit = s.gate.acquire().await.map_err(ServiceError::internal)?;
    loop {
        let Some(row) = load_row(app, job).await? else {
            return Ok(());
        };
        if row.state != "slicing" {
            return Ok(());
        }
        if job_state(app, job).await? != JobState::Slicing {
            cancelled(app, job).await?;
            return Ok(());
        }
        let attempt_no = row.attempts + 1;
        {
            let mut tx = app.db.write().await?;
            sqlx::query("UPDATE slices SET attempts = ?, updated_at = ? WHERE job_id = ?")
                .bind(attempt_no)
                .bind(app.clock.now().unix_seconds())
                .bind(job.as_str())
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        let dir = work_dir(app, s).join(format!("{}-{attempt_no}", job.as_str()));
        let result = attempt(app, s, &row, &dir, cancel.clone()).await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        match result {
            Ok(Attempt::Done(gcode)) => return done(app, job, &row, gcode).await,
            Ok(Attempt::Cancelled) => return cancelled(app, job).await,
            Ok(Attempt::Fail(code, message)) => return fail(app, job, code, &message).await,
            Ok(Attempt::Retry(code, message)) => {
                let delay = usize::try_from(attempt_no - 1)
                    .ok()
                    .and_then(|i| s.config.retry_delays.get(i));
                match delay {
                    Some(d) => {
                        tracing::warn!(job = %job, attempt = attempt_no, code, "slicer attempt failed; trying again");
                        tokio::select! {
                            () = tokio::time::sleep(*d) => {}
                            () = run::until_cancelled(cancel.clone()) => return cancelled(app, job).await,
                        }
                    }
                    None => return fail(app, job, code, &message).await,
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// One attempt in its own run folder.
async fn attempt(
    app: &AppState,
    s: &Slicing,
    row: &SliceRow,
    dir: &Path,
    cancel: watch::Receiver<bool>,
) -> Result<Attempt, ServiceError> {
    let plan = &row.plan;
    let paths = plan::RunPaths { dir };
    let io = |e: std::io::Error| ServiceError::internal(format!("slicing run folder: {e}"));
    let _ = tokio::fs::remove_dir_all(dir).await;
    tokio::fs::create_dir_all(paths.datadir())
        .await
        .map_err(io)?;
    tokio::fs::create_dir_all(paths.out()).await.map_err(io)?;
    let model = app.files.read(&row.model_file_id).await?;
    if crate::files::sha256_hex(&model) != row.model_sha256 {
        return Ok(Attempt::Fail(
            "model_changed",
            "the model file no longer matches the one the job was made from".into(),
        ));
    }
    tokio::fs::write(paths.model(plan.format), &model)
        .await
        .map_err(io)?;
    for (name, text) in plan.files() {
        tokio::fs::write(dir.join(name), text).await.map_err(io)?;
    }
    let spec = RunSpec {
        program: plan.program.clone(),
        args: plan.args(&paths),
        dir: dir.to_owned(),
        timeout: s.config.timeout,
    };
    let scrub = |t: &str| {
        let t = t.replace(&dir.to_string_lossy().into_owned(), "");
        t.chars().take(300).collect::<String>()
    };
    let name = plan.slicer.display();
    Ok(match s.config.runner.run(&spec, cancel).await {
        RunOutcome::Cancelled => Attempt::Cancelled,
        RunOutcome::TimedOut => Attempt::Fail(
            "timed_out",
            format!(
                "{name} took longer than {} and was stopped",
                limit_text(s.config.timeout)
            ),
        ),
        RunOutcome::NotStarted(why) => Attempt::Fail(
            "slicer_missing",
            format!("{name} could not be started ({why}); check it is still installed on the PC"),
        ),
        RunOutcome::Crashed(why) => Attempt::Retry("crashed", format!("{name} {why}")),
        RunOutcome::Exited { code, tail } if code != 0 => Attempt::Fail(
            "slicer_failed",
            if tail.is_empty() {
                format!("{name} stopped with an error (exit code {code})")
            } else {
                format!("{name} stopped with an error: {}", scrub(&tail))
            },
        ),
        RunOutcome::Exited { .. } => match output(&paths.out()).await {
            Some(path) => {
                let bytes = tokio::fs::read(&path).await.map_err(io)?;
                if bytes.is_empty() {
                    Attempt::Retry("no_output", format!("{name} wrote an empty G-code file"))
                } else if bytes.len() > crate::files::MAX_BYTES {
                    Attempt::Fail(
                        "output_too_large",
                        "the G-code is larger than Refab stores".into(),
                    )
                } else {
                    Attempt::Done(Bytes::from(bytes))
                }
            }
            None => Attempt::Retry("no_output", format!("{name} exited without writing G-code")),
        },
    })
}

/// The G-code the slicer wrote in `out` (the first `.gcode`, by name).
async fn output(out: &Path) -> Option<PathBuf> {
    let mut rd = tokio::fs::read_dir(out).await.ok()?;
    let mut found = Vec::new();
    while let Ok(Some(e)) = rd.next_entry().await {
        let p = e.path();
        let is_file = e.file_type().await.is_ok_and(|t| t.is_file());
        if is_file
            && p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("gcode"))
        {
            found.push(p);
        }
    }
    found.sort();
    found.into_iter().next()
}

/// The G-code is done: check it, store it, point the job at it, `ready`.
async fn done(
    app: &AppState,
    job: &JobId,
    row: &SliceRow,
    gcode: Bytes,
) -> Result<(), ServiceError> {
    let facts = jobs::gcode::read(&gcode);
    let st = &row.plan.settings;
    if let Some(ext) = facts.extents_mm {
        let volume = [st.bed_x_mm, st.bed_y_mm, st.height_mm];
        if (0..3).any(|i| ext[i] > volume[i] + 0.5) {
            return fail(
                app,
                job,
                "model_too_large",
                &format!(
                    "the sliced G-code moves to {:.1} × {:.1} × {:.1} mm, outside the printer's build volume ({} × {} × {} mm)",
                    ext[0], ext[1], ext[2], volume[0], volume[1], volume[2]
                ),
            )
            .await;
        }
    }
    let report = report::read(&gcode);
    let sha = crate::files::sha256_hex(&gcode);
    let file_id = crate::ids::new_id("fil");
    let model_name: Option<(String,)> = {
        let mut tx = app.db.read().await?;
        let n = sqlx::query_as("SELECT name FROM files WHERE file_id = ?")
            .bind(&row.model_file_id)
            .fetch_optional(&mut *tx)
            .await?;
        tx.rollback().await?;
        n
    };
    let stem = model_name
        .as_ref()
        .and_then(|(n,)| {
            Path::new(n)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "model".into());
    let gcode_name: String = format!("{}.gcode", stem.chars().take(240).collect::<String>());
    app.files.write(&file_id, &gcode).await?;
    let now = app.clock.now().unix_seconds();
    let stored = async {
        let mut tx = app.db.write().await?;
        let sha_hex = Sha256Hex::parse(&sha).map_err(ServiceError::internal)?;
        sqlx::query(
            "INSERT INTO files (file_id, kind, name, content_type, size_bytes, sha256,
                                created_by_kind, created_by_id, created_at)
             VALUES (?, 'gcode', ?, 'text/x.gcode', ?, ?, 'system', NULL, ?)",
        )
        .bind(&file_id)
        .bind(&gcode_name)
        .bind(gcode.len() as i64)
        .bind(&sha)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        activity::record(
            &mut tx,
            Entry::new(ActorRef::system(), "file.stored", Outcome::Ok)
                .subject(&file_id)
                .detail(json!({"kind": "gcode", "size_bytes": gcode.len(), "sha256": sha})),
        )
        .await?;
        if !jobs::sliced_in(&mut tx, job, &file_id, &sha_hex, &facts, now).await? {
            tx.rollback().await?;
            return Ok::<bool, ServiceError>(false);
        }
        sqlx::query(
            "UPDATE slices SET state = 'done', gcode_file_id = ?, print_time_s = ?, filament_g = ?,
                    filament_mm = ?, nozzle_c = ?, bed_c = ?, layer_height_mm = ?, updated_at = ?
             WHERE job_id = ?",
        )
        .bind(&file_id)
        .bind(facts.estimated_s.map(i64::from))
        .bind(report.filament_g)
        .bind(report.filament_mm)
        .bind((facts.nozzle_c > 0).then_some(f64::from(facts.nozzle_c)))
        .bind((facts.bed_c > 0).then_some(f64::from(facts.bed_c)))
        .bind(report.layer_height_mm.or(Some(st.layer_mm)))
        .bind(now)
        .bind(job.as_str())
        .execute(&mut *tx)
        .await?;
        let printer: Option<(String,)> =
            sqlx::query_as("SELECT printer_id FROM jobs WHERE job_id = ?")
                .bind(job.as_str())
                .fetch_optional(&mut *tx)
                .await?;
        let mut entry = Entry::new(ActorRef::system(), "slice.done", Outcome::Ok)
            .subject(job.as_str())
            .detail(json!({
                "gcode_file_id": file_id,
                "gcode_sha256": sha,
                "print_time_s": facts.estimated_s,
                "filament_g": report.filament_g,
                "nozzle_c": facts.nozzle_c,
                "bed_c": facts.bed_c,
            }));
        if let Some(p) = printer.and_then(|(p,)| PrinterId::parse(&p).ok()) {
            entry = entry.printer(&p);
        }
        activity::record(&mut tx, entry).await?;
        tx.commit().await?;
        Ok(true)
    }
    .await;
    match stored {
        Ok(true) => Ok(()),
        Ok(false) => {
            app.files.remove(&file_id).await;
            cancelled(app, job).await
        }
        Err(e) => {
            app.files.remove(&file_id).await;
            Err(e)
        }
    }
}

/// The job is no longer slicing (cancelled): the slice is closed.
async fn cancelled(app: &AppState, job: &JobId) -> Result<(), ServiceError> {
    let mut tx = app.db.write().await?;
    sqlx::query(
        "UPDATE slices SET state = 'failed', error_code = 'cancelled',
                error_message = 'the job was cancelled while it was being sliced', updated_at = ?
         WHERE job_id = ? AND state = 'slicing'",
    )
    .bind(app.clock.now().unix_seconds())
    .bind(job.as_str())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Slicing failed: the slice and the job `failed`, and the app is told.
async fn fail(app: &AppState, job: &JobId, code: &str, message: &str) -> Result<(), ServiceError> {
    let now = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    if !jobs::slice_failed_in(&mut tx, job, message, now).await? {
        tx.rollback().await?;
        return cancelled(app, job).await;
    }
    sqlx::query(
        "UPDATE slices SET state = 'failed', error_code = ?, error_message = ?, updated_at = ?
         WHERE job_id = ?",
    )
    .bind(code)
    .bind(message)
    .bind(now)
    .bind(job.as_str())
    .execute(&mut *tx)
    .await?;
    let row = crate::jobs::store::load(&mut tx, job).await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::system(), "slice.failed", Outcome::Error)
            .printer(&row.printer_id)
            .subject(job.as_str())
            .detail(json!({"code": code, "message": message})),
    )
    .await?;
    tx.commit().await?;
    notifications::notify(
        app,
        NewEvent::new(
            EventKind::JobFailed,
            format!("{} could not be sliced", row.name),
        )
        .detail(message)
        .job(job, &row.printer_id),
    )
    .await;
    Ok(())
}

// --- get_slice ----------------------------------------------------------------

/// `get_slice`: a job and what slicing made for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SliceView {
    /// The job.
    pub job: JobView,
    /// The slice; `None` for a job made from ready G-code.
    pub slice: Option<SliceResult>,
}

/// `SliceResult` (mcp-tools spec, shared definitions).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SliceResult {
    /// `slicing`, `done` or `failed`.
    pub state: String,
    /// What was sliced.
    pub source: SliceSource,
    /// The slicer.
    pub slicer: Option<SlicerRef>,
    /// The profile Refab made.
    pub profile: Option<String>,
    /// The material.
    pub material: Option<String>,
    /// The quality.
    pub quality: Option<String>,
    /// The slicer's estimate, s.
    pub print_time_s: Option<i64>,
    /// Filament, g.
    pub filament_g: Option<f64>,
    /// Filament, mm.
    pub filament_mm: Option<f64>,
    /// Highest nozzle target in the G-code, °C.
    pub nozzle_c: Option<f64>,
    /// Highest bed target in the G-code, °C.
    pub bed_c: Option<f64>,
    /// Layer height, mm.
    pub layer_height_mm: Option<f64>,
    /// The G-code file, once done.
    pub gcode_file_id: Option<String>,
    /// Things worth saying.
    pub warnings: Vec<String>,
    /// Why it failed.
    pub error: Option<SliceError>,
}

/// `SliceResult.source`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SliceSource {
    /// `design_version` or `file`.
    pub kind: String,
    /// The design, for a version.
    pub design_id: Option<String>,
    /// The version.
    pub version: Option<i64>,
    /// The piece.
    pub piece: Option<i64>,
    /// The model file.
    pub file_id: String,
}

/// `SliceResult.slicer`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SlicerRef {
    /// `orcaslicer` or `prusaslicer`.
    pub name: String,
    /// Its version.
    pub version: String,
}

/// `SliceResult.error`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SliceError {
    /// Machine-readable.
    pub code: String,
    /// For people.
    pub message: String,
}

/// `get_slice` (`view`): the job and its slice.
pub async fn get_slice(
    app: &AppState,
    who: &Principal,
    job: &JobId,
) -> Result<SliceView, ServiceError> {
    let view = jobs::get(app, who, job).await?;
    if !who.reaches(&view.printer_id) {
        return Err(ServiceError::NotFound("job"));
    }
    let mut tx = app.db.read().await?;
    let row = sqlx::query(
        "SELECT state, source_kind, design_id, version, piece, model_file_id, slicer_name,
                slicer_version, profile, material, quality, print_time_s, filament_g, filament_mm,
                nozzle_c, bed_c, layer_height_mm, gcode_file_id, warnings, error_code, error_message
         FROM slices WHERE job_id = ?",
    )
    .bind(job.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    tx.rollback().await?;
    let slice = row.map(|r| result_of(&r)).transpose()?;
    Ok(SliceView { job: view, slice })
}

fn result_of(r: &sqlx::sqlite::SqliteRow) -> Result<SliceResult, ServiceError> {
    use sqlx::Row;
    let warnings: String = r.try_get("warnings")?;
    let error_code: Option<String> = r.try_get("error_code")?;
    let error_message: Option<String> = r.try_get("error_message")?;
    let slicer_name: Option<String> = r.try_get("slicer_name")?;
    let slicer_version: Option<String> = r.try_get("slicer_version")?;
    Ok(SliceResult {
        state: r.try_get("state")?,
        source: SliceSource {
            kind: r.try_get("source_kind")?,
            design_id: r.try_get("design_id")?,
            version: r.try_get("version")?,
            piece: r.try_get("piece")?,
            file_id: r.try_get("model_file_id")?,
        },
        slicer: slicer_name.map(|name| SlicerRef {
            name,
            version: slicer_version.unwrap_or_else(|| "unknown".into()),
        }),
        profile: r.try_get("profile")?,
        material: r.try_get("material")?,
        quality: r.try_get("quality")?,
        print_time_s: r.try_get("print_time_s")?,
        filament_g: r.try_get("filament_g")?,
        filament_mm: r.try_get("filament_mm")?,
        nozzle_c: r.try_get("nozzle_c")?,
        bed_c: r.try_get("bed_c")?,
        layer_height_mm: r.try_get("layer_height_mm")?,
        gcode_file_id: r.try_get("gcode_file_id")?,
        warnings: serde_json::from_str(&warnings).unwrap_or_default(),
        error: error_code.map(|code| SliceError {
            code,
            message: error_message.unwrap_or_default(),
        }),
    })
}
