//! Payloads of the commands the cloud sends to the bridge (C → B), and `pong`.
//!
//! Field tables: `docs/specs/bridge-hub-protocol.md`, "Payloads (v0)".

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::events::{Heater, is_zero};
use crate::ids::{DriverName, GcodeLine, JobId, MessageId, PrinterId, Sha256Hex};
use crate::secret::Secret;
use crate::time::Timestamp;
use crate::token::ApprovalToken;

#[cfg(test)]
use proptest_derive::Arbitrary;

/// `pong`: the hub's answer to `ping`. Not a command (no expiry, no ack).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Pong {
    /// Hub time when the pong was sent; the bridge keeps the clock offset (ADR-0016).
    pub server_time: Timestamp,
    /// The `ping` this answers.
    pub ping_id: MessageId,
}

/// How the bridge reaches a printer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Connection {
    /// USB serial.
    Usb {
        /// Serial port, e.g. `COM3`.
        port: String,
        /// Baud rate; auto-detected when absent.
        #[serde(skip_serializing_if = "Option::is_none")]
        baud: Option<u32>,
    },
    /// Local network.
    Network {
        /// Host name or IP address.
        host: String,
        /// Port; the driver's default when absent.
        #[serde(skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        /// M2: `https`, with the certificate checked against the system's
        /// trust store and the host name; `false` (default) is `http`.
        #[serde(default, skip_serializing_if = "is_false")]
        tls: bool,
    },
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `printer.add`. The access code travels here once and is stored only on
/// the bridge (DPAPI); the cloud never stores or logs it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PrinterAdd {
    /// Display name.
    pub name: String,
    /// Driver module.
    pub driver: DriverName,
    /// How to reach it.
    pub connection: Connection,
    /// Printer access code or API key, if the printer needs one. Redacted in Debug.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_code: Option<Secret>,
    /// The `printer.discovered` key this printer came from, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_key: Option<String>,
}

/// `printer.update`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PrinterUpdate {
    /// New display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// New connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<Connection>,
    /// M2: a network printer's new API key, relayed once and stored by the
    /// bridge with DPAPI. Redacted in Debug.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_code: Option<Secret>,
}

/// `discovery.probe` (M2): identify the printer at one address a person
/// typed, with the drivers' read-only identification and nothing else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct DiscoveryProbe {
    /// Host name or IP address.
    pub host: String,
    /// Port; each driver's default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// `https` instead of `http`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub tls: bool,
    /// The driver to try; else `moonraker`, then `octoprint`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<DriverName>,
}

/// An empty payload (`{}`).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Empty {}

/// `job.prepare`: download the G-code into the local cache and check its hash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct JobPrepare {
    /// The job.
    pub job_id: JobId,
    /// Presigned HTTPS URL of the G-code. Redacted in Debug.
    pub gcode_url: Secret,
    /// Expected SHA-256 of the file.
    pub gcode_sha256: Sha256Hex,
    /// Expected size of the file.
    pub size_bytes: u64,
}

/// `job.start`: start a prepared job. Carries the approval token (ADR-0015).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct JobStart {
    /// The job.
    pub job_id: JobId,
    /// The approval token minted for this start.
    pub token: ApprovalToken,
}

/// `job.pause` and `job.cancel`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct JobRef {
    /// The job.
    pub job_id: JobId,
}

/// `job.resume`. After a fault pause the bridge requires a `human` token
/// (gate rule 8); after a plain pause no token is needed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct JobResume {
    /// The job.
    pub job_id: JobId,
    /// Approval token, required after a fault pause.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<ApprovalToken>,
}

/// `printer.set_temperature`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct SetTemperature {
    /// Which heater.
    pub heater: Heater,
    /// Heater index for printers with several (default 0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub index: u8,
    /// Target, °C (0 turns the heater off).
    pub target_c: f64,
}

/// An axis to home.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
}

