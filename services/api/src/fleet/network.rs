//! Network printers on the server (printers-api spec, "Network printers
//! (M2)"; ADR-0045): the address rules at save, probing an address a person
//! typed, adding one with its key and the bridge's check, replacing the key,
//! a person's address change, and the identity hold.
//!
//! The key is the printer's access code (CLAUDE.md rule 5). It arrives in
//! a person's request, is relayed once inside `printer.add` or
//! `printer.update`, and is dropped: never stored, logged or answered. No
//! route here is reachable with an agent credential (rule 6), and no tool
//! takes an address or a key.
//!
//! Two things are kept in memory only, as the server runs: what the bridges
//! found in the last 10 minutes (the "probe before save" rule) and a scan's
//! `address_changed_to` offers. Both are facts the bridge can report again
//! at any time. The identity hold is durable: it is read from the activity
//! log (`printer.identity_changed` after the last
//! `printer.identity_confirmed`), so a restart never lifts it.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{post, put};
use axum::{Json, Router};
use refab_protocol::commands::{Connection, DiscoveryProbe, Empty, PrinterAdd, PrinterUpdate};
use refab_protocol::events::PrinterDiscovered;
use refab_protocol::{
    AckStatus, BridgeBody, CommandBody, DeviceId, DriverName, MessageId, Outcome, PrinterId, Secret,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use super::discovery::FoundPrinter;
use crate::activity::{self, ActorRef, Entry, Outcome as Logged};
use crate::config::{self, Target};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::hub::{Delivery, DispatchError, LiveEvent};
use crate::principal::Person;
use crate::state::AppState;

/// How long a scan or probe entry counts as recent (spec: 10 minutes).
pub const PROBE_FRESH: Duration = Duration::from_secs(600);
/// How long a probe waits for the bridge (spec: 8 s).
pub const PROBE_WAIT: Duration = Duration::from_secs(8);
/// How long an add, a key change or an address change waits (spec: 10 s).
pub const CHECK_WAIT: Duration = Duration::from_secs(10);
/// The drivers that reach printers over the network.
pub const NETWORK_DRIVERS: &[&str] = &["moonraker", "octoprint"];

/// Why a network request did not succeed: a service error, or a `422`
/// with `detail.reason`.
#[derive(Debug)]
pub enum NetError {
    /// Anything the other services answer.
    Service(ServiceError),
    /// `422 {code}` with `detail: {reason}`.
    Unprocessable {
        /// `invalid_value`, `probe_failed` or `printer_check_failed`.
        code: &'static str,
        /// The reason, a fixed word.
        reason: String,
        /// For people (never a key).
        message: String,
    },
}

impl NetError {
    fn unprocessable(
        code: &'static str,
        reason: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        NetError::Unprocessable {
            code,
            reason: reason.into(),
            message: message.into(),
        }
    }

    fn offline() -> Self {
        NetError::Service(ServiceError::Conflict {
            code: "bridge_offline",
            message: "the bridge is not connected; nothing was stored, try again when it is online"
                .into(),
        })
    }

    /// The machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            NetError::Service(e) => e.code(),
            NetError::Unprocessable { code, .. } => code,
        }
    }

    /// The reason of a `422`.
    pub fn reason(&self) -> Option<&str> {
        match self {
            NetError::Service(_) => None,
            NetError::Unprocessable { reason, .. } => Some(reason),
        }
    }

    /// As a service error, for the tool layer (the reason in the message).
    pub fn into_service(self) -> ServiceError {
        match self {
            NetError::Service(e) => e,
            NetError::Unprocessable {
                code,
                reason,
                message,
            } => ServiceError::Conflict {
                code,
                message: format!("{message} ({reason})"),
            },
        }
    }
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Service(e) => write!(f, "{e}"),
            NetError::Unprocessable {
                message, reason, ..
            } => write!(f, "{message} ({reason})"),
        }
    }
}

impl From<ServiceError> for NetError {
    fn from(e: ServiceError) -> Self {
        NetError::Service(e)
    }
}

impl From<sqlx::Error> for NetError {
    fn from(e: sqlx::Error) -> Self {
        NetError::Service(e.into())
    }
}

