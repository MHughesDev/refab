//! Envelope and message tests: proptest round trips for every message type,
//! and, per message family, unknown fields ignored and missing required
//! fields refused.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt::Debug;

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::ack::{Ack, CommandResult};
use crate::commands::*;
use crate::envelope::*;
use crate::events::*;
use crate::ids::{MessageId, PrinterId};
use crate::time::Timestamp;
use crate::token::ApprovalToken;

// ---------------------------------------------------------------- round trips

/// serde JSON round trip is identity, on the value and on the text.
fn roundtrip<T>(value: &T) -> Result<(), TestCaseError>
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let text = serde_json::to_string(value).map_err(|e| TestCaseError::fail(e.to_string()))?;
    let back: T =
        serde_json::from_str(&text).map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
    prop_assert_eq!(&back, value);
    prop_assert_eq!(serde_json::to_string(&back).unwrap(), text);
    Ok(())
}

fn runner() -> TestRunner {
    TestRunner::new(Config {
        cases: 64,
        failure_persistence: None,
        ..Config::default()
    })
}

fn printer_for(scope: Scope) -> BoxedStrategy<Option<PrinterId>> {
    match scope {
        Scope::Printer => any::<PrinterId>().prop_map(Some).boxed(),
        Scope::Device => Just(None).boxed(),
        Scope::Either => proptest::option::of(any::<PrinterId>()).boxed(),
    }
}

macro_rules! strategies {
    ($body:ident: $($variant:ident($payload:ty)),* $(,)?) => {
        vec![$(any::<$payload>().prop_map($body::$variant).boxed()),*]
    };
}

fn bridge_bodies() -> Vec<BoxedStrategy<BridgeBody>> {
    strategies!(BridgeBody:
        Hello(Hello), Ping(Ping), StateSnapshot(StateSnapshot), PrinterState(PrinterStateChanged),
        PrinterTelemetry(Telemetry), PrinterDiscovered(PrinterDiscovered),
        PrinterLocalSettings(LocalSettings), PrinterCapabilities(Box<CapabilitiesReport>),
        JobProgress(JobProgress), JobFinished(JobFinished),
        JobFailed(JobFailed), CameraSnapshot(CameraSnapshot), Ack(Ack), Result(CommandResult),
        Log(Log), PrinterQueryAnswer(QueryAnswer),
    )
}

fn command_bodies() -> Vec<BoxedStrategy<CommandBody>> {
    strategies!(CommandBody:
        PrinterAdd(PrinterAdd), PrinterUpdate(PrinterUpdate), PrinterRemove(Empty),
        JobPrepare(JobPrepare), JobStart(JobStart), JobPause(JobRef), JobResume(JobResume),
        JobCancel(JobRef), PrinterEmergencyStop(Empty), PrinterSetTemperature(SetTemperature),
        PrinterHome(Home), PrinterMove(Move), PrinterGcode(RawGcode), PrinterQuery(PrinterQuery),
        CameraRequestSnapshot(CameraRequestSnapshot), CameraStreamStart(CameraStreamStart),
        ConfigSync(ConfigSync), DiscoveryScan(Empty), DiscoveryProbe(DiscoveryProbe),
        BridgeUpdateAvailable(UpdateAvailable),
    )
}

#[test]
fn envelope_roundtrip_bridge_messages() {
    let seen = RefCell::new(BTreeSet::new());
    for body in bridge_bodies() {
        let strategy =
            (any::<MessageId>(), any::<Timestamp>(), body).prop_flat_map(|(id, ts, body)| {
                printer_for(body.scope())
                    .prop_map(move |p| BridgeMessage::new(id.clone(), ts, p, body.clone()).unwrap())
            });
        runner()
            .run(&strategy, |msg| {
                seen.borrow_mut().insert(msg.body().type_name());
                roundtrip(&msg)
            })
            .unwrap();
    }
    let expected: BTreeSet<_> = BridgeBody::TYPES.iter().copied().collect();
    assert_eq!(
        seen.into_inner(),
        expected,
        "every bridge message type is generated"
    );
}

