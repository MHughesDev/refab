//! Payloads of the messages the bridge sends to the cloud (B → C).
//!
//! Field tables: `docs/specs/bridge-hub-protocol.md`, "Payloads (v0)".

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::commands::QueryName;
use crate::ids::{DriverName, JobId, MessageId, PrinterId, Sha256Hex};
use crate::time::Timestamp;

#[cfg(test)]
use proptest_derive::Arbitrary;

/// `hello`: sent first on every connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Hello {
    /// Bridge application version.
    pub bridge_version: String,
    /// Operating system and version.
    pub os: String,
    /// What this bridge can do, e.g. `usb`, `network`, `camera`.
    pub capabilities: Vec<String>,
}

/// `ping`: heartbeat, every 20 s. The hub answers with `pong`.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Ping {}

/// Why a print is paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// Paused by a `job.pause` command.
    Command,
    /// Fault: filament runout.
    Runout,
    /// Fault: thermal warning.
    Thermal,
    /// Fault: printer error.
    Error,
    /// Fault: failed-print detection.
    FailedPrint,
    /// Fault: a USB print interrupted by a bridge restart or sleep.
    Interrupted,
    /// Fault: paused on the printer itself (its screen or button); someone may
    /// be working at the bed, so a remote resume needs a person.
    Panel,
}

impl PauseReason {
    /// A fault pause: resuming needs a `human` approval token (gate rule 8).
    pub fn is_fault(self) -> bool {
        !matches!(self, PauseReason::Command)
    }
}

/// Normalized printer state (printer driver interface `PrinterState`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrinterState {
    /// Not reachable.
    Offline,
    /// Ready for a job.
    Idle,
    /// Getting a job ready (upload, heating before the first layer).
    Preparing,
    /// Printing.
    Printing,
    /// Paused.
    Paused {
        /// Why it is paused.
        reason: PauseReason,
    },
    /// Finishing (cool-down, end G-code).
    Finishing,
    /// In an error state.
    Error {
        /// Driver error code.
        code: String,
        /// Human-readable message.
        message: String,
    },
    /// Busy with something else (e.g. homing, cooling).
    Busy,
}

/// A heater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum Heater {
    /// A hot end; `index` picks which one.
    Nozzle,
    /// The heated bed.
    Bed,
    /// The heated chamber.
    Chamber,
}

pub(crate) fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// One temperature reading.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct TempReading {
    /// Which heater.
    pub heater: Heater,
    /// Heater index for printers with several (default 0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub index: u8,
    /// Measured temperature, °C.
    pub actual_c: f64,
    /// Target temperature, °C.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_c: Option<f64>,
}

/// `printer.telemetry`: temperatures and progress (about once a second while printing).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Telemetry {
    /// Current temperatures.
    pub temps: Vec<TempReading>,
    /// Job progress, 0 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_pct: Option<f64>,
    /// Current layer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// Estimated seconds remaining.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta_s: Option<u32>,
    /// The running job, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<JobId>,
}

/// `printer.state`: a state change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PrinterStateChanged {
    /// The new state.
    pub state: PrinterState,
    /// The job on the printer, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<JobId>,
}

/// How a printer is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    /// USB serial.
    Usb,
    /// The local network.
    Network,
}

/// `printer.discovered`: a printer found on USB or the network.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PrinterDiscovered {
    /// Stable key for this physical printer on this bridge.
    pub discovery_key: String,
    /// USB or network.
    pub transport: TransportKind,
    /// The driver that would handle it, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<DriverName>,
    /// Name the printer reports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Model the printer reports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// COM port or host:port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// M2, network only: how the bridge found it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<DiscoverySource>,
    /// M2, network only: the printer answered that it needs an API key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_key: Option<bool>,
    /// M2, network only: the bridge identified the service with the
    /// driver's read-only request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    /// USB only: the port's USB vendor and product ID are a known 3D-printer board or USB-serial chip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub printer_board: Option<bool>,
    /// M2: the `discovery.probe` this answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_id: Option<MessageId>,
}