impl From<NetError> for ApiError {
    fn from(e: NetError) -> Self {
        match e {
            NetError::Service(e) => e.into(),
            NetError::Unprocessable {
                code,
                reason,
                message,
            } => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, message)
                .with("detail", json!({ "reason": reason })),
        }
    }
}

// ---------------------------------------------------------------- addresses

/// The server's own listeners, refused as a printer's address
/// (`own_address`). Set once at start by whoever binds them.
static OWN_LISTENERS: LazyLock<Mutex<Vec<SocketAddr>>> = LazyLock::new(Mutex::default);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Record the server's own listeners (loopback and local network).
pub fn set_own_listeners(addrs: Vec<SocketAddr>) {
    *lock(&OWN_LISTENERS) = addrs;
}

/// Is `ip` on the private local network? IPv4 10/8, 172.16/12, 192.168/16
/// and IPv6 fc00::/7 only; an IPv4-mapped address is checked as IPv4. The
/// same ranges as the bridge's rule (ADR-0045), written again here because
/// the server depends on no bridge crate (ADR-0018).
pub fn private_ip(ip: IpAddr) -> bool {
    fn v4(ip: Ipv4Addr) -> bool {
        ip.is_private()
    }
    fn v6(ip: Ipv6Addr) -> bool {
        match ip.to_ipv4_mapped() {
            Some(m) => v4(m),
            None => (ip.segments()[0] & 0xfe00) == 0xfc00,
        }
    }
    match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => v6(ip),
    }
}

/// The driver's default port.
pub fn default_port(driver: &str, tls: bool) -> u16 {
    match (driver, tls) {
        (_, true) => 443,
        ("moonraker", false) => 7125,
        _ => 80,
    }
}

/// `host` as an IP address, if it is one (bare, or an IPv6 one in brackets).
fn ip_of(host: &str) -> Option<IpAddr> {
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse().ok()
}

/// Does `host` fit the connection's shape: an IP address, or a host name of
/// 1–253 characters of letters, digits, `-` and `.`, with no empty label?
fn host_shape(host: &str) -> bool {
    if ip_of(host).is_some() {
        return !host.starts_with('[');
    }
    (1..=253).contains(&host.len())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && host.split('.').all(|l| !l.is_empty() && l.len() <= 63)
}

/// The address rules at save (spec: "Address rules"): `422 invalid_value`
/// with `detail.reason` `not_an_address`, `address_not_allowed` or
/// `own_address`. A name passes here; the bridge checks what it resolves to.
pub fn check_address(
    host: &str,
    port: Option<u16>,
    tls: bool,
    driver: &str,
) -> Result<(), NetError> {
    let refuse = |reason: &str, message: &str| {
        Err(NetError::unprocessable("invalid_value", reason, message))
    };
    if !host_shape(host) || port == Some(0) {
        return refuse(
            "not_an_address",
            "the address must be an IP address or a host name, with no scheme, path or user, and a port from 1 to 65535",
        );
    }
    let Some(ip) = ip_of(host) else {
        return Ok(());
    };
    if !private_ip(ip) {
        return refuse(
            "address_not_allowed",
            "only an address on your private local network is allowed (10.x, 172.16–31.x, 192.168.x or fc00::/7)",
        );
    }
    let port = port.unwrap_or_else(|| default_port(driver, tls));
    let canonical = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    };
    if lock(&OWN_LISTENERS)
        .iter()
        .any(|a| canonical(a.ip()) == canonical(ip) && a.port() == port)
    {
        return refuse(
            "own_address",
            "that is the address of Refab itself on this PC, not a printer",
        );
    }
    Ok(())
}

/// `host:port`, IPv6 in brackets.
pub fn address(host: &str, port: u16) -> String {
    match ip_of(host) {
        Some(IpAddr::V6(_)) => format!("[{}]:{port}", host.trim_matches(['[', ']'])),
        _ => format!("{host}:{port}"),
    }
}

/// Split a found entry's `host:port`.
pub fn split_address(address: &str) -> Option<(String, u16)> {
    let (host, port) = address.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Some((host.to_owned(), port.parse().ok()?))
}

