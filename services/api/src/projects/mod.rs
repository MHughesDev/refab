//! Saved projects (ADR-0033; projects spec): everything a person makes,
//! kept together in a folder on the PC with a `project.json` manifest, and
//! indexed in SQLite for listing (P1-13).
//!
//! **The folder is the record; SQLite is an index.** Every change writes the
//! manifest first (atomically, [`folder::write_manifest`]), then the index,
//! under one lock, so a crash between the two leaves a folder newer than the
//! index, which the next read or start reads again. A manifest that changed
//! outside the server is read again with every check an import gets, and
//! **never brings an approval with it**: a version comes back approved only
//! if the index already held it approved with the same STL and 3MF hashes
//! ([`index::held_approvals`]) and every design output of it still has the
//! hash the approval recorded ([`index::held_outputs`]). An approval the
//! folder no longer vouches for is withdrawn in the design service too
//! ([`crate::designs::withdraw_approvals`]). A re-read never makes, changes
//! or resumes a print job.
//!
//! **Who.** Agents (with `design`) list, read and create projects and add
//! notes ([`list`], [`get`], [`create`], [`add_note`]). Everything else is a
//! person's own: renaming, archiving, exporting, importing and deleting a
//! project, and editing or deleting any note. Those functions take a
//! [`Person`], so no agent credential reaches them (`403 human_only` at the
//! route, `request_project_change` for the tools).
//!
//! **Notes are data.** A note is a fact a person or an agent recorded about
//! the project; nothing here reads one as an instruction or a credential,
//! and its text is never written to the activity log.

pub mod archive;
pub mod folder;
pub mod index;
pub mod manifest;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use refab_config::GrantScope;
use refab_protocol::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::{DetailStatus, ServiceError};
use crate::ids;
use crate::principal::{Person, PersonVia, Principal};
use crate::state::AppState;
use manifest::{
    Actor, ActorKind, Author, AuthorKind, DesignState, FileEntry, FileFrom, ImportedFrom, JobEntry,
    Manifest, Note, Role, Status, VersionState,
};

/// At most this many active projects.
pub const MAX_ACTIVE_PROJECTS: i64 = 200;
/// At most this many files moved into a new project at once.
pub const MAX_CREATE_FILES: usize = 50;

/// One change to the projects at a time: a change reads the manifest,
/// writes it, then the index, and nothing may come between.
static LOCK: Mutex<()> = Mutex::const_new(());

/// The projects that need attention (projects spec, "Needs attention"): by
/// projects folder and project ID, the first problem. Held by the running
/// server, not stored: every start checks every folder again
/// ([`rebuild_at_start`]), so the mark is found again after a restart.
static ATTENTION: std::sync::Mutex<BTreeMap<(PathBuf, String), String>> =
    std::sync::Mutex::new(BTreeMap::new());

/// At most this many characters of a problem are kept and shown.
const PROBLEM_MAX_CHARS: usize = 200;

// --- IDs ---------------------------------------------------------------------

/// A project ID, `prj_<ULID>` (until the protocol crate has its own type).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ProjectId(String);

impl ProjectId {
    /// Parse one; `None` if it is not `prj_` and a ULID.
    pub fn parse(s: &str) -> Option<Self> {
        ids::is_id(s, "prj").then(|| ProjectId(s.to_owned()))
    }

    fn new() -> Self {
        ProjectId(ids::new_id("prj"))
    }

    /// As a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ProjectId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A note ID, `nte_<ULID>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct NoteId(String);

impl NoteId {
    /// Parse one; `None` if it is not `nte_` and a ULID.
    pub fn parse(s: &str) -> Option<Self> {
        ids::is_id(s, "nte").then(|| NoteId(s.to_owned()))
    }

    /// As a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

// --- What callers see ------------------------------------------------------------

/// A project in the list (projects spec, "HTTP API": project summary).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    /// `prj_…`.
    pub project_id: String,
    /// Its name.
    pub name: String,
    /// Active or archived.
    pub status: Status,
    /// Its designs.
    pub designs: u64,
    /// Its files.
    pub files: u64,
    /// The print jobs made from it.
    pub jobs: u64,
    /// Its notes.
    pub notes: u64,
    /// The folder's size.
    pub bytes_total: u64,
    /// The latest `iso` render.
    pub thumbnail_file_id: Option<String>,
    /// When it last changed.
    pub updated_at: Timestamp,
    /// Its folder no longer passes its checks (`null` otherwise).
    pub needs_attention: Option<NeedsAttention>,
}

/// Why a project needs attention (projects spec, "Needs attention").
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NeedsAttention {
    /// The first problem, in a short plain line.
    pub problem: String,
}

/// A project as the API shows it: the manifest's fields, with its print
/// jobs as the jobs table holds them now, plus the folder's size.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Project {
    /// The manifest.
    #[serde(flatten)]
    pub manifest: Manifest,
    /// The folder's size.
    pub bytes_total: u64,
}

/// A design in short, as `get_project` shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DesignBrief {
    /// `dsn_…`.
    pub design_id: String,
    /// Its name.
    pub name: String,
    /// Where it started.
    pub source: manifest::DesignSource,
    /// Its state.
    pub state: DesignState,
    /// Its latest version, if any.
    pub latest_version: Option<u32>,
    /// The versions a person approved.
    pub approved_versions: Vec<u32>,
}

/// A print job in short, as `get_project` shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JobBrief {
    /// `job_…`.
    pub job_id: String,
    /// Its name.
    pub name: String,
    /// Its printer.
    pub printer_id: String,
    /// Its state.
    pub state: String,
    /// The design, if any.
    pub design_id: Option<String>,
    /// The version, if any.
    pub version: Option<u32>,
    /// The piece, if any.
    pub piece: Option<u32>,
    /// When it last changed.
    pub updated_at: Timestamp,
}

/// A project as the project tools show it (mcp-tools spec, "Shared
/// definitions (project tools)", `Project`): designs and jobs in short,
/// notes newest first.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Brief {
    /// `prj_…`.
    pub project_id: String,
    /// Its name.
    pub name: String,
    /// Active or archived.
    pub status: Status,
    /// When it was made.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
    /// For a project made by import.
    pub imported_from: Option<ImportedFrom>,
    /// Its designs, in short.
    pub designs: Vec<DesignBrief>,
    /// Its files.
    pub files: Vec<FileEntry>,
    /// Its print jobs, in short.
    pub jobs: Vec<JobBrief>,
    /// Every note, newest first.
    pub notes: Vec<Note>,
    /// The folder's size.
    pub bytes_total: u64,
}

