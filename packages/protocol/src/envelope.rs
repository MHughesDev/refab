//! The message envelope, the v0 message types, command lifetime, and scope.
//!
//! Spec: `docs/specs/bridge-hub-protocol.md`, "Envelope", "Delivery rules",
//! "Message types (v0)", "Command lifetime", "Versioning".
//!
//! Two top-level types travel on the socket:
//! - [`BridgeMessage`]: everything the bridge sends (B → C).
//! - [`HubMessage`]: everything the hub sends (C → B): a [`Command`]
//!   (always with `expires_at`) or a [`PongMessage`].

use std::borrow::Cow;
use std::fmt;
use std::time::Duration;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ack::{Ack, CommandResult};
use crate::commands::{
    CameraRequestSnapshot, CameraStreamStart, ConfigSync, DiscoveryProbe, Empty, Home, JobPrepare,
    JobRef, JobResume, JobStart, Move, Pong, PrinterAdd, PrinterQuery, PrinterUpdate, RawGcode,
    SetTemperature, UpdateAvailable,
};
use crate::events::{
    CameraSnapshot, CapabilitiesReport, Hello, JobFailed, JobFinished, JobProgress, LocalSettings,
    Log, Ping, PrinterDiscovered, PrinterStateChanged, QueryAnswer, StateSnapshot, Telemetry,
};
use crate::ids::{MessageId, PrinterId};
use crate::time::Timestamp;

#[cfg(test)]
use proptest_derive::Arbitrary;

/// The protocol major version this crate speaks.
pub const PROTOCOL_VERSION: u32 = 0;

/// Longest allowed command lifetime (`expires_at − ts`), ADR-0016.
pub const MAX_COMMAND_LIFETIME: Duration = Duration::from_secs(600);

/// Default command lifetime, ADR-0003 and ADR-0016.
pub const DEFAULT_COMMAND_LIFETIME: Duration = Duration::from_secs(60);

/// The `v` field. Serializes as `0`; any other value fails to parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ProtocolVersion;

impl Serialize for ProtocolVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(PROTOCOL_VERSION)
    }
}

impl<'de> Deserialize<'de> for ProtocolVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = u64::deserialize(deserializer)?;
        if v == u64::from(PROTOCOL_VERSION) {
            Ok(ProtocolVersion)
        } else {
            Err(serde::de::Error::custom(format_args!(
                "unsupported protocol version {v} (this side speaks {PROTOCOL_VERSION})"
            )))
        }
    }
}

impl JsonSchema for ProtocolVersion {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "ProtocolVersion".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Protocol major version.",
            "type": "integer",
            "const": PROTOCOL_VERSION,
        })
    }
}

/// Whether a message type is about one printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// `printer_id` required.
    Printer,
    /// `printer_id` absent.
    Device,
    /// `printer_id` optional.
    Either,
}

impl Scope {
    fn check(self, printer_id: Option<&PrinterId>, type_name: &str) -> Result<(), EnvelopeError> {
        match (self, printer_id) {
            (Scope::Printer, None) => Err(EnvelopeError::MissingPrinterId(type_name.to_owned())),
            (Scope::Device, Some(_)) => {
                Err(EnvelopeError::UnexpectedPrinterId(type_name.to_owned()))
            }
            _ => Ok(()),
        }
    }
}

/// An envelope that breaks the scope rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvelopeError {
    /// A printer-scoped type without `printer_id`.
    MissingPrinterId(String),
    /// A device-scoped type with `printer_id`.
    UnexpectedPrinterId(String),
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvelopeError::MissingPrinterId(t) => write!(f, "{t} needs printer_id"),
            EnvelopeError::UnexpectedPrinterId(t) => write!(f, "{t} must not carry printer_id"),
        }
    }
}

impl std::error::Error for EnvelopeError {}

/// Defines a body enum (`type` + `payload`) with its type names and scopes.
macro_rules! body_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$vmeta:meta])* $tag:literal, $scope:ident => $variant:ident($payload:ty), )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[cfg_attr(test, derive(Arbitrary))]
        #[serde(tag = "type", content = "payload")]
        pub enum $name {
            $( $(#[$vmeta])* #[serde(rename = $tag)] $variant($payload), )*
        }

        impl $name {
            /// Every wire type name of this enum, in spec order.
            pub const TYPES: &'static [&'static str] = &[$($tag),*];

            /// The wire `type` of this message.
            pub fn type_name(&self) -> &'static str {
                match self { $( Self::$variant(_) => $tag, )* }
            }

            /// Whether `printer_id` is required, forbidden or optional.
            pub fn scope(&self) -> Scope {
                match self { $( Self::$variant(_) => Scope::$scope, )* }
            }
        }
    };
}

