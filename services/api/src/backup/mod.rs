//! Back-up and restore (jobs-api spec, "Back-up and restore"; ADR-0028:
//! one data set per install, `refab.db` and the `files` folder).
//!
//! - [`create`]: a ZIP of `backup.json`, a copy of the database taken at
//!   one moment (`VACUUM INTO`) and every file of the files folder. Never
//!   the `secrets` folder. Refused while a job is `delivering`.
//! - [`stage`]: a back-up the person chose, checked as hostile
//!   ([`archive::unpack`]), migrated to this server's schema and made safe
//!   to start from (nothing from it is queued or started, no approval is
//!   pending, no standing auto-approve acknowledgment is restored), then
//!   left in `<data folder>/restore/` for the tray to apply while the
//!   server is stopped. Refused unless every printer is idle, no job is
//!   under way and the kill switch is released.
//!
//! Both are tray only (`http`). Nothing here holds or logs a secret: the
//! database holds none (tokens only as hashes), and the secrets folder is
//! never read.

pub mod archive;
pub mod http;

use std::path::{Path, PathBuf};

use refab_protocol::events::PrinterState;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::{Db, migrate};
use crate::error::ServiceError;
use crate::ids;
use crate::principal::Person;
use crate::state::AppState;

/// The archive format this server writes and reads.
pub const FORMAT: u64 = 1;
/// The first entry.
pub const MANIFEST: &str = "backup.json";
/// The database copy.
pub const DB_ENTRY: &str = "refab.db";
/// The files folder's entries start with this.
pub const FILES_PREFIX: &str = "files/";
/// Where a restore is staged, under the data folder.
pub const STAGED_DIR: &str = "restore";
/// Written last into [`STAGED_DIR`]: without it nothing is applied.
pub const STAGED_MARKER: &str = "restore.json";
/// Temporary files, under the data folder.
pub const WORK_DIR: &str = "backup-work";
/// The largest back-up a restore takes.
pub const MAX_RESTORE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// The reason a restored job carries.
pub const RESTORED_REASON: &str = "Restored from a back-up.";

/// `backup.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// [`FORMAT`].
    pub format: u64,
    /// The Refab version that made it.
    pub app_version: String,
    /// When (RFC 3339, UTC).
    pub created_at: String,
    /// The database's latest migration.
    pub schema_version: i64,
    /// The files folder's files.
    pub files: u64,
    /// Their total size.
    pub bytes: u64,
}

/// Why a back-up or restore did not happen.
#[derive(Debug)]
pub enum BackupError {
    /// Refused by a rule, or a failure: as every route maps them.
    Service(ServiceError),
    /// `422 bad_backup`: one plain sentence.
    Bad(String),
    /// `422 backup_too_new`.
    TooNew,
    /// `413 too_large`.
    TooLarge,
}

impl From<ServiceError> for BackupError {
    fn from(e: ServiceError) -> Self {
        BackupError::Service(e)
    }
}

impl From<sqlx::Error> for BackupError {
    fn from(e: sqlx::Error) -> Self {
        BackupError::Service(e.into())
    }
}

fn unavailable(what: &str, e: impl std::fmt::Display) -> BackupError {
    BackupError::Service(ServiceError::Unavailable(format!("{what}: {e}")))
}