fn non_empty_axes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Axis>, D::Error> {
    let axes = Vec::<Axis>::deserialize(deserializer)?;
    if axes.is_empty() {
        return Err(serde::de::Error::custom("axes must name at least one axis"));
    }
    Ok(axes)
}

/// `printer.home`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Home {
    /// Axes to home; at least one.
    #[serde(deserialize_with = "non_empty_axes")]
    #[schemars(length(min = 1))]
    #[cfg_attr(
        test,
        proptest(strategy = "proptest::collection::vec(proptest::arbitrary::any::<Axis>(), 1..4)")
    )]
    pub axes: Vec<Axis>,
}

/// `printer.move`: a relative move.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct Move {
    /// X distance, mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x_mm: Option<f64>,
    /// Y distance, mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y_mm: Option<f64>,
    /// Z distance, mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub z_mm: Option<f64>,
    /// Feed rate, mm/min.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedrate_mm_min: Option<f64>,
}

/// A named, read-only question to a printer (`printer.query`; spec
/// `bridge-hub-protocol.md`, "Printer queries"). Never G-code text: the
/// bridge picks the one request its driver sends for each name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum QueryName {
    /// Firmware name, version and capabilities (Marlin `M115`).
    FirmwareInfo,
    /// Where the firmware believes the head is (Marlin `M114`).
    Position,
    /// Each endstop open or triggered (Marlin `M119`).
    Endstops,
    /// Heater readings and targets (Marlin `M105`).
    Temperatures,
    /// The settings in memory (Marlin `M503`).
    Settings,
    /// The levelling state and mesh (Marlin `M420 V`).
    BedMesh,
}

impl QueryName {
    /// Every query, in the spec's order.
    pub const ALL: [QueryName; 6] = [
        QueryName::FirmwareInfo,
        QueryName::Position,
        QueryName::Endstops,
        QueryName::Temperatures,
        QueryName::Settings,
        QueryName::BedMesh,
    ];

    /// The name on the wire, e.g. `bed_mesh`.
    pub fn as_str(self) -> &'static str {
        match self {
            QueryName::FirmwareInfo => "firmware_info",
            QueryName::Position => "position",
            QueryName::Endstops => "endstops",
            QueryName::Temperatures => "temperatures",
            QueryName::Settings => "settings",
            QueryName::BedMesh => "bed_mesh",
        }
    }
}

impl std::fmt::Display for QueryName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `printer.query`: one named, read-only question.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PrinterQuery {
    /// The question.
    pub query: QueryName,
}

/// `printer.gcode`: one line of raw G-code (off by default; user opt-in per printer).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct RawGcode {
    /// The line, without CR or LF.
    pub line: GcodeLine,
}

/// `camera.request_snapshot`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct CameraRequestSnapshot {
    /// Presigned HTTPS URL to upload the JPEG to. Redacted in Debug.
    pub upload_url: Secret,
}

/// `camera.stream_start`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct CameraStreamStart {
    /// Ingest URL for the stream. Redacted in Debug.
    pub ingest_url: Secret,
    /// The bridge stops the stream after this many seconds.
    pub max_duration_s: u32,
}

/// Settings fields owned `local` (configuration spec, ADR-0023). They are set
/// only on the bridge and are never carried by `config.sync`.
pub const LOCAL_ONLY_FIELDS: &[&str] = &["allow_auto_approve"];

fn strip_local(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for field in LOCAL_ONLY_FIELDS {
                map.remove(*field);
            }
            map.values_mut().for_each(strip_local);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_local),
        _ => {}
    }
}

/// A resolved settings object inside `config.sync`. Its fields are defined
/// by `refab-config`. Fields in [`LOCAL_ONLY_FIELDS`] are removed at any
/// depth when it is built and when it is parsed, so they never travel.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Settings(serde_json::Map<String, serde_json::Value>);

impl Settings {
    /// Build from a JSON object, dropping `local`-owned fields.
    pub fn new(map: serde_json::Map<String, serde_json::Value>) -> Self {
        let mut value = serde_json::Value::Object(map);
        strip_local(&mut value);
        match value {
            serde_json::Value::Object(map) => Settings(map),
            _ => unreachable!("an object stays an object"),
        }
    }

