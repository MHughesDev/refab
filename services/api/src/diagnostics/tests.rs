//! M4-01: the diagnostics route through the real router, credentials and
//! activity log, and the redaction pass rule by rule.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::redact::{Kind, Redactor};
use super::{personal_field, remove_personal_fields};
use crate::listen::testing::{World, call};

const DEVICE: &str = "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const PRINTER: &str = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const NET_PRINTER: &str = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2X";

async fn exec(w: &World, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(w.app.db.pool())
        .await
        .unwrap();
}

/// The test corpus (M4-01): every shape of key and token Refab stores or
/// passes, Windows paths with a user name, private addresses, email
/// addresses, and the names a person gives things.
struct Corpus {
    /// Values that must not appear anywhere in the file.
    never: Vec<String>,
    /// Log lines holding them.
    lines: Vec<String>,
}

const USER: &str = "maria.lopez";
const PRINTER_NAME: &str = "Maria's Ender";
const NET_PRINTER_NAME: &str = "Garage Voron";
const PHONE_NAME: &str = "Maria Pixel 8";
const PROJECT_NAME: &str = "Kitchen drawer knob";
const FILE_NAME: &str = "Benchy final.gcode";
const GRANT_NAME: &str = "Claude Desktop";

async fn corpus(w: &World) -> Corpus {
    let (_, agent_token) = w.grant(json!(["view"])).await;
    let (_, phone_credential) = w.pair_phone(PHONE_NAME).await;
    let qr = w.qr().await;
    let tray = w.tray().to_owned();
    let jwt = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ1c2VyXzEifQ.c2lnbmF0dXJlLWJ5dGVz".to_owned();
    let anthropic = "sk-ant-api03-Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe-AbCdEfGh".to_owned();
    let openai = "sk-proj-AbCdEf0123456789GhIjKl".to_owned();
    let moonraker = "0f1e2d3c4b5a69788796a5b4c3d2e1f0".to_owned();
    let octoprint = "A1B2C3D4E5F6A7B8C9D0E1F2A3B4C5D6".to_owned();
    let access_code = "12345678".to_owned();
    let json_code = "87654321".to_owned();
    let header_key = "ZXCVBNMASDFG".to_owned();
    let bearer = "opaquebearervalue".to_owned();
    let url_password = "hunter2pass".to_owned();
    let ips = [
        "192.168.1.42",
        "10.0.0.5",
        "172.20.3.4",
        "169.254.10.20",
        "100.64.0.7",
        "203.0.113.77",
        "fd12:3456:789a::1",
        "fe80::1c2b:3a4d:5e6f:7a8b",
        "2001:db8:85a3::8a2e:370:7334",
    ];
    let email = "maria.lopez@example.com".to_owned();
    let lines = vec![
        format!("tray credential {tray} loaded"),
        format!("agent asked with Authorization: Bearer {agent_token}"),
        format!("phone credential=\"{phone_credential}\""),
        format!("qr shown {qr}"),
        format!("assistant key {anthropic} set"),
        format!("openai-compatible {openai}"),
        format!("moonraker api_key={moonraker}"),
        format!("octoprint X-Api-Key: {octoprint}"),
        format!("added printer access_code={access_code} ok"),
        format!("printer.add {{\"access_code\":\"{json_code}\",\"name\":\"x\"}}"),
        format!("header x-api-key: {header_key}"),
        format!("approval token {jwt}"),
        format!("request Authorization: Bearer {bearer}"),
        format!("model at http://maria:{url_password}@10.0.0.5:11434/v1"),
        format!("data folder C:\\Users\\{USER}\\AppData\\Local\\Refab Data"),
        format!(
            "debug \"C:\\\\Users\\\\{USER}\\\\AppData\\\\Roaming\\\\Claude\\\\claude_desktop_config.json\""
        ),
        format!("picked C:/Users/{USER}/Desktop/bracket.stl"),
        format!("home \\Users\\{USER}\\Documents"),
        format!("lan listener on {}:47101", ips[0]),
        format!("printer at {} and {} and {}", ips[1], ips[2], ips[3]),
        format!("cgnat {} public {}", ips[4], ips[5]),
        format!("v6 [{}]:7125, {}%eth0 and {}", ips[6], ips[7], ips[8]),
        format!("contact {email}"),
        format!("printing {FILE_NAME} on {PRINTER_NAME}"),
        format!("{NET_PRINTER_NAME} found as voron-garage.local"),
        format!("phone {PHONE_NAME} seen; project {PROJECT_NAME}"),
        format!("grant {GRANT_NAME} used"),
        "photo IMG_20261203_101500.jpg uploaded".to_owned(),
        "loopback 127.0.0.1:47100 and firmware Marlin 2.0.8.2".to_owned(),
    ];
    let mut never: Vec<String> = vec![
        tray,
        agent_token,
        phone_credential,
        qr,
        anthropic,
        openai,
        moonraker,
        octoprint,
        access_code,
        json_code,
        header_key,
        jwt,
        bearer,
        url_password,
        USER.into(),
        "Users\\".into(),
        "Users/".into(),
        email,
        "example.com".into(),
        "IMG_20261203_101500".into(),
        "bracket".into(),
        "voron-garage".into(),
        PRINTER_NAME.into(),
        NET_PRINTER_NAME.into(),
        PHONE_NAME.into(),
        PROJECT_NAME.into(),
        FILE_NAME.into(),
        GRANT_NAME.into(),
        "COM7".into(),
        "Under the stairs".into(),
        "garage camera".into(),
    ];
    never.extend(ips.iter().map(|s| (*s).to_owned()));
    // The random part of each Refab credential alone.
    let randoms: Vec<String> = never[..3]
        .iter()
        .map(|c| c.rsplit('.').next().unwrap().to_owned())
        .collect();
    never.extend(randoms);
    Corpus { never, lines }
}

