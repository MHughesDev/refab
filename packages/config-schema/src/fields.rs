//! The field registry: every settings field with its key, view, owner, the
//! layers that may set it and what it inherits (configuration spec).
//!
//! Types and defaults live in the typed views (`views.rs`); a field's default
//! is the value at its path in its view's `Default`.

use std::sync::OnceLock;

use serde_json::Value;

use crate::owner::{AgentBounds, Class, Owner, Scope, View};
use crate::views::{
    LocalPrinterSettings, ResolvedBridge, ResolvedInstall, ResolvedJob, ResolvedLocation,
    ResolvedPrinter,
};

/// One settings field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldSpec {
    /// Dotted key, unique: the view's prefix plus the path in the view.
    pub key: &'static str,
    /// The view it belongs to.
    pub view: View,
    /// Layers that may set it, in resolver order. Empty for `local` fields,
    /// which are never in a server layer.
    pub scopes: &'static [Scope],
    /// Who may change it.
    pub owner: Owner,
    /// Its class (ADR-0037): the ceiling on who may ever write it.
    pub class: Class,
    /// The field whose resolved value it takes when no layer sets it.
    pub inherits: Option<&'static str>,
}

impl FieldSpec {
    /// The field's path inside its view's JSON object.
    pub fn path(&self) -> &'static str {
        &self.key[self.view.prefix().len()..]
    }

    /// May this field be set in a layer of this scope?
    pub fn settable_at(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    /// The default value (from the view's `Default`).
    pub fn default_value(&self) -> &'static Value {
        get_path(view_default(self.view), self.path())
            .unwrap_or_else(|| panic!("{} is not in its view's default", self.key))
    }
}

const INSTALL: &[Scope] = &[Scope::Install];
const LOCATION: &[Scope] = &[Scope::Location];
const BRIDGE: &[Scope] = &[Scope::Bridge];
const PRINTER: &[Scope] = &[Scope::Printer];
const INSTALL_PRINTER: &[Scope] = &[Scope::Install, Scope::Printer];
const JOB: &[Scope] = &[Scope::Job];

const USER: Owner = Owner::User;
const ASSISTANT: Owner = Owner::Assistant;
const SETUP: Class = Class::Setup;
const SAFETY: Class = Class::Safety;
const DETECTED: Owner = Owner::Detected;
const SYSTEM: Owner = Owner::System;
const JOB_FIELD: Owner = Owner::AgentBounded {
    bounds: AgentBounds::AnyValid,
};
/// Key of the range within which agents may write calibration values.
pub const CALIBRATION_RANGE_KEY: &str = "calibration.agent_range_mm";
const CALIBRATION: Owner = Owner::AgentBounded {
    bounds: AgentBounds::UserRange {
        range_key: CALIBRATION_RANGE_KEY,
    },
};

const fn f(
    key: &'static str,
    view: View,
    scopes: &'static [Scope],
    owner: Owner,
    class: Class,
) -> FieldSpec {
    FieldSpec {
        key,
        view,
        scopes,
        owner,
        class,
        inherits: None,
    }
}

const fn install(key: &'static str, class: Class) -> FieldSpec {
    f(key, View::Install, INSTALL, USER, class)
}

const fn location(key: &'static str, class: Class) -> FieldSpec {
    f(key, View::Location, LOCATION, USER, class)
}

const fn bridge(key: &'static str, owner: Owner, class: Class) -> FieldSpec {
    f(key, View::Bridge, BRIDGE, owner, class)
}

const fn printer(key: &'static str, owner: Owner, class: Class) -> FieldSpec {
    f(key, View::Printer, PRINTER, owner, class)
}

const fn job(key: &'static str, inherits: Option<&'static str>) -> FieldSpec {
    FieldSpec {
        key,
        view: View::Job,
        scopes: JOB,
        owner: JOB_FIELD,
        class: SETUP,
        inherits,
    }
}

