//! Network printers on the server (printers-api spec, "Network printers
//! (M2)"; safety-policy spec, the M2 network rows): the address rules, the
//! probe, adding with a key, the key route, the identity hold, a person's
//! address change and the caps rule. Fake bridges speak `refab-protocol`
//! over an in-memory socket (the discovery tests' harness); keys are made
//! up per test and nothing secret is committed.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use refab_config::GrantScope;
use refab_protocol::commands::Connection;
use refab_protocol::events::{DiscoverySource, PrinterDiscovered, TransportKind};
use refab_protocol::{
    AckStatus, BridgeBody, Command, CommandBody, CommandResult, DriverName, Outcome, PrinterId,
};
use serde_json::{Value, json};

use super::discovery::tests::{Bridge, S};
use super::network::{self, check_address};
use crate::listen::testing::call;

const KEY: &str = "v0ron-api-k3y-0451";
const VORON: &str = "net:moonraker:5a1e";

fn found(
    driver: &str,
    key: &str,
    host: &str,
    port: u16,
    source: DiscoverySource,
    needs_key: bool,
    checked: bool,
) -> PrinterDiscovered {
    PrinterDiscovered {
        discovery_key: key.into(),
        transport: TransportKind::Network,
        driver: DriverName::parse(driver).ok(),
        name: Some("voron".into()),
        model: None,
        address: Some(network::address(host, port)),
        source: Some(source),
        needs_key: Some(needs_key),
        checked: Some(checked),
        printer_board: None,
        command_id: None,
    }
}

fn voron(host: &str) -> PrinterDiscovered {
    found(
        "moonraker",
        VORON,
        host,
        7125,
        DiscoverySource::Typed,
        true,
        true,
    )
}

/// Answer the next `discovery.probe` with `report` (if any) and `outcome`.
async fn answer_probe(
    b: &mut Bridge,
    report: Option<PrinterDiscovered>,
    outcome: Outcome,
) -> Command {
    let c = b.command_of("discovery.probe").await;
    b.ack(&c, AckStatus::Accepted).await;
    if let Some(mut d) = report {
        d.command_id = Some(c.id().clone());
        b.send(BridgeBody::PrinterDiscovered(d)).await;
    }
    b.send(BridgeBody::Result(CommandResult {
        command_id: c.id().clone(),
        outcome,
    }))
    .await;
    c
}

/// Answer the next command of `kind` with `outcome`.
async fn answer(b: &mut Bridge, kind: &str, outcome: Outcome) -> Command {
    let c = b.command_of(kind).await;
    b.ack(&c, AckStatus::Accepted).await;
    b.send(BridgeBody::Result(CommandResult {
        command_id: c.id().clone(),
        outcome,
    }))
    .await;
    c
}

fn failed(code: &str) -> Outcome {
    Outcome::Error {
        code: code.into(),
        message: "refused".into(),
    }
}

