//! Fleet: bridges, printers and the shadow copy of each printer's state
//! (architecture "Responsibilities"; ADR-0004).
//!
//! A printer's access code is a secret (CLAUDE.md rule 5). It arrives once,
//! in the person's own request to add the printer, is relayed once to the
//! bridge inside `printer.add` (which stores it with DPAPI), and is dropped:
//! the server never writes it to the database, the activity log, the secret
//! store or a log line.

/// The SQL (one `0`/`1` column) for a printer `p` held for an identity
/// check: its latest identity entry is a change, not a person's confirmation
/// (printers-api spec, "A changed address"). Read from the activity log, so
/// a restart never lifts it.
macro_rules! identity_check_sql {
    () => {
        "COALESCE((SELECT a.action = 'printer.identity_changed'
            FROM activity a WHERE a.printer_id = p.printer_id AND a.result = 'ok'
              AND a.action IN ('printer.identity_changed', 'printer.identity_confirmed')
            ORDER BY a.seq DESC LIMIT 1), 0)"
    };
}

pub mod auto_add;
#[cfg(test)]
mod auto_add_tests;
pub mod discovery;
pub mod logbook;
pub mod network;
#[cfg(test)]
mod network_tests;
pub mod profile;
pub mod query;
pub mod relay;
#[cfg(test)]
mod rename_tests;
pub mod setup;
#[cfg(test)]
mod setup_tests;

use refab_policy::Action;
use refab_protocol::commands::{Axis, Connection, Empty, Home, Move, PrinterAdd, SetTemperature};
use refab_protocol::events::{
    Heater, PauseReason, PrinterState, PrinterStateChanged, StateSnapshot,
};
use refab_protocol::{CommandBody, DeviceId, DriverName, PrinterId, Secret, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::config::{self, Target};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::ids;
use crate::jobs;
use crate::principal::{Person, Principal};
use crate::state::AppState;

fn json_text<T: Serialize>(v: &T) -> Result<String, ServiceError> {
    serde_json::to_string(v).map_err(ServiceError::internal)
}

fn parse_json(text: Option<String>) -> Option<Value> {
    text.and_then(|t| serde_json::from_str(&t).ok())
}

/// A paired bridge.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviceRecord {
    /// `dev_…`.
    pub device_id: String,
    /// Display name.
    pub name: String,
    /// Live session right now (as the hub last reported).
    pub online: bool,
    /// Last traffic, Unix seconds.
    pub last_seen_at: Option<i64>,
    /// Revoked bridges can no longer connect.
    pub revoked: bool,
    /// The settings version last built for it.
    pub config_version: i64,
}

/// Store a newly paired bridge (called by the Device Hub's loopback
/// pairing, M1-08).
pub async fn create_device(
    tx: &mut Tx,
    name: &str,
    public_key: Option<&str>,
) -> Result<DeviceId, ServiceError> {
    let device = ids::device();
    sqlx::query(
        "INSERT INTO devices (device_id, name, public_key, created_at) VALUES (?, ?, ?, unixepoch())",
    )
    .bind(device.as_str())
    .bind(name)
    .bind(public_key)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('bridge', ?, '{}', 0, unixepoch())",
    )
    .bind(device.as_str())
    .execute(&mut **tx)
    .await?;
    activity::record(
        tx,
        Entry::new(ActorRef::system(), "bridge.paired", Outcome::Ok).subject(device.as_str()),
    )
    .await?;
    Ok(device)
}

/// Record presence (called by the Device Hub).
pub async fn set_presence(
    tx: &mut Tx,
    device: &DeviceId,
    online: bool,
) -> Result<(), ServiceError> {
    sqlx::query("UPDATE devices SET online = ?, last_seen_at = unixepoch() WHERE device_id = ?")
        .bind(online)
        .bind(device.as_str())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Every bridge.
pub async fn list_devices(tx: &mut Tx) -> Result<Vec<DeviceRecord>, ServiceError> {
    type Row = (String, String, bool, Option<i64>, bool, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT device_id, name, online, last_seen_at, revoked_at IS NOT NULL, config_version
         FROM devices ORDER BY created_at, device_id",
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(device_id, name, online, last_seen_at, revoked, config_version)| DeviceRecord {
                device_id,
                name,
                online,
                last_seen_at,
                revoked,
                config_version,
            },
        )
        .collect())
}

