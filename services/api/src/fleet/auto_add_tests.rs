//! Printers added as they are found (W-09, ADR-0058; W-11, ADR-0060;
//! desktop-app spec, "Printers added as they are found"), against the
//! Device Hub with fake bridges (the discovery tests' harness).

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use futures_util::StreamExt;
use refab_protocol::events::{
    CapabilitiesReport, DiscoverySource, PrinterDiscovered, PrinterState, PrinterStateChanged,
    TransportKind,
};
use refab_protocol::{
    AckStatus, BridgeBody, CommandBody, CommandResult, DriverName, HubMessage, Outcome, PrinterId,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

use super::auto_add::{
    AutoAdd, FIRST_SCAN_AFTER, SCAN_EVERY, due_scans, first_name, is_keyless_network, unique_name,
};
use super::discovery::tests::{Bridge, S};
use crate::hub::LiveEvent;
use crate::listen::testing::call;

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
        printer_board: Some(true),
        command_id: None,
    }
}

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

fn report(machine_type: &str) -> CapabilitiesReport {
    serde_json::from_value(json!({
        "firmware": "Marlin 2.0.8.2",
        "machine_type": machine_type,
        "sd_upload": false,
        "auto_temp_report": true,
        "filament_sensor": false,
        "abl": false,
        "camera": false,
        "material_slots": 1,
    }))
    .unwrap()
}

/// The server's auto-add, fed from the hub's live reports by the test.
struct Auto {
    add: Arc<AutoAdd>,
    live: broadcast::Receiver<LiveEvent>,
}

impl Auto {
    fn new(s: &S) -> Auto {
        Auto {
            add: AutoAdd::new(&s.w.app),
            live: s.hub.subscribe(),
        }
    }

    /// Hand every report that arrives within a moment to the auto-add.
    async fn pump(&mut self) {
        while let Ok(Ok(event)) =
            tokio::time::timeout(Duration::from_millis(300), self.live.recv()).await
        {
            self.add.handle(event).await;
        }
    }
}

/// Every command the bridge gets within a moment, by type.
async fn commands(bridge: &mut Bridge) -> Vec<String> {
    let mut seen = vec![];
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_millis(300), bridge.ws.next()).await
    {
        let Message::Text(text) = frame else { continue };
        if let Ok(HubMessage::Command(c)) = serde_json::from_str::<HubMessage>(text.as_str()) {
            seen.push(c.body().type_name().to_owned());
        }
    }
    seen
}

async fn printers(s: &S) -> Vec<Value> {
    let (status, res) = s.phone(Method::GET, "/v1/printers", None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    res["printers"].as_array().unwrap().clone()
}

async fn notices(s: &S) -> Vec<(String, String)> {
    sqlx::query_as("SELECT kind, title FROM notifications ORDER BY seq")
        .fetch_all(s.w.app.db.pool())
        .await
        .unwrap()
}

fn id_of(p: &Value) -> PrinterId {
    PrinterId::parse(p["printer_id"].as_str().unwrap()).unwrap()
}

#[test]
fn names_come_from_the_model_then_the_port() {
    let mut d = usb("COM3", Some("USB-SERIAL CH340"));
    assert_eq!(first_name(&d), "USB-SERIAL CH340");
    d.model = Some("Ender-3".into());
    assert_eq!(first_name(&d), "Ender-3");
    assert_eq!(first_name(&usb("COM7", None)), "USB printer on COM7");
    let taken = ["Ender-3".to_owned(), "Ender-3 (2)".to_owned()];
    assert_eq!(unique_name("Ender-3", &taken), "Ender-3 (3)");
    assert_eq!(unique_name("Prusa MK4", &taken), "Prusa MK4");
}

#[tokio::test]
async fn usb_auto_add_adds_once_named_by_model() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);

    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM3", None)))
        .await;
    auto.pump().await;
    let list = printers(&s).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["name"], "USB printer on COM3");
    let first = id_of(&list[0]);
    let added = s.activity("printer.added").await;
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].0, "system");
    assert_eq!(added[0].2["auto"], true, "{added:?}");

    // The firmware names its model: the printer takes it, then the notice.
    bridge
        .send_for(
            Some(&first),
            BridgeBody::PrinterCapabilities(Box::new(report("Ender-3"))),
        )
        .await;
    auto.pump().await;
    assert_eq!(printers(&s).await[0]["name"], "Ender-3");
    assert_eq!(
        notices(&s).await,
        vec![("printer.changed".to_owned(), "Added Ender-3".to_owned())]
    );

    // Seen again (the watch after a reconnect, or a second report): never
    // added twice, nor renamed twice, nor noticed twice.
    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM3", None)))
        .await;
    bridge
        .send_for(
            Some(&first),
            BridgeBody::PrinterCapabilities(Box::new(report("Ender-3 Pro"))),
        )
        .await;
    auto.pump().await;
    let list = printers(&s).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "Ender-3");
    assert_eq!(notices(&s).await.len(), 1);

    // Removed by the person: not added back by itself.
    let (status, res) = call(
        &s.loopback,
        Method::DELETE,
        &format!("/v1/printers/{first}"),
        Some(s.w.tray()),
        None,
    )
    .await;
    assert!(status.is_success(), "{res}");
    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM3", None)))
        .await;
    auto.pump().await;
    assert!(printers(&s).await.is_empty());

    // A second printer of the same model: "(2)".
    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM4", None)))
        .await;
    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM5", None)))
        .await;
    auto.pump().await;
    let list = printers(&s).await;
    assert_eq!(list.len(), 2, "{list:?}");
    for p in &list {
        bridge
            .send_for(
                Some(&id_of(p)),
                BridgeBody::PrinterCapabilities(Box::new(report("Ender-3"))),
            )
            .await;
        auto.pump().await;
    }
    let mut names: Vec<String> = printers(&s)
        .await
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["Ender-3", "Ender-3 (2)"]);
}

