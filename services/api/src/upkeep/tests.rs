//! Automatic upkeep (W-11, ADR-0060): the update logged once, the daily
//! back-up (made, kept to seven, deferred while delivering, off when
//! switched off) and the tray-only routes.

use axum::http::{Method, StatusCode};
use serde_json::json;

use super::*;
use crate::listen::testing::{World, call};

const DEVICE: &str = "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const PRINTER: &str = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const FILE: &str = "fil_01JD7X8K3M5N6P7Q8R9S0T1V2W";

async fn exec(w: &World, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(w.app.db.pool())
        .await
        .unwrap();
}

async fn activity_of(w: &World, kind: &str) -> Vec<crate::activity::Record> {
    let mut tx = w.app.db.read().await.unwrap();
    let all = crate::activity::recent(&mut tx, 500).await.unwrap();
    tx.rollback().await.unwrap();
    all.into_iter().filter(|e| e.action == kind).collect()
}

/// A bridge, a printer and a job in `state`.
async fn job_in(w: &World, state: &str) {
    exec(w, &format!("INSERT INTO devices (device_id, name, created_at) VALUES ('{DEVICE}', 'This PC', unixepoch())")).await;
    exec(w, &format!(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
         VALUES ('{PRINTER}', '{DEVICE}', 'Ender 3', 'marlin_usb', '{{\"kind\":\"usb\",\"port\":\"COM3\"}}', unixepoch())"
    ))
    .await;
    exec(
        w,
        &format!(
            "INSERT INTO files (file_id, kind, name, size_bytes, sha256, created_by_kind, created_at)
             VALUES ('{FILE}', 'gcode', 'cube.gcode', 4, '{}', 'person', unixepoch())",
            "0".repeat(64)
        ),
    )
    .await;
    std::fs::create_dir_all(w.app.files.dir()).unwrap();
    std::fs::write(w.app.files.dir().join(FILE), b"G28\n").unwrap();
    exec(
        w,
        &format!(
            "INSERT INTO jobs (job_id, printer_id, file_id, name, state, gcode_sha256, facts,
                               queued_by_kind, created_at, updated_at)
             VALUES ('job_1', '{PRINTER}', '{FILE}', 'Cube', '{state}', '{}', '{{}}', 'person',
                     unixepoch(), unixepoch())",
            "0".repeat(64)
        ),
    )
    .await;
}

const DAY: i64 = 24 * 60 * 60;

#[tokio::test]
async fn app_update_is_logged_once() {
    let w = World::new().await;
    // A new install logs nothing.
    assert_eq!(note_version_as(&w.app.db, "1.0.0").await.unwrap(), None);
    assert!(activity_of(&w, "app.updated").await.is_empty());
    // The same version again: nothing.
    assert_eq!(note_version_as(&w.app.db, "1.0.0").await.unwrap(), None);
    // The first start after an update: logged once, by the system.
    assert_eq!(
        note_version_as(&w.app.db, "1.1.0")
            .await
            .unwrap()
            .as_deref(),
        Some("1.0.0")
    );
    note_version_as(&w.app.db, "1.1.0").await.unwrap();
    let logged = activity_of(&w, "app.updated").await;
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].actor_kind, "system");
    assert_eq!(logged[0].detail, json!({"from": "1.0.0", "to": "1.1.0"}));
}

#[tokio::test]
async fn auto_update_follows_the_bridge_layer() {
    let w = World::new().await;
    assert!(auto_update(&w.app.db).await.unwrap(), "on by default");
    let (s, body) = call(&w.loopback, Method::GET, "/v1/upkeep", Some(w.tray()), None).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["auto_update"], true);

    exec(
        &w,
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('bridge', 'dev_1', '{\"bridge.auto_update\": true}', 1, unixepoch())",
    )
    .await;
    assert!(auto_update(&w.app.db).await.unwrap());
    exec(
        &w,
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('bridge', 'dev_2', '{\"bridge.auto_update\": false}', 1, unixepoch())",
    )
    .await;
    assert!(!auto_update(&w.app.db).await.unwrap(), "any layer off: off");
    let (_, body) = call(&w.loopback, Method::GET, "/v1/upkeep", Some(w.tray()), None).await;
    assert_eq!(body["auto_update"], false);
}