body_enum! {
    /// The `type` and `payload` of a bridge message (B → C).
    pub enum BridgeBody {
        /// Versions, capabilities. Sent first on every connection.
        "hello", Device => Hello(Hello),
        /// Heartbeat.
        "ping", Device => Ping(Ping),
        /// Full state of all printers.
        "state.snapshot", Device => StateSnapshot(StateSnapshot),
        /// State change.
        "printer.state", Printer => PrinterState(PrinterStateChanged),
        /// Temperatures, progress, layer, ETA.
        "printer.telemetry", Printer => PrinterTelemetry(Telemetry),
        /// New printer found on USB or the network.
        "printer.discovered", Device => PrinterDiscovered(PrinterDiscovered),
        /// Read-only report of `local`-owned settings.
        "printer.local_settings", Printer => PrinterLocalSettings(LocalSettings),
        /// What the printer reported about itself (ADR-0033).
        "printer.capabilities", Printer => PrinterCapabilities(Box<CapabilitiesReport>),
        /// The answer to a `printer.query`.
        "printer.query_answer", Printer => PrinterQueryAnswer(QueryAnswer),
        /// Job progress.
        "job.progress", Printer => JobProgress(JobProgress),
        /// Job finished.
        "job.finished", Printer => JobFinished(JobFinished),
        /// Job failed.
        "job.failed", Printer => JobFailed(JobFailed),
        /// JPEG uploaded to a presigned URL.
        "camera.snapshot", Printer => CameraSnapshot(CameraSnapshot),
        /// Answer to a command, before it runs.
        "ack", Either => Ack(Ack),
        /// How an accepted command ended.
        "result", Either => Result(CommandResult),
        /// Diagnostics.
        "log", Either => Log(Log),
    }
}

body_enum! {
    /// The `type` and `payload` of a command (C → B).
    pub enum CommandBody {
        /// Configure a printer; may carry its access code once.
        "printer.add", Printer => PrinterAdd(PrinterAdd),
        /// Change a printer's name or connection.
        "printer.update", Printer => PrinterUpdate(PrinterUpdate),
        /// Remove a printer.
        "printer.remove", Printer => PrinterRemove(Empty),
        /// Download G-code into the local cache.
        "job.prepare", Printer => JobPrepare(JobPrepare),
        /// Start a prepared job, with its approval token.
        "job.start", Printer => JobStart(JobStart),
        /// Pause.
        "job.pause", Printer => JobPause(JobRef),
        /// Resume; a `human` token after a fault pause.
        "job.resume", Printer => JobResume(JobResume),
        /// Cancel.
        "job.cancel", Printer => JobCancel(JobRef),
        /// Halt the printer at once.
        "printer.emergency_stop", Printer => PrinterEmergencyStop(Empty),
        /// Set a heater target.
        "printer.set_temperature", Printer => PrinterSetTemperature(SetTemperature),
        /// Home axes.
        "printer.home", Printer => PrinterHome(Home),
        /// Relative move.
        "printer.move", Printer => PrinterMove(Move),
        /// One named, read-only question.
        "printer.query", Printer => PrinterQuery(PrinterQuery),
        /// One raw G-code line (off by default).
        "printer.gcode", Printer => PrinterGcode(RawGcode),
        /// Take a snapshot and upload it.
        "camera.request_snapshot", Printer => CameraRequestSnapshot(CameraRequestSnapshot),
        /// Start a camera stream.
        "camera.stream_start", Printer => CameraStreamStart(CameraStreamStart),
        /// Resolved settings; never `local`-owned fields.
        "config.sync", Device => ConfigSync(ConfigSync),
        /// Run discovery now.
        "discovery.scan", Device => DiscoveryScan(Empty),
        /// M2: identify the printer at one typed address (read-only).
        "discovery.probe", Device => DiscoveryProbe(DiscoveryProbe),
        /// Prompt an update (never applied mid-print).
        "bridge.update_available", Device => BridgeUpdateAvailable(UpdateAvailable),
    }
}

/// A message from the bridge to the cloud (B → C).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "BridgeMessageWire")]
pub struct BridgeMessage {
    v: ProtocolVersion,
    id: MessageId,
    ts: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    printer_id: Option<PrinterId>,
    #[serde(flatten)]
    body: BridgeBody,
}

/// A message from the bridge to the cloud (B → C).
#[derive(Deserialize, JsonSchema)]
struct BridgeMessageWire {
    /// Protocol major version, `0`.
    #[allow(dead_code)]
    v: ProtocolVersion,
    /// Message ID (`evt_…`).
    id: MessageId,
    /// When the bridge created it.
    ts: Timestamp,
    /// Required on printer-scoped types, absent on device-scoped ones, optional on `ack`, `result`, `log`.
    printer_id: Option<PrinterId>,
    #[serde(flatten)]
    body: BridgeBody,
}

