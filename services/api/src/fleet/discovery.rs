//! Finding printers (printers-api spec, "Finding printers"; M1-19).
//!
//! A scan asks every bridge with a live session to run discovery now
//! (`discovery.scan`) and collects the `printer.discovered` reports the hub
//! fans out, for up to [`SCAN_WAIT`] or until every bridge has finished
//! (its `result`, or an ack other than `accepted`). The server subscribes to
//! the fan-out before it sends anything, so a quick bridge's reports are not
//! missed. The bridge only lists its ports; it opens none of them, so a scan
//! moves, heats or resets nothing (Prepare class).
//!
//! Each found port says whether a printer on this install already uses it
//! (`added_printer_id`), so the app can grey it out. The bridge stays the
//! source of truth for what it sees (ADR-0004); nothing found is stored.
//!
//! [`add_found`] is how an agent adds a printer (the `add_printer` tool,
//! M1-20; ADR-0029): it names a scan entry, the server looks it up in a
//! fresh scan of that bridge and builds the request itself, USB only and
//! never with an access code, then adds it as a person's add does.

use std::collections::HashMap;
use std::task::Poll;
use std::time::Duration;

use refab_config::GrantScope;
use refab_protocol::commands::{Connection, Empty};
use refab_protocol::events::{DiscoverySource, PrinterDiscovered, TransportKind};
use refab_protocol::{AckStatus, BridgeBody, CommandBody, DeviceId, DriverName, PrinterId};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::{broadcast, mpsc};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::hub::{Delivery, LiveEvent};
use crate::principal::Principal;
use crate::state::AppState;

/// How long a scan waits for the bridges (spec: 3 s).
pub const SCAN_WAIT: Duration = Duration::from_secs(3);
/// How long it waits when a bridge also looks on the network (spec: 6 s).
pub const NETWORK_SCAN_WAIT: Duration = Duration::from_secs(6);

/// What a person sees when no bridge is connected.
pub const NO_BRIDGE_NOTE: &str = "The Refab tray on your PC is not connected, so no USB ports could be listed. Make sure the tray is running on the PC, then scan again.";

/// A printer a bridge sees, as the app shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FoundPrinter {
    /// The bridge that sees it (`dev_…`).
    pub device_id: String,
    /// Stable per physical printer on that bridge (`usb:COM3`).
    pub discovery_key: String,
    /// USB or network.
    pub transport: TransportKind,
    /// The driver that would handle it, if the bridge knows.
    pub driver: Option<String>,
    /// The name the port or printer reports.
    pub name: Option<String>,
    /// The model the printer reports.
    pub model: Option<String>,
    /// The COM port, or `host:port`.
    pub address: Option<String>,
    /// M2: how the bridge found it (`usb`, `mdns`, `typed`).
    pub source: Option<FoundSource>,
    /// M2, network only: the printer needs an API key.
    pub needs_key: Option<bool>,
    /// M2, network only: the bridge identified it (read-only).
    pub checked: Option<bool>,
    /// A printer on this install that already uses it.
    pub added_printer_id: Option<String>,
}

/// How a bridge found a printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundSource {
    /// A USB serial port.
    Usb,
    /// An mDNS answer.
    Mdns,
    /// The address a person typed (`POST /v1/printers/probe`).
    Typed,
}

/// A bridge's report as a found printer.
pub(crate) fn found_from(device: &DeviceId, d: PrinterDiscovered) -> FoundPrinter {
    let source = match (d.source, d.transport) {
        (Some(DiscoverySource::Mdns), _) => Some(FoundSource::Mdns),
        (Some(DiscoverySource::Typed), _) => Some(FoundSource::Typed),
        (None, TransportKind::Usb) => Some(FoundSource::Usb),
        (None, _) => None,
    };
    FoundPrinter {
        device_id: device.to_string(),
        discovery_key: d.discovery_key,
        transport: d.transport,
        driver: d.driver.map(|v| v.as_str().to_owned()),
        name: d.name,
        model: d.model,
        address: d.address,
        source,
        needs_key: d.needs_key,
        checked: d.checked,
        added_printer_id: None,
    }
}

/// The answer to a scan.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScanResult {
    /// What the bridges found.
    pub found: Vec<FoundPrinter>,
    /// Why something is missing, in plain words (no bridge, or a bridge
    /// that did not finish in time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Scan for printers as `who`: a person, or (for the `scan_for_printers`
/// tool) an agent whose grant holds `prepare`.
pub async fn scan(app: &AppState, who: &Principal) -> Result<ScanResult, ServiceError> {
    scan_within(app, who, SCAN_WAIT).await
}

/// [`scan`] with a chosen wait (tests).
pub(crate) async fn scan_within(
    app: &AppState,
    who: &Principal,
    wait: Duration,
) -> Result<ScanResult, ServiceError> {
    let mut scan = scan_bridges(app, who, ActorRef::from(who), None, wait).await?;
    hide_unreachable(who, &mut scan.found);
    Ok(scan)
}

/// The server's own look on the network for printers that need no key
/// (W-11, `printers.auto_add`): `discovery.scan` of `device` (read-only),
/// logged `printer.scan` with the actor `system`. Its reports reach the
/// auto-add through the hub like any scan's.
pub(crate) async fn scan_by_itself(
    app: &AppState,
    device: &DeviceId,
) -> Result<ScanResult, ServiceError> {
    // The install's person, for the scope check only: no agent is involved.
    let who = Principal::Person(crate::principal::Person::new(
        crate::principal::PersonVia::Tray,
        app.install.person_id.clone(),
    ));
    scan_bridges(
        app,
        &who,
        ActorRef::system(),
        Some(device),
        NETWORK_SCAN_WAIT,
    )
    .await
}

/// An agent sees nothing of a printer outside its grant's allow-list, not
/// even its ID: such an entry is left out of its scan. A person sees all.
fn hide_unreachable(who: &Principal, found: &mut Vec<FoundPrinter>) {
    found.retain(|f| match &f.added_printer_id {
        None => true,
        Some(id) => PrinterId::parse(id).is_ok_and(|p| who.reaches(&p)),
    });
}

/// [`scan`], of every connected bridge or `only` that one.
async fn scan_bridges(
    app: &AppState,
    who: &Principal,
    actor: ActorRef,
    only: Option<&DeviceId>,
    wait: Duration,
) -> Result<ScanResult, ServiceError> {
    if !who.may(GrantScope::Prepare) {
        let err = ServiceError::Forbidden {
            code: "scope_missing",
            message: "the agent grant lacks the prepare scope".into(),
        };
        activity::record_alone(
            &app.db,
            Entry::new(ActorRef::from(who), "printer.scan", Outcome::Refused).detail(err.detail()),
        )
        .await?;
        return Err(err);
    }

    let hub = crate::jobs::runtime(app).map(|rt| rt.hub().clone());
    // Subscribe before anything is sent: a bridge may answer at once.
    let mut live = hub.as_ref().map(|h| h.subscribe());
    let devices: Vec<DeviceId> = hub
        .as_ref()
        .map(|h| {
            h.sessions()
                .into_iter()
                .map(|s| s.device_id)
                .filter(|d| only.is_none_or(|o| o == d))
                .collect()
        })
        .unwrap_or_default();

    // A bridge that also looks on the network gets longer (spec: 6 s).
    let wait = if wait == SCAN_WAIT
        && hub
            .as_ref()
            .is_some_and(|h| devices.iter().any(|d| h.has_capability(d, "network")))
    {
        NETWORK_SCAN_WAIT
    } else {
        wait
    };
    let mut waiting: Vec<(DeviceId, mpsc::UnboundedReceiver<Delivery>)> = Vec::new();
    let mut unfinished = 0usize;
    if let Some(hub) = &hub {
        for device in &devices {
            match hub
                .dispatch(device, None, CommandBody::DiscoveryScan(Empty {}), None)
                .await
            {
                Ok(sent) => waiting.push((device.clone(), sent.deliveries)),
                Err(e) => {
                    tracing::info!(device_id = %device, error = %e, "discovery.scan not sent");
                    unfinished += 1;
                }
            }
        }
    }

    let mut reports = Reports::new(&devices);
    if let Some(live) = live.as_mut() {
        let deadline = tokio::time::Instant::now() + wait;
        while !waiting.is_empty() {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => break,
                event = live.recv() => match event {
                    Ok(event) => reports.take(event),
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "the scan fell behind the hub's reports");
                    }
                    Err(RecvError::Closed) => break,
                },
                (i, delivery) = next_delivery(&mut waiting) => {
                    if finished(delivery.as_ref()) {
                        waiting.swap_remove(i);
                    }
                }
            }
        }
        // A bridge's reports are fanned out before its result is handed
        // over, so every report of a finished bridge is buffered by now.
        drain(live, &mut reports);
    }
    unfinished += waiting.len();

    let mut found = reports.into_found();
    mark_added(app, &mut found).await?;
    super::network::remember(&found);
    let note = if devices.is_empty() {
        Some(NO_BRIDGE_NOTE.to_owned())
    } else if unfinished > 0 {
        Some(format!(
            "{unfinished} of {} PC bridge(s) did not finish scanning within {} s; the list shows what was found so far. Scan again in a moment.",
            devices.len(),
            wait.as_secs().max(1),
        ))
    } else {
        None
    };
    activity::record_alone(
        &app.db,
        Entry::new(actor, "printer.scan", Outcome::Ok).detail(json!({
            "bridges": devices.len(),
            "found": found.len(),
            "unfinished": unfinished,
        })),
    )
    .await?;
    Ok(ScanResult { found, note })
}

