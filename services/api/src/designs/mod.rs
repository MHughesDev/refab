//! Designs (P1-09; `photos-to-cad.md`, `job-lifecycle.md` "Design states",
//! `mcp-tools.md` "Design tools", `jobs-api.md` "Designs"): the design
//! state machine, the versions of a design document, capture photos, and
//! the worker runs that turn photos, an uploaded model or a document into
//! a part to print.
//!
//! One service for the design tools and the HTTP routes alike. Every
//! change of a design's state goes through [`store::transition`], which
//! checks [`machine::allowed`] for the actor (a person, an agent or the
//! system) and records it. Approving a version for printing takes a
//! [`Person`]: no agent path reaches it.
//!
//! Design changes are serialized by one lock ([`LOCK`]); the projects lock
//! is taken inside it, never the other way round. No database write
//! transaction is held while a worker run is asked for or a project is
//! changed: both write to the database themselves.

pub mod events;
pub mod guide;
pub mod intake;
pub mod machine;
pub mod photos;
pub mod project;
pub mod revise;
pub mod runner;
pub mod runs;
pub mod semantics;
pub mod store;
pub mod target;
pub mod view;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use refab_config::GrantScope;
use refab_protocol::PrinterId;
use refab_protocol::design::DesignInvalid;
use refab_protocol::worker::tasks::MeasureParams;
use refab_protocol::worker::{RunId, RunPath, Task, TaskParams};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::broadcast;

use crate::db::ts;
use crate::error::ServiceError;
use crate::files::{self, FileKind};
use crate::ids;
use crate::principal::{Person, Principal};
use crate::projects::manifest::{FromKind, Role, Status};
use crate::projects::{self, NewProject};
use crate::state::AppState;
use crate::workers::{InputFile, InputFiles, RunEvent, RunRequest, RunState, SubmitError};
use machine::{Source, State, VersionState, is_busy, is_final};
use project::NewFile;
use runner::Runner;
use store::{Actor, DesignData, DesignRow, PhotoRow, RunRef, VersionData, VersionRow};

pub use runner::HostRunner;

/// Photos a scan needs at least (`photos-to-cad.md`, "Photo rules").
pub const MIN_PHOTOS: usize = 20;
/// Photos the capture card asks for.
pub const RECOMMENDED_PHOTOS: usize = 40;
/// Photos a design holds at most.
pub const MAX_PHOTOS: usize = 200;
/// Designs not yet final, on the install.
pub const MAX_ACTIVE_DESIGNS: i64 = 20;
/// Designs in one project.
pub const MAX_PROJECT_DESIGNS: usize = 20;
/// Versions of one design.
pub const MAX_VERSIONS: u32 = 200;
/// How long `measure_model` waits for its run.
pub const MEASURE_TIMEOUT: Duration = Duration::from_secs(120);
/// People get a design's progress at most this often, besides each change
/// of stage (`app-socket.md`, `design.progress`).
pub const PROGRESS_EVERY: Duration = Duration::from_secs(2);
/// The check bar's bounds, mm (`jobs-api.md`, "Designs").
pub const SCALE_BAR_MM: std::ops::RangeInclusive<f64> = 90.0..=110.0;

/// Serializes every change of a design.
pub(crate) static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// --- Errors -----------------------------------------------------------------------

/// Why a revision was not stored: a service error, or a document that
/// failed its checks (`design_invalid`, with every error found).
#[derive(Debug)]
pub enum Error {
    /// Any other refusal.
    Service(ServiceError),
    /// `design_invalid`.
    Invalid(DesignInvalid),
}

impl From<ServiceError> for Error {
    fn from(e: ServiceError) -> Self {
        Error::Service(e)
    }
}

impl From<DesignInvalid> for Error {
    fn from(e: DesignInvalid) -> Self {
        Error::Invalid(e)
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Error::Service(e.into())
    }
}

fn conflict(code: &'static str, message: impl Into<String>) -> ServiceError {
    ServiceError::Conflict {
        code,
        message: message.into(),
    }
}

fn require(who: &Principal, scope: GrantScope) -> Result<(), ServiceError> {
    if who.may(scope) {
        Ok(())
    } else {
        Err(ServiceError::Forbidden {
            code: "scope_missing",
            message: format!("the agent grant lacks the {scope:?} scope"),
        })
    }
}

fn not_started() -> ServiceError {
    ServiceError::Unavailable("the PC's workers have not started".into())
}

// --- The runtime ---------------------------------------------------------------------

/// A design's run progress, as people get it (paced).
#[derive(Clone, Debug, PartialEq)]
pub struct DesignProgress {
    /// The design.
    pub design_id: String,
    /// Its run's progress.
    pub progress: view::Progress,
}

impl DesignProgress {
    /// The app socket's `design.progress` frame.
    pub fn frame(&self) -> crate::notifications::DesignProgressFrame {
        crate::notifications::DesignProgressFrame {
            design_id: self.design_id.clone(),
            task: self.progress.task.clone(),
            stage: self.progress.stage.clone(),
            fraction: self.progress.fraction,
            message: self.progress.message.clone(),
            queued: self.progress.queued,
        }
    }
}

/// At most one progress message per design every [`PROGRESS_EVERY`],
/// besides each change of stage.
#[derive(Default)]
pub(crate) struct Pacer {
    last: HashMap<String, (Instant, String)>,
}

impl Pacer {
    /// Should this message go to people?
    pub(crate) fn pass(&mut self, design_id: &str, stage: &str, now: Instant) -> bool {
        match self.last.get(design_id) {
            Some((at, s)) if s == stage && now.duration_since(*at) < PROGRESS_EVERY => false,
            _ => {
                self.last
                    .insert(design_id.to_owned(), (now, stage.to_owned()));
                true
            }
        }
    }

    fn forget(&mut self, design_id: &str) {
        self.last.remove(design_id);
    }
}

/// A followed run: its design, its task and its latest progress.
type Followed = (String, String, Option<view::Progress>);

/// The design service's running part: the worker host it asks, each
/// followed run's latest progress, and the paced progress for people.
pub struct Runtime {
    pub(crate) runner: Arc<dyn Runner>,
    /// run ID → (design ID, task, latest progress).
    live: StdMutex<HashMap<String, Followed>>,
    pacer: StdMutex<Pacer>,
    progress: broadcast::Sender<DesignProgress>,
}