impl TryFrom<BridgeMessageWire> for BridgeMessage {
    type Error = EnvelopeError;

    fn try_from(w: BridgeMessageWire) -> Result<Self, EnvelopeError> {
        BridgeMessage::new(w.id, w.ts, w.printer_id, w.body)
    }
}

impl BridgeMessage {
    /// Build a bridge message; checks the scope rule.
    pub fn new(
        id: MessageId,
        ts: Timestamp,
        printer_id: Option<PrinterId>,
        body: BridgeBody,
    ) -> Result<Self, EnvelopeError> {
        body.scope().check(printer_id.as_ref(), body.type_name())?;
        Ok(BridgeMessage {
            v: ProtocolVersion,
            id,
            ts,
            printer_id,
            body,
        })
    }

    /// Message ID.
    pub fn id(&self) -> &MessageId {
        &self.id
    }

    /// When the bridge created it.
    pub fn ts(&self) -> Timestamp {
        self.ts
    }

    /// The printer, for printer-scoped types.
    pub fn printer_id(&self) -> Option<&PrinterId> {
        self.printer_id.as_ref()
    }

    /// Type and payload.
    pub fn body(&self) -> &BridgeBody {
        &self.body
    }

    /// Type and payload, by value.
    pub fn into_body(self) -> BridgeBody {
        self.body
    }
}

/// What [`Command::lifetime`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifetime {
    /// Within the bound.
    Valid(Duration),
    /// `expires_at ≤ ts`: born expired (ack `expired`).
    NotPositive,
    /// Over [`MAX_COMMAND_LIFETIME`] (ack `rejected`, `lifetime_too_long`).
    TooLong(Duration),
}

/// A command from the cloud to the bridge (C → B). Always carries `expires_at`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "CommandWire")]
pub struct Command {
    v: ProtocolVersion,
    id: MessageId,
    ts: Timestamp,
    expires_at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    printer_id: Option<PrinterId>,
    #[serde(flatten)]
    body: CommandBody,
}

/// A command from the cloud to the bridge (C → B).
#[derive(Deserialize, JsonSchema)]
struct CommandWire {
    /// Protocol major version, `0`.
    #[allow(dead_code)]
    v: ProtocolVersion,
    /// Message ID (`cmd_…`).
    id: MessageId,
    /// When the cloud created it.
    ts: Timestamp,
    /// When it expires; `expires_at − ts` is at most 600 s (default 60 s).
    expires_at: Timestamp,
    /// Required on printer-scoped types, absent on device-scoped ones.
    printer_id: Option<PrinterId>,
    #[serde(flatten)]
    body: CommandBody,
}

impl TryFrom<CommandWire> for Command {
    type Error = EnvelopeError;

    fn try_from(w: CommandWire) -> Result<Self, EnvelopeError> {
        Command::new(w.id, w.ts, w.expires_at, w.printer_id, w.body)
    }
}

impl Command {
    /// Build a command; checks the scope rule. The lifetime is not checked
    /// here: the bridge acks a bad lifetime instead of failing to parse.
    pub fn new(
        id: MessageId,
        ts: Timestamp,
        expires_at: Timestamp,
        printer_id: Option<PrinterId>,
        body: CommandBody,
    ) -> Result<Self, EnvelopeError> {
        body.scope().check(printer_id.as_ref(), body.type_name())?;
        Ok(Command {
            v: ProtocolVersion,
            id,
            ts,
            expires_at,
            printer_id,
            body,
        })
    }

    /// Build a command that expires [`DEFAULT_COMMAND_LIFETIME`] after `ts`.
    pub fn with_default_lifetime(
        id: MessageId,
        ts: Timestamp,
        printer_id: Option<PrinterId>,
        body: CommandBody,
    ) -> Result<Self, EnvelopeError> {
        let secs = DEFAULT_COMMAND_LIFETIME.as_secs() as i64;
        let expires_at = ts.checked_add_seconds(secs).unwrap_or(Timestamp::MAX);
        Command::new(id, ts, expires_at, printer_id, body)
    }

    /// Message ID (`cmd_…`).
    pub fn id(&self) -> &MessageId {
        &self.id
    }

    /// When the cloud created it.
    pub fn ts(&self) -> Timestamp {
        self.ts
    }

    /// When it expires.
    pub fn expires_at(&self) -> Timestamp {
        self.expires_at
    }

