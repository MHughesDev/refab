//! Back-up and restore (jobs-api spec, "Back-up and restore"): tray only,
//! refused while delivering or while a printer is not idle, hostile
//! archives refused, and a staged restore that starts nothing.

use std::io::{Cursor, Read, Write};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use zip::ZipArchive;
use zip::write::SimpleFileOptions;

use super::*;
use crate::listen::testing::{World, call};

const DEVICE: &str = "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const PRINTER: &str = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const FILE: &str = "fil_01JD7X8K3M5N6P7Q8R9S0T1V2W";

/// Over the loopback listener, where the tray and agents on the PC are.
async fn raw(
    w: &World,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, Vec<u8>) {
    raw_at(&w.loopback, method, path, token, body).await
}

/// A request with a raw body to `r`; the status and the raw answer.
async fn raw_at(
    r: &axum::Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = req
        .header(header::CONTENT_TYPE, "application/zip")
        .body(Body::from(body))
        .unwrap();
    let res = r.clone().oneshot(req).await.unwrap();
    let status = res.status();
    (
        status,
        res.into_body().collect().await.unwrap().to_bytes().to_vec(),
    )
}

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

async fn exec(w: &World, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(w.app.db.pool())
        .await
        .unwrap();
}

/// A bridge, a printer (idle, in auto-approve with a standing
/// acknowledgment), a G-code file on disk and a job in `state`.
async fn setup(w: &World, state: &str) {
    exec(w, &format!("INSERT INTO devices (device_id, name, created_at) VALUES ('{DEVICE}', 'This PC', unixepoch())")).await;
    exec(w, &format!(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
         VALUES ('{PRINTER}', '{DEVICE}', 'Ender 3', 'marlin_usb', '{{\"kind\":\"usb\",\"port\":\"COM3\"}}', unixepoch())"
    ))
    .await;
    let layer = json!({
        "approval_mode": "auto_approve",
        "auto_approve.bed_clear_ack": {"user": "usr_tray", "printer": PRINTER, "at": 1},
        "safety.max_nozzle_c": 245,
    });
    exec(
        w,
        &format!(
            "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('printer', '{PRINTER}', '{layer}', 2, unixepoch())"
        ),
    )
    .await;
    set_printer(w, "idle", false).await;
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
    let nested = w.app.files.dir().join("projects/prj_1/models");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("part.stl"), b"solid part").unwrap();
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
    exec(w, "INSERT INTO approval_requests (approval_request_id, job_id, status, reason_code, reason_message,
                                            requested_by_kind, requested_by_name, created_at)
             VALUES ('apr_1', 'job_1', 'pending', 'always_ask', 'Always ask', 'person', 'Tray', unixepoch())").await;
}

async fn set_printer(w: &World, kind: &str, with_job: bool) {
    let job = if with_job { "'job_1'" } else { "NULL" };
    exec(
        w,
        &format!(
            "INSERT INTO printer_shadow (printer_id, state, local_settings, job_id, updated_at)
         VALUES ('{PRINTER}', '{{\"kind\":\"{kind}\"}}', '{{}}', {job}, unixepoch())
         ON CONFLICT (printer_id) DO UPDATE SET state = excluded.state, job_id = excluded.job_id"
        ),
    )
    .await;
}

async fn set_job(w: &World, state: &str) {
    exec(
        w,
        &format!("UPDATE jobs SET state = '{state}' WHERE job_id = 'job_1'"),
    )
    .await;
}

fn entries(zip: &[u8]) -> Vec<String> {
    let mut a = ZipArchive::new(Cursor::new(zip)).unwrap();
    (0..a.len())
        .map(|i| a.by_index(i).unwrap().name().unwrap().to_string())
        .collect()
}

fn entry(zip: &[u8], name: &str) -> Vec<u8> {
    let mut a = ZipArchive::new(Cursor::new(zip)).unwrap();
    let mut out = Vec::new();
    a.by_name(name).unwrap().read_to_end(&mut out).unwrap();
    out
}