impl Runtime {
    /// Start: set `app.designs`, follow the worker host's events, and
    /// follow again every design with a run in progress.
    pub async fn start(
        app: &AppState,
        runner: Arc<dyn Runner>,
    ) -> Result<Arc<Runtime>, ServiceError> {
        let (progress, _) = broadcast::channel(256);
        let rt = Arc::new(Runtime {
            runner,
            live: StdMutex::new(HashMap::new()),
            pacer: StdMutex::new(Pacer::default()),
            progress,
        });
        if app.designs.set(rt.clone()).is_err() {
            return Err(ServiceError::Internal(
                "the design service started twice".into(),
            ));
        }
        let mut events = rt.runner.subscribe();
        let weak = Arc::downgrade(&rt);
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(ev) => match weak.upgrade() {
                        Some(rt) => rt.on_event(ev, Instant::now()),
                        None => break,
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        // The paced progress goes to every open app socket as
        // `design.progress` (`app-socket.md`), through the notifier.
        let mut paced = rt.subscribe();
        let notifier = app.notifier.clone();
        tokio::spawn(async move {
            loop {
                match paced.recv().await {
                    Ok(p) => notifier.publish_design_progress(p.frame()),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        runs::resume(app).await?;
        Ok(rt)
    }

    /// Paced progress of every design's run, for people (the app socket's
    /// `design.progress`).
    pub fn subscribe(&self) -> broadcast::Receiver<DesignProgress> {
        self.progress.subscribe()
    }

    /// A run is followed for `design_id`.
    pub(crate) fn track(&self, design_id: &str, run_id: &RunId, task: &str) {
        self.live.lock().unwrap().insert(
            run_id.to_string(),
            (design_id.to_owned(), task.to_owned(), None),
        );
    }

    /// The design's runs are over.
    pub(crate) fn forget(&self, design_id: &str) {
        self.live
            .lock()
            .unwrap()
            .retain(|_, (d, _, _)| d != design_id);
        self.pacer.lock().unwrap().forget(design_id);
    }

    /// The latest progress of `run_id`.
    pub(crate) fn progress_of(&self, run_id: &str) -> Option<view::Progress> {
        self.live
            .lock()
            .unwrap()
            .get(run_id)
            .and_then(|(_, _, p)| p.clone())
    }

    pub(crate) fn on_event(&self, ev: RunEvent, now: Instant) {
        let (run_id, p) = match ev {
            RunEvent::State { run_id, state, .. } => {
                let mut live = self.live.lock().unwrap();
                let Some((_, task, p)) = live.get_mut(run_id.as_str()) else {
                    return;
                };
                let queued = state == RunState::Queued;
                let next = match p.take() {
                    Some(mut old) => {
                        old.queued = queued;
                        old
                    }
                    None if queued => view::Progress::queued(task),
                    None => view::Progress {
                        task: task.clone(),
                        stage: "starting".into(),
                        fraction: 0.0,
                        message: None,
                        queued: false,
                    },
                };
                *p = Some(next.clone());
                (run_id, next)
            }
            RunEvent::Progress {
                run_id, progress, ..
            } => {
                let mut live = self.live.lock().unwrap();
                let Some((_, task, p)) = live.get_mut(run_id.as_str()) else {
                    return;
                };
                let next = view::Progress {
                    task: task.clone(),
                    stage: progress.stage.as_str().to_owned(),
                    fraction: progress.fraction.get(),
                    message: progress.message.clone(),
                    queued: false,
                };
                *p = Some(next.clone());
                (run_id, next)
            }
            RunEvent::Finished(_) => return,
        };
        let design_id = match self.live.lock().unwrap().get(run_id.as_str()) {
            Some((d, _, _)) => d.clone(),
            None => return,
        };
        if self.pacer.lock().unwrap().pass(&design_id, &p.stage, now) {
            let _ = self.progress.send(DesignProgress {
                design_id,
                progress: p,
            });
        }
    }
}

fn runtime(app: &AppState) -> Option<Arc<Runtime>> {
    app.designs.get().cloned()
}

// --- Reading ---------------------------------------------------------------------------

/// A design as the tools and routes give it: `{design}`, with a version
/// for the calls that have one, and a summary for people.
#[derive(Clone, Debug)]
pub struct Shown {
    /// `Design`.
    pub design: Value,
    /// `DesignVersion`, when the call gives one.
    pub version: Option<Value>,
    /// One or two plain sentences.
    pub summary: String,
}

async fn show(
    app: &AppState,
    row: &DesignRow,
    versions: &[VersionRow],
    version: Option<&VersionRow>,
) -> Result<Shown, ServiceError> {
    let mut tx = app.db.read().await?;
    let photos = store::photos(&mut tx, &row.design_id).await?.len();
    tx.rollback().await?;
    let progress = row.d.run.as_ref().and_then(|r| {
        runtime(app)
            .and_then(|rt| rt.progress_of(&r.run_id))
            .map(|mut p| {
                p.task = r.task.clone();
                p
            })
    });
    Ok(Shown {
        design: view::design(row, versions, photos, progress),
        version: version.map(view::version),
        summary: view::summary(row),
    })
}

async fn load(
    app: &AppState,
    design_id: &str,
) -> Result<(DesignRow, Vec<VersionRow>), ServiceError> {
    if !ids::is_id(design_id, "dsn") {
        return Err(ServiceError::NotFound("design"));
    }
    let mut tx = app.db.read().await?;
    let row = store::load(&mut tx, design_id).await?;
    let versions = match &row {
        Some(_) => store::versions(&mut tx, design_id).await?,
        None => Vec::new(),
    };
    tx.rollback().await?;
    Ok((row.ok_or(ServiceError::NotFound("design"))?, versions))
}

/// `list_designs` and `GET /v1/designs`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListDesigns {
    /// Only this project's.
    #[serde(default)]
    pub project_id: Option<String>,
    /// One state, `active` (not final) or `all`.
    #[serde(default)]
    pub state: Option<String>,
    /// Only designs not failed or abandoned (`list_designs`).
    #[serde(default)]
    pub active_only: Option<bool>,
    /// 1 to 200, default 50.
    #[serde(default)]
    pub limit: Option<u32>,
}

const ALL_STATES: [State; 10] = [
    State::Created,
    State::Capturing,
    State::Reconstructing,
    State::Cleaning,
    State::Intake,
    State::Modeling,
    State::Review,
    State::Approved,
    State::Failed,
    State::Abandoned,
];

/// The install's designs, newest first (`view`).
pub async fn list(
    app: &AppState,
    who: &Principal,
    q: ListDesigns,
) -> Result<Vec<Value>, ServiceError> {
    require(who, GrantScope::View)?;
    let limit = q.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(ServiceError::BadRequest("limit must be 1 to 200".into()));
    }
    let states: Vec<State> = match (q.state.as_deref(), q.active_only) {
        (Some("all"), _) | (None, Some(false)) => ALL_STATES.to_vec(),
        (Some("active"), _) | (None, Some(true)) => {
            ALL_STATES.into_iter().filter(|s| !is_final(*s)).collect()
        }
        // Without a filter the tool lists every design; the route lists the
        // active ones (`jobs-api.md`), and passes `active` itself.
        (None, None) => ALL_STATES.to_vec(),
        (Some(s), _) => vec![
            machine::parse_state(s)
                .ok_or_else(|| ServiceError::BadRequest(format!("unknown state {s}")))?,
        ],
    };
    let mut tx = app.db.read().await?;
    let rows = store::list(&mut tx, q.project_id.as_deref(), &states, limit).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let versions = store::versions(&mut tx, &row.design_id).await?;
        let photos = store::photos(&mut tx, &row.design_id).await?.len();
        let progress = row.d.run.as_ref().and_then(|r| {
            runtime(app)
                .and_then(|rt| rt.progress_of(&r.run_id))
                .map(|mut p| {
                    p.task = r.task.clone();
                    p
                })
        });
        out.push(view::design(row, &versions, photos, progress));
    }
    tx.rollback().await?;
    Ok(out)
}

/// A design and one version: `version` if given, else the latest (`view`).
pub async fn get(
    app: &AppState,
    who: &Principal,
    design_id: &str,
    version: Option<u32>,
) -> Result<Shown, ServiceError> {
    require(who, GrantScope::View)?;
    let (row, versions) = load(app, design_id).await?;
    let v = match version {
        Some(n) => Some(
            versions
                .iter()
                .find(|v| v.version == n)
                .ok_or(ServiceError::NotFound("version"))?,
        ),
        None => versions.last(),
    };
    show(app, &row, &versions, v).await
}

/// One version by its ID (`view`).
pub async fn get_version(
    app: &AppState,
    who: &Principal,
    version_id: &str,
) -> Result<Value, ServiceError> {
    require(who, GrantScope::View)?;
    if !ids::is_id(version_id, "dsv") {
        return Err(ServiceError::NotFound("version"));
    }
    let mut tx = app.db.read().await?;
    let v = store::version_by_id(&mut tx, version_id).await?;
    tx.rollback().await?;
    Ok(view::version(&v.ok_or(ServiceError::NotFound("version"))?))
}

/// `get_design_schema` (`view`).
pub fn schema(who: &Principal) -> Result<Value, ServiceError> {
    require(who, GrantScope::View)?;
    Ok(guide::schema_answer().clone())
}

/// `get_compute_status` (`view`).
pub fn compute(app: &AppState, who: &Principal) -> Result<Value, ServiceError> {
    require(who, GrantScope::View)?;
    let rt = runtime(app).ok_or_else(not_started)?;
    serde_json::to_value(rt.runner.compute_status()).map_err(ServiceError::internal)
}

// --- Creating ------------------------------------------------------------------------------

/// `create_design`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDesign {
    /// 1 to 64 characters.
    pub name: String,
    /// Where it starts.
    pub source: Source,
    /// What the person wants.
    #[serde(default)]
    pub description: Option<String>,
    /// The uploaded model (`model` only).
    #[serde(default)]
    pub file_id: Option<String>,
    /// The printer it is for.
    #[serde(default)]
    pub printer_id: Option<PrinterId>,
    /// The project to put it in.
    #[serde(default)]
    pub project_id: Option<String>,
}

fn printer_allowed(who: &Principal, printer: &str) -> Result<(), ServiceError> {
    let p = PrinterId::parse(printer)
        .map_err(|_| ServiceError::BadRequest("printer_id is not a printer ID".into()))?;
    if who.reaches(&p) {
        Ok(())
    } else {
        Err(ServiceError::Forbidden {
            code: "printer_not_allowed",
            message: format!(
                "printer {p} is not in this agent's printer allow-list; a person can change it in the tray on the PC"
            ),
        })
    }
}

/// Start a design (`design`). A refusal stores nothing.
pub async fn create(
    app: &AppState,
    who: &Principal,
    req: NewDesign,
) -> Result<Shown, ServiceError> {
    require(who, GrantScope::Design)?;
    let name = req.name.trim().to_owned();
    if !(1..=64).contains(&name.chars().count()) {
        return Err(ServiceError::BadRequest(
            "name must be 1 to 64 characters".into(),
        ));
    }
    if req
        .description
        .as_ref()
        .is_some_and(|d| d.chars().count() > 4000)
    {
        return Err(ServiceError::BadRequest(
            "description is at most 4000 characters".into(),
        ));
    }
    match (req.source, &req.file_id) {
        (Source::Model, None) => {
            return Err(ServiceError::BadRequest(
                "source model needs a file_id".into(),
            ));
        }
        (Source::Photos | Source::Description, Some(_)) => {
            return Err(ServiceError::BadRequest(
                "file_id is for source model only".into(),
            ));
        }
        _ => {}
    }
    if let Some(p) = &req.printer_id {
        printer_allowed(who, p.as_str())?;
    }
    let rt = runtime(app);

    let _g = LOCK.lock().await;
    let mut tx = app.db.read().await?;
    if store::active_count(&mut tx).await? >= MAX_ACTIVE_DESIGNS {
        tx.rollback().await?;
        return Err(conflict(
            "too_many_designs",
            "there are 20 designs in progress; finish or abandon one first",
        ));
    }
    let model = match &req.file_id {
        Some(f) => {
            let row = match ids::is_id(f, "fil") {
                true => projects::index::file(&mut tx, f).await?,
                false => None,
            };
            let row = row
                .filter(|r| r.deleted_at.is_none())
                .ok_or(ServiceError::NotFound("file"))?;
            if !matches!(row.kind.as_str(), "mesh" | "cad") {
                tx.rollback().await?;
                return Err(ServiceError::BadRequest(
                    "the file is not a mesh or CAD model".into(),
                ));
            }
            if row.project_id.is_some() && row.project_id != req.project_id {
                tx.rollback().await?;
                return Err(ServiceError::BadRequest(
                    "the file belongs to another project".into(),
                ));
            }
            Some((f.clone(), row))
        }
        None => None,
    };
    tx.rollback().await?;
    if let Some(project_id) = &req.project_id {
        let p = projects::get(app, who, project_id).await?;
        if p.manifest.status == Status::Archived {
            return Err(ServiceError::BadRequest("the project is archived".into()));
        }
        if p.manifest.designs.len() >= MAX_PROJECT_DESIGNS {
            return Err(conflict(
                "too_many_designs",
                "the project holds 20 designs; put this design in another project",
            ));
        }
    }

    let design_id = ids::new_id("dsn");
    // The first run is asked for before anything is stored.
    let first = match req.source {
        Source::Description => None,
        Source::Photos => {
            let rt = rt.as_ref().ok_or_else(not_started)?;
            if !rt.runner.compute_status().engine_pack.installed {
                // Wanted on first need (W-11): the tray downloads it.
                let adding = rt.runner.want_engine();
                return Err(conflict(
                    "engine_missing",
                    crate::workers::engine_need::missing_words(adding.as_ref()),
                ));
            }
            None
        }
        Source::Model => {
            let rt = rt.as_ref().ok_or_else(not_started)?;
            let (file_id, row) = model.as_ref().expect("checked above");
            let request = runs::prepare_request(&design_id, file_id, &row.name, &row.kind);
            let task = request.task;
            let run_id = rt
                .runner
                .submit(request)
                .await
                .map_err(ServiceError::from)?;
            Some((run_id, task))
        }
    };

    let project_id = match &req.project_id {
        Some(p) => p.clone(),
        None => {
            let made = projects::create(
                app,
                who,
                NewProject {
                    name: name.clone(),
                    file_ids: Vec::new(),
                    note: None,
                },
            )
            .await;
            match made {
                Ok(p) => p.manifest.project_id,
                Err(e) => {
                    if let Some(rt) = &rt {
                        rt.runner.cancel_design(&design_id);
                    }
                    return Err(e);
                }
            }
        }
    };

    let now = ts(app.clock.now());
    let actor = Actor::of(who);
    let mut answers = Map::new();
    if let Some(p) = &req.printer_id {
        answers.insert("printer_id".into(), json!(p));
    }
    let mut row = DesignRow {
        design_id: design_id.clone(),
        project_id,
        state: State::Created,
        d: DesignData {
            name,
            source: req.source,
            description: req.description.clone(),
            model_file_id: req.file_id.clone(),
            state_reason: None,
            prior_state: None,
            answers,
            scale_bar_mm: None,
            scan: None,
            scan_cad_mesh: None,
            scan_tier: None,
            scan_pipeline: None,
            fell_back: false,
            run: first.as_ref().map(|(id, task)| RunRef {
                run_id: id.to_string(),
                task: task.as_str().to_owned(),
            }),
            created_by: actor.clone(),
        },
        created_at: now,
        updated_at: now,
    };
    let stored = async {
        let mut tx = app.db.write().await?;
        store::insert(&mut tx, &row).await?;
        store::transition_from(&mut tx, &mut row, None, State::Created, &actor, None, now).await?;
        let next = match req.source {
            Source::Photos => State::Capturing,
            Source::Model => State::Cleaning,
            Source::Description => State::Intake,
        };
        store::transition(&mut tx, &mut row, next, &Actor::system(), None, now).await?;
        store::save(&mut tx, &row).await?;
        store::log(
            &mut tx,
            &actor,
            "design.created",
            &design_id,
            json!({"source": machine::source_str(req.source), "project_id": row.project_id}),
        )
        .await?;
        tx.commit().await?;
        Ok::<(), ServiceError>(())
    }
    .await;
    if let Err(e) = stored {
        if let Some(rt) = &rt {
            rt.runner.cancel_design(&design_id);
        }
        return Err(e);
    }

    let mut new = Vec::new();
    if let Some((file_id, f)) = &model
        && f.project_id.is_none()
    {
        let role = Role::of_loose_kind(&f.kind);
        new.push(NewFile {
            file_id: file_id.clone(),
            path: format!(
                "{}/{}",
                role.folder(),
                projects::manifest::clean_name(&f.name)
            ),
            role,
            sha256: f.sha256.clone(),
            bytes: f.size_bytes.max(0) as u64,
            media_type: f
                .content_type
                .clone()
                .unwrap_or_else(|| "application/octet-stream".into()),
            kind: FromKind::Upload,
            version: None,
            created_by: actor.clone(),
        });
    }
    project::sync(app, &row, &[], new, Vec::new(), Vec::new()).await?;
    if let (Some((run_id, task)), Some(rt)) = (first, &rt) {
        let _ = rt;
        runs::follow(app, design_id.clone(), run_id, task.as_str());
    }
    show(app, &row, &[], None).await
}

// --- Intake ----------------------------------------------------------------------------------

/// Record intake answers (`design`): merged, a key given again replaces
/// the earlier answer. It changes no state.
pub async fn answer_intake(
    app: &AppState,
    who: &Principal,
    design_id: &str,
    answers: Map<String, Value>,
) -> Result<Shown, ServiceError> {
    require(who, GrantScope::Design)?;
    if answers.is_empty() {
        return Err(ServiceError::BadRequest("answers is empty".into()));
    }
    if let Some(p) = answers.get("printer_id").and_then(Value::as_str) {
        printer_allowed(who, p)?;
    }
    let _g = LOCK.lock().await;
    let (mut row, versions) = load(app, design_id).await?;
    if is_final(row.state) {
        return Err(conflict(
            "design_final",
            "the design is failed or abandoned",
        ));
    }
    let keys: Vec<String> = answers.keys().cloned().collect();
    row.d.answers.extend(answers);
    row.updated_at = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    store::save(&mut tx, &row).await?;
    store::log(
        &mut tx,
        &Actor::of(who),
        "design.intake_answered",
        design_id,
        json!({"keys": keys}),
    )
    .await?;
    tx.commit().await?;
    show(app, &row, &versions, None).await
}

// --- Revisions ------------------------------------------------------------------------------

/// `update_design`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    /// The design.
    pub design_id: String,
    /// Its latest version; 0 before the first.
    pub base_version: u32,
    /// What changed, for the person.
    pub change_summary: String,
    /// A whole document.
    #[serde(default)]
    pub document: Option<Value>,
    /// New parameter values.
    #[serde(default)]
    pub parameters: Option<Map<String, Value>>,
    /// A JSON Patch.
    #[serde(default)]
    pub patch: Option<Vec<Value>>,
}

