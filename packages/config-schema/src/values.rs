//! Value types used by the settings fields (configuration spec, "v0 types").
//!
//! Each type checks its own form when it is deserialized where it can (enums,
//! `HH:MM` times); numeric ranges are checked by the views (`views.rs`).

use std::borrow::Cow;
use std::fmt;

use refab_protocol::{PrinterId, Timestamp, UserId};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Defines a snake_case string enum with serde and JSON Schema.
macro_rules! string_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }
    };
}

/// Length units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Units {
    /// Millimetres.
    #[serde(rename = "mm")]
    Mm,
    /// Inches.
    #[serde(rename = "in")]
    In,
}

string_enum! {
    /// Print quality tier.
    Quality {
        /// Draft.
        Draft,
        /// Standard.
        Standard,
        /// Fine.
        Fine,
        /// Strong.
        Strong,
    }
}

string_enum! {
    /// A printer's approval mode (safety policy, ADR-0023).
    ApprovalMode {
        /// Every start needs a human tap.
        AlwaysAsk,
        /// Starts from allowed agents within the limits need no tap.
        AutoApprove,
    }
}

string_enum! {
    /// An event that can be shown as a Windows notification on the PC.
    NotifyEvent {
        /// A print finished.
        Done,
        /// A print failed.
        Failed,
        /// A printer needs attention.
        NeedsAttention,
        /// An approval is waiting.
        Approval,
    }
}

impl NotifyEvent {
    /// Every event, in a fixed order (the default for Windows notifications).
    pub const ALL: [NotifyEvent; 4] = [
        NotifyEvent::Done,
        NotifyEvent::Failed,
        NotifyEvent::NeedsAttention,
        NotifyEvent::Approval,
    ];
}

string_enum! {
    /// When the bridge keeps the PC awake.
    KeepAwake {
        /// Never.
        Never,
        /// While a USB print streams from the bridge.
        DuringUsbPrints,
        /// Always.
        Always,
    }
}

string_enum! {
    /// What a print does when the bridge loses its connection to the server
    /// on the PC (stopped, crashed, restarting or updating).
    OnServerDisconnect {
        /// The print continues.
        Continue,
        /// The print pauses.
        Pause,
    }
}

string_enum! {
    /// Diagnostics level of the bridge's logs.
    Diagnostics {
        /// Minimal.
        Minimal,
        /// Normal.
        Normal,
        /// Verbose.
        Verbose,
    }
}

string_enum! {
    /// How the bridge reaches a printer.
    ConnectionKind {
        /// USB serial.
        Usb,
        /// Local network.
        Network,
    }
}

string_enum! {
    /// How a job reaches the printer.
    SendMode {
        /// Streamed line by line.
        Stream,
        /// Uploaded to the printer's storage first.
        SdUpload,
    }
}

string_enum! {
    /// Extruder type.
    Extruder {
        /// Direct drive.
        Direct,
        /// Bowden.
        Bowden,
    }
}

string_enum! {
    /// The bed probe a printer has (ADR-0037: a set-up fact).
    Probe {
        /// No probe.
        None,
        /// A BLTouch or a clone.
        Bltouch,
        /// An inductive probe.
        Inductive,
        /// A strain gauge in the hotend or bed.
        StrainGauge,
        /// Another probe.
        Other,
    }
}

string_enum! {
    /// Bed levelling mode.
    Leveling {
        /// None.
        None,
        /// Manual.
        Manual,
        /// Automatic bed levelling probe.
        Abl,
        /// Stored mesh.
        Mesh,
    }
}

string_enum! {
    /// A remote action the user may allow on a printer. Stop-direction
    /// actions (pause, cancel, emergency stop) are always allowed and raw
    /// G-code has its own switch, so neither is listed here.
    RemoteAction {
        /// Start a job.
        Start,
        /// Resume a paused job.
        Resume,
        /// Set a heater target.
        Heat,
        /// Home or move axes.
        Move,
        /// Snapshots and streams.
        Camera,
    }
}

