//! Normalized printer types (spec: printer-driver-interface › Normalized types).
//!
//! Every driver maps its brand's protocol onto these, so the bridge core, the
//! safety gate and the cloud link never see brand specifics.

use std::fmt;
use std::path::PathBuf;

/// A heater on the printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Heater {
    /// Hotend of nozzle `n` (0-based).
    Nozzle(u8),
    Bed,
    Chamber,
}

impl fmt::Display for Heater {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Heater::Nozzle(n) => write!(f, "nozzle{n}"),
            Heater::Bed => f.write_str("bed"),
            Heater::Chamber => f.write_str("chamber"),
        }
    }
}

/// A heater and the printer's own maximum temperature for it.
///
/// `max_temp_c` is a hard ceiling the driver enforces. The user's lower caps
/// are the safety gate's job, not the driver's.
#[derive(Clone, Debug, PartialEq)]
pub struct HeaterInfo {
    pub heater: Heater,
    pub max_temp_c: f32,
}

/// Printable volume in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuildVolume {
    pub x_mm: f32,
    pub y_mm: f32,
    pub z_mm: f32,
}

/// What kind of camera the printer exposes, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CameraKind {
    #[default]
    None,
    /// Still images on request.
    Snapshot,
    /// A live stream (snapshots are also available).
    Stream,
}

/// Static info and what the printer can do. Re-detected on every `connect`.
#[derive(Clone, Debug, PartialEq)]
pub struct Capabilities {
    pub firmware_name: String,
    pub firmware_version: String,
    pub build_volume: BuildVolume,
    pub nozzle_count: u8,
    pub heaters: Vec<HeaterInfo>,
    pub sd_upload: bool,
    pub auto_temp_report: bool,
    pub filament_sensor: bool,
    pub auto_bed_leveling: bool,
    pub camera: CameraKind,
    /// Multi-material slots; 0 means no multi-material unit.
    pub material_slots: u8,
    pub supports_raw_gcode: bool,
    /// Only what the printer itself reported (spec: "Detection"), never a
    /// driver default. The bridge core reports it to the server.
    pub detected: DetectedProfile,
}

/// Bed levelling as the firmware reports it. A bed levelled by hand cannot
/// be detected, so there is no `Manual`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leveling {
    /// The firmware has no bed levelling.
    None,
    /// Probe levelling without a mesh (3-point, linear).
    Abl,
    /// A mesh: bilinear, unified or manual mesh levelling.
    Mesh,
}

/// The bed probe's offset from the nozzle, mm. Some firmware reports only Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProbeOffset {
    pub x_mm: Option<f32>,
    pub y_mm: Option<f32>,
    pub z_mm: f32,
}

/// Per-axis limits: maximum feed rates (mm/s) or accelerations (mm/s²).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisLimits {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// The extruder, if reported.
    pub e: Option<f32>,
}

/// Everything the printer reported about itself through read-only queries
/// (ADR-0033). `None` means not reported: unknown, never "no".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetectedProfile {
    /// The machine the firmware names, e.g. `Ender-3`.
    pub machine_type: Option<String>,
    /// The build volume, only where the printer reports it.
    pub build_volume: Option<BuildVolume>,
    /// The printer's own maximum nozzle temperature, only where reported.
    pub max_nozzle_c: Option<f32>,
    /// The printer's own maximum bed temperature, only where reported.
    pub max_bed_c: Option<f32>,
    pub leveling: Option<Leveling>,
    /// A levelling mesh is stored.
    pub mesh_saved: Option<bool>,
    /// `Some(true)` only where the printer shows a heated bed.
    pub heated_bed: Option<bool>,
    pub probe_offset: Option<ProbeOffset>,
    /// Maximum feed rates, mm/s.
    pub max_feedrate_mm_s: Option<AxisLimits>,
    /// Maximum accelerations, mm/s².
    pub max_accel_mm_s2: Option<AxisLimits>,
}