/// Every `fil_…` string in a document's references.
fn referenced_files(doc: &Value) -> Vec<String> {
    doc["references"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["source"].as_str())
        .filter(|s| s.starts_with("fil_"))
        .map(str::to_owned)
        .collect()
}

fn ref_path(key: &str, ext: &str) -> Result<RunPath, ServiceError> {
    RunPath::parse(&format!("in/refs/{key}.{ext}")).map_err(ServiceError::internal)
}

/// A revision (`design`): applied to the latest version's document,
/// checked whole, stored as the next version, and built. A refusal stores
/// nothing.
pub async fn update(app: &AppState, who: &Principal, req: Revision) -> Result<Shown, Error> {
    require(who, GrantScope::Design)?;
    let change = match (req.document, req.parameters, req.patch) {
        (Some(d), None, None) => revise::Change::Document(d),
        (None, Some(p), None) => revise::Change::Parameters(p),
        (None, None, Some(p)) => revise::Change::Patch(p),
        _ => {
            return Err(ServiceError::BadRequest(
                "give exactly one of document, parameters and patch".into(),
            )
            .into());
        }
    };
    let summary = req.change_summary.trim().to_owned();
    if !(1..=500).contains(&summary.chars().count()) {
        return Err(
            ServiceError::BadRequest("change_summary must be 1 to 500 characters".into()).into(),
        );
    }
    let rt = runtime(app).ok_or_else(not_started)?;

    let _g = LOCK.lock().await;
    let (mut row, mut versions) = load(app, &req.design_id).await?;
    if is_final(row.state) {
        return Err(conflict("design_final", "the design is failed or abandoned").into());
    }
    if is_busy(row.state) {
        return Err(conflict(
            "design_busy",
            format!(
                "the design is {}; wait until it is in intake or review",
                machine::state_str(row.state)
            ),
        )
        .into());
    }
    if !intake::complete(row.d.source, &row.d.answers) {
        return Err(conflict(
            "intake_incomplete",
            "answer the required intake questions first (answer_intake)",
        )
        .into());
    }
    let latest = versions.last().map_or(0, |v| v.version);
    if req.base_version != latest {
        return Err(conflict(
            "version_conflict",
            format!("the latest version is {latest}; revise that one"),
        )
        .into());
    }
    if latest >= MAX_VERSIONS {
        return Err(conflict(
            "too_many_versions",
            "the design has 200 versions; start a new design",
        )
        .into());
    }
    let base = versions.last().map(|v| &v.v.document);
    let doc = revise::apply(base, &change)?;

    // The files the document refers to, and whether each is a model here.
    let mut tx = app.db.read().await?;
    let mut ok_files = HashMap::new();
    for f in referenced_files(&doc) {
        let row = match ids::is_id(&f, "fil") {
            true => projects::index::file(&mut tx, &f).await?,
            false => None,
        };
        if let Some(r) =
            row.filter(|r| r.deleted_at.is_none() && matches!(r.kind.as_str(), "mesh" | "cad"))
        {
            ok_files.insert(f, r.kind);
        }
    }
    tx.rollback().await?;
    let model_kind = match &row.d.model_file_id {
        Some(f) => {
            let mut tx = app.db.read().await?;
            let k = projects::index::file(&mut tx, f).await?.map(|r| r.kind);
            tx.rollback().await?;
            k
        }
        None => None,
    };
    let has = revise::Has {
        scan: row.d.scan.is_some(),
        model: row.d.source == Source::Model && row.d.scan.is_some(),
    };
    let bytes = revise::check(&doc, has, &|f: &str| ok_files.contains_key(f))?;

    // The build's references.
    let mut references = BTreeMap::new();
    for r in doc["references"].as_array().into_iter().flatten() {
        let Some(source) = r["source"].as_str() else {
            continue;
        };
        let cad_mesh = row.d.scan_cad_mesh.clone().or_else(|| {
            row.d
                .scan
                .as_ref()
                .and_then(|s| s["mesh_file_id"].as_str().map(str::to_owned))
        });
        let (file_id, ext) = match source {
            "design_scan" => (cad_mesh, "stl"),
            "design_model" if model_kind.as_deref() == Some("cad") => {
                (row.d.model_file_id.clone(), "step")
            }
            "design_model" => (cad_mesh, "stl"),
            f => (
                Some(f.to_owned()),
                if ok_files.get(f).map(String::as_str) == Some("cad") {
                    "step"
                } else {
                    "stl"
                },
            ),
        };
        let Some(file_id) = file_id else { continue };
        references.insert(
            source.to_owned(),
            InputFile {
                file_id,
                path: ref_path(source, ext)?,
            },
        );
    }

    // The document is stored as a file of the project, then the build is
    // asked for; only then is the version stored.
    let sha = files::sha256_hex(&bytes);
    let doc_file = files::store(
        app,
        who,
        &files::NewFile {
            kind: FileKind::Cad,
            name: "design.json".into(),
            content_type: Some("application/json".into()),
        },
        Bytes::from(bytes),
    )
    .await?;
    let target = target::resolve(app, &row.d.answers).await?;
    let request = runs::build_request(
        &row.design_id,
        &doc_file.file_id,
        references,
        target.as_ref().map(|(t, _)| t.clone()),
        revise::mesh_only(&doc),
    );
    let run_id = match rt.runner.submit(request).await {
        Ok(id) => id,
        Err(e) => {
            app.files.remove(&doc_file.file_id).await;
            return Err(ServiceError::from(e).into());
        }
    };

    let now = ts(app.clock.now());
    let actor = Actor::of(who);
    let version = latest + 1;
    let v = VersionRow {
        version_id: ids::new_id("dsv"),
        design_id: row.design_id.clone(),
        version,
        state: VersionState::Building,
        v: VersionData {
            parent_version: (latest > 0).then_some(latest),
            change_kind: change.kind().to_owned(),
            change_summary: summary,
            document: doc,
            document_sha256: sha,
            document_file_id: doc_file.file_id.clone(),
            files: store::VersionFiles::default(),
            renders: Vec::new(),
            key_dimensions: Vec::new(),
            bounding_box_mm: None,
            volume_mm3: None,
            target: target.map(|(_, shown)| shown),
            fits_target: None,
            pieces: Vec::new(),
            warnings: Vec::new(),
            errors: Vec::new(),
            approved: None,
            run_id: Some(run_id.to_string()),
            created_by: actor.clone(),
        },
        created_at: now,
    };
    let stored = async {
        let mut tx = app.db.write().await?;
        row.d.prior_state = Some(row.state);
        row.d.run = Some(RunRef {
            run_id: run_id.to_string(),
            task: Task::CadBuild.as_str().to_owned(),
        });
        store::insert_version(&mut tx, &v).await?;
        store::transition(&mut tx, &mut row, State::Modeling, &actor, None, now).await?;
        row.updated_at = now;
        store::save(&mut tx, &row).await?;
        store::log(
            &mut tx,
            &actor,
            "design.version_created",
            &row.design_id,
            json!({"version": version, "change": change.kind()}),
        )
        .await?;
        tx.commit().await?;
        Ok::<(), ServiceError>(())
    }
    .await;
    if let Err(e) = stored {
        rt.runner.cancel_design(&row.design_id);
        return Err(e.into());
    }
    versions.push(v);
    let new = vec![NewFile {
        file_id: doc_file.file_id.clone(),
        path: project::version_path(Role::Cad, &row.design_id, version, "design.json"),
        role: Role::Cad,
        sha256: doc_file.sha256.clone(),
        bytes: doc_file.size_bytes.max(0) as u64,
        media_type: "application/json".into(),
        kind: FromKind::DesignVersion,
        version: Some(version),
        created_by: actor,
    }];
    project::sync(app, &row, &versions, new, Vec::new(), Vec::new()).await?;
    runs::follow(app, row.design_id.clone(), run_id, Task::CadBuild.as_str());
    let last = versions.last();
    Ok(show(app, &row, &versions, last).await?)
}

