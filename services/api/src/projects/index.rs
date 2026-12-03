//! The SQLite index of the project folders (migration `0005_projects`):
//! one row per project with its list fields and its manifest's hash, its
//! design versions as the server last held them (what a re-read compares
//! approvals with), and the `project_id` of each file in the files table.
//! Only what a manifest says is written here, after the manifest itself.

use std::collections::{HashMap, HashSet};

use refab_protocol::Timestamp;
use serde_json::json;

use super::manifest::{FileEntry, FromKind, JobEntry, Manifest, Role, Status, VersionState};
use crate::db::{Tx, from_epoch, ts};

/// A project's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// `prj_…`.
    pub project_id: String,
    /// Its name.
    pub name: String,
    /// `active` or `archived`.
    pub status: String,
    /// The SHA-256 of the manifest the server last wrote or read.
    pub manifest_sha256: String,
    /// Designs.
    pub designs: i64,
    /// Files.
    pub files: i64,
    /// Notes.
    pub notes: i64,
    /// The folder's size.
    pub bytes_total: i64,
    /// The latest `iso` render.
    pub thumbnail_file_id: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

type RowTuple = (
    String,
    String,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    Option<String>,
    i64,
    i64,
);

/// A [`RowTuple`] and a count.
type CountedTuple = (
    String,
    String,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    Option<String>,
    i64,
    i64,
    i64,
);

/// A version's ID, its STL and 3MF hashes, and who approved it when.
type ApprovalTuple = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// The columns of [`Row`], in order (a macro, so queries stay literals).
macro_rules! row_columns {
    () => {
        "project_id, name, status, manifest_sha256, designs, files, notes, bytes_total,
         thumbnail_file_id, created_at, updated_at"
    };
}

fn row(t: RowTuple) -> Row {
    Row {
        project_id: t.0,
        name: t.1,
        status: t.2,
        manifest_sha256: t.3,
        designs: t.4,
        files: t.5,
        notes: t.6,
        bytes_total: t.7,
        thumbnail_file_id: t.8,
        created_at: t.9,
        updated_at: t.10,
    }
}

/// One project's row.
pub async fn get(tx: &mut Tx, project_id: &str) -> Result<Option<Row>, sqlx::Error> {
    let t: Option<RowTuple> = sqlx::query_as(concat!(
        "SELECT ",
        row_columns!(),
        " FROM projects WHERE project_id = ?"
    ))
    .bind(project_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(t.map(row))
}

/// Every row, by project ID.
pub async fn all(tx: &mut Tx) -> Result<Vec<Row>, sqlx::Error> {
    let rows: Vec<RowTuple> = sqlx::query_as(concat!(
        "SELECT ",
        row_columns!(),
        " FROM projects ORDER BY project_id"
    ))
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows.into_iter().map(row).collect())
}

/// Rows with `status` (`None`: all), most recently updated first, each with
/// the number of print jobs made from its files.
pub async fn list(
    tx: &mut Tx,
    status: Option<Status>,
    limit: u32,
) -> Result<Vec<(Row, i64)>, sqlx::Error> {
    let rows: Vec<CountedTuple> = sqlx::query_as(concat!(
        "SELECT ",
        row_columns!(),
        ", (SELECT count(*) FROM jobs j JOIN files f ON f.file_id = j.file_id
                      WHERE f.project_id = p.project_id)
               FROM projects p
              WHERE ?1 IS NULL OR status = ?1
              ORDER BY updated_at DESC, project_id DESC
              LIMIT ?2"
    ))
    .bind(status.map(Status::as_str))
    .bind(i64::from(limit))
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|t| {
            (
                row((t.0, t.1, t.2, t.3, t.4, t.5, t.6, t.7, t.8, t.9, t.10)),
                t.11,
            )
        })
        .collect())
}

/// How many projects are active.
pub async fn active_count(tx: &mut Tx) -> Result<i64, sqlx::Error> {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM projects WHERE status = 'active'")
        .fetch_one(&mut **tx)
        .await?;
    Ok(n)
}

