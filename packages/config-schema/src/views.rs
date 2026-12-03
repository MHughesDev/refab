//! The resolved views: one typed object per view, with the spec's defaults
//! (`Default`) and range and cross-field checks (`violations`).
//!
//! A view's JSON form is what the server stores after resolving and what
//! `config.sync` carries (`bridge` and each printer's `settings`). Every key
//! is always present; unset optionals are `null`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use refab_protocol::commands::UpdateChannel;
use refab_protocol::{
    AgentId, AutoApproveLimits, DEFAULT_COMMAND_LIFETIME, DriverName, MAX_COMMAND_LIFETIME,
    PrinterId, Timestamp,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::{Refusal, RefusalReason};
use crate::owner::{Actor, View};
use crate::values::*;

/// A range or cross-field rule a view breaks.
pub type Violation = Refusal;

/// A typed resolved view.
pub trait SettingsView: Serialize + DeserializeOwned + Default + JsonSchema {
    /// Which view this is.
    const VIEW: View;

    /// Every range and structural rule the value breaks (empty = valid).
    /// A resolved view or a `config.sync` object that breaks one is refused.
    fn violations(&self) -> Vec<Violation>;

    /// [`Self::violations`] plus the cross-field rules a person's or an
    /// agent's change must not break (caps within the printer's max,
    /// auto-approve limits within the caps). They are not in
    /// [`Self::violations`] because a detected value may move under them;
    /// the effective caps then take the lower value.
    fn change_violations(&self) -> Vec<Violation> {
        self.violations()
    }
}

// ---------------------------------------------------------------- checks

/// Collects violations, with keys in the view's key space.
struct Checker {
    prefix: &'static str,
    out: Vec<Violation>,
}

impl Checker {
    fn new(view: View) -> Self {
        Checker {
            prefix: view.prefix(),
            out: Vec::new(),
        }
    }

    fn fail(&mut self, key: &str, reason: RefusalReason) {
        self.out
            .push(Refusal::new(format!("{}{key}", self.prefix), reason));
    }

    fn invalid(&mut self, key: &str, detail: String) {
        self.fail(key, RefusalReason::InvalidValue(detail));
    }

    fn range<T: PartialOrd + std::fmt::Display + Copy>(&mut self, key: &str, v: T, min: T, max: T) {
        if !(min <= v && v <= max) {
            self.invalid(key, format!("{v} is outside {min}..={max}"));
        }
    }

    fn opt_range<T: PartialOrd + std::fmt::Display + Copy>(
        &mut self,
        key: &str,
        v: Option<T>,
        min: T,
        max: T,
    ) {
        if let Some(v) = v {
            self.range(key, v, min, max);
        }
    }

    fn text(&mut self, key: &str, v: &str, min_len: usize, max_len: usize) {
        let n = v.chars().count();
        let control = max_len < GCODE_MAX && v.chars().any(char::is_control);
        if n < min_len || n > max_len || control {
            self.invalid(
                key,
                format!("expected {min_len} to {max_len} characters without control characters"),
            );
        }
    }

    fn opt_text(&mut self, key: &str, v: &Option<String>, max_len: usize) {
        if let Some(v) = v {
            self.text(key, v, 1, max_len);
        }
    }

    fn list<T: Ord>(&mut self, key: &str, items: &[T], max: usize) {
        let unique: BTreeSet<&T> = items.iter().collect();
        if unique.len() != items.len() {
            self.invalid(key, "duplicate entries".into());
        }
        if items.len() > max {
            self.invalid(key, format!("at most {max} entries"));
        }
    }

    fn window(&mut self, key: &str, start: ClockTime, end: ClockTime) {
        if start == end {
            self.invalid(key, "start and end are equal".into());
        }
    }

    fn volume(&mut self, key: &str, v: &Option<BuildVolume>) {
        if let Some(v) = v {
            for (axis, n) in [("x", v.x), ("y", v.y), ("z", v.z)] {
                self.range(&format!("{key}.{axis}"), n, 1.0, 2000.0);
            }
        }
    }

    /// Per-axis limits: each finite, above 0 and at most `max`.
    fn limits(&mut self, key: &str, v: &Option<AxisLimits>, max: f64) {
        if let Some(l) = v {
            let axes = [
                ("x", Some(l.x)),
                ("y", Some(l.y)),
                ("z", Some(l.z)),
                ("e", l.e),
            ];
            for (axis, n) in axes {
                if let Some(n) = n
                    && !(n > 0.0 && n <= max)
                {
                    self.invalid(
                        &format!("{key}.{axis}"),
                        format!("{n} is outside 0 (exclusive)..={max}"),
                    );
                }
            }
        }
    }

    fn materials(&mut self, key: &str, names: &[String], max: usize) {
        self.list(key, names, max);
        for name in names {
            self.text(key, name, 1, MATERIAL_NAME_MAX);
        }
    }

    fn done(self) -> Vec<Violation> {
        self.out
    }
}

const MATERIAL_NAME_MAX: usize = 32;
const NAME_MAX: usize = 64;
const MAX_NOZZLE_C: u16 = 500;
const MAX_BED_C: u16 = 200;
/// Largest probe offset a printer may report, mm, either way.
const PROBE_OFFSET_MAX_MM: f64 = 500.0;
/// Largest maximum feed rate a printer may report, mm/s.
const MAX_FEEDRATE_MM_S: f64 = 10_000.0;
/// Largest maximum acceleration a printer may report, mm/s².
const MAX_ACCEL_MM_S2: f64 = 1_000_000.0;
const MAX_DURATION_S: u32 = 7 * 24 * 3600;
const GCODE_MAX: usize = 65_536;
/// Upper bound of any calibration value, mm.
pub const CALIBRATION_MAX_MM: f64 = 5.0;
const BAUD_RATES: [u32; 11] = [
    9600, 19200, 38400, 57600, 115_200, 230_400, 250_000, 460_800, 500_000, 921_600, 1_000_000,
];

fn is_ipv4_cidr(s: &str) -> bool {
    let Some((addr, bits)) = s.split_once('/') else {
        return false;
    };
    let octets: Vec<&str> = addr.split('.').collect();
    octets.len() == 4
        && octets
            .iter()
            .all(|o| !o.is_empty() && o.len() <= 3 && o.parse::<u8>().is_ok())
        && bits.parse::<u8>().is_ok_and(|b| b <= 32)
        && !bits.starts_with('+')
}

/// Does a URL carry a user or password (`scheme://user:pass@host`)?
fn url_has_credentials(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

// ---------------------------------------------------------------- install

/// Which events are shown on the PC. The app shows every event while it is
/// open; there is no push and no email (ADR-0028).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Notifications {
    /// Events shown as Windows notifications on the PC.
    pub windows: Vec<NotifyEvent>,
}

/// Retention in days; `null` keeps forever.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Retention {
    /// Photos.
    pub photos_days: Option<u32>,
    /// G-code.
    pub gcode_days: Option<u32>,
}

