//! Settings writes through `refab_config::apply_change`: who may write what,
//! versions with their actor, revert, conflicts and `config.sync`.

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::Harness;
use refab_api::clock::{Clock, FixedClock};
use refab_api::config::{self, ChangeRequest, Target};
use refab_api::principal::{AgentKind, AgentPrincipal, Principal};
use refab_config::GrantScope;
use refab_protocol::{CommandBody, DeviceId, PrinterId, Timestamp};
use serde_json::{Value, json};

struct Fixture {
    device: DeviceId,
    printer: PrinterId,
}

async fn fixture(h: &Harness) -> Fixture {
    let device = h.pair_bridge().await;
    let printer = h.add_printer(&device, None).await;
    h.relay.take();
    Fixture { device, printer }
}

fn printer_path(f: &Fixture) -> String {
    format!("/v1/settings/printer/{}", f.printer)
}

/// The Refab Assistant as a principal, as the tool layer would hold it.
async fn assistant(h: &Harness) -> Principal {
    let mut tx = h.app.db.read().await.unwrap();
    let rec = refab_api::grants::get(&mut tx, &h.assistant_id)
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    Principal::Agent(rec.principal())
}

fn set(pairs: Value) -> ChangeRequest {
    ChangeRequest {
        set: pairs.as_object().unwrap().clone(),
        ..ChangeRequest::default()
    }
}