/// Every field, grouped as in the configuration spec.
pub static FIELDS: &[FieldSpec] = &[
    // Install
    install("units", SETUP),
    install("time_zone", SAFETY),
    install("default_material", SETUP),
    install("default_quality", SETUP),
    install("default_approval_mode", SAFETY),
    install("notifications.windows", SAFETY),
    install("retention.photos_days", SAFETY),
    install("retention.gcode_days", SAFETY),
    // Location
    location("location.name", SETUP),
    location("location.icon", SETUP),
    f("quiet_hours", View::Printer, LOCATION, USER, SAFETY),
    // Bridge
    bridge("bridge.name", USER, SETUP),
    bridge("bridge.start_with_windows", USER, SAFETY),
    bridge("bridge.keep_awake", USER, SAFETY),
    bridge("bridge.discovery.enabled", USER, SAFETY),
    bridge("bridge.discovery.networks", USER, SAFETY),
    bridge("bridge.job_cache.path", USER, SAFETY),
    bridge("bridge.job_cache.max_size_gb", USER, SAFETY),
    bridge("bridge.update_channel", USER, SAFETY),
    bridge("bridge.auto_update", USER, SAFETY),
    bridge("bridge.on_server_disconnect", USER, SAFETY),
    bridge("bridge.diagnostics", USER, SAFETY),
    bridge("bridge.version", DETECTED, SETUP),
    bridge("bridge.os", DETECTED, SETUP),
    bridge("bridge.connectivity", DETECTED, SETUP),
    // Printer: identity
    printer("identity.name", ASSISTANT, SETUP),
    printer("identity.photo", ASSISTANT, SETUP),
    printer("identity.location", ASSISTANT, SETUP),
    printer("identity.notes", ASSISTANT, SETUP),
    printer("identity.make", USER, SAFETY),
    printer("identity.model", USER, SAFETY),
    printer("identity.tags", ASSISTANT, SETUP),
    printer("identity.enabled", USER, SAFETY),
    // Printer: connection
    printer("connection.kind", USER, SAFETY),
    printer("connection.serial_port", USER, SAFETY),
    printer("connection.baud", USER, SAFETY),
    printer("connection.driver", USER, SAFETY),
    printer("connection.host", USER, SAFETY),
    printer("connection.port", USER, SAFETY),
    printer("connection.tls", USER, SAFETY),
    printer("connection.send_mode", USER, SAFETY),
    // Printer: capabilities
    printer("capabilities.firmware", DETECTED, SETUP),
    printer("capabilities.build_volume_mm", DETECTED, SAFETY),
    printer("capabilities.max_nozzle_c", DETECTED, SAFETY),
    printer("capabilities.max_bed_c", DETECTED, SAFETY),
    printer("capabilities.sd_upload", DETECTED, SETUP),
    printer("capabilities.auto_temp_report", DETECTED, SETUP),
    printer("capabilities.filament_sensor", DETECTED, SETUP),
    printer("capabilities.abl", DETECTED, SETUP),
    printer("capabilities.camera", DETECTED, SETUP),
    printer("capabilities.material_slots", DETECTED, SETUP),
    printer("capabilities.firmware_version", DETECTED, SETUP),
    printer("capabilities.machine_type", DETECTED, SETUP),
    printer("capabilities.leveling", DETECTED, SETUP),
    printer("capabilities.mesh_saved", DETECTED, SETUP),
    // Whether a bed heater may be used, like `machine.heated_bed`: a heater
    // fact, so safety (configuration spec: "a heater limit … is safety").
    printer("capabilities.heated_bed", DETECTED, SAFETY),
    printer("capabilities.probe_offset_mm", DETECTED, SETUP),
    printer("capabilities.max_feedrate_mm_s", DETECTED, SETUP),
    printer("capabilities.max_accel_mm_s2", DETECTED, SETUP),
    // Printer: machine profile
    printer("machine.build_volume_mm", USER, SAFETY),
    printer("machine.nozzle_diameter_mm", ASSISTANT, SETUP),
    printer("machine.nozzle_material", ASSISTANT, SETUP),
    printer("machine.extruder", ASSISTANT, SETUP),
    printer("machine.hotend", ASSISTANT, SETUP),
    printer("machine.max_nozzle_c", USER, SAFETY),
    printer("machine.max_bed_c", USER, SAFETY),
    printer("machine.start_gcode", USER, SAFETY),
    printer("machine.end_gcode", USER, SAFETY),
    printer("machine.leveling", ASSISTANT, SETUP),
    printer("machine.probe", ASSISTANT, SETUP),
    printer("machine.mesh_saved", ASSISTANT, SETUP),
    printer("machine.bed_surface", ASSISTANT, SETUP),
    printer("machine.max_speed_mm_s", ASSISTANT, SETUP),
    printer("machine.max_accel_mm_s2", ASSISTANT, SETUP),
    printer("machine.heated_bed", USER, SAFETY),
    printer("machine.catalog_profile", USER, SAFETY),
    // Printer: materials loaded
    printer("materials_loaded", ASSISTANT, SETUP),
    // Printer: calibration
    printer("calibration.fit_clearances_mm", CALIBRATION, SETUP),
    printer("calibration.hole_compensation_mm", CALIBRATION, SETUP),
    printer(CALIBRATION_RANGE_KEY, USER, SAFETY),
    printer("calibration.flow_pct", ASSISTANT, SETUP),
    printer("calibration.e_steps", ASSISTANT, SETUP),
    printer("calibration.shrinkage_pct", ASSISTANT, SETUP),
    printer("calibration.lessons", SYSTEM, SETUP),
    // Printer: safety (user only)
    printer("safety.max_nozzle_c", USER, SAFETY),
    printer("safety.max_bed_c", USER, SAFETY),
    printer("safety.require_bed_clear", USER, SAFETY),
    printer("safety.allowed_remote_actions", USER, SAFETY),
    printer("safety.after_print.cool_down", USER, SAFETY),
    printer("safety.after_print.motors_off", USER, SAFETY),
    printer("safety.on_error", USER, SAFETY),
    printer("safety.max_job_duration_s", USER, SAFETY),
    printer("safety.on_filament_runout", USER, SAFETY),
    printer("safety.raw_gcode_allowed", USER, SAFETY),
    printer("safety.allowed_macros", USER, SAFETY),
    f(
        "command_expiry_s",
        View::Printer,
        INSTALL_PRINTER,
        USER,
        SAFETY,
    ),
    // Printer: approval mode (user only, ADR-0023)
    printer("approval_mode", USER, SAFETY),
    printer("auto_approve.allowed_agents", USER, SAFETY),
    printer("auto_approve.materials", USER, SAFETY),
    printer("auto_approve.max_nozzle_c", USER, SAFETY),
    printer("auto_approve.max_bed_c", USER, SAFETY),
    printer("auto_approve.max_duration_s", USER, SAFETY),
    printer("auto_approve.allowed_hours", USER, SAFETY),
    printer("auto_approve.max_jobs_per_day", USER, SAFETY),
    printer("auto_approve.bed_clear_ack", USER, SAFETY),
    // Printer: local, on the bridge
    f("allow_auto_approve", View::Local, &[], Owner::Local, SAFETY),
    // Printer: camera
    printer("camera.source", ASSISTANT, SETUP),
    printer("camera.url", USER, SAFETY),
    printer("camera.rotation", ASSISTANT, SETUP),
    printer("camera.flip", ASSISTANT, SETUP),
    printer("camera.snapshot_interval_s", ASSISTANT, SETUP),
    printer("camera.timelapse", ASSISTANT, SETUP),
    // Printer: queue and availability
    printer("queue.accept", USER, SAFETY),
    printer("queue.auto_start_next", USER, SAFETY),
    printer("queue.schedule", USER, SAFETY),
    // Printer: maintenance
    printer("maintenance.relevel_every_prints", ASSISTANT, SETUP),
    printer("maintenance.nozzle_hours_reminder", ASSISTANT, SETUP),
    printer("maintenance.prints_since_relevel", SYSTEM, SETUP),
    printer("maintenance.nozzle_hours", SYSTEM, SETUP),
    // Job
    job("job.target", None),
    job("job.material", Some("default_material")),
    job("job.color", None),
    job("job.quality", Some("default_quality")),
    job("job.quantity", None),
    job("job.priority", None),
    job("job.deadline", None),
    job("job.timelapse", Some("camera.timelapse")),
    job("job.notify", None),
];