/// Resolved install settings: the settings for the whole install (ADR-0028).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedInstall {
    /// Length units.
    pub units: Units,
    /// IANA time zone. The server sets it from the PC's time zone at first
    /// start and a person can change it; `null` only if the PC's zone cannot
    /// be read.
    pub time_zone: Option<String>,
    /// Default material for new jobs.
    pub default_material: String,
    /// Default quality for new jobs.
    pub default_quality: Quality,
    /// Approval mode for new printers; only `always_ask` in v0.
    pub default_approval_mode: ApprovalMode,
    /// Events shown on the PC.
    pub notifications: Notifications,
    /// Retention.
    pub retention: Retention,
}

impl Default for ResolvedInstall {
    fn default() -> Self {
        ResolvedInstall {
            units: Units::Mm,
            time_zone: None,
            default_material: "PLA".into(),
            default_quality: Quality::Standard,
            default_approval_mode: ApprovalMode::AlwaysAsk,
            notifications: Notifications {
                windows: NotifyEvent::ALL.to_vec(),
            },
            retention: Retention {
                photos_days: Some(90),
                gcode_days: Some(90),
            },
        }
    }
}

impl SettingsView for ResolvedInstall {
    const VIEW: View = View::Install;

    fn violations(&self) -> Vec<Violation> {
        let mut c = Checker::new(Self::VIEW);
        if let Some(tz) = &self.time_zone {
            let ok = (1..=64).contains(&tz.len())
                && tz
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b));
            if !ok {
                c.invalid("time_zone", "expected an IANA time zone name".into());
            }
        }
        c.text(
            "default_material",
            &self.default_material,
            1,
            MATERIAL_NAME_MAX,
        );
        if self.default_approval_mode != ApprovalMode::AlwaysAsk {
            c.invalid(
                "default_approval_mode",
                "a new printer always starts in always_ask".into(),
            );
        }
        c.list(
            "notifications.windows",
            &self.notifications.windows,
            NotifyEvent::ALL.len(),
        );
        let r = &self.retention;
        for (key, v) in [
            ("retention.photos_days", r.photos_days),
            ("retention.gcode_days", r.gcode_days),
        ] {
            c.opt_range(key, v, 1, 3650);
        }
        c.done()
    }
}

// ---------------------------------------------------------------- location

/// Resolved location settings (keys `location.*`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedLocation {
    /// Name.
    pub name: Option<String>,
    /// Icon name.
    pub icon: Option<String>,
}

impl SettingsView for ResolvedLocation {
    const VIEW: View = View::Location;

    fn violations(&self) -> Vec<Violation> {
        let mut c = Checker::new(Self::VIEW);
        c.opt_text("name", &self.name, NAME_MAX);
        c.opt_text("icon", &self.icon, 32);
        c.done()
    }
}

// ---------------------------------------------------------------- bridge

/// Discovery settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Discovery {
    /// Discovery on.
    pub enabled: bool,
    /// IPv4 CIDR networks to scan; empty = the PC's local networks.
    pub networks: Vec<String>,
}

/// The bridge's local job cache.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobCache {
    /// Folder; `null` = the app's data folder.
    pub path: Option<String>,
    /// Maximum size, GB.
    pub max_size_gb: u16,
}

/// Resolved bridge settings (keys `bridge.*`): the `bridge` object of `config.sync`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedBridge {
    /// Name; `null` shows the PC name.
    pub name: Option<String>,
    /// Start with Windows.
    pub start_with_windows: bool,
    /// Keep the PC awake.
    pub keep_awake: KeepAwake,
    /// Discovery.
    pub discovery: Discovery,
    /// Job cache.
    pub job_cache: JobCache,
    /// Update channel.
    pub update_channel: UpdateChannel,
    /// Auto-update (never mid-print).
    pub auto_update: bool,
    /// What prints do when the bridge loses the server on the PC.
    pub on_server_disconnect: OnServerDisconnect,
    /// Diagnostics level.
    pub diagnostics: Diagnostics,
    /// Bridge version (detected).
    pub version: Option<String>,
    /// Operating system (detected).
    pub os: Option<String>,
    /// Connectivity (detected).
    pub connectivity: Option<String>,
}

impl Default for ResolvedBridge {
    fn default() -> Self {
        ResolvedBridge {
            name: None,
            start_with_windows: true,
            keep_awake: KeepAwake::DuringUsbPrints,
            discovery: Discovery {
                enabled: true,
                networks: Vec::new(),
            },
            job_cache: JobCache {
                path: None,
                max_size_gb: 5,
            },
            update_channel: UpdateChannel::Stable,
            auto_update: true,
            on_server_disconnect: OnServerDisconnect::Continue,
            diagnostics: Diagnostics::Normal,
            version: None,
            os: None,
            connectivity: None,
        }
    }
}

