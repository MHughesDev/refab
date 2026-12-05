//! The design tables (`migrations/0008_designs.sql`): rows in and out, and
//! [`transition`], the one place a design changes state, which checks the
//! state machine and writes the change with its actor to the transitions
//! table and the activity log.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::machine::{self, ActorKind, Source, State, VersionState, parse_state, state_str};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::principal::Principal;

/// Who did something, as stored: `{kind, id}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    /// Person, agent or system.
    pub kind: ActorKind,
    /// `tray`, `phone:<id>`, `agt_…`, or none for the system.
    pub id: Option<String>,
}

impl Actor {
    /// The server.
    pub fn system() -> Self {
        Actor {
            kind: ActorKind::System,
            id: None,
        }
    }

    /// A person or an agent.
    pub fn of(who: &Principal) -> Self {
        let r = ActorRef::from(who);
        Actor {
            kind: match who {
                Principal::Person(_) => ActorKind::Person,
                Principal::Agent(_) => ActorKind::Agent,
            },
            id: r.id,
        }
    }

    fn activity(&self) -> ActorRef {
        ActorRef {
            kind: self.kind.as_str(),
            id: self.id.clone(),
        }
    }

    /// As the manifest holds it.
    pub fn manifest(&self) -> crate::projects::manifest::Actor {
        use crate::projects::manifest::{Actor as M, ActorKind as K};
        M {
            kind: match self.kind {
                ActorKind::Person => K::Person,
                ActorKind::Agent => K::Agent,
                ActorKind::System => K::System,
            },
            id: self.id.clone().map(|s| s.chars().take(64).collect()),
        }
    }
}

/// `{code, message}`: why a design is in its state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    /// Machine-readable.
    pub code: String,
    /// For people.
    pub message: String,
}

impl Reason {
    /// A reason.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Reason {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// The worker run in progress for a design.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRef {
    /// `wrk_…`.
    pub run_id: String,
    /// Its task (`cad.build`).
    pub task: String,
}

/// What a design keeps besides its state (the `data` column).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DesignData {
    /// For people.
    pub name: String,
    /// Where it started.
    pub source: Source,
    /// What the person wants, in their words.
    pub description: Option<String>,
    /// The uploaded model it started from.
    pub model_file_id: Option<String>,
    /// Why it is in its state, when that needs saying.
    pub state_reason: Option<Reason>,
    /// Where a revision started from (`intake`, `review` or `approved`):
    /// where the design goes back to if the build fails.
    pub prior_state: Option<State>,
    /// The intake answers, as `answer_intake` takes them.
    pub answers: Map<String, Value>,
    /// The check bar as the person measured it.
    pub scale_bar_mm: Option<f64>,
    /// The cleaned scan or model, as `Design.scan` shows it.
    pub scan: Option<Value>,
    /// The scan's decimated copy for a CAD build's `import`.
    pub scan_cad_mesh: Option<String>,
    /// The reconstruction's tier and whether it fell back to the CPU.
    pub scan_tier: Option<String>,
    /// The reconstruction's pipeline (`full` or `draft`).
    #[serde(default)]
    pub scan_pipeline: Option<String>,
    /// A GPU run failed and the scan was made on the CPU.
    pub fell_back: bool,
    /// The run in progress.
    pub run: Option<RunRef>,
    /// Who created it.
    pub created_by: Actor,
}

/// A design row.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignRow {
    /// `dsn_…`.
    pub design_id: String,
    /// `prj_…`.
    pub project_id: String,
    /// Its state.
    pub state: State,
    /// The rest.
    pub d: DesignData,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// A built version's export files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionFiles {
    /// STEP, unless mesh-only.
    pub step: Option<String>,
    /// STL.
    pub stl: Option<String>,
    /// 3MF.
    pub threemf: Option<String>,
    /// The 3D preview.
    pub glb: Option<String>,
    /// With a split: every piece laid out.
    pub plate: Option<String>,
}

/// A version's approval: the person, the time, and the hashes it covers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    /// `tray` or `phone:<id>`.
    pub by: String,
    /// Unix seconds.
    pub at: i64,
    /// SHA-256 of each design output, by its name ([`outputs`]).
    pub hashes: Map<String, Value>,
}

