//! Printers: the access code is relayed once and kept nowhere; stop and
//! remove reach the bridge.

mod common;

use std::sync::atomic::Ordering;

use axum::http::{Method, StatusCode};
use common::{Harness, dump_all_rows, raw_log_capture};
use refab_protocol::CommandBody;
use serde_json::{Value, json};

macro_rules! harness {
    () => {
        match (raw_log_capture(), Harness::new().await).1 {
            Some(h) => h,
            None => return,
        }
    };
}

const CODE: &str = "AC-7f3e91b2-SECRET-ZZ";

fn bambu(device: &str, name: &str, code: &str) -> Value {
    json!({
        "device_id": device, "name": name, "driver": "bambu_lan",
        "connection": {"kind": "network", "host": "192.168.1.20"},
        "access_code": code, "discovery_key": "serial:01S00A123456789",
    })
}

#[tokio::test]
async fn printer_access_code_relayed_once_never_stored_or_logged() {
    let h = harness!();
    let (token, account, _) = h.sign_up("access_code").await;
    let device = h.pair_bridge(&account).await;
    h.relay.take();

    let capture = raw_log_capture();
    let (status, res) = h
        .call(
            Method::POST,
            "/v1/printers",
            Some(&token),
            Some(bambu(device.as_str(), "X1 Carbon", CODE)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let printer = res["printer"]["printer_id"].as_str().unwrap().to_owned();
    let (_, listed) = h
        .call(Method::GET, "/v1/printers", Some(&token), None)
        .await;
    let (_, one) = h
        .call(
            Method::GET,
            &format!("/v1/printers/{printer}"),
            Some(&token),
            None,
        )
        .await;
    let (_, log) = h
        .call(Method::GET, "/v1/activity", Some(&token), None)
        .await;

    // Relayed exactly once, to this account's bridge, for this printer.
    let sent = h.relay.take();
    let adds: Vec<_> = sent
        .iter()
        .filter_map(|(a, d, p, body)| match body {
            CommandBody::PrinterAdd(add) => Some((a, d, p, add)),
            _ => None,
        })
        .collect();
    assert_eq!(adds.len(), 1, "one printer.add");
    let (a, d, p, add) = adds[0];
    assert_eq!((a, d), (&account, &device));
    assert_eq!(p.as_ref().map(|p| p.as_str()), Some(printer.as_str()));
    assert_eq!(add.access_code.as_ref().map(|c| c.expose()), Some(CODE));
    assert_eq!(add.discovery_key.as_deref(), Some("serial:01S00A123456789"));
    // Nothing else sent to the bridge carries it.
    for (_, _, _, body) in sent
        .iter()
        .filter(|s| !matches!(s.3, CommandBody::PrinterAdd(_)))
    {
        assert!(!serde_json::to_string(body).unwrap().contains(CODE));
    }

    // Not in any response.
    for body in [&res, &listed, &one, &log] {
        assert!(
            !body.to_string().contains(CODE),
            "response holds the code: {body}"
        );
    }
    assert_eq!(res["access_code_relayed"], true);
    // Not in any row of any table.
    let rows = dump_all_rows(&h.owner).await;
    assert!(rows.contains(&printer), "the dump covers the new printer");
    assert!(!rows.contains(CODE), "the database holds the code");
    // Not in any log line, at any level, before redaction.
    let logs = capture.text();
    assert!(
        logs.contains("/v1/printers"),
        "the capture saw the request: {logs}"
    );
    assert!(!logs.contains(CODE), "the code was logged:\n{logs}");
    // The activity entry records only that a code was relayed.
    let added = log["activity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "printer.added")
        .expect("printer.added logged");
    assert_eq!(added["detail"]["access_code_relayed"], true);
}

#[tokio::test]
async fn printer_add_with_bridge_offline_stores_nothing() {
    let h = harness!();
    let (token, account, _) = h.sign_up("offline_add").await;
    let device = h.pair_bridge(&account).await;
    h.relay.offline.store(true, Ordering::SeqCst);
    let (status, res) = h
        .call(
            Method::POST,
            "/v1/printers",
            Some(&token),
            Some(bambu(device.as_str(), "Offline P1S", CODE)),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "bridge_offline");
    let (_, listed) = h
        .call(Method::GET, "/v1/printers", Some(&token), None)
        .await;
    assert_eq!(listed["printers"], json!([]));
    assert!(!dump_all_rows(&h.owner).await.contains(CODE));
    let (_, log) = h
        .call(Method::GET, "/v1/activity", Some(&token), None)
        .await;
    assert!(
        log["activity"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "printer.add_failed")
    );
}

#[tokio::test]
async fn printer_add_checks_the_bridge_belongs_to_the_account() {
    let h = harness!();
    let (token, _, _) = h.sign_up("foreign_bridge").await;
    let (_, other, _) = h.sign_up("bridge_owner").await;
    let foreign = h.pair_bridge(&other).await;
    h.relay.take();
    let (status, res) = h
        .call(
            Method::POST,
            "/v1/printers",
            Some(&token),
            Some(bambu(foreign.as_str(), "Not mine", CODE)),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{res}");
    assert!(
        h.relay.take().is_empty(),
        "sent to another account's bridge"
    );
}

#[tokio::test]
async fn stop_and_remove_reach_the_bridge() {
    let h = harness!();
    let (token, account, _) = h.sign_up("stop_remove").await;
    let device = h.pair_bridge(&account).await;
    let printer = h.add_printer(&token, &device, None).await;
    h.relay.take();

    let stop = format!("/v1/printers/{printer}/stop");
    let (status, res) = h.call(Method::POST, &stop, Some(&token), None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{res}");
    let sent = h.relay.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(sent[0].3, CommandBody::PrinterEmergencyStop(_)));
    assert_eq!(sent[0].2.as_ref(), Some(&printer));

    // With the bridge offline, Stop says so and points at the power switch.
    h.relay.offline.store(true, Ordering::SeqCst);
    let (status, res) = h.call(Method::POST, &stop, Some(&token), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{res}");
    assert!(
        res["error"]["message"]
            .as_str()
            .unwrap()
            .contains("power switch")
    );
    h.relay.offline.store(false, Ordering::SeqCst);

    let path = format!("/v1/printers/{printer}");
    let (status, res) = h.call(Method::DELETE, &path, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["relayed"], true);
    assert!(
        h.relay
            .take()
            .iter()
            .any(|s| matches!(s.3, CommandBody::PrinterRemove(_)))
    );
    let (status, _) = h.call(Method::GET, &path, Some(&token), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, log) = h
        .call(Method::GET, "/v1/activity", Some(&token), None)
        .await;
    let actions: Vec<&str> = log["activity"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert!(actions.contains(&"printer.stop"));
    assert!(actions.contains(&"printer.removed"));
}