impl SettingsView for ResolvedBridge {
    const VIEW: View = View::Bridge;

    fn violations(&self) -> Vec<Violation> {
        let mut c = Checker::new(Self::VIEW);
        c.opt_text("name", &self.name, NAME_MAX);
        c.list("discovery.networks", &self.discovery.networks, 16);
        for n in &self.discovery.networks {
            if !is_ipv4_cidr(n) {
                c.invalid("discovery.networks", format!("{n:?} is not an IPv4 CIDR"));
            }
        }
        c.opt_text("job_cache.path", &self.job_cache.path, 260);
        c.range("job_cache.max_size_gb", self.job_cache.max_size_gb, 1, 1000);
        c.opt_text("version", &self.version, NAME_MAX);
        c.opt_text("os", &self.os, NAME_MAX);
        c.opt_text("connectivity", &self.connectivity, NAME_MAX);
        c.done()
    }
}

// ---------------------------------------------------------------- printer

/// Printer identity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Identity {
    /// Name.
    pub name: Option<String>,
    /// Photo (file ID or URL).
    pub photo: Option<String>,
    /// Location ID.
    pub location: Option<String>,
    /// Notes about the printer (ADR-0037): data, never an instruction.
    pub notes: Option<String>,
    /// Make, from the template database.
    pub make: Option<String>,
    /// Model, from the template database.
    pub model: Option<String>,
    /// Tags.
    pub tags: Vec<String>,
    /// Enabled.
    pub enabled: bool,
}

/// How the bridge reaches the printer. The access code is a secret and is
/// never a settings field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Connection {
    /// USB or network.
    pub kind: Option<ConnectionKind>,
    /// USB: the serial port, e.g. `COM3`.
    pub serial_port: Option<String>,
    /// USB: baud rate.
    pub baud: Option<u32>,
    /// Network: driver module.
    pub driver: Option<DriverName>,
    /// Network: host name or address.
    pub host: Option<String>,
    /// Network: port.
    pub port: Option<u16>,
    /// Network: `https` with a checked certificate (M2; default `false`).
    #[serde(default)]
    pub tls: bool,
    /// Stream or SD upload.
    pub send_mode: SendMode,
}

/// What the printer reports about itself (detected).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Capabilities {
    /// Firmware name and version.
    pub firmware: Option<String>,
    /// Build volume.
    pub build_volume_mm: Option<BuildVolume>,
    /// Hottest nozzle temperature it reports, °C.
    pub max_nozzle_c: Option<u16>,
    /// Hottest bed temperature it reports, °C.
    pub max_bed_c: Option<u16>,
    /// Can store a file on its SD card or storage.
    pub sd_upload: bool,
    /// Reports temperatures on its own.
    pub auto_temp_report: bool,
    /// Has a filament sensor.
    pub filament_sensor: bool,
    /// Has automatic bed levelling.
    pub abl: bool,
    /// Has a camera.
    pub camera: bool,
    /// Material slots.
    pub material_slots: u8,
    /// Firmware version alone.
    pub firmware_version: Option<String>,
    /// The machine type the firmware names.
    pub machine_type: Option<String>,
    /// Bed levelling in the firmware: `none`, `abl` or `mesh` (never
    /// `manual`, which cannot be detected).
    pub leveling: Option<Leveling>,
    /// A levelling mesh is stored.
    pub mesh_saved: Option<bool>,
    /// Has a heated bed (`true` only; silence is `null`).
    pub heated_bed: Option<bool>,
    /// The probe's offset from the nozzle, mm.
    pub probe_offset_mm: Option<ProbeOffset>,
    /// Maximum feed rates, mm/s.
    pub max_feedrate_mm_s: Option<AxisLimits>,
    /// Maximum accelerations, mm/s².
    pub max_accel_mm_s2: Option<AxisLimits>,
}

/// The machine profile (user, pre-filled from the template).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Machine {
    /// Build volume.
    pub build_volume_mm: Option<BuildVolume>,
    /// Nozzle diameter, mm.
    pub nozzle_diameter_mm: Option<f64>,
    /// Nozzle material.
    pub nozzle_material: Option<String>,
    /// Extruder type.
    pub extruder: Option<Extruder>,
    /// The hotend, e.g. `stock MK8`, `E3D V6` (ADR-0037).
    pub hotend: Option<String>,
    /// Max nozzle temperature, °C.
    pub max_nozzle_c: Option<u16>,
    /// Max bed temperature, °C.
    pub max_bed_c: Option<u16>,
    /// Start G-code.
    pub start_gcode: Option<String>,
    /// End G-code.
    pub end_gcode: Option<String>,
    /// Levelling mode.
    pub leveling: Option<Leveling>,
    /// The bed probe (ADR-0037).
    pub probe: Option<Probe>,
    /// Whether a mesh is saved on the printer, as recorded (ADR-0033,
    /// ADR-0037): a record; no set-up change sends a command.
    pub mesh_saved: Option<bool>,
    /// The bed surface, e.g. `textured PEI`, `glass` (ADR-0037).
    pub bed_surface: Option<String>,
    /// Max speed, mm/s.
    pub max_speed_mm_s: Option<u16>,
    /// Max acceleration, mm/s².
    pub max_accel_mm_s2: Option<u32>,
    /// Has a heated bed.
    pub heated_bed: Option<bool>,
    /// The catalog profile the person picked, with its values.
    pub catalog_profile: Option<CatalogProfile>,
}

/// Calibration values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Calibration {
    /// Fit clearances per material (`agent_bounded`).
    pub fit_clearances_mm: BTreeMap<String, FitClearance>,
    /// Hole compensation per material, mm (`agent_bounded`).
    pub hole_compensation_mm: BTreeMap<String, f64>,
    /// The range within which an agent may write calibration values (user).
    pub agent_range_mm: MmRange,
    /// Flow, percent.
    pub flow_pct: Option<u16>,
    /// Extruder steps per mm.
    pub e_steps: Option<f64>,
    /// Shrinkage, percent.
    pub shrinkage_pct: Option<f64>,
    /// Lessons from test prints (system).
    pub lessons: Vec<String>,
}