/// The data folder: the files folder's parent.
pub fn data_dir(app: &AppState) -> PathBuf {
    app.files
        .dir()
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// A fresh path in the work folder.
pub fn work_file(app: &AppState, ext: &str) -> Result<PathBuf, BackupError> {
    let dir = data_dir(app).join(WORK_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| unavailable("backup", e))?;
    Ok(dir.join(format!("{}.{ext}", ids::ulid())))
}

/// A back-up made for one request; its file is removed when dropped.
#[derive(Debug)]
pub struct Backup {
    /// The archive.
    pub path: PathBuf,
    /// Its size.
    pub bytes: u64,
    /// `refab-backup-YYYY-MM-DD.zip`.
    pub file_name: String,
}

impl Drop for Backup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Removes a temporary file when dropped.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn schema_version(db: &sqlx::SqlitePool) -> Result<i64, sqlx::Error> {
    let (v,): (Option<i64>,) = sqlx::query_as("SELECT MAX(version) FROM schema_migrations")
        .fetch_one(db)
        .await?;
    Ok(v.unwrap_or(0))
}

/// A person makes a back-up (`POST /v1/backup`). Refused while a job is
/// `delivering`.
pub async fn create(app: &AppState, person: &Person) -> Result<Backup, BackupError> {
    create_as(app, ActorRef::from(person), false).await
}

/// A back-up made by `actor`: a person's, or the daily one the server makes
/// by itself (`auto`, the actor `system`; W-11, `crate::upkeep`), logged
/// `backup.created` with `{"auto": true}`. Refused while a job is
/// `delivering`.
pub async fn create_as(app: &AppState, actor: ActorRef, auto: bool) -> Result<Backup, BackupError> {
    let (delivering,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM jobs WHERE state = 'delivering'")
            .fetch_one(app.db.pool())
            .await?;
    if delivering > 0 {
        return Err(ServiceError::Conflict {
            code: "job_delivering",
            message: "A print file is on its way to a printer. Back up again in a minute.".into(),
        }
        .into());
    }
    let snapshot = TempFile(work_file(app, "db")?);
    sqlx::query("VACUUM INTO ?")
        .bind(snapshot.0.to_string_lossy().into_owned())
        .execute(app.db.pool())
        .await?;
    let schema = schema_version(app.db.pool()).await?;
    let created_at = app.clock.now().to_string();
    let files_dir = app.files.dir().to_path_buf();
    let out_path = work_file(app, "zip")?;
    let backup = Backup {
        path: out_path.clone(),
        bytes: 0,
        file_name: format!(
            "refab-backup-{}.zip",
            created_at.get(..10).unwrap_or("today")
        ),
    };
    let snapshot_path = snapshot.0.clone();
    let made = tokio::task::spawn_blocking(move || {
        let files = archive::list_files(&files_dir)?;
        let manifest = Manifest {
            format: FORMAT,
            app_version: env!("CARGO_PKG_VERSION").into(),
            created_at,
            schema_version: schema,
            files: files.len() as u64,
            bytes: files.iter().map(|f| f.bytes).sum(),
        };
        let out = std::fs::File::create(&out_path)?;
        let len = archive::write(out, &manifest, &snapshot_path, &files)?;
        Ok::<_, std::io::Error>((manifest, len))
    })
    .await
    .map_err(|e| unavailable("backup", e))?;
    drop(snapshot);
    let (manifest, len) = made.map_err(|e| unavailable("backup", e))?;
    let mut detail = json!({
        "files": manifest.files,
        "bytes": manifest.bytes,
        "archive_bytes": len,
    });
    if auto {
        detail["auto"] = json!(true);
    }
    activity::record_alone(
        &app.db,
        Entry::new(actor, "backup.created", Outcome::Ok).detail(detail),
    )
    .await?;
    tracing::info!(files = manifest.files, bytes = len, "a back-up was made");
    let mut backup = backup;
    backup.bytes = len;
    Ok(backup)
}

/// Refuse a restore unless every printer is idle, no job is under way and
/// the kill switch is released (jobs-api spec, "Back-up and restore").
pub async fn restore_allowed(db: &Db) -> Result<(), BackupError> {
    let (engaged,): (i64,) = sqlx::query_as("SELECT engaged FROM kill_switch WHERE singleton = 1")
        .fetch_one(db.pool())
        .await?;
    if engaged != 0 {
        return Err(ServiceError::Conflict {
            code: "kill_switch_engaged",
            message: "The kill switch is on. Release it first, then restore.".into(),
        }
        .into());
    }
    let printers: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(concat!(
        "SELECT ",
        crate::fleet::display_name_sql!(),
        ", s.state, s.job_id FROM printers p
         LEFT JOIN printer_shadow s ON s.printer_id = p.printer_id
         WHERE p.removed_at IS NULL ORDER BY p.created_at, p.printer_id",
    ))
    .fetch_all(db.pool())
    .await?;
    let busy: Vec<String> = printers
        .into_iter()
        .filter(|(_, state, job)| {
            let idle = match state.as_deref().map(serde_json::from_str::<PrinterState>) {
                None => true,
                Some(Ok(PrinterState::Idle | PrinterState::Offline)) => true,
                Some(_) => false,
            };
            !idle || job.is_some()
        })
        .map(|(name, _, _)| name)
        .collect();
    if !busy.is_empty() {
        return Err(ServiceError::Conflict {
            code: "printer_not_idle",
            message: format!(
                "Restore needs every printer idle. Not idle: {}.",
                busy.join(", ")
            ),
        }
        .into());
    }
    let (active,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM jobs
         WHERE state IN ('delivering', 'awaiting_bed_clear', 'starting', 'printing', 'paused')",
    )
    .fetch_one(db.pool())
    .await?;
    if active > 0 {
        return Err(ServiceError::Conflict {
            code: "job_active",
            message: "A print is under way. Restore when every job has finished.".into(),
        }
        .into());
    }
    Ok(())
}

/// What a staged restore holds (the answer's `restore`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Staged {
    /// When the back-up was made.
    pub created_at: String,
    /// The Refab version that made it.
    pub app_version: String,
    /// Its database's schema.
    pub schema_version: i64,
    /// Its files.
    pub files: u64,
    /// Their size.
    pub bytes: u64,
}

/// A person restores the back-up at `upload` (`POST /v1/restore`): it is
/// checked, unpacked, migrated and made safe in a staging folder, then
/// moved to `<data folder>/restore/` with its marker written last. The
/// live data is untouched.
pub async fn stage(app: &AppState, person: &Person, upload: &Path) -> Result<Staged, BackupError> {
    restore_allowed(&app.db).await?;
    let data = data_dir(app);
    let partial = data.join(WORK_DIR).join(format!("restore-{}", ids::ulid()));
    let result = stage_into(app, person, upload, &partial).await;
    let staged = match result {
        Ok(s) => s,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&partial).await;
            return Err(e);
        }
    };
    // Replace any earlier staged restore, then write the marker last.
    let dest = data.join(STAGED_DIR);
    let _ = tokio::fs::remove_dir_all(&dest).await;
    tokio::fs::rename(&partial, &dest)
        .await
        .map_err(|e| unavailable("restore", e))?;
    let marker = json!({
        "format": FORMAT,
        "staged_at": app.clock.now().to_string(),
        "restore": &staged,
    });
    tokio::fs::write(dest.join(STAGED_MARKER), marker.to_string())
        .await
        .map_err(|e| unavailable("restore", e))?;
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(person), "backup.restore_staged", Outcome::Ok).detail(json!({
            "created_at": staged.created_at,
            "files": staged.files,
            "schema_version": staged.schema_version,
        })),
    )
    .await?;
    tracing::info!(files = staged.files, "a restore was staged");
    Ok(staged)
}