/// A printer with its shadow state.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrinterRecord {
    /// `prn_…`.
    pub printer_id: String,
    /// The bridge it is on.
    pub device_id: String,
    /// Display name.
    pub name: String,
    /// Driver module.
    pub driver: String,
    /// How the bridge reaches it (never a credential).
    pub connection: Value,
    /// The discovery key it came from.
    pub discovery_key: Option<String>,
    /// Last reported state (`null` until the bridge reports).
    pub state: Option<Value>,
    /// Last reported bridge-local settings.
    pub local_settings: Option<Value>,
    /// Last telemetry.
    pub telemetry: Option<Value>,
    /// When the printer itself last answered (Unix seconds).
    pub seen_at: Option<i64>,
    /// M2: held until a person confirms it is the same machine.
    pub identity_check: bool,
    /// M2: a scan found this printer's identity at this `host:port`.
    pub address_changed_to: Option<String>,
}

type PrinterRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    i64,
);

/// SQL for a printer's display name (printers-api spec, "Renaming a
/// printer"), for a row `p` of `printers`: the printer layer's
/// `identity.name` when it sets one, else the name it was added with. Every
/// query that shows a printer's name selects this, never `p.name` alone, so
/// a rename (a person's, or an agent's `update_printer_setup`), its Undo
/// and a revert show everywhere at once.
macro_rules! display_name_sql {
    () => {
        "coalesce((SELECT json_extract(dn.settings, '$.\"identity.name\"')
                   FROM settings_layers dn
                   WHERE dn.scope = 'printer' AND dn.scope_id = p.printer_id), p.name)"
    };
}
pub(crate) use display_name_sql;

macro_rules! printer_select {
    ($rest:literal) => {
        concat!(
            "SELECT p.printer_id, p.device_id, ",
            display_name_sql!(),
            ", p.driver, p.connection, p.discovery_key,
                    s.state, s.local_settings, s.telemetry, s.seen_at, ",
            identity_check_sql!(),
            "
             FROM printers p LEFT JOIN printer_shadow s ON s.printer_id = p.printer_id
             WHERE p.removed_at IS NULL ",
            $rest
        )
    };
}

fn printer_from_row(r: PrinterRow) -> PrinterRecord {
    let (
        printer_id,
        device_id,
        name,
        driver,
        connection,
        discovery_key,
        state,
        local_settings,
        telemetry,
        seen_at,
        identity_check,
    ) = r;
    let address_changed_to = network::address_changed_to(&printer_id);
    PrinterRecord {
        printer_id,
        device_id,
        name,
        driver,
        connection: serde_json::from_str(&connection).unwrap_or(Value::Null),
        discovery_key,
        state: parse_json(state),
        local_settings: parse_json(local_settings),
        telemetry: parse_json(telemetry),
        seen_at,
        identity_check: identity_check != 0,
        address_changed_to,
    }
}

/// Every printer.
pub async fn list_printers(tx: &mut Tx) -> Result<Vec<PrinterRecord>, ServiceError> {
    let rows: Vec<PrinterRow> =
        sqlx::query_as(printer_select!("ORDER BY p.created_at, p.printer_id"))
            .fetch_all(&mut **tx)
            .await?;
    Ok(rows.into_iter().map(printer_from_row).collect())
}

/// One printer.
pub async fn get_printer(tx: &mut Tx, printer: &PrinterId) -> Result<PrinterRecord, ServiceError> {
    let row: Option<PrinterRow> = sqlx::query_as(printer_select!("AND p.printer_id = ?"))
        .bind(printer.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    row.map(printer_from_row)
        .ok_or(ServiceError::NotFound("printer"))
}

/// The printers `who` may see: every printer for a person, only those in
/// its grant's allow-list for an agent (`null` = every printer).
pub async fn list_printers_for(
    app: &AppState,
    who: &Principal,
) -> Result<Vec<PrinterRecord>, ServiceError> {
    let mut tx = app.db.read().await?;
    let mut printers = list_printers(&mut tx).await?;
    tx.rollback().await?;
    printers.retain(|p| PrinterId::parse(&p.printer_id).is_ok_and(|id| who.reaches(&id)));
    Ok(printers)
}

/// One printer, if `who` may see it. A printer outside an agent's
/// allow-list is `not_found`, as one not on this install is.
pub async fn get_printer_for(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
) -> Result<PrinterRecord, ServiceError> {
    if !who.reaches(printer) {
        return Err(ServiceError::NotFound("printer"));
    }
    let mut tx = app.db.read().await?;
    let record = get_printer(&mut tx, printer).await;
    tx.rollback().await?;
    record
}

/// The job on a printer now, as `get_printer_status` shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurrentJob {
    /// The job.
    pub job_id: refab_protocol::JobId,
    /// Its name.
    pub name: String,
    /// `delivering`, `awaiting_bed_clear`, `starting`, `printing` or
    /// `paused`.
    pub state: jobs::JobState,
    /// 0 to 100, as the bridge last reported it for this job; `None` until
    /// it reports.
    pub progress_pct: Option<f64>,
}