/// What a version keeps (the `data` column).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VersionData {
    /// The version it revised.
    pub parent_version: Option<u32>,
    /// `document`, `parameters` or `patch`.
    pub change_kind: String,
    /// For people.
    pub change_summary: String,
    /// The whole document.
    pub document: Value,
    /// SHA-256 of the stored `design.json`.
    pub document_sha256: String,
    /// The stored `design.json`.
    pub document_file_id: String,
    /// The exports.
    pub files: VersionFiles,
    /// `[{view, file_id}]`.
    pub renders: Vec<Value>,
    /// `[{name, value, unit}]`.
    pub key_dimensions: Vec<Value>,
    /// `{x, y, z}` once built.
    pub bounding_box_mm: Option<Value>,
    /// Once built.
    pub volume_mm3: Option<f64>,
    /// The printer it was built for.
    pub target: Option<Value>,
    /// Whether the whole part fits the target.
    pub fits_target: Option<bool>,
    /// `[{index, kind, file_id, bounding_box_mm, fits_target}]`.
    pub pieces: Vec<Value>,
    /// `[{code, message}]`.
    pub warnings: Vec<Value>,
    /// For `build_failed`: `[{code, path, feature_id, message}]`.
    pub errors: Vec<Value>,
    /// Only ever a person.
    pub approved: Option<Approval>,
    /// The `cad.build` run.
    pub run_id: Option<String>,
    /// Who made it.
    pub created_by: Actor,
}

/// A version row.
#[derive(Clone, Debug, PartialEq)]
pub struct VersionRow {
    /// `dsv_…`.
    pub version_id: String,
    /// `dsn_…`.
    pub design_id: String,
    /// 1, 2, …
    pub version: u32,
    /// Its state.
    pub state: VersionState,
    /// The rest.
    pub v: VersionData,
    /// Unix seconds.
    pub created_at: i64,
}

/// A capture photo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhotoRow {
    /// `fil_…`.
    pub file_id: String,
    /// From 1, in order.
    pub index: u32,
    /// Its size.
    pub bytes: u64,
    /// Width.
    pub width_px: u32,
    /// Height.
    pub height_px: u32,
    /// SHA-256, hex.
    pub sha256: String,
    /// Unix seconds.
    #[serde(skip)]
    pub created_at: i64,
}

fn internal(e: impl std::fmt::Display) -> ServiceError {
    ServiceError::Internal(format!("design record: {e}"))
}

fn version_state(s: &str) -> Result<VersionState, ServiceError> {
    serde_json::from_value(Value::from(s)).map_err(internal)
}

type DesignTuple = (String, String, String, String, i64, i64);

fn design_from(t: DesignTuple) -> Result<DesignRow, ServiceError> {
    Ok(DesignRow {
        design_id: t.0,
        project_id: t.1,
        state: parse_state(&t.2).ok_or_else(|| internal("unknown state"))?,
        d: serde_json::from_str(&t.3).map_err(internal)?,
        created_at: t.4,
        updated_at: t.5,
    })
}

const DESIGN_COLUMNS: &str = "design_id, project_id, state, data, created_at, updated_at";

/// One design.
pub async fn load(tx: &mut Tx, design_id: &str) -> Result<Option<DesignRow>, ServiceError> {
    let t: Option<DesignTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {DESIGN_COLUMNS} FROM designs WHERE design_id = ?"
    )))
    .bind(design_id)
    .fetch_optional(&mut **tx)
    .await?;
    t.map(design_from).transpose()
}

/// Designs, newest first: in one project, in some states, at most `limit`.
pub async fn list(
    tx: &mut Tx,
    project_id: Option<&str>,
    states: &[State],
    limit: u32,
) -> Result<Vec<DesignRow>, ServiceError> {
    let states: Vec<&str> = states.iter().map(|s| state_str(*s)).collect();
    let rows: Vec<DesignTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {DESIGN_COLUMNS} FROM designs
          WHERE (?1 IS NULL OR project_id = ?1)
            AND state IN (SELECT value FROM json_each(?2))
          ORDER BY created_at DESC, design_id DESC LIMIT ?3"
    )))
    .bind(project_id)
    .bind(json!(states).to_string())
    .bind(i64::from(limit))
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter().map(design_from).collect()
}