async fn stage_into(
    app: &AppState,
    person: &Person,
    upload: &Path,
    partial: &Path,
) -> Result<Staged, BackupError> {
    let (from, to) = (upload.to_path_buf(), partial.to_path_buf());
    let manifest = tokio::task::spawn_blocking(move || {
        archive::unpack(&from, &to, archive::Limits::default())
    })
    .await
    .map_err(|e| unavailable("restore", e))?
    .map_err(|e| match e {
        archive::UnpackError::Bad(why) => BackupError::Bad(why),
        archive::UnpackError::TooLarge => BackupError::TooLarge,
        archive::UnpackError::Io(e) => unavailable("restore", e),
    })?;
    let db_path = partial.join(DB_ENTRY);
    check_schema(&db_path).await?;
    let db = Db::open(&db_path)
        .await
        .map_err(|_| BackupError::Bad("The back-up's database could not be opened.".into()))?;
    let fixed = make_safe(&db, person, app.clock.now().unix_seconds()).await;
    db.close().await;
    fixed?;
    Ok(Staged {
        created_at: manifest.created_at,
        app_version: manifest.app_version,
        schema_version: manifest.schema_version,
        files: manifest.files,
        bytes: manifest.bytes,
    })
}

/// The staged database must be SQLite with only migrations this server
/// knows, each with the same checksum.
async fn check_schema(path: &Path) -> Result<(), BackupError> {
    use sqlx::ConnectOptions;
    let not_db = || BackupError::Bad("The back-up's database is not a Refab database.".into());
    let mut conn = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .log_statements(log::LevelFilter::Off)
        .connect()
        .await
        .map_err(|_| not_db())?;
    let applied: Result<Vec<(i64,)>, _> = sqlx::query_as("SELECT version FROM schema_migrations")
        .fetch_all(&mut conn)
        .await;
    drop(conn);
    let applied = applied.map_err(|_| not_db())?;
    if applied.is_empty() {
        return Err(not_db());
    }
    let known = |v: i64| migrate::MIGRATIONS.iter().any(|m| m.version == v);
    if applied.iter().any(|(v,)| !known(*v)) {
        return Err(BackupError::TooNew);
    }
    Ok(())
}