#[test]
fn envelope_roundtrip_commands() {
    let seen = RefCell::new(BTreeSet::new());
    for body in command_bodies() {
        let strategy = (
            any::<MessageId>(),
            any::<Timestamp>(),
            any::<Timestamp>(),
            body,
        )
            .prop_flat_map(|(id, ts, exp, body)| {
                printer_for(body.scope())
                    .prop_map(move |p| Command::new(id.clone(), ts, exp, p, body.clone()).unwrap())
            });
        runner()
            .run(&strategy, |cmd| {
                seen.borrow_mut().insert(cmd.body().type_name());
                roundtrip(&cmd)?;
                roundtrip(&HubMessage::Command(Box::new(cmd)))
            })
            .unwrap();
    }
    let expected: BTreeSet<_> = CommandBody::TYPES.iter().copied().collect();
    assert_eq!(
        seen.into_inner(),
        expected,
        "every command type is generated"
    );
}

proptest! {
    #![proptest_config(Config { cases: 64, failure_persistence: None, ..Config::default() })]

    #[test]
    fn envelope_roundtrip_pong(msg in any::<PongMessage>()) {
        roundtrip(&msg)?;
        roundtrip(&HubMessage::Pong(msg))?;
    }

    #[test]
    fn envelope_roundtrip_any_message(b in any::<BridgeMessage>(), c in any::<Command>()) {
        roundtrip(&b)?;
        roundtrip(&c)?;
    }

    #[test]
    fn envelope_roundtrip_approval_token(token in any::<ApprovalToken>()) {
        roundtrip(&token)?;
    }
}

// ---------------------------------------------------- samples per family

const U: &str = "01JD7X8K3M5N6P7Q8R9S0T1V2W";

fn id(prefix: &str) -> String {
    format!("{prefix}_{U}")
}

fn sha() -> String {
    "ab".repeat(32)
}

fn token_json() -> Value {
    json!({
        "claims": {
            "token_id": id("tok"), "account_id": id("acc"), "device_id": id("dev"),
            "printer_id": id("prn"), "job_id": id("job"), "gcode_sha256": sha(),
            "approval": {"kind": "human", "by_user": id("usr"), "at": "2026-12-02T15:30:00Z"},
            "bed_clear": {"kind": "confirmed", "by_user": id("usr"), "at": "2026-12-02T15:30:30Z"},
            "issued_at": "2026-12-02T15:31:00Z", "expires_at": "2026-12-02T15:41:00Z"
        },
        "kid": "test-only-key",
        "sig": "00".repeat(64)
    })
}

const TOKEN_REQUIRED: &[&str] = &[
    "token.claims",
    "token.kid",
    "token.sig",
    "token.claims.token_id",
    "token.claims.account_id",
    "token.claims.device_id",
    "token.claims.printer_id",
    "token.claims.job_id",
    "token.claims.gcode_sha256",
    "token.claims.approval",
    "token.claims.approval.kind",
    "token.claims.approval.by_user",
    "token.claims.approval.at",
    "token.claims.bed_clear.kind",
    "token.claims.bed_clear.by_user",
    "token.claims.bed_clear.at",
    "token.claims.issued_at",
    "token.claims.expires_at",
];

/// Direction of a sample.
#[derive(Clone, Copy, PartialEq)]
enum Dir {
    B2C,
    C2B,
}

/// One sample message: family, direction, type, payload, required payload paths.
struct Sample {
    family: &'static str,
    dir: Dir,
    ty: &'static str,
    payload: Value,
    required: Vec<&'static str>,
}