/// The most lines a `printer.query_answer` carries.
pub const MAX_QUERY_LINES: usize = 400;
/// The most characters one line of a `printer.query_answer` carries.
pub const MAX_QUERY_LINE_CHARS: usize = 256;

/// The fields a driver read from a printer's answer (`printer.query_answer`;
/// spec `bridge-hub-protocol.md`, "Printer queries", for each query's).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct QueryData(pub serde_json::Map<String, serde_json::Value>);

impl JsonSchema for QueryData {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "QueryData".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "The fields read from the printer's answer; which ones depends on the query (bridge-hub-protocol.md, \"Printer queries\"). A field the printer did not report is absent.",
            "type": "object",
            "additionalProperties": true,
        })
    }
}

fn bounded_lines<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let lines = Vec::<String>::deserialize(d)?;
    if lines.len() > MAX_QUERY_LINES {
        return Err(serde::de::Error::custom(format!(
            "at most {MAX_QUERY_LINES} lines"
        )));
    }
    if lines
        .iter()
        .any(|l| l.chars().count() > MAX_QUERY_LINE_CHARS)
    {
        return Err(serde::de::Error::custom(format!(
            "each line at most {MAX_QUERY_LINE_CHARS} characters"
        )));
    }
    Ok(lines)
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `printer.query_answer`: the answer to one `printer.query`, sent before
/// its `result: ok`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct QueryAnswer {
    /// The `printer.query` this answers.
    pub command_id: MessageId,
    /// The question.
    pub query: QueryName,
    /// The fields read from the answer.
    #[cfg_attr(test, proptest(value = "QueryData::default()"))]
    pub data: QueryData,
    /// What the printer said, line by line (at most 400, each at most 256
    /// characters).
    #[serde(deserialize_with = "bounded_lines")]
    #[schemars(length(max = 400))]
    #[cfg_attr(
        test,
        proptest(strategy = "proptest::collection::vec(\"[ -~]{0,40}\", 0..5)")
    )]
    pub lines: Vec<String>,
    /// More was said than fits, and was left out.
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

/// How the bridge found a network printer (M2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum DiscoverySource {
    /// An mDNS answer during `discovery.scan`.
    Mdns,
    /// The address a person typed (`discovery.probe`).
    Typed,
}

/// `printer.local_settings`: the read-only report of `local`-owned settings
/// (ADR-0023). Set only in the bridge tray; never written by `config.sync`.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct LocalSettings {
    /// The local "Allow auto-approve" tick for this printer (default off).
    pub allow_auto_approve: bool,
    /// M2 (ADR-0047): the bridge's own record of the last interruption on
    /// this printer (a fault pause, an error during a job, a failed job, an
    /// emergency stop, a cancel of a started print, a connection lost during
    /// a print or changed), in hub time. Not a setting: the server ends
    /// auto-approve when it is newer than the acknowledgment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted_at: Option<Timestamp>,
}

/// Bed levelling as a printer's firmware reports it (ADR-0033). A bed
/// levelled by hand is never reported: firmware cannot tell it from an
/// unlevelled one, so `manual` is the person's to set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum DetectedLeveling {
    /// The firmware has no bed levelling.
    None,
    /// Automatic levelling with a probe, without a mesh (3-point, linear).
    Abl,
    /// A mesh: bilinear, unified or manual mesh levelling.
    Mesh,
}

/// A size in millimetres along X, Y and Z.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct XyzMm {
    /// X, mm.
    pub x: f64,
    /// Y, mm.
    pub y: f64,
    /// Z, mm.
    pub z: f64,
}

/// The bed probe's offset from the nozzle, mm. Some firmware reports only Z.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct ProbeOffset {
    /// X, mm, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    /// Y, mm, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Z, mm.
    pub z: f64,
}

/// A per-axis limit (a maximum feed rate in mm/s, or a maximum acceleration
/// in mm/s²).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct AxisLimits {
    /// X.
    pub x: f64,
    /// Y.
    pub y: f64,
    /// Z.
    pub z: f64,
    /// The extruder, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e: Option<f64>,
}