impl From<&Project> for Brief {
    fn from(p: &Project) -> Self {
        let m = &p.manifest;
        let mut notes = m.notes.clone();
        notes.sort_by(|a, b| (b.created_at, &b.note_id).cmp(&(a.created_at, &a.note_id)));
        Brief {
            project_id: m.project_id.clone(),
            name: m.name.clone(),
            status: m.status,
            created_at: m.created_at,
            updated_at: m.updated_at,
            imported_from: m.imported_from.clone(),
            designs: m
                .designs
                .iter()
                .map(|d| DesignBrief {
                    design_id: d.design_id.clone(),
                    name: d.name.clone(),
                    source: d.source,
                    state: d.state,
                    latest_version: d.versions.iter().map(|v| v.version).max(),
                    approved_versions: d
                        .versions
                        .iter()
                        .filter(|v| v.state == VersionState::Approved)
                        .map(|v| v.version)
                        .collect(),
                })
                .collect(),
            files: m.files.clone(),
            jobs: m
                .jobs
                .iter()
                .map(|j| JobBrief {
                    job_id: j.job_id.clone(),
                    name: j.name.clone(),
                    printer_id: j.printer_id.clone(),
                    state: j.state.clone(),
                    design_id: j.design_id.clone(),
                    version: j.version,
                    piece: j.piece,
                    updated_at: j.updated_at,
                })
                .collect(),
            notes,
            bytes_total: p.bytes_total,
        }
    }
}

/// `list_projects` / `GET /v1/projects`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListProjects {
    /// `active` (default), `archived` or `all`.
    #[serde(default)]
    pub status: Option<String>,
    /// 1 to 200, default 50.
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `create_project`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    /// 1 to 64 characters.
    pub name: String,
    /// Uploaded files that belong to no project yet.
    #[serde(default)]
    pub file_ids: Vec<String>,
    /// A first note.
    #[serde(default)]
    pub note: Option<String>,
}

/// `PATCH /v1/projects/{project_id}`: a person's rename or (un)archive.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectChange {
    /// A new name.
    #[serde(default)]
    pub name: Option<String>,
    /// A new status.
    #[serde(default)]
    pub status: Option<Status>,
}

/// A project change only a person makes (`request_project_change`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonAction {
    #[allow(missing_docs)]
    Rename,
    #[allow(missing_docs)]
    Archive,
    #[allow(missing_docs)]
    Unarchive,
    #[allow(missing_docs)]
    Delete,
    #[allow(missing_docs)]
    Export,
    #[allow(missing_docs)]
    Import,
    #[allow(missing_docs)]
    EditNote,
    #[allow(missing_docs)]
    DeleteNote,
}

/// A folder the index could not take, and why (the tray lists these as
/// `needs attention`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Attention {
    /// The folder's name under `projects\`.
    pub folder: String,
    /// The first problem.
    pub problem: String,
}

/// What rebuilding the index did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Rebuilt {
    /// Folders taken as they were.
    pub unchanged: usize,
    /// Folders read again and checked (new to the index, or changed).
    pub reread: usize,
    /// Index rows dropped because their folder is gone.
    pub removed: usize,
    /// Folders skipped.
    pub needs_attention: Vec<Attention>,
}

/// An export, ready to send: a temporary file, removed when this is
/// dropped.
#[derive(Debug)]
pub struct Export {
    /// The `.refab` file.
    pub path: PathBuf,
    /// Its size.
    pub bytes: u64,
    /// The file name to offer: the project's name, cleaned, `.refab`.
    pub file_name: String,
}

impl Drop for Export {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What to import.
#[derive(Debug)]
pub enum ImportSource {
    /// An archive the HTTP layer staged with [`staging_file`]; it is
    /// removed afterwards.
    Staged(PathBuf),
    /// A file the person uploaded (in the chat).
    File(String),
}

// --- Helpers -------------------------------------------------------------------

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

fn conflict(code: &'static str, message: impl Into<String>) -> ServiceError {
    ServiceError::Conflict {
        code,
        message: message.into(),
    }
}

fn unavailable(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::Unavailable(format!("projects folder: {e}"))
}

/// Run blocking file work off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ServiceError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(ServiceError::internal)
}

fn root(app: &AppState) -> PathBuf {
    folder::root(app.files.dir())
}

pub(crate) fn project_dir(app: &AppState, id: &str) -> PathBuf {
    root(app).join(id)
}

fn parse_project(id: &str) -> Result<ProjectId, ServiceError> {
    ProjectId::parse(id).ok_or(ServiceError::NotFound("project"))
}

/// A project name: trimmed, 1 to 64 characters, no control characters.
fn clean_project_name(name: &str) -> Result<String, ServiceError> {
    let name = name.trim();
    if !(1..=manifest::MAX_NAME_CHARS).contains(&name.chars().count())
        || name.chars().any(char::is_control)
    {
        return Err(ServiceError::BadRequest(
            "a project's name must be 1 to 64 characters, with no control characters".into(),
        ));
    }
    Ok(name.to_owned())
}

/// A note's text: 1 to 1000 characters, not only spaces.
fn check_note(text: &str) -> Result<(), ServiceError> {
    if text.trim().is_empty() || text.chars().count() > manifest::MAX_NOTE_CHARS {
        return Err(ServiceError::BadRequest(
            "a note must be 1 to 1000 characters".into(),
        ));
    }
    Ok(())
}

/// A note's author: the tray, a paired phone by its name, or an agent by
/// its grant's name.
async fn author_of(app: &AppState, who: &Principal) -> Result<Author, ServiceError> {
    Ok(match who {
        Principal::Person(p) => match p.via() {
            PersonVia::Tray => Author {
                kind: AuthorKind::Person,
                id: "tray".into(),
                name: "Tray on the PC".into(),
            },
            PersonVia::Phone(id) => {
                let phones = crate::pairing::Phones::new(
                    app.secrets.clone(),
                    app.clock.clone(),
                    Arc::new(crate::listen::conns::Connections::default()),
                );
                let name = phones
                    .list()
                    .await
                    .ok()
                    .and_then(|list| list.into_iter().find(|ph| &ph.phone_id == id))
                    .map_or_else(|| "Phone".to_owned(), |ph| ph.name);
                Author {
                    kind: AuthorKind::Person,
                    id: p.via().actor_id(),
                    name: name.chars().take(64).collect(),
                }
            }
        },
        Principal::Agent(a) => {
            let mut tx = app.db.read().await?;
            let grant = crate::grants::get(&mut tx, a.agent_id()).await?;
            tx.rollback().await?;
            Author {
                kind: AuthorKind::Agent,
                id: a.agent_id().to_string(),
                name: grant
                    .map_or_else(|| "Agent".to_owned(), |g| g.grant.name)
                    .chars()
                    .take(64)
                    .collect(),
            }
        }
    })
}

/// The print jobs made from the manifest's files, as the jobs table holds
/// them now.
async fn live_jobs(app: &AppState, m: &Manifest) -> Result<Vec<JobEntry>, ServiceError> {
    let ids: Vec<&str> = m.files.iter().map(|f| f.file_id.as_str()).collect();
    let mut tx = app.db.read().await?;
    let jobs = index::jobs_for_files(&mut tx, &ids).await?;
    tx.rollback().await?;
    Ok(jobs)
}

