//! The activity log records every action, and the API's own log subscriber
//! keeps secrets out of log lines.

mod common;

use std::sync::atomic::Ordering;

use axum::http::{Method, StatusCode};
use common::{Harness, production_log_capture};
use refab_protocol::{AccountId, DeviceId, PrinterId, Secret};
use serde_json::{Value, json};

macro_rules! harness {
    () => {
        match (production_log_capture(), Harness::new().await).1 {
            Some(h) => h,
            None => return,
        }
    };
}

/// One action and the entry it must leave: (action, actor_kind, result).
#[derive(Debug)]
enum Step {
    SignUp,
    PairBridge,
    AddPrinter,
    AddPrinterOffline,
    ChangeSettings,
    RefusedSettings,
    RevertSettings,
    ChangeGrant,
    RefusedGrant,
    AgentOnHumanOnly,
    IssueUploadUrl,
    CompleteUpload,
    IssueDownloadUrl,
    StopPrinter,
    RemovePrinter,
}

/// (action, actor_kind, result).
type Expected = (&'static str, &'static str, &'static str);

const STEPS: &[(Step, &[Expected])] = &[
    (
        Step::SignUp,
        &[
            ("account.created", "user", "ok"),
            ("grant.created", "user", "ok"),
        ],
    ),
    (Step::PairBridge, &[("bridge.paired", "system", "ok")]),
    (Step::AddPrinter, &[("printer.added", "user", "ok")]),
    (
        Step::AddPrinterOffline,
        &[("printer.add_failed", "user", "error")],
    ),
    (Step::ChangeSettings, &[("settings.changed", "user", "ok")]),
    (
        Step::RefusedSettings,
        &[("settings.change_refused", "user", "refused")],
    ),
    (Step::RevertSettings, &[("settings.reverted", "user", "ok")]),
    (Step::ChangeGrant, &[("grant.changed", "user", "ok")]),
    (
        Step::RefusedGrant,
        &[("grant.change_refused", "user", "refused")],
    ),
    (
        Step::AgentOnHumanOnly,
        &[("human_only.refused", "agent", "refused")],
    ),
    (
        Step::IssueUploadUrl,
        &[("file.upload_url_issued", "user", "ok")],
    ),
    (Step::CompleteUpload, &[("file.uploaded", "user", "ok")]),
    (
        Step::IssueDownloadUrl,
        &[("file.download_url_issued", "user", "ok")],
    ),
    (Step::StopPrinter, &[("printer.stop", "user", "ok")]),
    (Step::RemovePrinter, &[("printer.removed", "user", "ok")]),
];

struct World {
    subject: String,
    token: String,
    account: Option<AccountId>,
    device: Option<DeviceId>,
    printer: Option<PrinterId>,
    file: Option<(String, String)>,
}

async fn run(h: &Harness, w: &mut World, step: &Step) {
    let token = w.token.clone();
    let t = Some(token.as_str());
    let ok = |status: StatusCode, body: &Value| {
        assert!(status.is_success(), "{step:?}: {status} {body}");
    };
    match step {
        Step::SignUp => {
            let (status, me) = h.call(Method::GET, "/v1/me", t, None).await;
            ok(status, &me);
            w.account = Some(AccountId::parse(me["account_id"].as_str().unwrap()).unwrap());
        }
        Step::PairBridge => w.device = Some(h.pair_bridge(w.account.as_ref().unwrap()).await),
        Step::AddPrinter => {
            let device = w.device.clone().unwrap();
            w.printer = Some(h.add_printer(&token, &device, Some("12345678")).await);
        }
        Step::AddPrinterOffline => {
            h.relay.offline.store(true, Ordering::SeqCst);
            let body = json!({
                "device_id": w.device.as_ref().unwrap(), "name": "P1S", "driver": "bambu_lan",
                "connection": {"kind": "network", "host": "10.0.0.9"},
            });
            let (status, res) = h.call(Method::POST, "/v1/printers", t, Some(body)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{res}");
            h.relay.offline.store(false, Ordering::SeqCst);
        }
        Step::ChangeSettings => {
            let path = format!("/v1/settings/printer/{}", w.printer.as_ref().unwrap());
            let body = json!({"set": {"safety.max_nozzle_c": 245}});
            let (status, res) = h.call(Method::PATCH, &path, t, Some(body)).await;
            ok(status, &res);
        }
        Step::RefusedSettings => {
            let path = format!("/v1/settings/printer/{}", w.printer.as_ref().unwrap());
            let body = json!({"set": {"safety.max_nozzle_c": "very hot"}});
            let (status, res) = h.call(Method::PATCH, &path, t, Some(body)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
        }
        Step::RevertSettings => {
            let path = format!(
                "/v1/settings/printer/{}/revert",
                w.printer.as_ref().unwrap()
            );
            let (status, res) = h
                .call(Method::POST, &path, t, Some(json!({"to_version": 0})))
                .await;
            ok(status, &res);
        }
        Step::ChangeGrant | Step::RefusedGrant => {
            let (_, grants) = h.call(Method::GET, "/v1/grants", t, None).await;
            let agent = grants["grants"][0]["agent_id"].as_str().unwrap().to_owned();
            let name = if matches!(step, Step::ChangeGrant) {
                "Helper"
            } else {
                ""
            };
            let (status, res) = h
                .call(
                    Method::PATCH,
                    &format!("/v1/grants/{agent}"),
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
            let agent = h
                .keys
                .agent(&w.subject, refab_api::auth::ASSISTANT_CLIENT_ID);
            let path = format!("/v1/printers/{}/stop", w.printer.as_ref().unwrap());
            let (status, res) = h.call(Method::POST, &path, Some(&agent), None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
        }
        Step::IssueUploadUrl => {
            let body = json!({"kind": "gcode", "name": "part.gcode"});
            let (status, res) = h.call(Method::POST, "/v1/files", t, Some(body)).await;
            ok(status, &res);
            w.file = Some((
                res["file_id"].as_str().unwrap().to_owned(),
                res["url"].as_str().unwrap().to_owned(),
            ));
        }
        Step::CompleteUpload => {
            let (file, url) = w.file.clone().unwrap();
            let key = url
                .split("/v1/local-objects/")
                .nth(1)
                .unwrap()
                .split('?')
                .next()
                .unwrap()
                .to_owned();
            h.app
                .files
                .put(&key, bytes::Bytes::from_static(b"G28\n"))
                .await
                .unwrap();
            let path = format!("/v1/files/{file}/complete");
            let (status, res) = h.call(Method::POST, &path, t, None).await;
            ok(status, &res);
        }
        Step::IssueDownloadUrl => {
            let (file, _) = w.file.clone().unwrap();
            let path = format!("/v1/files/{file}/download");
            let (status, res) = h.call(Method::GET, &path, t, None).await;
            ok(status, &res);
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

async fn entries(h: &Harness, token: &str) -> Vec<Value> {
    let (status, log) = h
        .call(Method::GET, "/v1/activity?limit=500", Some(token), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{log}");
    log["activity"].as_array().unwrap().clone()
}

#[tokio::test]
async fn activity_log_written_for_each_action() {
    let h = harness!();
    let subject = common::subject("activity");
    let mut w = World {
        token: h.keys.human(&subject),
        subject,
        account: None,
        device: None,
        printer: None,
        file: None,
    };
    let mut seen = 0;
    for (step, expected) in STEPS {
        run(&h, &mut w, step).await;
        let all = entries(&h, &w.token).await;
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
            if *actor_kind != "system" {
                assert!(e["actor_id"].is_string(), "{step:?} {action}: {e}");
            }
        }
        seen = all.len();
    }
    // Every entry names its printer where there is one.
    let all = entries(&h, &w.token).await;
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
    // The log is append-only for the API.
    let mut tx = h.app.db.tenant(w.account.as_ref().unwrap()).await.unwrap();
    let err = sqlx::query("DELETE FROM activity")
        .execute(&mut *tx)
        .await
        .expect_err("no DELETE on activity");
    assert!(err.to_string().contains("permission denied"), "{err}");
}

#[tokio::test]
async fn logs_redact_secrets() {
    let h = harness!();
    let capture = production_log_capture();
    let (token, account, _) = h.sign_up("redact").await;
    let device = h.pair_bridge(&account).await;
    let code = "ACX-99887766-redact";

    // Real requests that carry secrets: a bearer token, an access code, and
    // presigned URLs.
    let printer = h.add_printer(&token, &device, Some(code)).await;
    let (_, upload) = h
        .call(
            Method::POST,
            "/v1/files",
            Some(&token),
            Some(json!({"kind": "mesh", "name": "x.stl"})),
        )
        .await;
    let upload_url = upload["url"].as_str().unwrap().to_owned();
    let sig = upload_url.rsplit("sig=").next().unwrap().to_owned();
    assert!(sig.len() >= 32, "{upload_url}");
    let (status, _) = h
        .call(
            Method::GET,
            &format!("/v1/printers/{printer}"),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Careless log lines, as a future change might write them.
    let s3_sig = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let s3_url = format!(
        "https://acct.r2.cloudflarestorage.com/refab/k?X-Amz-Credential=AKIDEXAMPLE%2F20261202&X-Amz-Signature={s3_sig}"
    );
    let file_url = refab_api::files::FileUrl {
        file_id: "fil_x".into(),
        url: Secret::new(upload_url.clone()),
        method: "PUT",
        expires_at: 0,
    };
    tracing::info!("calling the bridge with Authorization: Bearer {token}");
    tracing::info!(jwt = %token, "token in a field");
    tracing::warn!(url = %upload_url, "local upload");
    tracing::warn!("s3 upload to {s3_url}");
    tracing::info!(?file_url, "a URL struct (Secret is redacted by Debug)");
    tracing::error!("printer refused access_code={code} for {printer}");
    tracing::error!(access_code = %code, "field form");
    tracing::error!("db down: postgres://refab_api:hunter2-pw@db.internal:5432/refab");
    tracing::info!("{}", json!({"password": "pw-in-json-123", "user": "alice"}));

    let logs = capture.text();
    assert!(logs.contains("local upload"), "the capture works: {logs}");
    assert!(
        logs.contains("/v1/printers/{printer_id}"),
        "request log: {logs}"
    );
    for secret in [
        token.as_str(),
        token.split('.').nth(2).unwrap(),
        code,
        sig.as_str(),
        s3_sig,
        "hunter2-pw",
        "pw-in-json-123",
    ] {
        assert!(!logs.contains(secret), "{secret} leaked:\n{logs}");
    }
    // Context around the secrets survives.
    for kept in [
        "db.internal:5432",
        "acct.r2.cloudflarestorage.com",
        "alice",
        printer.as_str(),
    ] {
        assert!(logs.contains(kept), "{kept} was lost:\n{logs}");
    }
}
