//! Automatic upkeep (W-11; ADR-0060; `desktop-app.md`, "Automatic upkeep";
//! `configuration.md`, "First run").
//!
//! - **The daily back-up** (`backups.auto`, on by default): the same
//!   back-up as `POST /v1/backup` ([`crate::backup::create_as`], never the
//!   secrets), made by the server itself once a day into
//!   `<data folder>/backups/refab-backup-<YYYY-MM-DD>.zip` (through a
//!   `.partial` file), the newest [`KEEP`] kept. Looked at every
//!   [`CHECK_EVERY`], the first time [`CHECK_EVERY`] after the start; a job
//!   `delivering` defers it to the next look. Logged `backup.created` with
//!   the actor `system` and `{"auto": true}`, or `backup.failed`.
//! - **Updates:** the tray installs them by itself when `bridge.auto_update`
//!   is on ([`auto_update`], read with `GET /v1/upkeep`); the server logs
//!   `app.updated` once at its first start after one ([`note_version`]).
//! - **Routes**, tray only (a phone gets `403 tray_only`, an agent
//!   `403 human_only`, each logged): `GET /v1/upkeep` →
//!   `{auto_update, backups: {auto, kept, last_at, folder}}` and
//!   `PUT /v1/backups/auto` `{enabled}` → `{enabled}` (logged
//!   `backups.auto_changed`). No tool reaches them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::backup::{self, BackupError};
use crate::db::Db;
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::principal::{Person, PersonVia};
use crate::state::AppState;

/// How many automatic back-ups are kept.
pub const KEEP: usize = 7;
/// How often the daily back-up is looked at.
pub const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
/// How old the newest automatic back-up may get (seconds).
pub const EVERY_S: i64 = 24 * 60 * 60;
/// The folder under the data folder.
pub const BACKUPS_DIR: &str = "backups";
/// Each file's name starts with this and ends with `.zip`.
pub const PREFIX: &str = "refab-backup-";

/// This server's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `<data folder>/backups`.
pub fn backups_dir(app: &AppState) -> PathBuf {
    backup::data_dir(app).join(BACKUPS_DIR)
}

/// The first start after an update logs `app.updated` (`{from, to}`, the
/// actor `system`) once; every start keeps this version. A new install
/// logs nothing.
pub async fn note_version(db: &Db) -> Result<Option<String>, ServiceError> {
    note_version_as(db, VERSION).await
}

/// [`note_version`] for `version` (tests).
pub async fn note_version_as(db: &Db, version: &str) -> Result<Option<String>, ServiceError> {
    let mut tx = db.write().await?;
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT last_version FROM upkeep WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await?;
    let before = row.and_then(|(v,)| v);
    if before.as_deref() == Some(version) {
        tx.rollback().await?;
        return Ok(None);
    }
    sqlx::query(
        "INSERT INTO upkeep (id, last_version) VALUES (1, ?)
         ON CONFLICT (id) DO UPDATE SET last_version = excluded.last_version",
    )
    .bind(version)
    .execute(&mut *tx)
    .await?;
    if let Some(from) = &before {
        activity::record(
            &mut tx,
            Entry::new(ActorRef::system(), "app.updated", Outcome::Ok)
                .detail(json!({"from": from, "to": version})),
        )
        .await?;
    }
    tx.commit().await?;
    if let Some(from) = &before {
        tracing::info!(from = %from, to = version, "Refab was updated");
    }
    Ok(before)
}

/// `bridge.auto_update`: `false` when any bridge layer sets it `false`
/// (the default is on).
pub async fn auto_update(db: &Db) -> Result<bool, ServiceError> {
    let mut tx = db.read().await?;
    let (off,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM settings_layers
         WHERE scope = 'bridge' AND json_extract(settings, '$.\"bridge.auto_update\"') = 0",
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(off == 0)
}

/// The switch `backups.auto` and when the last automatic back-up was made.
pub async fn backups_state(db: &Db) -> Result<(bool, Option<i64>), ServiceError> {
    let mut tx = db.read().await?;
    let row: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT backups_auto, last_backup_at FROM upkeep WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await?;
    tx.rollback().await?;
    Ok(row.map_or((true, None), |(on, at)| (on != 0, at)))
}

/// Set `backups.auto` (a person at the PC; the route checked that).
pub async fn set_backups_auto(
    app: &AppState,
    person: &Person,
    on: bool,
) -> Result<(), ServiceError> {
    let mut tx = app.db.write().await?;
    sqlx::query(
        "INSERT INTO upkeep (id, backups_auto, changed_at) VALUES (1, ?, ?)
         ON CONFLICT (id) DO UPDATE SET backups_auto = excluded.backups_auto,
                                        changed_at = excluded.changed_at",
    )
    .bind(i64::from(on))
    .bind(app.clock.now().unix_seconds())
    .execute(&mut *tx)
    .await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "backups.auto_changed", Outcome::Ok)
            .detail(json!({"enabled": on})),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// What one look at the daily back-up did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Daily {
    /// `backups.auto` is off.
    Off,
    /// The newest automatic back-up is less than a day old.
    NotDue,
    /// A job is delivering: tried again at the next look.
    Deferred,
    /// Made: its file.
    Made(PathBuf),
    /// It failed (logged `backup.failed`): tried again at the next look.
    Failed(String),
}

