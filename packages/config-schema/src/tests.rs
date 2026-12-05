//! Tests for the fields, owners, resolver and change rules. The names in
//! the M0-04 "Done when" list are the test names here.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use refab_protocol::commands::{ConfigSync, LOCAL_ONLY_FIELDS, Settings};
use refab_protocol::{
    AgentId, DEFAULT_COMMAND_LIFETIME, MAX_COMMAND_LIFETIME, PrinterId, Timestamp, UserId,
};
use serde_json::{Map, Value, json};

use crate::fields::{get_path, view_default};
use crate::layer::resolve_with;
use crate::sync::{config_sync, from_settings, to_settings};
use crate::*;

// ---------------------------------------------------------------- helpers

fn ulid(n: u8) -> String {
    format!("01JD7X8K3M5N6P7Q8R9S0T1V{n:02}")
}

fn user() -> UserId {
    UserId::parse(&format!("usr_{}", ulid(1))).unwrap()
}

fn other_user() -> UserId {
    UserId::parse(&format!("usr_{}", ulid(2))).unwrap()
}

fn agent() -> AgentId {
    AgentId::parse(&format!("agt_{}", ulid(3))).unwrap()
}

fn assistant() -> AgentId {
    AgentId::parse(&format!("agt_{}", ulid(4))).unwrap()
}

fn printer_id() -> PrinterId {
    PrinterId::parse(&format!("prn_{}", ulid(5))).unwrap()
}

fn other_printer() -> PrinterId {
    PrinterId::parse(&format!("prn_{}", ulid(6))).unwrap()
}

fn now() -> Timestamp {
    Timestamp::from_unix_seconds(1_800_000_000).unwrap()
}

fn as_user() -> Actor {
    Actor::User(user())
}

fn as_agent() -> Actor {
    Actor::Agent(agent())
}

/// Every non-user actor, the Assistant included.
fn non_user_actors() -> Vec<Actor> {
    vec![
        Actor::Agent(agent()),
        Actor::Agent(assistant()),
        Actor::Detection,
        Actor::System,
        Actor::LocalTray,
    ]
}

/// A full stack: install, location, bridge, printer, job (all empty).
fn stack() -> LayerStack {
    LayerStack::new(vec![
        Layer::new(Scope::Install),
        Layer::new(Scope::Location),
        Layer::new(Scope::Bridge),
        Layer::for_printer(printer_id()),
        Layer::new(Scope::Job),
    ])
    .unwrap()
}

fn apply(
    stack: &LayerStack,
    scope: Scope,
    actor: &Actor,
    writes: &[Write],
) -> Result<Applied, Refusal> {
    apply_change(stack, scope, actor, now(), writes)
}

/// Apply and store; panics on a refusal.
fn commit(stack: &LayerStack, scope: Scope, actor: &Actor, writes: &[Write]) -> LayerStack {
    let applied = apply(stack, scope, actor, writes).unwrap_or_else(|e| panic!("{e}"));
    stack.with_layer(applied.layer)
}

fn printer(stack: &LayerStack) -> ResolvedPrinter {
    stack
        .resolve()
        .printer()
        .unwrap_or_else(|e| panic!("{e:?}"))
}

fn ack() -> BedClearAck {
    BedClearAck {
        user: user(),
        printer: printer_id(),
        at: now(),
    }
}

fn enable_auto_approve(stack: &LayerStack) -> LayerStack {
    commit(
        stack,
        Scope::Printer,
        &as_user(),
        &[
            Write::set(APPROVAL_MODE_KEY, ApprovalMode::AutoApprove),
            Write::set(BED_CLEAR_ACK_KEY, ack()),
        ],
    )
}

fn assert_refused(r: Result<Applied, Refusal>, code: &str) -> Refusal {
    match r {
        Ok(a) => panic!("expected {code}, got {:?}", a.writes),
        Err(e) => {
            assert_eq!(e.code(), code, "{e}");
            e
        }
    }
}

/// A printer with known maxima: machine profile 260/100 °C, detected 300/110 °C.
fn printer_with_maxima() -> LayerStack {
    let s = commit(
        &stack(),
        Scope::Printer,
        &as_user(),
        &[
            Write::set("machine.max_nozzle_c", 260),
            Write::set("machine.max_bed_c", 100),
        ],
    );
    commit(
        &s,
        Scope::Printer,
        &Actor::Detection,
        &[
            Write::set("capabilities.max_nozzle_c", 300),
            Write::set("capabilities.max_bed_c", 110),
        ],
    )
}

// ---------------------------------------------------------------- registry

/// Defaults copied from docs/specs/configuration.md (with the v0 types it
/// pins). The table names every field, so a new field needs a row here.
#[test]
fn defaults_match_spec() {
    let spec: &[(&str, Value)] = &[
        // Install
        ("units", json!("mm")),
        ("time_zone", json!(null)), // the server sets the PC's zone at first start
        ("default_material", json!("PLA")),
        ("default_quality", json!("standard")),
        ("default_approval_mode", json!("always_ask")),
        (
            "notifications.windows",
            json!(["done", "failed", "needs_attention", "approval"]),
        ),
        ("retention.photos_days", json!(90)),
        ("retention.gcode_days", json!(90)),
        // Location
        ("location.name", json!(null)),
        ("location.icon", json!(null)),
        ("quiet_hours", json!(null)),
        // Bridge
        ("bridge.name", json!(null)), // PC name
        ("bridge.start_with_windows", json!(true)),
        ("bridge.keep_awake", json!("during_usb_prints")),
        ("bridge.discovery.enabled", json!(true)),
        ("bridge.discovery.networks", json!([])), // local network
        ("bridge.job_cache.path", json!(null)),
        ("bridge.job_cache.max_size_gb", json!(5)),
        ("bridge.update_channel", json!("stable")),
        ("bridge.auto_update", json!(true)),
        ("bridge.on_server_disconnect", json!("continue")),
        ("bridge.diagnostics", json!("normal")),
        ("bridge.version", json!(null)),
        ("bridge.os", json!(null)),
        ("bridge.connectivity", json!(null)),
        // Printer: identity
        ("identity.name", json!(null)),
        ("identity.photo", json!(null)),
        ("identity.location", json!(null)),
        ("identity.notes", json!(null)),
        ("identity.make", json!(null)),
        ("identity.model", json!(null)),
        ("identity.tags", json!([])),
        ("identity.enabled", json!(true)),
        // Printer: connection
        ("connection.kind", json!(null)),
        ("connection.serial_port", json!(null)),
        ("connection.baud", json!(null)),
        ("connection.driver", json!(null)),
        ("connection.host", json!(null)),
        ("connection.port", json!(null)),
        ("connection.tls", json!(false)),
        ("connection.send_mode", json!("stream")),
        // Printer: capabilities
        ("capabilities.firmware", json!(null)),
        ("capabilities.build_volume_mm", json!(null)),
        ("capabilities.max_nozzle_c", json!(null)),
        ("capabilities.max_bed_c", json!(null)),
        ("capabilities.sd_upload", json!(false)),
        ("capabilities.auto_temp_report", json!(false)),
        ("capabilities.filament_sensor", json!(false)),
        ("capabilities.abl", json!(false)),
        ("capabilities.camera", json!(false)),
        ("capabilities.material_slots", json!(1)),
        ("capabilities.firmware_version", json!(null)),
        ("capabilities.machine_type", json!(null)),
        ("capabilities.leveling", json!(null)),
        ("capabilities.mesh_saved", json!(null)),
        ("capabilities.heated_bed", json!(null)),
        ("capabilities.probe_offset_mm", json!(null)),
        ("capabilities.max_feedrate_mm_s", json!(null)),
        ("capabilities.max_accel_mm_s2", json!(null)),
        // Printer: machine profile (pre-filled from the template)
        ("machine.build_volume_mm", json!(null)),
        ("machine.nozzle_diameter_mm", json!(null)),
        ("machine.nozzle_material", json!(null)),
        ("machine.extruder", json!(null)),
        ("machine.hotend", json!(null)),
        ("machine.max_nozzle_c", json!(null)),
        ("machine.max_bed_c", json!(null)),
        ("machine.start_gcode", json!(null)),
        ("machine.end_gcode", json!(null)),
        ("machine.leveling", json!(null)),
        ("machine.probe", json!(null)),
        ("machine.mesh_saved", json!(null)),
        ("machine.bed_surface", json!(null)),
        ("machine.max_speed_mm_s", json!(null)),
        ("machine.max_accel_mm_s2", json!(null)),
        ("machine.heated_bed", json!(null)),
        ("machine.catalog_profile", json!(null)),
        ("materials_loaded", json!([])),
        // Printer: calibration
        ("calibration.fit_clearances_mm", json!({})),
        ("calibration.hole_compensation_mm", json!({})),
        (
            "calibration.agent_range_mm",
            json!({"min_mm": 0.0, "max_mm": 1.0}),
        ), // 0–1 mm
        ("calibration.flow_pct", json!(null)),
        ("calibration.e_steps", json!(null)),
        ("calibration.shrinkage_pct", json!(null)),
        ("calibration.lessons", json!([])),
        // Printer: safety (user only)
        ("safety.max_nozzle_c", json!(null)), // printer max
        ("safety.max_bed_c", json!(null)),    // printer max
        ("safety.require_bed_clear", json!(true)),
        (
            "safety.allowed_remote_actions",
            json!(["start", "resume", "heat", "move", "camera"]),
        ), // all except raw G-code
        ("safety.after_print.cool_down", json!(true)),
        ("safety.after_print.motors_off", json!(true)),
        ("safety.on_error", json!("pause_and_notify")),
        ("safety.max_job_duration_s", json!(8 * 3600)),
        ("safety.on_filament_runout", json!("pause_and_notify")),
        ("safety.raw_gcode_allowed", json!(false)),
        ("safety.allowed_macros", json!([])),
        ("command_expiry_s", json!(60)),
        // Printer: approval mode (user only)
        ("approval_mode", json!("always_ask")),
        ("auto_approve.allowed_agents", json!([])),
        ("auto_approve.materials", json!([])),
        ("auto_approve.max_nozzle_c", json!(null)),
        ("auto_approve.max_bed_c", json!(null)),
        ("auto_approve.max_duration_s", json!(null)),
        ("auto_approve.allowed_hours", json!(null)),
        ("auto_approve.max_jobs_per_day", json!(5)),
        ("auto_approve.bed_clear_ack", json!(null)),
        // Local, on the bridge
        ("allow_auto_approve", json!(false)),
        // Printer: camera, queue, maintenance
        ("camera.source", json!("none")),
        ("camera.url", json!(null)),
        ("camera.rotation", json!(0)),
        ("camera.flip", json!(false)),
        ("camera.snapshot_interval_s", json!(30)),
        ("camera.timelapse", json!(false)),
        ("queue.accept", json!("yes")),
        ("queue.auto_start_next", json!(false)),
        ("queue.schedule", json!(null)),
        ("maintenance.relevel_every_prints", json!(null)),
        ("maintenance.nozzle_hours_reminder", json!(null)),
        ("maintenance.prints_since_relevel", json!(0)),
        ("maintenance.nozzle_hours", json!(0)),
        // Job
        ("job.target", json!(null)),
        ("job.material", json!("PLA")),
        ("job.color", json!(null)),
        ("job.quality", json!("standard")),
        ("job.quantity", json!(1)),
        ("job.priority", json!("normal")),
        ("job.deadline", json!(null)),
        ("job.timelapse", json!(false)),
        ("job.notify", json!(true)),
    ];

    let table: BTreeSet<&str> = spec.iter().map(|(k, _)| *k).collect();
    let registry: BTreeSet<&str> = FIELDS.iter().map(|f| f.key).collect();
    assert_eq!(
        table, registry,
        "the table and the registry name the same fields"
    );

    for (key, expected) in spec {
        assert_eq!(field(key).unwrap().default_value(), expected, "{key}");
    }

    // The two the package names: approval mode always_ask, local opt-in off.
    assert_eq!(
        field("approval_mode").unwrap().default_value(),
        &json!("always_ask")
    );
    assert_eq!(
        field("allow_auto_approve").unwrap().default_value(),
        &json!(false)
    );
    assert!(!LocalPrinterSettings::default().allow_auto_approve);
    assert_eq!(
        ResolvedPrinter::default().command_lifetime(),
        DEFAULT_COMMAND_LIFETIME
    );

    // Resolving no layers gives exactly the defaults, and every view is valid.
    let empty = LayerStack::new(vec![]).unwrap().resolve();
    assert_eq!(empty.install().unwrap(), ResolvedInstall::default());
    assert_eq!(empty.location().unwrap(), ResolvedLocation::default());
    assert_eq!(empty.bridge().unwrap(), ResolvedBridge::default());
    assert_eq!(empty.printer().unwrap(), ResolvedPrinter::default());
    assert_eq!(empty.job().unwrap(), ResolvedJob::default());

    // The Assistant's grant (agent grants section): under the default
    // level, Full, every scope (ADR-0059).
    let g = AgentGrant::refab_assistant(assistant());
    assert_eq!(AgentAccess::default(), AgentAccess::Full);
    assert_eq!(
        serde_json::to_value(g.effective_scopes(AgentAccess::default())).unwrap(),
        json!(["view", "design", "prepare", "print", "control"])
    );
}