/// A printer's status (mcp-tools spec, `get_printer_status`): the record,
/// the job on it now, and whether a camera is set up. No camera address,
/// stream or snapshot in v1.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrinterStatus {
    /// The printer and the state its bridge last reported.
    pub printer: PrinterRecord,
    /// The job on it now, if any.
    pub current_job: Option<CurrentJob>,
    /// A camera is set up (`camera.source` is not `none`).
    pub camera: bool,
}

/// The progress the bridge last reported for `job`, from the printer's
/// telemetry; `None` when it reported none, or for another job.
fn progress_of(record: &PrinterRecord, job: &refab_protocol::JobId) -> Option<f64> {
    let t = record.telemetry.as_ref()?;
    if t.get("job_id").and_then(Value::as_str) != Some(job.as_str()) {
        return None;
    }
    t.get("progress_pct")
        .and_then(Value::as_f64)
        .filter(|p| p.is_finite())
        .map(|p| p.clamp(0.0, 100.0))
}

/// A printer's status, if `who` may see it (see [`get_printer_for`]).
pub async fn printer_status(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
) -> Result<PrinterStatus, ServiceError> {
    if !who.reaches(printer) {
        return Err(ServiceError::NotFound("printer"));
    }
    let mut tx = app.db.read().await?;
    let record = get_printer(&mut tx, printer).await?;
    let job = jobs::store::on_printer(&mut tx, printer).await?;
    // Settings that do not resolve show no camera; the status still shows.
    let camera = jobs::facts::printer_ctx(&mut tx, printer)
        .await
        .ok()
        .flatten()
        .is_some_and(|c| c.settings.camera.source != refab_config::CameraSource::None);
    tx.rollback().await?;
    let current_job = job.map(|j| CurrentJob {
        progress_pct: progress_of(&record, &j.job_id),
        job_id: j.job_id,
        name: j.name,
        state: j.state,
    });
    Ok(PrinterStatus {
        printer: record,
        current_job,
        camera,
    })
}

/// A person's request to add a printer. `Debug` never shows the access code.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddPrinter {
    /// The bridge it is connected to.
    pub device_id: DeviceId,
    /// Display name.
    pub name: String,
    /// Driver module.
    pub driver: DriverName,
    /// How the bridge reaches it.
    pub connection: Connection,
    /// Printer access code, if it needs one. Relayed once, never stored.
    #[serde(default)]
    pub access_code: Option<Secret>,
    /// The `printer.discovered` key it came from.
    #[serde(default)]
    pub discovery_key: Option<String>,
}

/// The answer to adding a printer. Never holds the access code.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Added {
    /// The printer.
    pub printer: PrinterRecord,
    /// An access code was handed to the bridge (once) with `printer.add`.
    pub access_code_relayed: bool,
}

/// A printer's name as stored: trimmed, 1 to 64 characters.
pub(crate) fn printer_name(raw: &str) -> Result<String, ServiceError> {
    let name = raw.trim().to_owned();
    if !(1..=64).contains(&name.chars().count()) {
        return Err(ServiceError::BadRequest(
            "name must be 1 to 64 characters".into(),
        ));
    }
    Ok(name)
}

/// Add a printer to a bridge (human-only: the request may carry a secret).
/// The printer is stored only if `printer.add` reached the bridge's session;
/// otherwise nothing is stored and the person enters the code again later.
/// An agent adds a printer only through [`discovery::add_found`], which
/// builds the request itself and never carries an access code.
pub async fn add_printer(
    app: &AppState,
    person: &Person,
    req: AddPrinter,
) -> Result<Added, network::NetError> {
    add_as(app, ActorRef::from(person), req).await
}

