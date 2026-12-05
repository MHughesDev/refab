//! Printers added as they are found (W-09, ADR-0058, and W-11, ADR-0060;
//! `desktop-app.md`, "First run"; `configuration.md`, "First run":
//! `printers.auto_add`, called `printers.auto_add_usb` before W-11).
//!
//! The bridge reports its USB serial ports (`printer.discovered`, no
//! `command_id`) when the list changes and after each connection; listing
//! opens no port. For each USB port reported with a driver and as a
//! printer board (`printer_board: true`: its USB IDs are on the USB
//! driver's list, so a phone's modem port or another serial device is
//! never added by itself, only listed for `Add printer`), while the
//! switch is on, the server adds the printer itself when no printer of the
//! install uses the port on that bridge, the port was never added by itself
//! before (so a printer the person removed is never added back), and no
//! printer on that bridge is busy (a job on it, or printing, paused,
//! preparing, finishing, busy or heating). A port found while the bridge is
//! busy waits, and is tried again every [`RETRY_EVERY`].
//!
//! The add is exactly `Add printer`'s (`printer.add` with the port at
//! 115200 baud, no access code, `always_ask`), logged as `printer.added`
//! with the actor `system` and `{"auto": true}`. Nothing else is sent: the
//! bridge's own read-only detection follows, as for any add. The printer is
//! named first by what its port reports, then once by the model its
//! firmware reports (`machine_type`) unless someone named it meanwhile. The
//! notice `Added <name>` goes out once: with the model's name, or after
//! [`NOTICE_AFTER_S`] with the first name.
//!
//! **Network printers that need no key** (W-11): with the same switch on, a
//! report found by mDNS, checked by the bridge's read-only request, that
//! needs no key, with a network driver and an address ([`is_keyless_network`])
//! is added the same way, by the same rules (never twice, never while the
//! bridge is busy), through `Add printer`'s network path: `printer.add` with
//! that address and no key, and the bridge's check. Its temperature limits
//! stay unknown until a person's `Looks right`. A printer that needs a key,
//! a typed address or a probe's answer is never added by itself. So that
//! the PC finds them, the server asks each connected bridge that looks on
//! the network for a read-only `discovery.scan` [`FIRST_SCAN_AFTER`] after
//! it connects and every [`SCAN_EVERY`] while the switch is on.
//!
//! The switch: `GET /v1/printers/auto-add` → `{enabled}` and
//! `PUT /v1/printers/auto-add` `{enabled}` → `{enabled}` (logged
//! `printers.auto_add_changed`), tray only and human only (a phone gets
//! `403 tray_only`, an agent `403 human_only`, each logged). No tool
//! reaches them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use refab_policy::HumanOnlyAction;
use refab_protocol::commands::Connection;
use refab_protocol::events::{
    CapabilitiesReport, DiscoverySource, PrinterDiscovered, TransportKind,
};
use refab_protocol::{BridgeBody, DeviceId, PrinterId};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::tray_only;
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::hub::{Hub, LiveEvent};
use crate::notifications::{self, EventKind, NewEvent};
use crate::principal::Person;
use crate::state::AppState;

/// How often a port that waited for a busy bridge, and the notices still
/// owed, are looked at again.
pub const RETRY_EVERY: Duration = Duration::from_secs(10);

/// How long the notice waits for the model's name (seconds).
pub const NOTICE_AFTER_S: i64 = 15;

/// How long after a bridge connects the server first looks on the network
/// (W-11).
pub const FIRST_SCAN_AFTER: Duration = Duration::from_secs(30);

/// How often the server looks on the network again (W-11).
pub const SCAN_EVERY: Duration = Duration::from_secs(10 * 60);

/// The printer states during which nothing new is added on that bridge.
const BUSY_STATES: &[&str] = &["preparing", "printing", "paused", "finishing", "busy"];