/// What happens after a print.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AfterPrint {
    /// Turn the heaters off.
    pub cool_down: bool,
    /// Turn the motors off.
    pub motors_off: bool,
}

/// Safety settings (user only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Safety {
    /// Nozzle temperature cap, °C; `null` = the printer's max.
    pub max_nozzle_c: Option<u16>,
    /// Bed temperature cap, °C; `null` = the printer's max.
    pub max_bed_c: Option<u16>,
    /// A person confirms the bed is clear before a remote start.
    pub require_bed_clear: bool,
    /// Allowed remote actions (stop-direction ones are always allowed).
    pub allowed_remote_actions: Vec<RemoteAction>,
    /// After a print.
    pub after_print: AfterPrint,
    /// On a printer error or a lost printer.
    pub on_error: FaultResponse,
    /// Longest job that may start without an explicit ask, s.
    pub max_job_duration_s: u32,
    /// On a filament runout.
    pub on_filament_runout: FaultResponse,
    /// Raw G-code allowed.
    pub raw_gcode_allowed: bool,
    /// Klipper extended commands and macros a job file or raw line may call
    /// beyond the gate's own list, by name (G-07, ADR-0050). Their
    /// temperature-like parameters are still checked against the caps.
    #[serde(default)]
    pub allowed_macros: Vec<String>,
}

/// Most names in `safety.allowed_macros`.
pub const MAX_ALLOWED_MACROS: usize = 64;

/// Longest name in `safety.allowed_macros`.
pub const MACRO_NAME_MAX: usize = 64;

/// Is `name` a valid `safety.allowed_macros` entry: 1–64 characters from
/// ASCII letters, digits and `_`, starting with a letter or `_` (the form
/// of a Klipper command name).
pub fn valid_macro_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    name.len() <= MACRO_NAME_MAX
        && (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Auto-approve limits (user only, ADR-0023).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AutoApprove {
    /// Agents auto-approved on this printer.
    pub allowed_agents: Vec<AgentId>,
    /// Materials auto-approved; empty = none.
    pub materials: Vec<String>,
    /// Max nozzle temperature, °C; `null` = up to the cap.
    pub max_nozzle_c: Option<u16>,
    /// Max bed temperature, °C; `null` = up to the cap.
    pub max_bed_c: Option<u16>,
    /// Max print duration, s; `null` = up to `safety.max_job_duration_s`.
    pub max_duration_s: Option<u32>,
    /// Hours in which starts are auto-approved; `null` = any time.
    pub allowed_hours: Option<TimeWindow>,
    /// Most standing starts on this printer in any 24 hours (M2,
    /// ADR-0047): 1–100, never `null`.
    #[serde(default = "default_max_jobs_per_day")]
    pub max_jobs_per_day: u32,
    /// The standing bed-clear acknowledgment.
    pub bed_clear_ack: Option<BedClearAck>,
}

/// `auto_approve.max_jobs_per_day` by default.
pub const DEFAULT_MAX_JOBS_PER_DAY: u32 = 5;

/// The largest `auto_approve.max_jobs_per_day`.
pub const MAX_JOBS_PER_DAY: u32 = 100;

/// How long a standing bed-clear acknowledgment holds, s: 7 days
/// (ADR-0047).
pub const ACK_LIFETIME_S: i64 = 7 * 24 * 3600;

fn default_max_jobs_per_day() -> u32 {
    DEFAULT_MAX_JOBS_PER_DAY
}

impl AutoApprove {
    /// The acknowledgment, if there is one and it is less than 7 days old
    /// at `now` (ADR-0047). One dated in the future does not hold either.
    pub fn current_ack(&self, now: Timestamp) -> Option<&BedClearAck> {
        self.bed_clear_ack.as_ref().filter(|a| ack_current(a, now))
    }
}

/// Is `ack` less than 7 days old at `now` (and not dated after `now`)?
pub fn ack_current(ack: &BedClearAck, now: Timestamp) -> bool {
    let age = now.unix_seconds() - ack.at.unix_seconds();
    (0..ACK_LIFETIME_S).contains(&age)
}

/// Camera settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Camera {
    /// Source.
    pub source: CameraSource,
    /// Stream URL, without credentials.
    pub url: Option<String>,
    /// Rotation: 0, 90, 180 or 270.
    pub rotation: u16,
    /// Mirror the image.
    pub flip: bool,
    /// Snapshot interval, s.
    pub snapshot_interval_s: u32,
    /// Record timelapses.
    pub timelapse: bool,
}

/// Queue and availability.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Queue {
    /// Accept queued jobs.
    pub accept: QueueAccept,
    /// Start the next job on its own.
    pub auto_start_next: bool,
    /// Hours in which jobs may start; `null` = any time.
    pub schedule: Option<TimeWindow>,
}

/// Maintenance reminders and counters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Maintenance {
    /// Remind to relevel every N prints (user).
    pub relevel_every_prints: Option<u32>,
    /// Remind after N nozzle hours (user).
    pub nozzle_hours_reminder: Option<u32>,
    /// Prints since the last relevel (system).
    pub prints_since_relevel: u32,
    /// Nozzle hours (system).
    pub nozzle_hours: u32,
}