/// Store a printer row and its empty settings layer.
async fn insert_printer(
    tx: &mut Tx,
    printer: &PrinterId,
    req: &AddPrinter,
    name: &str,
) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, discovery_key, created_at)
         VALUES (?, ?, ?, ?, ?, ?, unixepoch())",
    )
    .bind(printer.as_str())
    .bind(req.device_id.as_str())
    .bind(name)
    .bind(req.driver.as_str())
    .bind(json_text(&req.connection)?)
    .bind(req.discovery_key.as_deref())
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('printer', ?, '{}', 0, unixepoch())",
    )
    .bind(printer.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Undo [`insert_printer`] after an add that did not go through: nothing
/// of the printer stays (its shadow, settings and row).
async fn unstore_printer(app: &AppState, printer: &PrinterId) -> Result<(), ServiceError> {
    let mut tx = app.db.write().await?;
    sqlx::query("DELETE FROM printer_shadow WHERE printer_id = ?")
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM settings_layers WHERE scope = 'printer' AND scope_id = ?")
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM printers WHERE printer_id = ?")
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// [`add_printer`] as `actor`, who is logged as having added it. A network
/// printer goes through [`network::add`] (the probe and the bridge's check).
async fn add_as(
    app: &AppState,
    actor: ActorRef,
    req: AddPrinter,
) -> Result<Added, network::NetError> {
    add_marked(app, actor, req, false).await
}

/// [`add_as`], logged with `{"auto": true}` when `auto` (a USB printer, or
/// a network printer that needs no key, the server added by itself,
/// [`auto_add`]).
async fn add_marked(
    app: &AppState,
    actor: ActorRef,
    req: AddPrinter,
    auto: bool,
) -> Result<Added, network::NetError> {
    let name = printer_name(&req.name)?;
    if let Connection::Network { host, port, tls } = &req.connection {
        if network::NETWORK_DRIVERS.contains(&req.driver.as_str()) {
            return network::add(app, actor, name, req, auto).await;
        }
        // A network driver this server has no check for (a later package's):
        // the address rules at save still apply.
        network::check_address(host, *port, *tls, req.driver.as_str())?;
    }
    // No write transaction is open while a command is sent: the hub records
    // each command in its own write transaction, and SQLite has one writer.
    // The printer is stored first, so a bridge report about it is never
    // dropped as unknown, and removed again if `printer.add` cannot be sent.
    let mut tx = app.db.write().await?;
    let device: Option<(String,)> =
        sqlx::query_as("SELECT device_id FROM devices WHERE device_id = ? AND revoked_at IS NULL")
            .bind(req.device_id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    device.ok_or(ServiceError::NotFound("bridge"))?;

    let printer = ids::printer();
    insert_printer(&mut tx, &printer, &req, &name).await?;
    tx.commit().await?;

    let has_code = req.access_code.is_some();
    let body = CommandBody::PrinterAdd(PrinterAdd {
        name: name.clone(),
        driver: req.driver.clone(),
        connection: req.connection.clone(),
        access_code: req.access_code,
        discovery_key: req.discovery_key.clone(),
    });
    // The relay consumes `body`, the only copy of the code; it is never bound
    // into a query or a log line, and dropping it zeroes it.
    if let Err(e) = app.relay.send(&req.device_id, Some(&printer), body).await {
        let mut tx = app.db.write().await?;
        sqlx::query("DELETE FROM settings_layers WHERE scope = 'printer' AND scope_id = ?")
            .bind(printer.as_str())
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM printers WHERE printer_id = ?")
            .bind(printer.as_str())
            .execute(&mut *tx)
            .await?;
        activity::record(
            &mut tx,
            Entry::new(actor.clone(), "printer.add_failed", Outcome::Error)
                .detail(json!({"device_id": req.device_id, "reason": e.to_string()})),
        )
        .await?;
        tx.commit().await?;
        return Err(ServiceError::Conflict {
            code: "bridge_offline",
            message: "the bridge is not connected; nothing was stored, try again when it is online"
                .into(),
        }
        .into());
    }
    let mut detail = json!({
        "device_id": req.device_id,
        "driver": req.driver,
        "access_code_relayed": has_code,
    });
    if auto {
        detail["auto"] = json!(true);
    }
    let mut tx = app.db.write().await?;
    activity::record(
        &mut tx,
        Entry::new(actor, "printer.added", Outcome::Ok)
            .printer(&printer)
            .detail(detail),
    )
    .await?;
    let syncs = config::bump_and_build_syncs(&mut tx, &Target::Printer(printer.clone())).await?;
    let record = get_printer(&mut tx, &printer).await?;
    tx.commit().await?;
    config::send_syncs(app, syncs).await;
    Ok(Added {
        printer: record,
        access_code_relayed: has_code,
    })
}

/// A person's Rename (`PATCH /v1/printers/{printer_id}`).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    /// The new name: trimmed, 1 to 64 characters.
    pub name: String,
}

/// Rename a printer, as a person (printers-api spec, "Renaming a
/// printer"): one settings change of `identity.name`, the printer's one
/// display name, through the same service and rules as the person's
/// settings route (a version, the activity log, the `setup_changed`
/// logbook entry with its Undo, a fresh `config.sync`). Answers the
/// printer with its new name. An agent renames with
/// `update_printer_setup`, never through this.
pub async fn rename_printer(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    req: Rename,
) -> Result<PrinterRecord, ServiceError> {
    let name = printer_name(&req.name)?;
    let target = Target::Printer(printer.clone());
    let mut change = config::ChangeRequest::default();
    change
        .set
        .insert("identity.name".into(), Value::String(name));
    let changed = config::change_as_person(app, person, &target, &change).await?;
    setup::log_person_change(app, person, printer, &changed).await?;
    let mut tx = app.db.read().await?;
    let record = get_printer(&mut tx, printer).await?;
    tx.rollback().await?;
    Ok(record)
}

/// Remove a printer (human-only).The bridge is told with `printer.remove`
/// when it is connected; it also stops receiving the printer in
/// `config.sync`.
pub async fn remove_printer(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
) -> Result<bool, ServiceError> {
    // Removing a printer ends auto-approve on it (ADR-0047).
    crate::jobs::auto_approve::end(app, printer, crate::jobs::EndReason::PrinterRemoved).await?;
    // Read while the printer still has its settings.
    let lifetime = command_lifetime(app, printer).await;
    // No write transaction is open while the command is sent (see
    // `add_printer`).
    let mut tx = app.db.write().await?;
    let device = config::printer_device(&mut tx, printer).await?;
    sqlx::query("UPDATE printers SET removed_at = unixepoch() WHERE printer_id = ?")
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    network::forget_printer(printer);
    let relayed = app
        .relay
        .send_with_lifetime(
            &device,
            Some(printer),
            CommandBody::PrinterRemove(Empty {}),
            lifetime,
        )
        .await
        .is_ok();
    let mut tx = app.db.write().await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "printer.removed", Outcome::Ok)
            .printer(printer)
            .detail(json!({"relayed": relayed})),
    )
    .await?;
    let syncs = config::bump_and_build_syncs(&mut tx, &Target::Bridge(device)).await?;
    tx.commit().await?;
    config::send_syncs(app, syncs).await;
    Ok(relayed)
}

