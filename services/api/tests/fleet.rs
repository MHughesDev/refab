//! Printers: the access code is relayed once and kept nowhere; stop and
//! remove reach the bridge.

mod common;

use axum::http::{Method, StatusCode};
use common::{Harness, any_file_contains, dump_all_rows, raw_log_capture};
use refab_api::secrets::{SecretName, SecretStore};
use refab_protocol::CommandBody;
use serde_json::{Value, json};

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
    let capture = raw_log_capture();
    let h = Harness::new().await;
    let device = h.pair_bridge().await;
    h.relay.take();

    let (status, res) = h
        .call(
            Method::POST,
            "/v1/printers",
            Some(&h.phone),
            Some(bambu(device.as_str(), "X1 Carbon", CODE)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let printer = res["printer"]["printer_id"].as_str().unwrap().to_owned();
    let (_, listed) = h
        .call(Method::GET, "/v1/printers", Some(&h.tray), None)
        .await;
    let (_, one) = h
        .call(
            Method::GET,
            &format!("/v1/printers/{printer}"),
            Some(&h.tray),
            None,
        )
        .await;
    let (_, settings) = h
        .call(
            Method::GET,
            &format!("/v1/settings/printer/{printer}"),
            Some(&h.tray),
            None,
        )
        .await;
    let log = h.activity().await;

    // Relayed exactly once, to this bridge, for this printer.
    let sent = h.relay.take();
    let adds: Vec<_> = sent
        .iter()
        .filter_map(|(d, p, body)| match body {
            CommandBody::PrinterAdd(add) => Some((d, p, add)),
            _ => None,
        })
        .collect();
    assert_eq!(adds.len(), 1, "one printer.add");
    let (d, p, add) = adds[0];
    assert_eq!(d, &device);
    assert_eq!(p.as_ref().map(|p| p.as_str()), Some(printer.as_str()));
    assert_eq!(add.access_code.as_ref().map(|c| c.expose()), Some(CODE));
    assert_eq!(add.discovery_key.as_deref(), Some("serial:01S00A123456789"));
    // Nothing else sent to the bridge carries it.
    for (_, _, body) in sent
        .iter()
        .filter(|s| !matches!(s.2, CommandBody::PrinterAdd(_)))
    {
        assert!(!serde_json::to_string(body).unwrap().contains(CODE));
    }

    // Not in any response.
    for body in [&res, &listed, &one, &settings, &Value::Array(log.clone())] {
        assert!(
            !body.to_string().contains(CODE),
            "response holds the code: {body}"
        );
    }
    assert_eq!(res["access_code_relayed"], true);
    // Not in any row of any table, nor anywhere on disk (the database, its
    // write-ahead log, the files folder).
    let rows = dump_all_rows(&h.app.db).await;
    assert!(rows.contains(&printer), "the dump covers the new printer");
    assert!(!rows.contains(CODE), "the database holds the code");
    assert!(
        any_file_contains(&h.data.0, printer.as_bytes()),
        "the disk scan sees the new printer"
    );
    assert!(
        !any_file_contains(&h.data.0, CODE.as_bytes()),
        "a file in the data folder holds the code"
    );
    // Not in the server's secret store either (the bridge keeps it).
    for name in [
        SecretName::MODEL_API_KEY,
        SecretName::APPROVAL_TOKEN_SIGNING_KEY,
        SecretName::TLS_KEY,
    ] {
        let got = h
            .secrets
            .get(&SecretName::new(name).unwrap())
            .await
            .unwrap();
        assert!(got.is_none(), "{name}");
    }
    // Not in any log line, at any level, before redaction.
    let logs = capture.text();
    assert!(
        logs.contains("/v1/printers"),
        "the capture saw the request: {logs}"
    );
    assert!(!logs.contains(CODE), "the code was logged:\n{logs}");
    // The activity entry records only that a code was relayed.
    let added = log
        .iter()
        .find(|e| e["action"] == "printer.added")
        .expect("printer.added logged");
    assert_eq!(added["detail"]["access_code_relayed"], true);
    assert_eq!(added["actor_id"], "phone:pho_test");
}

#[tokio::test]
async fn printer_add_with_bridge_offline_stores_nothing() {
    let _capture = raw_log_capture();
    let h = Harness::new().await;
    let device = h.pair_bridge().await;
    h.relay.set_offline(true);
    let (status, res) = h
        .call(
            Method::POST,
            "/v1/printers",
            Some(&h.tray),
            Some(bambu(device.as_str(), "Offline P1S", CODE)),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "bridge_offline");
    let (_, listed) = h
        .call(Method::GET, "/v1/printers", Some(&h.tray), None)
        .await;
    assert_eq!(listed["printers"], json!([]));
    assert!(!dump_all_rows(&h.app.db).await.contains(CODE));
    assert!(!any_file_contains(&h.data.0, CODE.as_bytes()));
    assert!(
        h.activity()
            .await
            .iter()
            .any(|e| e["action"] == "printer.add_failed")
    );
}

#[tokio::test]
async fn printer_add_needs_a_known_bridge() {
    let _capture = raw_log_capture();
    let h = Harness::new().await;
    let unknown = refab_api::ids::device();
    let (status, res) = h
        .call(
            Method::POST,
            "/v1/printers",
            Some(&h.tray),
            Some(bambu(unknown.as_str(), "Nowhere", CODE)),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{res}");
    assert!(h.relay.take().is_empty());
}

#[tokio::test]
async fn stop_and_remove_reach_the_bridge() {
    let _capture = raw_log_capture();
    let h = Harness::new().await;
    let device = h.pair_bridge().await;
    let printer = h.add_printer(&device, None).await;
    h.relay.take();

    let stop = format!("/v1/printers/{printer}/stop");
    let (status, res) = h.call(Method::POST, &stop, Some(&h.phone), None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{res}");
    let sent = h.relay.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(sent[0].2, CommandBody::PrinterEmergencyStop(_)));
    assert_eq!(sent[0].1.as_ref(), Some(&printer));

    // With the bridge offline, Stop says so and points at the power switch.
    h.relay.set_offline(true);
    let (status, res) = h.call(Method::POST, &stop, Some(&h.tray), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{res}");
    assert!(
        res["error"]["message"]
            .as_str()
            .unwrap()
            .contains("power switch")
    );
    h.relay.set_offline(false);

    let path = format!("/v1/printers/{printer}");
    let (status, res) = h.call(Method::DELETE, &path, Some(&h.tray), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["relayed"], true);
    assert!(
        h.relay
            .take()
            .iter()
            .any(|s| matches!(s.2, CommandBody::PrinterRemove(_)))
    );
    let (status, _) = h.call(Method::GET, &path, Some(&h.tray), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let actions: Vec<String> = h
        .activity()
        .await
        .iter()
        .map(|e| e["action"].as_str().unwrap().to_owned())
        .collect();
    assert!(actions.iter().any(|a| a == "printer.stop"));
    assert!(actions.iter().any(|a| a == "printer.removed"));
}