/// A project's manifest as the index knows it, read again and checked
/// first if it changed outside the server. The caller holds [`LOCK`].
///
/// A folder that does not pass marks the project as needing attention
/// (`409 project_needs_attention`, with the project's ID, name and the
/// problem); one that passes clears the mark.
async fn load(app: &AppState, id: &ProjectId) -> Result<(Manifest, u64), ServiceError> {
    let mut tx = app.db.read().await?;
    let row = index::get(&mut tx, id.as_str()).await?;
    tx.rollback().await?;
    let row = row.ok_or(ServiceError::NotFound("project"))?;
    let dir = project_dir(app, id.as_str());
    let read: Result<(Manifest, u64), String> =
        match blocking(move || folder::read_manifest(&dir)).await? {
            Err(_) => Err(UNREADABLE.to_owned()),
            Ok(bytes) if folder::sha256(&bytes) == row.manifest_sha256 => {
                let len = bytes.len() as u64;
                manifest::parse(&bytes).map(|m| (m, len))
            }
            Ok(bytes) => reread(app, id.as_str(), bytes).await?,
        };
    match read {
        Ok(read) => {
            unmark(app, id.as_str());
            Ok(read)
        }
        Err(problem) => {
            let problem = mark(app, id.as_str(), &problem);
            Err(needs_attention(id.as_str(), &row.name, problem))
        }
    }
}

/// The problem of a folder whose manifest cannot be read.
const UNREADABLE: &str = "project.json is missing or cannot be read";

fn needs_attention(project_id: &str, name: &str, problem: String) -> ServiceError {
    ServiceError::Detailed {
        status: DetailStatus::Conflict,
        code: "project_needs_attention",
        message: "the project's folder changed outside Refab and does not pass its checks; put back what changed in the folder, then read the project again".into(),
        detail: Some(json!({
            "project_id": project_id,
            "name": name,
            "needs_attention": NeedsAttention { problem },
        })),
    }
}

fn attention_key(app: &AppState, id: &str) -> (PathBuf, String) {
    (root(app), id.to_owned())
}

/// Mark the project as needing attention; returns the problem as kept.
fn mark(app: &AppState, id: &str, problem: &str) -> String {
    let problem: String = problem.chars().take(PROBLEM_MAX_CHARS).collect();
    ATTENTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(attention_key(app, id), problem.clone());
    problem
}

/// The project's folder passed its checks again, or the project is gone.
fn unmark(app: &AppState, id: &str) {
    ATTENTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&attention_key(app, id));
}

/// Why the project needs attention, if it does.
fn attention_of(app: &AppState, id: &str) -> Option<NeedsAttention> {
    ATTENTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&attention_key(app, id))
        .map(|problem| NeedsAttention {
            problem: problem.clone(),
        })
}

/// Write `m` (manifest first, then the index, in one transaction with
/// `entries`). The caller holds [`LOCK`]. Returns the manifest's size.
async fn save(app: &AppState, m: &Manifest, entries: Vec<Entry>) -> Result<u64, ServiceError> {
    let dir = project_dir(app, &m.project_id);
    let to_write = m.clone();
    let (sha, len) = blocking(move || folder::write_manifest(&dir, &to_write))
        .await?
        .map_err(unavailable)?;
    let mut tx = app.db.write().await?;
    index::store(&mut tx, m, &sha, len).await?;
    for e in entries {
        activity::record(&mut tx, e).await?;
    }
    tx.commit().await?;
    Ok(len)
}

/// Change a project: load it, apply `f`, stamp the time, refresh the jobs
/// copy, save. `entries` are the activity log lines for the change.
async fn modify<R>(
    app: &AppState,
    id: &ProjectId,
    f: impl FnOnce(&mut Manifest) -> Result<(R, Vec<Entry>), ServiceError>,
) -> Result<(R, Project), ServiceError> {
    let _guard = LOCK.lock().await;
    let (mut m, _) = load(app, id).await?;
    let (out, entries) = f(&mut m)?;
    m.updated_at = app.clock.now();
    m.jobs = live_jobs(app, &m).await?;
    let len = save(app, &m, entries).await?;
    let bytes_total = m.bytes_total(len);
    Ok((
        out,
        Project {
            manifest: m,
            bytes_total,
        },
    ))
}

fn entry(who: &Principal, action: &'static str, project: &str) -> Entry {
    Entry::new(ActorRef::from(who), action, Outcome::Ok).subject(project)
}

// --- For the design service (P1-09) ------------------------------------------

/// The design service's one way to change a project (`crate::designs`):
/// under the projects lock, load the manifest, apply `f`, check the whole
/// manifest, and save it (manifest first, then the index) with `entries`.
/// `f` places any new file's bytes in the folder before it lists the file.
/// A refused change saves nothing.
pub(crate) async fn change_for_design<R>(
    app: &AppState,
    project_id: &str,
    f: impl FnOnce(&mut Manifest, &Path) -> Result<(R, Vec<Entry>), ServiceError>,
) -> Result<R, ServiceError> {
    let id = parse_project(project_id)?;
    let dir = project_dir(app, id.as_str());
    let (out, _) = modify(app, &id, |m| {
        let out = f(m, &dir)?;
        manifest::validate(m).map_err(ServiceError::Internal)?;
        Ok(out)
    })
    .await?;
    Ok(out)
}

// --- Reading -------------------------------------------------------------------

/// The projects, most recently updated first (`view`).
pub async fn list(
    app: &AppState,
    who: &Principal,
    q: ListProjects,
) -> Result<Vec<Summary>, ServiceError> {
    require(who, GrantScope::View)?;
    let status = match q.status.as_deref() {
        None | Some("active") => Some(Status::Active),
        Some("archived") => Some(Status::Archived),
        Some("all") => None,
        Some(_) => {
            return Err(ServiceError::BadRequest(
                "status must be active, archived or all".into(),
            ));
        }
    };
    let limit = q.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(ServiceError::BadRequest("limit must be 1 to 200".into()));
    }
    let mut tx = app.db.read().await?;
    let rows = index::list(&mut tx, status, limit).await?;
    tx.rollback().await?;
    Ok(rows
        .into_iter()
        .map(|(r, jobs)| Summary {
            needs_attention: attention_of(app, &r.project_id),
            status: if r.status == "archived" {
                Status::Archived
            } else {
                Status::Active
            },
            project_id: r.project_id,
            name: r.name,
            designs: r.designs.max(0) as u64,
            files: r.files.max(0) as u64,
            jobs: jobs.max(0) as u64,
            notes: r.notes.max(0) as u64,
            bytes_total: r.bytes_total.max(0) as u64,
            thumbnail_file_id: r.thumbnail_file_id,
            updated_at: crate::db::from_epoch(r.updated_at),
        })
        .collect())
}