/// The printer's command lifetime, or `None` (the hub's default) when its
/// settings cannot be read: a stop or a removal is never held up by that.
async fn command_lifetime(app: &AppState, printer: &PrinterId) -> Option<std::time::Duration> {
    match jobs::ctx_of(app, printer).await {
        Ok(ctx) => ctx.map(|c| c.settings.command_lifetime()),
        Err(e) => {
            tracing::warn!(printer_id = %printer, error = %e, "no command lifetime for the printer; the hub's default applies");
            None
        }
    }
}

/// Stop Printer (human-only; Control class, always allowed): send
/// `printer.emergency_stop` to the printer's bridge at once.
pub async fn stop_printer(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
) -> Result<(), ServiceError> {
    // Sent at once, with no transaction open (the hub records the command
    // in its own write transaction); the activity entry follows.
    let mut tx = app.db.read().await?;
    let device = config::printer_device(&mut tx, printer).await?;
    tx.rollback().await?;
    let lifetime = command_lifetime(app, printer).await;
    let sent = app
        .relay
        .send_with_lifetime(
            &device,
            Some(printer),
            CommandBody::PrinterEmergencyStop(Empty {}),
            lifetime,
        )
        .await;
    let outcome = if sent.is_ok() {
        Outcome::Ok
    } else {
        Outcome::Error
    };
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(person), "printer.stop", outcome).printer(printer),
    )
    .await?;
    // Stop Printer ends auto-approve on it (ADR-0047), whether or not the
    // command reached the bridge.
    crate::jobs::auto_approve::end(app, printer, crate::jobs::EndReason::Stopped).await?;
    sent.map_err(|e| ServiceError::Unavailable(format!("{e}; use the printer's power switch")))
}

// --- Manual controls (jobs-api spec, "Printer controls") ---------------------

/// A heater a person or an agent may set by hand. There is no chamber
/// control in v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualHeater {
    /// A hot end; `index` picks which one.
    Nozzle,
    /// The heated bed.
    Bed,
}

impl From<ManualHeater> for Heater {
    fn from(h: ManualHeater) -> Heater {
        match h {
            ManualHeater::Nozzle => Heater::Nozzle,
            ManualHeater::Bed => Heater::Bed,
        }
    }
}

/// The highest heater index a request may name.
pub const MAX_HEATER_INDEX: u8 = 7;

/// `POST /v1/printers/{id}/temperature` and `set_temperature`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTemperatureRequest {
    /// Which heater.
    pub heater: ManualHeater,
    /// Which nozzle on a printer with several (default 0).
    #[serde(default)]
    pub index: u8,
    /// Target, °C; 0 turns the heater off.
    pub target_c: f64,
}

/// `POST /v1/printers/{id}/home` and `home`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeRequest {
    /// Axes to home: at least one, each at most once.
    pub axes: Vec<Axis>,
}

/// The longest jog on one axis, mm, either way, whatever the printer's
/// build volume (and the limit when its build volume is unknown).
pub const MAX_MOVE_MM: f64 = 500.0;

/// The fastest feed rate a jog may ask for, mm/min.
pub const MAX_MOVE_FEEDRATE_MM_MIN: f64 = 12_000.0;

/// `POST /v1/printers/{id}/move` and `move_axes`: a relative jog, mm.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveRequest {
    /// X distance, mm, + or -.
    #[serde(default)]
    pub x_mm: Option<f64>,
    /// Y distance, mm, + or -.
    #[serde(default)]
    pub y_mm: Option<f64>,
    /// Z distance, mm, + or -.
    #[serde(default)]
    pub z_mm: Option<f64>,
    /// Feed rate, mm/min; absent, the bridge's default.
    #[serde(default)]
    pub feedrate_mm_min: Option<f64>,
}