/// A stored connection's `(driver-default-filled) host:port`, if network.
pub fn connection_address(driver: &str, connection: &Value) -> Option<String> {
    if connection["kind"] != "network" {
        return None;
    }
    let host = connection["host"].as_str()?;
    let tls = connection["tls"].as_bool().unwrap_or(false);
    let port = connection["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or_else(|| default_port(driver, tls));
    Some(address(host, port))
}

// ---------------------------------------------------------------- memory

struct Seen {
    found: FoundPrinter,
    at: Instant,
}

/// What each bridge reported, by `(device, discovery_key)`.
static SEEN: LazyLock<Mutex<HashMap<(String, String), Seen>>> = LazyLock::new(Mutex::default);
/// A scan's offer of a new address, by printer.
static MOVED: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// Remember what a scan or a probe found.
pub(crate) fn remember(found: &[FoundPrinter]) {
    let now = Instant::now();
    let mut seen = lock(&SEEN);
    seen.retain(|_, s| now.duration_since(s.at) < PROBE_FRESH);
    for f in found {
        seen.insert(
            (f.device_id.clone(), f.discovery_key.clone()),
            Seen {
                found: f.clone(),
                at: now,
            },
        );
    }
}

/// The entry `device` reported under `key` within the last 10 minutes.
fn recent(device: &DeviceId, key: &str) -> Option<FoundPrinter> {
    let seen = lock(&SEEN);
    seen.get(&(device.to_string(), key.to_owned()))
        .filter(|s| s.at.elapsed() < PROBE_FRESH)
        .map(|s| s.found.clone())
}

/// Make an entry look `by` older (tests of the 10-minute rule).
#[cfg(test)]
pub(crate) fn backdate(device: &DeviceId, key: &str, by: Duration) {
    if let Some(s) = lock(&SEEN).get_mut(&(device.to_string(), key.to_owned())) {
        s.at = s.at.checked_sub(by).unwrap_or(s.at);
    }
}

/// A scan found `printer`'s identity at `address`.
pub(crate) fn offer_address(printer: &str, address: String) {
    lock(&MOVED).insert(printer.to_owned(), address);
}

/// The new address a scan offers for `printer`.
pub fn address_changed_to(printer: &str) -> Option<String> {
    lock(&MOVED).get(printer).cloned()
}

fn forget_offer(printer: &PrinterId) {
    lock(&MOVED).remove(printer.as_str());
}

/// Forget what the server keeps in memory about a removed printer.
pub(crate) fn forget_printer(printer: &PrinterId) {
    forget_offer(printer);
}

// ---------------------------------------------------------------- identity

/// Is `printer` held until a person confirms its identity? Read on its own.
pub async fn identity_held(app: &AppState, printer: &PrinterId) -> Result<bool, ServiceError> {
    let mut tx = app.db.read().await?;
    let held = identity_check(&mut tx, printer).await?;
    tx.rollback().await?;
    Ok(held)
}

/// Is `printer` held until a person confirms its identity?
pub async fn identity_check(tx: &mut Tx, printer: &PrinterId) -> Result<bool, ServiceError> {
    let sql = concat!(
        "SELECT ",
        identity_check_sql!(),
        " FROM printers p WHERE p.printer_id = ?"
    );
    let held: Option<(i64,)> = sqlx::query_as(sql)
        .bind(printer.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    Ok(held.is_some_and(|(h,)| h != 0))
}

/// The keys whose change means another machine may be at the address.
pub const IDENTITY_KEYS: &[&str] = &[
    "capabilities.firmware",
    "capabilities.machine_type",
    "capabilities.build_volume_mm",
];

/// The identity keys a detection report changed, for an `octoprint`
/// printer that had reported before. The first report is the baseline.
pub fn identity_changes(driver: &str, before: &Value, after: &Value) -> Vec<&'static str> {
    if driver != "octoprint" {
        return Vec::new();
    }
    let had = |k: &str| before.get(k).is_some_and(|v| !v.is_null());
    if !IDENTITY_KEYS.iter().any(|k| had(k)) {
        return Vec::new();
    }
    IDENTITY_KEYS
        .iter()
        .copied()
        .filter(|k| had(k) && before.get(*k) != after.get(*k))
        .collect()
}

/// Hold the printer (`printer.identity_changed`), in the report's
/// transaction.
pub async fn hold_for_identity(
    tx: &mut Tx,
    printer: &PrinterId,
    changed: &[&str],
) -> Result<(), ServiceError> {
    activity::record(
        tx,
        Entry::new(ActorRef::system(), "printer.identity_changed", Logged::Ok)
            .printer(printer)
            .detail(json!({ "changed": changed })),
    )
    .await?;
    Ok(())
}

/// Commands a printer held for an identity check never gets: start,
/// resume, heating, moving, raw G-code and printer queries. Turning a heater off (a target
/// of 0) is stop-direction and never held back.
pub fn held_back(body: &CommandBody) -> bool {
    matches!(
        body,
        CommandBody::JobStart(_)
            | CommandBody::JobResume(_)
            | CommandBody::PrinterHome(_)
            | CommandBody::PrinterMove(_)
            | CommandBody::PrinterGcode(_)
            | CommandBody::PrinterQuery(_)
    ) || matches!(body, CommandBody::PrinterSetTemperature(t) if t.target_c != 0.0)
}

/// The refusal for a held printer.
pub fn identity_refusal() -> ServiceError {
    ServiceError::Forbidden {
        code: "identity_check",
        message: "this printer reported different facts than before; confirm in the app that it is still the same printer, or remove it".into(),
    }
}

// ---------------------------------------------------------------- the bridge

/// How a command sent to the bridge ended.
enum Ended {
    Ok,
    Error(String),
    NotRun,
    TimedOut,
}

/// The reason word in a bridge's error result (`code: message`).
fn result_code(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Ok => None,
        Outcome::Error { code, .. } => Some(code.clone()),
    }
}