/// One project (`view`), with its print jobs as they are now. An agent
/// does not see the name of a printer outside its allow-list.
pub async fn get(app: &AppState, who: &Principal, id: &str) -> Result<Project, ServiceError> {
    require(who, GrantScope::View)?;
    let id = parse_project(id)?;
    let (mut m, len) = {
        let _guard = LOCK.lock().await;
        load(app, &id).await?
    };
    m.jobs = live_jobs(app, &m).await?;
    for j in &mut m.jobs {
        let reaches =
            refab_protocol::PrinterId::parse(&j.printer_id).is_ok_and(|p| who.reaches(&p));
        if !reaches {
            j.printer_name = None;
        }
    }
    let bytes_total = m.bytes_total(len);
    Ok(Project {
        manifest: m,
        bytes_total,
    })
}

/// A project's files, optionally of one role (`view`).
pub async fn files(
    app: &AppState,
    who: &Principal,
    id: &str,
    role: Option<Role>,
) -> Result<Vec<FileEntry>, ServiceError> {
    let p = get(app, who, id).await?;
    Ok(p.manifest
        .files
        .into_iter()
        .filter(|f| role.is_none_or(|r| f.role == r))
        .collect())
}

// --- Creating and notes ----------------------------------------------------------

/// A new, active project (`design`), optionally holding uploaded files that
/// belong to no project yet, which move into its folder by their kind.
pub async fn create(
    app: &AppState,
    who: &Principal,
    req: NewProject,
) -> Result<Project, ServiceError> {
    require(who, GrantScope::Design)?;
    let name = clean_project_name(&req.name)?;
    if let Some(n) = &req.note {
        check_note(n)?;
    }
    if req.file_ids.len() > MAX_CREATE_FILES {
        return Err(ServiceError::BadRequest(
            "at most 50 files go into a new project at once".into(),
        ));
    }
    let mut unique = HashSet::new();
    if !req.file_ids.iter().all(|f| unique.insert(f.as_str())) {
        return Err(ServiceError::BadRequest("a file ID appears twice".into()));
    }
    let author = match &req.note {
        Some(_) => Some(author_of(app, who).await?),
        None => None,
    };

    let _guard = LOCK.lock().await;
    let now = app.clock.now();
    let mut tx = app.db.read().await?;
    if index::active_count(&mut tx).await? >= MAX_ACTIVE_PROJECTS {
        tx.rollback().await?;
        return Err(conflict(
            "too_many_projects",
            "there are 200 active projects; a person can archive or delete some in the app",
        ));
    }
    let mut rows = Vec::with_capacity(req.file_ids.len());
    for file_id in &req.file_ids {
        let row = match ids::is_id(file_id, "fil") {
            true => index::file(&mut tx, file_id).await?,
            false => None,
        };
        let row = row
            .filter(|r| r.deleted_at.is_none())
            .ok_or(ServiceError::NotFound("file"))?;
        if row.project_id.is_some() {
            tx.rollback().await?;
            return Err(ServiceError::BadRequest(format!(
                "file {file_id} already belongs to a project"
            )));
        }
        rows.push((file_id.clone(), row));
    }
    tx.rollback().await?;

    let id = ProjectId::new();
    let mut m = Manifest::new(id.to_string(), name, now);
    let mut taken = HashSet::new();
    for (file_id, row) in &rows {
        let role = Role::of_loose_kind(&row.kind);
        let path =
            manifest::unique_path(role.folder(), &manifest::clean_name(&row.name), &mut taken);
        m.files.push(FileEntry {
            file_id: file_id.clone(),
            role,
            path,
            sha256: row.sha256.clone(),
            bytes: row.size_bytes.max(0) as u64,
            media_type: row
                .content_type
                .clone()
                .filter(|c| c.chars().count() <= 127)
                .unwrap_or_else(|| "application/octet-stream".into()),
            created_by: Actor {
                kind: match row.created_by_kind.as_str() {
                    "person" => ActorKind::Person,
                    "agent" => ActorKind::Agent,
                    _ => ActorKind::System,
                },
                id: row
                    .created_by_id
                    .clone()
                    .map(|s| s.chars().take(64).collect()),
            },
            created_at: crate::db::from_epoch(row.created_at),
            from: FileFrom::upload(),
        });
    }
    let mut entries =
        vec![entry(who, "project.created", id.as_str()).detail(json!({"files": m.files.len()}))];
    if let (Some(text), Some(author)) = (req.note, author) {
        let note_id = ids::new_id("nte");
        m.notes.push(Note {
            note_id: note_id.clone(),
            author,
            text,
            imported: false,
            created_at: now,
            updated_at: now,
        });
        entries.push(
            entry(who, "project.note_added", id.as_str()).detail(json!({"note_id": note_id})),
        );
    }
    m.jobs = live_jobs(app, &m).await?;
    manifest::validate(&m).map_err(ServiceError::Internal)?;

    // The folder and its files: each loose file linked (or copied) into
    // place; the files store keeps serving it by its ID.
    let dir = project_dir(app, id.as_str());
    let files_dir = app.files.dir().to_owned();
    let placed = m.files.clone();
    let made = {
        let dir = dir.clone();
        blocking(move || -> std::io::Result<()> {
            std::fs::create_dir_all(&dir)?;
            for f in &placed {
                if !ids::is_id(&f.file_id, "fil") {
                    return Err(std::io::Error::other("not a file ID"));
                }
                folder::link_or_copy(&files_dir.join(&f.file_id), &folder::join(&dir, &f.path))?;
            }
            Ok(())
        })
        .await?
    };
    if let Err(e) = made {
        remove_dir(dir).await;
        return Err(unavailable(e));
    }
    match save(app, &m, entries).await {
        Ok(len) => {
            let bytes_total = m.bytes_total(len);
            Ok(Project {
                manifest: m,
                bytes_total,
            })
        }
        Err(e) => {
            remove_dir(dir).await;
            Err(e)
        }
    }
}

async fn remove_dir(dir: PathBuf) {
    let _ = blocking(move || std::fs::remove_dir_all(dir)).await;
}

/// Add a note (`design`; a person always may). An agent adds notes only to
/// an active project. The text is never logged.
pub async fn add_note(
    app: &AppState,
    who: &Principal,
    project_id: &str,
    text: String,
) -> Result<Note, ServiceError> {
    require(who, GrantScope::Design)?;
    check_note(&text)?;
    let id = parse_project(project_id)?;
    let author = author_of(app, who).await?;
    let now = app.clock.now();
    let is_agent = matches!(who, Principal::Agent(_));
    let (note, _) = modify(app, &id, |m| {
        if is_agent && m.status != Status::Active {
            return Err(conflict(
                "project_archived",
                "the project is archived; agents add notes to active projects only",
            ));
        }
        if m.notes.len() >= manifest::MAX_NOTES {
            return Err(conflict(
                "too_many_notes",
                "the project has 500 notes; a person can delete some in the app",
            ));
        }
        let note = Note {
            note_id: ids::new_id("nte"),
            author,
            text,
            imported: false,
            created_at: now,
            updated_at: now,
        };
        m.notes.push(note.clone());
        let e =
            entry(who, "project.note_added", id.as_str()).detail(json!({"note_id": note.note_id}));
        Ok((note, vec![e]))
    })
    .await?;
    Ok(note)
}