impl RemoteAction {
    /// Every action, in a fixed order (the default allow-list).
    pub const ALL: [RemoteAction; 5] = [
        RemoteAction::Start,
        RemoteAction::Resume,
        RemoteAction::Heat,
        RemoteAction::Move,
        RemoteAction::Camera,
    ];
}

string_enum! {
    /// What the bridge does on a printer error, a lost printer or a filament runout.
    FaultResponse {
        /// Pause (a fault pause) and notify.
        PauseAndNotify,
        /// Notify only.
        Notify,
    }
}

string_enum! {
    /// Camera source.
    CameraSource {
        /// No camera.
        None,
        /// The printer's own camera.
        Printer,
        /// A USB camera on the bridge PC.
        Usb,
        /// A stream URL.
        Url,
    }
}

string_enum! {
    /// Whether a printer accepts queued jobs.
    QueueAccept {
        /// From anyone with access.
        Yes,
        /// Not at all.
        No,
        /// Only jobs a person queued, not an agent's.
        OnlyMine,
    }
}

string_enum! {
    /// Job priority.
    Priority {
        /// Low.
        Low,
        /// Normal.
        Normal,
        /// High.
        High,
    }
}

/// A local time of day, `HH:MM` (24-hour).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockTime(u16);

/// `HH:MM` pattern used in the JSON Schema.
pub const CLOCK_TIME_PATTERN: &str = "^([01][0-9]|2[0-3]):[0-5][0-9]$";

impl ClockTime {
    /// From hours (0–23) and minutes (0–59).
    pub fn new(hours: u16, minutes: u16) -> Option<Self> {
        (hours < 24 && minutes < 60).then_some(ClockTime(hours * 60 + minutes))
    }

    /// Minutes since midnight.
    pub fn minutes(self) -> u16 {
        self.0
    }

    /// Parse `HH:MM`.
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() != 5 || b[2] != b':' {
            return None;
        }
        let digits = |r: &[u8]| -> Option<u16> {
            r.iter().try_fold(0u16, |acc, c| {
                c.is_ascii_digit().then(|| acc * 10 + u16::from(c - b'0'))
            })
        };
        ClockTime::new(digits(&b[..2])?, digits(&b[3..])?)
    }
}

impl fmt::Display for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl fmt::Debug for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClockTime({self})")
    }
}

impl Serialize for ClockTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ClockTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = Cow::<str>::deserialize(deserializer)?;
        ClockTime::parse(&s).ok_or_else(|| serde::de::Error::custom("expected HH:MM (00:00-23:59)"))
    }
}

impl JsonSchema for ClockTime {
    fn schema_name() -> Cow<'static, str> {
        "ClockTime".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Local time of day, HH:MM (24-hour), in the install's time zone.",
            "type": "string",
            "pattern": CLOCK_TIME_PATTERN,
        })
    }
}

/// A daily window of local time. `end` before `start` crosses midnight;
/// equal times are refused by validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TimeWindow {
    /// Start.
    pub start: ClockTime,
    /// End.
    pub end: ClockTime,
}

impl TimeWindow {
    /// Does the window contain `t`?
    pub fn contains(&self, t: ClockTime) -> bool {
        if self.start <= self.end {
            self.start <= t && t < self.end
        } else {
            t >= self.start || t < self.end
        }
    }
}

/// A location's quiet hours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QuietHours {
    /// Start.
    pub start: ClockTime,
    /// End.
    pub end: ClockTime,
    /// No print starts during quiet hours.
    pub no_starts: bool,
    /// No notifications during quiet hours.
    pub no_notifications: bool,
}

/// A build volume in millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BuildVolume {
    /// X, mm.
    pub x: f64,
    /// Y, mm.
    pub y: f64,
    /// Z, mm.
    pub z: f64,
}

/// The bed probe's offset from the nozzle, mm, as the printer reported it.
/// Some firmware reports only Z.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProbeOffset {
    /// X, mm, if reported.
    pub x: Option<f64>,
    /// Y, mm, if reported.
    pub y: Option<f64>,
    /// Z, mm.
    pub z: f64,
}

