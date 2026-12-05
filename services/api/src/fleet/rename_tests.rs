//! G-01: renaming a printer (printers-api spec, "Renaming a printer"),
//! through the real routes, services, tools and database with real
//! credentials. The display name is the printer layer's `identity.name`,
//! else the name the printer was added with.

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use refab_protocol::{AgentId, PrinterId};
use serde_json::{Value, json};

use crate::files::{FileKind, NewFile};
use crate::listen::testing::{World, call};
use crate::principal::{AgentKind, Person, PersonVia, Principal};

/// A bridge with one printer added as `name`, stored directly.
async fn printer(w: &World, name: &str) -> PrinterId {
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
    printer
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

async fn get(w: &World, path: &str) -> Value {
    let (status, res) = call(&w.loopback, Method::GET, path, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK, "{path}: {res}");
    res
}

/// A G-code job queued on `printer` by the person at the PC.
async fn job(w: &World, printer: &PrinterId) -> String {
    let tray = Principal::Person(Person::new(
        PersonVia::Tray,
        w.app.install.person_id.clone(),
    ));
    let file = crate::files::store(
        &w.app,
        &tray,
        &NewFile {
            kind: FileKind::Gcode,
            name: "benchy.gcode".into(),
            content_type: None,
        },
        Bytes::from_static(b";TIME:600\n;MATERIAL:PLA\nM104 S0\n"),
    )
    .await
    .unwrap();
    let view = crate::jobs::queue(
        &w.app,
        &tray,
        crate::jobs::QueueJob {
            printer_id: printer.clone(),
            file_id: file.file_id,
            name: Some("Benchy".into()),
        },
    )
    .await
    .unwrap();
    view.job_id.to_string()
}

/// Every place this test reads a printer's name: the printer list, the
/// printer, a job's record, the Assistant's `list_printers` and the
/// projects' job index the projects service uses.
async fn names_everywhere(w: &World, p: &PrinterId, job: &str) -> Vec<String> {
    let mut out = Vec::new();
    let list = get(w, "/v1/printers").await;
    out.push(
        list["printers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["printer_id"] == json!(p))
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    let one = get(w, &format!("/v1/printers/{p}")).await;
    out.push(one["printer"]["name"].as_str().unwrap().to_owned());
    let j = get(w, &format!("/v1/jobs/{job}")).await;
    let j = if j.get("job").is_some() {
        &j["job"]
    } else {
        &j
    };
    out.push(j["printer_name"].as_str().unwrap().to_owned());
    let a = assistant(w).await;
    let listed = crate::tools::call(&w.app, &a, "list_printers", json!({}))
        .await
        .unwrap();
    let names: Vec<String> = listed.result["printers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["printer_id"] == json!(p))
        .map(|x| x["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 1, "{}", listed.result);
    out.extend(names);
    // The policy's view of the printer (approval cards, notifications).
    let mut tx = w.app.db.read().await.unwrap();
    let ctx = crate::jobs::facts::printer_ctx(&mut tx, p)
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    out.push(ctx.name);
    out
}

/// A person renames a printer on the phone: one settings change of
/// `identity.name` by the person (a version, its mark, the logbook's
/// `Changed in settings`, the activity log), and the new name is the
/// printer's name everywhere at once. An agent's rename through
/// `update_printer_setup` shows everywhere too, the person's Undo brings
/// the person's name back, and a revert that unsets `identity.name` brings
/// back the name the printer was added with. Bad names change nothing.
#[tokio::test]
async fn rename_printer_changes_its_name_everywhere() {
    let w = World::new().await;
    let p = printer(&w, "Ender 3").await;
    let other = printer(&w, "Prusa").await;
    let job = job(&w, &p).await;
    let (_, phone) = w.pair_phone("Pixel").await;
    for name in names_everywhere(&w, &p, &job).await {
        assert_eq!(name, "Ender 3");
    }

    // The person's Rename, from the phone.
    let path = format!("/v1/printers/{p}");
    let (status, res) = call(
        &w.lan,
        Method::PATCH,
        &path,
        Some(&phone),
        Some(json!({"name": "  Workshop Ender  "})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["printer"]["name"], "Workshop Ender");
    assert_eq!(res["printer"]["printer_id"], json!(p));
    for name in names_everywhere(&w, &p, &job).await {
        assert_eq!(name, "Workshop Ender");
    }
    // The other printer keeps its name.
    assert_eq!(
        get(&w, &format!("/v1/printers/{other}")).await["printer"]["name"],
        "Prusa"
    );

    // One version by the person, with its mark and logbook entry.
    let doc = get(&w, &format!("/v1/settings/printer/{p}")).await;
    assert_eq!(doc["version"], 1, "{doc}");
    assert_eq!(doc["resolved"]["identity"]["name"], "Workshop Ender");
    assert_eq!(doc["marks"]["identity.name"]["by_kind"], "person", "{doc}");
    let log = get(&w, &format!("/v1/printers/{p}/log")).await;
    assert!(
        log["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "setup_changed" && e["text"] == "Changed in settings"),
        "{log}"
    );
    let mut tx = w.app.db.read().await.unwrap();
    let acts = crate::activity::recent(&mut tx, 100).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(acts.iter().any(|e| e.action == "settings.changed"));

    // The Assistant renames it (a set-up key): the same key, everywhere.
    let a = assistant(&w).await;
    crate::tools::call(
        &w.app,
        &a,
        "update_printer_setup",
        json!({"printer_ids": [p], "changes": {"identity.name": "Garage Ender"}, "reason": "call it Garage Ender"}),
    )
    .await
    .unwrap();
    for name in names_everywhere(&w, &p, &job).await {
        assert_eq!(name, "Garage Ender");
    }
    // The person undoes the agent's rename: the person's name is back.
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/settings/printer/{p}/versions/2/undo"),
        Some(w.tray()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    for name in names_everywhere(&w, &p, &job).await {
        assert_eq!(name, "Workshop Ender");
    }
    // A revert to before any rename unsets identity.name: the added name.
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/settings/printer/{p}/revert"),
        Some(w.tray()),
        Some(json!({"to_version": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    for name in names_everywhere(&w, &p, &job).await {
        assert_eq!(name, "Ender 3");
    }

    // Bad names and unknown printers change nothing.
    let version = get(&w, &format!("/v1/settings/printer/{p}")).await["version"].clone();
    for body in [
        json!({"name": "   "}),
        json!({"name": "x".repeat(65)}),
        json!({"name": "Ok", "extra": 1}),
        json!({}),
    ] {
        let (status, res) = call(
            &w.loopback,
            Method::PATCH,
            &path,
            Some(w.tray()),
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {res}");
        assert_eq!(res["error"]["code"], "bad_request", "{res}");
    }
    let (status, _) = call(
        &w.loopback,
        Method::PATCH,
        &format!("/v1/printers/{}", crate::ids::printer()),
        Some(w.tray()),
        Some(json!({"name": "Ghost"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        get(&w, &format!("/v1/settings/printer/{p}")).await["version"],
        version
    );
    for name in names_everywhere(&w, &p, &job).await {
        assert_eq!(name, "Ender 3");
    }
}

/// The Rename route is the person's: an agent credential, whatever its
/// scopes (the Assistant's own grant included), gets `403 human_only`, the
/// attempt is logged, and nothing changes; nobody unpaired gets anything.
/// An agent renames only through `update_printer_setup`, the set-up
/// change path (scope `prepare`), which the kill switch suspends.
#[tokio::test]
async fn agent_cannot_rename_directly() {
    let w = World::new().await;
    let p = printer(&w, "Ender 3").await;
    let path = format!("/v1/printers/{p}");
    let (agent, token) = w
        .grant(json!([
            "view",
            "design",
            "prepare",
            "print",
            "control",
            "raw_gcode"
        ]))
        .await;
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &path,
        Some(&token),
        Some(json!({"name": "Mine now"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "human_only", "{res}");
    let (status, _) = call(
        &w.lan,
        Method::PATCH,
        &path,
        None,
        Some(json!({"name": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let doc = get(&w, &format!("/v1/settings/printer/{p}")).await;
    assert_eq!(doc["version"], 0, "{doc}");
    assert_eq!(get(&w, &path).await["printer"]["name"], "Ender 3");
    let mut tx = w.app.db.read().await.unwrap();
    let acts = crate::activity::recent(&mut tx, 100).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(
        acts.iter()
            .any(|e| e.action == "human_only.refused"
                && e.actor_id.as_deref() == Some(agent.as_str())),
        "the refusal is logged"
    );

    // Without `prepare` (a grant left with `view` by the kill switch) the
    // set-up path is refused too, and nothing changes.
    let (viewer, _) = w.grant(json!(["view"])).await;
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &format!("/v1/grants/{viewer}"),
        Some(w.tray()),
        Some(json!({"suspended": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let err = crate::tools::call(
        &w.app,
        &viewer,
        "update_printer_setup",
        json!({"printer_ids": [p], "changes": {"identity.name": "Mine now"}, "reason": "x"}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "suspended_by_kill_switch", "{err:?}");
    assert_eq!(get(&w, &path).await["printer"]["name"], "Ender 3");
}