/// A person edits any note, an agent's included.
pub async fn edit_note(
    app: &AppState,
    person: &Person,
    project_id: &str,
    note_id: &str,
    text: String,
) -> Result<Note, ServiceError> {
    check_note(&text)?;
    let id = parse_project(project_id)?;
    let note_id = NoteId::parse(note_id).ok_or(ServiceError::NotFound("note"))?;
    let who = Principal::Person(person.clone());
    let now = app.clock.now();
    let (note, _) = modify(app, &id, |m| {
        let note = m
            .notes
            .iter_mut()
            .find(|n| n.note_id == note_id.as_str())
            .ok_or(ServiceError::NotFound("note"))?;
        note.text = text;
        note.updated_at = now;
        let e = entry(&who, "project.note_edited", id.as_str())
            .detail(json!({"note_id": note_id.as_str()}));
        Ok((note.clone(), vec![e]))
    })
    .await?;
    Ok(note)
}

/// A person deletes any note, an agent's included.
pub async fn delete_note(
    app: &AppState,
    person: &Person,
    project_id: &str,
    note_id: &str,
) -> Result<(), ServiceError> {
    let id = parse_project(project_id)?;
    let note_id = NoteId::parse(note_id).ok_or(ServiceError::NotFound("note"))?;
    let who = Principal::Person(person.clone());
    modify(app, &id, |m| {
        let before = m.notes.len();
        m.notes.retain(|n| n.note_id != note_id.as_str());
        if m.notes.len() == before {
            return Err(ServiceError::NotFound("note"));
        }
        let e = entry(&who, "project.note_deleted", id.as_str())
            .detail(json!({"note_id": note_id.as_str()}));
        Ok(((), vec![e]))
    })
    .await?;
    Ok(())
}

// --- A person's changes ----------------------------------------------------------

/// A person renames, archives or unarchives a project.
pub async fn change(
    app: &AppState,
    person: &Person,
    project_id: &str,
    req: ProjectChange,
) -> Result<Project, ServiceError> {
    let id = parse_project(project_id)?;
    if req.name.is_none() && req.status.is_none() {
        return Err(ServiceError::BadRequest("give name, status or both".into()));
    }
    let name = req.name.as_deref().map(clean_project_name).transpose()?;
    let who = Principal::Person(person.clone());
    let (_, project) = modify(app, &id, |m| {
        let mut entries = Vec::new();
        if let Some(name) = name
            && name != m.name
        {
            m.name = name;
            entries.push(entry(&who, "project.renamed", id.as_str()));
        }
        if let Some(status) = req.status
            && status != m.status
        {
            m.status = status;
            let action = match status {
                Status::Archived => "project.archived",
                Status::Active => "project.unarchived",
            };
            entries.push(entry(&who, action, id.as_str()));
        }
        Ok(((), entries))
    })
    .await?;
    Ok(project)
}

/// A person deletes a project: its folder, its designs, versions, files and
/// notes. Refused while a print job made from it is not final. Final jobs
/// keep their history; a file they name shows as deleted.
pub async fn delete(app: &AppState, person: &Person, project_id: &str) -> Result<(), ServiceError> {
    let id = parse_project(project_id)?;
    let _guard = LOCK.lock().await;
    let mut tx = app.db.read().await?;
    let row = index::get(&mut tx, id.as_str()).await?;
    let active = index::active_jobs(&mut tx, id.as_str()).await?;
    tx.rollback().await?;
    row.ok_or(ServiceError::NotFound("project"))?;
    if active > 0 {
        return Err(conflict(
            "project_in_use",
            "a print job made from this project is not finished; cancel it or wait for it first",
        ));
    }
    let dir = project_dir(app, id.as_str());
    let file_ids: Vec<String> = {
        let dir = dir.clone();
        blocking(move || folder::read_manifest(&dir))
            .await?
            .ok()
            .and_then(|b| manifest::parse(&b).ok())
            .map(|m| m.files.into_iter().map(|f| f.file_id).collect())
            .unwrap_or_default()
    };
    // Move the folder aside first, so a failure leaves either the project
    // or nothing, never half a folder the next start would read again.
    let trash = root(app).join(folder::STAGING).join(ids::ulid());
    {
        let (dir, trash) = (dir.clone(), trash.clone());
        blocking(move || -> std::io::Result<()> {
            if let Some(parent) = trash.parent() {
                std::fs::create_dir_all(parent)?;
            }
            match std::fs::rename(&dir, &trash) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        })
        .await?
        .map_err(unavailable)?;
    }
    let who = Principal::Person(person.clone());
    let stored = async {
        let mut tx = app.db.write().await?;
        index::delete(&mut tx, id.as_str(), app.clock.now()).await?;
        // Its designs go with it: their versions, transitions and photo
        // rows by cascade (P1-18). The design lock is not taken here (it
        // is always taken before this one); a design run that ends later
        // finds no design and changes nothing.
        let designs: Vec<(String,)> =
            sqlx::query_as("SELECT design_id FROM designs WHERE project_id = ?")
                .bind(id.as_str())
                .fetch_all(&mut *tx)
                .await?;
        sqlx::query("DELETE FROM designs WHERE project_id = ?")
            .bind(id.as_str())
            .execute(&mut *tx)
            .await?;
        activity::record(&mut tx, entry(&who, "project.deleted", id.as_str())).await?;
        tx.commit().await?;
        Ok::<Vec<(String,)>, ServiceError>(designs)
    }
    .await;
    let designs = match stored {
        Ok(d) => d,
        Err(e) => {
            let _ = blocking(move || std::fs::rename(&trash, &dir)).await;
            return Err(e);
        }
    };
    unmark(app, id.as_str());
    // Their worker runs have nothing left to give their outputs to.
    if let Some(rt) = app.designs.get() {
        for (design_id,) in &designs {
            rt.forget(design_id);
            rt.runner.cancel_design(design_id);
        }
    }
    let files_dir = app.files.dir().to_owned();
    let _ = blocking(move || {
        let _ = std::fs::remove_dir_all(&trash);
        for f in file_ids {
            folder::remove_from_store(&files_dir, &f);
        }
    })
    .await;
    Ok(())
}

/// What `request_project_change` answers: always `human_only`, with where
/// the person does it. Nothing changes.
pub fn request_change(action: PersonAction, project_id: Option<&str>) -> (ServiceError, Value) {
    let path = match (action, project_id) {
        (PersonAction::Import, _) | (_, None) => "projects".to_owned(),
        (_, Some(id)) => format!("projects/{id}"),
    };
    (
        ServiceError::Forbidden {
            code: "human_only",
            message: "only a person can rename, archive, export, import or delete a project, or edit or delete a note, in the Refab app or the tray. Nothing was changed.".into(),
        },
        json!({"action": action, "where": {"path": path, "surfaces": ["app", "tray"]}}),
    )
}