impl Capabilities {
    /// The printer's maximum for `heater`, or `None` if it has no such heater.
    pub fn max_temp(&self, heater: Heater) -> Option<f32> {
        self.heaters
            .iter()
            .find(|h| h.heater == heater)
            .map(|h| h.max_temp_c)
    }

    /// Checks a requested heater temperature against the printer's own
    /// limits: the heater must exist and the value must be finite, at least 0
    /// and at most the heater's maximum. Every driver calls this in
    /// `set_temperature` (defence in depth; the gate checks the user's caps).
    pub fn check_temperature(&self, heater: Heater, celsius: f32) -> Result<(), String> {
        let Some(max) = self.max_temp(heater) else {
            return Err(format!("printer has no heater {heater}"));
        };
        if !celsius.is_finite() {
            return Err(format!("temperature for {heater} is not a number"));
        }
        if celsius < 0.0 {
            return Err(format!("temperature for {heater} is below 0 °C"));
        }
        if celsius > max {
            return Err(format!(
                "{celsius} °C for {heater} is above the printer's maximum of {max} °C"
            ));
        }
        Ok(())
    }
}

/// The normalized printer state.
#[derive(Clone, Debug, PartialEq)]
pub enum PrinterState {
    Offline,
    Idle,
    Preparing,
    Printing,
    Paused,
    Finishing,
    /// `code` is short and machine-readable; see [`error_code`].
    Error {
        code: String,
        message: String,
    },
    Busy,
}

impl PrinterState {
    /// Shorthand for an `Error` state.
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        PrinterState::Error {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, PrinterState::Error { .. })
    }

    /// A job is on the printer (printing, paused or finishing).
    pub fn has_active_job(&self) -> bool {
        matches!(
            self,
            PrinterState::Preparing
                | PrinterState::Printing
                | PrinterState::Paused
                | PrinterState::Finishing
        )
    }
}

impl fmt::Display for PrinterState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PrinterState::Offline => f.write_str("offline"),
            PrinterState::Idle => f.write_str("idle"),
            PrinterState::Preparing => f.write_str("preparing"),
            PrinterState::Printing => f.write_str("printing"),
            PrinterState::Paused => f.write_str("paused"),
            PrinterState::Finishing => f.write_str("finishing"),
            PrinterState::Error { code, message } => write!(f, "error ({code}: {message})"),
            PrinterState::Busy => f.write_str("busy"),
        }
    }
}

/// Well-known `PrinterState::Error` codes every driver uses where they apply.
pub mod error_code {
    /// The transport was lost (USB unplugged, host unreachable).
    pub const DISCONNECTED: &str = "disconnected";
    /// The printer stopped answering.
    pub const TIMEOUT: &str = "timeout";
    /// After `emergency_stop`.
    pub const EMERGENCY_STOP: &str = "emergency_stop";
    /// The printer reported a fatal error.
    pub const FIRMWARE: &str = "firmware";
}

/// One heater reading.
#[derive(Clone, Debug, PartialEq)]
pub struct Temperature {
    pub heater: Heater,
    pub actual_c: f32,
    pub target_c: f32,
}

/// A normalized update from the printer.
#[derive(Clone, Debug, PartialEq)]
pub enum PrinterEvent {
    State(PrinterState),
    Telemetry {
        temps: Vec<Temperature>,
        /// 0..=100 while a job runs; never goes down within a job.
        progress_pct: Option<f32>,
        layer: Option<u32>,
        eta_s: Option<u64>,
    },
    JobFinished,
    JobFailed {
        reason: String,
    },
    /// Fault: filament ran out. Emitted before any state change it causes.
    FilamentRunout,
    /// Fault: the printer warns about a heater but has not halted.
    ThermalWarning {
        heater: Option<Heater>,
        message: String,
    },
    /// Fault: a non-fatal printer error. Fatal ones are `State(Error{..})`.
    PrinterError {
        code: String,
        message: String,
    },
    /// Printer output for diagnostics. Never carries a secret.
    Log {
        line: String,
    },
}