/// Resolved settings of one printer: its `settings` object in `config.sync`.
/// Never contains a `local` field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedPrinter {
    /// Identity.
    pub identity: Identity,
    /// Connection.
    pub connection: Connection,
    /// Capabilities (detected).
    pub capabilities: Capabilities,
    /// Machine profile.
    pub machine: Machine,
    /// Materials loaded.
    pub materials_loaded: Vec<LoadedMaterial>,
    /// Calibration.
    pub calibration: Calibration,
    /// Safety (user only).
    pub safety: Safety,
    /// Command expiry, s (1–600; ADR-0016).
    pub command_expiry_s: u32,
    /// Approval mode (user only).
    pub approval_mode: ApprovalMode,
    /// Auto-approve limits (user only).
    pub auto_approve: AutoApprove,
    /// Camera.
    pub camera: Camera,
    /// Queue and availability.
    pub queue: Queue,
    /// Maintenance.
    pub maintenance: Maintenance,
    /// Quiet hours of the printer's location.
    pub quiet_hours: Option<QuietHours>,
}

impl Default for ResolvedPrinter {
    fn default() -> Self {
        ResolvedPrinter {
            identity: Identity {
                name: None,
                photo: None,
                location: None,
                notes: None,
                make: None,
                model: None,
                tags: Vec::new(),
                enabled: true,
            },
            connection: Connection {
                kind: None,
                serial_port: None,
                baud: None,
                driver: None,
                host: None,
                port: None,
                tls: false,
                send_mode: SendMode::Stream,
            },
            capabilities: Capabilities {
                firmware: None,
                build_volume_mm: None,
                max_nozzle_c: None,
                max_bed_c: None,
                sd_upload: false,
                auto_temp_report: false,
                filament_sensor: false,
                abl: false,
                camera: false,
                material_slots: 1,
                firmware_version: None,
                machine_type: None,
                leveling: None,
                mesh_saved: None,
                heated_bed: None,
                probe_offset_mm: None,
                max_feedrate_mm_s: None,
                max_accel_mm_s2: None,
            },
            machine: Machine {
                build_volume_mm: None,
                nozzle_diameter_mm: None,
                nozzle_material: None,
                extruder: None,
                hotend: None,
                max_nozzle_c: None,
                max_bed_c: None,
                start_gcode: None,
                end_gcode: None,
                leveling: None,
                probe: None,
                mesh_saved: None,
                bed_surface: None,
                max_speed_mm_s: None,
                max_accel_mm_s2: None,
                heated_bed: None,
                catalog_profile: None,
            },
            materials_loaded: Vec::new(),
            calibration: Calibration {
                fit_clearances_mm: BTreeMap::new(),
                hole_compensation_mm: BTreeMap::new(),
                agent_range_mm: MmRange {
                    min_mm: 0.0,
                    max_mm: 1.0,
                },
                flow_pct: None,
                e_steps: None,
                shrinkage_pct: None,
                lessons: Vec::new(),
            },
            safety: Safety {
                max_nozzle_c: None,
                max_bed_c: None,
                require_bed_clear: true,
                allowed_remote_actions: RemoteAction::ALL.to_vec(),
                after_print: AfterPrint {
                    cool_down: true,
                    motors_off: true,
                },
                on_error: FaultResponse::PauseAndNotify,
                max_job_duration_s: 8 * 3600,
                on_filament_runout: FaultResponse::PauseAndNotify,
                raw_gcode_allowed: false,
                allowed_macros: Vec::new(),
            },
            command_expiry_s: DEFAULT_COMMAND_LIFETIME.as_secs() as u32,
            approval_mode: ApprovalMode::AlwaysAsk,
            auto_approve: AutoApprove {
                allowed_agents: Vec::new(),
                materials: Vec::new(),
                max_nozzle_c: None,
                max_bed_c: None,
                max_duration_s: None,
                allowed_hours: None,
                max_jobs_per_day: DEFAULT_MAX_JOBS_PER_DAY,
                bed_clear_ack: None,
            },
            camera: Camera {
                source: CameraSource::None,
                url: None,
                rotation: 0,
                flip: false,
                snapshot_interval_s: 30,
                timelapse: false,
            },
            queue: Queue {
                accept: QueueAccept::Yes,
                auto_start_next: false,
                schedule: None,
            },
            maintenance: Maintenance {
                relevel_every_prints: None,
                nozzle_hours_reminder: None,
                prints_since_relevel: 0,
                nozzle_hours: 0,
            },
            quiet_hours: None,
        }
    }
}

fn min_known(values: &[Option<u16>]) -> Option<u16> {
    values.iter().flatten().copied().min()
}

/// Longest command lifetime a stored value can give, s (ADR-0016).
pub const MAX_COMMAND_EXPIRY_S: u32 = MAX_COMMAND_LIFETIME.as_secs() as u32;

impl ResolvedPrinter {
    /// The printer's own max nozzle temperature: the lower of the machine
    /// profile and the detected capability, where known.
    pub fn printer_max_nozzle_c(&self) -> Option<u16> {
        min_known(&[self.machine.max_nozzle_c, self.capabilities.max_nozzle_c])
    }

    /// The printer's own max bed temperature (see [`Self::printer_max_nozzle_c`]).
    pub fn printer_max_bed_c(&self) -> Option<u16> {
        min_known(&[self.machine.max_bed_c, self.capabilities.max_bed_c])
    }

    /// The effective nozzle cap: the person's value (`safety.max_nozzle_c`
    /// and `machine.max_nozzle_c`, the lower where both are set), lowered by
    /// the printer's detected max where known. A detected max only lowers a
    /// cap (ADR-0045): with no person's value the cap is `None`, unknown,
    /// and heating is refused, whatever the printer reports.
    pub fn nozzle_cap_c(&self) -> Option<u16> {
        let person = min_known(&[self.safety.max_nozzle_c, self.machine.max_nozzle_c])?;
        min_known(&[Some(person), self.capabilities.max_nozzle_c])
    }

    /// The effective bed cap (see [`Self::nozzle_cap_c`]).
    pub fn bed_cap_c(&self) -> Option<u16> {
        let person = min_known(&[self.safety.max_bed_c, self.machine.max_bed_c])?;
        min_known(&[Some(person), self.capabilities.max_bed_c])
    }