/// `printer.capabilities`: everything the printer reported about itself
/// through read-only queries (ADR-0033). Sent when the bridge (re)detects a
/// printer and, for every printer it knows, after each `state.snapshot`.
/// It is the whole set: a field the printer did not report is absent, never
/// filled from a default of the bridge's or the driver's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct CapabilitiesReport {
    /// Firmware name and version as reported, e.g. `Marlin 2.0.8.2`.
    pub firmware: String,
    /// Firmware version alone, e.g. `2.0.8.2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware_version: Option<String>,
    /// The machine type the firmware names, e.g. `Ender-3`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_type: Option<String>,
    /// Build volume, where the firmware reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_volume_mm: Option<XyzMm>,
    /// The printer's own hottest nozzle temperature, °C, where it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_nozzle_c: Option<u16>,
    /// The printer's own hottest bed temperature, °C, where it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bed_c: Option<u16>,
    /// Can store a file on its own storage (and Refab uses it).
    pub sd_upload: bool,
    /// Reports temperatures on its own.
    pub auto_temp_report: bool,
    /// Has a filament runout sensor.
    pub filament_sensor: bool,
    /// Has automatic bed levelling.
    pub abl: bool,
    /// Has a camera.
    pub camera: bool,
    /// Material slots (1 without a multi-material unit).
    pub material_slots: u8,
    /// Bed levelling in the firmware, where reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leveling: Option<DetectedLeveling>,
    /// Whether a levelling mesh is stored, where reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_saved: Option<bool>,
    /// `true` where the printer shows it has a heated bed; absent means
    /// unknown, never "no heated bed".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heated_bed: Option<bool>,
    /// The probe's offset from the nozzle, where reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_offset_mm: Option<ProbeOffset>,
    /// Maximum feed rates, mm/s, where reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_feedrate_mm_s: Option<AxisLimits>,
    /// Maximum accelerations, mm/s², where reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_accel_mm_s2: Option<AxisLimits>,
}

/// One printer in a `state.snapshot`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PrinterSnapshot {
    /// The printer.
    pub printer_id: PrinterId,
    /// Its state.
    pub state: PrinterState,
    /// Its `local`-owned settings.
    pub local_settings: LocalSettings,
    /// The job on it, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<JobId>,
    /// Latest telemetry, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<Telemetry>,
}

/// `state.snapshot`: full state of every printer; replaces the cloud's shadow copy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct StateSnapshot {
    /// Every printer configured on this bridge.
    #[cfg_attr(
        test,
        proptest(
            strategy = "proptest::collection::vec(proptest::arbitrary::any::<PrinterSnapshot>(), 0..4)"
        )
    )]
    pub printers: Vec<PrinterSnapshot>,
}

/// `job.progress`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct JobProgress {
    /// The job.
    pub job_id: JobId,
    /// Progress, 0 to 100.
    pub progress_pct: f64,
    /// Current layer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// Estimated seconds remaining.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta_s: Option<u32>,
}

/// `job.finished`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct JobFinished {
    /// The job.
    pub job_id: JobId,
}

/// `job.failed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct JobFailed {
    /// The job.
    pub job_id: JobId,
    /// Machine-readable code.
    pub code: String,
    /// Human-readable message.
    pub message: String,
}

/// `camera.snapshot`: a JPEG was uploaded to the URL in the request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct CameraSnapshot {
    /// The `camera.request_snapshot` command this answers.
    pub command_id: MessageId,
    /// When the picture was taken.
    pub taken_at: Timestamp,
    /// Size of the uploaded JPEG.
    pub size_bytes: u64,
    /// SHA-256 of the uploaded JPEG.
    pub sha256: Sha256Hex,
}

/// Log level of a `log` message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// Debug.
    Debug,
    /// Info.
    Info,
    /// Warning.
    Warn,
    /// Error.
    Error,
}

/// `log`: diagnostics, at the level the user opted in to. Never holds a secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Log {
    /// Level.
    pub level: LogLevel,
    /// Message.
    pub message: String,
    /// Component that logged it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}