impl PrinterEvent {
    /// Whether the bridge core treats this event as a fault (fault pause,
    /// resume needs a person: safety policy gate rule 8).
    pub fn is_fault(&self) -> bool {
        matches!(
            self,
            PrinterEvent::FilamentRunout
                | PrinterEvent::ThermalWarning { .. }
                | PrinterEvent::PrinterError { .. }
        )
    }
}

/// Which axes to home.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Axes {
    pub x: bool,
    pub y: bool,
    pub z: bool,
}

impl Axes {
    pub const ALL: Axes = Axes {
        x: true,
        y: true,
        z: true,
    };
    pub const NONE: Axes = Axes {
        x: false,
        y: false,
        z: false,
    };

    pub fn is_empty(&self) -> bool {
        !(self.x || self.y || self.z)
    }
}

/// A relative jog of the axes, in millimetres, at a feed rate in mm/min.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelativeMove {
    pub x_mm: f32,
    pub y_mm: f32,
    pub z_mm: f32,
    pub feedrate_mm_min: f32,
}

impl RelativeMove {
    /// Every value is finite and the feed rate is positive.
    pub fn is_valid(&self) -> bool {
        [self.x_mm, self.y_mm, self.z_mm, self.feedrate_mm_min]
            .iter()
            .all(|v| v.is_finite())
            && self.feedrate_mm_min > 0.0
    }
}

/// A named, read-only question to the printer (`printer.query`; spec
/// `printer-driver-interface.md`, "Queries"). Never G-code text: each
/// driver picks the one request it sends for each name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrinterQuery {
    /// Firmware name, version and capabilities.
    FirmwareInfo,
    /// Where the firmware believes the head is.
    Position,
    /// Each endstop open or triggered.
    Endstops,
    /// Heater readings and targets.
    Temperatures,
    /// The settings in memory.
    Settings,
    /// The levelling state and mesh.
    BedMesh,
}

impl PrinterQuery {
    /// Every query.
    pub const ALL: [PrinterQuery; 6] = [
        PrinterQuery::FirmwareInfo,
        PrinterQuery::Position,
        PrinterQuery::Endstops,
        PrinterQuery::Temperatures,
        PrinterQuery::Settings,
        PrinterQuery::BedMesh,
    ];

    /// Its name on the wire, e.g. `bed_mesh`.
    pub fn name(self) -> &'static str {
        match self {
            PrinterQuery::FirmwareInfo => "firmware_info",
            PrinterQuery::Position => "position",
            PrinterQuery::Endstops => "endstops",
            PrinterQuery::Temperatures => "temperatures",
            PrinterQuery::Settings => "settings",
            PrinterQuery::BedMesh => "bed_mesh",
        }
    }
}

impl fmt::Display for PrinterQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The most lines a [`QueryAnswer`] keeps.
pub const MAX_QUERY_LINES: usize = 400;
/// The most characters of one line a [`QueryAnswer`] keeps.
pub const MAX_QUERY_LINE_CHARS: usize = 256;

/// A printer's answer to a [`PrinterQuery`]: the fields the driver read
/// from it (left out when unreadable, never guessed) and what the printer
/// said, line by line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryAnswer {
    /// The fields read, as the spec names them for the query.
    pub data: serde_json::Map<String, serde_json::Value>,
    /// The printer's lines, at most [`MAX_QUERY_LINES`] of at most
    /// [`MAX_QUERY_LINE_CHARS`] characters.
    pub lines: Vec<String>,
    /// More was said than fits, and was left out.
    pub truncated: bool,
}