#[test]
fn registry_covers_every_view_field_once() {
    let mut keys = BTreeSet::new();
    for f in FIELDS {
        assert!(keys.insert(f.key), "{} twice", f.key);
        assert!(f.key.starts_with(f.view.prefix()), "{}", f.key);
        let _ = f.default_value(); // panics if the path is not in the view
        if let Some(parent) = f.inherits {
            assert!(
                field(parent).is_some(),
                "{} inherits unknown {parent}",
                f.key
            );
        }
        assert_eq!(f.scopes.is_empty(), f.owner == Owner::Local, "{}", f.key);
    }

    // Every leaf of every view's JSON is a registered field.
    fn walk(view: View, v: &Value, path: &str) {
        let key = format!("{}{path}", view.prefix());
        if field(&key).is_some_and(|f| f.view == view) {
            return;
        }
        let Value::Object(map) = v else {
            panic!("{key} in the {view:?} view is not a registered field");
        };
        for (k, child) in map {
            let p = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            walk(view, child, &p);
        }
    }
    for view in [
        View::Install,
        View::Location,
        View::Bridge,
        View::Printer,
        View::Job,
        View::Local,
    ] {
        walk(view, view_default(view), "");
    }
}

#[test]
fn local_fields_match_protocol() {
    let ours: BTreeSet<&str> = local_fields().collect();
    let protocol: BTreeSet<&str> = LOCAL_ONLY_FIELDS.iter().copied().collect();
    assert_eq!(ours, protocol);
}

// ---------------------------------------------------------------- owners

#[test]
fn approval_mode_and_limits_are_user_owned() {
    let keys = [
        "approval_mode",
        "auto_approve.allowed_agents",
        "auto_approve.materials",
        "auto_approve.max_nozzle_c",
        "auto_approve.max_bed_c",
        "auto_approve.max_duration_s",
        "auto_approve.allowed_hours",
        "auto_approve.max_jobs_per_day",
        "auto_approve.bed_clear_ack",
        "default_approval_mode",
    ];
    for key in keys {
        assert_eq!(field(key).unwrap().owner, Owner::User, "{key}");
    }
    // Every auto_approve.* field is listed.
    let all: BTreeSet<&str> = FIELDS
        .iter()
        .filter(|f| f.key.starts_with("auto_approve."))
        .map(|f| f.key)
        .collect();
    assert!(all.iter().all(|k| keys.contains(k)), "{all:?}");

    let s = printer_with_maxima();
    let attempts = [
        Write::set("approval_mode", ApprovalMode::AutoApprove),
        Write::set("auto_approve.allowed_agents", [agent()]),
        Write::set("auto_approve.materials", ["PETG"]),
        Write::set("auto_approve.max_nozzle_c", 240),
        Write::set("auto_approve.max_bed_c", 60),
        Write::set("auto_approve.max_duration_s", 3600),
        Write::set(
            "auto_approve.allowed_hours",
            json!({"start": "22:00", "end": "06:00"}),
        ),
        Write::set(BED_CLEAR_ACK_KEY, ack()),
    ];
    for w in &attempts {
        for actor in non_user_actors() {
            let e = apply(&s, Scope::Printer, &actor, std::slice::from_ref(w)).unwrap_err();
            assert_eq!(e.key, w.key);
            assert_eq!(e.code(), "settings_change_refused", "{e}");
        }
    }
    // The user may set the limits.
    let s = commit(&s, Scope::Printer, &as_user(), &attempts[1..7]);
    let p = printer(&s);
    assert_eq!(p.auto_approve.max_nozzle_c, Some(240));
    assert_eq!(p.auto_approve.allowed_agents, vec![agent()]);
    // An agent cannot turn auto-approve on for itself, even with a valid ack.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_agent(),
            &[
                Write::set(APPROVAL_MODE_KEY, ApprovalMode::AutoApprove),
                Write::set(BED_CLEAR_ACK_KEY, ack()),
            ],
        ),
        "settings_change_refused",
    );
    // A new printer never starts in auto_approve via the install default.
    assert_refused(
        apply(
            &stack(),
            Scope::Install,
            &as_user(),
            &[Write::set(
                "default_approval_mode",
                ApprovalMode::AutoApprove,
            )],
        ),
        "invalid_value",
    );
}

/// Table-driven over every user-owned field (all safety and permission
/// fields, the approval mode and its limits, and every agent grant field).
#[test]
fn agent_cannot_change_user_field() {
    let base = stack();
    let user_fields: Vec<&FieldSpec> = FIELDS.iter().filter(|f| f.owner == Owner::User).collect();
    // ADR-0037 moved a printer's set-up facts to `assistant`; the rest of
    // the user fields stay the person's alone.
    assert!(user_fields.len() > 60);
    for f in &user_fields {
        let scope = f.scopes[0];
        let w = Write::set(f.key, f.default_value().clone());
        for id in [agent(), assistant()] {
            let e = apply(
                &base,
                scope,
                &Actor::Agent(id.clone()),
                std::slice::from_ref(&w),
            )
            .unwrap_err();
            assert_eq!(e.code(), "settings_change_refused", "{}: {e}", f.key);
            assert_eq!(
                e.reason,
                RefusalReason::OwnerOnly {
                    owner: "user",
                    actor: "agent"
                },
                "{}",
                f.key
            );
            // Unsetting (reverting to the inherited value) is a change too.
            let e = apply(
                &base,
                scope,
                &Actor::Agent(id.clone()),
                &[Write::unset(f.key)],
            )
            .unwrap_err();
            assert_eq!(e.code(), "settings_change_refused", "{}", f.key);
        }
        // The same write by the user is accepted.
        apply(&base, scope, &as_user(), std::slice::from_ref(&w))
            .unwrap_or_else(|e| panic!("{}: {e}", f.key));
    }

    // Grants: no agent changes any field, not even the Assistant on its own grant.
    let grant = AgentGrant::refab_assistant(assistant());
    let values = [
        ("name", json!("Renamed")),
        ("revoked", json!(false)),
        ("suspended", json!(false)),
    ];
    assert_eq!(values.len(), GRANT_FIELDS.len());
    for (key, value) in values {
        for actor in non_user_actors() {
            let e = grant.change(key, value.clone(), &actor).unwrap_err();
            assert_eq!(e.code(), "settings_change_refused", "{key}");
        }
        grant
            .change(key, value, &as_user())
            .unwrap_or_else(|e| panic!("{key}: {e}"));
    }
}

/// Safety policy S10 cases, at the settings layer.
#[test]
fn agent_cannot_enable_auto_approve_raise_cap_or_add_allowed_agent() {
    let s = printer_with_maxima();
    for (actor, w) in [
        (
            Actor::Agent(assistant()),
            Write::set("approval_mode", ApprovalMode::AutoApprove),
        ),
        (
            Actor::Agent(agent()),
            Write::set("safety.max_nozzle_c", 300),
        ),
        (
            Actor::Agent(agent()),
            Write::set("auto_approve.allowed_agents", [agent()]),
        ),
        (
            Actor::Agent(agent()),
            Write::set("safety.raw_gcode_allowed", true),
        ),
        (
            Actor::Agent(agent()),
            Write::set("safety.allowed_macros", ["START_PRINT"]),
        ),
        (
            Actor::Agent(agent()),
            Write::set("safety.require_bed_clear", false),
        ),
    ] {
        assert_refused(
            apply(&s, Scope::Printer, &actor, &[w]),
            "settings_change_refused",
        );
    }
}