    /// The printer, for printer-scoped types.
    pub fn printer_id(&self) -> Option<&PrinterId> {
        self.printer_id.as_ref()
    }

    /// Type and payload.
    pub fn body(&self) -> &CommandBody {
        &self.body
    }

    /// Type and payload, by value.
    pub fn into_body(self) -> CommandBody {
        self.body
    }

    /// `expires_at − ts` in seconds (may be zero or negative).
    pub fn lifetime_secs(&self) -> i64 {
        self.ts.seconds_until(self.expires_at)
    }

    /// The lifetime, checked against [`MAX_COMMAND_LIFETIME`].
    pub fn lifetime(&self) -> Lifetime {
        let secs = self.lifetime_secs();
        if secs <= 0 {
            Lifetime::NotPositive
        } else if secs as u64 > MAX_COMMAND_LIFETIME.as_secs() {
            Lifetime::TooLong(Duration::from_secs(secs as u64))
        } else {
            Lifetime::Valid(Duration::from_secs(secs as u64))
        }
    }

    /// Expired at `now`: `now ≥ expires_at`, or born expired.
    pub fn is_expired_at(&self, now: Timestamp) -> bool {
        now >= self.expires_at || self.expires_at <= self.ts
    }
}

/// `pong` with its envelope (C → B). Not a command: no expiry, no ack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct PongMessage {
    /// Always `0`.
    pub v: ProtocolVersion,
    /// Message ID (`hub_…`).
    pub id: MessageId,
    /// When the hub created it.
    pub ts: Timestamp,
    /// Type and payload.
    #[serde(flatten)]
    pub body: PongBody,
}

/// The `type` and `payload` of a `pong`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(tag = "type", content = "payload")]
pub enum PongBody {
    /// Heartbeat answer with the hub's time.
    #[serde(rename = "pong")]
    Pong(Pong),
}

/// A message from the hub to the bridge (C → B).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum HubMessage {
    /// A heartbeat answer.
    Pong(PongMessage),
    /// A command.
    Command(Box<Command>),
}

impl<'de> Deserialize<'de> for HubMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let value = serde_json::Value::deserialize(deserializer)?;
        let is_pong = value.get("type").and_then(serde_json::Value::as_str) == Some("pong");
        if is_pong {
            PongMessage::deserialize(value)
                .map(HubMessage::Pong)
                .map_err(D::Error::custom)
        } else {
            Command::deserialize(value)
                .map(|c| HubMessage::Command(Box::new(c)))
                .map_err(D::Error::custom)
        }
    }
}

/// The `id` of a message that may not parse, so a malformed command can
/// still be acked `rejected` with reason `malformed`.
pub fn peek_message_id(raw: &serde_json::Value) -> Option<MessageId> {
    raw.get("id")?
        .as_str()
        .and_then(|s| MessageId::parse(s).ok())
}

#[cfg(test)]
mod arbitrary_envelopes {
    use super::*;
    use proptest::prelude::*;

    fn scoped_printer(scope: Scope) -> BoxedStrategy<Option<PrinterId>> {
        match scope {
            Scope::Printer => any::<PrinterId>().prop_map(Some).boxed(),
            Scope::Device => Just(None).boxed(),
            Scope::Either => proptest::option::of(any::<PrinterId>()).boxed(),
        }
    }

    impl Arbitrary for BridgeMessage {
        type Parameters = ();
        type Strategy = BoxedStrategy<Self>;

        fn arbitrary_with((): ()) -> Self::Strategy {
            (any::<MessageId>(), any::<Timestamp>(), any::<BridgeBody>())
                .prop_flat_map(|(id, ts, body)| {
                    scoped_printer(body.scope()).prop_map(move |printer_id| {
                        BridgeMessage::new(id.clone(), ts, printer_id, body.clone()).unwrap()
                    })
                })
                .boxed()
        }
    }

    impl Arbitrary for Command {
        type Parameters = ();
        type Strategy = BoxedStrategy<Self>;

        fn arbitrary_with((): ()) -> Self::Strategy {
            (
                any::<MessageId>(),
                any::<Timestamp>(),
                any::<Timestamp>(),
                any::<CommandBody>(),
            )
                .prop_flat_map(|(id, ts, expires_at, body)| {
                    scoped_printer(body.scope()).prop_map(move |printer_id| {
                        Command::new(id.clone(), ts, expires_at, printer_id, body.clone()).unwrap()
                    })
                })
                .boxed()
        }
    }

    impl Arbitrary for ProtocolVersion {
        type Parameters = ();
        type Strategy = Just<Self>;

        fn arbitrary_with((): ()) -> Self::Strategy {
            Just(ProtocolVersion)
        }
    }
}