    /// The lifetime of commands to this printer, never over 600 s.
    pub fn command_lifetime(&self) -> Duration {
        Duration::from_secs(u64::from(
            self.command_expiry_s.clamp(1, MAX_COMMAND_EXPIRY_S),
        ))
    }

    /// Auto-approve is in effect only when the server's mode and the bridge's
    /// local opt-in are both on (ADR-0023).
    pub fn auto_approve_in_effect(&self, local: &LocalPrinterSettings) -> bool {
        self.approval_mode == ApprovalMode::AutoApprove
            && self.auto_approve.bed_clear_ack.is_some()
            && local.allow_auto_approve
    }

    /// The limits a `standing` approval for `agent` would carry, with every
    /// `null` limit replaced by the cap it stands for and every limit
    /// clamped to the effective caps. `None` when the printer is not in
    /// `auto_approve`, has no acknowledgment, the agent is not allowed, or a
    /// temperature cap is unknown: then the start needs a person.
    pub fn standing_limits(&self, agent: &AgentId) -> Option<AutoApproveLimits> {
        let a = &self.auto_approve;
        if self.approval_mode != ApprovalMode::AutoApprove
            || a.bed_clear_ack.is_none()
            || !a.allowed_agents.contains(agent)
        {
            return None;
        }
        let nozzle_cap = self.nozzle_cap_c()?;
        let bed_cap = self.bed_cap_c()?;
        let max_duration = self.safety.max_job_duration_s;
        Some(AutoApproveLimits {
            agent_id: agent.clone(),
            materials: a.materials.clone(),
            max_nozzle_c: a.max_nozzle_c.map_or(nozzle_cap, |v| v.min(nozzle_cap)),
            max_bed_c: a.max_bed_c.map_or(bed_cap, |v| v.min(bed_cap)),
            max_duration_s: a
                .max_duration_s
                .map_or(max_duration, |v| v.min(max_duration)),
        })
    }

    /// The acknowledgment is present exactly while auto-approve is on.
    fn ack_rule(&self, c: &mut Checker) {
        match (self.approval_mode, &self.auto_approve.bed_clear_ack) {
            (ApprovalMode::AutoApprove, None) => {
                c.fail("auto_approve.bed_clear_ack", RefusalReason::AckRequired)
            }
            (ApprovalMode::AlwaysAsk, Some(_)) => c.fail(
                "auto_approve.bed_clear_ack",
                RefusalReason::AckMismatch(
                    "the acknowledgment is kept only while auto-approve is on",
                ),
            ),
            _ => {}
        }
    }

    /// Caps within the printer's max; auto-approve limits within the caps
    /// and the duration maximum.
    fn cap_rules(&self, c: &mut Checker) {
        let s = &self.safety;
        for (key, cap, max) in [
            (
                "safety.max_nozzle_c",
                s.max_nozzle_c,
                self.printer_max_nozzle_c(),
            ),
            ("safety.max_bed_c", s.max_bed_c, self.printer_max_bed_c()),
        ] {
            if let (Some(cap), Some(max)) = (cap, max)
                && cap > max
            {
                c.fail(
                    key,
                    RefusalReason::OverTempCap {
                        value_c: cap,
                        cap_c: max,
                    },
                );
            }
        }
        let a = &self.auto_approve;
        for (key, limit, cap) in [
            (
                "auto_approve.max_nozzle_c",
                a.max_nozzle_c,
                self.nozzle_cap_c(),
            ),
            ("auto_approve.max_bed_c", a.max_bed_c, self.bed_cap_c()),
        ] {
            if let (Some(limit), Some(cap)) = (limit, cap)
                && limit > cap
            {
                c.fail(
                    key,
                    RefusalReason::OverTempCap {
                        value_c: limit,
                        cap_c: cap,
                    },
                );
            }
        }
        if let Some(d) = a.max_duration_s
            && d > s.max_job_duration_s
        {
            c.fail(
                "auto_approve.max_duration_s",
                RefusalReason::OverMaxDuration {
                    value_s: d,
                    max_s: s.max_job_duration_s,
                },
            );
        }
    }
}

impl SettingsView for ResolvedPrinter {
    const VIEW: View = View::Printer;