/// A bridge, a USB printer and a network printer with names, notes and an
/// address, a file, a project and an OpenAI-compatible address.
async fn setup(w: &World) {
    exec(w, &format!("INSERT INTO devices (device_id, name, created_at) VALUES ('{DEVICE}', 'This PC', unixepoch())")).await;
    exec(w, &format!(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
         VALUES ('{PRINTER}', '{DEVICE}', '{}', 'marlin_usb', '{{\"kind\":\"usb\",\"port\":\"COM7\"}}', unixepoch())",
        PRINTER_NAME.replace('\'', "''")
    ))
    .await;
    exec(w, &format!(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, discovery_key, created_at)
         VALUES ('{NET_PRINTER}', '{DEVICE}', '{NET_PRINTER_NAME}', 'moonraker',
                 '{{\"kind\":\"network\",\"host\":\"192.168.1.42\",\"port\":7125}}', 'moonraker:voron-garage', unixepoch())"
    ))
    .await;
    exec(w, &format!(
        "INSERT INTO printer_shadow (printer_id, state, local_settings, updated_at)
         VALUES ('{PRINTER}', '{{\"kind\":\"idle\"}}', '{{\"allow_auto_approve\":false}}', unixepoch())"
    ))
    .await;
    let layer = json!({
        "capabilities.firmware": "Marlin 2.0.8.2",
        "capabilities.firmware_version": "2.0.8.2",
        "identity.notes": "Under the stairs; ask maria.lopez@example.com",
        "identity.location": "Under the stairs",
        "camera.url": "http://192.168.1.50/garage camera",
        "safety.max_nozzle_c": 245,
    });
    exec(
        w,
        &format!(
            "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
             VALUES ('printer', '{PRINTER}', '{layer}', 1, unixepoch())"
        ),
    )
    .await;
    exec(w, &format!(
        "INSERT INTO files (file_id, kind, name, size_bytes, sha256, created_by_kind, created_at)
         VALUES ('fil_01JD7X8K3M5N6P7Q8R9S0T1V2W', 'gcode', '{FILE_NAME}', 4, '{}', 'person', unixepoch())",
        "0".repeat(64)
    ))
    .await;
    exec(w, &format!(
        "INSERT INTO projects (project_id, name, status, manifest_sha256, designs, files, notes, bytes_total, created_at, updated_at)
         VALUES ('prj_01JD7X8K3M5N6P7Q8R9S0T1V2W', '{PROJECT_NAME}', 'active', '{}', 0, 0, 0, 0, unixepoch(), unixepoch())",
        "1".repeat(64)
    ))
    .await;
    exec(
        w,
        "INSERT OR REPLACE INTO assistant_settings
            (singleton, provider, base_url, model, monthly_cap_tokens, retention_days, version, updated_at)
         VALUES (1, 'openai_compatible', 'http://10.0.0.5:11434/v1', 'llama3.3', 1000000, 30, 1, unixepoch())",
    )
    .await;
}