/// Per-axis limits as the printer reported them: maximum feed rates (mm/s)
/// or maximum accelerations (mm/s²).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AxisLimits {
    /// X.
    pub x: f64,
    /// Y.
    pub y: f64,
    /// Z.
    pub z: f64,
    /// The extruder, if reported.
    pub e: Option<f64>,
}

/// The catalog profile a person picked in the app (ADR-0033): which one,
/// and the values it gave. The catalog lives in the app; this is the
/// server's record of the pick. Its values fill the effective profile only
/// where neither the person nor the printer gives one, and never set a cap.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogProfile {
    /// The catalog's ID for it, e.g. `creality_ender_3`.
    pub id: String,
    /// Its name as the app showed it.
    pub name: String,
    /// Build volume.
    #[serde(default)]
    pub build_volume_mm: Option<BuildVolume>,
    /// Nozzle diameter, mm.
    #[serde(default)]
    pub nozzle_diameter_mm: Option<f64>,
    /// Nozzle material.
    #[serde(default)]
    pub nozzle_material: Option<String>,
    /// Extruder type.
    #[serde(default)]
    pub extruder: Option<Extruder>,
    /// Has a heated bed.
    #[serde(default)]
    pub heated_bed: Option<bool>,
    /// Max nozzle temperature, °C.
    #[serde(default)]
    pub max_nozzle_c: Option<u16>,
    /// Max bed temperature, °C.
    #[serde(default)]
    pub max_bed_c: Option<u16>,
    /// Levelling.
    #[serde(default)]
    pub leveling: Option<Leveling>,
    /// Max speed, mm/s.
    #[serde(default)]
    pub max_speed_mm_s: Option<u16>,
    /// Max acceleration, mm/s².
    #[serde(default)]
    pub max_accel_mm_s2: Option<u32>,
}

/// The standing bed-clear acknowledgment (ADR-0023): "I'm responsible for
/// keeping this printer's bed clear."
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BedClearAck {
    /// The user who accepted it.
    pub user: UserId,
    /// The printer it is for.
    pub printer: PrinterId,
    /// When it was accepted.
    pub at: Timestamp,
}

/// Fit clearances for one material, mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FitClearance {
    /// Press fit.
    pub press_mm: f64,
    /// Snug fit.
    pub snug_mm: f64,
    /// Sliding fit.
    pub sliding_mm: f64,
}

/// A range of millimetres, inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MmRange {
    /// Lowest value.
    pub min_mm: f64,
    /// Highest value.
    pub max_mm: f64,
}

impl MmRange {
    /// Is `v` inside the range?
    pub fn contains(&self, v: f64) -> bool {
        self.min_mm <= v && v <= self.max_mm
    }
}

/// Material loaded in one slot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LoadedMaterial {
    /// Slot number (0 for a single-extruder printer).
    pub slot: u8,
    /// Material name, e.g. `PLA`.
    pub material: String,
    /// Colour.
    pub color: Option<String>,
    /// Brand.
    pub brand: Option<String>,
    /// Remaining filament, grams.
    pub remaining_g: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_time_parses_and_prints() {
        assert_eq!(ClockTime::parse("07:05").unwrap().minutes(), 425);
        assert_eq!(ClockTime::parse("23:59").unwrap().to_string(), "23:59");
        for bad in ["24:00", "7:05", "07:60", "07-05", "0a:00", ""] {
            assert!(ClockTime::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn time_window_crosses_midnight() {
        let w = TimeWindow {
            start: ClockTime::new(22, 0).unwrap(),
            end: ClockTime::new(6, 0).unwrap(),
        };
        assert!(w.contains(ClockTime::new(23, 0).unwrap()));
        assert!(w.contains(ClockTime::new(5, 59).unwrap()));
        assert!(!w.contains(ClockTime::new(6, 0).unwrap()));
        assert!(!w.contains(ClockTime::new(12, 0).unwrap()));
    }
}