struct Sent {
    command_id: MessageId,
    deliveries: tokio::sync::mpsc::UnboundedReceiver<Delivery>,
}

async fn dispatch(
    app: &AppState,
    device: &DeviceId,
    printer: Option<&PrinterId>,
    body: CommandBody,
) -> Result<Sent, NetError> {
    let Some(rt) = crate::jobs::runtime(app) else {
        return Err(NetError::offline());
    };
    match rt.hub().dispatch(device, printer, body, None).await {
        Ok(sent) => Ok(Sent {
            command_id: sent.command_id,
            deliveries: sent.deliveries,
        }),
        Err(DispatchError::NotConnected) => Err(NetError::offline()),
        Err(e) => Err(NetError::Service(ServiceError::internal(e))),
    }
}

/// Wait for the command's result, up to `wait`.
async fn ended(sent: &mut Sent, wait: Duration) -> Ended {
    let deadline = Instant::now() + wait;
    loop {
        match tokio::time::timeout_at(deadline, sent.deliveries.recv()).await {
            Err(_) => return Ended::TimedOut,
            Ok(None | Some(Delivery::NotDelivered)) => return Ended::NotRun,
            Ok(Some(Delivery::Ack { status, .. })) => {
                if !matches!(status, AckStatus::Accepted) {
                    return Ended::NotRun;
                }
            }
            Ok(Some(Delivery::Result(outcome))) => {
                return match result_code(&outcome) {
                    None => Ended::Ok,
                    Some(code) => Ended::Error(code),
                };
            }
        }
    }
}

// ---------------------------------------------------------------- probe

/// `POST /v1/printers/probe`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeRequest {
    /// The bridge to ask.
    pub device_id: DeviceId,
    /// The typed address.
    pub host: String,
    /// The typed port.
    #[serde(default)]
    pub port: Option<u16>,
    /// https.
    #[serde(default)]
    pub tls: bool,
    /// The driver to try (else each in turn).
    #[serde(default)]
    pub driver: Option<DriverName>,
}

const PROBE_REASONS: &[&str] = &[
    "address_not_allowed",
    "unreachable",
    "timeout",
    "redirect",
    "not_a_printer",
];

/// Probe an address a person typed (human-only): read-only identification
/// by the bridge, of that one address.
pub async fn probe(
    app: &AppState,
    person: &Person,
    req: ProbeRequest,
) -> Result<FoundPrinter, NetError> {
    probe_within(app, person, req, PROBE_WAIT).await
}