// --- Measuring and preview -------------------------------------------------------------------

/// `measure_model`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measure {
    /// The design.
    pub design_id: String,
    /// `scan` or `version`.
    pub target: String,
    /// The version, for `version`.
    #[serde(default)]
    pub version: Option<u32>,
    /// What to measure.
    pub measurements: Vec<Value>,
}

/// Measure the scan or a built version (`design`), waiting at most
/// [`MEASURE_TIMEOUT`].
pub async fn measure(app: &AppState, who: &Principal, req: Measure) -> Result<Value, ServiceError> {
    require(who, GrantScope::Design)?;
    let rt = runtime(app).ok_or_else(not_started)?;
    let params: MeasureParams = serde_json::from_value(json!({ "measurements": req.measurements }))
        .map_err(|e| ServiceError::BadRequest(format!("a measurement is incomplete: {e}")))?;
    let params = TaskParams::MeshMeasure(params);
    let (row, versions) = load(app, &req.design_id).await?;
    let (file_id, version) = match req.target.as_str() {
        "scan" => (
            row.d
                .scan
                .as_ref()
                .and_then(|s| s["mesh_file_id"].as_str().map(str::to_owned)),
            None,
        ),
        "version" => {
            let v = match req.version {
                Some(n) => versions.iter().find(|v| v.version == n),
                None => versions.iter().rev().find(|v| view::is_built(v)),
            };
            match v.filter(|v| view::is_built(v)) {
                Some(v) => (v.v.files.stl.clone(), Some(v.version)),
                None => (None, req.version),
            }
        }
        _ => return Err(ServiceError::BadRequest("target is scan or version".into())),
    };
    let Some(file_id) = file_id else {
        return Err(conflict(
            "not_ready",
            "there is no scan or built version to measure yet",
        ));
    };
    let request = RunRequest {
        task: Task::MeshMeasure,
        inputs: BTreeMap::from([(
            "mesh".to_owned(),
            InputFiles::File(InputFile {
                file_id,
                path: RunPath::parse("in/mesh.stl").map_err(ServiceError::internal)?,
            }),
        )]),
        params: params.to_object(),
        design_id: Some(row.design_id.clone()),
        limits: None,
    };
    let run_id = rt.runner.submit(request).await.map_err(|e| match e {
        SubmitError::Busy => conflict("busy", "the PC's workers are full; try again in a minute"),
        other => other.into(),
    })?;
    let outcome = match tokio::time::timeout(MEASURE_TIMEOUT, rt.runner.wait(&run_id)).await {
        Ok(o) => o,
        Err(_) => {
            return Err(conflict(
                "timed_out",
                "the measurement took longer than 120 s",
            ));
        }
    };
    let outcome =
        outcome.ok_or_else(|| ServiceError::Internal("the measure run was lost".into()))?;
    if outcome.state != RunState::Succeeded {
        return Err(ServiceError::Unavailable(
            outcome
                .message
                .unwrap_or_else(|| "the measurement failed".into()),
        ));
    }
    let mut results: Vec<Value> = outcome
        .data
        .and_then(|d| d.get("results").cloned())
        .and_then(|r| r.as_array().cloned())
        .unwrap_or_default();
    for r in &mut results {
        for l in r
            .get_mut("loops")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(o) = l.as_object_mut() {
                o.entry("diameter").or_insert(Value::Null);
            }
        }
    }
    Ok(json!({"target": req.target, "version": version, "results": results}))
}