impl S {
    fn spawn_phone(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> tokio::task::JoinHandle<(StatusCode, Value)> {
        let lan = self.lan.clone();
        let phone = self.phone.clone();
        let path = path.to_owned();
        tokio::spawn(async move { call(&lan, method, &path, Some(&phone), Some(body)).await })
    }

    /// Probe `host` from the phone; the bridge answers with `report`.
    async fn probe(&self, b: &mut Bridge, host: &str, report: PrinterDiscovered) -> Value {
        let pending = self.spawn_phone(
            Method::POST,
            "/v1/printers/probe",
            json!({"device_id": b.device_id, "host": host}),
        );
        answer_probe(b, Some(report), Outcome::Ok).await;
        let (status, res) = pending.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{res}");
        res
    }

    fn add_body(&self, b: &Bridge, driver: &str, host: &str, key: Option<&str>, dk: &str) -> Value {
        json!({
            "device_id": b.device_id,
            "name": "Voron",
            "driver": driver,
            "connection": {"kind": "network", "host": host},
            "access_code": key,
            "discovery_key": dk,
        })
    }

    /// Probe and add a Moonraker at `host` with the key; the bridge's check
    /// passes.
    async fn add_voron(&self, b: &mut Bridge, host: &str) -> PrinterId {
        self.probe(b, host, voron(host)).await;
        let pending = self.spawn_phone(
            Method::POST,
            "/v1/printers",
            self.add_body(b, "moonraker", host, Some(KEY), VORON),
        );
        let c = answer(b, "printer.add", Outcome::Ok).await;
        let CommandBody::PrinterAdd(add) = c.body() else {
            panic!()
        };
        assert_eq!(
            add.access_code.as_ref().unwrap().expose(),
            KEY,
            "relayed once"
        );
        let (status, res) = pending.await.unwrap();
        assert_eq!(status, StatusCode::CREATED, "{res}");
        assert_eq!(res["access_code_relayed"], true);
        PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap()
    }

    async fn printer_json(&self, p: &PrinterId) -> Value {
        let (status, res) = self
            .phone(Method::GET, &format!("/v1/printers/{p}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        res["printer"].clone()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        let (n,): (i64,) = sqlx::query_as(sql)
            .fetch_one(self.w.app.db.pool())
            .await
            .unwrap();
        n
    }

    /// Every text value in every table, for "nowhere in the database".
    async fn database_text(&self) -> String {
        let pool = self.w.app.db.pool();
        let tables: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM sqlite_master WHERE type = 'table'")
                .fetch_all(pool)
                .await
                .unwrap();
        let mut out = String::new();
        for (table,) in tables {
            let cols: Vec<(String,)> = sqlx::query_as("SELECT name FROM pragma_table_info(?)")
                .bind(&table)
                .fetch_all(pool)
                .await
                .unwrap();
            for (col,) in cols {
                let sql = format!("SELECT CAST(\"{col}\" AS TEXT) FROM \"{table}\"");
                let rows: Vec<(Option<String>,)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .fetch_all(pool)
                    .await
                    .unwrap();
                for (v,) in rows.into_iter() {
                    out.push_str(&v.unwrap_or_default());
                    out.push('\n');
                }
            }
        }
        out
    }
}

// ------------------------------------------------------------------ tests

#[test]
fn network_address_rules() {
    network::set_own_listeners(vec![
        "127.0.0.1:47100".parse().unwrap(),
        "192.168.1.20:47101".parse().unwrap(),
    ]);
    let reason = |host: &str, port: Option<u16>| {
        check_address(host, port, false, "moonraker")
            .err()
            .and_then(|e| e.reason().map(str::to_owned))
    };
    for host in [
        "8.8.8.8",
        "127.0.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "224.0.0.251",
        "0.0.0.0",
        "255.255.255.255",
        "::ffff:8.8.8.8",
        "fe80::1",
        "::1",
        "2001:db8::1",
    ] {
        assert_eq!(
            reason(host, None).as_deref(),
            Some("address_not_allowed"),
            "{host}"
        );
    }
    for host in [
        "http://192.168.1.50",
        "192.168.1.50/printer",
        "user@voron.local",
        "192.168.1.50:7125",
        "voron..local",
        "",
        "[fd12::50]",
    ] {
        assert_eq!(
            reason(host, None).as_deref(),
            Some("not_an_address"),
            "{host:?}"
        );
    }
    assert_eq!(
        reason("192.168.1.50", Some(0)).as_deref(),
        Some("not_an_address")
    );
    assert_eq!(
        reason("192.168.1.20", Some(47101)).as_deref(),
        Some("own_address")
    );
    assert_eq!(
        reason("::ffff:192.168.1.20", Some(47101)).as_deref(),
        Some("own_address")
    );
    for (host, port) in [
        ("192.168.1.50", None),
        ("10.0.0.9", Some(80)),
        ("172.16.4.4", None),
        ("fd12::50", None),
        ("::ffff:192.168.1.50", None),
        ("voron.local", None),
        ("octopi", Some(5000)),
        // Refab's own address on another port is somebody else's.
        ("192.168.1.20", Some(7125)),
    ] {
        assert_eq!(reason(host, port), None, "{host}");
    }
    network::set_own_listeners(Vec::new());
}

#[tokio::test]
async fn network_address_rules_refuse_at_save_and_send_nothing() {
    let s = S::new().await;
    let mut b = s.bridge_with("Workshop PC", &["usb", "network"]).await;
    for (path, body) in [
        (
            "/v1/printers/probe",
            json!({"device_id": b.device_id, "host": "8.8.8.8"}),
        ),
        (
            "/v1/printers",
            s.add_body(&b, "moonraker", "169.254.169.254", None, VORON),
        ),
    ] {
        let (status, res) = s.phone(Method::POST, path, Some(body)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
        assert_eq!(res["error"]["code"], "invalid_value");
        assert_eq!(res["error"]["detail"]["reason"], "address_not_allowed");
    }
    // Nothing reached the bridge: the next command it sees is a later scan.
    let pending = s.scan_from_phone();
    b.answer_scan(&[]).await;
    pending.await.unwrap();
}

#[tokio::test]
async fn probe_route_is_human_only() {
    let s = S::new().await;
    let mut b = s.bridge("Workshop PC").await;
    let (_, token) =
        s.w.grant(json!(["view", "design", "prepare", "print", "control"]))
            .await;
    let body = json!({"device_id": b.device_id, "host": "192.168.1.50"});
    let (status, res) = call(
        &s.loopback,
        Method::POST,
        "/v1/printers/probe",
        Some(&token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "human_only");
    // Nothing was sent: the next command is the person's probe.
    let pending = s.spawn_phone(Method::POST, "/v1/printers/probe", body);
    let c = answer_probe(&mut b, Some(voron("192.168.1.50")), Outcome::Ok).await;
    let CommandBody::DiscoveryProbe(p) = c.body() else {
        panic!()
    };
    assert_eq!(p.host, "192.168.1.50");
    assert!(c.printer_id().is_none() && c.expires_at() > c.ts());
    let (status, res) = pending.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["found"]["source"], "typed");
    assert_eq!(res["found"]["checked"], true);
    assert_eq!(res["found"]["needs_key"], true);
    let log = s.activity("printer.probe").await;
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].2["address"], "192.168.1.50:7125");

    // A failed probe: 422 probe_failed with the bridge's reason.
    let pending = s.spawn_phone(
        Method::POST,
        "/v1/printers/probe",
        json!({"device_id": b.device_id, "host": "192.168.1.60"}),
    );
    answer_probe(&mut b, None, failed("not_a_printer")).await;
    let (status, res) = pending.await.unwrap();
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
    assert_eq!(res["error"]["code"], "probe_failed");
    assert_eq!(res["error"]["detail"]["reason"], "not_a_printer");
}

#[test]
fn no_tool_takes_an_address_or_a_key() {
    fn names(schema: &Value, out: &mut Vec<String>) {
        match schema {
            Value::Object(map) => {
                if let Some(Value::Object(props)) = map.get("properties") {
                    out.extend(props.keys().cloned());
                }
                map.values().for_each(|v| names(v, out));
            }
            Value::Array(items) => items.iter().for_each(|v| names(v, out)),
            _ => {}
        }
    }
    let forbidden = [
        "host",
        "address",
        "port",
        "tls",
        "connection",
        "url",
        "access_code",
        "api_key",
        "key",
        "secret",
        "token",
        "password",
    ];
    for tool in crate::tools::registry() {
        let mut fields = Vec::new();
        names(&tool.input_schema, &mut fields);
        for f in &fields {
            assert!(
                !forbidden.contains(&f.as_str()),
                "{} takes {f}: no tool takes an address or a key",
                tool.name
            );
        }
    }
}

#[tokio::test]
async fn network_add_needs_a_recent_probe() {
    let s = S::new().await;
    let mut b = s.bridge("Workshop PC").await;
    let device = b.device_id.clone();
    let add = |host: &str, dk: &str| {
        json!({
            "device_id": device,
            "name": "Voron",
            "driver": "moonraker",
            "connection": {"kind": "network", "host": host},
            "access_code": KEY,
            "discovery_key": dk,
        })
    };
    let needs_probe = |status: StatusCode, res: &Value| {
        assert_eq!(status, StatusCode::CONFLICT, "{res}");
        assert_eq!(res["error"]["code"], "probe_needed");
    };
    // Never probed.
    let (status, res) = s
        .phone(
            Method::POST,
            "/v1/printers",
            Some(add("192.168.1.50", VORON)),
        )
        .await;
    needs_probe(status, &res);
    // Probed, unchecked (it did not answer in time).
    let mut unchecked = voron("192.168.1.50");
    unchecked.checked = Some(false);
    s.probe(&mut b, "192.168.1.50", unchecked).await;
    let (status, res) = s
        .phone(
            Method::POST,
            "/v1/printers",
            Some(add("192.168.1.50", VORON)),
        )
        .await;
    needs_probe(status, &res);
    // Probed and checked, but at another address than the one added.
    s.probe(&mut b, "192.168.1.50", voron("192.168.1.50")).await;
    let (status, res) = s
        .phone(
            Method::POST,
            "/v1/printers",
            Some(add("192.168.1.51", VORON)),
        )
        .await;
    needs_probe(status, &res);
    // Too old: more than 10 minutes.
    network::backdate(&b.device_id, VORON, Duration::from_secs(601));
    let (status, res) = s
        .phone(
            Method::POST,
            "/v1/printers",
            Some(add("192.168.1.50", VORON)),
        )
        .await;
    needs_probe(status, &res);
    assert_eq!(s.count("SELECT COUNT(*) FROM printers").await, 0);
    // A fresh probe: the add goes to the bridge.
    s.add_voron(&mut b, "192.168.1.50").await;
}

#[tokio::test]
async fn network_add_stores_nothing_when_check_fails() {
    let s = S::new().await;
    let mut b = s.bridge("Workshop PC").await;
    s.probe(&mut b, "192.168.1.50", voron("192.168.1.50")).await;
    for reason in [
        "key_required",
        "key_refused",
        "unreachable",
        "timeout",
        "address_not_allowed",
        "different_printer",
    ] {
        let pending = s.spawn_phone(
            Method::POST,
            "/v1/printers",
            s.add_body(&b, "moonraker", "192.168.1.50", Some(KEY), VORON),
        );
        answer(&mut b, "printer.add", failed(reason)).await;
        let (status, res) = pending.await.unwrap();
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
        assert_eq!(res["error"]["code"], "printer_check_failed");
        assert_eq!(res["error"]["detail"]["reason"], reason);
        assert!(!res.to_string().contains(KEY));
        assert_eq!(
            s.count("SELECT COUNT(*) FROM printers").await,
            0,
            "{reason}"
        );
        assert_eq!(
            s.count("SELECT COUNT(*) FROM settings_layers WHERE scope = 'printer'")
                .await,
            0
        );
    }
    let failed = s.activity("printer.add_failed").await;
    assert_eq!(failed.len(), 6);
    assert_eq!(failed[0].2["reason"], "key_required");
    assert!(!failed.iter().any(|f| f.2.to_string().contains(KEY)));
}

#[tokio::test]
async fn access_code_never_stored_logged_or_returned() {
    let logs = crate::auth::test_logs::capture();
    let s = S::new().await;
    let mut b = s.bridge("Workshop PC").await;
    let printer = s.add_voron(&mut b, "192.168.1.50").await;

    // Replaced from the phone: relayed once inside printer.update.
    const NEW_KEY: &str = "n3w-v0ron-k3y-7781";
    let pending = s.spawn_phone(
        Method::PUT,
        &format!("/v1/printers/{printer}/access-code"),
        json!({"value": NEW_KEY}),
    );
    let c = answer(&mut b, "printer.update", Outcome::Ok).await;
    let CommandBody::PrinterUpdate(u) = c.body() else {
        panic!()
    };
    assert_eq!(u.access_code.as_ref().unwrap().expose(), NEW_KEY);
    assert!(u.connection.is_none() && u.name.is_none());
    let (status, res) = pending.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res, json!({"relayed": true, "check": "ok"}));

    // Refused by the printer: check "refused".
    const BAD_KEY: &str = "b4d-v0ron-k3y-2209";
    let pending = s.spawn_phone(
        Method::PUT,
        &format!("/v1/printers/{printer}/access-code"),
        json!({"value": BAD_KEY}),
    );
    answer(&mut b, "printer.update", failed("key_refused")).await;
    let (_, res) = pending.await.unwrap();
    assert_eq!(res["check"], "refused");

    // Refused requests: an agent, a bad value, an unknown field.
    const AGENT_KEY: &str = "ag3nt-tr1es-k3y-1234";
    let (_, token) = s.w.grant(json!(["view", "prepare", "control"])).await;
    let (status, res) = call(
        &s.loopback,
        Method::PUT,
        &format!("/v1/printers/{printer}/access-code"),
        Some(&token),
        Some(json!({"value": AGENT_KEY})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!res.to_string().contains(AGENT_KEY));
    const SPACED: &str = "has spaces k3y 5555";
    for body in [
        json!({"value": SPACED}),
        json!({"value": AGENT_KEY, "extra": true}),
    ] {
        let (status, res) = s
            .phone(
                Method::PUT,
                &format!("/v1/printers/{printer}/access-code"),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
        assert!(!res.to_string().contains(SPACED) && !res.to_string().contains(AGENT_KEY));
    }

    // No key in any answer, the database, the activity log or a file.
    let printer_json = s.printer_json(&printer).await;
    let (_, list) = s.phone(Method::GET, "/v1/printers", None).await;
    let (_, activity) = s.phone(Method::GET, "/v1/activity", None).await;
    let db = s.database_text().await;
    for key in [KEY, NEW_KEY, BAD_KEY, AGENT_KEY, SPACED] {
        for (what, text) in [
            ("printer", printer_json.to_string()),
            ("list", list.to_string()),
            ("activity", activity.to_string()),
            ("database", db.clone()),
        ] {
            assert!(!text.contains(key), "{key} in the {what}");
        }
        assert!(!s.w.on_disk(key), "{key} on disk");
    }
    logs.assert_none(&[KEY, NEW_KEY, BAD_KEY, AGENT_KEY, SPACED]);
    let set = s.activity("printer.access_code_set").await;
    assert_eq!(set.len(), 2);
    assert_eq!(set[0].2, json!({"check": "ok"}));
}

#[tokio::test]
async fn access_code_route_is_human_only() {
    let s = S::new().await;
    let mut b = s.bridge("Workshop PC").await;
    let printer = s.add_voron(&mut b, "192.168.1.50").await;
    let (_, token) =
        s.w.grant(json!(["view", "design", "prepare", "print", "control"]))
            .await;
    for (method, path, body) in [
        (
            Method::PUT,
            format!("/v1/printers/{printer}/access-code"),
            json!({"value": "x"}),
        ),
        (
            Method::POST,
            format!("/v1/printers/{printer}/connection"),
            json!({"host": "192.168.1.51"}),
        ),
        (
            Method::POST,
            format!("/v1/printers/{printer}/identity/confirm"),
            json!({}),
        ),
    ] {
        let (status, res) = call(&s.loopback, method, &path, Some(&token), Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {res}");
        assert_eq!(res["error"]["code"], "human_only");
    }
    // Nothing was sent: the next command the bridge sees is a scan.
    let pending = s.scan_from_phone();
    b.answer_scan(&[]).await;
    pending.await.unwrap();
}

#[tokio::test]
async fn agent_adds_only_checked_keyless_network_entry() {
    let s = S::new().await;
    let mut b = s.bridge("Workshop PC").await;
    let agent = S::agent(vec![GrantScope::View, GrantScope::Prepare]);
    let entries = [
        found(
            "moonraker",
            "net:moonraker:aa",
            "192.168.1.50",
            7125,
            DiscoverySource::Mdns,
            false,
            true,
        ),
        found(
            "moonraker",
            "net:moonraker:bb",
            "192.168.1.51",
            7125,
            DiscoverySource::Mdns,
            true,
            true,
        ),
        found(
            "moonraker",
            "net:moonraker:cc",
            "192.168.1.52",
            7125,
            DiscoverySource::Mdns,
            false,
            false,
        ),
        found(
            "octoprint",
            "net:octoprint:192.168.1.53:80",
            "192.168.1.53",
            80,
            DiscoverySource::Typed,
            false,
            true,
        ),
    ];
    for refused in [
        "net:moonraker:bb",
        "net:moonraker:cc",
        "net:octoprint:192.168.1.53:80",
    ] {
        let app = s.w.app.clone();
        let agent = agent.clone();
        let req = super::discovery::AddFound {
            device_id: b.device_id.clone(),
            discovery_key: refused.into(),
            name: "Voron".into(),
        };
        let pending = tokio::spawn(async move {
            super::discovery::add_found_within(&app, &agent, req, Duration::from_secs(3)).await
        });
        b.answer_scan(&entries).await;
        let err = pending.await.unwrap().unwrap_err();
        assert_eq!(err.code(), "bad_request", "{refused}: {err}");
        assert!(err.to_string().contains("from Printers in the Refab app"));
    }
    // The checked, keyless mDNS entry: added as a person's would be, with
    // the connection from the entry and no key.
    let app = s.w.app.clone();
    let req = super::discovery::AddFound {
        device_id: b.device_id.clone(),
        discovery_key: "net:moonraker:aa".into(),
        name: "Voron".into(),
    };
    let ag = agent.clone();
    let pending = tokio::spawn(async move {
        super::discovery::add_found_within(&app, &ag, req, Duration::from_secs(3)).await
    });
    b.answer_scan(&entries).await;
    let c = answer(&mut b, "printer.add", Outcome::Ok).await;
    let CommandBody::PrinterAdd(add) = c.body() else {
        panic!()
    };
    assert!(add.access_code.is_none());
    assert_eq!(
        add.connection,
        Connection::Network {
            host: "192.168.1.50".into(),
            port: Some(7125),
            tls: false
        }
    );
    let added = pending.await.unwrap().unwrap();
    assert!(!added.access_code_relayed);
    let log = s.activity("printer.added").await;
    assert_eq!(log.last().unwrap().0, "agent");
}

#[tokio::test]
async fn octoprint_changed_reports_hold_printer_for_identity_check() {
    let s = S::new().await;
    let mut b = s.bridge("Workshop PC").await;
    let dk = "net:octoprint:192.168.1.53:80";
    let entry = found(
        "octoprint",
        dk,
        "192.168.1.53",
        80,
        DiscoverySource::Typed,
        true,
        true,
    );
    s.probe(&mut b, "192.168.1.53", entry).await;
    let pending = s.spawn_phone(
        Method::POST,
        "/v1/printers",
        s.add_body(&b, "octoprint", "192.168.1.53", Some(KEY), dk),
    );
    answer(&mut b, "printer.add", Outcome::Ok).await;
    let (status, res) = pending.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let printer = PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap();
    assert_eq!(res["printer"]["identity_check"], false);

    let report = |firmware: &str, volume: f64| {
        serde_json::from_value::<refab_protocol::events::CapabilitiesReport>(json!({
            "firmware": firmware,
            "firmware_version": "1.9.3",
            "machine_type": "Prusa MK3S",
            "build_volume_mm": {"x": volume, "y": 210.0, "z": 210.0},
            "sd_upload": true,
            "auto_temp_report": true,
            "filament_sensor": false,
            "abl": true,
            "camera": false,
            "material_slots": 1,
        }))
        .unwrap()
    };
    let held = async |s: &S| s.printer_json(&printer).await["identity_check"] == true;
    // The first report is the baseline; a version change is not a new machine.
    b.send_for(
        Some(&printer),
        BridgeBody::PrinterCapabilities(Box::new(report("Prusa-Firmware", 250.0))),
    )
    .await;
    let mut again = report("Prusa-Firmware", 250.0);
    again.firmware_version = Some("1.9.4".into());
    b.send_for(
        Some(&printer),
        BridgeBody::PrinterCapabilities(Box::new(again)),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!held(&s).await);
    // Another firmware and build volume at the same address: held.
    b.send_for(
        Some(&printer),
        BridgeBody::PrinterCapabilities(Box::new(report("Marlin", 220.0))),
    )
    .await;
    for _ in 0..300 {
        if held(&s).await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(held(&s).await, "held for an identity check");
    let log = s.activity("printer.identity_changed").await;
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, "system");

    // Heat and move refused with identity_check, by the service...
    for (path, body) in [
        (
            format!("/v1/printers/{printer}/temperature"),
            json!({"heater": "nozzle", "target_c": 200}),
        ),
        (
            format!("/v1/printers/{printer}/home"),
            json!({"axes": ["x"]}),
        ),
        (format!("/v1/printers/{printer}/move"), json!({"z_mm": 5})),
        (
            format!("/v1/printers/{printer}/query"),
            json!({"query": "position"}),
        ),
    ] {
        let (status, res) = s.phone(Method::POST, &path, Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
        assert_eq!(res["error"]["code"], "identity_check");
    }
    // ...and start, resume, raw G-code and moves by the hub, whoever asks.
    let gcode = CommandBody::PrinterGcode(refab_protocol::commands::RawGcode {
        line: serde_json::from_value(json!("G28")).unwrap(),
    });
    let err = s
        .hub
        .dispatch(&b.device_id, Some(&printer), gcode, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("identity_check"), "{err}");

    // The person's "It's the same printer" lifts it.
    let (status, res) = s
        .phone(
            Method::POST,
            &format!("/v1/printers/{printer}/identity/confirm"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["printer"]["identity_check"], false);
    assert!(!held(&s).await);
}

#[tokio::test]
async fn address_change_is_a_persons_tap() {
    let s = S::new().await;
    let mut b = s.bridge_with("Workshop PC", &["usb", "network"]).await;
    let printer = s.add_voron(&mut b, "192.168.1.50").await;

    // DHCP moved it: a scan finds its identity at another address.
    let mut moved = voron("192.168.1.77");
    moved.source = Some(DiscoverySource::Mdns);
    let pending = s.scan_from_phone();
    b.answer_scan(std::slice::from_ref(&moved)).await;
    let (status, res) = pending.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["found"][0]["added_printer_id"], json!(printer));
    let p = s.printer_json(&printer).await;
    assert_eq!(p["address_changed_to"], "192.168.1.77:7125");
    // Nothing else changed: the stored connection, and nothing was sent.
    assert_eq!(p["connection"]["host"], "192.168.1.50");
    assert!(s.activity("printer.connection_changed").await.is_empty());

    // The person's tap; the bridge finds another printer there: nothing changes.
    let path = format!("/v1/printers/{printer}/connection");
    let pending = s.spawn_phone(Method::POST, &path, json!({"host": "192.168.1.77"}));
    answer(&mut b, "printer.update", failed("different_printer")).await;
    let (status, res) = pending.await.unwrap();
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
    assert_eq!(res["error"]["detail"]["reason"], "different_printer");
    assert_eq!(
        s.printer_json(&printer).await["connection"]["host"],
        "192.168.1.50"
    );

    // Again; the same printer: the new address is stored, the offer gone.
    let pending = s.spawn_phone(Method::POST, &path, json!({"host": "192.168.1.77"}));
    let c = answer(&mut b, "printer.update", Outcome::Ok).await;
    let CommandBody::PrinterUpdate(u) = c.body() else {
        panic!()
    };
    assert!(u.access_code.is_none());
    let (status, res) = pending.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["printer"]["connection"]["host"], "192.168.1.77");
    assert_eq!(res["printer"]["address_changed_to"], Value::Null);
    let log = s.activity("printer.connection_changed").await;
    assert_eq!(log.last().unwrap().2["to"], "192.168.1.77:7125");

    // A public address is refused before anything is sent.
    let (status, res) = s
        .phone(Method::POST, &path, Some(json!({"host": "8.8.8.8"})))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
    assert_eq!(res["error"]["detail"]["reason"], "address_not_allowed");
}

#[test]
fn detected_max_only_lowers_a_cap() {
    let mut p = refab_config::ResolvedPrinter::default();
    // Klipper's max_temp alone: the cap stays unknown.
    p.capabilities.max_nozzle_c = Some(300);
    p.capabilities.max_bed_c = Some(130);
    assert_eq!(p.nozzle_cap_c(), None);
    assert_eq!(p.bed_cap_c(), None);
    // The person's value, lowered by a lower detected max.
    p.machine.max_nozzle_c = Some(260);
    p.machine.max_bed_c = Some(110);
    assert_eq!(p.nozzle_cap_c(), Some(260));
    assert_eq!(p.bed_cap_c(), Some(110));
    p.capabilities.max_nozzle_c = Some(250);
    assert_eq!(p.nozzle_cap_c(), Some(250));
    // A safety cap below both wins.
    p.safety.max_nozzle_c = Some(240);
    assert_eq!(p.nozzle_cap_c(), Some(240));
    // A detected max never raises it.
    p.capabilities.max_nozzle_c = Some(400);
    assert_eq!(p.nozzle_cap_c(), Some(240));
}