/// [`probe`] with a chosen wait (tests).
pub(crate) async fn probe_within(
    app: &AppState,
    person: &Person,
    req: ProbeRequest,
    wait: Duration,
) -> Result<FoundPrinter, NetError> {
    let driver = req.driver.as_ref().map(DriverName::as_str);
    if let Some(d) = driver
        && !NETWORK_DRIVERS.contains(&d)
    {
        return Err(ServiceError::BadRequest(format!("{d} is not a network driver")).into());
    }
    check_address(&req.host, req.port, req.tls, driver.unwrap_or("moonraker"))?;
    known_bridge(app, &req.device_id).await?;
    let logged = json!({
        "device_id": req.device_id,
        "address": address(&req.host, req.port.unwrap_or_else(|| default_port(driver.unwrap_or("moonraker"), req.tls))),
        "driver": driver,
    });

    let hub = crate::jobs::runtime(app).map(|rt| rt.hub().clone());
    let mut live = hub.as_ref().map(|h| h.subscribe());
    let body = CommandBody::DiscoveryProbe(DiscoveryProbe {
        host: req.host.clone(),
        port: req.port,
        tls: req.tls,
        driver: req.driver.clone(),
    });
    let mut sent = dispatch(app, &req.device_id, None, body).await?;
    let deadline = Instant::now() + wait;
    let mut report: Option<PrinterDiscovered> = None;
    let mut outcome: Option<Ended> = None;
    while outcome.is_none() {
        let Some(live) = live.as_mut() else { break };
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => break,
            event = live.recv() => match event {
                Ok(LiveEvent::Bridge { device_id, body: BridgeBody::PrinterDiscovered(d), .. })
                    if device_id == req.device_id && d.command_id.as_ref() == Some(&sent.command_id) =>
                {
                    report = Some(d);
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            end = ended(&mut sent, wait) => outcome = Some(end),
        }
    }
    // A report fanned out before the result is buffered by now.
    if let Some(live) = live.as_mut() {
        while let Ok(event) = live.try_recv() {
            if let LiveEvent::Bridge {
                device_id,
                body: BridgeBody::PrinterDiscovered(d),
                ..
            } = event
                && device_id == req.device_id
                && d.command_id.as_ref() == Some(&sent.command_id)
            {
                report = Some(d);
            }
        }
    }
    let result = match (outcome, report) {
        (Some(Ended::Ok), Some(d)) => {
            let mut found = vec![super::discovery::found_from(&req.device_id, d)];
            super::discovery::mark_added(app, &mut found).await?;
            remember(&found);
            Ok(found.remove(0))
        }
        (Some(Ended::Error(code)), _) => {
            let reason = if PROBE_REASONS.contains(&code.as_str()) {
                code
            } else {
                "unreachable".into()
            };
            Err(NetError::unprocessable(
                "probe_failed",
                reason,
                "the bridge found no printer it can use at that address",
            ))
        }
        (None | Some(Ended::TimedOut), _) => Err(NetError::unprocessable(
            "probe_failed",
            "timeout",
            "the printer did not answer in time",
        )),
        (Some(Ended::NotRun), _) => Err(NetError::offline()),
        (Some(Ended::Ok), None) => Err(NetError::unprocessable(
            "probe_failed",
            "not_a_printer",
            "the bridge found no printer at that address",
        )),
    };
    let mut detail = logged;
    let outcome = match &result {
        Ok(_) => Logged::Ok,
        Err(e) => {
            detail["code"] = json!(e.code());
            detail["reason"] = json!(e.reason());
            Logged::Error
        }
    };
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(person), "printer.probe", outcome).detail(detail),
    )
    .await?;
    result
}

async fn known_bridge(app: &AppState, device: &DeviceId) -> Result<(), ServiceError> {
    let mut tx = app.db.read().await?;
    let found: Option<(String,)> =
        sqlx::query_as("SELECT device_id FROM devices WHERE device_id = ? AND revoked_at IS NULL")
            .bind(device.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    tx.rollback().await?;
    found.map(|_| ()).ok_or(ServiceError::NotFound("bridge"))
}

// ---------------------------------------------------------------- adding

/// The key's rules: 1–256 characters, no spaces or control characters.
/// Never echoed.
pub fn check_key(key: &Secret) -> Result<(), ServiceError> {
    let k = key.expose();
    if (1..=256).contains(&k.chars().count())
        && !k.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        Ok(())
    } else {
        Err(ServiceError::BadRequest(
            "the API key must be 1 to 256 characters, with no spaces".into(),
        ))
    }
}