/// What the 3D preview card shows (`render_preview`; `design`). Starts no
/// run.
pub async fn preview(
    app: &AppState,
    who: &Principal,
    design_id: &str,
    version: Option<u32>,
) -> Result<Value, ServiceError> {
    require(who, GrantScope::Design)?;
    let (row, versions) = load(app, design_id).await?;
    let built = match version {
        Some(n) => Some(
            versions
                .iter()
                .find(|v| v.version == n)
                .ok_or(ServiceError::NotFound("version"))?,
        )
        .filter(|v| view::is_built(v)),
        None => versions.iter().rev().find(|v| view::is_built(v)),
    };
    if version.is_some() && built.is_none() {
        return Err(conflict("not_ready", "that version is not built"));
    }
    if let Some(v) = built {
        let glb =
            v.v.files
                .glb
                .clone()
                .ok_or_else(|| conflict("not_ready", "the version has no preview"))?;
        return Ok(json!({
            "design_id": row.design_id,
            "version": v.version,
            "version_id": v.version_id,
            "version_state": v.state.as_str(),
            "glb_file_id": glb,
            "renders": v.v.renders,
            "key_dimensions": v.v.key_dimensions,
            "bounding_box_mm": v.v.bounding_box_mm.clone().unwrap_or(json!({"x": 0, "y": 0, "z": 0})),
            "target_printer_id": v.v.target.as_ref().and_then(|t| t.get("printer_id").cloned()),
            "fits_target": v.v.fits_target,
            "pieces": v.v.pieces.len(),
        }));
    }
    let Some(scan) = &row.d.scan else {
        return Err(conflict(
            "not_ready",
            "there is no scan, model or built version yet",
        ));
    };
    Ok(json!({
        "design_id": row.design_id,
        "version": null,
        "version_id": null,
        "version_state": null,
        "glb_file_id": scan["preview_file_id"],
        "renders": scan["renders"],
        "key_dimensions": [],
        "bounding_box_mm": scan["bounding_box_mm"],
        "target_printer_id": null,
        "fits_target": null,
        "pieces": 0,
    }))
}