    /// The settings.
    pub fn as_map(&self) -> &serde_json::Map<String, serde_json::Value> {
        &self.0
    }
}

impl Serialize for Settings {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_json::Map::deserialize(deserializer).map(Settings::new)
    }
}

impl JsonSchema for Settings {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Settings".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Resolved settings (fields defined by refab-config). Never contains local-owned fields such as allow_auto_approve.",
            "type": "object",
            "additionalProperties": true,
        })
    }
}

/// Resolved settings for one printer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PrinterSettings {
    /// The printer.
    pub printer_id: PrinterId,
    /// Its resolved settings.
    pub settings: Settings,
}

/// `config.sync`: resolved settings for this device and its printers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct ConfigSync {
    /// Version of the resolved configuration.
    pub config_version: u64,
    /// Bridge-level settings.
    pub bridge: Settings,
    /// Per-printer settings.
    #[cfg_attr(
        test,
        proptest(
            strategy = "proptest::collection::vec(proptest::arbitrary::any::<PrinterSettings>(), 0..4)"
        )
    )]
    pub printers: Vec<PrinterSettings>,
}

/// Bridge update channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    /// Stable.
    Stable,
    /// Beta.
    Beta,
}

/// `bridge.update_available`: prompt an update (never applied mid-print).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct UpdateAvailable {
    /// The new version.
    pub version: String,
    /// Its channel.
    pub channel: UpdateChannel,
    /// Release notes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_sync_never_carries_local_fields() {
        let value = json!({
            "config_version": 7,
            "bridge": {"allow_auto_approve": true, "keep_awake": "during_usb_prints"},
            "printers": [{
                "printer_id": "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W",
                "settings": {
                    "allow_auto_approve": true,
                    "approval_mode": "auto_approve",
                    "nested": {"allow_auto_approve": true, "list": [{"allow_auto_approve": 1}]}
                }
            }]
        });
        let sync: ConfigSync = serde_json::from_value(value).unwrap();
        let out = serde_json::to_string(&sync).unwrap();
        assert!(!out.contains("allow_auto_approve"), "{out}");
        assert!(out.contains("approval_mode"));

        // Built in Rust, the field is dropped too.
        let mut map = serde_json::Map::new();
        map.insert("allow_auto_approve".into(), json!(true));
        assert!(Settings::new(map).as_map().is_empty());
    }

    #[test]
    fn secret_field_redacted_in_debug() {
        let add: PrinterAdd = serde_json::from_value(json!({
            "name": "Bambu P1S",
            "driver": "bambu",
            "connection": {"kind": "network", "host": "192.168.1.20"},
            "access_code": "SECRET-ACCESS-CODE-1234"
        }))
        .unwrap();
        let debug = format!("{add:?} {add:#?}");
        assert!(!debug.contains("SECRET-ACCESS-CODE-1234"), "{debug}");
        assert!(debug.contains("<redacted>"));
        assert_eq!(
            add.access_code.as_ref().unwrap().expose(),
            "SECRET-ACCESS-CODE-1234"
        );

        let prepare: JobPrepare = serde_json::from_value(json!({
            "job_id": "job_01JD7X8K3M5N6P7Q8R9S0T1V2W",
            "gcode_url": "https://r2.example/presigned?sig=SECRET-SIG",
            "gcode_sha256": "ab".repeat(32),
            "size_bytes": 10
        }))
        .unwrap();
        assert!(!format!("{prepare:?}").contains("SECRET-SIG"));
    }

    #[test]
    fn home_needs_an_axis() {
        assert!(serde_json::from_value::<Home>(json!({"axes": []})).is_err());
        assert!(serde_json::from_value::<Home>(json!({"axes": ["x", "z"]})).is_ok());
        assert!(serde_json::from_value::<Home>(json!({"axes": ["e"]})).is_err());
    }
}
