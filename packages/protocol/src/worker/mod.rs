//! The worker protocol, version 1 (`docs/specs/worker-protocol.md`,
//! ADR-0031, ADR-0032): how the server runs a Python worker of Photos → CAD
//! as a separate process and talks to it over its standard input and
//! output, one JSON object per line.
//!
//! The server (`services/api › workers`, P1-04) sends [`HostMessage`]s and
//! reads [`WorkerMessage`]s; the Python side (`services/workers`, P1-05)
//! uses the pydantic models generated from the same types. Each task's
//! `params` and `data` are typed in [`tasks`]. Nothing a worker is given is
//! a secret.

pub mod framing;
mod messages;
mod names;
pub mod tasks;

#[cfg(test)]
mod tests;

pub use framing::{FrameError, MAX_LINE_BYTES, decode_line, encode_line};
pub use messages::{
    Cancel, CancelReason, Engine, ErrorCode, Fraction, Gpu, GpuVendor, Hello, HostMessage, Input,
    JsonObject, Limits, Output, Progress, Run, RunError, RunResult, Task, Tier, Version, Warning,
    WorkerMessage,
};
pub use names::{NameError, OutputName, RunId, RunPath, StageName, WarningCode};
pub use tasks::{TaskData, TaskParams};

/// The protocol version, `v` in `hello` and `run`.
pub const PROTOCOL_VERSION: u64 = Version::V1;

/// A worker sends `hello` within this many seconds of starting
/// (`start_timeout`).
pub const HELLO_TIMEOUT_S: u64 = 30;

/// A worker sends `progress` at least this often, in seconds (heartbeat).
pub const HEARTBEAT_S: u64 = 30;

/// With no message for this many seconds the host ends the attempt
/// (`stalled`).
pub const STALLED_AFTER_S: u64 = 120;

/// After `cancel`, or after its last message, a worker exits within this
/// many seconds, or the host ends its job.
pub const EXIT_GRACE_S: u64 = 10;

/// A worker sends at most this many `progress` messages a second.
pub const MAX_PROGRESS_PER_S: u32 = 4;

/// The bundle's roots for the worker protocol (`schema.rs`): both
/// directions' messages and every task's params and data, so the generated
/// TypeScript and pydantic models hold them all.
pub fn schema_roots(generator: &mut schemars::SchemaGenerator) -> Vec<serde_json::Value> {
    use tasks::*;
    vec![
        generator.subschema_for::<WorkerMessage>().to_value(),
        generator.subschema_for::<HostMessage>().to_value(),
        generator.subschema_for::<EchoParams>().to_value(),
        generator.subschema_for::<ReconstructParams>().to_value(),
        generator.subschema_for::<ReconstructData>().to_value(),
        generator.subschema_for::<Markers>().to_value(),
        generator.subschema_for::<CleanScaleParams>().to_value(),
        generator.subschema_for::<CleanScaleData>().to_value(),
        generator.subschema_for::<RenderParams>().to_value(),
        generator.subschema_for::<InspectData>().to_value(),
        generator.subschema_for::<MeasureParams>().to_value(),
        generator.subschema_for::<MeasureData>().to_value(),
        generator.subschema_for::<BuildParams>().to_value(),
        generator.subschema_for::<BuildData>().to_value(),
    ]
}