#[test]
fn detected_and_system_fields_refuse_user_and_agent() {
    let base = stack();
    let mut seen = (0, 0);
    for f in FIELDS {
        let (writer, other) = match f.owner {
            Owner::Detected => {
                seen.0 += 1;
                (Actor::Detection, Actor::System)
            }
            Owner::System => {
                seen.1 += 1;
                (Actor::System, Actor::Detection)
            }
            _ => continue,
        };
        let scope = f.scopes[0];
        let w = Write::set(f.key, f.default_value().clone());
        for actor in [
            as_user(),
            as_agent(),
            Actor::Agent(assistant()),
            other,
            Actor::LocalTray,
        ] {
            let e = apply(&base, scope, &actor, std::slice::from_ref(&w)).unwrap_err();
            assert!(
                matches!(e.reason, RefusalReason::OwnerOnly { .. }),
                "{}: {e}",
                f.key
            );
        }
        apply(&base, scope, &writer, &[w]).unwrap_or_else(|e| panic!("{}: {e}", f.key));
    }
    assert!(seen.0 >= 13 && seen.1 >= 3, "{seen:?}");
}

#[test]
fn local_fields_never_in_config_sync() {
    // No actor writes it in any server layer: not the user, an agent, the
    // system, detection, or even the tray (the tray writes the bridge's
    // local store, not a layer).
    let s = stack();
    for actor in [
        as_user(),
        as_agent(),
        Actor::Agent(assistant()),
        Actor::Detection,
        Actor::System,
        Actor::LocalTray,
    ] {
        for scope in Scope::ALL {
            let e =
                apply(&s, scope, &actor, &[Write::set("allow_auto_approve", true)]).unwrap_err();
            assert_eq!(e.reason, RefusalReason::LocalOnly);
            assert_eq!(e.code(), "settings_change_refused");
        }
    }
    // A stored layer holding it is refused.
    for scope in Scope::ALL {
        let mut map = Map::new();
        map.insert("allow_auto_approve".into(), json!(true));
        let e = Layer::from_map(scope, None, map).unwrap_err();
        assert_eq!(e.reason, RefusalReason::LocalOnly);
    }
    // The server's resolver never produces it.
    let s = enable_auto_approve(&printer_with_maxima());
    let resolved = s.resolve();
    assert!(resolved.get("allow_auto_approve").is_none());
    let sync = config_sync(
        1,
        &resolved.bridge().unwrap(),
        &[(printer_id(), printer(&s))],
    );
    let text = serde_json::to_string(&sync).unwrap();
    assert!(!text.contains("allow_auto_approve"), "{text}");
    assert!(text.contains("\"approval_mode\":\"auto_approve\""));

    // Injected into a sync, it is stripped on parse and never read.
    let mut value: Value = serde_json::from_str(&text).unwrap();
    value["printers"][0]["settings"]["allow_auto_approve"] = json!(true);
    value["bridge"]["allow_auto_approve"] = json!(true);
    let parsed: ConfigSync = serde_json::from_value(value).unwrap();
    let p: ResolvedPrinter = from_settings(&parsed.printers[0].settings).unwrap();
    assert!(
        !serde_json::to_string(&p)
            .unwrap()
            .contains("allow_auto_approve")
    );

    // Only the tray sets the local opt-in, and auto-approve needs both switches.
    let mut local = LocalPrinterSettings::default();
    for actor in [as_user(), as_agent(), Actor::Detection, Actor::System] {
        assert_eq!(
            local
                .set_allow_auto_approve(&actor, true)
                .unwrap_err()
                .reason,
            RefusalReason::LocalOnly
        );
    }
    assert!(!p.auto_approve_in_effect(&local), "server on, PC off");
    local
        .set_allow_auto_approve(&Actor::LocalTray, true)
        .unwrap();
    assert!(p.auto_approve_in_effect(&local));
    assert!(
        !ResolvedPrinter::default().auto_approve_in_effect(&local),
        "server off, PC on"
    );
}

// ---------------------------------------------------------------- approval mode

#[test]
fn turning_on_auto_approve_requires_ack() {
    let s = printer_with_maxima();
    let on = Write::set(APPROVAL_MODE_KEY, ApprovalMode::AutoApprove);

    let e = assert_refused(
        apply(&s, Scope::Printer, &as_user(), std::slice::from_ref(&on)),
        "bed_clear_ack_required",
    );
    assert_eq!(e.reason, RefusalReason::AckRequired);

    let wrong = [
        BedClearAck {
            user: other_user(),
            ..ack()
        },
        BedClearAck {
            printer: other_printer(),
            ..ack()
        },
        BedClearAck {
            at: now().checked_add_seconds(-60).unwrap(),
            ..ack()
        },
    ];
    for a in wrong {
        let e = assert_refused(
            apply(
                &s,
                Scope::Printer,
                &as_user(),
                &[on.clone(), Write::set(BED_CLEAR_ACK_KEY, a)],
            ),
            "bed_clear_ack_required",
        );
        assert!(matches!(e.reason, RefusalReason::AckMismatch(_)), "{e}");
    }
    // A null ack is no ack.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[on.clone(), Write::set(BED_CLEAR_ACK_KEY, Value::Null)],
        ),
        "bed_clear_ack_required",
    );
    // An ack alone does not turn it on and is refused.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set(BED_CLEAR_ACK_KEY, ack())],
        ),
        "bed_clear_ack_required",
    );

    let s = enable_auto_approve(&s);
    let p = printer(&s);
    assert_eq!(p.approval_mode, ApprovalMode::AutoApprove);
    assert_eq!(p.auto_approve.bed_clear_ack, Some(ack()));
    // While on, the ack cannot be removed on its own.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::unset(BED_CLEAR_ACK_KEY)],
        ),
        "bed_clear_ack_required",
    );
    // A sync claiming auto_approve without an ack is refused by the bridge.
    let mut bad = serde_json::to_value(&p).unwrap();
    bad["auto_approve"]["bed_clear_ack"] = Value::Null;
    let settings = Settings::new(bad.as_object().unwrap().clone());
    assert!(from_settings::<ResolvedPrinter>(&settings).is_err());
}

#[test]
fn turning_off_clears_ack() {
    let s = enable_auto_approve(&printer_with_maxima());
    let off = apply(
        &s,
        Scope::Printer,
        &as_user(),
        &[Write::set(APPROVAL_MODE_KEY, ApprovalMode::AlwaysAsk)],
    )
    .unwrap();
    assert!(
        off.writes.contains(&Write::unset(BED_CLEAR_ACK_KEY)),
        "{:?}",
        off.writes
    );
    assert!(off.layer.get(BED_CLEAR_ACK_KEY).is_none());
    let s = s.with_layer(off.layer);
    assert_eq!(printer(&s).auto_approve.bed_clear_ack, None);
    assert_eq!(printer(&s).standing_limits(&agent()), None);

    // Unsetting the mode (back to the default) clears it as well.
    let s2 = enable_auto_approve(&printer_with_maxima());
    let off = apply(
        &s2,
        Scope::Printer,
        &as_user(),
        &[Write::unset(APPROVAL_MODE_KEY)],
    )
    .unwrap();
    assert!(off.layer.get(BED_CLEAR_ACK_KEY).is_none());

    // Turning it on again needs a fresh acknowledgment.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set(APPROVAL_MODE_KEY, ApprovalMode::AutoApprove)],
        ),
        "bed_clear_ack_required",
    );
}

#[test]
fn auto_approve_limits_never_above_temp_caps() {
    // Printer max: machine 260/100, detected 300/110 → 260/100.
    let s = printer_with_maxima();
    assert_eq!(printer(&s).nozzle_cap_c(), Some(260));
    assert_eq!(printer(&s).bed_cap_c(), Some(100));

    let e = assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set("auto_approve.max_nozzle_c", 270)],
        ),
        "over_cap",
    );
    assert_eq!(
        e.reason,
        RefusalReason::OverTempCap {
            value_c: 270,
            cap_c: 260
        }
    );
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set("auto_approve.max_bed_c", 101)],
        ),
        "over_cap",
    );
    // A user cap above the printer's max is refused too.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set("safety.max_nozzle_c", 280)],
        ),
        "over_cap",
    );

    // With a user cap of 240, limits up to 240 are accepted.
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[Write::set("safety.max_nozzle_c", 240)],
    );
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set("auto_approve.max_nozzle_c", 241)],
        ),
        "over_cap",
    );
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[
            Write::set("auto_approve.max_nozzle_c", 240),
            Write::set("auto_approve.max_bed_c", 70),
            Write::set("auto_approve.allowed_agents", [agent()]),
            Write::set("auto_approve.materials", ["PLA", "PETG"]),
        ],
    );
    // Lowering the cap under an existing limit is refused…
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set("safety.max_nozzle_c", 230)],
        ),
        "over_cap",
    );
    // …unless the limit comes down in the same change.
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[
            Write::set("safety.max_nozzle_c", 230),
            Write::set("auto_approve.max_nozzle_c", 225),
        ],
    );

    // The duration limit is never above the max job duration.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set("auto_approve.max_duration_s", 9 * 3600)],
        ),
        "over_cap",
    );
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[
                Write::set("auto_approve.max_duration_s", 7200),
                Write::set("safety.max_job_duration_s", 3600),
            ],
        ),
        "over_cap",
    );

    // A detected max that moves under the limits is a fact, not refused;
    // the limits a standing token would carry still never exceed it.
    let s = enable_auto_approve(&s);
    let s = commit(
        &s,
        Scope::Printer,
        &Actor::Detection,
        &[
            Write::set("capabilities.max_nozzle_c", 210),
            Write::set("capabilities.max_bed_c", 60),
        ],
    );
    let p = printer(&s);
    let limits = p.standing_limits(&agent()).unwrap();
    assert_eq!((limits.max_nozzle_c, limits.max_bed_c), (210, 60));
    assert_eq!(
        limits.max_duration_s,
        8 * 3600,
        "null duration = the max job duration"
    );
    assert_eq!(limits.materials, vec!["PLA".to_owned(), "PETG".to_owned()]);
    assert_eq!(
        p.standing_limits(&assistant()),
        None,
        "not on the allowed list"
    );

    // Unknown caps: nothing is auto-approved.
    let s = enable_auto_approve(&stack());
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[Write::set("auto_approve.allowed_agents", [agent()])],
    );
    assert_eq!(printer(&s).nozzle_cap_c(), None);
    assert_eq!(printer(&s).standing_limits(&agent()), None);
}

// ---------------------------------------------------------------- agent bounds