/// Designs with a run in progress (to follow again after a restart).
pub async fn with_runs(tx: &mut Tx) -> Result<Vec<DesignRow>, ServiceError> {
    let rows: Vec<DesignTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {DESIGN_COLUMNS} FROM designs WHERE json_extract(data, '$.run') IS NOT NULL"
    )))
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter().map(design_from).collect()
}

/// How many designs are not final.
pub async fn active_count(tx: &mut Tx) -> Result<i64, ServiceError> {
    let (n,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM designs WHERE state NOT IN ('failed', 'abandoned')")
            .fetch_one(&mut **tx)
            .await?;
    Ok(n)
}

/// How many designs a project holds.
pub async fn project_count(tx: &mut Tx, project_id: &str) -> Result<i64, ServiceError> {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM designs WHERE project_id = ?")
        .bind(project_id)
        .fetch_one(&mut **tx)
        .await?;
    Ok(n)
}

/// Store a new design.
pub async fn insert(tx: &mut Tx, row: &DesignRow) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO designs (design_id, project_id, state, data, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&row.design_id)
    .bind(&row.project_id)
    .bind(state_str(row.state))
    .bind(serde_json::to_string(&row.d).map_err(internal)?)
    .bind(row.created_at)
    .bind(row.updated_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Store a design's state and data.
pub async fn save(tx: &mut Tx, row: &DesignRow) -> Result<(), ServiceError> {
    sqlx::query("UPDATE designs SET state = ?, data = ?, updated_at = ? WHERE design_id = ?")
        .bind(state_str(row.state))
        .bind(serde_json::to_string(&row.d).map_err(internal)?)
        .bind(row.updated_at)
        .bind(&row.design_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Move `row` to `to` as `actor`, if the state machine allows it: the
/// row's state, a transitions row and a `design.state_changed` entry. The
/// caller saves the row.
pub async fn transition(
    tx: &mut Tx,
    row: &mut DesignRow,
    to: State,
    actor: &Actor,
    reason: Option<Reason>,
    now: i64,
) -> Result<(), ServiceError> {
    let from = Some(row.state);
    transition_from(tx, row, from, to, actor, reason, now).await
}

/// [`transition`] for a design that does not exist yet (`from` is `None`).
pub async fn transition_from(
    tx: &mut Tx,
    row: &mut DesignRow,
    from: Option<State>,
    to: State,
    actor: &Actor,
    reason: Option<Reason>,
    now: i64,
) -> Result<(), ServiceError> {
    if !machine::allowed(from, to, actor.kind) {
        return Err(ServiceError::Internal(format!(
            "design transition {} -> {} by {} is not allowed",
            from.map_or("-", state_str),
            state_str(to),
            actor.kind.as_str()
        )));
    }
    let (seq,): (i64,) = sqlx::query_as(
        "SELECT coalesce(max(seq), 0) + 1 FROM design_transitions WHERE design_id = ?",
    )
    .bind(&row.design_id)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO design_transitions (design_id, seq, from_state, to_state, actor_kind, actor_id, reason, at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&row.design_id)
    .bind(seq)
    .bind(from.map(state_str))
    .bind(state_str(to))
    .bind(actor.kind.as_str())
    .bind(actor.id.as_deref())
    .bind(reason.as_ref().map(|r| r.code.as_str()))
    .bind(now)
    .execute(&mut **tx)
    .await?;
    activity::record(
        tx,
        Entry::new(actor.activity(), "design.state_changed", Outcome::Ok)
            .subject(&row.design_id)
            .detail(json!({
                "from": from.map(state_str),
                "to": state_str(to),
                "reason": reason.as_ref().map(|r| r.code.clone()),
            })),
    )
    .await?;
    row.state = to;
    row.d.state_reason = reason;
    row.updated_at = now;
    Ok(())
}

/// One design transition as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionRow {
    /// Where from (`None`: created).
    pub from: Option<String>,
    /// Where to.
    pub to: String,
    /// Who.
    pub actor_kind: String,
    /// Which.
    pub actor_id: Option<String>,
    /// Why, if said.
    pub reason: Option<String>,
}

/// A design's transitions, in order.
pub async fn transitions(tx: &mut Tx, design_id: &str) -> Result<Vec<TransitionRow>, ServiceError> {
    type T = (
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<T> = sqlx::query_as(
        "SELECT from_state, to_state, actor_kind, actor_id, reason FROM design_transitions
          WHERE design_id = ? ORDER BY seq",
    )
    .bind(design_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|t| TransitionRow {
            from: t.0,
            to: t.1,
            actor_kind: t.2,
            actor_id: t.3,
            reason: t.4,
        })
        .collect())
}

/// Record an action on a design in the activity log.
pub async fn log(
    tx: &mut Tx,
    actor: &Actor,
    action: &'static str,
    design_id: &str,
    detail: Value,
) -> Result<(), ServiceError> {
    activity::record(
        tx,
        Entry::new(actor.activity(), action, Outcome::Ok)
            .subject(design_id)
            .detail(detail),
    )
    .await?;
    Ok(())
}

// --- Versions -------------------------------------------------------------------

type VersionTuple = (String, String, i64, String, String, i64);

fn version_from(t: VersionTuple) -> Result<VersionRow, ServiceError> {
    Ok(VersionRow {
        version_id: t.0,
        design_id: t.1,
        version: u32::try_from(t.2).map_err(internal)?,
        state: version_state(&t.3)?,
        v: serde_json::from_str(&t.4).map_err(internal)?,
        created_at: t.5,
    })
}

const VERSION_COLUMNS: &str = "version_id, design_id, version, state, data, created_at";

/// A design's versions, in order.
pub async fn versions(tx: &mut Tx, design_id: &str) -> Result<Vec<VersionRow>, ServiceError> {
    let rows: Vec<VersionTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {VERSION_COLUMNS} FROM design_versions WHERE design_id = ? ORDER BY version"
    )))
    .bind(design_id)
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter().map(version_from).collect()
}