// --- Ending ------------------------------------------------------------------------------------

/// Abandon a design (an agent with `design`, or a person): its runs are
/// cancelled; a version being built becomes `build_failed`.
pub async fn abandon(
    app: &AppState,
    who: &Principal,
    design_id: &str,
) -> Result<Shown, ServiceError> {
    require(who, GrantScope::Design)?;
    let _g = LOCK.lock().await;
    let (mut row, mut versions) = load(app, design_id).await?;
    if is_final(row.state) {
        return Err(conflict(
            "design_final",
            "the design is already failed or abandoned",
        ));
    }
    let actor = Actor::of(who);
    let now = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    for v in versions
        .iter_mut()
        .filter(|v| v.state == VersionState::Building)
    {
        v.state = VersionState::BuildFailed;
        v.v.errors = vec![json!({
            "code": "cancelled",
            "path": "",
            "feature_id": null,
            "message": "The design was abandoned while this version was being built.",
        })];
        store::save_version(&mut tx, v).await?;
    }
    row.d.run = None;
    row.d.prior_state = None;
    store::transition(&mut tx, &mut row, State::Abandoned, &actor, None, now).await?;
    row.updated_at = now;
    store::save(&mut tx, &row).await?;
    store::log(&mut tx, &actor, "design.abandoned", design_id, json!({})).await?;
    tx.commit().await?;
    if let Some(rt) = runtime(app) {
        rt.runner.cancel_design(design_id);
        rt.forget(design_id);
    }
    project::sync(app, &row, &versions, Vec::new(), Vec::new(), Vec::new()).await?;
    show(app, &row, &versions, None).await
}

// --- The person's capture ------------------------------------------------------------------