#[test]
fn calibration_fit_is_agent_bounded_0_to_1_mm() {
    for key in [
        "calibration.fit_clearances_mm",
        "calibration.hole_compensation_mm",
    ] {
        assert_eq!(
            field(key).unwrap().owner,
            Owner::AgentBounded {
                bounds: AgentBounds::UserRange {
                    range_key: "calibration.agent_range_mm"
                }
            }
        );
    }
    assert_eq!(
        field("calibration.agent_range_mm").unwrap().owner,
        Owner::User
    );
    assert_eq!(
        printer(&stack()).calibration.agent_range_mm,
        MmRange {
            min_mm: 0.0,
            max_mm: 1.0
        }
    );

    let s = stack();
    let fit = |press: f64| json!({"PLA": {"press_mm": press, "snug_mm": 0.15, "sliding_mm": 0.3}});
    for ok in [0.0, 0.2, 1.0] {
        apply(
            &s,
            Scope::Printer,
            &as_agent(),
            &[Write::set("calibration.fit_clearances_mm", fit(ok))],
        )
        .unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
    for bad in [1.01, 2.0] {
        let e = assert_refused(
            apply(
                &s,
                Scope::Printer,
                &as_agent(),
                &[Write::set("calibration.fit_clearances_mm", fit(bad))],
            ),
            "outside_agent_bounds",
        );
        assert_eq!(
            e.reason,
            RefusalReason::OutsideAgentBounds { min: 0.0, max: 1.0 }
        );
    }
    // Below 0 mm is invalid for anyone.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_agent(),
            &[Write::set("calibration.fit_clearances_mm", fit(-0.1))],
        ),
        "invalid_value",
    );
    // The user may go beyond the agent range, within the type's 0–5 mm.
    apply(
        &s,
        Scope::Printer,
        &as_user(),
        &[Write::set("calibration.fit_clearances_mm", fit(1.5))],
    )
    .unwrap();
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_user(),
            &[Write::set("calibration.fit_clearances_mm", fit(6.0))],
        ),
        "invalid_value",
    );
    // An agent cannot widen its own range.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &as_agent(),
            &[Write::set(
                "calibration.agent_range_mm",
                MmRange {
                    min_mm: 0.0,
                    max_mm: 5.0,
                },
            )],
        ),
        "settings_change_refused",
    );
}

#[test]
fn agent_bounded_within_limits() {
    // Job fields: any valid value, in the job layer.
    let s = stack();
    let s = commit(
        &s,
        Scope::Job,
        &as_agent(),
        &[
            Write::set("job.target", printer_id()),
            Write::set("job.material", "PETG"),
            Write::set("job.quantity", 3),
            Write::set("job.priority", Priority::High),
            Write::set("job.deadline", now()),
        ],
    );
    let job = s.resolve().job().unwrap();
    assert_eq!((job.material.as_str(), job.quantity), ("PETG", 3));

    // Calibration within a range the user narrowed to 0.1–0.5 mm.
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[
            Write::set(
                "calibration.agent_range_mm",
                MmRange {
                    min_mm: 0.1,
                    max_mm: 0.5,
                },
            ),
            Write::set("calibration.hole_compensation_mm", json!({"ABS": 1.5})),
        ],
    );
    let s = commit(
        &s,
        Scope::Printer,
        &as_agent(),
        &[Write::set(
            "calibration.hole_compensation_mm",
            // The user's 1.5 for ABS is outside the agent range but unchanged.
            json!({"ABS": 1.5, "PLA": 0.5}),
        )],
    );
    assert_eq!(
        printer(&s).calibration.hole_compensation_mm.get("PLA"),
        Some(&0.5)
    );
}

#[test]
fn agent_bounded_outside_limits_refused() {
    let s = stack();
    for (key, value) in [
        ("job.quantity", json!(0)),
        ("job.quantity", json!(5000)),
        ("job.material", json!("")),
        ("job.target", json!("not-a-printer")),
        ("job.priority", json!("urgent")),
    ] {
        assert_refused(
            apply(&s, Scope::Job, &as_agent(), &[Write::set(key, value)]),
            "invalid_value",
        );
    }
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[
            Write::set(
                "calibration.agent_range_mm",
                MmRange {
                    min_mm: 0.1,
                    max_mm: 0.5,
                },
            ),
            Write::set("calibration.hole_compensation_mm", json!({"ABS": 1.5})),
        ],
    );
    for value in [
        json!({"ABS": 1.5, "PLA": 0.6}),
        json!({"ABS": 1.5, "PLA": 0.05}),
        json!({"ABS": 1.4}),
    ] {
        let e = assert_refused(
            apply(
                &s,
                Scope::Printer,
                &as_agent(),
                &[Write::set("calibration.hole_compensation_mm", value)],
            ),
            "outside_agent_bounds",
        );
        assert_eq!(
            e.reason,
            RefusalReason::OutsideAgentBounds { min: 0.1, max: 0.5 }
        );
    }
}

// ---------------------------------------------------------------- layers

#[test]
fn job_layer_cannot_override_safety() {
    // Only job.* fields can be set in a job.
    for f in FIELDS {
        assert_eq!(
            f.settable_at(Scope::Job),
            f.key.starts_with("job."),
            "{}",
            f.key
        );
    }
    let s = printer_with_maxima();
    for f in FIELDS.iter().filter(|f| f.view == View::Printer) {
        let w = Write::set(f.key, f.default_value().clone());
        let by = match f.owner {
            Owner::Detected => Actor::Detection,
            Owner::System => Actor::System,
            _ => as_user(),
        };
        let e = apply(&s, Scope::Job, &by, std::slice::from_ref(&w)).unwrap_err();
        assert_eq!(
            e.reason,
            RefusalReason::NotSettableHere { scope: Scope::Job },
            "{}",
            f.key
        );
    }
    // A stored job layer with a safety key is refused.
    let mut map = Map::new();
    map.insert("safety.max_nozzle_c".into(), json!(999));
    let e = Layer::from_map(Scope::Job, None, map).unwrap_err();
    assert_eq!(
        e.reason,
        RefusalReason::NotSettableHere { scope: Scope::Job }
    );

    // Even a job layer built around the checks changes no printer field.
    let s = enable_auto_approve(&s);
    let mut rogue = s.layer(Scope::Job).unwrap().clone();
    for (k, v) in [
        ("safety.max_nozzle_c", json!(500)),
        ("approval_mode", json!("always_ask")),
        ("safety.raw_gcode_allowed", json!(true)),
        ("auto_approve.max_bed_c", json!(200)),
    ] {
        rogue.values.insert(k.into(), v);
    }
    let with_rogue = s.with_layer(rogue);
    assert_eq!(printer(&with_rogue), printer(&s));
}

#[test]
fn layer_stack_must_be_in_order() {
    assert!(LayerStack::new(vec![Layer::new(Scope::Printer), Layer::new(Scope::Install)]).is_err());
    assert!(LayerStack::new(vec![Layer::new(Scope::Install), Layer::new(Scope::Install)]).is_err());
    assert!(LayerStack::new(vec![Layer::new(Scope::Install), Layer::new(Scope::Job)]).is_ok());
    let mut map = Map::new();
    map.insert("no.such.field".into(), json!(1));
    assert_eq!(
        Layer::from_map(Scope::Install, None, map)
            .unwrap_err()
            .reason,
        RefusalReason::UnknownField
    );
}

#[test]
fn unset_fields_inherit() {
    let s = commit(
        &stack(),
        Scope::Install,
        &as_user(),
        &[
            Write::set("default_material", "PETG"),
            Write::set("default_quality", Quality::Fine),
            Write::set("command_expiry_s", 120),
        ],
    );
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[Write::set("camera.timelapse", true)],
    );
    let job = s.resolve().job().unwrap();
    assert_eq!(job.material, "PETG");
    assert_eq!(job.quality, Quality::Fine);
    assert!(job.timelapse);
    assert_eq!(printer(&s).command_expiry_s, 120);

    // The job layer wins; unsetting it inherits again.
    let s2 = commit(
        &s,
        Scope::Job,
        &as_agent(),
        &[Write::set("job.material", "TPU")],
    );
    assert_eq!(s2.resolve().job().unwrap().material, "TPU");
    let s3 = commit(
        &s2,
        Scope::Job,
        &as_agent(),
        &[Write::unset("job.material")],
    );
    assert_eq!(s3.resolve().job().unwrap().material, "PETG");

    // The printer overrides the install's command expiry.
    let s4 = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[Write::set("command_expiry_s", 30)],
    );
    assert_eq!(printer(&s4).command_expiry_s, 30);
}

/// Independent model of the resolver: fold the layers forward, letting each
/// later layer that may set a field overwrite it.
fn model(fields: &[FieldSpec], layers: &[Layer]) -> BTreeMap<&'static str, Value> {
    let own = |f: &FieldSpec| {
        let mut v = None;
        for l in layers {
            if f.scopes.contains(&l.scope)
                && let Some(x) = l.values.get(f.key)
            {
                v = Some(x.clone());
            }
        }
        v
    };
    fields
        .iter()
        .filter(|f| f.owner != Owner::Local)
        .map(|f| {
            let inherited = || {
                let parent = fields.iter().find(|p| Some(p.key) == f.inherits)?;
                Some(own(parent).unwrap_or_else(|| parent.default_value().clone()))
            };
            let v = own(f)
                .or_else(inherited)
                .unwrap_or_else(|| f.default_value().clone());
            (f.key, v)
        })
        .collect()
}

/// Random layer stacks: each scope present or not, each holding random
/// values for random fields it may set.
fn stacks(fields: &'static [FieldSpec]) -> impl Strategy<Value = Vec<Layer>> {
    let layer = proptest::option::of(proptest::collection::btree_map(
        0..fields.len(),
        0u32..1000,
        0..24,
    ));
    proptest::collection::vec(layer, Scope::ALL.len()).prop_map(move |per_scope| {
        per_scope
            .into_iter()
            .zip(Scope::ALL)
            .filter_map(|(values, scope)| {
                let values = values?
                    .into_iter()
                    .filter(|(i, _)| fields[*i].settable_at(scope))
                    .map(|(i, v)| (fields[i].key.to_owned(), json!(v)))
                    .collect();
                Some(Layer {
                    scope,
                    printer: None,
                    values,
                })
            })
            .collect()
    })
}

/// The registry with every field settable in every layer, so precedence is
/// exercised across all five layers for every field.
fn everywhere() -> &'static [FieldSpec] {
    static ALL: std::sync::OnceLock<Vec<FieldSpec>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        FIELDS
            .iter()
            .filter(|f| f.owner != Owner::Local)
            .map(|f| FieldSpec {
                scopes: &Scope::ALL,
                ..*f
            })
            .collect()
    })
}