const CHECK_REASONS: &[&str] = &[
    "key_required",
    "key_refused",
    "unreachable",
    "timeout",
    "address_not_allowed",
    "different_printer",
];

fn check_failed(reason: String) -> NetError {
    let reason = if CHECK_REASONS.contains(&reason.as_str()) {
        reason
    } else if reason == "redirect" {
        "address_not_allowed".into()
    } else {
        "unreachable".into()
    };
    let message = match reason.as_str() {
        "key_required" => "the printer needs its API key",
        "key_refused" => "the printer refused the API key",
        "different_printer" => "the printer at that address is not the one found before",
        "address_not_allowed" => "that address is not on your private local network",
        "timeout" => "the printer did not answer in time",
        _ => "the bridge could not reach the printer",
    };
    NetError::unprocessable("printer_check_failed", reason, message)
}

/// Add a network printer (`POST /v1/printers` with a network connection,
/// or an agent's found mDNS entry): the address rules, a recent checked
/// entry, then `printer.add` with the key once and the bridge's check.
/// Stored only on `result: ok`.
pub(crate) async fn add(
    app: &AppState,
    actor: ActorRef,
    name: String,
    req: super::AddPrinter,
    auto: bool,
) -> Result<super::Added, NetError> {
    let Connection::Network { host, port, tls } = &req.connection else {
        return Err(ServiceError::internal("not a network connection").into());
    };
    let driver = req.driver.as_str();
    // The bridge's check needs its live session: offline, nothing is
    // checked or stored (and nothing is sent).
    known_bridge(app, &req.device_id).await?;
    let online = crate::jobs::runtime(app).is_some_and(|rt| rt.hub().is_online(&req.device_id));
    if !online {
        activity::record_alone(
            &app.db,
            Entry::new(actor, "printer.add_failed", Logged::Error)
                .detail(json!({"device_id": req.device_id, "code": "bridge_offline"})),
        )
        .await?;
        return Err(NetError::offline());
    }
    if !NETWORK_DRIVERS.contains(&driver) {
        return Err(ServiceError::BadRequest(format!(
            "{driver} does not reach printers over the network"
        ))
        .into());
    }
    if let Some(key) = &req.access_code {
        check_key(key)?;
    }
    check_address(host, *port, *tls, driver)?;
    let wanted = address(host, port.unwrap_or_else(|| default_port(driver, *tls)));
    let probed = req
        .discovery_key
        .as_deref()
        .and_then(|k| recent(&req.device_id, k))
        .filter(|f| {
            f.checked == Some(true)
                && f.driver.as_deref() == Some(driver)
                && f.address
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&wanted))
        });
    if probed.is_none() {
        return Err(NetError::Service(ServiceError::Conflict {
            code: "probe_needed",
            message: "scan or check the address again before adding this printer".into(),
        }));
    }

    // Stored first (a report about it is then never dropped), removed again
    // unless the bridge's check passes.
    let mut tx = app.db.write().await?;
    let device: Option<(String,)> =
        sqlx::query_as("SELECT device_id FROM devices WHERE device_id = ? AND revoked_at IS NULL")
            .bind(req.device_id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    device.ok_or(ServiceError::NotFound("bridge"))?;
    let printer = crate::ids::printer();
    super::insert_printer(&mut tx, &printer, &req, &name).await?;
    tx.commit().await?;

    let has_code = req.access_code.is_some();
    let body = CommandBody::PrinterAdd(PrinterAdd {
        name: name.clone(),
        driver: req.driver.clone(),
        connection: req.connection.clone(),
        access_code: req.access_code,
        discovery_key: req.discovery_key.clone(),
    });
    // `body` holds the only copy of the key; the hub writes it to the
    // bridge's socket and nowhere else.
    let failure = match dispatch(app, &req.device_id, Some(&printer), body).await {
        Err(e) => Some(e),
        Ok(mut sent) => match ended(&mut sent, CHECK_WAIT).await {
            Ended::Ok => None,
            Ended::Error(code) => Some(check_failed(code)),
            Ended::NotRun => Some(NetError::offline()),
            Ended::TimedOut => {
                // The bridge may still finish: tell it to forget the printer
                // (and its key).
                let _ = app
                    .relay
                    .send(
                        &req.device_id,
                        Some(&printer),
                        CommandBody::PrinterRemove(Empty {}),
                    )
                    .await;
                Some(check_failed("timeout".into()))
            }
        },
    };
    if let Some(failure) = failure {
        super::unstore_printer(app, &printer).await?;
        activity::record_alone(
            &app.db,
            Entry::new(actor, "printer.add_failed", Logged::Error).detail(json!({
                "device_id": req.device_id,
                "driver": driver,
                "code": failure.code(),
                "reason": failure.reason(),
            })),
        )
        .await?;
        return Err(failure);
    }
    let mut detail = json!({
        "device_id": req.device_id,
        "driver": driver,
        "access_code_relayed": has_code,
    });
    if auto {
        // Added by the server itself (W-11: a network printer that needs
        // no key, `auto_add`).
        detail["auto"] = json!(true);
    }
    let mut tx = app.db.write().await?;
    activity::record(
        &mut tx,
        Entry::new(actor, "printer.added", Logged::Ok)
            .printer(&printer)
            .detail(detail),
    )
    .await?;
    let syncs = config::bump_and_build_syncs(&mut tx, &Target::Printer(printer.clone())).await?;
    let record = super::get_printer(&mut tx, &printer).await?;
    tx.commit().await?;
    config::send_syncs(app, syncs).await;
    Ok(super::Added {
        printer: record,
        access_code_relayed: has_code,
    })
}