/// The next delivery of any open scan command, with its index.
async fn next_delivery(
    waiting: &mut [(DeviceId, mpsc::UnboundedReceiver<Delivery>)],
) -> (usize, Option<Delivery>) {
    std::future::poll_fn(|cx| {
        for (i, (_, rx)) in waiting.iter_mut().enumerate() {
            if let Poll::Ready(d) = rx.poll_recv(cx) {
                return Poll::Ready((i, d));
            }
        }
        Poll::Pending
    })
    .await
}

/// Has the bridge finished the scan? Its result, an ack that says it did
/// not run, `not_delivered`, or the hub forgot the command.
fn finished(delivery: Option<&Delivery>) -> bool {
    match delivery {
        Some(Delivery::Ack { status, .. }) => !matches!(status, AckStatus::Accepted),
        Some(Delivery::Result(_) | Delivery::NotDelivered) | None => true,
    }
}

fn drain(live: &mut broadcast::Receiver<LiveEvent>, reports: &mut Reports) {
    loop {
        match live.try_recv() {
            Ok(event) => reports.take(event),
            Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
}

/// `printer.discovered` reports of the bridges asked, one per bridge and
/// discovery key (a later report replaces an earlier one).
struct Reports {
    asked: Vec<DeviceId>,
    found: HashMap<(DeviceId, String), PrinterDiscovered>,
}

impl Reports {
    fn new(asked: &[DeviceId]) -> Self {
        Reports {
            asked: asked.to_vec(),
            found: HashMap::new(),
        }
    }

    fn take(&mut self, event: LiveEvent) {
        if let LiveEvent::Bridge {
            device_id,
            body: BridgeBody::PrinterDiscovered(d),
            ..
        } = event
            && self.asked.contains(&device_id)
            // A probe's report belongs to the probe, not to a scan.
            && d.command_id.is_none()
        {
            self.found.insert((device_id, d.discovery_key.clone()), d);
        }
    }

    fn into_found(self) -> Vec<FoundPrinter> {
        let mut out: Vec<FoundPrinter> = self
            .found
            .into_iter()
            .map(|((device, _), d)| found_from(&device, d))
            .collect();
        out.sort_by(|a, b| {
            (&a.device_id, &a.address, &a.discovery_key).cmp(&(
                &b.device_id,
                &b.address,
                &b.discovery_key,
            ))
        });
        out
    }
}

/// Is `printer` (as stored) the port or network printer `found` names on
/// the same bridge? The same discovery key (for a Moonraker, its identity,
/// at any address), a USB connection on the same port, or a network
/// connection with the same driver, host and port.
fn same_port(printer: &super::PrinterRecord, found: &FoundPrinter) -> bool {
    if printer.device_id != found.device_id {
        return false;
    }
    if printer.discovery_key.as_deref() == Some(found.discovery_key.as_str()) {
        return true;
    }
    if found.transport == TransportKind::Network {
        return found.driver.as_deref() == Some(printer.driver.as_str())
            && super::network::connection_address(&printer.driver, &printer.connection)
                .zip(found.address.as_deref())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
    }
    let usb_port = match (&printer.connection["kind"], &printer.connection["port"]) {
        (Value::String(kind), Value::String(port)) if kind == "usb" => Some(port.as_str()),
        _ => None,
    };
    found.transport == TransportKind::Usb
        && usb_port
            .zip(found.address.as_deref())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Mark each entry a printer on this install already uses. A network
/// printer found by its identity at another address gets that address as
/// its `address_changed_to` offer; nothing else changes (the person taps).
pub(crate) async fn mark_added(
    app: &AppState,
    found: &mut [FoundPrinter],
) -> Result<(), ServiceError> {
    if found.is_empty() {
        return Ok(());
    }
    let mut tx = app.db.read().await?;
    let printers = super::list_printers(&mut tx).await?;
    tx.rollback().await?;
    for f in found.iter_mut() {
        let Some(p) = printers.iter().find(|p| same_port(p, f)) else {
            continue;
        };
        f.added_printer_id = Some(p.printer_id.clone());
        if f.transport == TransportKind::Network
            && f.checked == Some(true)
            && let (Some(now), Some(stored)) = (
                f.address.as_deref(),
                super::network::connection_address(&p.driver, &p.connection),
            )
            && !now.eq_ignore_ascii_case(&stored)
        {
            super::network::offer_address(&p.printer_id, now.to_owned());
        }
    }
    Ok(())
}

// --- Adding a found printer (the `add_printer` tool) -------------------------

/// The baud rate a USB printer added from a scan entry is reached at.
pub const USB_BAUD: u32 = 115_200;

/// What a person reads when an entry cannot be added from the chat.
const NOT_FROM_THE_CHAT: &str = "only a USB printer the bridge has a driver for, or a network printer it found and checked that needs no key, can be added from the chat; the person can add this one from Printers in the Refab app";

/// A request to add a printer a scan found (printers-api spec, "An agent
/// adding a found printer"). It names the entry only: the driver and the
/// connection come from the bridge's own report, and there is no access
/// code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddFound {
    /// The bridge that sees it.
    pub device_id: DeviceId,
    /// The entry's `discovery_key`.
    pub discovery_key: String,
    /// The printer's name.
    pub name: String,
}

/// Add a printer a scan found, as `who`: a person, or an agent whose grant
/// holds `prepare` (the `add_printer` tool). The entry is looked up in a
/// fresh scan of that bridge: `not_found` if the bridge does not see it now,
/// `already_added` if a printer on this install uses it, `bad_request`
/// unless it is a USB entry with a driver. Then it is added exactly as
/// `POST /v1/printers` adds one, `always_ask` with no machine profile, no
/// access code and no settings change, and logged with `who`.
pub async fn add_found(
    app: &AppState,
    who: &Principal,
    req: AddFound,
) -> Result<super::Added, ServiceError> {
    add_found_within(app, who, req, SCAN_WAIT).await
}

/// [`add_found`] with a chosen scan wait (tests).
pub(crate) async fn add_found_within(
    app: &AppState,
    who: &Principal,
    req: AddFound,
    wait: Duration,
) -> Result<super::Added, ServiceError> {
    if !who.may(GrantScope::Prepare) {
        let err = ServiceError::Forbidden {
            code: "scope_missing",
            message: "the agent grant lacks the prepare scope".into(),
        };
        activity::record_alone(
            &app.db,
            Entry::new(ActorRef::from(who), "printer.add_failed", Outcome::Refused)
                .detail(json!({"device_id": req.device_id, "code": err.code()})),
        )
        .await?;
        return Err(err);
    }
    let name = super::printer_name(&req.name)?;
    let scan = scan_bridges(app, who, ActorRef::from(who), Some(&req.device_id), wait).await?;
    let entry = scan
        .found
        .into_iter()
        .find(|f| f.device_id == req.device_id.as_str() && f.discovery_key == req.discovery_key)
        .ok_or(ServiceError::NotFound("printer"))?;
    if let Some(id) = entry.added_printer_id {
        return Err(ServiceError::Conflict {
            code: "already_added",
            message: format!("this printer is already added on this install as {id}"),
        });
    }
    let not_here = || ServiceError::BadRequest(NOT_FROM_THE_CHAT.into());
    let (Some(driver), Some(address)) = (entry.driver, entry.address) else {
        return Err(not_here());
    };
    let driver = DriverName::parse(&driver).map_err(|_| not_here())?;
    let connection = match entry.transport {
        TransportKind::Usb => Connection::Usb {
            port: address,
            baud: Some(USB_BAUD),
        },
        // Only what the bridge found by mDNS and checked, with no key: an
        // agent never names an address, probes, or gives a key.
        TransportKind::Network
            if entry.source == Some(FoundSource::Mdns)
                && entry.checked == Some(true)
                && entry.needs_key == Some(false) =>
        {
            let (host, port) = super::network::split_address(&address).ok_or_else(not_here)?;
            Connection::Network {
                host,
                port: Some(port),
                tls: false,
            }
        }
        _ => return Err(not_here()),
    };
    let add = super::AddPrinter {
        device_id: req.device_id,
        name,
        driver,
        connection,
        access_code: None,
        discovery_key: Some(entry.discovery_key),
    };
    super::add_as(app, ActorRef::from(who), add)
        .await
        .map_err(super::network::NetError::into_service)
}

#[cfg(test)]
mod allow_list_tests {
    use refab_config::GrantScope;

    use super::{FoundPrinter, TransportKind, hide_unreachable};
    use crate::principal::{AgentKind, AgentPrincipal, Person, PersonVia, Principal};

    fn found(key: &str, added: Option<&str>) -> FoundPrinter {
        FoundPrinter {
            device_id: "dev_01JD0000000000000000000000".into(),
            discovery_key: key.into(),
            transport: TransportKind::Usb,
            driver: Some("marlin_usb".into()),
            name: None,
            model: None,
            address: Some(key.trim_start_matches("usb:").into()),
            source: Some(super::FoundSource::Usb),
            needs_key: None,
            checked: None,
            added_printer_id: added.map(str::to_owned),
        }
    }

    #[test]
    fn scan_hides_printers_outside_the_agents_allow_list() {
        let mine = crate::ids::printer();
        let other = crate::ids::printer();
        let all = vec![
            found("usb:COM3", None),
            found("usb:COM4", Some(mine.as_str())),
            found("usb:COM5", Some(other.as_str())),
        ];
        let agent = Principal::Agent(AgentPrincipal::new(
            crate::ids::agent(),
            AgentKind::Mcp,
            vec![GrantScope::View, GrantScope::Prepare],
            Some(vec![mine.clone()]),
        ));
        let mut seen = all.clone();
        hide_unreachable(&agent, &mut seen);
        let keys: Vec<_> = seen.iter().map(|f| f.discovery_key.as_str()).collect();
        assert_eq!(keys, ["usb:COM3", "usb:COM4"]);

        let unrestricted = Principal::Agent(AgentPrincipal::new(
            crate::ids::agent(),
            AgentKind::Mcp,
            vec![GrantScope::Prepare],
            None,
        ));
        let mut seen = all.clone();
        hide_unreachable(&unrestricted, &mut seen);
        assert_eq!(seen, all);

        let person = Principal::Person(Person::new(PersonVia::Tray, crate::ids::user()));
        let mut seen = all.clone();
        hide_unreachable(&person, &mut seen);
        assert_eq!(seen, all);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    //! Scans, adding a found port and the Ender 3 profile, against the
    //! Device Hub with fake bridges that speak `refab-protocol` over an
    //! in-memory socket (the bridge's own crates are not a server
    //! dependency, ADR-0018), through both listeners with real credentials.
    //! Keys and credentials are made per test; nothing secret is committed.

    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use axum::Router;
    use axum::extract::connect_info::MockConnectInfo;
    use axum::http::{Method, StatusCode};
    use ed25519_dalek::{Signer, SigningKey};
    use futures_util::{SinkExt, StreamExt};
    use refab_config::GrantScope;
    use refab_protocol::commands::Connection;
    use refab_protocol::events::{Hello, PrinterDiscovered, StateSnapshot, TransportKind};
    use refab_protocol::pairing::{Challenge, DevicePublicKey, device_auth_message};
    use refab_protocol::{
        Ack, AckStatus, BridgeBody, BridgeMessage, Command, CommandBody, CommandResult, DeviceId,
        DriverName, HubMessage, MessageId, Outcome, PrinterId,
    };
    use serde_json::{Value, json};
    use tokio::io::DuplexStream;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::protocol::Role;

    use crate::hub::{Hub, Timing};
    use crate::listen::Side;
    use crate::listen::testing::{LAN_PEER, LOOPBACK_PEER, World, call};
    use crate::principal::{AgentKind, AgentPrincipal, Person, PersonVia, Principal};

    /// The Ender 3 profile, as the app sends it (printers-api spec,
    /// "Machine profiles").
    fn ender3_profile() -> Value {
        json!({
            "machine.build_volume_mm": {"x": 220, "y": 220, "z": 250},
            "machine.nozzle_diameter_mm": 0.4,
            "machine.max_nozzle_c": 260,
            "machine.max_bed_c": 110,
            "identity.make": "Creality",
            "identity.model": "Ender 3",
        })
    }

    fn usb(port: &str, product: Option<&str>) -> PrinterDiscovered {
        PrinterDiscovered {
            discovery_key: format!("usb:{port}"),
            transport: TransportKind::Usb,
            driver: DriverName::parse("marlin_usb").ok(),
            name: product.map(str::to_owned),
            model: None,
            address: Some(port.to_owned()),
            source: None,
            needs_key: None,
            checked: None,
            printer_board: None,
            command_id: None,
        }
    }

    pub(crate) struct S {
        pub(crate) w: World,
        pub(crate) hub: Arc<Hub>,
        /// The tray, on 127.0.0.1.
        pub(crate) loopback: Router,
        /// Phones, on the local network.
        pub(crate) lan: Router,
        /// A paired phone's credential.
        pub(crate) phone: String,
    }

    impl S {
        pub(crate) async fn new() -> S {
            let mut w = World::new().await;
            let hub = Hub::with_timing(
                w.app.install.clone(),
                w.app.db.clone(),
                w.app.clock.clone(),
                w.secrets.as_ref(),
                Timing::default(),
            )
            .await
            .unwrap();
            w.app.relay = hub.clone();
            let rt = crate::jobs::Runtime::start(&w.app, hub.clone())
                .await
                .unwrap();
            w.app.jobs.set(rt).unwrap();
            let router = |side, peer: &str| {
                crate::listen::app(side, &w.app, None, w.creds.clone(), w.pairing.clone())
                    .layer(MockConnectInfo(peer.parse::<SocketAddr>().unwrap()))
            };
            let loopback = router(Side::Loopback, LOOPBACK_PEER);
            let lan = router(Side::Lan, LAN_PEER);
            let (_, phone) = w.pair_phone("Pixel").await;
            S {
                hub,
                loopback,
                lan,
                phone,
                w,
            }
        }

        pub(crate) fn tray(&self) -> Principal {
            Principal::Person(Person::new(
                PersonVia::Tray,
                self.w.app.install.person_id.clone(),
            ))
        }

        pub(crate) fn agent(scopes: Vec<GrantScope>) -> Principal {
            Principal::Agent(AgentPrincipal::new(
                crate::ids::agent(),
                AgentKind::Mcp,
                scopes,
                None,
            ))
        }

        /// A request from the paired phone.
        pub(crate) async fn phone(
            &self,
            method: Method,
            path: &str,
            body: Option<Value>,
        ) -> (StatusCode, Value) {
            call(&self.lan, method, path, Some(&self.phone), body).await
        }

        /// `POST /v1/printers/scan` from the phone, in the background, so
        /// the test can play the bridges meanwhile.
        pub(crate) fn scan_from_phone(&self) -> tokio::task::JoinHandle<(StatusCode, Value)> {
            let lan = self.lan.clone();
            let phone = self.phone.clone();
            tokio::spawn(async move {
                call(
                    &lan,
                    Method::POST,
                    "/v1/printers/scan",
                    Some(&phone),
                    Some(json!({})),
                )
                .await
            })
        }

        fn hub_router(&self) -> Router {
            crate::hub::routes(self.hub.clone()).layer(MockConnectInfo(
                LOOPBACK_PEER.parse::<SocketAddr>().unwrap(),
            ))
        }

        async fn hub_post(&self, path: &str, body: Value) -> Value {
            let (status, body) =
                call(&self.hub_router(), Method::POST, path, None, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body
        }

        /// Pair a fake bridge and connect it: hello, an empty snapshot.
        pub(crate) async fn bridge(&self, name: &str) -> Bridge {
            self.bridge_with(name, &["usb"]).await
        }

        /// [`Self::bridge`], saying `capabilities` in its `hello`.
        pub(crate) async fn bridge_with(&self, name: &str, capabilities: &[&str]) -> Bridge {
            let code = crate::hub::BridgePairingCodes::issue(self.hub.as_ref()).unwrap();
            let mut seed = [0u8; 32];
            getrandom::fill(&mut seed).unwrap();
            let key = SigningKey::from_bytes(&seed);
            let public_key = DevicePublicKey::from_bytes(key.verifying_key().to_bytes());
            let body = self
                .hub_post(
                    "/devices/pair",
                    json!({
                        "code": code.code.expose(),
                        "public_key": public_key.to_string(),
                        "name": name,
                    }),
                )
                .await;
            let device_id = DeviceId::parse(body["device_id"].as_str().unwrap()).unwrap();
            let body = self
                .hub_post("/devices/challenge", json!({"device_id": device_id}))
                .await;
            let challenge = Challenge::parse(body["challenge"].as_str().unwrap()).unwrap();
            let sig = key.sign(&device_auth_message(&device_id, &challenge));
            let sig: String = sig.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
            let body = self
                .hub_post(
                    "/devices/session",
                    json!({"device_id": device_id, "challenge": challenge, "signature": sig}),
                )
                .await;
            let grant = self
                .hub
                .accept_session_token(body["session_token"].as_str().unwrap())
                .await
                .unwrap();
            let (server_io, client_io) = tokio::io::duplex(1 << 16);
            let server = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
            tokio::spawn(self.hub.clone().run_session(grant, server));
            let ws = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
            let mut bridge = Bridge {
                ws,
                device_id,
                clock: self.w.app.clock.clone(),
            };
            bridge
                .send(BridgeBody::Hello(Hello {
                    bridge_version: "0.0.0".into(),
                    os: "test".into(),
                    capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
                }))
                .await;
            bridge
                .send(BridgeBody::StateSnapshot(StateSnapshot {
                    printers: vec![],
                }))
                .await;
            for _ in 0..300 {
                if self.hub.is_online(&bridge.device_id) {
                    return bridge;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the bridge never came online");
        }

        /// Add a USB printer on `port` from the phone.
        async fn add(&self, bridge: &Bridge, port: &str, key: Option<&str>) -> PrinterId {
            let (status, res) = self
                .phone(
                    Method::POST,
                    "/v1/printers",
                    Some(json!({
                        "device_id": bridge.device_id,
                        "name": "Ender 3",
                        "driver": "marlin_usb",
                        "connection": {"kind": "usb", "port": port, "baud": 115200},
                        "discovery_key": key,
                    })),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{res}");
            PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap()
        }

        /// Activity entries with this action: (who: `tray`, `phone` or
        /// `agent`; result; detail).
        pub(crate) async fn activity(&self, action: &str) -> Vec<(String, String, Value)> {
            let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
                "SELECT CASE WHEN actor_id LIKE 'phone:%' THEN 'phone'
                             WHEN actor_kind = 'person' THEN actor_id ELSE actor_kind END,
                        result, detail
                 FROM activity WHERE action = ? ORDER BY seq",
            )
            .bind(action)
            .fetch_all(self.w.app.db.pool())
            .await
            .unwrap();
            rows.into_iter()
                .map(|(k, r, d)| {
                    let d = d.and_then(|d| serde_json::from_str(&d).ok());
                    (k, r, d.unwrap_or(Value::Null))
                })
                .collect()
        }
    }

    /// The bridge's end of a session.
    pub(crate) struct Bridge {
        pub(crate) ws: WebSocketStream<DuplexStream>,
        pub(crate) device_id: DeviceId,
        clock: Arc<dyn crate::clock::Clock>,
    }

    impl Bridge {
        pub(crate) async fn send(&mut self, body: BridgeBody) {
            self.send_for(None, body).await;
        }

        /// Send a report, printer-scoped when `printer` is given.
        pub(crate) async fn send_for(&mut self, printer: Option<&PrinterId>, body: BridgeBody) {
            let id = MessageId::parse(&crate::ids::new_id("evt")).unwrap();
            let message = BridgeMessage::new(id, self.clock.now(), printer.cloned(), body).unwrap();
            self.ws
                .send(Message::text(serde_json::to_string(&message).unwrap()))
                .await
                .unwrap();
        }

        /// The next command of `kind`, acking `config.sync` and passing
        /// over anything else on the way.
        pub(crate) async fn command_of(&mut self, kind: &str) -> Command {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                let frame = tokio::time::timeout_at(deadline, self.ws.next())
                    .await
                    .unwrap_or_else(|_| panic!("no {kind} command"))
                    .unwrap()
                    .unwrap();
                let Message::Text(text) = frame else { continue };
                let Ok(HubMessage::Command(c)) = serde_json::from_str::<HubMessage>(text.as_str())
                else {
                    continue;
                };
                if c.body().type_name() == "config.sync" {
                    self.ack(&c, AckStatus::Accepted).await;
                }
                if c.body().type_name() == kind {
                    return *c;
                }
            }
        }

        pub(crate) async fn ack(&mut self, c: &Command, status: AckStatus) {
            self.send(BridgeBody::Ack(Ack {
                command_id: c.id().clone(),
                status,
                detail: None,
            }))
            .await;
        }

        /// Answer the next `discovery.scan` as the bridge core does: one
        /// `printer.discovered` per port, its `result`, then its ack.
        pub(crate) async fn answer_scan(&mut self, ports: &[PrinterDiscovered]) -> Command {
            let scan = self.command_of("discovery.scan").await;
            for p in ports {
                self.send(BridgeBody::PrinterDiscovered(p.clone())).await;
            }
            self.send(BridgeBody::Result(CommandResult {
                command_id: scan.id().clone(),
                outcome: Outcome::Ok,
            }))
            .await;
            self.ack(&scan, AckStatus::Accepted).await;
            scan
        }
    }

    #[tokio::test]
    async fn scan_returns_usb_ports_from_every_bridge() {
        let s = S::new().await;
        let mut workshop = s.bridge("Workshop PC").await;
        let mut garage = s.bridge("Garage PC").await;

        let started = Instant::now();
        let pending = s.scan_from_phone();
        let a = workshop
            .answer_scan(&[usb("COM3", Some("USB-SERIAL CH340")), usb("COM7", None)])
            .await;
        let b = garage.answer_scan(&[usb("COM4", None)]).await;
        let (status, res) = pending.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{res}");
        // Every bridge finished: no waiting out the 3 s.
        assert!(started.elapsed() < Duration::from_secs(2));

        // Each bridge got one device-scoped scan with an ID and an expiry.
        for c in [&a, &b] {
            assert!(c.printer_id().is_none());
            assert!(c.expires_at() > c.ts());
        }
        assert_ne!(a.id(), b.id());

        assert!(res.get("note").is_none(), "{res}");
        let found = res["found"].as_array().unwrap();
        assert_eq!(found.len(), 3, "{res}");
        let entry = |port: &str| {
            found
                .iter()
                .find(|f| f["address"] == port)
                .unwrap_or_else(|| panic!("no {port} in {res}"))
        };
        assert_eq!(
            entry("COM3"),
            &json!({
                "device_id": workshop.device_id,
                "discovery_key": "usb:COM3",
                "transport": "usb",
                "driver": "marlin_usb",
                "name": "USB-SERIAL CH340",
                "model": null,
                "address": "COM3",
                "source": "usb",
                "needs_key": null,
                "checked": null,
                "added_printer_id": null,
            })
        );
        assert_eq!(entry("COM7")["device_id"], json!(workshop.device_id));
        assert_eq!(entry("COM4")["device_id"], json!(garage.device_id));

        // The scan is in the activity log, as the person.
        let log = s.activity("printer.scan").await;
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].0, "phone");
        assert_eq!(log[0].1, "ok");
        assert_eq!(log[0].2, json!({"bridges": 2, "found": 3, "unfinished": 0}));
    }

    #[tokio::test]
    async fn scan_times_out_with_what_it_has() {
        let s = S::new().await;
        let mut quick = s.bridge("Workshop PC").await;
        let mut slow = s.bridge("Garage PC").await;

        let app = s.w.app.clone();
        let tray = s.tray();
        let started = Instant::now();
        let pending = tokio::spawn(async move {
            super::scan_within(&app, &tray, Duration::from_millis(500)).await
        });
        quick.answer_scan(&[usb("COM3", None)]).await;
        // The slow bridge reports one port and never finishes.
        slow.command_of("discovery.scan").await;
        slow.send(BridgeBody::PrinterDiscovered(usb("COM5", None)))
            .await;
        let res = pending.await.unwrap().unwrap();
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(500), "{took:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");

        let ports: Vec<_> = res
            .found
            .iter()
            .map(|f| f.address.clone().unwrap())
            .collect();
        assert_eq!(ports.len(), 2, "{res:?}");
        assert!(ports.contains(&"COM3".to_owned()));
        assert!(ports.contains(&"COM5".to_owned()));
        let note = res.note.unwrap();
        assert!(
            note.starts_with("1 of 2 PC bridge(s) did not finish"),
            "{note}"
        );
        let log = s.activity("printer.scan").await;
        assert_eq!(log[0].2["unfinished"], 1);
    }

    #[tokio::test]
    async fn scan_times_out_with_what_it_has_no_bridge_online() {
        let s = S::new().await;
        let started = Instant::now();
        let (status, res) = s.phone(Method::POST, "/v1/printers/scan", None).await;
        assert_eq!(status, StatusCode::OK, "{res}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "nothing to wait for"
        );
        assert_eq!(res["found"], json!([]));
        assert_eq!(res["note"], super::NO_BRIDGE_NOTE);

        // Without the Device Hub at all, the same plain answer.
        let mut app = s.w.app.clone();
        app.jobs = Default::default();
        let res = super::scan(&app, &s.tray()).await.unwrap();
        assert!(res.found.is_empty());
        assert_eq!(res.note.as_deref(), Some(super::NO_BRIDGE_NOTE));
    }

    #[tokio::test]
    async fn scan_marks_ports_already_added() {
        let s = S::new().await;
        let mut workshop = s.bridge("Workshop PC").await;
        let mut garage = s.bridge("Garage PC").await;
        // Added from an earlier scan, by its discovery key.
        let by_key = s.add(&workshop, "COM3", Some("usb:COM3")).await;
        // Typed by hand: no key, the port in another case.
        let by_port = s.add(&workshop, "com5", None).await;
        // Removed printers do not count.
        let removed = s.add(&workshop, "COM6", Some("usb:COM6")).await;
        let (status, _) = s
            .phone(Method::DELETE, &format!("/v1/printers/{removed}"), None)
            .await;
        assert_eq!(status, StatusCode::OK);

        let pending = s.scan_from_phone();
        workshop
            .answer_scan(&[
                usb("COM3", None),
                usb("COM4", None),
                usb("COM5", None),
                usb("COM6", None),
            ])
            .await;
        // The same port name on another bridge is another printer.
        garage.answer_scan(&[usb("COM3", None)]).await;
        let (status, res) = pending.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{res}");

        let added = |device: &DeviceId, port: &str| {
            res["found"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["device_id"] == json!(device) && f["address"] == port)
                .unwrap_or_else(|| panic!("no {port} in {res}"))["added_printer_id"]
                .clone()
        };
        assert_eq!(added(&workshop.device_id, "COM3"), json!(by_key));
        assert_eq!(added(&workshop.device_id, "COM4"), Value::Null);
        assert_eq!(added(&workshop.device_id, "COM5"), json!(by_port));
        assert_eq!(added(&workshop.device_id, "COM6"), Value::Null);
        assert_eq!(added(&garage.device_id, "COM3"), Value::Null);
    }

    #[tokio::test]
    async fn scan_person_only_or_prepare_scope() {
        let s = S::new().await;

        // A person: the tray on 127.0.0.1, and a paired phone.
        let (status, res) = call(
            &s.loopback,
            Method::POST,
            "/v1/printers/scan",
            Some(s.w.tray()),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        let (status, res) = s.phone(Method::POST, "/v1/printers/scan", None).await;
        assert_eq!(status, StatusCode::OK, "{res}");

        // An agent does not get the route in M1, whatever its scopes.
        let (_, token) =
            s.w.grant(json!(["view", "design", "prepare", "print", "control"]))
                .await;
        let (status, res) = call(
            &s.loopback,
            Method::POST,
            "/v1/printers/scan",
            Some(&token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
        assert_eq!(res["error"]["code"], "human_only");

        // Without a credential, nothing.
        let (status, _) = call(&s.lan, Method::POST, "/v1/printers/scan", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // The service (the `scan_for_printers` tool's path) takes a grant only with `prepare`.
        let err = super::scan(&s.w.app, &S::agent(vec![GrantScope::View]))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "scope_missing");
        let with_prepare = S::agent(vec![GrantScope::View, GrantScope::Prepare]);
        let ok = super::scan(&s.w.app, &with_prepare).await.unwrap();
        assert!(ok.found.is_empty());

        let log = s.activity("printer.scan").await;
        let results: Vec<_> = log
            .iter()
            .map(|(k, r, _)| (k.as_str(), r.as_str()))
            .collect();
        assert_eq!(
            results,
            [
                ("tray", "ok"),
                ("phone", "ok"),
                ("agent", "refused"),
                ("agent", "ok")
            ]
        );
    }

    #[tokio::test]
    async fn added_printer_starts_always_ask() {
        let s = S::new().await;
        let mut bridge = s.bridge("Workshop PC").await;

        let pending = s.scan_from_phone();
        bridge.answer_scan(&[usb("COM3", None)]).await;
        let (_, res) = pending.await.unwrap();
        let found = &res["found"][0];

        // What the app sends for the chosen port.
        let (status, res) = s
            .phone(
                Method::POST,
                "/v1/printers",
                Some(json!({
                    "device_id": found["device_id"],
                    "name": "Ender 3",
                    "driver": found["driver"],
                    "connection": {"kind": "usb", "port": found["address"], "baud": 115200},
                    "discovery_key": found["discovery_key"],
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        assert_eq!(res["access_code_relayed"], false);
        let printer = res["printer"]["printer_id"].as_str().unwrap().to_owned();

        let add = bridge.command_of("printer.add").await;
        assert_eq!(add.printer_id().map(|p| p.as_str()), Some(printer.as_str()));
        let CommandBody::PrinterAdd(body) = add.body() else {
            panic!("not printer.add")
        };
        assert_eq!(
            body.connection,
            Connection::Usb {
                port: "COM3".into(),
                baud: Some(115200)
            }
        );
        assert_eq!(body.discovery_key.as_deref(), Some("usb:COM3"));

        let (status, doc) = s
            .phone(
                Method::GET,
                &format!("/v1/settings/printer/{printer}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{doc}");
        assert_eq!(doc["version"], 0);
        assert_eq!(doc["layer"], json!({}));
        assert_eq!(doc["resolved"]["approval_mode"], "always_ask");
        assert_eq!(
            doc["resolved"]["auto_approve"]["bed_clear_ack"],
            Value::Null
        );
        assert_eq!(doc["local"], json!({"allow_auto_approve": false}));

        // Now it shows as added.
        let pending = s.scan_from_phone();
        bridge.answer_scan(&[usb("COM3", None)]).await;
        let (_, res) = pending.await.unwrap();
        assert_eq!(res["found"][0]["added_printer_id"], json!(printer));
    }

    #[tokio::test]
    async fn ender3_profile_sets_machine_facts() {
        let s = S::new().await;
        let bridge = s.bridge("Workshop PC").await;
        let printer = s.add(&bridge, "COM3", Some("usb:COM3")).await;

        let facts = async || {
            let mut tx = s.w.app.db.read().await.unwrap();
            let ctx = crate::jobs::facts::printer_ctx(&mut tx, &printer)
                .await
                .unwrap()
                .unwrap();
            tx.rollback().await.unwrap();
            ctx.settings
        };
        // Before the profile the caps are unknown: heating is refused.
        let before = facts().await;
        assert_eq!(before.nozzle_cap_c(), None);
        assert_eq!(before.bed_cap_c(), None);

        // The app applies it as one ordinary change by the person.
        let (status, res) = s
            .phone(
                Method::PATCH,
                &format!("/v1/settings/printer/{printer}"),
                Some(json!({"set": ender3_profile()})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        assert_eq!(res["version"], 1);
        let resolved = &res["settings"]["resolved"];
        assert_eq!(resolved["machine"]["max_nozzle_c"], 260);
        assert_eq!(resolved["machine"]["max_bed_c"], 110);
        assert_eq!(resolved["machine"]["nozzle_diameter_mm"], 0.4);
        assert_eq!(resolved["machine"]["build_volume_mm"]["x"], 220.0);
        assert_eq!(resolved["machine"]["build_volume_mm"]["z"], 250.0);
        assert_eq!(resolved["identity"]["make"], "Creality");
        assert_eq!(resolved["identity"]["model"], "Ender 3");
        // The person's own caps stay "the printer's max"; nothing else moved.
        assert_eq!(resolved["safety"]["max_nozzle_c"], Value::Null);
        assert_eq!(resolved["approval_mode"], "always_ask");
        assert_eq!(res["settings"]["violations"], json!([]));

        // The facts the policy checks are now known.
        let after = facts().await;
        assert_eq!(after.nozzle_cap_c(), Some(260));
        assert_eq!(after.bed_cap_c(), Some(110));
        assert_eq!(after.machine.nozzle_diameter_mm, Some(0.4));

        // Recorded as the phone's change.
        let (_, versions) = s
            .phone(
                Method::GET,
                &format!("/v1/settings/printer/{printer}/versions"),
                None,
            )
            .await;
        let v = &versions["versions"][0];
        assert_eq!(v["actor_kind"], "person");
        assert!(v["actor_id"].as_str().unwrap().starts_with("phone:"), "{v}");
    }

    // --- Adding, removing and stopping through the real hub -----------------
    // The hub records every command in its own write transaction, so the
    // fleet service must not hold one while it sends. These ran into SQLite's
    // 10 s busy timeout before (`database is locked`): adding answered
    // `bridge_offline`, Stop Printer `503` after 10 s.

    /// The access code a test types; it must reach the bridge and nothing else.
    const CODE: &str = "AC-31c9-TEST-ONLY-CODE";

    #[tokio::test]
    async fn add_printer_through_the_hub_relays_the_code_once() {
        let s = S::new().await;
        let mut bridge = s.bridge("Workshop PC").await;
        let started = Instant::now();
        let (status, res) = s
            .phone(
                Method::POST,
                "/v1/printers",
                Some(json!({
                    "device_id": bridge.device_id,
                    "name": "Ender 3",
                    "driver": "marlin_usb",
                    "connection": {"kind": "usb", "port": "COM3", "baud": 115200},
                    "access_code": CODE,
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(res["access_code_relayed"], true);
        assert!(!res.to_string().contains(CODE));
        let add = bridge.command_of("printer.add").await;
        let CommandBody::PrinterAdd(body) = add.body() else {
            panic!("not printer.add")
        };
        assert_eq!(body.access_code.as_ref().map(|c| c.expose()), Some(CODE));
        // A config.sync with the new printer follows.
        bridge.command_of("config.sync").await;

        let added = s.activity("printer.added").await;
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].2["access_code_relayed"], true);
        let all: Vec<(String,)> = sqlx::query_as("SELECT COALESCE(detail, '') FROM activity")
            .fetch_all(s.w.app.db.pool())
            .await
            .unwrap();
        assert!(all.iter().all(|(d,)| !d.contains(CODE)));
        assert!(!s.w.on_disk(CODE), "the code is stored nowhere");
    }

    #[tokio::test]
    async fn add_printer_bridge_offline_stores_nothing() {
        let s = S::new().await;
        let bridge = s.bridge("Workshop PC").await;
        let device = bridge.device_id.clone();
        drop(bridge);
        for _ in 0..300 {
            if !s.hub.is_online(&device) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!s.hub.is_online(&device));

        let started = Instant::now();
        let (status, res) = s
            .phone(
                Method::POST,
                "/v1/printers",
                Some(json!({
                    "device_id": device,
                    "name": "Ender 3",
                    "driver": "marlin_usb",
                    "connection": {"kind": "usb", "port": "COM3"},
                    "access_code": CODE,
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{res}");
        assert_eq!(res["error"]["code"], "bridge_offline");
        assert!(started.elapsed() < Duration::from_secs(1));
        let (_, listed) = s.phone(Method::GET, "/v1/printers", None).await;
        assert_eq!(listed["printers"], json!([]));
        let (layers,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM settings_layers WHERE scope = 'printer'")
                .fetch_one(s.w.app.db.pool())
                .await
                .unwrap();
        assert_eq!(layers, 0);
        let failed = s.activity("printer.add_failed").await;
        assert_eq!(failed.len(), 1);
        assert!(!failed[0].2.to_string().contains(CODE));
        assert!(!s.w.on_disk(CODE));
    }

    #[tokio::test]
    async fn stop_and_remove_through_the_hub_answer_promptly() {
        let s = S::new().await;
        let mut bridge = s.bridge("Workshop PC").await;
        let printer = s.add(&bridge, "COM3", Some("usb:COM3")).await;
        bridge.command_of("printer.add").await;

        let started = Instant::now();
        let (status, res) = s
            .phone(Method::POST, &format!("/v1/printers/{printer}/stop"), None)
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{res}");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "Stop Printer took {:?}",
            started.elapsed()
        );
        let stop = bridge.command_of("printer.emergency_stop").await;
        assert_eq!(stop.printer_id(), Some(&printer));
        let log = s.activity("printer.stop").await;
        assert_eq!(log.len(), 1);
        assert_eq!((log[0].0.as_str(), log[0].1.as_str()), ("phone", "ok"));

        let started = Instant::now();
        let (status, res) = s
            .phone(Method::DELETE, &format!("/v1/printers/{printer}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        assert_eq!(res, json!({"removed": true, "relayed": true}));
        assert!(started.elapsed() < Duration::from_millis(500));
        let remove = bridge.command_of("printer.remove").await;
        assert_eq!(remove.printer_id(), Some(&printer));
        assert_eq!(s.activity("printer.removed").await.len(), 1);

        // With the bridge gone, Stop says so at once.
        let other = s.add(&bridge, "COM4", None).await;
        let device = bridge.device_id.clone();
        drop(bridge);
        for _ in 0..300 {
            if !s.hub.is_online(&device) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let started = Instant::now();
        let (status, res) = s
            .phone(Method::POST, &format!("/v1/printers/{other}/stop"), None)
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{res}");
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(
            res["error"]["message"]
                .as_str()
                .unwrap()
                .contains("power switch")
        );
    }

    // --- Agents: the `scan_for_printers` and `add_printer` tools (M1-20) ----
    // Through the real tool layer (`tools::call`, with the grant, scope and
    // kill-switch checks), the real services and the real hub, with the
    // fake bridge answering each fresh scan.

    use crate::tools::{ToolError, ToolOutput};
    use refab_protocol::AgentId;

    /// The baud an agent-added USB printer gets (printers-api spec).
    const BAUD: u32 = 115_200;

    /// A network printer, as a bridge would report one.
    fn network(host: &str) -> PrinterDiscovered {
        PrinterDiscovered {
            discovery_key: format!("net:{host}"),
            transport: TransportKind::Network,
            driver: DriverName::parse("moonraker").ok(),
            name: Some("Voron 2.4".into()),
            model: None,
            address: Some(format!("{host}:7125")),
            source: None,
            needs_key: None,
            checked: None,
            printer_board: None,
            command_id: None,
        }
    }

    impl S {
        /// An outside agent's grant, as a person creates it in the tray.
        async fn agent_grant(
            &self,
            scopes: &[GrantScope],
            printers: Option<Vec<PrinterId>>,
        ) -> AgentId {
            let person = Person::new(PersonVia::Tray, self.w.app.install.person_id.clone());
            crate::grants::create(
                &self.w.app.db,
                &person,
                crate::grants::NewGrant {
                    name: "Claude Desktop".into(),
                    scopes: scopes.to_vec(),
                    printers,
                },
            )
            .await
            .unwrap()
            .grant
            .agent_id
        }

        /// Run `tool` as `agent` in the background, so the test can play
        /// the bridges meanwhile.
        fn tool(
            &self,
            agent: &AgentId,
            tool: &'static str,
            input: Value,
        ) -> tokio::task::JoinHandle<Result<ToolOutput, ToolError>> {
            let app = self.w.app.clone();
            let agent = agent.clone();
            tokio::spawn(async move { crate::tools::call(&app, &agent, tool, input).await })
        }

        /// `add_printer` for the entry `key` on `bridge`, the bridge
        /// answering the fresh scan with `ports`.
        async fn agent_add(
            &self,
            agent: &AgentId,
            bridge: &mut Bridge,
            key: &str,
            ports: &[PrinterDiscovered],
        ) -> Result<ToolOutput, ToolError> {
            let pending = self.tool(
                agent,
                "add_printer",
                json!({"device_id": bridge.device_id, "discovery_key": key, "name": "  Ender 3  "}),
            );
            bridge.answer_scan(ports).await;
            pending.await.unwrap()
        }

        /// Printers on this install (not removed).
        async fn printer_count(&self) -> i64 {
            let (n,): (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM printers WHERE removed_at IS NULL")
                    .fetch_one(self.w.app.db.pool())
                    .await
                    .unwrap();
            n
        }

        /// Activity entries with this action: (actor kind, actor ID,
        /// result, detail).
        async fn log_of(&self, action: &str) -> Vec<(String, Option<String>, String, Value)> {
            let rows: Vec<(String, Option<String>, String, Option<String>)> = sqlx::query_as(
                "SELECT actor_kind, actor_id, result, detail FROM activity WHERE action = ? ORDER BY seq",
            )
            .bind(action)
            .fetch_all(self.w.app.db.pool())
            .await
            .unwrap();
            rows.into_iter()
                .map(|(k, id, r, d)| {
                    let d = d.and_then(|d| serde_json::from_str(&d).ok());
                    (k, id, r, d.unwrap_or(Value::Null))
                })
                .collect()
        }
    }

    const PREPARE: &[GrantScope] = &[GrantScope::View, GrantScope::Prepare];

    #[tokio::test]
    async fn scan_for_printers_returns_found_and_note() {
        let s = S::new().await;
        let agent = s.agent_grant(PREPARE, None).await;

        // No bridge connected: nothing found, and the note says why.
        let out = s
            .tool(&agent, "scan_for_printers", json!({}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            out.result,
            json!({"found": [], "note": super::NO_BRIDGE_NOTE})
        );
        crate::tools::check_output("scan_for_printers", &out.result).unwrap();
        assert!(out.summary.contains("not connected"), "{}", out.summary);

        // A bridge sees two ports, one of them already added by a person.
        let mut bridge = s.bridge("Workshop PC").await;
        let taken = s.add(&bridge, "COM3", Some("usb:COM3")).await;
        let pending = s.tool(&agent, "scan_for_printers", json!({}));
        let scan = bridge
            .answer_scan(&[usb("COM3", None), usb("COM4", Some("USB-SERIAL CH340"))])
            .await;
        let out = pending.await.unwrap().unwrap();
        // The bridge got one device-scoped scan with an ID and an expiry.
        assert!(scan.printer_id().is_none());
        assert!(scan.expires_at() > scan.ts());
        crate::tools::check_output("scan_for_printers", &out.result).unwrap();
        assert!(out.result.get("note").is_none(), "{}", out.result);
        assert_eq!(
            out.result["found"],
            json!([
                {
                    "device_id": bridge.device_id, "discovery_key": "usb:COM3", "transport": "usb",
                    "driver": "marlin_usb", "name": null, "model": null, "address": "COM3",
                    "source": "usb", "needs_key": null, "checked": null,
                    "added_printer_id": taken,
                },
                {
                    "device_id": bridge.device_id, "discovery_key": "usb:COM4", "transport": "usb",
                    "driver": "marlin_usb", "name": "USB-SERIAL CH340", "model": null,
                    "address": "COM4", "source": "usb", "needs_key": null, "checked": null,
                    "added_printer_id": null,
                },
            ])
        );
        assert_eq!(out.summary, "2 printer(s) found, 1 not added yet.");

        // Each scan is logged with the agent; nothing found is stored.
        let log = s.log_of("printer.scan").await;
        assert_eq!(log.len(), 2);
        for (kind, id, result, _) in &log {
            assert_eq!(kind, "agent");
            assert_eq!(id.as_deref(), Some(agent.as_str()));
            assert_eq!(result, "ok");
        }
        assert_eq!(log[1].3, json!({"bridges": 1, "found": 2, "unfinished": 0}));
        assert_eq!(s.printer_count().await, 1);
    }

    #[tokio::test]
    async fn agent_add_printer_usb_only() {
        let s = S::new().await;
        let agent = s.agent_grant(PREPARE, None).await;
        let mut bridge = s.bridge("Workshop PC").await;
        let no_driver = PrinterDiscovered {
            driver: None,
            ..usb("COM9", None)
        };
        let ports = [network("192.168.1.50"), no_driver, usb("COM3", None)];

        // A network printer, and a USB port no driver handles: refused,
        // with a pointer to the app; nothing stored or sent.
        for key in ["net:192.168.1.50", "usb:COM9"] {
            let err = s
                .agent_add(&agent, &mut bridge, key, &ports)
                .await
                .unwrap_err();
            assert_eq!(err.code, "bad_input", "{key}");
            assert!(
                err.message.contains("Printers in the Refab app"),
                "{key}: {}",
                err.message
            );
        }
        assert_eq!(s.printer_count().await, 0);
        assert!(s.log_of("printer.added").await.is_empty());

        // A USB port with a driver: added, the connection built by the server.
        let out = s
            .agent_add(&agent, &mut bridge, "usb:COM3", &ports)
            .await
            .unwrap();
        crate::tools::check_output("add_printer", &out.result).unwrap();
        let add = bridge.command_of("printer.add").await;
        let CommandBody::PrinterAdd(body) = add.body() else {
            panic!("not printer.add")
        };
        assert_eq!(
            body.connection,
            Connection::Usb {
                port: "COM3".into(),
                baud: Some(BAUD)
            }
        );
        assert_eq!(body.driver.as_str(), "marlin_usb");
        assert_eq!(body.discovery_key.as_deref(), Some("usb:COM3"));
        assert_eq!(body.name, "Ender 3", "trimmed");
        assert_eq!(
            add.printer_id().map(|p| p.to_string()),
            out.result["printer_id"].as_str().map(str::to_owned)
        );
        assert_eq!(s.printer_count().await, 1);
    }

    #[tokio::test]
    async fn agent_add_printer_never_takes_an_access_code() {
        let s = S::new().await;
        let agent = s.agent_grant(PREPARE, None).await;
        let mut bridge = s.bridge("Workshop PC").await;

        // No field of the tool's input takes a secret, a driver or a
        // connection; trying one is `bad_input`, before any scan.
        let def = crate::tools::registry()
            .iter()
            .find(|d| d.name == "add_printer")
            .unwrap();
        let fields: Vec<&String> = def.input_schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(fields, ["device_id", "discovery_key", "name"]);
        for (field, value) in [
            ("access_code", json!(CODE)),
            ("driver", json!("marlin_usb")),
            ("connection", json!({"kind": "usb", "port": "COM3"})),
        ] {
            let mut input = json!({"device_id": bridge.device_id, "discovery_key": "usb:COM3", "name": "Ender 3"});
            input[field] = value;
            let err = s
                .tool(&agent, "add_printer", input)
                .await
                .unwrap()
                .unwrap_err();
            assert_eq!(err.code, "bad_input", "{field}");
            assert!(!err.message.contains(CODE));
        }
        assert!(s.log_of("printer.scan").await.is_empty(), "no scan ran");

        // Added: printer.add carries no code, and none is relayed or logged.
        let out = s
            .agent_add(&agent, &mut bridge, "usb:COM3", &[usb("COM3", None)])
            .await
            .unwrap();
        let add = bridge.command_of("printer.add").await;
        let CommandBody::PrinterAdd(body) = add.body() else {
            panic!("not printer.add")
        };
        assert!(body.access_code.is_none());
        let added = s.log_of("printer.added").await;
        assert_eq!(added[0].3["access_code_relayed"], false);
        assert!(!out.result.to_string().contains("access_code"));
        let all: Vec<(String,)> = sqlx::query_as("SELECT COALESCE(detail, '') FROM activity")
            .fetch_all(s.w.app.db.pool())
            .await
            .unwrap();
        assert!(all.iter().all(|(d,)| !d.contains(CODE)));
        assert!(!s.w.on_disk(CODE));
    }

    #[tokio::test]
    async fn agent_added_printer_is_always_ask_with_no_profile() {
        let s = S::new().await;
        let agent = s.agent_grant(PREPARE, None).await;
        let mut bridge = s.bridge("Workshop PC").await;
        let out = s
            .agent_add(&agent, &mut bridge, "usb:COM3", &[usb("COM3", None)])
            .await
            .unwrap();
        let printer = PrinterId::parse(out.result["printer_id"].as_str().unwrap()).unwrap();
        assert_eq!(out.result["in_allow_list"], true);
        assert_eq!(out.result["printer"]["driver"], "marlin_usb");
        assert_eq!(
            out.result["printer"]["connection"],
            json!({"kind": "usb", "port": "COM3", "baud": BAUD})
        );
        assert!(out.summary.contains("always_ask"), "{}", out.summary);
        assert!(out.summary.contains("settings card"), "{}", out.summary);

        // Its layer is empty: always_ask, nothing inherited, no profile.
        let (status, doc) = s
            .phone(
                Method::GET,
                &format!("/v1/settings/printer/{printer}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{doc}");
        assert_eq!(doc["version"], 0);
        assert_eq!(doc["layer"], json!({}));
        assert_eq!(doc["resolved"]["approval_mode"], "always_ask");
        assert_eq!(doc["resolved"]["machine"]["max_nozzle_c"], Value::Null);
        assert_eq!(doc["resolved"]["machine"]["max_bed_c"], Value::Null);
        assert_eq!(doc["resolved"]["identity"]["model"], Value::Null);
        // No settings change followed the add.
        let (_, versions) = s
            .phone(
                Method::GET,
                &format!("/v1/settings/printer/{printer}/versions"),
                None,
            )
            .await;
        assert_eq!(versions["versions"], json!([]), "{versions}");
        // So its caps are unknown, and the policy refuses heating.
        let mut tx = s.w.app.db.read().await.unwrap();
        let ctx = crate::jobs::facts::printer_ctx(&mut tx, &printer)
            .await
            .unwrap()
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(ctx.settings.nozzle_cap_c(), None);
        assert_eq!(ctx.settings.bed_cap_c(), None);
    }

    #[tokio::test]
    async fn agent_add_printer_not_seen_now_is_not_found() {
        let s = S::new().await;
        let agent = s.agent_grant(PREPARE, None).await;
        let mut bridge = s.bridge("Workshop PC").await;

        // Seen in an earlier scan, unplugged since: the fresh scan decides.
        let err = s
            .agent_add(&agent, &mut bridge, "usb:COM3", &[usb("COM4", None)])
            .await
            .unwrap_err();
        assert_eq!(err.code, "not_found");
        assert!(err.message.contains("scan_for_printers"), "{}", err.message);

        // The same key on a bridge that is not connected, or unknown.
        let other = s.bridge("Garage PC").await;
        let other_id = other.device_id.clone();
        drop(other);
        for _ in 0..300 {
            if !s.hub.is_online(&other_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for device in [other_id, crate::ids::device()] {
            let started = Instant::now();
            let err = s
                .tool(
                    &agent,
                    "add_printer",
                    json!({"device_id": device, "discovery_key": "usb:COM3", "name": "Ender 3"}),
                )
                .await
                .unwrap()
                .unwrap_err();
            assert_eq!(err.code, "not_found", "{device}");
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "nothing to wait for"
            );
        }
        assert_eq!(s.printer_count().await, 0);
        assert!(s.log_of("printer.added").await.is_empty());
    }

    #[tokio::test]
    async fn agent_add_printer_already_added_is_conflict() {
        let s = S::new().await;
        let agent = s.agent_grant(PREPARE, None).await;
        let mut bridge = s.bridge("Workshop PC").await;
        // A person added COM3 by hand, without a discovery key.
        let taken = s.add(&bridge, "COM3", None).await;

        let err = s
            .agent_add(&agent, &mut bridge, "usb:COM3", &[usb("COM3", None)])
            .await
            .unwrap_err();
        assert_eq!(err.code, "already_added");
        assert!(err.message.contains(taken.as_str()), "{}", err.message);
        assert_eq!(s.printer_count().await, 1);
        let tool_log = s.log_of("tool.called").await;
        let last = tool_log.last().unwrap();
        assert_eq!(last.2, "refused");
        assert_eq!(
            last.3,
            json!({"tool": "add_printer", "code": "already_added"})
        );
    }

    #[tokio::test]
    async fn agent_add_printer_suspended_by_kill_switch() {
        let s = S::new().await;
        let agent = s.agent_grant(PREPARE, None).await;
        let mut bridge = s.bridge("Workshop PC").await;
        crate::kill_switch::engage(&s.w.app, &s.tray())
            .await
            .unwrap();

        for (tool, input) in [
            ("scan_for_printers", json!({})),
            (
                "add_printer",
                json!({"device_id": bridge.device_id, "discovery_key": "usb:COM3", "name": "Ender 3"}),
            ),
        ] {
            let err = s.tool(&agent, tool, input).await.unwrap().unwrap_err();
            assert_eq!(err.code, "suspended_by_kill_switch", "{tool}");
        }
        // The service refuses the suspended grant on its own too.
        let mut tx = s.w.app.db.read().await.unwrap();
        let grant = crate::grants::get(&mut tx, &agent).await.unwrap().unwrap();
        tx.rollback().await.unwrap();
        let req = super::AddFound {
            device_id: bridge.device_id.clone(),
            discovery_key: "usb:COM3".into(),
            name: "Ender 3".into(),
        };
        let err = super::add_found(&s.w.app, &Principal::Agent(grant.principal()), req)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "scope_missing");

        // No scan reached the bridge and nothing was added.
        assert!(
            s.log_of("printer.scan").await.is_empty(),
            "no scan while suspended"
        );
        assert_eq!(s.printer_count().await, 0);
        let refused = s.log_of("printer.add_failed").await;
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].2, "refused");

        // A person re-enables agents: the next call works.
        crate::kill_switch::release(&s.w.app, &s.tray())
            .await
            .unwrap();
        s.agent_add(&agent, &mut bridge, "usb:COM3", &[usb("COM3", None)])
            .await
            .unwrap();
        assert_eq!(s.printer_count().await, 1);
    }

    #[tokio::test]
    async fn agent_add_printer_logged_with_the_agent() {
        let s = S::new().await;
        let mut bridge = s.bridge("Workshop PC").await;
        let existing = s.add(&bridge, "COM4", Some("usb:COM4")).await;
        // This agent's grant lists printers: the new one is not among them.
        let agent = s.agent_grant(PREPARE, Some(vec![existing.clone()])).await;

        let out = s
            .agent_add(&agent, &mut bridge, "usb:COM3", &[usb("COM3", None)])
            .await
            .unwrap();
        let printer = out.result["printer_id"].as_str().unwrap().to_owned();

        let added = s.log_of("printer.added").await;
        let (kind, id, result, detail) = added.last().unwrap();
        assert_eq!(kind, "agent");
        assert_eq!(id.as_deref(), Some(agent.as_str()));
        assert_eq!(result, "ok");
        assert_eq!(detail["device_id"], json!(bridge.device_id));
        assert_eq!(detail["access_code_relayed"], false);
        let (printer_logged,): (Option<String>,) = sqlx::query_as(
            "SELECT printer_id FROM activity WHERE action = 'printer.added' ORDER BY seq DESC LIMIT 1",
        )
        .fetch_one(s.w.app.db.pool())
        .await
        .unwrap();
        assert_eq!(printer_logged.as_deref(), Some(printer.as_str()));
        // The fresh scan and the tool call are the agent's too.
        let scans = s.log_of("printer.scan").await;
        assert_eq!(scans.last().unwrap().1.as_deref(), Some(agent.as_str()));
        let calls = s.log_of("tool.called").await;
        let (kind, id, result, detail) = calls.last().unwrap();
        assert_eq!((kind.as_str(), result.as_str()), ("agent", "ok"));
        assert_eq!(id.as_deref(), Some(agent.as_str()));
        assert_eq!(detail, &json!({"tool": "add_printer", "code": "ok"}));

        // The new printer is in no grant's allow-list, and the result says so.
        assert_eq!(out.result["in_allow_list"], false);
        assert!(
            out.summary
                .contains("not in this agent's printer allow-list"),
            "{}",
            out.summary
        );
        let listed = s
            .tool(&agent, "list_printers", json!({}))
            .await
            .unwrap()
            .unwrap();
        let ids: Vec<&str> = listed.result["printers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["printer_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [existing.as_str()]);
    }
}