fn s(
    family: &'static str,
    dir: Dir,
    ty: &'static str,
    payload: Value,
    required: &[&'static str],
) -> Sample {
    Sample {
        family,
        dir,
        ty,
        payload,
        required: required.to_vec(),
    }
}

/// A `printer.capabilities` payload: a BLTouch Ender 3 on Marlin 2.x.
fn capabilities_sample() -> Value {
    json!({
        "firmware": "Marlin 2.0.8.2", "firmware_version": "2.0.8.2", "machine_type": "Ender-3",
        "build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
        "sd_upload": false, "auto_temp_report": true, "filament_sensor": false, "abl": true,
        "camera": false, "material_slots": 1, "leveling": "mesh", "mesh_saved": true,
        "heated_bed": true,
        "probe_offset_mm": {"x": -44.0, "y": -6.0, "z": -2.05},
        "max_feedrate_mm_s": {"x": 500.0, "y": 500.0, "z": 5.0, "e": 25.0},
        "max_accel_mm_s2": {"x": 500.0, "y": 500.0, "z": 100.0, "e": 5000.0}
    })
}

/// `printer.capabilities` (ADR-0033) survives JSON both ways, on a full
/// report and on one with only the fields every printer reports; a field
/// that was not reported stays absent rather than becoming a default.
#[test]
fn capabilities_report_round_trips() {
    let full: CapabilitiesReport = serde_json::from_value(capabilities_sample()).unwrap();
    assert_eq!(full.leveling, Some(DetectedLeveling::Mesh));
    assert_eq!(
        full.probe_offset_mm,
        Some(ProbeOffset {
            x: Some(-44.0),
            y: Some(-6.0),
            z: -2.05
        })
    );
    assert_eq!(serde_json::to_value(&full).unwrap(), capabilities_sample());
    roundtrip(&full).unwrap();

    let bare = json!({
        "firmware": "Marlin 1.1.6", "sd_upload": false, "auto_temp_report": true,
        "filament_sensor": false, "abl": false, "camera": false, "material_slots": 1
    });
    let report: CapabilitiesReport = serde_json::from_value(bare.clone()).unwrap();
    assert_eq!(report.build_volume_mm, None);
    assert_eq!(report.max_nozzle_c, None);
    assert_eq!(report.leveling, None);
    assert_eq!(serde_json::to_value(&report).unwrap(), bare);

    let printer = PrinterId::parse(&id("prn")).unwrap();
    let msg = BridgeMessage::new(
        MessageId::parse(&id("evt")).unwrap(),
        Timestamp::from_unix_seconds(1_796_292_000).unwrap(),
        Some(printer),
        BridgeBody::PrinterCapabilities(Box::new(full)),
    )
    .unwrap();
    roundtrip(&msg).unwrap();
    let text = serde_json::to_value(&msg).unwrap();
    assert_eq!(text["type"], "printer.capabilities");
    // Printer-scoped: without a printer it does not parse.
    let mut unscoped = text.clone();
    unscoped.as_object_mut().unwrap().remove("printer_id");
    assert!(serde_json::from_value::<BridgeMessage>(unscoped).is_err());

    proptest!(|(r in any::<CapabilitiesReport>())| { roundtrip(&r)?; });
}

fn samples() -> Vec<Sample> {
    use Dir::*;
    let usb = json!({"kind": "usb", "port": "COM3", "baud": 115200});
    let mut job_start_required = vec!["job_id", "token"];
    job_start_required.extend_from_slice(TOKEN_REQUIRED);
    let telemetry = json!({
        "temps": [{"heater": "nozzle", "actual_c": 204.5, "target_c": 205.0},
                  {"heater": "bed", "index": 1, "actual_c": 60.0}],
        "progress_pct": 42.5, "layer": 12, "eta_s": 3600, "job_id": id("job")
    });
    vec![
        // Lifecycle.
        s(
            "lifecycle",
            B2C,
            "hello",
            json!({"bridge_version": "0.1.0", "os": "Windows 11 23H2", "capabilities": ["usb", "camera"]}),
            &["bridge_version", "os", "capabilities"],
        ),
        s("lifecycle", B2C, "ping", json!({}), &[]),
        s(
            "lifecycle",
            B2C,
            "state.snapshot",
            json!({"printers": [{
                "printer_id": id("prn"), "state": {"kind": "paused", "reason": "runout"},
                "local_settings": {"allow_auto_approve": false}, "job_id": id("job"),
                "telemetry": telemetry.clone()
            }]}),
            &[
                "printers",
                "printers.0.printer_id",
                "printers.0.state",
                "printers.0.state.kind",
                "printers.0.state.reason",
                "printers.0.local_settings",
                "printers.0.local_settings.allow_auto_approve",
            ],
        ),
        s(
            "lifecycle",
            C2B,
            "pong",
            json!({"server_time": "2026-12-02T15:31:00Z", "ping_id": id("evt")}),
            &["server_time", "ping_id"],
        ),
        // Printer events.
        s(
            "printer_events",
            B2C,
            "printer.state",
            json!({"state": {"kind": "error", "code": "E1", "message": "thermal runaway"}, "job_id": id("job")}),
            &["state", "state.kind", "state.code", "state.message"],
        ),
        s(
            "printer_events",
            B2C,
            "printer.capabilities",
            capabilities_sample(),
            &[
                "firmware",
                "sd_upload",
                "auto_temp_report",
                "filament_sensor",
                "abl",
                "camera",
                "material_slots",
                "probe_offset_mm.z",
                "max_feedrate_mm_s.x",
                "max_feedrate_mm_s.y",
                "max_feedrate_mm_s.z",
                "max_accel_mm_s2.x",
                "max_accel_mm_s2.y",
                "max_accel_mm_s2.z",
                "build_volume_mm.x",
                "build_volume_mm.y",
                "build_volume_mm.z",
            ],
        ),
        s(
            "printer_events",
            B2C,
            "printer.telemetry",
            telemetry,
            &["temps", "temps.0.heater", "temps.0.actual_c"],
        ),
        s(
            "printer_events",
            B2C,
            "printer.discovered",
            json!({"discovery_key": "net:octoprint:192.168.1.60:80", "transport": "network",
                 "driver": "octoprint", "name": "Ender-3", "model": "Ender-3 V2",
                 "address": "192.168.1.60:80", "source": "typed", "needs_key": true,
                 "checked": true, "command_id": id("cmd")}),
            &["discovery_key", "transport"],
        ),
        s(
            "printer_events",
            B2C,
            "printer.query_answer",
            json!({"command_id": id("cmd"), "query": "endstops",
                 "data": {"endstops": {"x_min": "open", "z_min": "triggered"}},
                 "lines": ["Reporting endstop status", "x_min: open", "z_min: TRIGGERED"]}),
            &["command_id", "query", "data", "lines"],
        ),
        s(
            "printer_events",
            B2C,
            "printer.local_settings",
            json!({"allow_auto_approve": true}),
            &["allow_auto_approve"],
        ),
        // Job events.
        s(
            "job_events",
            B2C,
            "job.progress",
            json!({"job_id": id("job"), "progress_pct": 50.0, "layer": 3, "eta_s": 60}),
            &["job_id", "progress_pct"],
        ),
        s(
            "job_events",
            B2C,
            "job.finished",
            json!({"job_id": id("job")}),
            &["job_id"],
        ),
        s(
            "job_events",
            B2C,
            "job.failed",
            json!({"job_id": id("job"), "code": "runout", "message": "filament ran out"}),
            &["job_id", "code", "message"],
        ),
        // Responses.
        s(
            "responses",
            B2C,
            "ack",
            json!({"command_id": id("cmd"), "status": "rejected", "reason": "clock_skew", "detail": "offset 45 s"}),
            &["command_id", "status", "reason"],
        ),
        s(
            "responses",
            B2C,
            "result",
            json!({"command_id": id("cmd"), "status": "error", "code": "hash_mismatch", "message": "sha256 differs"}),
            &["command_id", "status", "code", "message"],
        ),
        s(
            "responses",
            B2C,
            "log",
            json!({"level": "warn", "message": "USB selective suspend is on", "target": "keep_awake"}),
            &["level", "message"],
        ),
        // Camera.
        s(
            "camera",
            B2C,
            "camera.snapshot",
            json!({"command_id": id("cmd"), "taken_at": "2026-12-02T15:31:00Z", "size_bytes": 81234, "sha256": sha()}),
            &["command_id", "taken_at", "size_bytes", "sha256"],
        ),
        s(
            "camera",
            C2B,
            "camera.request_snapshot",
            json!({"upload_url": "https://r2.example/put?sig=x"}),
            &["upload_url"],
        ),
        s(
            "camera",
            C2B,
            "camera.stream_start",
            json!({"ingest_url": "https://stream.example/ingest?sig=x", "max_duration_s": 300}),
            &["ingest_url", "max_duration_s"],
        ),
        // Printer configuration.
        s(
            "printer_config",
            C2B,
            "printer.add",
            json!({"name": "Ender-3", "driver": "marlin_usb", "connection": usb.clone(),
                 "access_code": "12345678", "discovery_key": "usb:1a86:7523:A1"}),
            &[
                "name",
                "driver",
                "connection",
                "connection.kind",
                "connection.port",
            ],
        ),
        s(
            "printer_config",
            C2B,
            "printer.update",
            json!({"name": "Ender-3 left",
                 "connection": {"kind": "network", "host": "192.168.1.20", "port": 7125, "tls": true},
                 "access_code": "NEW-KEY"}),
            &["connection.kind", "connection.host"],
        ),
        s("printer_config", C2B, "printer.remove", json!({}), &[]),
        // Job commands.
        s(
            "job_commands",
            C2B,
            "job.prepare",
            json!({"job_id": id("job"), "gcode_url": "https://r2.example/get?sig=x",
                 "gcode_sha256": sha(), "size_bytes": 1048576}),
            &["job_id", "gcode_url", "gcode_sha256", "size_bytes"],
        ),
        s(
            "job_commands",
            C2B,
            "job.start",
            json!({"job_id": id("job"), "token": token_json()}),
            &job_start_required,
        ),
        s(
            "job_commands",
            C2B,
            "job.pause",
            json!({"job_id": id("job")}),
            &["job_id"],
        ),
        s(
            "job_commands",
            C2B,
            "job.resume",
            json!({"job_id": id("job"), "token": token_json()}),
            &["job_id", "token.claims", "token.kid", "token.sig"],
        ),
        s(
            "job_commands",
            C2B,
            "job.cancel",
            json!({"job_id": id("job")}),
            &["job_id"],
        ),
        // Manual control.
        s(
            "manual_control",
            C2B,
            "printer.emergency_stop",
            json!({}),
            &[],
        ),
        s(
            "manual_control",
            C2B,
            "printer.set_temperature",
            json!({"heater": "nozzle", "index": 1, "target_c": 210.0}),
            &["heater", "target_c"],
        ),
        s(
            "manual_control",
            C2B,
            "printer.home",
            json!({"axes": ["x", "y"]}),
            &["axes"],
        ),
        s(
            "manual_control",
            C2B,
            "printer.move",
            json!({"x_mm": 10.0, "y_mm": -5.5, "z_mm": 0.2, "feedrate_mm_min": 3000.0}),
            &[],
        ),
        s(
            "manual_control",
            C2B,
            "printer.gcode",
            json!({"line": "M105"}),
            &["line"],
        ),
        s(
            "manual_control",
            C2B,
            "printer.query",
            json!({"query": "bed_mesh"}),
            &["query"],
        ),
        // Device commands.
        s(
            "device_commands",
            C2B,
            "config.sync",
            json!({"config_version": 3, "bridge": {"keep_awake": "during_usb_prints"},
                 "printers": [{"printer_id": id("prn"), "settings": {"approval_mode": "always_ask"}}]}),
            &[
                "config_version",
                "bridge",
                "printers",
                "printers.0.printer_id",
                "printers.0.settings",
            ],
        ),
        s("device_commands", C2B, "discovery.scan", json!({}), &[]),
        s(
            "device_commands",
            C2B,
            "discovery.probe",
            json!({"host": "192.168.1.50", "port": 7125, "tls": true, "driver": "moonraker"}),
            &["host"],
        ),
        s(
            "device_commands",
            C2B,
            "bridge.update_available",
            json!({"version": "0.2.0", "channel": "stable", "notes_url": "https://refab.ai/notes"}),
            &["version", "channel"],
        ),
    ]
}

/// The full message for a sample, with the envelope its type needs.
fn envelope(sample: &Sample) -> Value {
    let mut msg = json!({
        "v": 0, "type": sample.ty, "ts": "2026-12-02T15:31:00Z", "payload": sample.payload,
    });
    let printer_scoped;
    match sample.dir {
        Dir::B2C => {
            msg["id"] = json!(id("evt"));
            let probe = BridgeMessage::new(
                MessageId::parse(&id("evt")).unwrap(),
                Timestamp::MIN,
                None,
                serde_json::from_value(json!({"type": sample.ty, "payload": sample.payload}))
                    .unwrap(),
            );
            printer_scoped = matches!(probe, Err(EnvelopeError::MissingPrinterId(_)));
        }
        Dir::C2B if sample.ty == "pong" => {
            msg["id"] = json!(id("hub"));
            printer_scoped = false;
        }
        Dir::C2B => {
            msg["id"] = json!(id("cmd"));
            msg["expires_at"] = json!("2026-12-02T15:32:00Z");
            let body: CommandBody =
                serde_json::from_value(json!({"type": sample.ty, "payload": sample.payload}))
                    .unwrap();
            printer_scoped = body.scope() == Scope::Printer;
        }
    }
    if printer_scoped {
        msg["printer_id"] = json!(id("prn"));
    }
    msg
}

/// Parse with the top-level type for the sample's direction; return it as JSON.
fn parse(dir: Dir, msg: &Value) -> Result<Value, String> {
    match dir {
        Dir::B2C => serde_json::from_value::<BridgeMessage>(msg.clone())
            .map(|m| serde_json::to_value(m).unwrap()),
        Dir::C2B => serde_json::from_value::<HubMessage>(msg.clone())
            .map(|m| serde_json::to_value(m).unwrap()),
    }
    .map_err(|e| e.to_string())
}

/// Add an unknown field to every object, except inside opaque maps (settings,
/// a query answer's `data`).
fn inject_unknown(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if key != "settings" && key != "bridge" && key != "data" {
                    inject_unknown(child);
                }
            }
            map.insert(
                "zz_unknown_field".into(),
                json!({"added_in": "a later minor version"}),
            );
        }
        Value::Array(items) => items.iter_mut().for_each(inject_unknown),
        _ => {}
    }
}

