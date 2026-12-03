//! M1-26 (ADR-0037): set-up changes by agents, Undo, confirming,
//! proposals and the printer logbook, through the real tools, services,
//! database and routes with real credentials.

use axum::http::{Method, StatusCode};
use refab_config::{Class, POLICY_RELIED_SETUP_KEYS};
use refab_policy::{Check, Decision, Grounds, Outcome, Reason};
use refab_protocol::events::CapabilitiesReport;
use refab_protocol::{AgentId, DeviceId, PrinterId};
use serde_json::{Value, json};

use crate::listen::testing::{World, call};
use crate::principal::AgentKind;
use crate::tools::{ToolError, ToolOutput};

/// A bridge with one printer, stored directly (no bridge is connected).
async fn printer(w: &World, name: &str) -> (DeviceId, PrinterId) {
    let mut tx = w.app.db.write().await.unwrap();
    let device = crate::fleet::create_device(&mut tx, "Workshop PC", None)
        .await
        .unwrap();
    let printer = crate::ids::printer();
    sqlx::query(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
         VALUES (?, ?, ?, 'marlin_usb', '{\"kind\":\"usb\",\"port\":\"COM3\"}', ?)",
    )
    .bind(printer.as_str())
    .bind(device.as_str())
    .bind(name)
    .bind(crate::db::ts(w.app.clock.now()) - 86_400)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('printer', ?, '{}', 0, unixepoch())",
    )
    .bind(printer.as_str())
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (device, printer)
}

async fn assistant(w: &World) -> AgentId {
    let mut tx = w.app.db.read().await.unwrap();
    let grants = crate::grants::list(&mut tx).await.unwrap();
    tx.rollback().await.unwrap();
    grants
        .into_iter()
        .find(|g| g.agent_kind() == AgentKind::Assistant)
        .unwrap()
        .grant
        .agent_id
}

async fn tool(
    w: &World,
    agent: &AgentId,
    name: &str,
    input: Value,
) -> Result<ToolOutput, ToolError> {
    let res = crate::tools::call(&w.app, agent, name, input).await;
    if let Ok(out) = &res {
        crate::tools::check_output(name, &out.result)
            .unwrap_or_else(|e| panic!("{name}: output does not fit its schema: {e}"));
    }
    res
}

async fn get(w: &World, path: &str) -> Value {
    let (status, res) = call(&w.loopback, Method::GET, path, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK, "{path}: {res}");
    res
}

async fn layer(w: &World, p: &PrinterId) -> Value {
    get(w, &format!("/v1/settings/printer/{p}")).await
}

async fn activity(w: &World) -> Vec<crate::activity::Record> {
    let mut tx = w.app.db.read().await.unwrap();
    let log = crate::activity::recent(&mut tx, 500).await.unwrap();
    tx.rollback().await.unwrap();
    log
}

/// The safety keys of the class tables in `configuration.md`.
fn spec_safety_keys() -> Vec<String> {
    let spec = include_str!("../../../../docs/specs/configuration.md").replace("\r\n", "\n");
    let section = spec
        .split("\n## Classes: set-up and safety")
        .nth(1)
        .unwrap()
        .split("\n### Source marks")
        .next()
        .unwrap()
        .to_owned();
    let mut keys = Vec::new();
    for line in section.lines() {
        let line = line.replace("\\|", "/");
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 5 || !cells[1].starts_with('`') || cells[3] != "safety" {
            continue;
        }
        let first = cells[1].split(" (").next().unwrap();
        keys.extend(first.split('`').skip(1).step_by(2).map(str::to_owned));
    }
    keys
}

fn nozzle_change() -> Value {
    json!({"machine.nozzle_diameter_mm": 0.6, "machine.nozzle_material": "hardened_steel"})
}

// --- update_printer_setup ---------------------------------------------------