/// In the staged database only: every job not final is cancelled, every
/// pending approval expired, auto-approve turned off and its standing
/// acknowledgment cleared on every printer, and the restore logged.
async fn make_safe(db: &Db, person: &Person, now: i64) -> Result<(), BackupError> {
    let mut tx = db.write().await?;
    let open: Vec<(String, String)> = sqlx::query_as(
        "SELECT job_id, state FROM jobs
         WHERE state NOT IN ('completed', 'failed', 'cancelled', 'not_delivered')",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (job_id, state) in &open {
        sqlx::query(
            "UPDATE jobs SET state = 'cancelled', reason = ?, held = 0, command_id = NULL,
                             queue_seq = NULL, updated_at = ?
             WHERE job_id = ?",
        )
        .bind(RESTORED_REASON)
        .bind(now)
        .bind(job_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO job_transitions (job_id, from_state, to_state, event, actor_kind,
                                          actor_id, reason, command_id, at)
             VALUES (?, ?, 'cancelled', 'restored', 'system', NULL, ?, NULL, ?)",
        )
        .bind(job_id)
        .bind(state)
        .bind(RESTORED_REASON)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    let expired = sqlx::query(
        "UPDATE approval_requests SET status = 'expired', decided_at = ? WHERE status = 'pending'",
    )
    .bind(now)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let layers: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT scope_id, settings, version FROM settings_layers WHERE scope = 'printer'",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut printers_changed = 0u64;
    for (printer, settings, version) in layers {
        let mut map: Map<String, Value> = serde_json::from_str(&settings).unwrap_or_default();
        let mut writes = Vec::new();
        if map.get("approval_mode").and_then(Value::as_str) == Some("auto_approve") {
            map.insert("approval_mode".into(), json!("always_ask"));
            writes.push(json!({"key": "approval_mode", "value": "always_ask"}));
        }
        if map.remove("auto_approve.bed_clear_ack").is_some() {
            writes.push(json!({"key": "auto_approve.bed_clear_ack", "unset": true}));
        }
        if writes.is_empty() {
            continue;
        }
        printers_changed += 1;
        let layer = Value::Object(map).to_string();
        sqlx::query(
            "UPDATE settings_layers SET settings = ?, version = ?, updated_at = ?
             WHERE scope = 'printer' AND scope_id = ?",
        )
        .bind(&layer)
        .bind(version + 1)
        .bind(now)
        .bind(&printer)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO settings_versions (scope, scope_id, version, settings, writes,
                                            actor_kind, actor_id, reverts_version, created_at)
             VALUES ('printer', ?, ?, ?, ?, 'system', NULL, NULL, ?)",
        )
        .bind(&printer)
        .bind(version + 1)
        .bind(&layer)
        .bind(Value::Array(writes).to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "backup.restored", Outcome::Ok).detail(json!({
            "jobs_cancelled": open.len(),
            "approvals_expired": expired,
            "printers_auto_approve_off": printers_changed,
        })),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