/// Remove the value at a dotted path (array indices allowed).
fn remove_path(value: &mut Value, path: &str) -> bool {
    let (parent, last) = match path.rsplit_once('.') {
        Some((parent, last)) => (Some(parent), last),
        None => (None, path),
    };
    let mut node = value;
    if let Some(parent) = parent {
        for part in parent.split('.') {
            node = match part.parse::<usize>() {
                Ok(i) => &mut node[i],
                Err(_) => &mut node[part],
            };
        }
    }
    node.as_object_mut().and_then(|m| m.remove(last)).is_some()
}

fn family(name: &str) -> Vec<Sample> {
    let all: Vec<Sample> = samples().into_iter().filter(|s| s.family == name).collect();
    assert!(!all.is_empty(), "no samples for {name}");
    all
}

fn check_unknown_fields_ignored(name: &str) {
    for sample in family(name) {
        let msg = envelope(&sample);
        let expected = parse(sample.dir, &msg).unwrap_or_else(|e| panic!("{}: {e}", sample.ty));
        let mut noisy = msg.clone();
        inject_unknown(&mut noisy);
        let got = parse(sample.dir, &noisy).unwrap_or_else(|e| panic!("{}: {e}", sample.ty));
        assert_eq!(got, expected, "{}", sample.ty);
    }
}