impl QueryAnswer {
    /// An answer of `data` and the printer's `lines`, cut to the limits.
    pub fn new(
        data: serde_json::Map<String, serde_json::Value>,
        lines: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut truncated = false;
        let mut kept = Vec::new();
        for line in lines {
            if kept.len() == MAX_QUERY_LINES {
                truncated = true;
                break;
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.chars().count() > MAX_QUERY_LINE_CHARS {
                truncated = true;
                kept.push(line.chars().take(MAX_QUERY_LINE_CHARS).collect());
            } else {
                kept.push(line.to_owned());
            }
        }
        QueryAnswer {
            data,
            lines: kept,
            truncated,
        }
    }
}

/// A JPEG image from the printer's camera.
#[derive(Clone, PartialEq, Eq)]
pub struct Jpeg(pub Vec<u8>);

impl fmt::Debug for Jpeg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Jpeg({} bytes)", self.0.len())
    }
}

/// A job's G-code file in the bridge's local cache, already hash-checked by
/// the bridge core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalJob {
    pub job_id: String,
    /// File name to use on the printer (uploads).
    pub name: String,
    pub path: PathBuf,
}

/// Where a prepared job's file is, from the printer's point of view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobLocation {
    /// Streamed by the bridge from its cache (USB).
    Local(PathBuf),
    /// Already on the printer, under this name or path.
    Remote(String),
}

/// A job made available to the printer by `prepare_job`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedJob {
    pub job_id: String,
    pub location: JobLocation,
    pub size_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps() -> Capabilities {
        Capabilities {
            firmware_name: "Test".into(),
            firmware_version: "1".into(),
            build_volume: BuildVolume {
                x_mm: 220.0,
                y_mm: 220.0,
                z_mm: 250.0,
            },
            nozzle_count: 1,
            heaters: vec![
                HeaterInfo {
                    heater: Heater::Nozzle(0),
                    max_temp_c: 260.0,
                },
                HeaterInfo {
                    heater: Heater::Bed,
                    max_temp_c: 110.0,
                },
            ],
            sd_upload: false,
            auto_temp_report: false,
            filament_sensor: false,
            auto_bed_leveling: false,
            camera: CameraKind::None,
            material_slots: 0,
            supports_raw_gcode: false,
            detected: DetectedProfile::default(),
        }
    }

    #[test]
    fn check_temperature_accepts_zero_and_max() {
        let c = caps();
        assert!(c.check_temperature(Heater::Nozzle(0), 0.0).is_ok());
        assert!(c.check_temperature(Heater::Nozzle(0), 260.0).is_ok());
        assert!(c.check_temperature(Heater::Bed, 60.0).is_ok());
    }

    #[test]
    fn check_temperature_rejects_over_max_negative_nan_and_missing_heater() {
        let c = caps();
        assert!(c.check_temperature(Heater::Nozzle(0), 260.5).is_err());
        assert!(c.check_temperature(Heater::Bed, -1.0).is_err());
        assert!(c.check_temperature(Heater::Bed, f32::NAN).is_err());
        assert!(c.check_temperature(Heater::Bed, f32::INFINITY).is_err());
        assert!(c.check_temperature(Heater::Nozzle(1), 200.0).is_err());
        assert!(c.check_temperature(Heater::Chamber, 40.0).is_err());
    }

    #[test]
    fn fault_events_are_flagged() {
        assert!(PrinterEvent::FilamentRunout.is_fault());
        assert!(
            PrinterEvent::ThermalWarning {
                heater: Some(Heater::Bed),
                message: "heating failed".into()
            }
            .is_fault()
        );
        assert!(
            PrinterEvent::PrinterError {
                code: "x".into(),
                message: "y".into()
            }
            .is_fault()
        );
        assert!(!PrinterEvent::JobFinished.is_fault());
        assert!(!PrinterEvent::State(PrinterState::Paused).is_fault());
    }

    #[test]
    fn relative_move_validation() {
        let ok = RelativeMove {
            x_mm: 1.0,
            y_mm: 0.0,
            z_mm: -1.0,
            feedrate_mm_min: 600.0,
        };
        assert!(ok.is_valid());
        assert!(
            !RelativeMove {
                x_mm: f32::NAN,
                ..ok
            }
            .is_valid()
        );
        assert!(
            !RelativeMove {
                feedrate_mm_min: 0.0,
                ..ok
            }
            .is_valid()
        );
    }
}