// ---------------------------------------------------------------- changes

async fn network_printer(
    app: &AppState,
    printer: &PrinterId,
) -> Result<(DeviceId, super::PrinterRecord), ServiceError> {
    let mut tx = app.db.read().await?;
    let record = super::get_printer(&mut tx, printer).await?;
    tx.rollback().await?;
    if !NETWORK_DRIVERS.contains(&record.driver.as_str()) || record.connection["kind"] != "network"
    {
        return Err(ServiceError::BadRequest(
            "this printer is not on the network".into(),
        ));
    }
    let device = DeviceId::parse(&record.device_id).map_err(ServiceError::internal)?;
    Ok((device, record))
}

/// `PUT /v1/printers/{printer_id}/access-code`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyRequest {
    /// The key. Relayed once, never stored, logged or answered.
    pub value: Secret,
}

/// Replace a network printer's key (human-only): relayed once inside
/// `printer.update`; the answer is the bridge's check.
pub async fn set_key(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    req: KeyRequest,
) -> Result<Value, NetError> {
    check_key(&req.value)?;
    let (device, _) = network_printer(app, printer).await?;
    let body = CommandBody::PrinterUpdate(PrinterUpdate {
        name: None,
        connection: None,
        access_code: Some(req.value),
    });
    let mut sent = dispatch(app, &device, Some(printer), body).await?;
    let check = match ended(&mut sent, CHECK_WAIT).await {
        Ended::Ok => "ok",
        Ended::Error(code) if code == "key_refused" || code == "key_required" => "refused",
        Ended::Error(_) | Ended::TimedOut => "unreachable",
        Ended::NotRun => return Err(NetError::offline()),
    };
    activity::record_alone(
        &app.db,
        Entry::new(
            ActorRef::from(person),
            "printer.access_code_set",
            Logged::Ok,
        )
        .printer(printer)
        .detail(json!({ "check": check })),
    )
    .await?;
    Ok(json!({ "relayed": true, "check": check }))
}

/// `POST /v1/printers/{printer_id}/connection`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionRequest {
    /// The new host.
    pub host: String,
    /// The new port.
    #[serde(default)]
    pub port: Option<u16>,
    /// https.
    #[serde(default)]
    pub tls: bool,
}