fn check_missing_required_fails(name: &str) {
    for sample in family(name) {
        let msg = envelope(&sample);
        parse(sample.dir, &msg).unwrap_or_else(|e| panic!("{}: {e}", sample.ty));

        let mut envelope_required = vec!["v", "type", "id", "ts", "payload"];
        if msg.get("expires_at").is_some() {
            envelope_required.push("expires_at");
        }
        if msg.get("printer_id").is_some() {
            envelope_required.push("printer_id");
        }
        let payload_required = sample.required.iter().map(|p| format!("payload.{p}"));
        for path in envelope_required
            .into_iter()
            .map(str::to_owned)
            .chain(payload_required)
        {
            let mut broken = msg.clone();
            assert!(
                remove_path(&mut broken, &path),
                "{}: no field {path}",
                sample.ty
            );
            assert!(
                parse(sample.dir, &broken).is_err(),
                "{}: parsed without {path}",
                sample.ty
            );
        }

        // Every other payload field is optional.
        let optional: Vec<String> = sample
            .payload
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| !sample.required.contains(&k.as_str()))
            .cloned()
            .collect();
        for key in optional {
            let mut lighter = msg.clone();
            remove_path(&mut lighter, &format!("payload.{key}"));
            assert!(
                parse(sample.dir, &lighter).is_ok(),
                "{}: {key} should be optional",
                sample.ty
            );
        }
    }
}