fn photo_json(p: &PhotoRow) -> Value {
    json!({
        "file_id": p.file_id,
        "index": p.index,
        "bytes": p.bytes,
        "width_px": p.width_px,
        "height_px": p.height_px,
        "sha256": p.sha256,
        "created_at": crate::db::from_epoch(p.created_at),
    })
}

/// A design's photos, in order (`view`).
pub async fn photos(
    app: &AppState,
    who: &Principal,
    design_id: &str,
) -> Result<Vec<Value>, ServiceError> {
    require(who, GrantScope::View)?;
    let _ = load(app, design_id).await?;
    let mut tx = app.db.read().await?;
    let list = store::photos(&mut tx, design_id).await?;
    tx.rollback().await?;
    Ok(list.iter().map(photo_json).collect())
}

/// A stored photo: whether it is new, the photo, and how many there are.
#[derive(Clone, Debug)]
pub struct AddedPhoto {
    /// `false`: the same bytes were already stored.
    pub created: bool,
    /// The photo.
    pub photo: Value,
    /// How many the design holds.
    pub count: usize,
}

/// Add a capture photo (a person only).
pub async fn add_photo(
    app: &AppState,
    person: &Person,
    design_id: &str,
    bytes: Bytes,
) -> Result<AddedPhoto, ServiceError> {
    if bytes.len() > photos::MAX_BYTES {
        return Err(ServiceError::Conflict {
            code: "too_large",
            message: "a photo is at most 20 MiB".into(),
        });
    }
    let (clean, size) = photos::check(&bytes).map_err(|why| ServiceError::Conflict {
        code: "bad_photo",
        message: why.into(),
    })?;
    let sha = files::sha256_hex(&clean);
    let who = Principal::Person(person.clone());
    let _g = LOCK.lock().await;
    let (row, versions) = load(app, design_id).await?;
    if row.state != State::Capturing {
        return Err(conflict("not_capturing", "the design is not taking photos"));
    }
    let mut tx = app.db.read().await?;
    let list = store::photos(&mut tx, design_id).await?;
    tx.rollback().await?;
    if let Some(p) = list.iter().find(|p| p.sha256 == sha) {
        return Ok(AddedPhoto {
            created: false,
            photo: photo_json(p),
            count: list.len(),
        });
    }
    if list.len() >= MAX_PHOTOS {
        return Err(conflict(
            "too_many_photos",
            "a design holds at most 200 photos",
        ));
    }
    let index = list.iter().map(|p| p.index).max().unwrap_or(0) + 1;
    let file = files::store(
        app,
        &who,
        &files::NewFile {
            kind: FileKind::Photo,
            name: format!("{index:04}.jpg"),
            content_type: Some("image/jpeg".into()),
        },
        Bytes::from(clean),
    )
    .await?;
    let photo = PhotoRow {
        file_id: file.file_id.clone(),
        index,
        bytes: file.size_bytes.max(0) as u64,
        width_px: size.width,
        height_px: size.height,
        sha256: file.sha256.clone(),
        created_at: ts(app.clock.now()),
    };
    let mut tx = app.db.write().await?;
    store::insert_photo(&mut tx, design_id, &photo).await?;
    tx.commit().await?;
    let new = vec![NewFile {
        file_id: file.file_id.clone(),
        path: format!("photos/{design_id}/{index:04}.jpg"),
        role: Role::Photo,
        sha256: file.sha256.clone(),
        bytes: photo.bytes,
        media_type: "image/jpeg".into(),
        kind: FromKind::Capture,
        version: None,
        created_by: Actor::of(&who),
    }];
    project::sync(app, &row, &versions, new, Vec::new(), Vec::new()).await?;
    Ok(AddedPhoto {
        created: true,
        photo: photo_json(&photo),
        count: list.len() + 1,
    })
}

/// Remove a capture photo (a person only). Returns how many remain.
pub async fn delete_photo(
    app: &AppState,
    _person: &Person,
    design_id: &str,
    file_id: &str,
) -> Result<usize, ServiceError> {
    let _g = LOCK.lock().await;
    let (row, versions) = load(app, design_id).await?;
    if row.state != State::Capturing {
        return Err(conflict("not_capturing", "the design is not taking photos"));
    }
    let mut tx = app.db.write().await?;
    if !store::delete_photo(&mut tx, design_id, file_id).await? {
        tx.rollback().await?;
        return Err(ServiceError::NotFound("photo"));
    }
    let left = store::photos(&mut tx, design_id).await?.len();
    tx.commit().await?;
    project::sync(
        app,
        &row,
        &versions,
        Vec::new(),
        vec![file_id.to_owned()],
        Vec::new(),
    )
    .await?;
    Ok(left)
}

/// The person's photos are taken: start the reconstruction (a person
/// only).
pub async fn finish_capture(
    app: &AppState,
    person: &Person,
    design_id: &str,
    scale_bar_mm: f64,
) -> Result<Shown, ServiceError> {
    if !SCALE_BAR_MM.contains(&scale_bar_mm) {
        return Err(ServiceError::BadRequest(
            "scale_bar_mm must be 90 to 110".into(),
        ));
    }
    let rt = runtime(app).ok_or_else(not_started)?;
    let who = Principal::Person(person.clone());
    let _g = LOCK.lock().await;
    let (mut row, versions) = load(app, design_id).await?;
    if row.state != State::Capturing {
        return Err(conflict("not_capturing", "the design is not taking photos"));
    }
    let mut tx = app.db.read().await?;
    let list = store::photos(&mut tx, design_id).await?;
    tx.rollback().await?;
    if list.len() < MIN_PHOTOS {
        return Err(conflict(
            "not_enough_photos",
            format!(
                "a scan needs at least {MIN_PHOTOS} photos; there are {}",
                list.len()
            ),
        ));
    }
    let status = rt.runner.compute_status();
    if !status.engine_pack.installed {
        // Wanted on first need (W-11): the tray downloads it.
        let adding = rt.runner.want_engine();
        return Err(conflict(
            "engine_missing",
            crate::workers::engine_need::missing_words(adding.as_ref()),
        ));
    }
    let full = status.scan_quality == "full";
    let ids: Vec<String> = list.into_iter().map(|p| p.file_id).collect();
    let request = runs::reconstruct_request(design_id, &ids, scale_bar_mm, full);
    let run_id = rt
        .runner
        .submit(request)
        .await
        .map_err(ServiceError::from)?;
    let now = ts(app.clock.now());
    let actor = Actor::of(&who);
    let stored = async {
        let mut tx = app.db.write().await?;
        row.d.scale_bar_mm = Some(scale_bar_mm);
        row.d.fell_back = false;
        row.d.run = Some(RunRef {
            run_id: run_id.to_string(),
            task: Task::PhotogrammetryReconstruct.as_str().to_owned(),
        });
        store::transition(&mut tx, &mut row, State::Reconstructing, &actor, None, now).await?;
        row.updated_at = now;
        store::save(&mut tx, &row).await?;
        tx.commit().await?;
        Ok::<(), ServiceError>(())
    }
    .await;
    if let Err(e) = stored {
        rt.runner.cancel_design(design_id);
        return Err(e);
    }
    project::sync(app, &row, &versions, Vec::new(), Vec::new(), Vec::new()).await?;
    runs::follow(
        app,
        design_id.to_owned(),
        run_id,
        Task::PhotogrammetryReconstruct.as_str(),
    );
    show(app, &row, &versions, None).await
}