/// The switch `printers.auto_add` (on by default; the same stored row as
/// `printers.auto_add_usb` before W-11).
pub async fn enabled(app: &AppState) -> Result<bool, ServiceError> {
    let mut tx = app.db.read().await?;
    let row: Option<(i64,)> = sqlx::query_as("SELECT enabled FROM usb_auto_add WHERE id = 1")
        .fetch_optional(&mut *tx)
        .await?;
    tx.rollback().await?;
    Ok(row.is_none_or(|(on,)| on != 0))
}

/// Set the switch (a person at the PC; the route checked that).
pub async fn set_enabled(app: &AppState, person: &Person, on: bool) -> Result<(), ServiceError> {
    let mut tx = app.db.write().await?;
    sqlx::query(
        "INSERT INTO usb_auto_add (id, enabled, changed_at) VALUES (1, ?, unixepoch())
         ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled, changed_at = excluded.changed_at",
    )
    .bind(i64::from(on))
    .execute(&mut *tx)
    .await?;
    activity::record(
        &mut tx,
        Entry::new(
            ActorRef::from(person),
            "printers.auto_add_changed",
            Outcome::Ok,
        )
        .detail(json!({"enabled": on})),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Whether a report is a USB port this module may add: USB, with a driver
/// and a port, reported as a printer board (a phone's modem port is not;
/// a report from an older bridge, without `printer_board`, is not either),
/// not a probe's answer and not found on the network.
pub fn is_usb_port(d: &PrinterDiscovered) -> bool {
    d.transport == TransportKind::Usb
        && d.command_id.is_none()
        && !matches!(
            d.source,
            Some(DiscoverySource::Mdns | DiscoverySource::Typed)
        )
        && d.driver.is_some()
        && d.printer_board == Some(true)
        && d.address.as_deref().is_some_and(|a| !a.trim().is_empty())
}

/// Whether a report is a network printer this module may add (W-11):
/// found by mDNS (never a typed address or a probe's answer), checked by
/// the bridge's read-only request, needing no key, with a network driver
/// and an address.
pub fn is_keyless_network(d: &PrinterDiscovered) -> bool {
    d.transport == TransportKind::Network
        && d.command_id.is_none()
        && d.source == Some(DiscoverySource::Mdns)
        && d.checked == Some(true)
        && d.needs_key == Some(false)
        && d.driver
            .as_ref()
            .is_some_and(|v| super::network::NETWORK_DRIVERS.contains(&v.as_str()))
        && d.address
            .as_deref()
            .and_then(super::network::split_address)
            .is_some()
}

/// The name a printer is added with: the model or the name the printer (or
/// its USB port) reports, else `USB printer on COM3` or `Network printer at
/// 192.168.1.40`; 1–64 characters.
pub fn first_name(d: &PrinterDiscovered) -> String {
    let reported = [d.model.as_deref(), d.name.as_deref()]
        .into_iter()
        .flatten()
        .map(clean)
        .find(|n| !n.is_empty());
    let name = reported.unwrap_or_else(|| match d.transport {
        TransportKind::Network => {
            let addr = d.address.as_deref().unwrap_or("").trim();
            let host = super::network::split_address(addr).map_or(addr.to_owned(), |(h, _)| h);
            format!("Network printer at {host}")
        }
        _ => format!(
            "USB printer on {}",
            d.address.as_deref().unwrap_or("USB").trim()
        ),
    });
    name.chars().take(64).collect()
}

/// Control characters out, spaces trimmed.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `base`, or `base (2)`, `base (3)`, … — the first that none of `taken`
/// is (compared without case or surrounding spaces); at most 64 characters.
pub fn unique_name(base: &str, taken: &[String]) -> String {
    let used = |n: &str| {
        taken
            .iter()
            .any(|t| t.trim().eq_ignore_ascii_case(n.trim()))
    };
    let base: String = base.chars().take(64).collect();
    if !used(&base) {
        return base;
    }
    for n in 2.. {
        let suffix = format!(" ({n})");
        let keep = 64usize.saturating_sub(suffix.chars().count());
        let candidate: String = base.chars().take(keep).collect::<String>() + &suffix;
        if !used(&candidate) {
            return candidate;
        }
    }
    unreachable!("some suffix is free")
}

/// The server's side: what it saw and what waits.
pub struct AutoAdd {
    app: AppState,
    /// Ports seen while their bridge was busy, tried again later.
    waiting: Mutex<HashMap<(String, String), (DeviceId, PrinterDiscovered)>>,
}

impl AutoAdd {
    /// Over `app`'s database and bridges.
    pub fn new(app: &AppState) -> Arc<AutoAdd> {
        Arc::new(AutoAdd {
            app: app.clone(),
            waiting: Mutex::new(HashMap::new()),
        })
    }

    fn waiting(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<(String, String), (DeviceId, PrinterDiscovered)>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ports waiting for their bridge to be idle (tests).
    pub fn waiting_count(&self) -> usize {
        self.waiting().len()
    }

    /// One report from the hub's fan-out.
    pub async fn handle(&self, event: LiveEvent) {
        let LiveEvent::Bridge {
            device_id,
            printer_id,
            body,
            ..
        } = event
        else {
            return;
        };
        let outcome = match body {
            // A USB port the bridge reports (its watch, or a scan), or a
            // checked keyless network printer it found by mDNS (W-11); never
            // a `discovery.probe`'s answer (`command_id`).
            BridgeBody::PrinterDiscovered(d)
                if d.command_id.is_none() && (is_usb_port(&d) || is_keyless_network(&d)) =>
            {
                self.consider(&device_id, d).await.map(drop)
            }
            BridgeBody::PrinterCapabilities(report) => match printer_id {
                Some(p) => self.name_by_model(&p, &report).await,
                None => Ok(()),
            },
            _ => Ok(()),
        };
        if let Err(e) = outcome {
            tracing::warn!(error = %e, "adding a printer by itself");
        }
    }

    /// Try the waiting ports again, and send the notices owed.
    pub async fn tick(&self) {
        let waiting: Vec<(DeviceId, PrinterDiscovered)> =
            self.waiting().values().cloned().collect();
        for (device, found) in waiting {
            if let Err(e) = self.consider(&device, found).await {
                tracing::warn!(error = %e, "adding a waiting printer by itself");
            }
        }
        if let Err(e) = self.overdue_notices().await {
            tracing::warn!(error = %e, "the notice of a printer added by itself");
        }
    }

    /// Add `found` on `device` if every rule holds. Answers the printer
    /// added, if any.
    pub async fn consider(
        &self,
        device: &DeviceId,
        found: PrinterDiscovered,
    ) -> Result<Option<PrinterId>, ServiceError> {
        let key = (device.to_string(), found.discovery_key.clone());
        if !enabled(&self.app).await? || !(is_usb_port(&found) || is_keyless_network(&found)) {
            self.waiting().remove(&key);
            return Ok(None);
        }
        let mut tx = self.app.db.read().await?;
        let before: Option<(String,)> = sqlx::query_as(
            "SELECT printer_id FROM usb_auto_added WHERE device_id = ? AND discovery_key = ?",
        )
        .bind(device.as_str())
        .bind(&found.discovery_key)
        .fetch_optional(&mut *tx)
        .await?;
        let printers = super::list_printers(&mut tx).await?;
        tx.rollback().await?;
        // Added by itself once already: never again.
        if before.is_some() {
            self.waiting().remove(&key);
            return Ok(None);
        }
        // A printer of the install already uses the port.
        let mut entry = vec![super::discovery::found_from(device, found.clone())];
        super::discovery::mark_added(&self.app, &mut entry).await?;
        if entry[0].added_printer_id.is_some() {
            self.waiting().remove(&key);
            return Ok(None);
        }
        // Never while a printer on that bridge is busy: try again later.
        if self.bridge_busy(device, &printers).await? {
            tracing::info!(device_id = %device, address = ?found.address, "a printer waits: a printer on this PC is busy");
            self.waiting().insert(key, (device.clone(), found));
            return Ok(None);
        }
        self.waiting().remove(&key);
        let (Some(driver), Some(address)) = (found.driver.clone(), found.address.clone()) else {
            return Ok(None);
        };
        let connection = if found.transport == TransportKind::Network {
            // No key, the address the bridge found and checked; the
            // network add needs that recent checked entry.
            let Some((host, port)) = super::network::split_address(address.trim()) else {
                return Ok(None);
            };
            super::network::remember(&[super::discovery::found_from(device, found.clone())]);
            Connection::Network {
                host,
                port: Some(port),
                tls: false,
            }
        } else {
            Connection::Usb {
                port: address.trim().to_owned(),
                baud: Some(super::discovery::USB_BAUD),
            }
        };
        let taken: Vec<String> = printers.iter().map(|p| p.name.clone()).collect();
        let name = unique_name(&first_name(&found), &taken);
        let req = super::AddPrinter {
            device_id: device.clone(),
            name: name.clone(),
            driver,
            connection,
            access_code: None,
            discovery_key: Some(found.discovery_key.clone()),
        };
        let added = match super::add_marked(&self.app, ActorRef::system(), req, true).await {
            Ok(a) => a,
            Err(e) => {
                let e = e.into_service();
                tracing::info!(device_id = %device, error = %e, "a printer was not added by itself");
                return Ok(None);
            }
        };
        let printer =
            PrinterId::parse(&added.printer.printer_id).map_err(ServiceError::internal)?;
        let mut tx = self.app.db.write().await?;
        sqlx::query(
            "INSERT OR IGNORE INTO usb_auto_added
                 (device_id, discovery_key, printer_id, first_name, created_at)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(device.as_str())
        .bind(&found.discovery_key)
        .bind(printer.as_str())
        .bind(&name)
        .bind(self.app.clock.now().unix_seconds())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        tracing::info!(printer_id = %printer, "a printer was added by itself");
        Ok(Some(printer))
    }

    /// A printer on `device` is busy: a job on it, a busy state, or a heater
    /// with a target above 0.
    async fn bridge_busy(
        &self,
        device: &DeviceId,
        printers: &[super::PrinterRecord],
    ) -> Result<bool, ServiceError> {
        let on_bridge: Vec<&super::PrinterRecord> = printers
            .iter()
            .filter(|p| p.device_id == device.as_str())
            .collect();
        for p in &on_bridge {
            let state = p
                .state
                .as_ref()
                .and_then(|s| s.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if BUSY_STATES.contains(&state) {
                return Ok(true);
            }
            let heating = p
                .telemetry
                .as_ref()
                .and_then(|t| t.get("temps"))
                .and_then(Value::as_array)
                .is_some_and(|temps| {
                    temps.iter().any(|t| {
                        t.get("target_c")
                            .and_then(Value::as_f64)
                            .is_some_and(|c| c > 0.0)
                    })
                });
            if heating {
                return Ok(true);
            }
        }
        if on_bridge.is_empty() {
            return Ok(false);
        }
        let mut tx = self.app.db.read().await?;
        // A job on a printer of that bridge that is not waiting or final.
        let (jobs,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM jobs j JOIN printers p ON p.printer_id = j.printer_id
             WHERE p.device_id = ? AND p.removed_at IS NULL
               AND j.state IN ('delivering', 'awaiting_bed_clear', 'starting', 'printing', 'paused')",
        )
            .bind(device.as_str())
            .fetch_one(&mut *tx)
            .await?;
        tx.rollback().await?;
        Ok(jobs > 0)
    }

    /// The first capabilities of a printer added by itself: named once by
    /// the model its firmware reports, unless someone named it meanwhile;
    /// then the notice.
    pub async fn name_by_model(
        &self,
        printer: &PrinterId,
        report: &CapabilitiesReport,
    ) -> Result<(), ServiceError> {
        let mut tx = self.app.db.read().await?;
        let row: Option<(String, i64)> =
            sqlx::query_as("SELECT first_name, named FROM usb_auto_added WHERE printer_id = ?")
                .bind(printer.as_str())
                .fetch_optional(&mut *tx)
                .await?;
        tx.rollback().await?;
        let Some((first, 0)) = row else {
            return Ok(());
        };
        let Some(model) = report
            .machine_type
            .as_deref()
            .map(clean)
            .filter(|m| !m.is_empty())
        else {
            return Ok(());
        };
        let mut tx = self.app.db.write().await?;
        // Someone named it (a person's or an agent's `identity.name`), or
        // its first name changed: leave it.
        let current: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT p.name, json_extract(l.settings, '$.\"identity.name\"')
             FROM printers p LEFT JOIN settings_layers l
               ON l.scope = 'printer' AND l.scope_id = p.printer_id
             WHERE p.printer_id = ? AND p.removed_at IS NULL",
        )
        .bind(printer.as_str())
        .fetch_optional(&mut *tx)
        .await?;
        let untouched = current
            .as_ref()
            .is_some_and(|(name, set)| set.is_none() && *name == first);
        if untouched {
            let names: Vec<(String,)> = sqlx::query_as(concat!(
                "SELECT ",
                super::display_name_sql!(),
                " FROM printers p WHERE p.removed_at IS NULL AND p.printer_id != ?"
            ))
            .bind(printer.as_str())
            .fetch_all(&mut *tx)
            .await?;
            let taken: Vec<String> = names.into_iter().map(|(n,)| n).collect();
            let name = unique_name(&model, &taken);
            sqlx::query("UPDATE printers SET name = ? WHERE printer_id = ?")
                .bind(&name)
                .bind(printer.as_str())
                .execute(&mut *tx)
                .await?;
            activity::record(
                &mut tx,
                Entry::new(ActorRef::system(), "printer.named_by_model", Outcome::Ok)
                    .printer(printer)
                    .detail(json!({"model": model})),
            )
            .await?;
        }
        sqlx::query("UPDATE usb_auto_added SET named = 1 WHERE printer_id = ?")
            .bind(printer.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.notice(printer).await
    }

    /// The `Added <name>` notice, once per printer.
    async fn notice(&self, printer: &PrinterId) -> Result<(), ServiceError> {
        let mut tx = self.app.db.write().await?;
        let done = sqlx::query(
            "UPDATE usb_auto_added SET noticed = 1 WHERE printer_id = ? AND noticed = 0",
        )
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let record = if done > 0 {
            super::get_printer(&mut tx, printer).await.ok()
        } else {
            None
        };
        tx.commit().await?;
        if let Some(record) = record {
            let mut event =
                NewEvent::new(EventKind::PrinterChanged, format!("Added {}", record.name)).detail(
                    "Refab added this printer by itself. Rename it in Printers if you like.",
                );
            event.printer_id = Some(printer.clone());
            notifications::notify(&self.app, event).await;
        }
        Ok(())
    }

    /// Notices still owed after [`NOTICE_AFTER_S`]: with the first name.
    async fn overdue_notices(&self) -> Result<(), ServiceError> {
        let cutoff = self.app.clock.now().unix_seconds() - NOTICE_AFTER_S;
        let mut tx = self.app.db.read().await?;
        let owed: Vec<(String,)> = sqlx::query_as(
            "SELECT printer_id FROM usb_auto_added WHERE noticed = 0 AND created_at <= ?",
        )
        .bind(cutoff)
        .fetch_all(&mut *tx)
        .await?;
        tx.rollback().await?;
        for (id,) in owed {
            if let Ok(p) = PrinterId::parse(&id) {
                self.notice(&p).await?;
            }
        }
        Ok(())
    }
}

/// Start following `hub`'s reports (the server's start), and the server's
/// own look on the network ([`look_on_the_network`]).
pub fn start(app: &AppState, hub: &Arc<Hub>) -> Arc<AutoAdd> {
    let me = AutoAdd::new(app);
    let mut live = hub.subscribe();
    let task = me.clone();
    tokio::spawn(look_on_the_network(app.clone(), hub.clone()));
    tokio::spawn(async move {
        let mut every = tokio::time::interval(RETRY_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                event = live.recv() => match event {
                    Ok(event) => task.handle(event).await,
                    Err(RecvError::Lagged(n)) => {
                        tracing::debug!(missed = n, "adding USB printers fell behind the hub's reports");
                    }
                    Err(RecvError::Closed) => return,
                },
                _ = every.tick() => task.tick().await,
            }
        }
    });
    me
}

/// The bridges to ask for a network scan now: each connected one that looks
/// on the network, [`FIRST_SCAN_AFTER`] after it connected (as first seen
/// here) and then every [`SCAN_EVERY`]. `last` keeps, per bridge, when it
/// was first seen or last scanned and whether it was scanned yet; bridges
/// gone are forgotten, so a reconnect counts as new.
pub fn due_scans(
    last: &mut HashMap<String, (std::time::Instant, bool)>,
    connected: &[String],
    now: std::time::Instant,
) -> Vec<String> {
    last.retain(|d, _| connected.contains(d));
    let mut due = Vec::new();
    for d in connected {
        let (at, scanned) = *last.entry(d.clone()).or_insert((now, false));
        let wait = if scanned {
            SCAN_EVERY
        } else {
            FIRST_SCAN_AFTER
        };
        if now.duration_since(at) >= wait {
            last.insert(d.clone(), (now, true));
            due.push(d.clone());
        }
    }
    due
}

/// The server's own look on the network (W-11): while `printers.auto_add`
/// is on, a read-only `discovery.scan` of each connected bridge that looks
/// on the network ([`due_scans`]). The scan's reports reach [`AutoAdd`]
/// through the hub.
async fn look_on_the_network(app: AppState, hub: Arc<Hub>) {
    let mut last = HashMap::new();
    let mut every = tokio::time::interval(Duration::from_secs(10));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let connected: Vec<String> = hub
            .sessions()
            .into_iter()
            .map(|s| s.device_id)
            .filter(|d| hub.has_capability(d, "network"))
            .map(|d| d.to_string())
            .collect();
        let due = due_scans(&mut last, &connected, std::time::Instant::now());
        if due.is_empty() || !enabled(&app).await.unwrap_or(false) {
            continue;
        }
        for device in due {
            let Ok(device) = DeviceId::parse(&device) else {
                continue;
            };
            if let Err(e) = super::discovery::scan_by_itself(&app, &device).await {
                tracing::info!(device_id = %device, error = %e, "the network scan for new printers");
            }
        }
    }
}

// ------------------------------------------------------------ the switch

/// The routes, registered by `http::router`.
pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/printers/auto-add", get(read).put(write))
}

type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    enabled: bool,
}

async fn read(State(app): State<AppState>, person: Person) -> Result<Json<Value>, ApiError> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::AutoAddPrinters,
        "GET /v1/printers/auto-add",
    )
    .await?;
    Ok(Json(json!({"enabled": enabled(&app).await?})))
}

async fn write(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<Switch>,
) -> Result<Json<Value>, ApiError> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::AutoAddPrinters,
        "PUT /v1/printers/auto-add",
    )
    .await?;
    let Json(req) = body?;
    set_enabled(&app, &person, req.enabled).await?;
    Ok(Json(json!({"enabled": req.enabled})))
}