/// Does a project have this name already?
pub async fn name_taken(tx: &mut Tx, name: &str) -> Result<bool, sqlx::Error> {
    let found: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM projects WHERE name = ?")
        .bind(name)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(found.is_some())
}

/// A file as the files table holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    /// What it holds.
    pub kind: String,
    /// Its name.
    pub name: String,
    /// Its media type.
    pub content_type: Option<String>,
    /// Its size.
    pub size_bytes: i64,
    /// SHA-256, hex.
    pub sha256: String,
    /// `person`, `agent` or `system`.
    pub created_by_kind: String,
    /// Who.
    pub created_by_id: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    /// The project it is in, if any.
    pub project_id: Option<String>,
    /// Set when its project was deleted but a print job still names it.
    pub deleted_at: Option<i64>,
}

type FileTuple = (
    String,
    String,
    Option<String>,
    i64,
    String,
    String,
    Option<String>,
    i64,
    Option<String>,
    Option<i64>,
);

/// One file's row.
pub async fn file(tx: &mut Tx, file_id: &str) -> Result<Option<FileRow>, sqlx::Error> {
    let t: Option<FileTuple> = sqlx::query_as(
        "SELECT kind, name, content_type, size_bytes, sha256, created_by_kind, created_by_id,
                created_at, project_id, deleted_at
           FROM files WHERE file_id = ?",
    )
    .bind(file_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(t.map(|t| FileRow {
        kind: t.0,
        name: t.1,
        content_type: t.2,
        size_bytes: t.3,
        sha256: t.4,
        created_by_kind: t.5,
        created_by_id: t.6,
        created_at: t.7,
        project_id: t.8,
        deleted_at: t.9,
    }))
}

/// What the index held about an approved version: the hashes it was
/// approved with, and who approved it when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldApproval {
    /// SHA-256 of `part.stl`.
    pub stl_sha256: Option<String>,
    /// SHA-256 of `part.3mf`.
    pub threemf_sha256: Option<String>,
    /// `tray` or `phone:<id>`.
    pub by: String,
    /// When.
    pub at: Timestamp,
}

/// The project's versions the index holds as approved, by version ID.
pub async fn held_approvals(
    tx: &mut Tx,
    project_id: &str,
) -> Result<HashMap<String, HeldApproval>, sqlx::Error> {
    let rows: Vec<ApprovalTuple> = sqlx::query_as(
        "SELECT version_id, stl_sha256, threemf_sha256, approved_by, approved_at
               FROM project_versions WHERE project_id = ? AND state = 'approved'",
    )
    .bind(project_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, stl, threemf, by, at)| {
            Some((
                id,
                HeldApproval {
                    stl_sha256: stl,
                    threemf_sha256: threemf,
                    by: by?,
                    at: from_epoch(at?),
                },
            ))
        })
        .collect())
}

/// The print jobs made from these files, newest first, each with its
/// printer's name.
pub async fn jobs_for_files(tx: &mut Tx, file_ids: &[&str]) -> Result<Vec<JobEntry>, sqlx::Error> {
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        i64,
        i64,
    )> = sqlx::query_as(concat!(
        "SELECT j.job_id, j.name, j.printer_id, ",
        crate::fleet::display_name_sql!(),
        ", j.state, j.file_id,
                    j.created_at, j.updated_at
               FROM jobs j LEFT JOIN printers p ON p.printer_id = j.printer_id
              WHERE j.file_id IN (SELECT value FROM json_each(?))
              ORDER BY j.created_at DESC, j.job_id DESC",
    ))
    .bind(json!(file_ids).to_string())
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(job_id, name, printer_id, printer_name, state, file_id, created, updated)| JobEntry {
                job_id,
                name,
                printer_id,
                printer_name,
                state,
                design_id: None,
                version: None,
                piece: None,
                gcode_file_id: Some(file_id),
                created_at: from_epoch(created),
                updated_at: from_epoch(updated),
            },
        )
        .collect())
}