/// The command a manual control sent to the printer's bridge, once.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type")]
pub enum SentCommand {
    /// `printer.set_temperature`.
    #[serde(rename = "printer.set_temperature")]
    SetTemperature {
        /// The heater.
        heater: ManualHeater,
        /// Its index.
        index: u8,
        /// Target, °C.
        target_c: f64,
    },
    /// `printer.home`.
    #[serde(rename = "printer.home")]
    Home {
        /// The axes.
        axes: Vec<Axis>,
    },
    /// `printer.move`: a relative jog. Axes not moved are left out.
    #[serde(rename = "printer.move")]
    Move {
        /// X distance, mm.
        #[serde(skip_serializing_if = "Option::is_none")]
        x_mm: Option<f64>,
        /// Y distance, mm.
        #[serde(skip_serializing_if = "Option::is_none")]
        y_mm: Option<f64>,
        /// Z distance, mm.
        #[serde(skip_serializing_if = "Option::is_none")]
        z_mm: Option<f64>,
        /// Feed rate, mm/min; left out for the bridge's default.
        #[serde(skip_serializing_if = "Option::is_none")]
        feedrate_mm_min: Option<f64>,
    },
}

/// Set a heater's target (Heat / move class). The policy decides first:
/// the printer enabled and idle or paused, `heat` in its allowed remote
/// actions, the target within the heater's cap (an unknown cap refuses any
/// target above 0), and for an agent `control`, its allow-list and the kill
/// switch. A target of 0 turns the heater off: stop-direction, allowed in
/// any printer state (jobs-api spec, "Printer controls"). Refused: nothing
/// is sent. Allowed: `printer.set_temperature` goes to the bridge once,
/// with the printer's command lifetime, and its gate checks it again.
pub async fn set_temperature(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    req: SetTemperatureRequest,
) -> Result<SentCommand, ServiceError> {
    if req.index > MAX_HEATER_INDEX {
        return Err(ServiceError::BadRequest(format!(
            "index must be 0 to {MAX_HEATER_INDEX}"
        )));
    }
    if !req.target_c.is_finite() || req.target_c < 0.0 {
        return Err(ServiceError::BadRequest(
            "target_c must be a temperature in °C from 0 (off)".into(),
        ));
    }
    let action = Action::SetTemperature {
        heater: req.heater.into(),
        target_c: req.target_c,
    };
    let body = CommandBody::PrinterSetTemperature(SetTemperature {
        heater: req.heater.into(),
        index: req.index,
        target_c: req.target_c,
    });
    let sent = SentCommand::SetTemperature {
        heater: req.heater,
        index: req.index,
        target_c: req.target_c,
    };
    manual_control(
        app,
        who,
        printer,
        &action,
        body,
        sent,
        "printer.set_temperature",
    )
    .await
}

/// Home axes (Heat / move class). The policy decides first: the printer
/// enabled and idle or paused, `move` in its allowed remote actions, and
/// for an agent `control`, its allow-list and the kill switch. Refused:
/// nothing is sent. Allowed: `printer.home` goes to the bridge once, whose
/// gate checks it again.
pub async fn home(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    req: HomeRequest,
) -> Result<SentCommand, ServiceError> {
    if req.axes.is_empty() {
        return Err(ServiceError::BadRequest(
            "axes must name at least one axis".into(),
        ));
    }
    for (i, a) in req.axes.iter().enumerate() {
        if req.axes[..i].contains(a) {
            return Err(ServiceError::BadRequest(
                "axes must name each axis at most once".into(),
            ));
        }
    }
    let body = CommandBody::PrinterHome(Home {
        axes: req.axes.clone(),
    });
    let sent = SentCommand::Home { axes: req.axes };
    manual_control(app, who, printer, &Action::Home, body, sent, "printer.home").await
}