#[tokio::test]
async fn usb_auto_add_keeps_a_name_someone_gave() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);
    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM3", None)))
        .await;
    auto.pump().await;
    let p = id_of(&printers(&s).await[0]);
    let (status, res) = s
        .phone(
            Method::PATCH,
            &format!("/v1/printers/{p}"),
            Some(json!({"name": "Big one"})),
        )
        .await;
    assert!(status.is_success(), "{res}");
    bridge
        .send_for(
            Some(&p),
            BridgeBody::PrinterCapabilities(Box::new(report("Ender-3"))),
        )
        .await;
    auto.pump().await;
    assert_eq!(printers(&s).await[0]["name"], "Big one");
    assert_eq!(
        notices(&s).await,
        vec![("printer.changed".to_owned(), "Added Big one".to_owned())]
    );
}

/// Read-only detection: the only command a found port causes is
/// `printer.add` (and the settings it syncs): no motion, heat or job.
#[tokio::test]
async fn usb_auto_add_sends_only_printer_add() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);
    let _ = commands(&mut bridge).await;
    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM3", Some("CH340"))))
        .await;
    auto.pump().await;
    let p = id_of(&printers(&s).await[0]);
    bridge
        .send_for(
            Some(&p),
            BridgeBody::PrinterCapabilities(Box::new(report("Ender-3"))),
        )
        .await;
    auto.pump().await;
    auto.add.tick().await;
    let seen = commands(&mut bridge).await;
    assert!(seen.contains(&"printer.add".to_owned()), "{seen:?}");
    for kind in &seen {
        assert!(
            kind == "printer.add" || kind == "config.sync",
            "{kind} sent: {seen:?}"
        );
    }
}

#[tokio::test]
async fn usb_auto_add_waits_while_a_printer_is_busy() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);
    // A printer already on this PC, added by a person, printing.
    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM3", None)))
        .await;
    auto.pump().await;
    let busy = id_of(&printers(&s).await[0]);
    bridge
        .send_for(
            Some(&busy),
            BridgeBody::PrinterState(PrinterStateChanged {
                state: PrinterState::Printing,
                job_id: None,
            }),
        )
        .await;
    auto.pump().await;

    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM4", None)))
        .await;
    auto.pump().await;
    assert_eq!(printers(&s).await.len(), 1);
    assert_eq!(auto.add.waiting_count(), 1);
    auto.add.tick().await;
    assert_eq!(printers(&s).await.len(), 1, "still busy");

    bridge
        .send_for(
            Some(&busy),
            BridgeBody::PrinterState(PrinterStateChanged {
                state: PrinterState::Idle,
                job_id: None,
            }),
        )
        .await;
    auto.pump().await;
    auto.add.tick().await;
    assert_eq!(printers(&s).await.len(), 2);
    assert_eq!(auto.add.waiting_count(), 0);
}