#[tokio::test]
async fn daily_backup_runs_and_keeps_seven() {
    let w = World::new().await;
    let dir = backups_dir(&w.app);
    std::fs::create_dir_all(&dir).unwrap();
    // Something else in the folder is never touched.
    std::fs::write(dir.join("mine.zip"), b"x").unwrap();

    let first = daily_backup(&w.app).await;
    let Daily::Made(path) = first else {
        panic!("{first:?}")
    };
    assert!(path.exists());
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(PREFIX)
    );
    // Not again the same day.
    w.clock.advance(DAY - 60);
    assert_eq!(daily_backup(&w.app).await, Daily::NotDue);

    for _ in 0..9 {
        w.clock.advance(DAY);
        assert!(matches!(daily_backup(&w.app).await, Daily::Made(_)));
    }
    let left = kept(&dir);
    assert_eq!(left.len(), KEEP, "{left:?}");
    assert!(dir.join("mine.zip").exists());
    assert!(
        std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .all(|e| !e.file_name().to_string_lossy().ends_with(".partial"))
    );
    // Logged by the system, marked automatic.
    let made = activity_of(&w, "backup.created").await;
    assert_eq!(made.len(), 10);
    assert_eq!(made[0].actor_kind, "system");
    assert_eq!(made[0].detail["auto"], true, "{:?}", made[0]);

    let (_, body) = call(&w.loopback, Method::GET, "/v1/upkeep", Some(w.tray()), None).await;
    assert_eq!(body["backups"]["auto"], true);
    assert_eq!(body["backups"]["kept"], 7);
    assert!(body["backups"]["last_at"].is_string(), "{body}");
}

#[tokio::test]
async fn daily_backup_waits_while_delivering() {
    let w = World::new().await;
    job_in(&w, "delivering").await;
    assert_eq!(daily_backup(&w.app).await, Daily::Deferred);
    assert!(kept(&backups_dir(&w.app)).is_empty());
    assert!(activity_of(&w, "backup.failed").await.is_empty());
    // The next look, once delivered, makes it.
    exec(
        &w,
        "UPDATE jobs SET state = 'printing' WHERE job_id = 'job_1'",
    )
    .await;
    assert!(matches!(daily_backup(&w.app).await, Daily::Made(_)));
}

#[tokio::test]
async fn daily_backup_off_makes_none() {
    let w = World::new().await;
    let (s, body) = call(
        &w.loopback,
        Method::PUT,
        "/v1/backups/auto",
        Some(w.tray()),
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    assert_eq!(daily_backup(&w.app).await, Daily::Off);
    w.clock.advance(3 * DAY);
    assert_eq!(daily_backup(&w.app).await, Daily::Off);
    assert!(kept(&backups_dir(&w.app)).is_empty());
    assert_eq!(activity_of(&w, "backups.auto_changed").await.len(), 1);
    let (_, body) = call(&w.loopback, Method::GET, "/v1/upkeep", Some(w.tray()), None).await;
    assert_eq!(body["backups"]["auto"], false);
}

#[tokio::test]
async fn upkeep_routes_are_tray_only() {
    let w = World::new().await;
    let (_, phone) = w.pair_phone("Ana's Pixel").await;
    let (_, agent) = w.grant(json!(["view", "print", "control"])).await;
    for (method, path, body) in [
        (Method::GET, "/v1/upkeep", None),
        (
            Method::PUT,
            "/v1/backups/auto",
            Some(json!({"enabled": false})),
        ),
    ] {
        let (s, res) = call(&w.lan, method.clone(), path, Some(&phone), body.clone()).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(res["error"]["code"], "tray_only");
        let (s, res) = call(&w.loopback, method, path, Some(&agent), body).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(res["error"]["code"], "human_only");
    }
    assert_eq!(activity_of(&w, "tray_only.refused").await.len(), 2);
    assert!(backups_state(&w.app.db).await.unwrap().0, "still on");
}