/// Jog axes by a relative distance (Heat / move class). The request must
/// fit first: at least one axis with a distance other than 0, each finite
/// and at most the printer's build volume on that axis either way (from its
/// effective settings), never more than [`MAX_MOVE_MM`]; a feed rate, if
/// given, above 0 and at most [`MAX_MOVE_FEEDRATE_MM_MIN`]. Otherwise a bad
/// request, and nothing is sent. Then the policy decides as for [`home`]:
/// the printer enabled and idle or paused, `move` in its allowed remote
/// actions, and for an agent `control`, its allow-list and the kill switch.
/// Allowed: `printer.move` goes to the bridge once, axes of 0 left out,
/// and its gate checks it again (the bridge refuses a printer whose motors
/// have no power).
pub async fn move_axes(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    req: MoveRequest,
) -> Result<SentCommand, ServiceError> {
    let axes = [("x_mm", req.x_mm), ("y_mm", req.y_mm), ("z_mm", req.z_mm)];
    for (name, v) in axes {
        if v.is_some_and(|v| !v.is_finite()) {
            return Err(ServiceError::BadRequest(format!(
                "{name} must be a distance in mm"
            )));
        }
    }
    // An axis of 0 does not move: it is left out of the command.
    let moved = |v: Option<f64>| v.filter(|v| *v != 0.0);
    let (x_mm, y_mm, z_mm) = (moved(req.x_mm), moved(req.y_mm), moved(req.z_mm));
    if x_mm.is_none() && y_mm.is_none() && z_mm.is_none() {
        return Err(ServiceError::BadRequest(
            "give a distance other than 0 for at least one of x_mm, y_mm and z_mm".into(),
        ));
    }
    if let Some(f) = req.feedrate_mm_min
        && !(f.is_finite() && f > 0.0 && f <= MAX_MOVE_FEEDRATE_MM_MIN)
    {
        return Err(ServiceError::BadRequest(format!(
            "feedrate_mm_min must be above 0 and at most {MAX_MOVE_FEEDRATE_MM_MIN} mm/min"
        )));
    }
    // The printer's build volume, when its settings know it; an unknown
    // printer is the policy's refusal below.
    let volume = jobs::ctx_of(app, printer)
        .await?
        .and_then(|ctx| refab_policy::printer_build_volume(&ctx.settings));
    let limits = match volume {
        Some(v) => [v.x, v.y, v.z].map(|l| l.min(MAX_MOVE_MM)),
        None => [MAX_MOVE_MM; 3],
    };
    for ((name, v), limit) in [("x_mm", x_mm), ("y_mm", y_mm), ("z_mm", z_mm)]
        .into_iter()
        .zip(limits)
    {
        if v.is_some_and(|v| v.abs() > limit) {
            let why = if volume.is_some() {
                "the printer's build volume on that axis"
            } else {
                "the most a jog may move"
            };
            return Err(ServiceError::BadRequest(format!(
                "{name} must be at most {limit} mm either way ({why})"
            )));
        }
    }
    let body = CommandBody::PrinterMove(Move {
        x_mm,
        y_mm,
        z_mm,
        feedrate_mm_min: req.feedrate_mm_min,
    });
    let sent = SentCommand::Move {
        x_mm,
        y_mm,
        z_mm,
        feedrate_mm_min: req.feedrate_mm_min,
    };
    manual_control(app, who, printer, &Action::Move, body, sent, "printer.move").await
}

/// The policy for `action` on `printer`, then `body` to its bridge once,
/// logged as `log_action`.
async fn manual_control(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    action: &Action,
    body: CommandBody,
    sent: SentCommand,
    log_action: &'static str,
) -> Result<SentCommand, ServiceError> {
    let actor = jobs::facts::actor(app, who).await?;
    // A network printer held for an identity check gets no heat or move
    // (printers-api spec, "A changed address"); turning a heater off is
    // stop-direction and goes ahead (safety policy, layer 1, check 4).
    let mut tx = app.db.read().await?;
    let held = network::identity_check(&mut tx, printer).await?;
    tx.rollback().await?;
    if held && !action.is_stop_direction() {
        let err = network::identity_refusal();
        activity::record_alone(
            &app.db,
            Entry::new(ActorRef::from(who), log_action, Outcome::Refused)
                .printer(printer)
                .detail(err.detail()),
        )
        .await?;
        return Err(err);
    }
    let ctx = jobs::ctx_of(app, printer).await?;
    let decision = jobs::decide(app, &actor, Some(printer), ctx.as_ref(), action).await?;
    if !decision.is_allow() {
        return Err(jobs::refusal(&decision));
    }
    let ctx = ctx.ok_or(ServiceError::NotFound("printer"))?;
    // One command lifetime: the printer's, as for the job runtime's
    // commands (jobs-api spec, "One command lifetime").
    let result = app
        .relay
        .send_with_lifetime(
            &ctx.device_id,
            Some(printer),
            body,
            Some(ctx.settings.command_lifetime()),
        )
        .await;
    let (outcome, detail) = match &result {
        Ok(()) => (Outcome::Ok, json!({ "sent": sent })),
        Err(e) => (
            Outcome::Error,
            json!({ "sent": sent, "reason": e.to_string() }),
        ),
    };
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(who), log_action, outcome)
            .printer(printer)
            .detail(detail),
    )
    .await?;
    result.map_err(|e| match e {
        relay::RelayError::NotConnected => ServiceError::Conflict {
            code: "bridge_offline",
            message: "the bridge is not connected; nothing was sent".into(),
        },
        relay::RelayError::Failed(why) => ServiceError::Unavailable(why),
    })?;
    Ok(sent)
}

