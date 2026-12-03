//! The field registry: every settings field with its key, view, owner, the
//! layers that may set it and what it inherits (configuration spec).
//!
//! Types and defaults live in the typed views (`views.rs`); a field's default
//! is the value at its path in its view's `Default`.

use std::sync::OnceLock;

use serde_json::Value;

use crate::owner::{AgentBounds, Owner, Scope, View};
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

const fn f(key: &'static str, view: View, scopes: &'static [Scope], owner: Owner) -> FieldSpec {
    FieldSpec {
        key,
        view,
        scopes,
        owner,
        inherits: None,
    }
}

const fn install(key: &'static str) -> FieldSpec {
    f(key, View::Install, INSTALL, USER)
}

const fn location(key: &'static str) -> FieldSpec {
    f(key, View::Location, LOCATION, USER)
}

const fn bridge(key: &'static str, owner: Owner) -> FieldSpec {
    f(key, View::Bridge, BRIDGE, owner)
}

const fn printer(key: &'static str, owner: Owner) -> FieldSpec {
    f(key, View::Printer, PRINTER, owner)
}

const fn job(key: &'static str, inherits: Option<&'static str>) -> FieldSpec {
    FieldSpec {
        key,
        view: View::Job,
        scopes: JOB,
        owner: JOB_FIELD,
        inherits,
    }
}

/// Every field, grouped as in the configuration spec.
pub static FIELDS: &[FieldSpec] = &[
    // Install
    install("units"),
    install("time_zone"),
    install("default_material"),
    install("default_quality"),
    install("default_approval_mode"),
    install("notifications.windows"),
    install("retention.photos_days"),
    install("retention.gcode_days"),
    // Location
    location("location.name"),
    location("location.icon"),
    f("quiet_hours", View::Printer, LOCATION, USER),
    // Bridge
    bridge("bridge.name", USER),
    bridge("bridge.start_with_windows", USER),
    bridge("bridge.keep_awake", USER),
    bridge("bridge.discovery.enabled", USER),
    bridge("bridge.discovery.networks", USER),
    bridge("bridge.job_cache.path", USER),
    bridge("bridge.job_cache.max_size_gb", USER),
    bridge("bridge.update_channel", USER),
    bridge("bridge.auto_update", USER),
    bridge("bridge.on_server_disconnect", USER),
    bridge("bridge.diagnostics", USER),
    bridge("bridge.version", DETECTED),
    bridge("bridge.os", DETECTED),
    bridge("bridge.connectivity", DETECTED),
    // Printer: identity
    printer("identity.name", USER),
    printer("identity.photo", USER),
    printer("identity.location", USER),
    printer("identity.make", USER),
    printer("identity.model", USER),
    printer("identity.tags", USER),
    printer("identity.enabled", USER),
    // Printer: connection
    printer("connection.kind", USER),
    printer("connection.serial_port", USER),
    printer("connection.baud", USER),
    printer("connection.driver", USER),
    printer("connection.host", USER),
    printer("connection.port", USER),
    printer("connection.send_mode", USER),
    // Printer: capabilities
    printer("capabilities.firmware", DETECTED),
    printer("capabilities.build_volume_mm", DETECTED),
    printer("capabilities.max_nozzle_c", DETECTED),
    printer("capabilities.max_bed_c", DETECTED),
    printer("capabilities.sd_upload", DETECTED),
    printer("capabilities.auto_temp_report", DETECTED),
    printer("capabilities.filament_sensor", DETECTED),
    printer("capabilities.abl", DETECTED),
    printer("capabilities.camera", DETECTED),
    printer("capabilities.material_slots", DETECTED),
    printer("capabilities.firmware_version", DETECTED),
    printer("capabilities.machine_type", DETECTED),
    printer("capabilities.leveling", DETECTED),
    printer("capabilities.mesh_saved", DETECTED),
    printer("capabilities.heated_bed", DETECTED),
    printer("capabilities.probe_offset_mm", DETECTED),
    printer("capabilities.max_feedrate_mm_s", DETECTED),
    printer("capabilities.max_accel_mm_s2", DETECTED),
    // Printer: machine profile
    printer("machine.build_volume_mm", USER),
    printer("machine.nozzle_diameter_mm", USER),
    printer("machine.nozzle_material", USER),
    printer("machine.extruder", USER),
    printer("machine.max_nozzle_c", USER),
    printer("machine.max_bed_c", USER),
    printer("machine.start_gcode", USER),
    printer("machine.end_gcode", USER),
    printer("machine.leveling", USER),
    printer("machine.max_speed_mm_s", USER),
    printer("machine.max_accel_mm_s2", USER),
    printer("machine.heated_bed", USER),
    printer("machine.catalog_profile", USER),
    // Printer: materials loaded
    printer("materials_loaded", USER),
    // Printer: calibration
    printer("calibration.fit_clearances_mm", CALIBRATION),
    printer("calibration.hole_compensation_mm", CALIBRATION),
    printer(CALIBRATION_RANGE_KEY, USER),
    printer("calibration.flow_pct", USER),
    printer("calibration.e_steps", USER),
    printer("calibration.shrinkage_pct", USER),
    printer("calibration.lessons", SYSTEM),
    // Printer: safety (user only)
    printer("safety.max_nozzle_c", USER),
    printer("safety.max_bed_c", USER),
    printer("safety.require_bed_clear", USER),
    printer("safety.allowed_remote_actions", USER),
    printer("safety.after_print.cool_down", USER),
    printer("safety.after_print.motors_off", USER),
    printer("safety.on_error", USER),
    printer("safety.max_job_duration_s", USER),
    printer("safety.on_filament_runout", USER),
    printer("safety.raw_gcode_allowed", USER),
    f("command_expiry_s", View::Printer, INSTALL_PRINTER, USER),
    // Printer: approval mode (user only, ADR-0023)
    printer("approval_mode", USER),
    printer("auto_approve.allowed_agents", USER),
    printer("auto_approve.materials", USER),
    printer("auto_approve.max_nozzle_c", USER),
    printer("auto_approve.max_bed_c", USER),
    printer("auto_approve.max_duration_s", USER),
    printer("auto_approve.allowed_hours", USER),
    printer("auto_approve.bed_clear_ack", USER),
    // Printer: local, on the bridge
    f("allow_auto_approve", View::Local, &[], Owner::Local),
    // Printer: camera
    printer("camera.source", USER),
    printer("camera.url", USER),
    printer("camera.rotation", USER),
    printer("camera.flip", USER),
    printer("camera.snapshot_interval_s", USER),
    printer("camera.timelapse", USER),
    // Printer: queue and availability
    printer("queue.accept", USER),
    printer("queue.auto_start_next", USER),
    printer("queue.schedule", USER),
    // Printer: maintenance
    printer("maintenance.relevel_every_prints", USER),
    printer("maintenance.nozzle_hours_reminder", USER),
    printer("maintenance.prints_since_relevel", SYSTEM),
    printer("maintenance.nozzle_hours", SYSTEM),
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