macro_rules! family_tests {
    ($($family:ident),* $(,)?) => {
        mod unknown_fields_are_ignored {
            $( #[test] fn $family() { super::check_unknown_fields_ignored(stringify!($family)); } )*
        }
        mod missing_required_field_fails {
            $( #[test] fn $family() { super::check_missing_required_fails(stringify!($family)); } )*
        }
        #[test]
        fn samples_cover_every_type_once() {
            let families = [$(stringify!($family)),*];
            let mut types: Vec<&str> = samples().iter().map(|s| s.ty).collect();
            assert!(samples().iter().all(|s| families.contains(&s.family)));
            types.sort_unstable();
            let mut expected: Vec<&str> =
                BridgeBody::TYPES.iter().chain(CommandBody::TYPES).copied().collect();
            expected.push("pong");
            expected.sort_unstable();
            assert_eq!(types, expected);
        }
    };
}

family_tests!(
    lifecycle,
    printer_events,
    job_events,
    responses,
    camera,
    printer_config,
    job_commands,
    manual_control,
    device_commands,
);

// ------------------------------------------------------------ envelope rules

#[test]
fn wrong_version_fails() {
    let sample = &family("job_commands")[2];
    let mut msg = envelope(sample);
    msg["v"] = json!(1);
    assert!(
        parse(Dir::C2B, &msg)
            .unwrap_err()
            .contains("unsupported protocol version")
    );
}

#[test]
fn unknown_type_fails() {
    let mut msg = envelope(&family("job_commands")[2]);
    msg["type"] = json!("job.teleport");
    assert!(parse(Dir::C2B, &msg).is_err());
    assert_eq!(peek_message_id(&msg).unwrap().as_str(), id("cmd"));
}

#[test]
fn printer_scope_is_enforced() {
    // A printer-scoped command without printer_id.
    let mut msg = envelope(&family("job_commands")[2]);
    msg.as_object_mut().unwrap().remove("printer_id");
    assert!(
        parse(Dir::C2B, &msg)
            .unwrap_err()
            .contains("needs printer_id")
    );
    // A device-scoped command with one.
    let mut msg = envelope(&family("device_commands")[1]);
    msg["printer_id"] = json!(id("prn"));
    assert!(
        parse(Dir::C2B, &msg)
            .unwrap_err()
            .contains("must not carry printer_id")
    );
    // `ack` may carry one or not.
    let mut msg = envelope(&family("responses")[0]);
    assert!(parse(Dir::B2C, &msg).is_ok());
    msg["printer_id"] = json!(id("prn"));
    assert!(parse(Dir::B2C, &msg).is_ok());
}

#[test]
fn command_lifetime_bound() {
    assert_eq!(MAX_COMMAND_LIFETIME, std::time::Duration::from_secs(600));
    assert_eq!(DEFAULT_COMMAND_LIFETIME, std::time::Duration::from_secs(60));

    let ts: Timestamp = "2026-12-02T15:31:00Z".parse().unwrap();
    let cmd = |lifetime: i64| {
        Command::new(
            MessageId::parse(&id("cmd")).unwrap(),
            ts,
            ts.checked_add_seconds(lifetime).unwrap(),
            None,
            CommandBody::DiscoveryScan(Empty {}),
        )
        .unwrap()
    };
    let secs = std::time::Duration::from_secs;
    assert_eq!(cmd(60).lifetime(), Lifetime::Valid(secs(60)));
    assert_eq!(cmd(600).lifetime(), Lifetime::Valid(secs(600)));
    assert_eq!(cmd(601).lifetime(), Lifetime::TooLong(secs(601)));
    assert_eq!(cmd(0).lifetime(), Lifetime::NotPositive);
    assert_eq!(cmd(-5).lifetime(), Lifetime::NotPositive);
    assert_eq!(cmd(601).lifetime_secs(), 601);

    // Expiry: now ≥ expires_at, or born expired.
    let c = cmd(60);
    assert!(!c.is_expired_at(ts));
    assert!(!c.is_expired_at(ts.checked_add_seconds(59).unwrap()));
    assert!(c.is_expired_at(ts.checked_add_seconds(60).unwrap()));
    assert!(cmd(0).is_expired_at(ts.checked_add_seconds(-10).unwrap()));

    // The default constructor uses the default lifetime.
    let d = Command::with_default_lifetime(
        MessageId::parse(&id("cmd")).unwrap(),
        ts,
        None,
        CommandBody::DiscoveryScan(Empty {}),
    )
    .unwrap();
    assert_eq!(d.lifetime(), Lifetime::Valid(DEFAULT_COMMAND_LIFETIME));

    // A long lifetime still parses, so the bridge can ack it lifetime_too_long.
    let mut msg = envelope(&family("device_commands")[1]);
    msg["expires_at"] = json!("2026-12-02T16:31:00Z");
    let HubMessage::Command(parsed) = serde_json::from_value(msg).unwrap() else {
        panic!("not a command")
    };
    assert_eq!(parsed.lifetime(), Lifetime::TooLong(secs(3600)));
}

#[test]
fn emergency_stop_payload_is_empty_object() {
    let cmd = Command::with_default_lifetime(
        MessageId::parse(&id("cmd")).unwrap(),
        "2026-12-02T15:31:00Z".parse().unwrap(),
        Some(PrinterId::parse(&id("prn")).unwrap()),
        CommandBody::PrinterEmergencyStop(Empty {}),
    )
    .unwrap();
    let value = serde_json::to_value(&cmd).unwrap();
    assert_eq!(value["type"], "printer.emergency_stop");
    assert_eq!(value["payload"], json!({}));
    assert_eq!(value["v"], 0);
}

#[test]
fn fault_pauses() {
    assert!(!PauseReason::Command.is_fault());
    for r in [
        PauseReason::Runout,
        PauseReason::Thermal,
        PauseReason::Error,
        PauseReason::FailedPrint,
        PauseReason::Interrupted,
        PauseReason::Panel,
    ] {
        assert!(r.is_fault(), "{r:?}");
    }
}