    fn violations(&self) -> Vec<Violation> {
        let mut c = Checker::new(Self::VIEW);

        let i = &self.identity;
        c.opt_text("identity.name", &i.name, NAME_MAX);
        c.opt_text("identity.photo", &i.photo, 2048);
        c.opt_text("identity.location", &i.location, NAME_MAX);
        c.opt_text("identity.notes", &i.notes, 2000);
        c.opt_text("identity.make", &i.make, NAME_MAX);
        c.opt_text("identity.model", &i.model, NAME_MAX);
        c.list("identity.tags", &i.tags, 32);
        for t in &i.tags {
            c.text("identity.tags", t, 1, 32);
        }

        let k = &self.connection;
        c.opt_text("connection.serial_port", &k.serial_port, NAME_MAX);
        if let Some(b) = k.baud
            && !BAUD_RATES.contains(&b)
        {
            c.invalid(
                "connection.baud",
                format!("{b} is not a supported baud rate"),
            );
        }
        c.opt_text("connection.host", &k.host, 253);
        c.opt_range("connection.port", k.port, 1, u16::MAX);

        let p = &self.capabilities;
        c.opt_text("capabilities.firmware", &p.firmware, 128);
        c.volume("capabilities.build_volume_mm", &p.build_volume_mm);
        c.opt_range("capabilities.max_nozzle_c", p.max_nozzle_c, 0, MAX_NOZZLE_C);
        c.opt_range("capabilities.max_bed_c", p.max_bed_c, 0, MAX_BED_C);
        c.range("capabilities.material_slots", p.material_slots, 1, 16);
        c.opt_text("capabilities.firmware_version", &p.firmware_version, 64);
        c.opt_text("capabilities.machine_type", &p.machine_type, NAME_MAX);
        if p.leveling == Some(Leveling::Manual) {
            c.invalid(
                "capabilities.leveling",
                "manual levelling cannot be detected".into(),
            );
        }
        if let Some(o) = &p.probe_offset_mm {
            let key = "capabilities.probe_offset_mm";
            c.opt_range(
                &format!("{key}.x"),
                o.x,
                -PROBE_OFFSET_MAX_MM,
                PROBE_OFFSET_MAX_MM,
            );
            c.opt_range(
                &format!("{key}.y"),
                o.y,
                -PROBE_OFFSET_MAX_MM,
                PROBE_OFFSET_MAX_MM,
            );
            c.range(
                &format!("{key}.z"),
                o.z,
                -PROBE_OFFSET_MAX_MM,
                PROBE_OFFSET_MAX_MM,
            );
        }
        c.limits(
            "capabilities.max_feedrate_mm_s",
            &p.max_feedrate_mm_s,
            MAX_FEEDRATE_MM_S,
        );
        c.limits(
            "capabilities.max_accel_mm_s2",
            &p.max_accel_mm_s2,
            MAX_ACCEL_MM_S2,
        );

        let m = &self.machine;
        c.volume("machine.build_volume_mm", &m.build_volume_mm);
        c.opt_range("machine.nozzle_diameter_mm", m.nozzle_diameter_mm, 0.1, 2.0);
        c.opt_text("machine.nozzle_material", &m.nozzle_material, 32);
        c.opt_text("machine.hotend", &m.hotend, 64);
        c.opt_text("machine.bed_surface", &m.bed_surface, 64);
        c.opt_range("machine.max_nozzle_c", m.max_nozzle_c, 0, MAX_NOZZLE_C);
        c.opt_range("machine.max_bed_c", m.max_bed_c, 0, MAX_BED_C);
        c.opt_text("machine.start_gcode", &m.start_gcode, GCODE_MAX);
        c.opt_text("machine.end_gcode", &m.end_gcode, GCODE_MAX);
        c.opt_range("machine.max_speed_mm_s", m.max_speed_mm_s, 1, 2000);
        c.opt_range("machine.max_accel_mm_s2", m.max_accel_mm_s2, 1, 100_000);
        if let Some(cat) = &m.catalog_profile {
            let key = "machine.catalog_profile";
            let id_ok = (1..=64).contains(&cat.id.len())
                && cat
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b));
            if !id_ok {
                c.invalid(
                    &format!("{key}.id"),
                    "expected 1 to 64 of a-z, 0-9, _, . and -".into(),
                );
            }
            c.text(&format!("{key}.name"), &cat.name, 1, NAME_MAX);
            c.volume(&format!("{key}.build_volume_mm"), &cat.build_volume_mm);
            c.opt_range(
                &format!("{key}.nozzle_diameter_mm"),
                cat.nozzle_diameter_mm,
                0.1,
                2.0,
            );
            c.opt_text(&format!("{key}.nozzle_material"), &cat.nozzle_material, 32);
            c.opt_range(
                &format!("{key}.max_nozzle_c"),
                cat.max_nozzle_c,
                0,
                MAX_NOZZLE_C,
            );
            c.opt_range(&format!("{key}.max_bed_c"), cat.max_bed_c, 0, MAX_BED_C);
            c.opt_range(
                &format!("{key}.max_speed_mm_s"),
                cat.max_speed_mm_s,
                1,
                2000,
            );
            c.opt_range(
                &format!("{key}.max_accel_mm_s2"),
                cat.max_accel_mm_s2,
                1,
                100_000,
            );
        }

        if self.materials_loaded.len() > 16 {
            c.invalid("materials_loaded", "at most 16 slots".into());
        }
        let slots: BTreeSet<u8> = self.materials_loaded.iter().map(|l| l.slot).collect();
        if slots.len() != self.materials_loaded.len() {
            c.invalid("materials_loaded", "duplicate slots".into());
        }
        for l in &self.materials_loaded {
            c.text("materials_loaded", &l.material, 1, MATERIAL_NAME_MAX);
            c.opt_text("materials_loaded", &l.color, 32);
            c.opt_text("materials_loaded", &l.brand, 32);
        }

        let cal = &self.calibration;
        if cal.fit_clearances_mm.len() > 64 || cal.hole_compensation_mm.len() > 64 {
            c.invalid("calibration", "at most 64 materials".into());
        }
        for (material, f) in &cal.fit_clearances_mm {
            c.text(
                "calibration.fit_clearances_mm",
                material,
                1,
                MATERIAL_NAME_MAX,
            );
            for v in [f.press_mm, f.snug_mm, f.sliding_mm] {
                c.range("calibration.fit_clearances_mm", v, 0.0, CALIBRATION_MAX_MM);
            }
        }
        for (material, v) in &cal.hole_compensation_mm {
            c.text(
                "calibration.hole_compensation_mm",
                material,
                1,
                MATERIAL_NAME_MAX,
            );
            c.range(
                "calibration.hole_compensation_mm",
                *v,
                0.0,
                CALIBRATION_MAX_MM,
            );
        }
        let r = cal.agent_range_mm;
        if !(0.0 <= r.min_mm && r.min_mm <= r.max_mm && r.max_mm <= CALIBRATION_MAX_MM) {
            c.invalid(
                "calibration.agent_range_mm",
                format!("expected 0 <= min_mm <= max_mm <= {CALIBRATION_MAX_MM}"),
            );
        }
        c.opt_range("calibration.flow_pct", cal.flow_pct, 50, 150);
        c.opt_range("calibration.e_steps", cal.e_steps, 1.0, 10_000.0);
        c.opt_range("calibration.shrinkage_pct", cal.shrinkage_pct, 0.0, 5.0);
        if cal.lessons.len() > 200 {
            c.invalid("calibration.lessons", "at most 200 entries".into());
        }
        for l in &cal.lessons {
            c.text("calibration.lessons", l, 1, 500);
        }

        let s = &self.safety;
        c.opt_range("safety.max_nozzle_c", s.max_nozzle_c, 0, MAX_NOZZLE_C);
        c.opt_range("safety.max_bed_c", s.max_bed_c, 0, MAX_BED_C);
        c.list(
            "safety.allowed_remote_actions",
            &s.allowed_remote_actions,
            5,
        );
        c.range(
            "safety.max_job_duration_s",
            s.max_job_duration_s,
            60,
            MAX_DURATION_S,
        );
        // Compared case-insensitively by the gate, so unique that way too.
        let upper: Vec<String> = s
            .allowed_macros
            .iter()
            .map(|n| n.to_ascii_uppercase())
            .collect();
        c.list("safety.allowed_macros", &upper, MAX_ALLOWED_MACROS);
        if !s.allowed_macros.iter().all(|n| valid_macro_name(n)) {
            c.invalid(
                "safety.allowed_macros",
                format!(
                    "each name 1 to {MACRO_NAME_MAX} characters from letters, digits and _, not starting with a digit"
                ),
            );
        }

        c.range(
            "command_expiry_s",
            self.command_expiry_s,
            1,
            MAX_COMMAND_EXPIRY_S,
        );

        let a = &self.auto_approve;
        c.list("auto_approve.allowed_agents", &a.allowed_agents, 32);
        c.materials("auto_approve.materials", &a.materials, 32);
        c.opt_range("auto_approve.max_nozzle_c", a.max_nozzle_c, 0, MAX_NOZZLE_C);
        c.opt_range("auto_approve.max_bed_c", a.max_bed_c, 0, MAX_BED_C);
        c.opt_range(
            "auto_approve.max_duration_s",
            a.max_duration_s,
            60,
            MAX_DURATION_S,
        );
        if let Some(w) = a.allowed_hours {
            c.window("auto_approve.allowed_hours", w.start, w.end);
        }
        c.range(
            "auto_approve.max_jobs_per_day",
            a.max_jobs_per_day,
            1,
            MAX_JOBS_PER_DAY,
        );

        let cam = &self.camera;
        if let Some(url) = &cam.url {
            c.text("camera.url", url, 1, 2048);
            if url_has_credentials(url) {
                c.invalid(
                    "camera.url",
                    "a URL with a user or password is a secret, not a setting".into(),
                );
            }
        }
        if ![0, 90, 180, 270].contains(&cam.rotation) {
            c.invalid("camera.rotation", "expected 0, 90, 180 or 270".into());
        }
        c.range(
            "camera.snapshot_interval_s",
            cam.snapshot_interval_s,
            5,
            3600,
        );

        if let Some(w) = self.queue.schedule {
            c.window("queue.schedule", w.start, w.end);
        }
        let mt = &self.maintenance;
        c.opt_range(
            "maintenance.relevel_every_prints",
            mt.relevel_every_prints,
            1,
            10_000,
        );
        c.opt_range(
            "maintenance.nozzle_hours_reminder",
            mt.nozzle_hours_reminder,
            1,
            100_000,
        );
        if let Some(q) = self.quiet_hours {
            c.window("quiet_hours", q.start, q.end);
        }

        self.ack_rule(&mut c);
        c.done()
    }

    fn change_violations(&self) -> Vec<Violation> {
        let mut c = Checker::new(Self::VIEW);
        self.cap_rules(&mut c);
        let mut out = self.violations();
        out.extend(c.done());
        out
    }
}

