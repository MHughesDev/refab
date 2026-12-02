//! Fleet: bridges, printers and the shadow copy of each printer's state
//! (architecture "Responsibilities"; ADR-0004).
//!
//! A printer's access code is a secret (CLAUDE.md rule 5). It arrives once,
//! in the person's own request to add the printer, is relayed once to the
//! bridge inside `printer.add` (which stores it with DPAPI), and is dropped:
//! it is never written to the database, the activity log or a log line.

pub mod relay;

use refab_protocol::commands::{Connection, Empty, PrinterAdd};
use refab_protocol::events::{PrinterStateChanged, StateSnapshot};
use refab_protocol::{AccountId, CommandBody, DeviceId, DriverName, PrinterId, Secret};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::HumanUser;
use crate::config::{self, Target};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::ids;
use crate::state::AppState;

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

/// Store a newly paired bridge (called by the Device Hub's pairing, M1-08).
pub async fn create_device(
    tx: &mut Tx,
    account: &AccountId,
    name: &str,
    public_key: Option<&str>,
) -> Result<DeviceId, ServiceError> {
    let device = ids::device();
    sqlx::query(
        "INSERT INTO devices (account_id, device_id, name, public_key) VALUES ($1, $2, $3, $4)",
    )
    .bind(account.as_str())
    .bind(device.as_str())
    .bind(name)
    .bind(public_key)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_layers (account_id, scope, scope_id) VALUES ($1, 'bridge', $2)",
    )
    .bind(account.as_str())
    .bind(device.as_str())
    .execute(&mut **tx)
    .await?;
    activity::record(
        tx,
        account,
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
    sqlx::query("UPDATE devices SET online = $2, last_seen_at = now() WHERE device_id = $1")
        .bind(device.as_str())
        .bind(online)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The account's bridges.
pub async fn list_devices(tx: &mut Tx) -> Result<Vec<DeviceRecord>, ServiceError> {
    type Row = (String, String, bool, Option<i64>, bool, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT device_id, name, online, extract(epoch FROM last_seen_at)::bigint,
                revoked_at IS NOT NULL, config_version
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
}

type PrinterRow = (
    String,
    String,
    String,
    String,
    Value,
    Option<String>,
    Option<Value>,
    Option<Value>,
    Option<Value>,
);

macro_rules! printer_select {
    ($rest:literal) => {
        concat!(
            "SELECT p.printer_id, p.device_id, p.name, p.driver, p.connection, p.discovery_key,
                    s.state, s.local_settings, s.telemetry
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
    ) = r;
    PrinterRecord {
        printer_id,
        device_id,
        name,
        driver,
        connection,
        discovery_key,
        state,
        local_settings,
        telemetry,
    }
}

/// The account's printers.
pub async fn list_printers(tx: &mut Tx) -> Result<Vec<PrinterRecord>, ServiceError> {
    let rows: Vec<PrinterRow> =
        sqlx::query_as(printer_select!("ORDER BY p.created_at, p.printer_id"))
            .fetch_all(&mut **tx)
            .await?;
    Ok(rows.into_iter().map(printer_from_row).collect())
}

/// One printer.
pub async fn get_printer(tx: &mut Tx, printer: &PrinterId) -> Result<PrinterRecord, ServiceError> {
    let row: Option<PrinterRow> = sqlx::query_as(printer_select!("AND p.printer_id = $1"))
        .bind(printer.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    row.map(printer_from_row)
        .ok_or(ServiceError::NotFound("printer"))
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

/// Add a printer to a bridge (human-only: the request may carry a secret).
/// The printer is stored only if `printer.add` reached the bridge's session;
/// otherwise nothing is stored and the person enters the code again later.
pub async fn add_printer(
    app: &AppState,
    human: &HumanUser,
    req: AddPrinter,
) -> Result<Added, ServiceError> {
    let account = human.account_id();
    let name = req.name.trim().to_owned();
    if !(1..=64).contains(&name.chars().count()) {
        return Err(ServiceError::BadRequest(
            "name must be 1 to 64 characters".into(),
        ));
    }
    let mut tx = app.db.tenant(account).await?;
    let device: Option<(String,)> =
        sqlx::query_as("SELECT device_id FROM devices WHERE device_id = $1 AND revoked_at IS NULL")
            .bind(req.device_id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    device.ok_or(ServiceError::NotFound("bridge"))?;

    let printer = ids::printer();
    let connection = serde_json::to_value(&req.connection).map_err(ServiceError::internal)?;
    sqlx::query(
        "INSERT INTO printers (account_id, printer_id, device_id, name, driver, connection, discovery_key)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(account.as_str())
    .bind(printer.as_str())
    .bind(req.device_id.as_str())
    .bind(&name)
    .bind(req.driver.as_str())
    .bind(&connection)
    .bind(req.discovery_key.as_deref())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_layers (account_id, scope, scope_id) VALUES ($1, 'printer', $2)",
    )
    .bind(account.as_str())
    .bind(printer.as_str())
    .execute(&mut *tx)
    .await?;

    let code = req.access_code;
    let has_code = code.is_some();
    let body = CommandBody::PrinterAdd(PrinterAdd {
        name: name.clone(),
        driver: req.driver.clone(),
        connection: req.connection.clone(),
        access_code: code.clone(),
        discovery_key: req.discovery_key.clone(),
    });
    // The relay consumes `body`; `code` goes to the secret store below (the
    // cloud's drops it) and is never bound into a query or a log line.
    if let Err(e) = app
        .relay
        .send(account, &req.device_id, Some(&printer), body)
        .await
    {
        tx.rollback().await?;
        activity::record_alone(
            &app.db,
            account,
            Entry::new(ActorRef::from(human), "printer.add_failed", Outcome::Error)
                .detail(json!({"device_id": req.device_id, "reason": e.to_string()})),
        )
        .await?;
        return Err(ServiceError::Conflict {
            code: "bridge_offline",
            message: "the bridge is not connected; nothing was stored, try again when it is online"
                .into(),
        });
    }
    if let Some(code) = code {
        app.secrets
            .keep_access_code(account, &printer, code)
            .await
            .map_err(|e| ServiceError::Unavailable(e.to_string()))?;
    }
    activity::record(
        &mut tx,
        account,
        Entry::new(ActorRef::from(human), "printer.added", Outcome::Ok)
            .printer(&printer)
            .detail(json!({
                "device_id": req.device_id,
                "driver": req.driver,
                "access_code_relayed": has_code,
            })),
    )
    .await?;
    let syncs =
        config::bump_and_build_syncs(&mut tx, account, &Target::Printer(printer.clone())).await?;
    let record = get_printer(&mut tx, &printer).await?;
    tx.commit().await?;
    config::send_syncs(app, account, syncs).await;
    Ok(Added {
        printer: record,
        access_code_relayed: has_code,
    })
}

/// Remove a printer (human-only). The bridge is told with `printer.remove`
/// when it is connected; it also stops receiving the printer in
/// `config.sync`.
pub async fn remove_printer(
    app: &AppState,
    human: &HumanUser,
    printer: &PrinterId,
) -> Result<bool, ServiceError> {
    let account = human.account_id();
    let mut tx = app.db.tenant(account).await?;
    let device = config::printer_device(&mut tx, printer).await?;
    sqlx::query("UPDATE printers SET removed_at = now() WHERE printer_id = $1")
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await?;
    let relayed = app
        .relay
        .send(
            account,
            &device,
            Some(printer),
            CommandBody::PrinterRemove(Empty {}),
        )
        .await
        .is_ok();
    activity::record(
        &mut tx,
        account,
        Entry::new(ActorRef::from(human), "printer.removed", Outcome::Ok)
            .printer(printer)
            .detail(json!({"relayed": relayed})),
    )
    .await?;
    let syncs = config::bump_and_build_syncs(&mut tx, account, &Target::Bridge(device)).await?;
    tx.commit().await?;
    config::send_syncs(app, account, syncs).await;
    Ok(relayed)
}

/// Stop Printer (human-only; Control class, always allowed): send
/// `printer.emergency_stop` to the printer's bridge at once.
pub async fn stop_printer(
    app: &AppState,
    human: &HumanUser,
    printer: &PrinterId,
) -> Result<(), ServiceError> {
    let account = human.account_id();
    let mut tx = app.db.tenant(account).await?;
    let device = config::printer_device(&mut tx, printer).await?;
    let sent = app
        .relay
        .send(
            account,
            &device,
            Some(printer),
            CommandBody::PrinterEmergencyStop(Empty {}),
        )
        .await;
    let outcome = if sent.is_ok() {
        Outcome::Ok
    } else {
        Outcome::Error
    };
    activity::record(
        &mut tx,
        account,
        Entry::new(ActorRef::from(human), "printer.stop", outcome).printer(printer),
    )
    .await?;
    tx.commit().await?;
    sent.map_err(|e| ServiceError::Unavailable(format!("{e}; use the printer's power switch")))
}

/// Replace the shadow of a bridge's printers from a `state.snapshot`
/// (ADR-0004). Printers of other bridges are ignored.
pub async fn apply_snapshot(
    tx: &mut Tx,
    account: &AccountId,
    device: &DeviceId,
    snapshot: &StateSnapshot,
) -> Result<(), ServiceError> {
    for p in &snapshot.printers {
        let owned: Option<(String,)> = sqlx::query_as(
            "SELECT printer_id FROM printers WHERE printer_id = $1 AND device_id = $2 AND removed_at IS NULL",
        )
        .bind(p.printer_id.as_str())
        .bind(device.as_str())
        .fetch_optional(&mut **tx)
        .await?;
        if owned.is_none() {
            continue;
        }
        sqlx::query(
            "INSERT INTO printer_shadow (account_id, printer_id, state, local_settings, telemetry, job_id, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, now())
             ON CONFLICT (printer_id) DO UPDATE SET state = EXCLUDED.state,
                 local_settings = EXCLUDED.local_settings, telemetry = EXCLUDED.telemetry,
                 job_id = EXCLUDED.job_id, updated_at = now()",
        )
        .bind(account.as_str())
        .bind(p.printer_id.as_str())
        .bind(serde_json::to_value(&p.state).map_err(ServiceError::internal)?)
        .bind(serde_json::to_value(&p.local_settings).map_err(ServiceError::internal)?)
        .bind(p.telemetry.as_ref().map(serde_json::to_value).transpose().map_err(ServiceError::internal)?)
        .bind(p.job_id.as_ref().map(|j| j.as_str()))
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Record a `printer.state` change in the shadow.
pub async fn apply_state(
    tx: &mut Tx,
    account: &AccountId,
    printer: &PrinterId,
    change: &PrinterStateChanged,
) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO printer_shadow (account_id, printer_id, state, local_settings, job_id, updated_at)
         VALUES ($1, $2, $3, '{\"allow_auto_approve\": false}'::jsonb, $4, now())
         ON CONFLICT (printer_id) DO UPDATE SET state = EXCLUDED.state, job_id = EXCLUDED.job_id, updated_at = now()",
    )
    .bind(account.as_str())
    .bind(printer.as_str())
    .bind(serde_json::to_value(&change.state).map_err(ServiceError::internal)?)
    .bind(change.job_id.as_ref().map(|j| j.as_str()))
    .execute(&mut **tx)
    .await?;
    Ok(())
}