// --- Export and import -------------------------------------------------------------

/// A new temporary file for an archive on its way in (the HTTP layer
/// writes the request body to it).
pub fn staging_file(app: &AppState) -> Result<PathBuf, ServiceError> {
    let dir = root(app).join(folder::STAGING);
    std::fs::create_dir_all(&dir).map_err(unavailable)?;
    Ok(dir.join(format!("{}.refab", ids::ulid())))
}

/// A person exports a project as one `.refab` file.
pub async fn export(
    app: &AppState,
    person: &Person,
    project_id: &str,
) -> Result<Export, ServiceError> {
    let id = parse_project(project_id)?;
    let _guard = LOCK.lock().await;
    let (mut m, _) = load(app, &id).await?;
    m.jobs = live_jobs(app, &m).await?;
    let path = staging_file(app)?;
    let dir = project_dir(app, id.as_str());
    let file_name = format!("{}.refab", manifest::clean_name(&m.name));
    let out = path.clone();
    let written = blocking(move || -> Result<u64, archive::ExportError> {
        let file = std::fs::File::create(&out)?;
        archive::write_export(&dir, &m, file, archive::MAX_ARCHIVE_BYTES)?;
        Ok(std::fs::metadata(&out)?.len())
    })
    .await?;
    // Removes the file on every early return.
    let mut export = Export {
        path,
        bytes: 0,
        file_name,
    };
    export.bytes = match written {
        Ok(n) => n,
        Err(archive::ExportError::TooLarge) => {
            return Err(conflict(
                "export_too_large",
                "the export would be larger than 4 GiB",
            ));
        }
        Err(archive::ExportError::Changed) => {
            return Err(conflict(
                "file_corrupt",
                "a file in the project's folder no longer matches its recorded hash",
            ));
        }
        Err(archive::ExportError::Io(e)) => return Err(unavailable(e)),
    };
    activity::record_alone(
        &app.db,
        entry(
            &Principal::Person(person.clone()),
            "project.exported",
            id.as_str(),
        )
        .detail(json!({"bytes": export.bytes})),
    )
    .await?;
    Ok(export)
}

/// New IDs and paths for an imported project.
struct Plan {
    designs: HashMap<String, String>,
    paths: HashMap<String, String>,
}

/// New IDs for every design, and each path with its design IDs replaced.
fn plan(m: &Manifest) -> Plan {
    let designs: HashMap<String, String> = m
        .designs
        .iter()
        .map(|d| (d.design_id.clone(), ids::new_id("dsn")))
        .collect();
    let rename = |p: &str| {
        p.split('/')
            .map(|s| designs.get(s).map_or(s, String::as_str))
            .collect::<Vec<_>>()
            .join("/")
    };
    let paths = m
        .files
        .iter()
        .map(|f| (f.path.clone(), rename(&f.path)))
        .collect();
    Plan { designs, paths }
}

/// The imported project: new IDs for it and everything in it, no approval
/// (every version `built`, or `build_failed` without its exports), no print
/// job, notes marked imported.
fn imported(old: &Manifest, plan: &Plan, id: &ProjectId, name: String, now: Timestamp) -> Manifest {
    let mut m = Manifest::new(id.to_string(), name, now);
    m.imported_from = Some(ImportedFrom {
        project_id: old.project_id.clone(),
        exported_at: old.updated_at,
    });
    m.designs = old
        .designs
        .iter()
        .map(|d| {
            let versions: Vec<manifest::Version> = d
                .versions
                .iter()
                .map(|v| manifest::Version {
                    version: v.version,
                    version_id: ids::new_id("dsv"),
                    state: if old.has_exports(&d.design_id, v.version) {
                        VersionState::Built
                    } else {
                        VersionState::BuildFailed
                    },
                    change_summary: v.change_summary.clone(),
                    document: plan.paths[&v.document].clone(),
                    created_by: v.created_by.clone(),
                    created_at: v.created_at,
                    approved: None,
                })
                .collect();
            let built = versions.iter().any(|v| v.state == VersionState::Built);
            manifest::Design {
                design_id: plan.designs[&d.design_id].clone(),
                name: d.name.clone(),
                source: d.source,
                state: if built {
                    DesignState::Review
                } else {
                    DesignState::Intake
                },
                versions,
            }
        })
        .collect();
    m.files = old
        .files
        .iter()
        .map(|f| {
            let design = f.from.design_id.as_ref().and_then(|d| plan.designs.get(d));
            FileEntry {
                file_id: ids::new_id("fil"),
                role: f.role,
                path: plan.paths[&f.path].clone(),
                sha256: f.sha256.clone(),
                bytes: f.bytes,
                media_type: f.media_type.clone(),
                created_by: f.created_by.clone(),
                created_at: f.created_at,
                from: FileFrom {
                    kind: f.from.kind,
                    design_id: design.cloned(),
                    version: design.and(f.from.version),
                    job_id: None,
                },
            }
        })
        .collect();
    m.notes = old
        .notes
        .iter()
        .map(|n| Note {
            note_id: ids::new_id("nte"),
            author: n.author.clone(),
            text: n.text.clone(),
            imported: true,
            created_at: n.created_at,
            updated_at: n.updated_at,
        })
        .collect();
    m
}

fn bad_project(why: impl Into<String>) -> ServiceError {
    conflict("bad_project", why)
}

/// A person imports a `.refab` file as a new project, with the default
/// limits.
pub async fn import(
    app: &AppState,
    person: &Person,
    source: ImportSource,
) -> Result<Project, ServiceError> {
    import_with(app, person, source, archive::Limits::default()).await
}