#[tokio::test]
async fn backup_refused_while_delivering() {
    let w = World::new().await;
    let (_, phone) = w.pair_phone("Ana's Pixel").await;
    let (_, agent) = w.grant(json!(["view", "print", "control"])).await;
    setup(&w, "delivering").await;

    // While a job is delivering: refused, and no file is left behind.
    let (status, body) = raw(&w, Method::POST, "/v1/backup", Some(w.tray()), vec![]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(json_of(&body)["error"]["code"], "job_delivering");
    let work = data_dir(&w.app).join(WORK_DIR);
    let left = std::fs::read_dir(&work).map_or(0, |d| d.count());
    assert_eq!(left, 0, "a refused back-up left a file");

    // Never for a phone or an agent.
    let (status, body) = raw_at(&w.lan, Method::POST, "/v1/backup", Some(&phone), vec![]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(json_of(&body)["error"]["code"], "tray_only");
    let (status, body) = raw(&w, Method::POST, "/v1/backup", Some(&agent), vec![]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(json_of(&body)["error"]["code"], "human_only");

    // Printing goes on while a back-up is made.
    set_job(&w, "printing").await;
    let (status, zip) = raw(&w, Method::POST, "/v1/backup", Some(w.tray()), vec![]).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&zip));
    let names = entries(&zip);
    assert_eq!(names[0], MANIFEST);
    assert_eq!(names[1], DB_ENTRY);
    assert!(names.contains(&format!("files/{FILE}")), "{names:?}");
    assert!(names.contains(&"files/projects/prj_1/models/part.stl".to_owned()));
    assert!(names.iter().all(|n| !n.contains("secrets")), "{names:?}");
    let manifest: Manifest = serde_json::from_slice(&entry(&zip, MANIFEST)).unwrap();
    assert_eq!(manifest.format, FORMAT);
    assert_eq!(manifest.files, 2);
    assert_eq!(
        manifest.schema_version,
        migrate::MIGRATIONS.last().unwrap().version
    );
    assert_eq!(entry(&zip, &format!("files/{FILE}")), b"G28\n");
    // No credential or token is in it.
    for secret in [w.tray(), phone.as_str(), agent.as_str()] {
        assert!(!zip.windows(secret.len()).any(|x| x == secret.as_bytes()));
        let db = entry(&zip, DB_ENTRY);
        assert!(!db.windows(secret.len()).any(|x| x == secret.as_bytes()));
    }
    // Logged, with the person.
    let (_, log) = call(
        &w.loopback,
        Method::GET,
        "/v1/activity?limit=500",
        Some(w.tray()),
        None,
    )
    .await;
    assert!(
        log["activity"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "backup.created" && e["actor_id"] == "tray")
    );
    let left = std::fs::read_dir(&work).map_or(0, |d| d.count());
    assert_eq!(left, 0, "the back-up's temporary files were not removed");
}

#[tokio::test]
async fn restore_refused_unless_every_printer_idle() {
    let w = World::new().await;
    let (_, phone) = w.pair_phone("Ana's Pixel").await;
    setup(&w, "queued").await;
    let (status, zip) = raw(&w, Method::POST, "/v1/backup", Some(w.tray()), vec![]).await;
    assert_eq!(status, StatusCode::OK);
    let staged = data_dir(&w.app).join(STAGED_DIR);

    // A printer that is not idle, or one idle but holding a job.
    for (kind, with_job) in [
        ("printing", true),
        ("paused", true),
        ("preparing", false),
        ("busy", false),
        ("idle", true),
    ] {
        set_printer(&w, kind, with_job).await;
        let (status, body) =
            raw(&w, Method::POST, "/v1/restore", Some(w.tray()), zip.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{kind}");
        let body = json_of(&body);
        assert_eq!(body["error"]["code"], "printer_not_idle", "{kind}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Ender 3")
        );
        assert!(!staged.exists());
    }
    // Every printer idle, but a job under way.
    set_printer(&w, "idle", false).await;
    set_job(&w, "printing").await;
    let (status, body) = raw(&w, Method::POST, "/v1/restore", Some(w.tray()), zip.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(json_of(&body)["error"]["code"], "job_active");
    set_job(&w, "completed").await;
    // The kill switch engaged.
    exec(&w, "UPDATE kill_switch SET engaged = 1").await;
    let (status, body) = raw(&w, Method::POST, "/v1/restore", Some(w.tray()), zip.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(json_of(&body)["error"]["code"], "kill_switch_engaged");
    exec(&w, "UPDATE kill_switch SET engaged = 0").await;
    // A phone never.
    let (status, body) = raw_at(
        &w.lan,
        Method::POST,
        "/v1/restore",
        Some(&phone),
        zip.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(json_of(&body)["error"]["code"], "tray_only");
    assert!(!staged.exists());

    // Hostile or foreign archives: refused, nothing staged.
    let bad_zips = [
        b"not a zip".to_vec(),
        zip_of(&[("readme.txt", b"hi".as_slice())]),
        zip_of(&[(MANIFEST, br#"{"format":1,"app_version":"0","created_at":"x","schema_version":1,"files":0,"bytes":0}"#.as_slice())]),
        zip_of(&[(MANIFEST, br#"{"format":2,"app_version":"0","created_at":"x","schema_version":1,"files":0,"bytes":0}"#.as_slice()), (DB_ENTRY, b"x".as_slice())]),
        zip_of(&[(MANIFEST, br#"{"format":1,"app_version":"0","created_at":"x","schema_version":1,"files":0,"bytes":0}"#.as_slice()), (DB_ENTRY, b"x".as_slice()), ("files/../evil", b"x".as_slice())]),
        zip_of(&[(MANIFEST, br#"{"format":1,"app_version":"0","created_at":"x","schema_version":1,"files":0,"bytes":0}"#.as_slice()), (DB_ENTRY, b"not sqlite".as_slice())]),
    ];
    for (i, bad) in bad_zips.into_iter().enumerate() {
        let (status, body) = raw(&w, Method::POST, "/v1/restore", Some(w.tray()), bad).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad zip {i}: {}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(json_of(&body)["error"]["code"], "bad_backup", "bad zip {i}");
        assert!(!staged.exists(), "bad zip {i} was staged");
    }

    // Everything idle: staged, not applied.
    let (status, body) = raw(&w, Method::POST, "/v1/restore", Some(w.tray()), zip.clone()).await;
    assert_eq!(
        status,
        StatusCode::ACCEPTED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let body = json_of(&body);
    assert_eq!(body["restart"], true);
    assert_eq!(body["restore"]["files"], 2);
    assert!(staged.join(STAGED_MARKER).is_file());
    assert_eq!(
        std::fs::read(staged.join("files").join(FILE)).unwrap(),
        b"G28\n"
    );
    assert!(
        staged
            .join("files/projects/prj_1/models/part.stl")
            .is_file()
    );

    // The staged database starts nothing: the queued job is cancelled, the
    // approval expired, auto-approve off and its acknowledgment gone.
    let db = Db::open(&staged.join(DB_ENTRY)).await.unwrap();
    let (state, reason): (String, Option<String>) =
        sqlx::query_as("SELECT state, reason FROM jobs WHERE job_id = 'job_1'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(state, "cancelled");
    assert_eq!(reason.as_deref(), Some(RESTORED_REASON));
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM approval_requests WHERE approval_request_id = 'apr_1'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(status, "expired");
    let (settings, version): (String, i64) =
        sqlx::query_as("SELECT settings, version FROM settings_layers WHERE scope = 'printer'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    let settings: Value = serde_json::from_str(&settings).unwrap();
    assert_eq!(settings["approval_mode"], "always_ask");
    assert!(settings.get("auto_approve.bed_clear_ack").is_none());
    assert_eq!(settings["safety.max_nozzle_c"], 245);
    assert_eq!(version, 3);
    let (restored,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM activity WHERE action = 'backup.restored'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(restored, 1);
    db.close().await;

    // The live data is untouched until the tray applies it.
    let (live_state,): (String,) = sqlx::query_as("SELECT state FROM jobs WHERE job_id = 'job_1'")
        .fetch_one(w.app.db.pool())
        .await
        .unwrap();
    assert_eq!(live_state, "completed");
    let (_, log) = call(
        &w.loopback,
        Method::GET,
        "/v1/activity?limit=500",
        Some(w.tray()),
        None,
    )
    .await;
    assert!(
        log["activity"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "backup.restore_staged")
    );
}

#[tokio::test]
async fn restore_refuses_a_backup_from_a_newer_refab() {
    let w = World::new().await;
    let (_, zip) = raw(&w, Method::POST, "/v1/backup", Some(w.tray()), vec![]).await;
    // The same back-up with a migration this server does not know.
    let dir = crate::listen::testing::TempDir::new("too-new");
    let db_path = dir.0.join("refab.db");
    std::fs::write(&db_path, entry(&zip, DB_ENTRY)).unwrap();
    let db = Db::open(&db_path).await.unwrap();
    sqlx::query(
        "INSERT INTO schema_migrations (version, name, checksum) VALUES (9999, 'future', 'x')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    db.close().await;
    let newer = zip_of(&[
        (MANIFEST, entry(&zip, MANIFEST).as_slice()),
        (DB_ENTRY, std::fs::read(&db_path).unwrap().as_slice()),
    ]);
    let (status, body) = raw(&w, Method::POST, "/v1/restore", Some(w.tray()), newer).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json_of(&body)["error"]["code"], "backup_too_new");
    assert!(!data_dir(&w.app).join(STAGED_DIR).exists());
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        z.start_file(*name, SimpleFileOptions::default()).unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap().into_inner()
}