/// Store what manifest `m` says, after it was written with hash `sha256`
/// and size `manifest_len`: the project's row, its versions, and which
/// files are in it (a file it no longer lists becomes loose).
pub async fn store(
    tx: &mut Tx,
    m: &Manifest,
    sha256: &str,
    manifest_len: u64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO projects (project_id, name, status, manifest_sha256, designs, files, notes,
                               bytes_total, thumbnail_file_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (project_id) DO UPDATE SET
             name = excluded.name, status = excluded.status,
             manifest_sha256 = excluded.manifest_sha256, designs = excluded.designs,
             files = excluded.files, notes = excluded.notes, bytes_total = excluded.bytes_total,
             thumbnail_file_id = excluded.thumbnail_file_id,
             created_at = excluded.created_at, updated_at = excluded.updated_at",
    )
    .bind(&m.project_id)
    .bind(&m.name)
    .bind(m.status.as_str())
    .bind(sha256)
    .bind(m.designs.len() as i64)
    .bind(m.files.len() as i64)
    .bind(m.notes.len() as i64)
    .bind(i64::try_from(m.bytes_total(manifest_len)).unwrap_or(i64::MAX))
    .bind(m.thumbnail())
    .bind(ts(m.created_at))
    .bind(ts(m.updated_at))
    .execute(&mut **tx)
    .await?;

    sqlx::query("DELETE FROM project_versions WHERE project_id = ?")
        .bind(&m.project_id)
        .execute(&mut **tx)
        .await?;
    for d in &m.designs {
        for v in &d.versions {
            let (stl, threemf) = m.export_hashes(&d.design_id, v.version);
            let approved = v
                .approved
                .as_ref()
                .filter(|_| v.state == VersionState::Approved);
            sqlx::query(
                "INSERT INTO project_versions (version_id, project_id, design_id, version, state,
                                               stl_sha256, threemf_sha256, approved_by, approved_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&v.version_id)
            .bind(&m.project_id)
            .bind(&d.design_id)
            .bind(i64::from(v.version))
            .bind(v.state.as_str())
            .bind(stl)
            .bind(threemf)
            .bind(approved.map(|a| a.by.as_str()))
            .bind(approved.map(|a| ts(a.at)))
            .execute(&mut **tx)
            .await?;
        }
    }

    for f in &m.files {
        let name = f.path.rsplit('/').next().unwrap_or(&f.path);
        sqlx::query(
            "INSERT INTO files (file_id, kind, name, content_type, size_bytes, sha256,
                                created_by_kind, created_by_id, created_at, project_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (file_id) DO UPDATE SET
                 project_id = excluded.project_id, size_bytes = excluded.size_bytes,
                 sha256 = excluded.sha256",
        )
        .bind(&f.file_id)
        .bind(f.role.file_kind())
        .bind(name)
        .bind(&f.media_type)
        .bind(i64::try_from(f.bytes).unwrap_or(i64::MAX))
        .bind(&f.sha256)
        .bind(f.created_by.kind.as_str())
        .bind(f.created_by.id.as_deref())
        .bind(ts(f.created_at))
        .bind(&m.project_id)
        .execute(&mut **tx)
        .await?;
    }
    // A design version's model files are design outputs (migration
    // `0012_design_outputs`) even when the design service does not hold the
    // version (an imported project): linked here, never approved here. A
    // file the design service linked already keeps its link.
    for f in &m.files {
        let Some((version_id, output)) = design_output(m, f) else {
            continue;
        };
        sqlx::query(
            "INSERT OR IGNORE INTO design_outputs
                 (file_id, version_id, design_id, output, built_sha256, approved_sha256)
             VALUES (?, ?, ?, ?, ?, NULL)",
        )
        .bind(&f.file_id)
        .bind(version_id)
        .bind(f.from.design_id.as_deref())
        .bind(output)
        .bind(&f.sha256)
        .execute(&mut **tx)
        .await?;
    }
    let ids: Vec<&str> = m.files.iter().map(|f| f.file_id.as_str()).collect();
    sqlx::query(
        "UPDATE files SET project_id = NULL
          WHERE project_id = ? AND file_id NOT IN (SELECT value FROM json_each(?))",
    )
    .bind(&m.project_id)
    .bind(json!(ids).to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One design output as the design service holds it (migration
/// `0012_design_outputs`): its file and the hash the approval recorded for
/// it, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldOutput {
    /// `fil_…`.
    pub file_id: String,
    /// The hash the approval recorded; none if not approved or not
    /// recorded.
    pub approved_sha256: Option<String>,
}

/// The design outputs linked to each of these versions, by version ID.
pub async fn held_outputs(
    tx: &mut Tx,
    version_ids: &[&str],
) -> Result<HashMap<String, Vec<HeldOutput>>, sqlx::Error> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT version_id, file_id, approved_sha256 FROM design_outputs
          WHERE version_id IN (SELECT value FROM json_each(?))
          ORDER BY version_id, file_id",
    )
    .bind(json!(version_ids).to_string())
    .fetch_all(&mut **tx)
    .await?;
    let mut out: HashMap<String, Vec<HeldOutput>> = HashMap::new();
    for (version_id, file_id, approved_sha256) in rows {
        out.entry(version_id).or_default().push(HeldOutput {
            file_id,
            approved_sha256,
        });
    }
    Ok(out)
}