async fn versions(h: &Harness, path: &str) -> Vec<Value> {
    let (status, body) = h
        .call(
            Method::GET,
            &format!("{path}/versions"),
            Some(&h.tray),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["versions"].as_array().unwrap().clone()
}

async fn device_config_version(h: &Harness, device: &DeviceId) -> i64 {
    let (v,): (i64,) = sqlx::query_as("SELECT config_version FROM devices WHERE device_id = ?")
        .bind(device.as_str())
        .fetch_one(h.app.db.pool())
        .await
        .unwrap();
    v
}

#[tokio::test]
async fn settings_patch_by_person_ok() {
    let h = Harness::new().await;
    let f = fixture(&h).await;
    let before = device_config_version(&h, &f.device).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.tray),
            Some(json!({"set": {"safety.max_nozzle_c": 240, "identity.name": "Left Ender"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let version = body["version"].as_i64().unwrap();
    assert_eq!(body["settings"]["version"], version);
    assert_eq!(body["settings"]["layer"]["safety.max_nozzle_c"], 240);

    let (status, doc) = h
        .call(Method::GET, &printer_path(&f), Some(&h.phone), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["version"], version);
    assert_eq!(doc["layer"]["safety.max_nozzle_c"], 240);
    assert_eq!(doc["resolved"]["safety"]["max_nozzle_c"], 240, "{doc}");

    // The bridge gets the new configuration under a higher config version.
    let after = device_config_version(&h, &f.device).await;
    assert_eq!(after, before + 1);
    let sent = h.relay.take();
    assert_eq!(sent.len(), 1, "one config.sync");
    let (device, _, body) = &sent[0];
    assert_eq!(device, &f.device);
    match body {
        CommandBody::ConfigSync(sync) => {
            assert_eq!(sync.config_version, after as u64);
            assert!(serde_json::to_string(sync).unwrap().contains("240"));
        }
        other => panic!("expected config.sync, got {other:?}"),
    }

    // The install's settings, from a paired phone.
    let (status, body) = h
        .call(
            Method::PATCH,
            "/v1/settings/install",
            Some(&h.phone),
            Some(json!({"set": {"units": "in"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["settings"]["layer"]["units"], "in");
    assert_eq!(body["settings"]["scope"], "install");

    // Invalid values and unknown fields are refused, and nothing is stored.
    for (change, code) in [
        (
            json!({"set": {"safety.max_nozzle_c": "hot"}}),
            "invalid_value",
        ),
        (json!({"set": {"no.such.field": 1}}), "not_settable"),
    ] {
        let (status, body) = h
            .call(
                Method::PATCH,
                &printer_path(&f),
                Some(&h.tray),
                Some(change),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], code);
    }
    assert_eq!(versions(&h, &printer_path(&f)).await.len() as i64, version);
    // Unknown scopes and printers.
    let (status, _) = h
        .call(
            Method::GET,
            "/v1/settings/account/acc_x",
            Some(&h.tray),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no accounts (ADR-0028)");
    let (status, _) = h
        .call(
            Method::GET,
            &format!("/v1/settings/printer/{}", refab_api::ids::printer()),
            Some(&h.tray),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn settings_patch_user_field_by_agent_refused() {
    let h = Harness::new().await;
    let f = fixture(&h).await;

    // Through the API: settings writes are human-only.
    for path in [printer_path(&f), "/v1/settings/install".into()] {
        let (status, body) = h
            .call(
                Method::PATCH,
                &path,
                Some(&h.assistant),
                Some(json!({"set": {"safety.max_nozzle_c": 300}})),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"]["code"], "human_only");
    }

    // Through the service (the tool layer's path): user-owned fields are
    // refused by the config rules, even for an agent with `prepare`.
    let principal = assistant(&h).await;
    assert!(principal.may(GrantScope::Prepare));
    let target = Target::Printer(f.printer.clone());
    let before = versions(&h, &printer_path(&f)).await;
    let install_before = versions(&h, "/v1/settings/install").await;
    for change in [
        json!({"safety.max_nozzle_c": 300}),
        json!({"approval_mode": "auto_approve"}),
        json!({"auto_approve.max_nozzle_c": 300}),
        json!({"calibration.agent_range_mm": {"min_mm": 0.0, "max_mm": 5.0}}),
        json!({"safety.raw_gcode_allowed": true}),
    ] {
        let err = config::change(&h.app, &principal, &target, &set(change.clone()))
            .await
            .expect_err("refused");
        assert_eq!(err.code(), "settings_change_refused", "{change}");
    }
    // Install-level user fields too.
    let err = config::change(
        &h.app,
        &principal,
        &Target::Install,
        &set(json!({"default_approval_mode": "auto_approve"})),
    )
    .await
    .expect_err("refused");
    assert_eq!(err.code(), "settings_change_refused");

    assert_eq!(
        versions(&h, &printer_path(&f)).await,
        before,
        "a refused change stored a version"
    );
    assert_eq!(versions(&h, "/v1/settings/install").await, install_before);
    assert!(
        h.relay.take().is_empty(),
        "a refused change reached the bridge"
    );
    let refusals = h
        .activity()
        .await
        .into_iter()
        .filter(|e| {
            e["action"] == "settings.change_refused"
                && e["actor_kind"] == "agent"
                && e["actor_id"] == h.assistant_id.as_str()
        })
        .count();
    assert_eq!(refusals, 6);

    // Without `prepare`, or for a printer outside its allow-list, an agent
    // may not write even agent-bounded fields.
    let calibration = set(json!({"calibration.hole_compensation_mm": {"PLA": 0.2}}));
    let viewer = Principal::Agent(AgentPrincipal::new(
        refab_api::ids::agent(),
        AgentKind::Mcp,
        vec![GrantScope::View],
        None,
    ));
    let elsewhere = Principal::Agent(AgentPrincipal::new(
        refab_api::ids::agent(),
        AgentKind::Mcp,
        vec![GrantScope::View, GrantScope::Prepare],
        Some(vec![refab_api::ids::printer()]),
    ));
    for p in [&viewer, &elsewhere] {
        let err = config::change(&h.app, p, &target, &calibration)
            .await
            .expect_err("refused");
        assert_eq!(err.code(), "scope_missing");
    }
    // Agent-bounded fields outside the user's range are refused.
    let err = config::change(
        &h.app,
        &principal,
        &target,
        &set(json!({"calibration.hole_compensation_mm": {"PLA": 5.0}})),
    )
    .await
    .expect_err("refused");
    assert_eq!(err.code(), "outside_agent_bounds");
    assert_eq!(versions(&h, &printer_path(&f)).await, before);
}

#[tokio::test]
async fn settings_versions_record_actor() {
    let h = Harness::new().await;
    let f = fixture(&h).await;
    let (status, tray_change) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.tray),
            Some(json!({"set": {"safety.max_bed_c": 90}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{tray_change}");
    let (status, phone_change) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.phone),
            Some(json!({"set": {"safety.max_bed_c": 95}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{phone_change}");

    let changed = config::change(
        &h.app,
        &assistant(&h).await,
        &Target::Printer(f.printer.clone()),
        &set(json!({"calibration.hole_compensation_mm": {"PLA": 0.2}})),
    )
    .await
    .expect("an agent may save calibration within range");

    let list = versions(&h, &printer_path(&f)).await;
    let newest = &list[0];
    assert_eq!(newest["version"], changed.version);
    assert_eq!(newest["actor_kind"], "agent");
    assert_eq!(newest["actor_id"], h.assistant_id.as_str());
    assert_eq!(
        newest["writes"],
        json!([{"key": "calibration.hole_compensation_mm", "value": {"PLA": 0.2}}])
    );
    assert_eq!(
        newest["layer"]["calibration.hole_compensation_mm"],
        json!({"PLA": 0.2})
    );
    let phone = &list[1];
    assert_eq!(phone["version"], phone_change["version"]);
    assert_eq!(phone["actor_kind"], "person");
    assert_eq!(phone["actor_id"], "phone:pho_test");
    let tray = &list[2];
    assert_eq!(tray["version"], tray_change["version"]);
    assert_eq!(tray["actor_kind"], "person");
    assert_eq!(tray["actor_id"], "tray");
    assert_eq!(tray["layer"]["safety.max_bed_c"], 90);
    assert!(tray["at"].as_i64().unwrap() > 0);

    // The history is append-only.
    for sql in [
        "UPDATE settings_versions SET actor_kind = 'person'",
        "DELETE FROM settings_versions",
    ] {
        let err = sqlx::query(sql)
            .execute(h.app.db.pool())
            .await
            .expect_err(sql);
        assert!(err.to_string().contains("append-only"), "{err}");
    }
    assert_eq!(versions(&h, &printer_path(&f)).await, list);
}

#[tokio::test]
async fn settings_revert_is_a_new_change() {
    let h = Harness::new().await;
    let f = fixture(&h).await;
    let mut seen = Vec::new();
    for c in [220, 250] {
        let (status, body) = h
            .call(
                Method::PATCH,
                &printer_path(&f),
                Some(&h.tray),
                Some(json!({"set": {"safety.max_nozzle_c": c}})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        seen.push(body["version"].as_i64().unwrap());
    }
    let (status, body) = h
        .call(
            Method::POST,
            &format!("{}/revert", printer_path(&f)),
            Some(&h.phone),
            Some(json!({"to_version": seen[0], "base_version": seen[1]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["version"], seen[1] + 1);
    assert_eq!(body["settings"]["layer"]["safety.max_nozzle_c"], 220);
    let newest = &versions(&h, &printer_path(&f)).await[0];
    assert_eq!(newest["reverts_version"], seen[0]);
    assert_eq!(newest["actor_kind"], "person");
    assert_eq!(newest["actor_id"], "phone:pho_test");
    assert!(
        h.activity()
            .await
            .iter()
            .any(|e| e["action"] == "settings.reverted")
    );
    // Reverting to a version that does not exist.
    let (status, _) = h
        .call(
            Method::POST,
            &format!("{}/revert", printer_path(&f)),
            Some(&h.tray),
            Some(json!({"to_version": 999})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn settings_stale_base_version_conflicts() {
    let h = Harness::new().await;
    let f = fixture(&h).await;
    let (_, doc) = h
        .call(Method::GET, &printer_path(&f), Some(&h.tray), None)
        .await;
    let base = doc["version"].as_i64().unwrap();
    let change = |c: i64| json!({"set": {"safety.max_nozzle_c": c}, "base_version": base});
    let (status, body) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.tray),
            Some(change(230)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.phone),
            Some(change(260)),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "version_conflict");
    let (_, doc) = h
        .call(Method::GET, &printer_path(&f), Some(&h.tray), None)
        .await;
    assert_eq!(doc["layer"]["safety.max_nozzle_c"], 230);
}

#[tokio::test]
async fn revert_never_restores_bed_clear_ack() {
    let clock = FixedClock::new(Timestamp::from_unix_seconds(1_900_000_000).unwrap());
    let h = Harness::with_clock(Arc::new(clock.clone())).await;
    let f = fixture(&h).await;
    let person = h.install().person_id.clone();

    // Auto-approve needs the person's acknowledgment for this printer, now.
    let (status, body) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.tray),
            Some(json!({"set": {"approval_mode": "auto_approve"}})),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "bed_clear_ack_required");
    let ack = json!({"user": person, "printer": f.printer, "at": clock.now()});
    let (status, on) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.tray),
            Some(json!({"set": {"approval_mode": "auto_approve", "auto_approve.bed_clear_ack": ack}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{on}");
    clock.advance(60);
    let (status, off) = h
        .call(
            Method::PATCH,
            &printer_path(&f),
            Some(&h.tray),
            Some(json!({"set": {"approval_mode": "always_ask"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{off}");
    assert!(
        off["settings"]["layer"]
            .get("auto_approve.bed_clear_ack")
            .is_none(),
        "turning auto-approve off clears the acknowledgment: {off}"
    );

    // Reverting to the auto-approve version would restore a standing
    // acknowledgment the person did not give now: refused, for the tray and
    // for a phone alike.
    for token in [&h.tray, &h.phone] {
        let (status, body) = h
            .call(
                Method::POST,
                &format!("{}/revert", printer_path(&f)),
                Some(token),
                Some(json!({"to_version": on["version"]})),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "bed_clear_ack_required");
    }
    let (_, doc) = h
        .call(Method::GET, &printer_path(&f), Some(&h.tray), None)
        .await;
    assert_eq!(doc["version"], off["version"]);
    assert_eq!(doc["layer"]["approval_mode"], "always_ask");
    assert!(doc["layer"].get("auto_approve.bed_clear_ack").is_none());
}