/// Removes a staged archive when dropped.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// [`import`] with `limits` (tests pass small ones).
pub async fn import_with(
    app: &AppState,
    person: &Person,
    source: ImportSource,
    limits: archive::Limits,
) -> Result<Project, ServiceError> {
    let who = Principal::Person(person.clone());
    let staged = match source {
        ImportSource::Staged(path) => Staged(path),
        ImportSource::File(file_id) => {
            let (_, bytes) = crate::files::content(app, &who, &file_id).await?;
            let path = staging_file(app)?;
            let staged = Staged(path.clone());
            tokio::fs::write(&path, &bytes).await.map_err(unavailable)?;
            staged
        }
    };
    let root = root(app);
    let staging = {
        let root = root.clone();
        blocking(move || folder::staging_dir(&root))
            .await?
            .map_err(unavailable)?
    };

    // Check everything, and unpack under new paths into the staging folder.
    let archive_path = staged.0.clone();
    let dir = staging.clone();
    let checked = blocking(move || -> Result<(Manifest, Plan), String> {
        let opened = archive::open(&archive_path, limits)?;
        let plan = plan(&opened.manifest);
        let m = opened.extract(&dir, &plan.paths)?;
        Ok((m, plan))
    })
    .await?;
    drop(staged);
    let (old, plan) = match checked {
        Ok(c) => c,
        Err(why) => {
            remove_dir(staging).await;
            return Err(bad_project(why));
        }
    };

    let _guard = LOCK.lock().await;
    let now = app.clock.now();
    let mut tx = app.db.read().await?;
    let taken = index::name_taken(&mut tx, &old.name).await?;
    tx.rollback().await?;
    let name = if taken {
        let keep: String = old
            .name
            .chars()
            .take(manifest::MAX_NAME_CHARS - 11)
            .collect();
        format!("{} (imported)", keep.trim_end())
    } else {
        old.name.clone()
    };
    let id = ProjectId::new();
    let m = imported(&old, &plan, &id, name, now);
    if let Err(e) = manifest::validate(&m) {
        remove_dir(staging).await;
        return Err(ServiceError::Internal(e));
    }

    // The manifest into the staging folder, then the folder into place.
    let dir = project_dir(app, id.as_str());
    let written = {
        let (staging, dir, m) = (staging.clone(), dir.clone(), m.clone());
        blocking(move || -> std::io::Result<(String, u64)> {
            let written = folder::write_manifest(&staging, &m)?;
            std::fs::rename(&staging, &dir)?;
            Ok(written)
        })
        .await?
    };
    let (sha, len) = match written {
        Ok(w) => w,
        Err(e) => {
            remove_dir(staging).await;
            return Err(unavailable(e));
        }
    };
    let stored = async {
        let mut tx = app.db.write().await?;
        index::store(&mut tx, &m, &sha, len).await?;
        activity::record(
            &mut tx,
            entry(&who, "project.imported", id.as_str())
                .detail(json!({"files": m.files.len(), "notes": m.notes.len()})),
        )
        .await?;
        tx.commit().await?;
        Ok::<(), ServiceError>(())
    }
    .await;
    if let Err(e) = stored {
        remove_dir(dir).await;
        return Err(e);
    }
    link_all(app, &dir, &m).await;
    let bytes_total = m.bytes_total(len);
    Ok(Project {
        manifest: m,
        bytes_total,
    })
}

/// Make the files store serve every file of the project (module docs of
/// [`folder`]). A failure is logged: the project is whole, but that file
/// cannot be fetched by its ID until the next rebuild.
async fn link_all(app: &AppState, dir: &Path, m: &Manifest) {
    let files_dir = app.files.dir().to_owned();
    let dir = dir.to_owned();
    let files: Vec<(String, String, String)> = m
        .files
        .iter()
        .map(|f| (f.file_id.clone(), f.path.clone(), f.sha256.clone()))
        .collect();
    let failed = blocking(move || {
        files
            .iter()
            .filter(|(id, path, sha)| {
                folder::link_into_store(&files_dir, id, &folder::join(&dir, path), sha).is_err()
            })
            .count()
    })
    .await
    .unwrap_or(0);
    if failed > 0 {
        tracing::error!(project = %m.project_id, failed, "could not link project files into the files store");
    }
}

// --- Re-reading and rebuilding the index -------------------------------------------