/// Which of these files are linked to a design version already.
pub async fn linked_outputs(
    tx: &mut Tx,
    file_ids: &[&str],
) -> Result<HashSet<String>, sqlx::Error> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT file_id FROM design_outputs WHERE file_id IN (SELECT value FROM json_each(?))",
    )
    .bind(json!(file_ids).to_string())
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// If `f` is a model file (STL, 3MF or STEP) made for one of `m`'s design
/// versions: that version's ID and the output's name (`step`, `stl`,
/// `threemf`, `plate`, `piece_<n>`), from the file's name, else its type.
pub(crate) fn design_output<'a>(m: &'a Manifest, f: &FileEntry) -> Option<(&'a str, String)> {
    if f.from.kind != FromKind::DesignVersion || !matches!(f.role, Role::Model | Role::Cad) {
        return None;
    }
    let design = f.from.design_id.as_deref()?;
    let version = f.from.version?;
    let version_id = m
        .designs
        .iter()
        .find(|d| d.design_id == design)?
        .versions
        .iter()
        .find(|v| v.version == version)?
        .version_id
        .as_str();
    let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_lowercase();
    let piece = name
        .strip_prefix("piece_")
        .and_then(|r| r.strip_suffix(".stl"))
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| (1..=99).contains(n));
    let output = match (name.as_str(), piece) {
        (_, Some(n)) => format!("piece_{n}"),
        ("plate.3mf", _) => "plate".to_owned(),
        (n, _) if n.ends_with(".stl") => "stl".to_owned(),
        (n, _) if n.ends_with(".3mf") => "threemf".to_owned(),
        (n, _) if n.ends_with(".step") || n.ends_with(".stp") => "step".to_owned(),
        _ => return None,
    };
    Some((version_id, output))
}

/// Drop a project's row and its versions (its folder is gone or needs
/// attention). Its files' rows are left as they are.
pub async fn forget(tx: &mut Tx, project_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM projects WHERE project_id = ?")
        .bind(project_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// How many print jobs made from the project's files are not final.
pub async fn active_jobs(tx: &mut Tx, project_id: &str) -> Result<i64, sqlx::Error> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM jobs j JOIN files f ON f.file_id = j.file_id
          WHERE f.project_id = ?
            AND j.state NOT IN ('completed', 'failed', 'cancelled', 'not_delivered')",
    )
    .bind(project_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(n)
}

/// Delete a project from the index: its row and versions, and its files'
/// rows, except a file a print job names, which keeps its row with
/// `deleted_at` set so the job's history shows it as deleted.
pub async fn delete(tx: &mut Tx, project_id: &str, now: Timestamp) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM files WHERE project_id = ?
            AND file_id NOT IN (SELECT file_id FROM jobs)",
    )
    .bind(project_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE files SET project_id = NULL, deleted_at = ? WHERE project_id = ?")
        .bind(ts(now))
        .bind(project_id)
        .execute(&mut **tx)
        .await?;
    forget(tx, project_id).await
}