/// The automatic back-ups in `dir`, oldest first (by name: the date).
pub fn kept(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".zip"))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// Delete the oldest automatic back-ups so that at most [`KEEP`] are left.
/// Nothing else in the folder is touched.
pub fn prune(dir: &Path) {
    let files = kept(dir);
    let extra = files.len().saturating_sub(KEEP);
    for old in files.into_iter().take(extra) {
        if let Err(e) = std::fs::remove_file(&old) {
            tracing::warn!(error = %e, "an old automatic back-up could not be deleted");
        }
    }
}

/// One look at the daily back-up: made when `backups.auto` is on and the
/// last one is a day old (or there is none).
pub async fn daily_backup(app: &AppState) -> Daily {
    let now = app.clock.now().unix_seconds();
    match backups_state(&app.db).await {
        Ok((false, _)) => return Daily::Off,
        Ok((true, Some(at))) if now - at < EVERY_S => return Daily::NotDue,
        Ok(_) => {}
        Err(e) => return Daily::Failed(e.to_string()),
    }
    let made = match backup::create_as(app, ActorRef::system(), true).await {
        Ok(made) => made,
        Err(BackupError::Service(e)) if e.code() == "job_delivering" => {
            tracing::info!("the daily back-up waits: a print file is on its way to a printer");
            return Daily::Deferred;
        }
        Err(e) => return failed(app, &describe(&e)).await,
    };
    let dir = backups_dir(app);
    let target = dir.join(&made.file_name);
    let partial = dir.join(format!("{}.partial", made.file_name));
    let source = made.path.clone();
    let (to, part) = (target.clone(), partial.clone());
    let moved = tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))?;
        // A copy, not a rename: the work folder may be elsewhere, and the
        // back-up's own file is removed when `made` is dropped.
        std::fs::copy(&source, &part)?;
        std::fs::rename(&part, &to)
    })
    .await;
    drop(made);
    match moved {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = std::fs::remove_file(&partial);
            return failed(app, &e.to_string()).await;
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            return failed(app, &e.to_string()).await;
        }
    }
    let prune_dir = dir.clone();
    let _ = tokio::task::spawn_blocking(move || prune(&prune_dir)).await;
    let stored = async {
        let mut tx = app.db.write().await?;
        sqlx::query("UPDATE upkeep SET last_backup_at = ? WHERE id = 1")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, ServiceError>(())
    }
    .await;
    if let Err(e) = stored {
        tracing::error!(error = %e, "the daily back-up's time could not be kept");
    }
    tracing::info!("the daily back-up was made");
    Daily::Made(target)
}

fn describe(e: &BackupError) -> String {
    match e {
        BackupError::Service(e) => e.to_string(),
        BackupError::Bad(why) => why.clone(),
        BackupError::TooNew => "too new".into(),
        BackupError::TooLarge => "too large".into(),
    }
}

async fn failed(app: &AppState, why: &str) -> Daily {
    tracing::warn!(error = %why, "the daily back-up failed");
    let entry = Entry::new(ActorRef::system(), "backup.failed", Outcome::Error)
        .detail(json!({"auto": true}));
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::error!(error = %e, "could not log a failed daily back-up");
    }
    Daily::Failed(why.to_owned())
}

/// Start the daily back-up's looks (the server's start).
pub fn start(app: &AppState) {
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(CHECK_EVERY).await;
            let _ = daily_backup(&app).await;
        }
    });
}

// ---------------------------------------------------------------- routes

/// The routes, registered by `http::router`.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/upkeep", get(read))
        .route("/v1/backups/auto", put(write_backups_auto))
}

/// Only the person at the PC: a phone is refused and the refusal logged.
async fn tray_only(app: &AppState, person: &Person, route: &str) -> Result<(), ApiError> {
    if *person.via() == PersonVia::Tray {
        return Ok(());
    }
    let entry = Entry::new(
        ActorRef::from(person),
        "tray_only.refused",
        Outcome::Refused,
    )
    .subject(route.to_owned())
    .detail(json!({"code": "tray_only"}));
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::error!(error = %e, "could not log a refused tray-only request");
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "tray_only",
        "Updates and back-ups are looked after in Refab on the PC.",
    ))
}

async fn read(State(app): State<AppState>, person: Person) -> Result<Json<Value>, ApiError> {
    tray_only(&app, &person, "GET /v1/upkeep").await?;
    let auto_update = auto_update(&app.db).await?;
    let (auto, last) = backups_state(&app.db).await?;
    let dir = backups_dir(&app);
    let count = tokio::task::spawn_blocking(move || kept(&dir).len())
        .await
        .unwrap_or(0);
    let last_at = last
        .and_then(|s| refab_protocol::Timestamp::from_unix_seconds(s))
        .map(|t| t.to_string());
    Ok(Json(json!({
        "auto_update": auto_update,
        "backups": {
            "auto": auto,
            "kept": count,
            "last_at": last_at,
            "folder": BACKUPS_DIR,
        },
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    enabled: bool,
}

async fn write_backups_auto(
    State(app): State<AppState>,
    person: Person,
    body: Result<Json<Switch>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    tray_only(&app, &person, "PUT /v1/backups/auto").await?;
    let Json(req) = body?;
    set_backups_auto(&app, &person, req.enabled).await?;
    Ok(Json(json!({"enabled": req.enabled})))
}

#[cfg(test)]
mod tests;