/// Whether a reported state means the printer itself answered (its
/// `seen_at`): any state but `offline` and `error`.
fn answered(state: &PrinterState) -> bool {
    !matches!(state, PrinterState::Offline | PrinterState::Error { .. })
}

/// Replace the shadow of a bridge's printers from a `state.snapshot`
/// (ADR-0004). Printers of other bridges are ignored.
pub async fn apply_snapshot(
    tx: &mut Tx,
    device: &DeviceId,
    snapshot: &StateSnapshot,
) -> Result<(), ServiceError> {
    for p in &snapshot.printers {
        let owned: Option<(String,)> = sqlx::query_as(
            "SELECT printer_id FROM printers WHERE printer_id = ? AND device_id = ? AND removed_at IS NULL",
        )
        .bind(p.printer_id.as_str())
        .bind(device.as_str())
        .fetch_optional(&mut **tx)
        .await?;
        if owned.is_none() {
            continue;
        }
        sqlx::query(
            "INSERT INTO printer_shadow
                 (printer_id, state, local_settings, telemetry, job_id, updated_at, seen_at)
             VALUES (?, ?, ?, ?, ?, unixepoch(), CASE WHEN ? THEN unixepoch() END)
             ON CONFLICT (printer_id) DO UPDATE SET state = excluded.state,
                 local_settings = excluded.local_settings, telemetry = excluded.telemetry,
                 job_id = excluded.job_id, updated_at = excluded.updated_at,
                 seen_at = coalesce(excluded.seen_at, printer_shadow.seen_at)",
        )
        .bind(p.printer_id.as_str())
        .bind(json_text(&p.state)?)
        .bind(json_text(&p.local_settings)?)
        .bind(p.telemetry.as_ref().map(json_text).transpose()?)
        .bind(p.job_id.as_ref().map(|j| j.as_str()))
        .bind(answered(&p.state))
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// The logbook event a state change shows (`printer-logbook.md`, "What is
/// detected"): a runout pause (`filament_runout`), or an error while a
/// print was under way, a print the firmware stopped itself
/// (`firmware_stopped_print`). The same state reported again is no new
/// event. The detail holds the job and the driver's error code, never its
/// message.
pub fn state_event(
    before: Option<&PrinterState>,
    change: &PrinterStateChanged,
) -> Option<(&'static str, Value)> {
    let job = change.job_id.as_ref().map(|j| j.as_str());
    match (&change.state, before) {
        (
            PrinterState::Paused {
                reason: PauseReason::Runout,
            },
            before,
        ) if !matches!(
            before,
            Some(PrinterState::Paused {
                reason: PauseReason::Runout
            })
        ) =>
        {
            Some(("filament_runout", json!({"job_id": job})))
        }
        (
            PrinterState::Error { code, .. },
            Some(
                PrinterState::Preparing
                | PrinterState::Printing
                | PrinterState::Paused { .. }
                | PrinterState::Finishing,
            ),
        ) => Some((
            "firmware_stopped_print",
            json!({"job_id": job, "code": code}),
        )),
        _ => None,
    }
}

/// Record a `printer.state` change in the shadow, and the logbook event it
/// shows, if any (a runout, a print the firmware stopped).
pub async fn apply_state(
    tx: &mut Tx,
    printer: &PrinterId,
    change: &PrinterStateChanged,
    now: Timestamp,
) -> Result<(), ServiceError> {
    let before: Option<(Option<String>,)> =
        sqlx::query_as("SELECT state FROM printer_shadow WHERE printer_id = ?")
            .bind(printer.as_str())
            .fetch_optional(&mut **tx)
            .await?;
    let before: Option<PrinterState> = before
        .and_then(|(s,)| s)
        .and_then(|s| serde_json::from_str(&s).ok());
    if let Some((event, detail)) = state_event(before.as_ref(), change) {
        logbook::detected(tx, printer, event, detail, crate::db::ts(now)).await?;
    }
    sqlx::query(
        "INSERT INTO printer_shadow (printer_id, state, local_settings, job_id, updated_at, seen_at)
         VALUES (?, ?, '{\"allow_auto_approve\": false}', ?, unixepoch(),
                 CASE WHEN ? THEN unixepoch() END)
         ON CONFLICT (printer_id) DO UPDATE SET state = excluded.state, job_id = excluded.job_id,
             updated_at = excluded.updated_at,
             seen_at = coalesce(excluded.seen_at, printer_shadow.seen_at)",
    )
    .bind(printer.as_str())
    .bind(json_text(&change.state)?)
    .bind(change.job_id.as_ref().map(|j| j.as_str()))
    .bind(answered(&change.state))
    .execute(&mut **tx)
    .await?;
    Ok(())
}
