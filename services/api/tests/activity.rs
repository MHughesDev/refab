//! The activity log records every action, and the API's own log subscriber
//! keeps secrets out of log lines.

mod common;

use axum::http::{Method, StatusCode};
use common::{Harness, call_raw, production_log_capture};
use refab_protocol::{DeviceId, PrinterId, Secret};
use serde_json::{Value, json};

/// One action.
#[derive(Debug)]
enum Step {
    PairBridge,
    AddPrinter,
    AddPrinterOffline,
    ChangeSettings,
    RefusedSettings,
    RevertSettings,
    CreateGrant,
    ChangeGrant,
    RefusedGrant,
    AgentOnHumanOnly,
    StoreFile,
    IssueBridgeUrl,
    SetSecret,
    RemoveSecret,
    StopPrinter,
    RemovePrinter,
}

/// (action, actor_kind, result).
type Expected = (&'static str, &'static str, &'static str);

const STEPS: &[(Step, &[Expected])] = &[
    (Step::PairBridge, &[("bridge.paired", "system", "ok")]),
    (Step::AddPrinter, &[("printer.added", "person", "ok")]),
    (
        Step::AddPrinterOffline,
        &[("printer.add_failed", "person", "error")],
    ),
    (
        Step::ChangeSettings,
        &[("settings.changed", "person", "ok")],
    ),
    (
        Step::RefusedSettings,
        &[("settings.change_refused", "person", "refused")],
    ),
    (
        Step::RevertSettings,
        &[("settings.reverted", "person", "ok")],
    ),
    (Step::CreateGrant, &[("grant.created", "person", "ok")]),
    (Step::ChangeGrant, &[("grant.changed", "person", "ok")]),
    (
        Step::RefusedGrant,
        &[("grant.change_refused", "person", "refused")],
    ),
    (
        Step::AgentOnHumanOnly,
        &[("human_only.refused", "agent", "refused")],
    ),
    (Step::StoreFile, &[("file.stored", "person", "ok")]),
    (
        Step::IssueBridgeUrl,
        &[("file.bridge_url_issued", "system", "ok")],
    ),
    (Step::SetSecret, &[("secret.set", "person", "ok")]),
    (Step::RemoveSecret, &[("secret.removed", "person", "ok")]),
    (Step::StopPrinter, &[("printer.stop", "person", "ok")]),
    (Step::RemovePrinter, &[("printer.removed", "person", "ok")]),
];

#[derive(Default)]
struct World {
    device: Option<DeviceId>,
    printer: Option<PrinterId>,
    file: Option<String>,
}

async fn run(h: &Harness, w: &mut World, step: &Step) {
    let t = Some(h.tray.as_str());
    let ok = |status: StatusCode, body: &Value| {
        assert!(status.is_success(), "{step:?}: {status} {body}");
    };
    let printer_settings = || format!("/v1/settings/printer/{}", w.printer.as_ref().unwrap());
    match step {
        Step::PairBridge => w.device = Some(h.pair_bridge().await),
        Step::AddPrinter => {
            let device = w.device.clone().unwrap();
            w.printer = Some(h.add_printer(&device, Some("12345678")).await);
        }
        Step::AddPrinterOffline => {
            h.relay.set_offline(true);
            let body = json!({
                "device_id": w.device.as_ref().unwrap(), "name": "P1S", "driver": "bambu_lan",
                "connection": {"kind": "network", "host": "10.0.0.9"},
            });
            let (status, res) = h.call(Method::POST, "/v1/printers", t, Some(body)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{res}");
            h.relay.set_offline(false);
        }
        Step::ChangeSettings => {
            let body = json!({"set": {"safety.max_nozzle_c": 245}});
            let (status, res) = h
                .call(Method::PATCH, &printer_settings(), t, Some(body))
                .await;
            ok(status, &res);
        }
        Step::RefusedSettings => {
            let body = json!({"set": {"safety.max_nozzle_c": "very hot"}});
            let (status, res) = h
                .call(Method::PATCH, &printer_settings(), t, Some(body))
                .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
        }
        Step::RevertSettings => {
            let path = format!("{}/revert", printer_settings());
            let (status, res) = h
                .call(Method::POST, &path, t, Some(json!({"to_version": 0})))
                .await;
            ok(status, &res);
        }
        Step::CreateGrant => {
            let body = json!({"name": "Claude Desktop", "scopes": ["view"]});
            let (status, res) = h.call(Method::POST, "/v1/grants", t, Some(body)).await;
            ok(status, &res);
        }
        Step::ChangeGrant | Step::RefusedGrant => {
            let name = if matches!(step, Step::ChangeGrant) {
                "Helper"
            } else {
                ""
            };
            let (status, res) = h
                .call(
                    Method::PATCH,
                    &format!("/v1/grants/{}", h.assistant_id),
                    t,
                    Some(json!({ "name": name })),
                )
                .await;
            if matches!(step, Step::ChangeGrant) {
                ok(status, &res);
            } else {
                assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
            }
        }
        Step::AgentOnHumanOnly => {
            let path = format!("/v1/printers/{}/stop", w.printer.as_ref().unwrap());
            let (status, res) = h.call(Method::POST, &path, Some(&h.assistant), None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
        }
        Step::StoreFile => {
            let (status, res) = call_raw(
                &h.router,
                Method::POST,
                "/v1/files?kind=gcode&name=part.gcode",
                t,
                Some(("text/x-gcode", b"G28\n".to_vec())),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED);
            let res: Value = serde_json::from_slice(&res).unwrap();
            w.file = Some(res["file"]["file_id"].as_str().unwrap().to_owned());
        }
        Step::IssueBridgeUrl => {
            refab_api::files::bridge_download(&h.app, w.file.as_ref().unwrap())
                .await
                .unwrap();
        }
        Step::SetSecret => {
            let body = json!({"value": "sk-test-activity"});
            let (status, res) = h
                .call(Method::PUT, "/v1/secrets/model-api-key", t, Some(body))
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{res}");
        }
        Step::RemoveSecret => {
            let (status, res) = h
                .call(Method::DELETE, "/v1/secrets/model-api-key", t, None)
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{res}");
        }
        Step::StopPrinter => {
            let path = format!("/v1/printers/{}/stop", w.printer.as_ref().unwrap());
            let (status, res) = h.call(Method::POST, &path, t, None).await;
            ok(status, &res);
        }
        Step::RemovePrinter => {
            let path = format!("/v1/printers/{}", w.printer.as_ref().unwrap());
            let (status, res) = h.call(Method::DELETE, &path, t, None).await;
            ok(status, &res);
        }
    }
}

#[tokio::test]
async fn activity_log_written_for_each_action() {
    let _capture = production_log_capture();
    let h = Harness::new().await;
    // The install's first start.
    let first = h.activity().await;
    let actions: Vec<&str> = first
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["grant.created", "install.created"]);
    assert!(first.iter().all(|e| e["actor_kind"] == "system"));

    let mut w = World::default();
    let mut seen = first.len();
    for (step, expected) in STEPS {
        run(&h, &mut w, step).await;
        let all = h.activity().await;
        let new = &all[..all.len() - seen];
        assert_eq!(new.len(), expected.len(), "{step:?} wrote {new:#?}");
        for (action, actor_kind, result) in *expected {
            let e = new
                .iter()
                .find(|e| e["action"] == *action)
                .unwrap_or_else(|| panic!("{step:?}: no {action} in {new:#?}"));
            assert_eq!(e["actor_kind"], *actor_kind, "{step:?} {action}");
            assert_eq!(e["result"], *result, "{step:?} {action}");
            assert!(e["at"].as_i64().unwrap() > 0);
            assert!(e["activity_id"].as_str().unwrap().starts_with("act_"));
            match *actor_kind {
                "person" => assert_eq!(e["actor_id"], "tray", "{step:?} {action}"),
                "agent" => assert_eq!(e["actor_id"], h.assistant_id.as_str()),
                _ => {}
            }
        }
        seen = all.len();
    }
    // Every entry names its printer where there is one.
    let all = h.activity().await;
    let printer = w.printer.unwrap().to_string();
    for action in [
        "printer.added",
        "settings.changed",
        "printer.stop",
        "printer.removed",
    ] {
        let e = all.iter().find(|e| e["action"] == action).unwrap();
        assert_eq!(e["printer_id"], printer.as_str(), "{action}");
    }
    // No entry holds a secret.
    let text = Value::Array(all).to_string();
    for secret in ["12345678", "sk-test-activity", &h.tray, &h.assistant] {
        assert!(!text.contains(secret), "{secret} in the activity log");
    }
    // The route is a person's (jobs-api spec, "Activity"); agents read the
    // log with `get_activity_log`.
    let (status, _) = h
        .call(Method::GET, "/v1/activity", Some(&h.assistant), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // The log is append-only.
    for sql in ["DELETE FROM activity", "UPDATE activity SET result = 'ok'"] {
        let err = sqlx::query(sql)
            .execute(h.app.db.pool())
            .await
            .expect_err(sql);
        assert!(err.to_string().contains("append-only"), "{err}");
    }
}

#[tokio::test]
async fn logs_redact_secrets() {
    let capture = production_log_capture();
    let h = Harness::new().await;
    let device = h.pair_bridge().await;
    let code = "ACX-99887766-redact";

    // Real requests that carry secrets: credentials, an access code, a model
    // API key, and a signed bridge URL.
    let printer = h.add_printer(&device, Some(code)).await;
    let model_key = "sk-ant-test-0123456789abcdef";
    let (status, _) = h
        .call(
            Method::PUT,
            "/v1/secrets/model-api-key",
            Some(&h.phone),
            Some(json!({"value": model_key})),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, file) = call_raw(
        &h.router,
        Method::POST,
        "/v1/files?kind=gcode&name=x.gcode",
        Some(&h.tray),
        Some(("text/x-gcode", b"G28\n".to_vec())),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let file: Value = serde_json::from_slice(&file).unwrap();
    let dl = refab_api::files::bridge_download(&h.app, file["file"]["file_id"].as_str().unwrap())
        .await
        .unwrap();
    let url = dl.url.expose().to_owned();
    let sig = url.rsplit("sig=").next().unwrap().to_owned();
    assert!(sig.len() >= 32, "{url}");
    let path = url.split_once(&h.addr.to_string()).unwrap().1.to_owned();
    let (status, _, _) = common::http_get(h.addr, &path, Some(&h.tray)).await;
    assert_eq!(status, 200);
    let (status, _) = h
        .call(
            Method::GET,
            &format!("/v1/printers/{printer}"),
            Some(&h.assistant),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Careless log lines, as a future change might write them.
    let jwt = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ0cmF5In0.c2lnbmF0dXJlLWJ5dGVzLWhlcmU";
    let tray = h.tray.clone();
    tracing::info!("calling the bridge with Authorization: Bearer {tray}");
    tracing::info!(jwt = %jwt, "token in a field");
    tracing::warn!(url = %url, "bridge download");
    tracing::warn!("fetching {url}");
    tracing::info!(?dl, "a download struct (Secret is redacted by Debug)");
    tracing::error!("printer refused access_code={code} for {printer}");
    tracing::error!(access_code = %code, "field form");
    tracing::error!("model call failed: api_key={model_key}");
    tracing::info!(secret = ?Secret::new(model_key.to_owned()), "a Secret");
    tracing::info!("{}", json!({"password": "pw-in-json-123", "user": "alice"}));

    let logs = capture.text();
    assert!(
        logs.contains("bridge download"),
        "the capture works: {logs}"
    );
    assert!(
        logs.contains("/v1/printers/{printer_id}"),
        "request log: {logs}"
    );
    assert!(
        logs.contains("/v1/bridge-files/{file_id}"),
        "request log: {logs}"
    );
    for secret in [
        h.tray.as_str(),
        h.phone.as_str(),
        h.assistant.as_str(),
        jwt,
        jwt.split('.').nth(2).unwrap(),
        code,
        model_key,
        sig.as_str(),
        "pw-in-json-123",
    ] {
        assert!(!logs.contains(secret), "{secret} leaked:\n{logs}");
    }
    // Context around the secrets survives.
    for kept in ["alice", printer.as_str(), "127.0.0.1"] {
        assert!(logs.contains(kept), "{kept} was lost:\n{logs}");
    }
}