/// The field with this key.
pub fn field(key: &str) -> Option<&'static FieldSpec> {
    FIELDS.iter().find(|f| f.key == key)
}

/// The class of `key`: its field's, or `safety` for a key that is not a
/// field (configuration spec: "a key missing from them is treated as
/// safety"). Deny by default.
pub fn class_of(key: &str) -> Class {
    field(key).map_or(Class::Safety, |f| f.class)
}

/// May an agent write `key` at all, before bounds and values: a `setup`
/// field owned by `assistant` or `agent_bounded`. Every other key, and a
/// key that is not a field, is refused (`settings_change_refused`).
pub fn agent_may_write(key: &str) -> bool {
    field(key).is_some_and(|f| f.class == Class::Setup && f.owner.agent_may_write())
}

/// The set-up keys the policy reads to decide a start (configuration spec,
/// "Policy-relied set-up keys"): under `auto_approve`, an agent's value of
/// one that no person confirmed makes a start `needs_human`.
pub const POLICY_RELIED_SETUP_KEYS: &[&str] = &["machine.nozzle_diameter_mm", "materials_loaded"];

/// Keys of the `local` fields: never in a server layer or `config.sync`.
pub fn local_fields() -> impl Iterator<Item = &'static str> {
    FIELDS
        .iter()
        .filter(|f| f.owner == Owner::Local)
        .map(|f| f.key)
}

/// The default JSON object of a view.
pub fn view_default(view: View) -> &'static Value {
    static DEFAULTS: OnceLock<[Value; 6]> = OnceLock::new();
    let defaults = DEFAULTS.get_or_init(|| {
        let json = |r: Result<Value, serde_json::Error>| r.expect("a default view serializes");
        [
            json(serde_json::to_value(ResolvedInstall::default())),
            json(serde_json::to_value(ResolvedLocation::default())),
            json(serde_json::to_value(ResolvedBridge::default())),
            json(serde_json::to_value(ResolvedPrinter::default())),
            json(serde_json::to_value(ResolvedJob::default())),
            json(serde_json::to_value(LocalPrinterSettings::default())),
        ]
    });
    &defaults[match view {
        View::Install => 0,
        View::Location => 1,
        View::Bridge => 2,
        View::Printer => 3,
        View::Job => 4,
        View::Local => 5,
    }]
}

/// The value at a dotted path in a JSON object.
pub fn get_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |v, seg| v.get(seg))
}

/// Set the value at a dotted path, creating objects on the way.
pub(crate) fn set_path(value: &mut Value, path: &str, new: Value) {
    let mut node = value;
    let mut segments = path.split('.').peekable();
    while let Some(seg) = segments.next() {
        if !node.is_object() {
            *node = Value::Object(serde_json::Map::new());
        }
        let map = node.as_object_mut().expect("just made an object");
        if segments.peek().is_none() {
            map.insert(seg.to_owned(), new);
            return;
        }
        node = map.entry(seg).or_insert(Value::Null);
    }
}