// --- Approval: a person's only ------------------------------------------------------------

/// Approve a built version for printing. Takes a [`Person`]: there is no
/// agent path to it (`safety-policy.md`, "Designs (P1)"). Records the
/// person, the time and the SHA-256 of each of the version's design
/// outputs ([`store::outputs`]).
/// It is not an approval to print.
pub async fn approve(
    app: &AppState,
    person: &Person,
    version_id: &str,
) -> Result<Shown, ServiceError> {
    let who = Principal::Person(person.clone());
    if !ids::is_id(version_id, "dsv") {
        return Err(ServiceError::NotFound("version"));
    }
    let _g = LOCK.lock().await;
    let mut tx = app.db.read().await?;
    let v = store::version_by_id(&mut tx, version_id).await?;
    tx.rollback().await?;
    let v = v.ok_or(ServiceError::NotFound("version"))?;
    let (mut row, mut versions) = load(app, &v.design_id).await?;
    if versions.last().map(|l| l.version) != Some(v.version) {
        return Err(conflict(
            "version_not_latest",
            "only the latest version can be approved",
        ));
    }
    if v.state != VersionState::Built {
        return Err(conflict("version_not_built", "the version is not built"));
    }
    if row.state != State::Review {
        return Err(conflict(
            "design_not_in_review",
            "the design is not in review",
        ));
    }
    // The hashes of what can be printed: every design output (STEP, STL,
    // 3MF, each piece's STL, the plate), from the files store's records,
    // each only if it is still the hash its build made. One missing or
    // changed is not recorded, so it can never be sliced.
    let mut hashes = Map::new();
    let mut tx = app.db.read().await?;
    for (name, file) in store::outputs(&v.v) {
        let built = store::built_hash(&mut tx, &v.version_id, &file).await?;
        let now = projects::index::file(&mut tx, &file)
            .await?
            .filter(|r| r.deleted_at.is_none())
            .map(|r| r.sha256);
        if let (Some(built), Some(now)) = (built, now)
            && built == now
        {
            hashes.insert(name, json!(now));
        }
    }
    tx.rollback().await?;

    let actor = Actor::of(&who);
    let now = ts(app.clock.now());
    let by = actor.id.clone().unwrap_or_else(|| "person".into());
    let last = versions.last_mut().expect("checked above");
    last.state = VersionState::Approved;
    last.v.approved = Some(store::Approval {
        by,
        at: now,
        hashes: hashes.clone(),
    });
    let mut tx = app.db.write().await?;
    let from = row.state;
    store::save_version(&mut tx, last).await?;
    store::transition(&mut tx, &mut row, State::Approved, &actor, None, now).await?;
    row.updated_at = now;
    store::save(&mut tx, &row).await?;
    store::log(
        &mut tx,
        &actor,
        "design.approved",
        &row.design_id,
        json!({"version": v.version, "version_id": version_id, "sha256": hashes}),
    )
    .await?;
    tx.commit().await?;
    project::sync(app, &row, &versions, Vec::new(), Vec::new(), Vec::new()).await?;
    events::announce(app, from, &row, &versions).await;
    let last = versions.last();
    show(app, &row, &versions, last).await
}

// --- Approvals a project folder no longer vouches for (P1-25) -------------------------------

/// Why a design is back in review after a re-read withdrew its approval.
pub const REAPPROVAL_NEEDED: &str = "reapproval_needed";

/// Withdraw the approval of each of these versions the design service
/// holds `approved` (a re-read of its project's folder found a design
/// output changed, `projects.md`, "The manifest"): the same reset as
/// migration `0012_design_outputs`. The version goes back to `built` with
/// no approval, and with it the hashes its outputs' links recorded; each
/// reset is logged as `design.approval_reset`. A design in `approved` with
/// no approved version left goes back to `review` with
/// [`REAPPROVAL_NEEDED`], a system transition. Returns how many versions
/// were reset.
///
/// Called by the projects service, which holds its own lock: this takes
/// no design lock (the design service takes the projects lock inside its
/// own, never the other way round). Every row is read again inside `tx`,
/// and only a version still `approved` is changed, so nothing stale is
/// written.
pub(crate) async fn withdraw_approvals(
    tx: &mut crate::db::Tx,
    version_ids: &[String],
    now: i64,
) -> Result<usize, ServiceError> {
    let system = Actor::system();
    let mut reset = 0;
    let mut designs: Vec<String> = Vec::new();
    for version_id in version_ids {
        let Some(mut v) = store::version_by_id(tx, version_id).await? else {
            continue;
        };
        if v.state != VersionState::Approved {
            continue;
        }
        v.state = VersionState::Built;
        v.v.approved = None;
        store::save_version(tx, &v).await?;
        store::log(
            tx,
            &system,
            "design.approval_reset",
            &v.design_id,
            json!({"version": v.version, "version_id": v.version_id, "reason": REAPPROVAL_NEEDED}),
        )
        .await?;
        reset += 1;
        if !designs.contains(&v.design_id) {
            designs.push(v.design_id.clone());
        }
    }
    for design_id in designs {
        let Some(mut row) = store::load(tx, &design_id).await? else {
            continue;
        };
        let versions = store::versions(tx, &design_id).await?;
        if row.state != State::Approved
            || versions.iter().any(|v| v.state == VersionState::Approved)
        {
            continue;
        }
        let reason = store::Reason::new(
            REAPPROVAL_NEEDED,
            "A model file of the approved version changed in its project folder: a person approves it again.",
        );
        store::transition(tx, &mut row, State::Review, &system, Some(reason), now).await?;
        store::save(tx, &row).await?;
    }
    Ok(reset)
}

// --- For slicing (P1-10) --------------------------------------------------------------------

/// An approved version, for slicing: its files, pieces and target.
/// `design_not_approved` for any other.
pub async fn approved_version(
    app: &AppState,
    design_id: &str,
    version: u32,
) -> Result<VersionRow, ServiceError> {
    let (_, versions) = load(app, design_id).await?;
    let v = versions
        .into_iter()
        .find(|v| v.version == version)
        .ok_or(ServiceError::NotFound("version"))?;
    if v.state != VersionState::Approved {
        return Err(conflict(
            "design_not_approved",
            "only a version a person approved can be sliced",
        ));
    }
    Ok(v)
}