#[tokio::test]
async fn usb_auto_add_never_adds_network_printers() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);
    bridge
        .send(BridgeBody::PrinterDiscovered(network("192.168.1.40")))
        .await;
    auto.pump().await;
    assert!(printers(&s).await.is_empty());
    // A probe's answer (it carries its `command_id`) is never added.
    let mut scanned = usb("COM3", None);
    scanned.command_id = Some(serde_json::from_value(json!(crate::ids::new_id("cmd"))).unwrap());
    bridge.send(BridgeBody::PrinterDiscovered(scanned)).await;
    auto.pump().await;
    assert!(printers(&s).await.is_empty());
    assert!(s.activity("printer.added").await.is_empty());
}

/// Only a port the bridge reports as a printer board is added by itself: a
/// phone's modem port (seen on the owner's PC: a Samsung phone's `USB Serial
/// Device`, 04E8:6860) and a report from an older bridge without
/// `printer_board` are not; a CH340 is.
#[tokio::test]
async fn usb_auto_add_adds_only_printer_boards() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);
    let mut phone = usb("COM4", Some("USB Serial Device"));
    phone.printer_board = Some(false);
    bridge.send(BridgeBody::PrinterDiscovered(phone)).await;
    let mut older = usb("COM5", None);
    older.printer_board = None;
    bridge.send(BridgeBody::PrinterDiscovered(older)).await;
    auto.pump().await;
    auto.add.tick().await;
    assert!(printers(&s).await.is_empty());
    let seen = commands(&mut bridge).await;
    assert!(!seen.contains(&"printer.add".to_owned()), "{seen:?}");

    bridge
        .send(BridgeBody::PrinterDiscovered(usb(
            "COM3",
            Some("USB Serial"),
        )))
        .await;
    auto.pump().await;
    let added = printers(&s).await;
    assert_eq!(added.len(), 1, "{added:?}");
    assert_eq!(added[0]["name"], "USB Serial");
}

#[tokio::test]
async fn usb_auto_add_off_adds_nothing() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);
    let (status, res) = call(
        &s.loopback,
        Method::PUT,
        "/v1/printers/auto-add",
        Some(s.w.tray()),
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let changed = s.activity("printers.auto_add_changed").await;
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].0, "tray");

    bridge
        .send(BridgeBody::PrinterDiscovered(usb("COM3", None)))
        .await;
    auto.pump().await;
    auto.add.tick().await;
    assert!(printers(&s).await.is_empty());
    let seen = commands(&mut bridge).await;
    assert!(!seen.contains(&"printer.add".to_owned()), "{seen:?}");
}