/// A person's address change (human-only, the `Use new address` tap):
/// relayed as `printer.update`; the bridge switches only to the same
/// printer, and only then is the new connection stored.
pub async fn change_connection(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    req: ConnectionRequest,
) -> Result<super::PrinterRecord, NetError> {
    let (device, record) = network_printer(app, printer).await?;
    check_address(&req.host, req.port, req.tls, &record.driver)?;
    let connection = Connection::Network {
        host: req.host.clone(),
        port: req.port,
        tls: req.tls,
    };
    let body = CommandBody::PrinterUpdate(PrinterUpdate {
        name: None,
        connection: Some(connection.clone()),
        access_code: None,
    });
    let mut sent = dispatch(app, &device, Some(printer), body).await?;
    let failure = match ended(&mut sent, CHECK_WAIT).await {
        Ended::Ok => None,
        Ended::Error(code) => Some(check_failed(code)),
        Ended::TimedOut => Some(check_failed("timeout".into())),
        Ended::NotRun => Some(NetError::offline()),
    };
    let from = connection_address(&record.driver, &record.connection);
    let to = connection_address(
        &record.driver,
        &serde_json::to_value(&connection).map_err(ServiceError::internal)?,
    );
    if let Some(failure) = failure {
        activity::record_alone(
            &app.db,
            Entry::new(
                ActorRef::from(person),
                "printer.connection_changed",
                Logged::Error,
            )
            .printer(printer)
            .detail(json!({"from": from, "to": to, "reason": failure.reason()})),
        )
        .await?;
        return Err(failure);
    }
    let mut tx = app.db.write().await?;
    sqlx::query("UPDATE printers SET connection = ? WHERE printer_id = ?")
        .bind(serde_json::to_string(&connection).map_err(ServiceError::internal)?)
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await?;
    activity::record(
        &mut tx,
        Entry::new(
            ActorRef::from(person),
            "printer.connection_changed",
            Logged::Ok,
        )
        .printer(printer)
        .detail(json!({"from": from, "to": to})),
    )
    .await?;
    let syncs = config::bump_and_build_syncs(&mut tx, &Target::Printer(printer.clone())).await?;
    forget_offer(printer);
    let record = super::get_printer(&mut tx, printer).await?;
    tx.commit().await?;
    config::send_syncs(app, syncs).await;
    // A new address is a change of the printer's connection: it ends
    // auto-approve (safety-policy.md, "What ends it").
    crate::jobs::auto_approve::end(app, printer, crate::jobs::EndReason::ConnectionChanged).await?;
    Ok(record)
}

/// "It's the same printer" (human-only): lifts the identity hold.
pub async fn confirm_identity(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
) -> Result<super::PrinterRecord, ServiceError> {
    let mut tx = app.db.write().await?;
    super::get_printer(&mut tx, printer).await?;
    activity::record(
        &mut tx,
        Entry::new(
            ActorRef::from(person),
            "printer.identity_confirmed",
            Logged::Ok,
        )
        .printer(printer),
    )
    .await?;
    let record = super::get_printer(&mut tx, printer).await?;
    tx.commit().await?;
    Ok(record)
}

// ---------------------------------------------------------------- routes

type Body<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

fn parse_printer(id: &str) -> Result<PrinterId, ApiError> {
    PrinterId::parse(id).map_err(|_| ServiceError::NotFound("printer").into())
}

/// The network routes. Each takes a [`Person`] first, so an agent
/// credential is answered `403 human_only` before the body is read.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/printers/probe", post(probe_route))
        .route("/v1/printers/{printer_id}/access-code", put(key_route))
        .route(
            "/v1/printers/{printer_id}/connection",
            post(connection_route),
        )
        .route(
            "/v1/printers/{printer_id}/identity/confirm",
            post(confirm_route),
        )
}

async fn probe_route(
    State(app): State<AppState>,
    person: Person,
    body: Body<ProbeRequest>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body?;
    let found = probe(&app, &person, req).await?;
    Ok(Json(json!({ "found": found })))
}

async fn key_route(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: Body<KeyRequest>,
) -> Result<Json<Value>, ApiError> {
    let printer = parse_printer(&printer_id)?;
    // A body that does not parse is refused without its text.
    let Json(req) = body.map_err(|_| {
        ApiError::from(ServiceError::BadRequest(
            "the body must be {\"value\": \"…\"}".into(),
        ))
    })?;
    Ok(Json(set_key(&app, &person, &printer, req).await?))
}

async fn connection_route(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: Body<ConnectionRequest>,
) -> Result<Json<Value>, ApiError> {
    let printer = parse_printer(&printer_id)?;
    let Json(req) = body?;
    let record = change_connection(&app, &person, &printer, req).await?;
    Ok(Json(json!({ "printer": record })))
}

async fn confirm_route(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let printer = parse_printer(&printer_id)?;
    let record = confirm_identity(&app, &person, &printer).await?;
    Ok(Json(json!({ "printer": record })))
}