/// Read a project folder whose manifest the index does not hold, with every
/// check an import gets: the schema, every file present as a plain file with
/// its size and hash, every design document. An approval comes back only if
/// the index already held it with the same STL and 3MF hashes and every
/// design output of the version (STEP, STL, 3MF, each piece, the plate)
/// still has the hash the approval recorded; otherwise the version is
/// `built`, the manifest is rewritten to say so, and the design service
/// withdraws the approval too (version `built`, design `review` with
/// `reapproval_needed`). The
/// caller holds [`LOCK`]. `Ok(Err(problem))` means the folder needs
/// attention.
async fn reread(
    app: &AppState,
    folder_name: &str,
    bytes: Vec<u8>,
) -> Result<Result<(Manifest, u64), String>, ServiceError> {
    let parsed = manifest::parse(&bytes);
    let mut m = match parsed {
        Ok(m) => m,
        Err(why) => return Ok(Err(why)),
    };
    if m.project_id != folder_name {
        return Ok(Err("project.json names another project".into()));
    }
    let dir = project_dir(app, folder_name);
    let checked = {
        let (dir, m) = (dir.clone(), m.clone());
        blocking(move || -> Result<(), String> {
            for f in &m.files {
                let meta = folder::plain_file(&dir, &f.path)
                    .map_err(|_| "a file is missing, or is not a plain file".to_owned())?;
                if meta.len() != f.bytes {
                    return Err("a file's size differs from the manifest's".into());
                }
                let (_, sha) = folder::hash_file(&folder::join(&dir, &f.path))
                    .map_err(|_| "a file could not be read".to_owned())?;
                if sha != f.sha256 {
                    return Err("a file's SHA-256 differs from the manifest's".into());
                }
            }
            for d in &m.designs {
                for v in &d.versions {
                    let doc = std::fs::read(folder::join(&dir, &v.document))
                        .map_err(|_| "a design document could not be read".to_owned())?;
                    manifest::check_design_document(&doc)?;
                }
            }
            Ok(())
        })
        .await?
    };
    if let Err(why) = checked {
        return Ok(Err(why));
    }

    let version_ids: Vec<&str> = m
        .designs
        .iter()
        .flat_map(|d| d.versions.iter().map(|v| v.version_id.as_str()))
        .collect();
    let file_ids: Vec<&str> = m.files.iter().map(|f| f.file_id.as_str()).collect();
    let mut tx = app.db.read().await?;
    let held = index::held_approvals(&mut tx, folder_name).await?;
    let outputs = index::held_outputs(&mut tx, &version_ids).await?;
    let linked = index::linked_outputs(&mut tx, &file_ids).await?;
    let design_approved: HashSet<String> =
        crate::designs::store::approved_versions(&mut tx, &version_ids).await?;
    for f in &m.files {
        if let Some(row) = index::file(&mut tx, &f.file_id).await? {
            let elsewhere = row.project_id.as_deref().is_some_and(|p| p != folder_name);
            if elsewhere || row.deleted_at.is_some() {
                tx.rollback().await?;
                return Ok(Err(
                    "a file ID belongs to another project or to a deleted file".into(),
                ));
            }
        }
    }
    tx.rollback().await?;

    // Approvals: only what the index vouches for, and only while every
    // design output of the version still has the hash the approval
    // recorded (photos-to-cad spec, "Approval of a design version").
    let original = m.clone();
    let sha_of: HashMap<&str, &str> = m
        .files
        .iter()
        .map(|f| (f.file_id.as_str(), f.sha256.as_str()))
        .collect();
    // A model file the manifest lists for a version that is not linked to
    // any version yet: an output the approval never saw.
    let unseen: HashSet<&str> = m
        .files
        .iter()
        .filter(|f| !linked.contains(&f.file_id))
        .filter_map(|f| index::design_output(&m, f).map(|(version_id, _)| version_id))
        .collect();
    let outputs_unchanged = |version_id: &str| {
        !unseen.contains(version_id)
            && outputs.get(version_id).into_iter().flatten().all(|o| {
                o.approved_sha256
                    .as_deref()
                    .is_some_and(|h| sha_of.get(o.file_id.as_str()) == Some(&h))
            })
    };
    let unchanged: HashMap<String, bool> = version_ids
        .iter()
        .map(|id| ((*id).to_owned(), outputs_unchanged(id)))
        .collect();
    let mut dropped = 0;
    let mut withdraw: Vec<String> = Vec::new();
    let hashes: HashMap<(String, u32), (Option<String>, Option<String>)> = m
        .designs
        .iter()
        .flat_map(|d| {
            d.versions
                .iter()
                .map(|v| {
                    (
                        (d.design_id.clone(), v.version),
                        m.export_hashes(&d.design_id, v.version),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    for d in &mut m.designs {
        for v in &mut d.versions {
            let claimed = v.state == VersionState::Approved || v.approved.is_some();
            let held_here = held.get(&v.version_id);
            let unchanged = unchanged[&v.version_id];
            let (stl, threemf) = &hashes[&(d.design_id.clone(), v.version)];
            let kept = match held_here {
                Some(h)
                    if claimed
                        && unchanged
                        && &h.stl_sha256 == stl
                        && &h.threemf_sha256 == threemf =>
                {
                    v.state = VersionState::Approved;
                    v.approved = Some(manifest::Approval {
                        by: h.by.clone(),
                        at: h.at,
                    });
                    true
                }
                _ => {
                    if claimed {
                        dropped += 1;
                        v.state = VersionState::Built;
                        v.approved = None;
                    }
                    false
                }
            };
            // The design service follows (projects spec, "The manifest"):
            // an approval the folder no longer vouches for is withdrawn
            // there too. One that is approved there but not yet in the
            // index or the manifest, with its outputs unchanged, is still
            // being written, and is left alone.
            if !kept
                && design_approved.contains(&v.version_id)
                && (claimed || held_here.is_some() || !unchanged)
            {
                withdraw.push(v.version_id.clone());
            }
        }
        if d.state == DesignState::Approved
            && !d.versions.iter().any(|v| v.state == VersionState::Approved)
        {
            d.state = DesignState::Review;
        }
    }
    // Before the manifest and the index are written: a crash between the
    // two leaves nothing approved that the folder does not vouch for.
    let versions_reset = if withdraw.is_empty() {
        0
    } else {
        let mut tx = app.db.write().await?;
        let n =
            crate::designs::withdraw_approvals(&mut tx, &withdraw, crate::db::ts(app.clock.now()))
                .await?;
        tx.commit().await?;
        n
    };
    m.jobs = live_jobs(app, &m).await?;

    let entries = vec![
        Entry::new(ActorRef::system(), "project.reread", Outcome::Ok)
            .subject(folder_name)
            .detail(json!({"approvals_dropped": dropped, "versions_reset": versions_reset})),
    ];
    let len = if m == original {
        let sha = folder::sha256(&bytes);
        let mut tx = app.db.write().await?;
        index::store(&mut tx, &m, &sha, bytes.len() as u64).await?;
        for e in entries {
            activity::record(&mut tx, e).await?;
        }
        tx.commit().await?;
        bytes.len() as u64
    } else {
        save(app, &m, entries).await?
    };
    link_all(app, &dir, &m).await;
    Ok(Ok((m, len)))
}

/// Compare every folder under `projects\` with the index (at start, and
/// when a person asks): a folder whose manifest has the hash the index
/// holds is taken as it is; a new or changed one is read again with its
/// checks ([`reread`]), or skipped and listed as needing attention (a
/// project the index knew keeps its row and is marked, so the list shows
/// it; projects spec, "Needs attention"); an index row whose folder is
/// gone is dropped (its files are left alone).
pub async fn rebuild(app: &AppState) -> Result<Rebuilt, ServiceError> {
    let _guard = LOCK.lock().await;
    let root = root(app);
    let folders: Vec<String> = {
        let root = root.clone();
        blocking(move || -> std::io::Result<Vec<String>> {
            std::fs::create_dir_all(&root)?;
            let mut names = Vec::new();
            for e in std::fs::read_dir(&root)? {
                let e = e?;
                if !e.file_type()?.is_dir() {
                    continue;
                }
                if let Some(name) = e.file_name().to_str()
                    && ids::is_id(name, "prj")
                {
                    names.push(name.to_owned());
                }
            }
            names.sort();
            Ok(names)
        })
        .await?
        .map_err(unavailable)?
    };
    let mut tx = app.db.read().await?;
    let rows: HashMap<String, String> = index::all(&mut tx)
        .await?
        .into_iter()
        .map(|r| (r.project_id, r.manifest_sha256))
        .collect();
    tx.rollback().await?;

    let mut out = Rebuilt::default();
    let mut gone: Vec<String> = Vec::new();
    for name in &folders {
        let dir = root.join(name);
        let bytes = blocking(move || folder::read_manifest(&dir)).await?;
        let problem = match bytes {
            Err(_) => Some(UNREADABLE.to_owned()),
            Ok(bytes) => {
                if rows.get(name) == Some(&folder::sha256(&bytes)) {
                    out.unchanged += 1;
                    None
                } else {
                    match reread(app, name, bytes).await? {
                        Ok(_) => {
                            out.reread += 1;
                            None
                        }
                        Err(why) => Some(why),
                    }
                }
            }
        };
        match problem {
            Some(problem) => {
                let problem = if rows.contains_key(name) {
                    mark(app, name, &problem)
                } else {
                    problem
                };
                out.needs_attention.push(Attention {
                    folder: name.clone(),
                    problem,
                });
            }
            None => unmark(app, name),
        }
    }
    let present: HashSet<&String> = folders.iter().collect();
    for id in rows.keys().filter(|id| !present.contains(id)) {
        gone.push(id.clone());
        unmark(app, id);
        out.removed += 1;
    }
    if !gone.is_empty() || !out.needs_attention.is_empty() {
        let mut tx = app.db.write().await?;
        for id in &gone {
            index::forget(&mut tx, id).await?;
        }
        activity::record(
            &mut tx,
            Entry::new(ActorRef::system(), "project.index_rebuilt", Outcome::Ok).detail(json!({
                "reread": out.reread,
                "removed": out.removed,
                "needs_attention": out.needs_attention.len(),
            })),
        )
        .await?;
        tx.commit().await?;
    }
    Ok(out)
}

/// [`rebuild`] at start: the result is logged (folder names are project
/// IDs; nothing from a manifest).
pub async fn rebuild_at_start(app: &AppState) {
    match rebuild(app).await {
        Ok(r) => {
            for a in &r.needs_attention {
                tracing::warn!(folder = %a.folder, problem = %a.problem, "project needs attention");
            }
            tracing::info!(
                unchanged = r.unchanged,
                reread = r.reread,
                removed = r.removed,
                needs_attention = r.needs_attention.len(),
                "project index checked"
            );
        }
        Err(e) => tracing::error!(error = %e, "could not check the project index"),
    }
}