#[tokio::test]
async fn auto_add_usb_route_is_tray_only() {
    let s = S::new().await;
    // W-11: `/v1/printers/auto-add` (called `auto-add-usb` before).
    let path = "/v1/printers/auto-add";
    let (status, res) = call(&s.loopback, Method::GET, path, Some(s.w.tray()), None).await;
    assert_eq!(
        (status, res.clone()),
        (StatusCode::OK, json!({"enabled": true}))
    );

    for (method, body) in [
        (Method::GET, None),
        (Method::PUT, Some(json!({"enabled": false}))),
    ] {
        let (status, res) = s.phone(method.clone(), path, body.clone()).await;
        assert_eq!(
            (status, res["error"]["code"].clone()),
            (StatusCode::FORBIDDEN, json!("tray_only")),
            "{method} {res}"
        );
        let (_, token) =
            s.w.grant(json!(["view", "design", "prepare", "print", "control"]))
                .await;
        let (status, res) = call(&s.loopback, method.clone(), path, Some(&token), body).await;
        assert_eq!(
            (status, res["error"]["code"].clone()),
            (StatusCode::FORBIDDEN, json!("human_only")),
            "{method} {res}"
        );
        let (status, _) = call(&s.lan, method, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    // Unchanged, and no tool reaches it.
    let (_, res) = call(&s.loopback, Method::GET, path, Some(s.w.tray()), None).await;
    assert_eq!(res["enabled"], true);
    assert!(
        crate::tools::registry()
            .iter()
            .all(|t| !t.name.contains("auto_add"))
    );
    // A bad body is refused.
    let (status, _) = call(
        &s.loopback,
        Method::PUT,
        path,
        Some(s.w.tray()),
        Some(json!({"enabled": "yes"})),
    )
    .await;
    assert!(status.is_client_error());
}

// --- Network printers that need no key (W-11, ADR-0060 item 7) -------------

/// A network printer the bridge found by mDNS and checked, needing no key.
fn keyless(host: &str, key: &str) -> PrinterDiscovered {
    let mut d = network(host);
    d.discovery_key = key.into();
    d.source = Some(DiscoverySource::Mdns);
    d.checked = Some(true);
    d.needs_key = Some(false);
    d
}

/// Answer the next `printer.add` (the bridge's check) with ok, and answer
/// nothing else; the commands seen until then, by type.
async fn pass_the_check(bridge: &mut Bridge) -> (Vec<String>, CommandBody) {
    let mut seen = vec![];
    loop {
        let Some(Ok(frame)) = tokio::time::timeout(Duration::from_secs(10), bridge.ws.next())
            .await
            .expect("printer.add within 10 s")
        else {
            panic!("the socket closed")
        };
        let Message::Text(text) = frame else { continue };
        let Ok(HubMessage::Command(c)) = serde_json::from_str::<HubMessage>(text.as_str()) else {
            continue;
        };
        seen.push(c.body().type_name().to_owned());
        if c.body().type_name() == "printer.add" {
            bridge.ack(&c, AckStatus::Accepted).await;
            bridge
                .send(BridgeBody::Result(CommandResult {
                    command_id: c.id().clone(),
                    outcome: Outcome::Ok,
                }))
                .await;
            return (seen, c.body().clone());
        }
    }
}

/// Feed the auto-add while the bridge answers its check.
async fn pump_while_checked(auto: Auto, bridge: &mut Bridge) -> (Auto, Vec<String>, CommandBody) {
    let mut auto = auto;
    let pumping = tokio::spawn(async move {
        auto.pump().await;
        auto
    });
    let (seen, body) = pass_the_check(bridge).await;
    (pumping.await.unwrap(), seen, body)
}

#[test]
fn only_checked_keyless_mdns_printers_qualify() {
    assert!(is_keyless_network(&keyless("192.168.1.40", "net:a")));
    let mut needs_key = keyless("192.168.1.41", "net:b");
    needs_key.needs_key = Some(true);
    let mut unchecked = keyless("192.168.1.42", "net:c");
    unchecked.checked = Some(false);
    let mut typed = keyless("192.168.1.43", "net:d");
    typed.source = Some(DiscoverySource::Typed);
    let mut probed = keyless("192.168.1.44", "net:e");
    probed.command_id = Some(serde_json::from_value(json!(crate::ids::new_id("cmd"))).unwrap());
    let mut no_address = keyless("192.168.1.45", "net:f");
    no_address.address = None;
    for d in [
        needs_key,
        unchecked,
        typed,
        probed,
        no_address,
        network("192.168.1.46"),
        usb("COM3", None),
    ] {
        assert!(!is_keyless_network(&d), "{d:?}");
    }
    let mut unnamed = keyless("192.168.1.40", "net:a");
    unnamed.name = None;
    assert_eq!(first_name(&unnamed), "Network printer at 192.168.1.40");
}

#[test]
fn network_scans_30_s_after_connecting_then_every_10_minutes() {
    let mut last = std::collections::HashMap::new();
    let t0 = std::time::Instant::now();
    let pc = vec!["dev_a".to_owned()];
    assert!(due_scans(&mut last, &pc, t0).is_empty(), "not at once");
    assert!(
        due_scans(
            &mut last,
            &pc,
            t0 + FIRST_SCAN_AFTER - Duration::from_secs(1)
        )
        .is_empty()
    );
    let first = t0 + FIRST_SCAN_AFTER;
    assert_eq!(due_scans(&mut last, &pc, first), pc);
    assert!(due_scans(&mut last, &pc, first + SCAN_EVERY - Duration::from_secs(1)).is_empty());
    assert_eq!(due_scans(&mut last, &pc, first + SCAN_EVERY), pc);
    // Gone, then back: 30 s after it connects again.
    let later = first + SCAN_EVERY + Duration::from_secs(5);
    assert!(due_scans(&mut last, &[], later).is_empty());
    assert!(due_scans(&mut last, &pc, later).is_empty());
    assert_eq!(due_scans(&mut last, &pc, later + FIRST_SCAN_AFTER), pc);
}

#[tokio::test]
async fn network_auto_add_only_for_keyless_printers() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let mut auto = Auto::new(&s);
    let _ = commands(&mut bridge).await;

    // Needs a key, unchecked, typed: listed for `Add printer`, never added.
    let mut needs_key = keyless("192.168.1.41", "net:moonraker:bb");
    needs_key.needs_key = Some(true);
    let mut unchecked = keyless("192.168.1.42", "net:moonraker:cc");
    unchecked.checked = Some(false);
    let mut typed = keyless("192.168.1.43", "net:moonraker:dd");
    typed.source = Some(DiscoverySource::Typed);
    for d in [needs_key, unchecked, typed] {
        bridge.send(BridgeBody::PrinterDiscovered(d)).await;
    }
    auto.pump().await;
    auto.add.tick().await;
    assert!(printers(&s).await.is_empty());
    let seen = commands(&mut bridge).await;
    assert!(!seen.contains(&"printer.add".to_owned()), "{seen:?}");

    // A checked keyless Moonraker found by mDNS: added, no key, logged as
    // the system's, named by what it reports.
    bridge
        .send(BridgeBody::PrinterDiscovered(keyless(
            "192.168.1.40",
            "net:moonraker:aa",
        )))
        .await;
    let (mut auto, _, body) = pump_while_checked(auto, &mut bridge).await;
    let CommandBody::PrinterAdd(add) = body else {
        panic!()
    };
    assert!(add.access_code.is_none());
    assert_eq!(
        add.connection,
        refab_protocol::commands::Connection::Network {
            host: "192.168.1.40".into(),
            port: Some(7125),
            tls: false,
        }
    );
    let list = printers(&s).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["name"], "Voron 2.4");
    let added = s.activity("printer.added").await;
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].0, "system");
    assert_eq!(added[0].2["auto"], true, "{added:?}");
    assert_eq!(added[0].2["access_code_relayed"], false, "{added:?}");

    // Seen again: never twice.
    bridge
        .send(BridgeBody::PrinterDiscovered(keyless(
            "192.168.1.40",
            "net:moonraker:aa",
        )))
        .await;
    auto.pump().await;
    assert_eq!(printers(&s).await.len(), 1);

    // Off: nothing.
    let (status, _) = call(
        &s.loopback,
        Method::PUT,
        "/v1/printers/auto-add",
        Some(s.w.tray()),
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    bridge
        .send(BridgeBody::PrinterDiscovered(keyless(
            "192.168.1.50",
            "net:moonraker:ee",
        )))
        .await;
    auto.pump().await;
    assert_eq!(printers(&s).await.len(), 1);
}