// ---------------------------------------------------------------- job

/// Resolved job settings (keys `job.*`). Never holds a safety field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedJob {
    /// Target printer; `null` = routing picks one.
    pub target: Option<PrinterId>,
    /// Material (inherits `default_material`).
    pub material: String,
    /// Colour.
    pub color: Option<String>,
    /// Quality (inherits `default_quality`).
    pub quality: Quality,
    /// Copies.
    pub quantity: u16,
    /// Priority.
    pub priority: Priority,
    /// Deadline.
    pub deadline: Option<Timestamp>,
    /// Record a timelapse (inherits `camera.timelapse`).
    pub timelapse: bool,
    /// Notify when done.
    pub notify: bool,
}

impl Default for ResolvedJob {
    fn default() -> Self {
        ResolvedJob {
            target: None,
            material: "PLA".into(),
            color: None,
            quality: Quality::Standard,
            quantity: 1,
            priority: Priority::Normal,
            deadline: None,
            timelapse: false,
            notify: true,
        }
    }
}

impl SettingsView for ResolvedJob {
    const VIEW: View = View::Job;

    fn violations(&self) -> Vec<Violation> {
        let mut c = Checker::new(Self::VIEW);
        c.text("material", &self.material, 1, MATERIAL_NAME_MAX);
        c.opt_text("color", &self.color, 32);
        c.range("quantity", self.quantity, 1, 1000);
        c.done()
    }
}

// ---------------------------------------------------------------- local

/// Bridge-local settings of one printer (owner `local`, ADR-0023). Stored on
/// the bridge, set only in the tray on the PC, reported to the server
/// read-only and never part of a server layer or `config.sync`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LocalPrinterSettings {
    /// "Allow auto-approve" ticked on this PC (default off).
    pub allow_auto_approve: bool,
}

impl LocalPrinterSettings {
    /// Tick or untick "Allow auto-approve". Only the tray UI on the PC may.
    pub fn set_allow_auto_approve(&mut self, actor: &Actor, on: bool) -> Result<(), Refusal> {
        if *actor != Actor::LocalTray {
            return Err(Refusal::new("allow_auto_approve", RefusalReason::LocalOnly));
        }
        self.allow_auto_approve = on;
        Ok(())
    }
}

impl SettingsView for LocalPrinterSettings {
    const VIEW: View = View::Local;

    fn violations(&self) -> Vec<Violation> {
        Vec::new()
    }
}