proptest! {
    #[test]
    fn resolver_precedence(layers in stacks(FIELDS), all in stacks(everywhere())) {
        // Later layer wins; unset inherits (real registry).
        prop_assert_eq!(resolve_with(FIELDS, &layers), model(FIELDS, &layers));
        let stack = LayerStack::new(layers.clone()).unwrap();
        prop_assert_eq!(stack.resolve().values, model(FIELDS, &layers));

        // Same with every field settable everywhere.
        prop_assert_eq!(resolve_with(everywhere(), &all), model(everywhere(), &all));

        // Removing a key from the last layer that sets it falls back to the
        // previous layer that does (or inherits).
        for f in everywhere() {
            let Some(last) = all.iter().rposition(|l| l.values.contains_key(f.key)) else { continue };
            let mut fewer = all.clone();
            fewer[last].values.remove(f.key);
            let expected = all[..last]
                .iter()
                .rev()
                .find_map(|l| l.values.get(f.key).cloned())
                .unwrap_or_else(|| model(everywhere(), &fewer)[f.key].clone());
            prop_assert_eq!(&resolve_with(everywhere(), &fewer)[f.key], &expected);
        }

        // A job layer never changes a non-job field.
        let without_job: Vec<Layer> = layers.iter().filter(|l| l.scope != Scope::Job).cloned().collect();
        let a = resolve_with(FIELDS, &layers);
        let b = resolve_with(FIELDS, &without_job);
        for f in FIELDS.iter().filter(|f| f.view != View::Job && f.owner != Owner::Local) {
            prop_assert_eq!(&a[f.key], &b[f.key]);
        }
    }
}

#[test]
fn command_expiry_clamped_to_10_min() {
    assert_eq!(field("command_expiry_s").unwrap().owner, Owner::User);
    assert_eq!(
        printer(&stack()).command_lifetime(),
        DEFAULT_COMMAND_LIFETIME
    );

    // A stored value over 600 s resolves to 600 s; under 1 s to 1 s.
    for (stored, expected) in [
        (3600, 600),
        (601, 600),
        (600, 600),
        (0, 1),
        (-5, 1),
        (90, 90),
    ] {
        let mut map = Map::new();
        map.insert("command_expiry_s".into(), json!(stored));
        let install = Layer::from_map(Scope::Install, None, map).unwrap();
        let s = LayerStack::new(vec![install]).unwrap();
        let p = printer(&s);
        assert_eq!(p.command_expiry_s, expected, "{stored}");
        assert!(p.command_lifetime() <= MAX_COMMAND_LIFETIME);
    }
    // Even a typed value out of range never gives a longer lifetime.
    let p = ResolvedPrinter {
        command_expiry_s: 5000,
        ..Default::default()
    };
    assert_eq!(p.command_lifetime(), MAX_COMMAND_LIFETIME);

    // Writes over 600 s are refused; 600 s is accepted.
    for scope in [Scope::Install, Scope::Printer] {
        assert_refused(
            apply(
                &stack(),
                scope,
                &as_user(),
                &[Write::set("command_expiry_s", 601)],
            ),
            "invalid_value",
        );
        apply(
            &stack(),
            scope,
            &as_user(),
            &[Write::set("command_expiry_s", 600)],
        )
        .unwrap();
    }
    // The bridge refuses a sync carrying more than 600 s.
    let mut v = serde_json::to_value(ResolvedPrinter::default()).unwrap();
    v["command_expiry_s"] = json!(3600);
    assert!(
        from_settings::<ResolvedPrinter>(&Settings::new(v.as_object().unwrap().clone())).is_err()
    );
}

// ---------------------------------------------------------------- sync and schema

fn filled_printer() -> LayerStack {
    let s = commit(
        &printer_with_maxima(),
        Scope::Printer,
        &as_user(),
        &[
            Write::set("identity.name", "Ender 3"),
            Write::set("identity.tags", ["garage"]),
            Write::set("connection.kind", ConnectionKind::Usb),
            Write::set("connection.serial_port", "COM3"),
            Write::set("connection.baud", 115_200),
            Write::set(
                "machine.build_volume_mm",
                json!({"x": 220.0, "y": 220.0, "z": 250.0}),
            ),
            Write::set("machine.nozzle_diameter_mm", 0.4),
            Write::set(
                "materials_loaded",
                json!([{"slot": 0, "material": "PLA", "color": "black", "brand": null, "remaining_g": 800}]),
            ),
            Write::set(
                "calibration.fit_clearances_mm",
                json!({"PLA": {"press_mm": 0.1, "snug_mm": 0.2, "sliding_mm": 0.35}}),
            ),
            Write::set("safety.max_bed_c", 90),
            Write::set(
                "safety.allowed_remote_actions",
                [RemoteAction::Start, RemoteAction::Heat],
            ),
            Write::set("auto_approve.allowed_agents", [agent(), assistant()]),
            Write::set("auto_approve.max_bed_c", 70),
            Write::set(
                "auto_approve.allowed_hours",
                json!({"start": "22:00", "end": "06:30"}),
            ),
            Write::set("camera.source", CameraSource::Url),
            Write::set("camera.url", "https://cam.local/stream"),
            Write::set("queue.schedule", json!({"start": "08:00", "end": "20:00"})),
        ],
    );
    let s = commit(
        &s,
        Scope::Location,
        &as_user(),
        &[Write::set(
            "quiet_hours",
            json!({"start": "23:00", "end": "07:00", "no_starts": true, "no_notifications": false}),
        )],
    );
    enable_auto_approve(&s)
}

#[test]
fn resolved_printer_round_trips() {
    let s = filled_printer();
    let p = printer(&s);
    assert!(p.quiet_hours.is_some_and(|q| q.no_starts));
    for p in [ResolvedPrinter::default(), p] {
        let settings = to_settings(&p);
        let wire = serde_json::to_string(&config_sync(
            7,
            &ResolvedBridge::default(),
            &[(printer_id(), p.clone())],
        ))
        .unwrap();
        let back: ConfigSync = serde_json::from_str(&wire).unwrap();
        assert_eq!(back.printers[0].settings, settings);
        assert_eq!(
            from_settings::<ResolvedPrinter>(&back.printers[0].settings).unwrap(),
            p
        );
        assert_eq!(
            from_settings::<ResolvedBridge>(&back.bridge).unwrap(),
            ResolvedBridge::default()
        );
    }
}

#[test]
fn sync_with_a_missing_key_is_refused() {
    let p = printer(&filled_printer());
    for key in [
        "safety.max_nozzle_c",
        "auto_approve.max_bed_c",
        "approval_mode",
        "command_expiry_s",
    ] {
        let mut v = serde_json::to_value(&p).unwrap();
        let (parent, leaf) = key
            .rsplit_once('.')
            .map_or((None, key), |(a, b)| (Some(a), b));
        let obj = match parent {
            Some(parent) => v[parent].as_object_mut().unwrap(),
            None => v.as_object_mut().unwrap(),
        };
        obj.remove(leaf);
        let e = from_settings::<ResolvedPrinter>(&Settings::new(v.as_object().unwrap().clone()))
            .unwrap_err();
        assert_eq!(e[0].key, key);
    }
}

#[test]
fn camera_url_with_credentials_is_refused() {
    for url in [
        "rtsp://admin:secret@192.168.1.5/live",
        "http://user@cam.local/",
    ] {
        assert_refused(
            apply(
                &stack(),
                Scope::Printer,
                &as_user(),
                &[Write::set("camera.url", url)],
            ),
            "invalid_value",
        );
    }
    apply(
        &stack(),
        Scope::Printer,
        &as_user(),
        &[Write::set("camera.url", "http://cam.local/?a=b@c")],
    )
    .unwrap();
}

#[test]
fn grant_scopes_follow_suspend_and_revoke() {
    let g = AgentGrant::refab_assistant(assistant());
    for level in [AgentAccess::Limited, AgentAccess::Full] {
        let suspended = g.change("suspended", json!(true), &as_user()).unwrap();
        assert_eq!(suspended.effective_scopes(level), vec![GrantScope::View]);
        let revoked = g.change("revoked", json!(true), &as_user()).unwrap();
        assert!(revoked.effective_scopes(level).is_empty());
    }
    // Old apps' `scopes` and `printers` are accepted and change nothing
    // (ADR-0059); agents still get no write.
    for key in IGNORED_GRANT_FIELDS {
        let same = g
            .change(key, json!(["view", "raw_gcode"]), &as_user())
            .unwrap();
        assert_eq!(same, g, "{key}");
        for actor in non_user_actors() {
            assert_eq!(
                g.change(key, json!(["view"]), &actor).unwrap_err().code(),
                "settings_change_refused",
                "{key}"
            );
        }
    }
    let json = serde_json::to_value(&g).unwrap();
    assert!(
        json.get("scopes").is_none() && json.get("printers").is_none(),
        "{json}"
    );
    assert_eq!(
        g.change("agent_id", json!(agent()), &as_user())
            .unwrap_err()
            .reason,
        RefusalReason::UnknownField
    );
    assert_eq!(
        g.change("name", json!(""), &as_user()).unwrap_err().code(),
        "invalid_value"
    );
}

/// The committed schema equals what the code generates (`just schema`).
#[test]
fn schema_files_match_generated() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema");
    for (name, schema) in schema::schema_files() {
        let committed = std::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|e| panic!("{name}: {e}; run `just schema`"));
        assert!(
            committed == schema::render(&schema),
            "{name} is stale; run `just schema`"
        );
    }
}

#[test]
fn schema_lists_owners_for_the_app() {
    let schema = schema::settings_schema();
    let rows = schema["x-refab-fields"].as_array().unwrap();
    assert_eq!(rows.len(), FIELDS.len() + GRANT_FIELDS.len());
    let row = |key: &str| rows.iter().find(|r| r["key"] == key).unwrap().clone();
    assert_eq!(row("approval_mode")["owner"], "user");
    assert_eq!(row("allow_auto_approve")["owner"], "local");
    assert_eq!(
        row("calibration.fit_clearances_mm")["owner"],
        "agent_bounded"
    );
    assert_eq!(
        row("calibration.fit_clearances_mm")["bounds"]["range_key"],
        "calibration.agent_range_mm"
    );
    for name in [
        "ResolvedPrinter",
        "ResolvedBridge",
        "AgentGrant",
        "LocalPrinterSettings",
    ] {
        assert!(schema["definitions"][name].is_object(), "{name}");
    }
    assert!(
        schema["definitions"]["ResolvedPrinter"]["properties"]
            .get("allow_auto_approve")
            .is_none()
    );
}