fn facts(lines: &[String]) -> Value {
    json!({
        "app_version": "0.1.0",
        "windows": "Windows 11 Pro 24H2 (build 26100.2605)",
        "firewall": {"checked": true, "phones": "in_place", "workers": "missing",
                     "rules": [{"name": "Refab server (phones)", "state": "in_place"}]},
        "server": {"state": "running", "pid": 4242},
        "bridge": {"paired": true, "device_name": PHONE_NAME},
        "logs": {
            "server": lines,
            "bridge": [format!("bridge connected to {PRINTER_NAME} at 192.168.1.42")],
            "tray": [format!("saved to C:\\Users\\{USER}\\Desktop\\refab-diagnostics.json")],
        },
    })
}

#[tokio::test]
async fn diagnostics_contain_no_secret_or_personal_value() {
    let w = World::new().await;
    setup(&w).await;
    let corpus = corpus(&w).await;
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        "/v1/diagnostics",
        Some(w.tray()),
        Some(facts(&corpus.lines)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let doc = &res["diagnostics"];
    let text = serde_json::to_string_pretty(doc).unwrap();
    for value in &corpus.never {
        assert!(
            !text.contains(value.as_str()),
            "{value:?} is in the diagnostics:\n{text}"
        );
        assert!(
            !text
                .to_ascii_lowercase()
                .contains(&value.to_ascii_lowercase()),
            "{value:?} (any case) is in the diagnostics"
        );
    }

    // What the file is for is still there.
    assert_eq!(doc["refab_diagnostics"], 1);
    assert_eq!(doc["refab"]["app_version"], "0.1.0");
    assert_eq!(doc["windows"], "Windows 11 Pro 24H2 (build 26100.2605)");
    assert_eq!(doc["firewall"]["workers"], "missing");
    let printers = doc["printers"].as_array().unwrap();
    assert_eq!(printers.len(), 2);
    assert_eq!(printers[0]["printer"], "printer 1");
    assert_eq!(printers[0]["driver"], "marlin_usb");
    assert_eq!(printers[0]["connection"], "usb");
    assert_eq!(printers[0]["state"], "idle");
    assert_eq!(printers[0]["firmware"], "Marlin 2.0.8.2");
    assert_eq!(printers[0]["firmware_version"], "2.0.8.2");
    assert_eq!(printers[1]["driver"], "moonraker");
    assert_eq!(printers[1]["connection"], "network");
    let kinds: Vec<&str> = doc["activity"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(
        kinds
            .iter()
            .any(|k| k.starts_with("grant.") || k.starts_with("phone.")),
        "{kinds:?}"
    );
    for e in doc["activity"].as_array().unwrap() {
        let keys: Vec<&String> = e.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["actor", "at", "kind", "outcome"], "{e}");
    }
    assert_eq!(
        doc["configuration"]["assistant"]["provider"],
        "openai_compatible"
    );
    assert_eq!(doc["configuration"]["assistant"]["address_set"], true);
    assert_eq!(doc["configuration"]["assistant"]["model"], "llama3.3");
    let logs = doc["logs"]["server"].as_array().unwrap();
    assert_eq!(logs.len(), corpus.lines.len());
    assert!(text.contains("%LOCALAPPDATA%\\\\Refab Data"), "{text}");
    assert!(text.contains("%APPDATA%"));
    assert!(text.contains("%USERPROFILE%"));
    assert!(text.contains("127.0.0.1:47100"));
    assert!(text.contains("<ip>:47101"));
    assert!(text.contains("<redacted>"));
    assert!(text.contains("<email>"));
    assert!(text.contains("<printer>"));
    assert!(text.contains("<phone>"));
    assert!(text.contains("<project>"));
    assert!(text.contains("<file>"));
    assert!(text.contains("<host>.local"));

    // Nothing is stored: the data folder holds no copy of the file.
    assert!(!w.on_disk("refab_diagnostics"));
}

#[tokio::test]
async fn diagnostics_route_is_tray_only() {
    let w = World::new().await;
    let body = facts(&["a line".to_owned()]);

    // An agent with every scope: `human_only`, logged.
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
        Method::POST,
        "/v1/diagnostics",
        Some(&token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "human_only");

    // A paired phone: `tray_only`, logged.
    let (_, phone) = w.pair_phone("Pixel").await;
    let (status, res) = call(
        &w.lan,
        Method::POST,
        "/v1/diagnostics",
        Some(&phone),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "tray_only");

    // Nobody unpaired gets anything, on either listener.
    for router in [&w.lan, &w.loopback] {
        let (status, _) = call(
            router,
            Method::POST,
            "/v1/diagnostics",
            None,
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    let mut tx = w.app.db.read().await.unwrap();
    let acts = crate::activity::recent(&mut tx, 100).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(
        acts.iter()
            .any(|e| e.action == "human_only.refused"
                && e.actor_id.as_deref() == Some(agent.as_str()))
    );
    assert!(
        acts.iter().any(|e| e.action == "tray_only.refused"
            && e.subject.as_deref() == Some("POST /v1/diagnostics"))
    );

    // The person at the PC gets it; there is no read of it (no GET).
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        "/v1/diagnostics",
        Some(w.tray()),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, _) = call(
        &w.loopback,
        Method::GET,
        "/v1/diagnostics",
        Some(w.tray()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

    // An unknown field is refused, so nothing else rides along.
    let (status, _) = call(
        &w.loopback,
        Method::POST,
        "/v1/diagnostics",
        Some(w.tray()),
        Some(json!({"extra": 1})),
    )
    .await;
    assert!(status.is_client_error());
}

#[tokio::test]
async fn diagnostics_keep_only_the_last_lines() {
    let w = World::new().await;
    let lines: Vec<String> = (0..700).map(|i| format!("line {i}")).collect();
    let mut body = facts(&lines);
    body["logs"]["tray"] = json!(["x".repeat(5000)]);
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        "/v1/diagnostics",
        Some(w.tray()),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let server = res["diagnostics"]["logs"]["server"].as_array().unwrap();
    assert_eq!(server.len(), super::MAX_LOG_LINES);
    assert_eq!(server[0], "line 200");
    assert_eq!(server[499], "line 699");
    let tray = res["diagnostics"]["logs"]["tray"][0].as_str().unwrap();
    assert!(tray.chars().count() <= super::MAX_LINE_CHARS + 2);
}

// --- The redaction pass, rule by rule -----------------------------------------

fn r(s: &str) -> String {
    Redactor::new().text(s)
}

#[test]
fn redacts_known_values_in_any_case() {
    let mut red = Redactor::new();
    red.know("Ender Three", Kind::Printer);
    red.know("ab", Kind::Phone); // too short: ordinary text would match
    red.know("Maria", Kind::User);
    assert_eq!(
        red.text("ENDER THREE by maria, about"),
        "<printer> by <user>, about"
    );
}

#[test]
fn redacts_windows_user_paths() {
    assert_eq!(
        r(r"C:\Users\bob\AppData\Local\Refab Data\refab.db"),
        r"%LOCALAPPDATA%\Refab Data\refab.db"
    );
    assert_eq!(
        r(r"c:\users\bob\appdata\roaming\Claude"),
        r"%APPDATA%\Claude"
    );
    assert_eq!(
        r(r"C:\\Users\\bob\\AppData\\Local\\x"),
        r"%LOCALAPPDATA%\\x"
    );
    assert_eq!(r("C:/Users/bob/Documents/a"), "%USERPROFILE%/Documents/a");
    assert_eq!(
        r(r"C:\Users\bob\AppData\LocalLow\x"),
        r"%USERPROFILE%\AppData\LocalLow\x"
    );
    assert_eq!(r(r"at C:\Users\bob"), "at %USERPROFILE%");
    assert_eq!(r("the users said"), "the users said");
}

#[test]
fn redacts_tokens_and_keys() {
    assert_eq!(
        r(&format!("cred rft.{}", "a1".repeat(32))),
        "cred <redacted>"
    );
    assert_eq!(
        r(&format!("t=rfa.agt_01J.{} ok", "b2".repeat(32))),
        "t=<redacted> ok"
    );
    assert_eq!(
        r("qr refab://pair?v=1&a=192.168.1.2:47101&c=abc done"),
        "qr <redacted> done"
    );
    assert_eq!(r("key sk-ant-api03-XYZ_12345678"), "key <redacted>");
    assert_eq!(r("key sk-short"), "key sk-short");
    assert_eq!(r("task-sk-1234567890"), "task-sk-1234567890");
    assert_eq!(r("X-Api-Key: ABCDEF12"), "X-Api-Key: <redacted>");
    assert_eq!(r("access_code=1234 next"), "access_code=<redacted> next");
    assert_eq!(r(r#"{"api_key":"abc"}"#), r#"{"api_key":"<redacted>"}"#);
    assert_eq!(r(&format!("hash {}", "0f".repeat(16))), "hash <redacted>");
    // An ID (prefix and 26 characters) is kept: it names nothing.
    assert_eq!(
        r("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W"),
        "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W"
    );
    assert_eq!(
        r("refab_bridge_core::window::desk"),
        "refab_bridge_core::window::desk"
    );
}

#[test]
fn redacts_emails() {
    assert_eq!(r("mail a.b+c@mail.example.org now"), "mail <email> now");
    assert_eq!(r("user@host"), "user@host");
    assert_eq!(r("@ alone"), "@ alone");
}

#[test]
fn redacts_ip_addresses_but_loopback_and_versions() {
    assert_eq!(r("at 192.168.1.20:7125"), "at <ip>:7125");
    assert_eq!(
        r("10.1.2.3, 172.16.0.1 and 169.254.0.9"),
        "<ip>, <ip> and <ip>"
    );
    assert_eq!(
        r("cgnat 100.64.1.1 public 203.0.113.9"),
        "cgnat <ip> public <ip>"
    );
    assert_eq!(r("127.0.0.1:47100 0.0.0.0"), "127.0.0.1:47100 0.0.0.0");
    assert_eq!(
        r("Marlin 2.0.8.2 and v10.0.0.1"),
        "Marlin 2.0.8.2 and v10.0.0.1"
    );
    assert_eq!(r("[fd00::1]:7125"), "[<ip>]:7125");
    assert_eq!(r("fe80::1%eth0 up"), "<ip> up");
    assert_eq!(r("2001:db8::1, ::1"), "<ip>, ::1");
    assert_eq!(r("at 10:15:00.123Z"), "at 10:15:00.123Z");
    assert_eq!(r("cafe:babe"), "cafe:babe");
}

#[test]
fn redacts_file_names_and_local_hosts() {
    assert_eq!(r("printing benchy.gcode now"), "printing <file> now");
    assert_eq!(r("photo IMG_1.JPG, part.3mf"), "photo <file>, <file>");
    assert_eq!(r("tray.log rotated"), "tray.log rotated");
    assert_eq!(r("e.g. this"), "e.g. this");
    assert_eq!(r("found voron.local"), "found <host>.local");
    assert_eq!(r("%LOCALAPPDATA%"), "%LOCALAPPDATA%");
}

#[test]
fn redaction_is_idempotent() {
    let mut red = Redactor::new();
    red.know("Ender Three", Kind::Printer);
    let once = red.text(r"Ender Three at 192.168.1.2 C:\Users\bob\AppData\Local\x a@b.co rft.abc benchy.stl v.local");
    assert_eq!(red.text(&once), once);
}

#[test]
fn personal_fields_are_removed() {
    for k in [
        "name",
        "identity.name",
        "identity.notes",
        "camera.url",
        "connection.host",
        "bridge.job_cache.path",
        "discovery_key",
        "access_code",
        "api_key",
        "token",
        "device_name",
        "auto_approve.bed_clear_ack",
    ] {
        assert!(personal_field(k), "{k}");
    }
    for k in [
        "driver",
        "kind",
        "state",
        "safety.max_nozzle_c",
        "capabilities.firmware",
        "approval_mode",
        "provider",
    ] {
        assert!(!personal_field(k), "{k}");
    }
    let mut v = json!({"a": {"identity.name": "x", "safety.max_nozzle_c": 245, "list": [{"host": "h"}], "url": null}});
    remove_personal_fields(&mut v);
    assert_eq!(
        v,
        json!({"a": {"identity.name": "<removed>", "safety.max_nozzle_c": 245, "list": [{"host": "<removed>"}], "url": null}})
    );
}