/// One version by its ID.
pub async fn version_by_id(
    tx: &mut Tx,
    version_id: &str,
) -> Result<Option<VersionRow>, ServiceError> {
    let t: Option<VersionTuple> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {VERSION_COLUMNS} FROM design_versions WHERE version_id = ?"
    )))
    .bind(version_id)
    .fetch_optional(&mut **tx)
    .await?;
    t.map(version_from).transpose()
}

/// Which of these versions are `approved`.
pub async fn approved_versions(
    tx: &mut Tx,
    version_ids: &[&str],
) -> Result<std::collections::HashSet<String>, ServiceError> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT version_id FROM design_versions
          WHERE state = 'approved' AND version_id IN (SELECT value FROM json_each(?))",
    )
    .bind(json!(version_ids).to_string())
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// Store a new version.
pub async fn insert_version(tx: &mut Tx, row: &VersionRow) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO design_versions (version_id, design_id, version, state, data, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&row.version_id)
    .bind(&row.design_id)
    .bind(i64::from(row.version))
    .bind(row.state.as_str())
    .bind(serde_json::to_string(&row.v).map_err(internal)?)
    .bind(row.created_at)
    .execute(&mut **tx)
    .await?;
    link_outputs(tx, row).await
}

/// Store a version's state and data.
pub async fn save_version(tx: &mut Tx, row: &VersionRow) -> Result<(), ServiceError> {
    sqlx::query("UPDATE design_versions SET state = ?, data = ? WHERE version_id = ?")
        .bind(row.state.as_str())
        .bind(serde_json::to_string(&row.v).map_err(internal)?)
        .bind(&row.version_id)
        .execute(&mut **tx)
        .await?;
    link_outputs(tx, row).await
}

// --- Design outputs (migration `0012_design_outputs`) ----------------------------

/// The most pieces a version's output names cover (`piece_1` … `piece_99`;
/// a split has at most 16).
const MAX_PIECE_INDEX: u64 = 99;

