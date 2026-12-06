//! Event ingest: dedupe, the snapshot replacing the shadow, fan-out.

use std::time::Duration;

use refab_protocol::events::{LocalSettings, PauseReason, PrinterState, PrinterStateChanged};
use refab_protocol::{BridgeBody, BridgeMessage, PrinterId};
use tokio::sync::broadcast;

use super::{H, evt_id, snapshot_of, t0};
use crate::hub::LiveEvent;

fn state(s: PrinterState) -> BridgeBody {
    BridgeBody::PrinterState(PrinterStateChanged {
        state: s,
        job_id: None,
    })
}

/// Printer state changes that reached the fan-out, for `printer`.
async fn states_seen(
    rx: &mut broadcast::Receiver<LiveEvent>,
    printer: &PrinterId,
) -> Vec<PrinterState> {
    let mut out = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
        if let LiveEvent::Bridge {
            printer_id: Some(p),
            body: BridgeBody::PrinterState(c),
            ..
        } = event
            && &p == printer
        {
            out.push(c.state);
        }
    }
    out
}

#[tokio::test]
async fn events_deduplicated_by_id() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    let mut live = h.hub.subscribe();

    let printing = BridgeMessage::new(
        evt_id(),
        t0(),
        Some(p.clone()),
        state(PrinterState::Printing),
    )
    .unwrap();
    client.send_message(&printing).await;
    client.send_message(&printing).await;
    // Another message that reuses the ID is the same message: dropped.
    let impostor = BridgeMessage::new(
        printing.id().clone(),
        t0(),
        Some(p.clone()),
        state(PrinterState::Error {
            code: "x".into(),
            message: "x".into(),
        }),
    )
    .unwrap();
    client.send_message(&impostor).await;
    let idle = client
        .send(Some(p.clone()), state(PrinterState::Idle))
        .await;

    assert_eq!(
        states_seen(&mut live, &p).await,
        vec![PrinterState::Printing, PrinterState::Idle]
    );
    assert_eq!(h.shadow_kind(&p).await.as_deref(), Some("idle"));

    // Across a reconnect, too.
    drop(client);
    h.until(async || !h.hub.is_online(&a.device_id)).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    let mut live = h.hub.subscribe();
    let replay = BridgeMessage::new(
        idle.id().clone(),
        t0(),
        Some(p.clone()),
        state(PrinterState::Paused {
            reason: PauseReason::Panel,
        }),
    )
    .unwrap();
    client.send_message(&replay).await;
    assert_eq!(states_seen(&mut live, &p).await, vec![]);
    assert_eq!(h.shadow_kind(&p).await.as_deref(), Some("idle"));

    let (n,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM hub_events WHERE device_id = ? AND event_id = ?")
            .bind(a.device_id.as_str())
            .bind(printing.id().as_str())
            .fetch_one(h.db.pool())
            .await
            .unwrap();
    assert_eq!(n, 1);

    // Dedupe records older than 24 h are pruned on the next hello.
    drop(client);
    h.until(async || !h.hub.is_online(&a.device_id)).await;
    h.clock.advance(24 * 3600 + 1);
    let _client = h.online(&a, std::slice::from_ref(&p)).await;
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM hub_events WHERE event_id = ?")
        .bind(printing.id().as_str())
        .fetch_one(h.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn snapshot_replaces_shadow() {
    let h = H::new().await;
    let a = h.pair().await;
    let other = h.pair().await;
    let p1 = h.add_printer(&a.device_id).await;
    let p2 = h.add_printer(&a.device_id).await;
    let foreign = h.add_printer(&other.device_id).await;

    let mut client = h.connect(&a).await;
    client.hello().await;
    let mut both = snapshot_of(&[p1.clone(), p2.clone()], PrinterState::Printing);
    both.printers[0].local_settings = LocalSettings {
        allow_auto_approve: true,
        interrupted_at: None,
    };
    client.send(None, BridgeBody::StateSnapshot(both)).await;
    let _sync = client.command().await;
    assert_eq!(h.shadow_kind(&p1).await.as_deref(), Some("printing"));
    assert_eq!(h.shadow_kind(&p2).await.as_deref(), Some("printing"));
    let (local,): (String,) =
        sqlx::query_as("SELECT local_settings FROM printer_shadow WHERE printer_id = ?")
            .bind(p1.as_str())
            .fetch_one(h.db.pool())
            .await
            .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&local).unwrap(),
        serde_json::json!({"allow_auto_approve": true})
    );

    // Reconnect: the new snapshot is the whole truth. p2 is not in it, and a
    // printer of another bridge in it is ignored.
    drop(client);
    h.until(async || !h.hub.is_online(&a.device_id)).await;
    h.clock.advance(10);
    let mut client = h.connect(&a).await;
    client.hello().await;
    let snap = client
        .send(
            None,
            BridgeBody::StateSnapshot(snapshot_of(
                &[p1.clone(), foreign.clone()],
                PrinterState::Idle,
            )),
        )
        .await;
    let _sync = client.command().await;
    assert_eq!(h.shadow_kind(&p1).await.as_deref(), Some("idle"));
    assert_eq!(
        h.shadow_kind(&p2).await,
        None,
        "not in the snapshot: no state"
    );
    assert_eq!(
        h.shadow_kind(&foreign).await,
        None,
        "another bridge's printer"
    );

    // A buffered report older than the snapshot is history: it does not
    // replace the snapshot's state. A newer one does.
    let older = snap.ts().checked_add_seconds(-5).unwrap();
    let old = BridgeMessage::new(
        evt_id(),
        older,
        Some(p1.clone()),
        state(PrinterState::Printing),
    )
    .unwrap();
    client.send_message(&old).await;
    h.clock.advance(1);
    client
        .send(Some(p1.clone()), state(PrinterState::Busy))
        .await;
    h.until(async || h.shadow_kind(&p1).await.as_deref() == Some("busy"))
        .await;
}