/// Read-only: the only commands a found keyless printer causes are
/// `printer.add` (the bridge's own check) and the settings it syncs.
#[tokio::test]
async fn network_auto_add_sends_only_printer_add() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let auto = Auto::new(&s);
    let _ = commands(&mut bridge).await;
    bridge
        .send(BridgeBody::PrinterDiscovered(keyless(
            "192.168.1.40",
            "net:moonraker:aa",
        )))
        .await;
    let (auto, before, _) = pump_while_checked(auto, &mut bridge).await;
    auto.add.tick().await;
    let mut seen = before;
    seen.extend(commands(&mut bridge).await);
    assert!(seen.contains(&"printer.add".to_owned()), "{seen:?}");
    for kind in &seen {
        assert!(
            kind == "printer.add" || kind == "config.sync",
            "{kind} sent: {seen:?}"
        );
    }
}

/// Its temperature limits stay unknown until a person's `Looks right`:
/// nothing writes `machine.max_nozzle_c` or `machine.max_bed_c`.
#[tokio::test]
async fn network_auto_add_limits_stay_unknown() {
    let s = S::new().await;
    let mut bridge = s.bridge("Workshop PC").await;
    let auto = Auto::new(&s);
    let _ = commands(&mut bridge).await;
    bridge
        .send(BridgeBody::PrinterDiscovered(keyless(
            "192.168.1.40",
            "net:moonraker:aa",
        )))
        .await;
    let (auto, _, _) = pump_while_checked(auto, &mut bridge).await;
    auto.add.tick().await;
    let p = id_of(&printers(&s).await[0]);
    let (nozzle, bed): (Option<f64>, Option<f64>) = sqlx::query_as(
        "SELECT json_extract(settings, '$.\"machine.max_nozzle_c\"'),
                json_extract(settings, '$.\"machine.max_bed_c\"')
         FROM settings_layers WHERE scope = 'printer' AND scope_id = ?",
    )
    .bind(p.as_str())
    .fetch_optional(s.w.app.db.pool())
    .await
    .unwrap()
    .unwrap_or((None, None));
    assert_eq!((nozzle, bed), (None, None));
    // Every settings version of it was written by the system or detection,
    // never as a person's.
    let people: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM settings_versions
         WHERE scope = 'printer' AND scope_id = ? AND actor_kind = 'person'",
    )
    .bind(p.as_str())
    .fetch_one(s.w.app.db.pool())
    .await
    .unwrap();
    assert_eq!(people.0, 0);
}