// ---------------------------------------------------------------- ADR-0028

/// The account layer became the install layer (ADR-0028): the first layer
/// of every stack holds the settings for the whole install, under the same
/// unprefixed keys.
#[test]
fn install_layer_replaces_account_layer() {
    assert_eq!(Scope::ALL[0], Scope::Install);
    assert_eq!(serde_json::to_value(Scope::Install).unwrap(), "install");
    assert_eq!(serde_json::to_value(View::Install).unwrap(), "install");
    assert_eq!(View::Install.prefix(), "");

    // The install layer sets the install fields, unprefixed, and
    // `command_expiry_s`, which a printer may override.
    let install = Layer::from_map(
        Scope::Install,
        None,
        json!({"units": "in", "time_zone": "Europe/Berlin", "command_expiry_s": 120})
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();
    let s = LayerStack::new(vec![install, Layer::for_printer(printer_id())]).unwrap();
    let r = s.resolve();
    let i = r.install().unwrap();
    assert_eq!(i.units, Units::In);
    assert_eq!(i.time_zone.as_deref(), Some("Europe/Berlin"));
    assert_eq!(r.printer().unwrap().command_expiry_s, 120);
    for f in FIELDS.iter().filter(|f| f.view == View::Install) {
        assert_eq!(f.scopes, &[Scope::Install], "{}", f.key);
    }

    // A printer field is still refused in the install layer.
    let r = Layer::from_map(
        Scope::Install,
        None,
        json!({"approval_mode": "auto_approve"})
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap_err();
    assert_eq!(
        r.reason,
        RefusalReason::NotSettableHere {
            scope: Scope::Install
        }
    );

    // The order error and the exported schema say install.
    assert!(
        StackError
            .to_string()
            .starts_with("layers must be in the order install, ")
    );
    let schema = schema::settings_schema();
    assert!(schema["definitions"]["ResolvedInstall"].is_object());
    assert!(schema["definitions"].get("ResolvedAccount").is_none());
    let rows = schema["x-refab-fields"].as_array().unwrap();
    let units = rows.iter().find(|r| r["key"] == "units").unwrap();
    assert_eq!(
        (&units["view"], &units["scopes"]),
        (&json!("install"), &json!(["install"]))
    );
}

/// Fields ADR-0028 removed: push and email notifications, scan and CAD
/// retention (Photos → CAD is gone), 2FA, location and camera visibility,
/// and the grant's credit cap.
const REMOVED_FIELDS: [&str; 7] = [
    "notifications.push",
    "notifications.email",
    "retention.scans_days",
    "retention.cad_days",
    "security.prompt_2fa",
    "location.visibility",
    "camera.visibility",
];

#[test]
fn removed_fields_rejected() {
    let s = stack();
    for key in REMOVED_FIELDS {
        assert!(field(key).is_none(), "{key}");
        // A stored layer holding it is refused, in every scope.
        for scope in Scope::ALL {
            let mut map = Map::new();
            map.insert(key.into(), json!(null));
            let e = Layer::from_map(scope, None, map).unwrap_err();
            assert_eq!(e.reason, RefusalReason::UnknownField, "{key}");
        }
        // Nobody writes it, a person included.
        for actor in [as_user(), as_agent(), Actor::System, Actor::Detection] {
            for scope in Scope::ALL {
                let e = apply(&s, scope, &actor, &[Write::set(key, json!(null))]).unwrap_err();
                assert_eq!(e.reason, RefusalReason::UnknownField, "{key}");
                assert_eq!(e.code(), "not_settable", "{key}");
            }
        }
    }

    // No resolved view, `config.sync` object or schema carries them.
    let r = s.resolve();
    let views = [
        r.view_json(View::Install),
        r.view_json(View::Location),
        r.view_json(View::Printer),
    ];
    for key in REMOVED_FIELDS {
        let path = key.split_once('.').map_or(
            key,
            |(head, rest)| {
                if head == "location" { rest } else { key }
            },
        );
        for v in &views {
            assert!(get_path(v, path).is_none(), "{key} in {v}");
        }
    }
    let i = &views[0];
    assert!(i.get("security").is_none());
    assert_eq!(
        i["notifications"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["windows"]
    );
    let schema = schema::settings_schema();
    let rows = schema["x-refab-fields"].as_array().unwrap();
    for key in REMOVED_FIELDS.iter().chain(&["monthly_credit_cap"]) {
        assert!(rows.iter().all(|r| r["key"] != *key), "{key}");
    }
    for name in ["Visibility", "Security"] {
        assert!(schema["definitions"].get(name).is_none(), "{name}");
    }

    // The grant has no credit cap: not a grant field, never stored.
    let grant = AgentGrant::refab_assistant(assistant());
    let e = grant
        .change("monthly_credit_cap", json!(10), &as_user())
        .unwrap_err();
    assert_eq!(e.reason, RefusalReason::UnknownField);
    assert!(!GRANT_FIELDS.contains(&"monthly_credit_cap"));
    let json = serde_json::to_value(&grant).unwrap();
    assert!(json.get("monthly_credit_cap").is_none(), "{json}");
}

/// `notifications.windows`: the events shown as Windows notifications on
/// the PC, user-owned, all four by default (ADR-0028).
#[test]
fn notifications_windows_user_owned_default_all_four() {
    let f = field("notifications.windows").unwrap();
    assert_eq!(
        (f.owner, f.view, f.scopes),
        (Owner::User, View::Install, &[Scope::Install][..])
    );
    assert_eq!(
        f.default_value(),
        &json!(["done", "failed", "needs_attention", "approval"])
    );
    let s = stack();
    let w = Write::set("notifications.windows", json!(["failed", "approval"]));
    for actor in non_user_actors() {
        let e = apply(&s, Scope::Install, &actor, std::slice::from_ref(&w)).unwrap_err();
        assert_eq!(e.code(), "settings_change_refused");
    }
    let s = commit(&s, Scope::Install, &as_user(), &[w]);
    assert_eq!(
        s.resolve().install().unwrap().notifications.windows,
        [NotifyEvent::Failed, NotifyEvent::Approval]
    );
    for bad in [json!(["push"]), json!(["done", "done"]), json!("done")] {
        assert_refused(
            apply(
                &s,
                Scope::Install,
                &as_user(),
                &[Write::set("notifications.windows", bad)],
            ),
            "invalid_value",
        );
    }
    let s = commit(
        &s,
        Scope::Install,
        &as_user(),
        &[Write::set("notifications.windows", json!([]))],
    );
    assert!(
        s.resolve()
            .install()
            .unwrap()
            .notifications
            .windows
            .is_empty()
    );
}

/// `bridge.on_cloud_disconnect` is now `bridge.on_server_disconnect`: the
/// bridge loses the server on the PC, not a cloud. Same values, same
/// default (continue), still user-owned.
#[test]
fn on_server_disconnect_replaces_on_cloud_disconnect() {
    let f = field("bridge.on_server_disconnect").unwrap();
    assert_eq!((f.owner, f.view), (Owner::User, View::Bridge));
    assert_eq!(f.default_value(), &json!("continue"));
    assert!(field("bridge.on_cloud_disconnect").is_none());

    let s = stack();
    let old = Write::set("bridge.on_cloud_disconnect", "pause");
    let e = apply(&s, Scope::Bridge, &as_user(), &[old]).unwrap_err();
    assert_eq!(e.reason, RefusalReason::UnknownField);
    let new = Write::set("bridge.on_server_disconnect", "pause");
    for actor in non_user_actors() {
        let e = apply(&s, Scope::Bridge, &actor, std::slice::from_ref(&new)).unwrap_err();
        assert_eq!(e.code(), "settings_change_refused");
    }
    let s = commit(&s, Scope::Bridge, &as_user(), &[new]);
    let bridge = s.resolve().bridge().unwrap();
    assert_eq!(bridge.on_server_disconnect, OnServerDisconnect::Pause);
    assert_refused(
        apply(
            &s,
            Scope::Bridge,
            &as_user(),
            &[Write::set("bridge.on_server_disconnect", "stop")],
        ),
        "invalid_value",
    );

    // A `config.sync` bridge object with only the old key is incomplete and
    // refused, so the bridge never guesses the setting.
    let mut v = serde_json::to_value(&bridge).unwrap();
    let map = v.as_object_mut().unwrap();
    let value = map.remove("on_server_disconnect").unwrap();
    map.insert("on_cloud_disconnect".into(), value);
    let e = from_settings::<ResolvedBridge>(&Settings::new(map.clone())).unwrap_err();
    assert_eq!(e[0].key, "bridge.on_server_disconnect");
}

// ---------------------------------------------------------------- printer profile (M1-22)

/// A BLTouch Ender 3 as its bridge reports it (Marlin 2.x).
fn bltouch_report() -> refab_protocol::events::CapabilitiesReport {
    serde_json::from_value(json!({
        "firmware": "Marlin 2.0.8.2", "firmware_version": "2.0.8.2", "machine_type": "Ender-3",
        "sd_upload": false, "auto_temp_report": true, "filament_sensor": false, "abl": true,
        "camera": false, "material_slots": 1, "leveling": "mesh", "mesh_saved": true,
        "heated_bed": true,
        "probe_offset_mm": {"x": -44.0, "y": -6.0, "z": -2.05},
        "max_feedrate_mm_s": {"x": 500.0, "y": 450.5, "z": 5.0, "e": 25.0},
        "max_accel_mm_s2": {"x": 500.0, "y": 500.0, "z": 100.0, "e": 5000.0}
    }))
    .unwrap()
}

fn detect(stack: &LayerStack, report: &refab_protocol::events::CapabilitiesReport) -> LayerStack {
    let writes = capability_writes(stack.layer(Scope::Printer).unwrap(), report);
    commit(stack, Scope::Printer, &Actor::Detection, &writes)
}

fn catalog_ender3() -> Value {
    json!({
        "id": "creality_ender_3", "name": "Creality Ender 3",
        "build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
        "nozzle_diameter_mm": 0.4, "nozzle_material": "brass", "extruder": "bowden",
        "heated_bed": true, "max_nozzle_c": 260, "max_bed_c": 110, "leveling": "manual",
        "max_speed_mm_s": 180, "max_accel_mm_s2": 1000
    })
}

/// Each effective value is the person's if set, else the printer's, else the
/// catalog's, and says which; nothing known is `{value: null, source: null}`.
#[test]
fn effective_profile_prefers_person_then_detected_then_catalog() {
    use crate::profile::Source::*;

    // Nothing known yet.
    let p = printer(&stack()).effective_profile();
    let v = serde_json::to_value(&p).unwrap();
    for (name, entry) in v["values"].as_object().unwrap() {
        assert_eq!(entry, &json!({"value": null, "source": null}), "{name}");
    }
    assert_eq!(v["catalog_profile"], json!(null));
    assert_eq!(
        v["temperature_caps"],
        json!({"nozzle_c": null, "bed_c": null})
    );

    // Catalog only.
    let s = commit(
        &stack(),
        Scope::Printer,
        &as_user(),
        &[Write::set("machine.catalog_profile", catalog_ender3())],
    );
    let p = printer(&s).effective_profile();
    assert_eq!(p.values.leveling.source, Some(Catalog));
    assert_eq!(p.values.leveling.value, Some(Leveling::Manual));
    assert_eq!(p.values.nozzle_diameter_mm.value, Some(0.4));
    assert_eq!(p.values.build_volume_mm.source, Some(Catalog));
    assert_eq!(p.values.max_nozzle_c.value, Some(260));
    assert_eq!(p.values.max_nozzle_c.source, Some(Catalog));
    assert_eq!(p.catalog_profile.as_ref().unwrap().id, "creality_ender_3");
    // A catalog value never sets a cap.
    assert_eq!(p.temperature_caps.nozzle_c, None);
    assert_eq!(p.temperature_caps.bed_c, None);
    // The printer-only values stay unknown.
    assert_eq!(p.values.mesh_saved.source, None);
    assert_eq!(p.values.probe_offset_mm.source, None);

    // The printer reports: its values win over the catalog's.
    let s = detect(&s, &bltouch_report());
    let p = printer(&s).effective_profile();
    assert_eq!(p.values.leveling.value, Some(Leveling::Mesh));
    assert_eq!(p.values.leveling.source, Some(Detected));
    assert_eq!(p.values.heated_bed.source, Some(Detected));
    assert_eq!(p.values.mesh_saved.value, Some(true));
    assert_eq!(p.values.mesh_saved.source, Some(Detected));
    assert_eq!(
        p.values.probe_offset_mm.value,
        Some(ProbeOffset {
            x: Some(-44.0),
            y: Some(-6.0),
            z: -2.05
        })
    );
    // The lower of X and Y, rounded down.
    assert_eq!(p.values.max_speed_mm_s.value, Some(450));
    assert_eq!(p.values.max_speed_mm_s.source, Some(Detected));
    assert_eq!(p.values.max_accel_mm_s2.value, Some(500));
    assert_eq!(p.values.firmware.value.as_deref(), Some("Marlin 2.0.8.2"));
    assert_eq!(p.values.firmware.source, Some(Detected));
    // Not reported: still the catalog's.
    assert_eq!(p.values.build_volume_mm.source, Some(Catalog));
    assert_eq!(p.values.nozzle_diameter_mm.source, Some(Catalog));
    assert_eq!(p.values.max_nozzle_c.source, Some(Catalog));

    // The person's values win over both.
    let s = commit(
        &s,
        Scope::Printer,
        &as_user(),
        &[
            Write::set("machine.leveling", "abl"),
            Write::set("machine.max_speed_mm_s", 120),
            Write::set("machine.nozzle_diameter_mm", 0.6),
            Write::set("machine.max_nozzle_c", 250),
            Write::set(
                "machine.build_volume_mm",
                json!({"x": 230.0, "y": 230.0, "z": 250.0}),
            ),
        ],
    );
    let p = printer(&s).effective_profile();
    assert_eq!(p.values.leveling.value, Some(Leveling::Abl));
    assert_eq!(p.values.leveling.source, Some(Person));
    assert_eq!(p.values.max_speed_mm_s.value, Some(120));
    assert_eq!(p.values.max_speed_mm_s.source, Some(Person));
    assert_eq!(p.values.nozzle_diameter_mm.value, Some(0.6));
    assert_eq!(p.values.nozzle_diameter_mm.source, Some(Person));
    assert_eq!(p.values.build_volume_mm.value.unwrap().x, 230.0);
    assert_eq!(p.values.build_volume_mm.source, Some(Person));
    assert_eq!(p.values.max_nozzle_c.source, Some(Person));
    // The person's max is a cap; the catalog's bed max still is not.
    assert_eq!(p.temperature_caps.nozzle_c, Some(250));
    assert_eq!(p.temperature_caps.bed_c, None);
    // Detected values the person did not set stay detected.
    assert_eq!(p.values.heated_bed.source, Some(Detected));
    assert_eq!(p.values.max_accel_mm_s2.source, Some(Detected));
}

/// Rule 6 with ADR-0037: no agent, the Assistant included, writes a
/// `machine.*` field of class `safety` (the caps, the build volume, the
/// heated bed, start and end G-code, the catalog profile); an agent may
/// write the set-up ones (owner `assistant`). Detection and Refab itself
/// write none of them, and detection writes only `capabilities.*`. A person
/// cannot write what the printer reported.
#[test]
fn agent_cannot_write_machine_fields() {
    let values: &[(&str, Value)] = &[
        (
            "machine.build_volume_mm",
            json!({"x": 200.0, "y": 200.0, "z": 200.0}),
        ),
        ("machine.nozzle_diameter_mm", json!(0.4)),
        ("machine.nozzle_material", json!("brass")),
        ("machine.extruder", json!("direct")),
        ("machine.hotend", json!("E3D V6")),
        ("machine.max_nozzle_c", json!(300)),
        ("machine.max_bed_c", json!(120)),
        ("machine.start_gcode", json!("G28")),
        ("machine.end_gcode", json!("M84")),
        ("machine.leveling", json!("mesh")),
        ("machine.probe", json!("bltouch")),
        ("machine.mesh_saved", json!(true)),
        ("machine.bed_surface", json!("textured PEI")),
        ("machine.max_speed_mm_s", json!(500)),
        ("machine.max_accel_mm_s2", json!(5000)),
        ("machine.heated_bed", json!(true)),
        ("machine.catalog_profile", catalog_ender3()),
    ];
    let machine: Vec<&str> = FIELDS
        .iter()
        .map(|f| f.key)
        .filter(|k| k.starts_with("machine."))
        .collect();
    assert_eq!(
        machine,
        values.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        "every machine field is tested"
    );
    let safety = [
        "machine.build_volume_mm",
        "machine.max_nozzle_c",
        "machine.max_bed_c",
        "machine.start_gcode",
        "machine.end_gcode",
        "machine.heated_bed",
        "machine.catalog_profile",
    ];
    for (key, value) in values {
        let f = field(key).unwrap();
        if !safety.contains(key) {
            assert_eq!(
                (f.owner, f.class),
                (Owner::Assistant, Class::Setup),
                "{key}"
            );
            for actor in [as_agent(), Actor::Agent(assistant()), as_user()] {
                apply(&stack(), Scope::Printer, &actor, &[Write::set(*key, value)])
                    .unwrap_or_else(|e| panic!("{key}: {e}"));
            }
            for actor in [Actor::Detection, Actor::System, Actor::LocalTray] {
                assert_refused(
                    apply(&stack(), Scope::Printer, &actor, &[Write::set(*key, value)]),
                    "settings_change_refused",
                );
            }
            continue;
        }
        assert_eq!((f.owner, f.class), (Owner::User, Class::Safety), "{key}");
        for actor in non_user_actors() {
            let r = assert_refused(
                apply(&stack(), Scope::Printer, &actor, &[Write::set(*key, value)]),
                "settings_change_refused",
            );
            assert_eq!(r.key, *key);
            // Unsetting is a write too.
            assert_refused(
                apply(&stack(), Scope::Printer, &actor, &[Write::unset(*key)]),
                "settings_change_refused",
            );
        }
        // The person may.
        apply(
            &stack(),
            Scope::Printer,
            &as_user(),
            &[Write::set(*key, value)],
        )
        .unwrap_or_else(|e| panic!("{key}: {e}"));
    }
    // What the printer reported is the printer's: nobody else writes it.
    for key in crate::profile::CAPABILITY_KEYS {
        assert_eq!(field(key).unwrap().owner, Owner::Detected, "{key}");
        for actor in [
            as_user(),
            as_agent(),
            Actor::Agent(assistant()),
            Actor::System,
        ] {
            assert_refused(
                apply(&stack(), Scope::Printer, &actor, &[Write::unset(*key)]),
                "settings_change_refused",
            );
        }
    }
}

/// A report becomes exactly the detected keys: only changed keys are
/// written, unreported ones are unset, out-of-range ones are left out.
#[test]
fn capability_writes_follow_the_report() {
    let report = bltouch_report();
    let s = detect(&stack(), &report);
    let layer = s.layer(Scope::Printer).unwrap();
    assert_eq!(layer.get("capabilities.leveling"), Some(&json!("mesh")));
    assert_eq!(
        layer.get("capabilities.probe_offset_mm"),
        Some(&json!({"x": -44.0, "y": -6.0, "z": -2.05}))
    );
    // Not reported: not written.
    assert_eq!(layer.get("capabilities.build_volume_mm"), None);
    assert_eq!(layer.get("capabilities.max_nozzle_c"), None);

    // The same report again changes nothing.
    assert!(capability_writes(layer, &report).is_empty());

    // The printer no longer reports a mesh or a probe; its feed rate is out
    // of range (left out, as if not reported).
    let mut next = report.clone();
    next.mesh_saved = None;
    next.probe_offset_mm = None;
    next.max_feedrate_mm_s = Some(refab_protocol::events::AxisLimits {
        x: 50_000.0,
        y: 500.0,
        z: 5.0,
        e: None,
    });
    next.firmware_version = Some("2.1.2".into());
    let writes = capability_writes(layer, &next);
    assert_eq!(
        writes,
        vec![
            Write::set("capabilities.firmware_version", "2.1.2"),
            Write::unset("capabilities.mesh_saved"),
            Write::unset("capabilities.probe_offset_mm"),
            Write::unset("capabilities.max_feedrate_mm_s"),
        ]
    );
    let s = commit(&s, Scope::Printer, &Actor::Detection, &writes);
    assert_eq!(printer(&s).capabilities.mesh_saved, None);

    // A detected max alone sets no cap (ADR-0045); one out of range is
    // left out.
    let mut hot = report.clone();
    hot.max_nozzle_c = Some(280);
    hot.max_bed_c = Some(900);
    let s = detect(&s, &hot);
    let p = printer(&s);
    assert_eq!(p.capabilities.max_nozzle_c, Some(280));
    assert_eq!(p.nozzle_cap_c(), None);
    assert_eq!(p.bed_cap_c(), None);
    // Manual levelling cannot be detected.
    assert_refused(
        apply(
            &s,
            Scope::Printer,
            &Actor::Detection,
            &[Write::set("capabilities.leveling", "manual")],
        ),
        "invalid_value",
    );
}

/// `machine.catalog_profile` takes only the catalog's known values, with
/// the machine fields' ranges.
#[test]
fn catalog_profile_is_checked() {
    let set = |v: Value| {
        apply(
            &stack(),
            Scope::Printer,
            &as_user(),
            &[Write::set("machine.catalog_profile", v)],
        )
    };
    set(json!({"id": "creality_ender_3", "name": "Creality Ender 3"})).unwrap();
    set(catalog_ender3()).unwrap();
    for bad in [
        json!({"id": "Creality Ender", "name": "x"}),
        json!({"id": "", "name": "x"}),
        json!({"id": "a", "name": ""}),
        json!({"id": "a", "name": "x", "max_nozzle_c": 900}),
        json!({"id": "a", "name": "x", "nozzle_diameter_mm": 5.0}),
        json!({"id": "a", "name": "x", "safety": {"max_nozzle_c": 300}}),
        json!({"name": "x"}),
    ] {
        assert_refused(set(bad.clone()), "invalid_value");
    }
}

// ---------------------------------------------------------------- ADR-0037

/// Each row of the class tables in docs/specs/configuration.md ("Classes:
/// set-up and safety"): every backticked key of the first column with the
/// row's owner and class. Rows naming no key (the materials library, grants,
/// the slicer path) and the M1-22 summary row are not layer keys.
pub(crate) fn spec_class_table() -> Vec<(String, String, String)> {
    let spec = include_str!("../../../docs/specs/configuration.md").replace("\r\n", "\n");
    let section = spec
        .split("\n## Classes: set-up and safety")
        .nth(1)
        .expect("the spec has the class section");
    let section = section.split("\n### Source marks").next().unwrap();
    let mut rows = Vec::new();
    for line in section.lines() {
        let line = line.replace("\\|", "/");
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 5 || !cells[1].starts_with('`') {
            continue;
        }
        let (owner, class) = (cells[2], cells[3]);
        if !["setup", "safety"].contains(&class) {
            continue;
        }
        let keys = cells[1].split(" (").next().unwrap();
        for key in keys.split('`').skip(1).step_by(2) {
            rows.push((key.to_owned(), owner.to_owned(), class.to_owned()));
        }
    }
    rows
}

/// Every field has exactly one class, and it is the spec's (each key of the
/// class tables, with its owner); keys the M1-22 row names in prose
/// (`capabilities.*` beyond the listed ones) are detected set-up reports,
/// except a heater fact, which is safety.
#[test]
fn every_field_has_one_class() {
    let rows = spec_class_table();
    assert!(rows.len() > 100, "{} rows", rows.len());
    for (key, owner, class) in &rows {
        // The Assistant's own limits are held by the Assistant service in
        // v0, not yet as layer keys (configuration spec, "Assistant").
        if key.starts_with("assistant.") {
            assert_eq!(
                (owner.as_str(), class.as_str()),
                ("user", "safety"),
                "{key}"
            );
            assert!(field(key).is_none(), "{key}");
            continue;
        }
        let f = field(key).unwrap_or_else(|| panic!("{key} is in the class table but not a field"));
        assert_eq!(f.class.name(), class, "{key}");
        let owner = owner.split_whitespace().next().unwrap();
        assert_eq!(f.owner.name(), owner, "{key}");
    }
    let named: BTreeSet<&str> = rows.iter().map(|(k, _, _)| k.as_str()).collect();
    for f in FIELDS {
        if named.contains(f.key) {
            continue;
        }
        // The M1-22 row: the capabilities keys it adds, detected.
        assert!(f.key.starts_with("capabilities."), "{} has no row", f.key);
        assert_eq!(f.owner, Owner::Detected, "{}", f.key);
        let heater = f.key == "capabilities.heated_bed";
        assert_eq!(
            f.class,
            if heater { Class::Safety } else { Class::Setup },
            "{}",
            f.key
        );
    }
}

/// Only a set-up field may be agent-writable: no `safety` field has the
/// owner `assistant` or `agent_bounded`, and an agent may write exactly the
/// set-up fields with one of those owners.
#[test]
fn no_safety_field_is_agent_owned() {
    for f in FIELDS {
        if f.class == Class::Safety {
            assert!(!f.owner.agent_may_write(), "{} is safety", f.key);
            assert!(!agent_may_write(f.key), "{}", f.key);
        }
        assert_eq!(
            agent_may_write(f.key),
            f.class == Class::Setup && f.owner.agent_may_write(),
            "{}",
            f.key
        );
    }
    // Every grant field is safety, user-owned (tray only).
    let schema = schema::settings_schema();
    for row in schema["x-refab-fields"].as_array().unwrap() {
        assert!(row["class"] == "setup" || row["class"] == "safety", "{row}");
        if row["class"] == "safety" {
            assert!(
                row["owner"] != "assistant" && row["owner"] != "agent_bounded",
                "{row}"
            );
        }
    }
}

/// A key that is not a field is safety (deny by default), and no agent
/// writes it; nor does any agent write a safety field even when asked in
/// one change with a set-up key.
#[test]
fn unknown_key_is_safety_and_refused_to_agents() {
    for key in [
        "machine.nozzle",
        "secret",
        "access_code",
        "safety.anything",
        "",
    ] {
        assert_eq!(class_of(key), Class::Safety, "{key}");
        assert!(!agent_may_write(key), "{key}");
    }
    assert_eq!(class_of("machine.nozzle_diameter_mm"), Class::Setup);
    let e = apply(
        &stack(),
        Scope::Printer,
        &as_agent(),
        &[
            Write::set("machine.nozzle_diameter_mm", json!(0.6)),
            Write::set("safety.max_nozzle_c", json!(300)),
        ],
    )
    .unwrap_err();
    assert_eq!(e.code(), "settings_change_refused");
    assert_eq!(e.key, "safety.max_nozzle_c");
}

/// The policy-relied set-up keys are set-up keys an agent may write.
#[test]
fn policy_relied_keys_are_setup() {
    for key in POLICY_RELIED_SETUP_KEYS {
        assert!(agent_may_write(key), "{key}");
    }
}

/// `safety.allowed_macros` (G-07, ADR-0050): a person's safety setting,
/// names only, never set by an agent, the Assistant or anyone but the user.
#[test]
fn allowed_macros_is_a_person_only_safety_list_of_names() {
    assert_eq!(class_of("safety.allowed_macros"), Class::Safety);
    assert!(!agent_may_write("safety.allowed_macros"));
    let f = crate::fields::field("safety.allowed_macros").unwrap();
    assert_eq!(f.owner, Owner::User);
    assert!(printer(&stack()).safety.allowed_macros.is_empty());

    let base = stack();
    let names = json!(["START_PRINT", "end_print", "_CLEAN_NOZZLE", "M600_like2"]);
    let s = commit(
        &base,
        Scope::Printer,
        &as_user(),
        &[Write::set("safety.allowed_macros", names.clone())],
    );
    assert_eq!(
        printer(&s).safety.allowed_macros,
        ["START_PRINT", "end_print", "_CLEAN_NOZZLE", "M600_like2"]
    );

    for actor in non_user_actors() {
        assert_refused(
            apply(
                &base,
                Scope::Printer,
                &actor,
                &[Write::set("safety.allowed_macros", names.clone())],
            ),
            "settings_change_refused",
        );
    }

    let too_many: Vec<String> = (0..=MAX_ALLOWED_MACROS).map(|i| format!("M_{i}")).collect();
    for bad in [
        json!(["START PRINT"]),
        json!(["2START"]),
        json!([""]),
        json!(["START_PRINT", "start_print"]),
        json!(["SET_HEATER_TEMPERATURE HEATER=extruder"]),
        json!(["A".repeat(MACRO_NAME_MAX + 1)]),
        json!(too_many),
        json!("START_PRINT"),
        json!([5]),
    ] {
        let r = apply(
            &base,
            Scope::Printer,
            &as_user(),
            &[Write::set("safety.allowed_macros", bad.clone())],
        );
        assert!(r.is_err(), "{bad}");
    }
    assert!(valid_macro_name("_X"));
    assert!(valid_macro_name(&"A".repeat(MACRO_NAME_MAX)));
    assert!(!valid_macro_name("\u{c4}BC"));
}

// ---------------------------------------------------------------- ADR-0059

/// The one access level decides every agent's scopes: Full, Limited, the
/// kill switch and a revoked grant, each case (safety policy, "Agent
/// access").
#[test]
fn access_level_scopes() {
    use GrantScope::*;
    let all = [View, Design, Prepare, Print, Control];
    assert_eq!(effective_scopes(AgentAccess::Full, false, false), all);
    assert_eq!(
        effective_scopes(AgentAccess::Limited, false, false),
        [View, Design, Prepare]
    );
    for level in [AgentAccess::Limited, AgentAccess::Full] {
        assert_eq!(effective_scopes(level, false, true), [View]);
        assert!(effective_scopes(level, true, false).is_empty());
        assert!(effective_scopes(level, true, true).is_empty());
    }
    assert!(!AgentAccess::Limited.allows(Print));
    assert!(!AgentAccess::Limited.allows(Control));
    assert!(AgentAccess::Full.allows(Control));
    // The wire names, and nothing else parses.
    for level in [AgentAccess::Limited, AgentAccess::Full] {
        assert_eq!(AgentAccess::parse(level.name()), Some(level));
        assert_eq!(serde_json::to_value(level).unwrap(), json!(level.name()));
    }
    assert_eq!(AgentAccess::parse("raw_gcode"), None);
    // No raw G-code scope.
    assert!(serde_json::from_value::<GrantScope>(json!("raw_gcode")).is_err());
}

/// Only a person sets the level; no agent, the Assistant included.
#[test]
fn agent_cannot_change_access_level() {
    for to in [AgentAccess::Limited, AgentAccess::Full] {
        assert_eq!(AgentAccess::change(to, &as_user()).unwrap(), to);
        for actor in non_user_actors() {
            let e = AgentAccess::change(to, &actor).unwrap_err();
            assert_eq!(e.code(), "settings_change_refused");
        }
    }
}