/// The Assistant writes set-up keys: one version with the agent as actor,
/// the person's words as its reason and a `setup_changed` logbook entry;
/// the marks show the agent's unconfirmed values; the activity log has the
/// keys, never the values. With an `entry_id`, the change shows in that
/// entry instead, which must be this agent's own.
#[tokio::test]
async fn agent_writes_setup_key_with_history_and_reason() {
    let w = World::new().await;
    let (_, p) = printer(&w, "Ender 3").await;
    let a = assistant(&w).await;
    let reason = "I put a 0.6 hardened nozzle on";
    let out = tool(
        &w,
        &a,
        "update_printer_setup",
        json!({"printer_ids": [p], "changes": nozzle_change(), "reason": reason}),
    )
    .await
    .unwrap();
    let r = &out.result["results"][0];
    assert_eq!(r["printer_id"], json!(p));
    assert_eq!(r["version"], 1);
    let writes = r["writes"].as_array().unwrap();
    assert_eq!(writes.len(), 2);
    assert!(writes.contains(&json!({"version": 1, "key": "machine.nozzle_diameter_mm", "before": null, "after": 0.6, "undone": false})));
    assert!(out.summary.contains("undo"), "{}", out.summary);

    // History: the version names the agent, the reason and the entry.
    let versions = get(&w, &format!("/v1/settings/printer/{p}/versions")).await;
    let v = &versions["versions"][0];
    assert_eq!(v["version"], 1);
    assert_eq!(v["actor_kind"], "agent");
    assert_eq!(v["actor_id"], json!(a));
    assert_eq!(v["reason"], reason);
    assert_eq!(v["entry_id"], r["entry_id"]);
    assert_eq!(v["undone_by"], Value::Null);
    assert_eq!(v["proposal_id"], Value::Null);
    let doc = layer(&w, &p).await;
    assert_eq!(doc["layer"]["machine.nozzle_diameter_mm"], 0.6);
    let mark = &doc["marks"]["machine.nozzle_material"];
    assert_eq!(mark["by_kind"], "agent");
    assert_eq!(mark["by_name"], "Refab Assistant");
    assert_eq!(mark["confirmed"], Value::Null);

    // The logbook: a `setup_changed` entry, told, with the reason as text.
    let log = tool(&w, &a, "get_printer_log", json!({"printer_id": p}))
        .await
        .unwrap();
    let e = &log.result["entries"][0];
    assert_eq!(e["entry_id"], r["entry_id"]);
    assert_eq!(e["kind"], "setup_changed");
    assert_eq!(e["source"], "told");
    assert_eq!(e["text"], reason);
    assert_eq!(e["changes"].as_array().unwrap().len(), 2);

    // The activity log names the keys, never the values or the reason.
    let entry = activity(&w)
        .await
        .into_iter()
        .find(|e| e.action == "settings.changed")
        .unwrap();
    assert_eq!(entry.actor_id.as_deref(), Some(a.as_str()));
    let text = entry.detail.to_string();
    assert!(text.contains("machine.nozzle_material"), "{text}");
    assert!(
        !text.contains("hardened_steel") && !text.contains(reason),
        "{text}"
    );

    // Told first, then the change with that entry: one entry for both.
    let told = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"printer_id": p, "kind": "bed_surface_changed", "source": "told", "text": "PEI sheet on"}),
    )
    .await
    .unwrap();
    let told_id = told.result["entry"]["entry_id"].clone();
    let out = tool(
        &w,
        &a,
        "update_printer_setup",
        json!({"printer_ids": [p], "changes": {"machine.bed_surface": "textured PEI"}, "reason": "PEI sheet on", "entry_id": told_id}),
    )
    .await
    .unwrap();
    assert_eq!(out.result["results"][0]["entry_id"], told_id);
    let log = tool(&w, &a, "get_printer_log", json!({"printer_id": p}))
        .await
        .unwrap();
    assert_eq!(log.result["entries"].as_array().unwrap().len(), 2);
    assert_eq!(
        log.result["entries"][0]["changes"][0]["key"],
        "machine.bed_surface"
    );

    // Another agent's entry: not_your_entry, and nothing changed.
    let (other, _) = w.grant(json!(["view", "prepare"])).await;
    let err = tool(
        &w,
        &other,
        "update_printer_setup",
        json!({"printer_ids": [p], "changes": {"machine.bed_surface": "glass"}, "reason": "glass now", "entry_id": told_id}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "not_your_entry", "{err:?}");
    assert_eq!(layer(&w, &p).await["version"], 2);

    // entry_id with two printers is bad input; so is a printer named twice.
    let (_, q) = printer(&w, "Prusa").await;
    for input in [
        json!({"printer_ids": [p, q], "changes": {"machine.bed_surface": "glass"}, "reason": "x", "entry_id": told_id}),
        json!({"printer_ids": [p, p], "changes": {"machine.bed_surface": "glass"}, "reason": "x"}),
    ] {
        let err = tool(&w, &a, "update_printer_setup", input)
            .await
            .unwrap_err();
        assert_eq!(err.code, "bad_input", "{err:?}");
    }
    // A name another printer has is invalid_value.
    let err = tool(
        &w,
        &a,
        "update_printer_setup",
        json!({"printer_ids": [q], "changes": {"identity.name": "  ender 3 "}, "reason": "rename"}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid_value", "{err:?}");
}

/// The class rule on the write path: for every key of class `safety` in
/// the spec's class tables, `update_printer_setup` answers
/// `settings_change_refused` with `detail.key` and `detail.where`, for the
/// Assistant and an outside agent with every scope, and nothing changes:
/// no version, no logbook entry. One case per key; every failing key is
/// named. A key that is not a field is safety too (deny by default), and
/// one safety key refuses the whole call, on every printer named.
#[tokio::test]
async fn agent_cannot_write_any_safety_key() {
    let w = World::new().await;
    let (_, p) = printer(&w, "Ender 3").await;
    let (_, q) = printer(&w, "Prusa").await;
    let (outside, _) = w
        .grant(json!([
            "view",
            "design",
            "prepare",
            "print",
            "control",
            "raw_gcode"
        ]))
        .await;
    let agents = [assistant(&w).await, outside];
    let keys = spec_safety_keys();
    assert!(keys.len() > 60, "{} safety keys", keys.len());
    let mut wrong = Vec::new();
    for key in
        keys.iter()
            .map(String::as_str)
            .chain(["not.a.field", "access_code", "approval_mode"])
    {
        assert_eq!(refab_config::class_of(key), Class::Safety, "{key}");
        let value = refab_config::field(key).map_or(json!(1), |f| f.default_value().clone());
        let value = if value.is_null() { json!(1) } else { value };
        for a in &agents {
            let res = tool(
                &w,
                a,
                "update_printer_setup",
                json!({"printer_ids": [p, q], "changes": {"machine.nozzle_diameter_mm": 0.4, key: value}, "reason": "asked"}),
            )
            .await;
            match res {
                Err(e) if e.code == "settings_change_refused" => {
                    let d = e.detail.clone().unwrap();
                    if d["key"] != json!(key) || !d["where"]["path"].is_string() {
                        wrong.push(format!("{key}: {d}"));
                    }
                }
                other => wrong.push(format!("{key}: {other:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    for printer in [&p, &q] {
        let doc = layer(&w, printer).await;
        assert_eq!(doc["version"], 0, "nothing changed on {printer}");
        let log = get(&w, &format!("/v1/printers/{printer}/log")).await;
        assert_eq!(log["entries"], json!([]));
    }
    let refused = activity(&w)
        .await
        .into_iter()
        .filter(|e| e.action == "settings.change_refused")
        .count();
    assert!(refused >= keys.len(), "every attempt is logged");
}

// --- Undo -------------------------------------------------------------------

/// The person undoes an agent's change: the keys go back to their values
/// before it (unset where unset), the version and its logbook entry show
/// it undone, and a second Undo is `already_undone`. A key changed since
/// is `changed_since`. An agent cannot use the route.
#[tokio::test]
async fn person_undoes_agent_change() {
    let w = World::new().await;
    let (_, p) = printer(&w, "Ender 3").await;
    let a = assistant(&w).await;
    let (_, agent_token) = w.grant(json!(["view", "prepare"])).await;
    let set = |changes: Value, reason: &str| json!({"printer_ids": [p], "changes": changes, "reason": reason});
    tool(
        &w,
        &a,
        "update_printer_setup",
        set(json!({"machine.bed_surface": "glass"}), "glass bed"),
    )
    .await
    .unwrap();
    let out = tool(
        &w,
        &a,
        "update_printer_setup",
        set(nozzle_change(), "0.6 hardened"),
    )
    .await
    .unwrap();
    let entry = out.result["results"][0]["entry_id"].clone();
    tool(
        &w,
        &a,
        "update_printer_setup",
        set(json!({"machine.bed_surface": "PEI"}), "PEI now"),
    )
    .await
    .unwrap();

    // An agent credential is human_only on the route.
    let path = format!("/v1/settings/printer/{p}/versions/2/undo");
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &path,
        Some(&agent_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "human_only");

    // Undo version 2: the nozzle keys are unset again; the bed stays.
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &path,
        Some(w.tray()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["version"], 4);
    let doc = layer(&w, &p).await;
    assert!(
        doc["layer"].get("machine.nozzle_diameter_mm").is_none(),
        "{doc}"
    );
    assert!(doc["layer"].get("machine.nozzle_material").is_none());
    assert_eq!(doc["layer"]["machine.bed_surface"], "PEI");
    let versions = get(&w, &format!("/v1/settings/printer/{p}/versions")).await;
    let v2 = versions["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["version"] == 2)
        .unwrap();
    assert_eq!(v2["undone_by"], 4);
    assert_eq!(versions["versions"][0]["actor_kind"], "person");
    let log = get(&w, &format!("/v1/printers/{p}/log")).await;
    let e = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry_id"] == entry)
        .unwrap();
    assert!(
        e["changes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["undone"] == true),
        "{e}"
    );
    assert!(
        activity(&w)
            .await
            .iter()
            .any(|e| e.action == "settings.undone")
    );

    // Again: already_undone. Version 1's key was written since: changed_since.
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &path,
        Some(w.tray()),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("already_undone"))
    );
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/settings/printer/{p}/versions/1/undo"),
        Some(w.tray()),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("changed_since"))
    );
    assert!(
        res["error"]["message"]
            .as_str()
            .unwrap()
            .contains("machine.bed_surface")
    );
    let (status, _) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/settings/printer/{p}/versions/99/undo"),
        Some(w.tray()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// --- Proposals ----------------------------------------------------------------

/// `request_settings_change` with values the person could save stores a
/// proposal and changes nothing: the answer is still
/// `settings_change_refused`, with `proposal_id`; the proposal holds each
/// key's value now and proposed; the Assistant's card is the human-only
/// `SettingsCard` for that printer. Only the person's change naming the
/// proposal saves it; then it is closed. `Not now` is the person's too.
#[tokio::test]
async fn request_settings_change_places_prefilled_card_and_changes_nothing() {
    let w = World::new().await;
    let (_, p) = printer(&w, "Ender 3").await;
    let a = assistant(&w).await;
    let (_, agent_token) = w.grant(json!(["view", "prepare"])).await;
    let before = layer(&w, &p).await;
    let input = json!({
        "printer_id": p,
        "changes": {"machine.max_nozzle_c": 260, "machine.max_bed_c": 100},
        "reason": "Your Ender 3 manual says 260 °C nozzle, 100 °C bed",
    });
    let res = tool(&w, &a, "request_settings_change", input.clone()).await;
    let err = res.clone().unwrap_err();
    assert_eq!(err.code, "settings_change_refused", "{err:?}");
    assert!(
        err.message
            .contains("Nothing was changed. The person can save it in the card."),
        "{}",
        err.message
    );
    let detail = err.detail.clone().unwrap();
    let proposal_id = detail["proposal_id"].as_str().unwrap().to_owned();
    assert!(proposal_id.starts_with("spr_"));
    assert_eq!(detail["where"]["surfaces"], json!(["app", "tray"]));
    assert_eq!(layer(&w, &p).await, before, "nothing changed");

    // The card the Assistant places: the human-only settings card.
    let cards = crate::assistant::cards::for_tool("request_settings_change", &input, &res);
    assert_eq!(cards.len(), 1);
    let root = &cards[0].message["createSurface"]["components"][0];
    assert_eq!(root["component"], "SettingsCard");
    assert_eq!(root["printerId"], json!(p));

    // Pre-filled: each key now and proposed, with its class and the reason.
    let res = get(&w, &format!("/v1/settings/proposals/{proposal_id}")).await;
    let prop = &res["proposal"];
    assert_eq!(prop["state"], "waiting");
    assert_eq!(prop["scope"], "printer");
    assert_eq!(prop["base_version"], 0);
    assert_eq!(prop["by"]["name"], "Refab Assistant");
    assert!(
        prop["items"].as_array().unwrap().contains(
            &json!({"key": "machine.max_nozzle_c", "now": null, "proposed": 260, "class": "safety"})
        ),
        "{prop}"
    );
    let list = get(&w, &format!("/v1/settings/proposals?printer_id={p}")).await;
    assert_eq!(list["proposals"].as_array().unwrap().len(), 1);

    // An agent cannot save or dismiss it.
    let path = format!("/v1/settings/printer/{p}");
    let save = json!({"set": {"machine.max_nozzle_c": 255, "machine.max_bed_c": 100}, "proposal_id": proposal_id});
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &path,
        Some(&agent_token),
        Some(save.clone()),
    )
    .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (StatusCode::FORBIDDEN, json!("human_only"))
    );
    let dismiss = format!("/v1/settings/proposals/{proposal_id}/dismiss");
    let (status, _) = call(
        &w.loopback,
        Method::POST,
        &dismiss,
        Some(&agent_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(layer(&w, &p).await, before, "still nothing changed");

    // The person saves it, with the values they had on screen.
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &path,
        Some(w.tray()),
        Some(save.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let doc = layer(&w, &p).await;
    assert_eq!(doc["layer"]["machine.max_nozzle_c"], 255);
    assert_eq!(doc["marks"]["machine.max_nozzle_c"]["by_kind"], "person");
    let res = get(&w, &format!("/v1/settings/proposals/{proposal_id}")).await;
    assert_eq!(res["proposal"]["state"], "saved");
    let versions = get(&w, &format!("/v1/settings/printer/{p}/versions")).await;
    assert_eq!(versions["versions"][0]["proposal_id"], json!(proposal_id));
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &path,
        Some(w.tray()),
        Some(save),
    )
    .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("proposal_closed"))
    );

    // A value the person's checks refuse: no proposal. On a safety key the
    // answer stays settings_change_refused, naming the check; on a set-up
    // key it is the check's code.
    let err = tool(
        &w,
        &a,
        "request_settings_change",
        json!({"printer_id": p, "changes": {"machine.max_nozzle_c": "hot"}}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "settings_change_refused", "{err:?}");
    let d = err.detail.unwrap();
    assert!(d.get("proposal_id").is_none());
    assert_eq!(d["invalid"], "invalid_value");
    let err = tool(
        &w,
        &a,
        "request_settings_change",
        json!({"printer_id": p, "changes": {"machine.nozzle_diameter_mm": -1}}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid_value", "{err:?}");
    assert!(err.detail.unwrap().get("proposal_id").is_none());

    // A newer proposal from the same agent supersedes its waiting one; the
    // person dismisses the newer one (Not now).
    let ask = |v: u16| json!({"printer_id": p, "changes": {"machine.max_bed_c": v}});
    let first = tool(&w, &a, "request_settings_change", ask(90))
        .await
        .unwrap_err();
    let second = tool(&w, &a, "request_settings_change", ask(95))
        .await
        .unwrap_err();
    let first = first.detail.unwrap()["proposal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = second.detail.unwrap()["proposal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = get(&w, &format!("/v1/settings/proposals/{first}")).await;
    assert_eq!(res["proposal"]["state"], "superseded");
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/settings/proposals/{second}/dismiss"),
        Some(w.tray()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["proposal"]["state"], "dismissed");
    // A local or detected field is never proposed: it points to the tray,
    // or is refused.
    for (key, surfaces) in [
        ("allow_auto_approve", json!(["tray"])),
        ("capabilities.leveling", json!(["app", "tray"])),
    ] {
        let err = tool(
            &w,
            &a,
            "request_settings_change",
            json!({"printer_id": p, "changes": {key: true}}),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "settings_change_refused", "{key}");
        let d = err.detail.unwrap();
        assert!(d.get("proposal_id").is_none(), "{key}");
        assert_eq!(d["where"]["surfaces"], surfaces, "{key}");
    }
    assert_eq!(
        get(&w, "/v1/settings/proposals").await["proposals"],
        json!([]),
        "nothing else waits"
    );
}

/// A key that names a secret is never proposed: nothing is stored, the
/// value is dropped at once, never stored, logged or echoed; the answer
/// names the key only. Also beside a key that could be proposed.
#[tokio::test]
async fn secret_never_proposed() {
    let w = World::new().await;
    let (_, p) = printer(&w, "Bambu X1").await;
    let a = assistant(&w).await;
    let before = layer(&w, &p).await;
    let value = "hunter2-PRINTER-ACCESS-8841";
    for (key, extra) in [
        ("access_code", json!({})),
        ("model_api_key", json!({})),
        ("access_code", json!({"machine.max_bed_c": 100})),
        ("printer.api_token", json!({})),
    ] {
        let mut changes = extra.as_object().unwrap().clone();
        changes.insert(key.into(), json!(value));
        let res = tool(
            &w,
            &a,
            "request_settings_change",
            json!({"printer_id": p, "changes": changes, "reason": "so I can connect it"}),
        )
        .await;
        let err = res.unwrap_err();
        assert_eq!(err.code, "settings_change_refused", "{key}: {err:?}");
        let detail = err.detail.clone().unwrap();
        assert_eq!(detail["secret"], key);
        assert!(detail.get("proposal_id").is_none());
        assert!(!format!("{err:?}").contains(value), "{key}: echoed");
    }
    assert_eq!(layer(&w, &p).await, before);
    assert_eq!(
        get(&w, "/v1/settings/proposals").await["proposals"],
        json!([])
    );
    for e in activity(&w).await {
        assert!(
            !serde_json::to_string(&e).unwrap().contains(value),
            "logged: {e:?}"
        );
    }
    assert!(!w.on_disk(value), "the value reached the data folder");
}

// --- Confirming and auto-approve ----------------------------------------------

/// An agent's nozzle and loaded material are unconfirmed: under
/// `auto_approve` a start the policy would allow standing needs a person
/// (`unconfirmed_setup_value`). The person confirms them (with the layer's
/// version, so they confirm what they saw); then the standing approval
/// stands. A later agent write is unconfirmed again. An agent cannot
/// confirm.
#[tokio::test]
async fn auto_approve_needs_person_confirmation_of_agent_set_nozzle_and_material() {
    let w = World::new().await;
    let (_, p) = printer(&w, "Ender 3").await;
    let a = assistant(&w).await;
    let (_, agent_token) = w.grant(json!(["view", "prepare"])).await;
    tool(
        &w,
        &a,
        "update_printer_setup",
        json!({"printer_ids": [p], "changes": {"machine.nozzle_diameter_mm": 0.6, "materials_loaded": [{"slot": 0, "material": "PETG"}]}, "reason": "0.6 nozzle, PETG loaded"}),
    )
    .await
    .unwrap();
    let unconfirmed = async || {
        let mut tx = w.app.db.read().await.unwrap();
        let keys = crate::fleet::setup::unconfirmed_policy_keys(&mut tx, &p)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        keys
    };
    assert_eq!(unconfirmed().await, POLICY_RELIED_SETUP_KEYS);

    // What the policy makes of a standing approval with them unconfirmed.
    let standing = Decision {
        outcome: Outcome::Allow(Grounds::Standing {
            ack: refab_config::BedClearAck {
                user: w.app.install.person_id.clone(),
                printer: p.clone(),
                at: w.app.clock.now(),
            },
            limits: refab_protocol::AutoApproveLimits {
                agent_id: a.clone(),
                materials: vec!["PETG".into()],
                max_nozzle_c: 250,
                max_bed_c: 80,
                max_duration_s: 3600,
            },
        }),
        check: Check::ApprovalMode,
    };
    let keys = unconfirmed().await;
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let d = refab_policy::confirm_setup_values(standing.clone(), &keys);
    assert_eq!(
        d.outcome,
        Outcome::NeedsHuman(Reason::UnconfirmedSetupValue {
            key: "machine.nozzle_diameter_mm".into()
        })
    );

    // An agent cannot confirm; a stale version is a conflict.
    let path = format!("/v1/settings/printer/{p}/confirm");
    let body = json!({"keys": ["machine.nozzle_diameter_mm", "materials_loaded"], "version": 1});
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &path,
        Some(&agent_token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (StatusCode::FORBIDDEN, json!("human_only"))
    );
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &path,
        Some(w.tray()),
        Some(json!({"keys": ["materials_loaded"], "version": 0})),
    )
    .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("version_conflict"))
    );
    assert_eq!(unconfirmed().await.len(), 2);

    // The person confirms both: the standing approval stands.
    let (status, res) = call(&w.loopback, Method::POST, &path, Some(w.tray()), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["marks"]["materials_loaded"]["confirmed"]["by"], "tray");
    assert!(unconfirmed().await.is_empty());
    assert_eq!(
        refab_policy::confirm_setup_values(standing.clone(), &[]),
        standing
    );
    assert_eq!(
        layer(&w, &p).await["version"],
        1,
        "confirming stores no version"
    );

    // A later agent write of the material is unconfirmed again.
    tool(
        &w,
        &a,
        "update_printer_setup",
        json!({"printer_ids": [p], "changes": {"materials_loaded": [{"slot": 0, "material": "PLA"}]}, "reason": "PLA now"}),
    )
    .await
    .unwrap();
    assert_eq!(unconfirmed().await, ["materials_loaded"]);
}

// --- Detection --------------------------------------------------------------

fn report(mesh_saved: bool, firmware: &str) -> CapabilitiesReport {
    serde_json::from_value(json!({
        "firmware": firmware, "firmware_version": "2.0.8.2",
        "machine_type": "Ender-3",
        "sd_upload": true, "auto_temp_report": true, "filament_sensor": false,
        "abl": true, "camera": false, "material_slots": 1,
        "leveling": "mesh", "mesh_saved": mesh_saved, "heated_bed": true,
        "probe_offset_mm": {"x": -44.0, "y": -6.0, "z": -2.05},
    }))
    .unwrap()
}

async fn store(w: &World, device: &DeviceId, p: &PrinterId, r: &CapabilitiesReport) {
    let mut tx = w.app.db.write().await.unwrap();
    crate::fleet::profile::store_capabilities(&mut tx, device, p, r, w.app.clock.now())
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// The first report is the baseline: no entry. A changed saved mesh is a
/// detected `note` asking `Did you relevel?`; a repeat within 10 minutes
/// raises its count. The person's `Yes` makes it `levelled`, which resets
/// the counter; answering changes no setting. New firmware is a
/// `firmware_updated` entry with no question.
#[tokio::test]
async fn detected_mesh_change_logged_with_did_you_question() {
    let w = World::new().await;
    let (device, p) = printer(&w, "Ender 3").await;
    store(&w, &device, &p, &report(true, "Marlin 2.0.8.2")).await;
    let log = get(&w, &format!("/v1/printers/{p}/log")).await;
    assert_eq!(
        log["entries"],
        json!([]),
        "the first report is the baseline"
    );

    store(&w, &device, &p, &report(false, "Marlin 2.0.8.2")).await;
    store(&w, &device, &p, &report(true, "Marlin 2.0.8.2")).await;
    let log = get(&w, &format!("/v1/printers/{p}/log?open_questions=true")).await;
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{log}");
    let e = &entries[0];
    assert_eq!(e["kind"], "note");
    assert_eq!(e["source"], "detected");
    assert_eq!(e["author"]["kind"], "detection");
    assert_eq!(e["detected"]["event"], "mesh_changed");
    assert_eq!(e["detected"]["count"], 2, "a repeat raises the count");
    assert_eq!(e["detected"]["detail"]["mesh_saved"]["new"], true);
    assert_eq!(
        e["question"],
        json!({"text": "Did you relevel?", "yes_kind": "levelled"})
    );
    assert_eq!(e["answer"], Value::Null);
    let version = layer(&w, &p).await["version"].clone();

    // The person answers Yes: the entry is now `levelled` and counts.
    let id = e["entry_id"].as_str().unwrap();
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/printers/{p}/log/{id}/answer"),
        Some(w.tray()),
        Some(json!({"answer": "yes"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["entry"]["kind"], "levelled");
    assert_eq!(res["entry"]["answer"]["answer"], "yes");
    assert_eq!(res["entry"]["answer"]["by"]["kind"], "person");
    assert_eq!(
        layer(&w, &p).await["version"],
        version,
        "no setting changed"
    );
    let log = get(&w, &format!("/v1/printers/{p}/log?open_questions=true")).await;
    assert_eq!(log["entries"], json!([]));
    assert_eq!(log["counters"]["prints_since_levelling"], 0);

    // New firmware.
    store(&w, &device, &p, &report(true, "Marlin 2.1.2")).await;
    let log = get(&w, &format!("/v1/printers/{p}/log?kind=firmware_updated")).await;
    let e = &log["entries"][0];
    assert_eq!(e["detected"]["event"], "firmware_changed");
    assert_eq!(e["question"], Value::Null);
    assert!(
        activity(&w)
            .await
            .iter()
            .any(|e| e.action == "printer.log_added" && e.actor_kind == "system")
    );
}

// --- log_printer_event and get_printer_log ----------------------------------------

/// An agent adds a `told` and a `suggested` entry, corrects its own, and
/// records the person's answer; `get_printer_log` reads them back newest
/// first, with the open questions, counters and reminders; the person's
/// route serves the same entries. An agent cannot correct another's entry,
/// and every logbook write route is human-only. The text is never logged.
#[tokio::test]
async fn log_printer_event_and_get_printer_log_round_trip() {
    let w = World::new().await;
    let (_, p) = printer(&w, "Ender 3").await;
    let a = assistant(&w).await;
    let (other, other_token) = w.grant(json!(["view", "prepare"])).await;
    let now = crate::db::ts(w.app.clock.now());

    let told = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"printer_id": p, "kind": "nozzle_changed", "source": "told", "text": "Swapped to a 0.6 hardened nozzle", "at": now - 3600}),
    )
    .await
    .unwrap();
    let told = told.result["entry"].clone();
    assert_eq!(told["source"], "told");
    assert_eq!(told["author"]["name"], "Refab Assistant");
    assert_eq!(told["at"], now - 3600);
    let suggested = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"printer_id": p, "kind": "levelled", "source": "suggested", "text": "First layer looks relevelled"}),
    )
    .await
    .unwrap();
    let suggested = suggested.result["entry"].clone();
    assert_eq!(suggested["question"]["text"], "Did this happen?");

    // Read back: newest first, one open question, the counters.
    let log = tool(&w, &a, "get_printer_log", json!({"printer_id": p}))
        .await
        .unwrap();
    let entries = log.result["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["entry_id"], suggested["entry_id"]);
    assert_eq!(entries[1]["entry_id"], told["entry_id"]);
    assert_eq!(log.result["counters"]["prints_since_nozzle_change"], 0);
    assert_eq!(log.result["next_before"], Value::Null);
    let open = tool(
        &w,
        &a,
        "get_printer_log",
        json!({"printer_id": p, "open_questions": true}),
    )
    .await
    .unwrap();
    assert_eq!(open.result["entries"].as_array().unwrap().len(), 1);
    let page = tool(
        &w,
        &a,
        "get_printer_log",
        json!({"printer_id": p, "limit": 1}),
    )
    .await
    .unwrap();
    assert_eq!(page.result["next_before"], suggested["entry_id"]);
    let page = tool(
        &w,
        &a,
        "get_printer_log",
        json!({"printer_id": p, "before": suggested["entry_id"]}),
    )
    .await
    .unwrap();
    assert_eq!(page.result["entries"][0]["entry_id"], told["entry_id"]);

    // Correct its own; answer the question.
    let fixed = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"entry_id": told["entry_id"], "text": "Swapped to a 0.6 mm hardened steel nozzle"}),
    )
    .await
    .unwrap();
    assert_eq!(fixed.result["entry"]["edited"]["by"]["kind"], "agent");
    let answered = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"entry_id": suggested["entry_id"], "answer": "yes"}),
    )
    .await
    .unwrap();
    assert_eq!(answered.result["entry"]["answer"]["answer"], "yes");
    // No question: no_question. A mix of ways: bad_input. A future time:
    // invalid_value.
    let err = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"entry_id": told["entry_id"], "answer": "no"}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "no_question");
    let err = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"printer_id": p, "entry_id": told["entry_id"], "kind": "note"}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "bad_input");
    let err = tool(
        &w,
        &a,
        "log_printer_event",
        json!({"printer_id": p, "kind": "note", "source": "told", "at": now + 60}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid_value");

    // Another agent cannot correct this agent's entry, nor delete any.
    let err = tool(
        &w,
        &other,
        "log_printer_event",
        json!({"entry_id": told["entry_id"], "text": "nope"}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "not_your_entry");

    // The person's route serves the same entries; its writes are human-only.
    let res = get(&w, &format!("/v1/printers/{p}/log")).await;
    assert_eq!(res["entries"].as_array().unwrap().len(), 2);
    assert_eq!(
        res["entries"][1]["text"],
        "Swapped to a 0.6 mm hardened steel nozzle"
    );
    let (status, _) = call(
        &w.loopback,
        Method::GET,
        &format!("/v1/printers/{p}/log"),
        Some(&other_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "view reads it");
    let id = told["entry_id"].as_str().unwrap();
    for (method, path, body) in [
        (
            Method::POST,
            format!("/v1/printers/{p}/log"),
            Some(json!({"kind": "cleaned"})),
        ),
        (
            Method::PATCH,
            format!("/v1/printers/{p}/log/{id}"),
            Some(json!({"text": "x"})),
        ),
        (Method::DELETE, format!("/v1/printers/{p}/log/{id}"), None),
        (
            Method::POST,
            format!("/v1/printers/{p}/log/{id}/answer"),
            Some(json!({"answer": "no"})),
        ),
    ] {
        let (status, res) =
            call(&w.loopback, method.clone(), &path, Some(&other_token), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {res}");
        assert_eq!(res["error"]["code"], "human_only");
    }
    // The person adds, edits and deletes.
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/printers/{p}/log"),
        Some(w.tray()),
        Some(json!({"kind": "cleaned", "text": "IPA on the bed"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    assert_eq!(res["entry"]["source"], "person");
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/printers/{p}/log"),
        Some(w.tray()),
        Some(json!({"kind": "setup_changed"})),
    )
    .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("invalid_value"))
    );
    let (status, _) = call(
        &w.loopback,
        Method::DELETE,
        &format!("/v1/printers/{p}/log/{id}"),
        Some(w.tray()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let res = get(&w, &format!("/v1/printers/{p}/log")).await;
    assert_eq!(res["entries"].as_array().unwrap().len(), 2);
    assert_eq!(res["counters"]["days_since_cleaned"], 0);

    // The activity log has each write with the entry ID, never the text.
    let log = activity(&w).await;
    for action in [
        "printer.log_added",
        "printer.log_edited",
        "printer.log_answered",
        "printer.log_deleted",
    ] {
        assert!(log.iter().any(|e| e.action == action), "{action}");
    }
    for e in &log {
        let text = serde_json::to_string(e).unwrap();
        assert!(
            !text.contains("hardened") && !text.contains("IPA"),
            "{text}"
        );
    }
}

// --- A person's own set-up change -------------------------------------------------

/// A person's own settings change that writes a set-up key gets a
/// `setup_changed` entry of its own: `person`, `Changed in settings`, with
/// its change listed. A change of safety keys only writes no entry
/// (printer-logbook.md, "A set-up change with no entry").
#[tokio::test]
async fn person_setup_change_writes_setup_changed_entry() {
    let w = World::new().await;
    let (_device, p) = printer(&w, "Ender 3").await;
    let path = format!("/v1/settings/printer/{p}");
    let patch = |body: Value| {
        let (w, path) = (&w, &path);
        async move {
            let (status, res) =
                call(&w.loopback, Method::PATCH, path, Some(w.tray()), Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{res}");
            res
        }
    };

    // Safety only: no entry.
    patch(json!({"set": {"safety.max_bed_c": 90}})).await;
    let log = get(&w, &format!("/v1/printers/{p}/log")).await;
    assert_eq!(
        log["entries"],
        json!([]),
        "a safety change is not a logbook entry"
    );

    // A set-up key: one entry, the person's, listing the change with its version.
    let res = patch(json!({"set": {"machine.nozzle_diameter_mm": 0.6}})).await;
    let version = res["version"].as_i64().unwrap();
    let log = get(&w, &format!("/v1/printers/{p}/log")).await;
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{log}");
    let e = &entries[0];
    assert_eq!(e["kind"], "setup_changed");
    assert_eq!(e["source"], "person");
    assert_eq!(e["author"]["kind"], "person");
    assert_eq!(e["text"], crate::fleet::setup::CHANGED_IN_SETTINGS);
    assert_eq!(e["changes"][0]["key"], "machine.nozzle_diameter_mm");
    assert_eq!(e["changes"][0]["after"], 0.6);
    assert_eq!(e["changes"][0]["version"], version);
    assert_eq!(e["changes"][0]["undone"], false);
    let versions = get(&w, &format!("/v1/settings/printer/{p}/versions")).await;
    assert_eq!(versions["versions"][0]["entry_id"], e["entry_id"]);
    // The mark stays the person's: nothing for anyone to confirm.
    assert_eq!(
        layer(&w, &p).await["marks"]["machine.nozzle_diameter_mm"]["by_kind"],
        "person"
    );
}