/// `printer.capabilities` (ADR-0033): the hub stores the report as the
/// printer's detected settings and sends the bridge a fresh `config.sync`,
/// even though it already had one on connect; the same report again
/// changes nothing and sends nothing.
#[tokio::test]
async fn capabilities_report_stored_and_synced() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    let report: refab_protocol::events::CapabilitiesReport =
        serde_json::from_value(serde_json::json!({
            "firmware": "Marlin 2.0.8.2", "sd_upload": true, "auto_temp_report": true,
            "filament_sensor": false, "abl": true, "camera": false, "material_slots": 1,
            "leveling": "mesh", "mesh_saved": true,
        }))
        .unwrap();
    client
        .send(
            Some(p.clone()),
            BridgeBody::PrinterCapabilities(Box::new(report.clone())),
        )
        .await;
    let sync = client.command().await;
    assert_eq!(sync.body().type_name(), "config.sync");
    let (settings, version): (String, i64) = sqlx::query_as(
        "SELECT settings, version FROM settings_layers WHERE scope = 'printer' AND scope_id = ?",
    )
    .bind(p.as_str())
    .fetch_one(h.db.pool())
    .await
    .unwrap();
    let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
    assert_eq!(settings["capabilities.leveling"], "mesh");
    assert_eq!(version, 1);

    client
        .send(
            Some(p.clone()),
            BridgeBody::PrinterCapabilities(Box::new(report)),
        )
        .await;
    assert!(client.quiet_for(300).await, "nothing changed: no sync");
}

/// The detected entries of `printer`'s logbook, oldest first: event, kind, question.
async fn detected_entries(h: &H, printer: &PrinterId) -> Vec<(String, String, Option<String>)> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT json_extract(detected, '$.event'), kind, json_extract(question, '$.text')
         FROM printer_log WHERE printer_id = ? AND source = 'detected' ORDER BY at, entry_id",
    )
    .bind(printer.as_str())
    .fetch_all(h.db.pool())
    .await
    .unwrap();
    rows
}