/// A version's design outputs, the model files a slicer could take, by the
/// name its approval records each under: `step`, `stl`, `threemf`,
/// `plate` and `piece_<n>` (photos-to-cad spec, "Approval of a design
/// version").
pub fn outputs(v: &VersionData) -> Vec<(String, String)> {
    let f = &v.files;
    let mut out: Vec<(String, String)> = [
        ("step", &f.step),
        ("stl", &f.stl),
        ("threemf", &f.threemf),
        ("plate", &f.plate),
    ]
    .into_iter()
    .filter_map(|(name, file)| file.as_ref().map(|id| (name.to_owned(), id.clone())))
    .collect();
    for p in &v.pieces {
        if let (Some(i), Some(file)) = (p["index"].as_u64(), p["file_id"].as_str())
            && (1..=MAX_PIECE_INDEX).contains(&i)
        {
            out.push((format!("piece_{i}"), file.to_owned()));
        }
    }
    out
}

/// Link each of `row`'s design outputs to it (kept for good), with the
/// hash its file has when first linked (the build's), and mirror the
/// approval: the hash it recorded for each, or none while not approved.
/// A file already linked to another version is left with that one.
async fn link_outputs(tx: &mut Tx, row: &VersionRow) -> Result<(), ServiceError> {
    let approval = row
        .v
        .approved
        .as_ref()
        .filter(|_| row.state == VersionState::Approved);
    for (name, file) in outputs(&row.v) {
        let approved = approval
            .and_then(|a| a.hashes.get(&name))
            .and_then(Value::as_str)
            .filter(|h| h.len() == 64);
        sqlx::query(
            "INSERT INTO design_outputs (file_id, version_id, design_id, output, built_sha256, approved_sha256)
             VALUES (?1, ?2, ?3, ?4, (SELECT sha256 FROM files WHERE file_id = ?1), ?5)
             ON CONFLICT (file_id) DO UPDATE SET approved_sha256 = excluded.approved_sha256
              WHERE design_outputs.version_id = excluded.version_id",
        )
        .bind(&file)
        .bind(&row.version_id)
        .bind(&row.design_id)
        .bind(&name)
        .bind(approved)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// The hash design output `file_id` of version `version_id` was built
/// with, if it is linked to that version and the hash is known.
pub async fn built_hash(
    tx: &mut Tx,
    version_id: &str,
    file_id: &str,
) -> Result<Option<String>, ServiceError> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT built_sha256 FROM design_outputs WHERE file_id = ? AND version_id = ?",
    )
    .bind(file_id)
    .bind(version_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.and_then(|(h,)| h))
}

// --- Photos -----------------------------------------------------------------------

type PhotoTuple = (String, i64, i64, i64, i64, String, i64);

/// A design's photos, in order.
pub async fn photos(tx: &mut Tx, design_id: &str) -> Result<Vec<PhotoRow>, ServiceError> {
    let rows: Vec<PhotoTuple> = sqlx::query_as(
        "SELECT file_id, idx, bytes, width_px, height_px, sha256, created_at
           FROM design_photos WHERE design_id = ? ORDER BY idx",
    )
    .bind(design_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|t| PhotoRow {
            file_id: t.0,
            index: t.1.max(0) as u32,
            bytes: t.2.max(0) as u64,
            width_px: t.3.max(0) as u32,
            height_px: t.4.max(0) as u32,
            sha256: t.5,
            created_at: t.6,
        })
        .collect())
}

/// Store a photo.
pub async fn insert_photo(tx: &mut Tx, design_id: &str, p: &PhotoRow) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO design_photos (design_id, file_id, idx, sha256, bytes, width_px, height_px, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(design_id)
    .bind(&p.file_id)
    .bind(i64::from(p.index))
    .bind(&p.sha256)
    .bind(i64::try_from(p.bytes).unwrap_or(i64::MAX))
    .bind(i64::from(p.width_px))
    .bind(i64::from(p.height_px))
    .bind(p.created_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Remove a photo; `false` if the design has no such photo.
pub async fn delete_photo(
    tx: &mut Tx,
    design_id: &str,
    file_id: &str,
) -> Result<bool, ServiceError> {
    let done = sqlx::query("DELETE FROM design_photos WHERE design_id = ? AND file_id = ?")
        .bind(design_id)
        .bind(file_id)
        .execute(&mut **tx)
        .await?;
    Ok(done.rows_affected() > 0)
}