/// A runout pause in a state report is a detected `problem` asking `Did
/// you load new filament?`; the same pause reported again adds nothing. An
/// error while printing is a print the firmware stopped (`problem`, no
/// question), with the driver's code and never its message; an error while
/// idle is not (printer-logbook.md, "What is detected").
#[tokio::test]
async fn state_reports_detect_runout_and_firmware_stop() {
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    let mut live = h.hub.subscribe();
    let runout = || {
        state(PrinterState::Paused {
            reason: PauseReason::Runout,
        })
    };
    for body in [
        state(PrinterState::Printing),
        runout(),
        runout(),
        state(PrinterState::Printing),
        state(PrinterState::Error {
            code: "E_THERMAL_RUNAWAY".into(),
            message: "Thermal runaway, PRINTER HALTED".into(),
        }),
        state(PrinterState::Idle),
        state(PrinterState::Error {
            code: "E_DISCONNECTED".into(),
            message: "x".into(),
        }),
    ] {
        client.send(Some(p.clone()), body).await;
    }
    assert_eq!(states_seen(&mut live, &p).await.len(), 7);
    assert_eq!(
        detected_entries(&h, &p).await,
        vec![
            (
                "filament_runout".into(),
                "problem".into(),
                Some("Did you load new filament?".into())
            ),
            ("firmware_stopped_print".into(), "problem".into(), None),
        ]
    );
    let (detail,): (String,) = sqlx::query_as(
        "SELECT detected FROM printer_log WHERE printer_id = ?
         AND json_extract(detected, '$.event') = 'firmware_stopped_print'",
    )
    .bind(p.as_str())
    .fetch_one(h.db.pool())
    .await
    .unwrap();
    assert!(detail.contains("E_THERMAL_RUNAWAY"), "{detail}");
    assert!(!detail.contains("HALTED"), "never the driver's message");
}

/// The printer's own `seen_at` (printers-api.md): moved by a state the
/// printer answered with and by telemetry, kept through `offline` and `error`.
#[tokio::test]
async fn seen_at_is_the_printers_own_last_answer() {
    use refab_protocol::events::Telemetry;
    let h = H::new().await;
    let a = h.pair().await;
    let p = h.add_printer(&a.device_id).await;
    let mut client = h.online(&a, std::slice::from_ref(&p)).await;
    let seen_at = async || -> Option<i64> {
        sqlx::query_as::<_, (Option<i64>,)>(
            "SELECT seen_at FROM printer_shadow WHERE printer_id = ?",
        )
        .bind(p.as_str())
        .fetch_optional(h.db.pool())
        .await
        .unwrap()
        .and_then(|(s,)| s)
    };
    let set_seen_at = async |v: i64| {
        sqlx::query("UPDATE printer_shadow SET seen_at = ? WHERE printer_id = ?")
            .bind(v)
            .bind(p.as_str())
            .execute(h.db.pool())
            .await
            .unwrap();
    };

    // Unplugged: offline and error keep the time it last answered. Each
    // step waits for a change only that message makes.
    client
        .send(Some(p.clone()), state(PrinterState::Offline))
        .await;
    h.until(async || h.shadow_kind(&p).await.as_deref() == Some("offline"))
        .await;
    set_seen_at(100).await;
    client
        .send(
            Some(p.clone()),
            state(PrinterState::Error {
                code: "halted".into(),
                message: "The printer stopped itself.".into(),
            }),
        )
        .await;
    h.until(async || h.shadow_kind(&p).await.as_deref() == Some("error"))
        .await;
    assert_eq!(seen_at().await, Some(100));

    // Back: a state it answered with.
    client
        .send(Some(p.clone()), state(PrinterState::Idle))
        .await;
    h.until(async || seen_at().await.is_some_and(|s| s > 100))
        .await;
    assert_eq!(h.shadow_kind(&p).await.as_deref(), Some("idle"));

    // A reading is an answer.
    set_seen_at(100).await;
    client
        .send(
            Some(p.clone()),
            BridgeBody::PrinterTelemetry(Telemetry {
                temps: vec![],
                progress_pct: None,
                layer: None,
                eta_s: None,
                job_id: None,
            }),
        )
        .await;
    h.until(async || seen_at().await.is_some_and(|s| s > 100))
        .await;
}
