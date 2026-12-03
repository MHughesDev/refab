//! Printer driver interface for the Refab bridge (ADR-0011, ADR-0018, ADR-0020).
//!
//! The `PrinterDriver` trait, normalized printer types, the transport traits,
//! the injected clock and the conformance test kit every driver crate runs.
//! Depends on no other Refab crate. The contract is
//! `docs/specs/printer-driver-interface.md`.

pub mod clock;
pub mod conformance;
pub mod driver;
pub mod error;
pub mod null;
pub mod transport;
pub mod types;

pub use async_trait::async_trait;
pub use futures::stream::BoxStream;

pub use clock::{Clock, ClockExt, Elapsed, SharedClock, TokioClock};
pub use driver::PrinterDriver;
pub use error::{DriverError, Result, TransportError};
pub use transport::{
    ByteStream, DisconnectSignal, DisconnectTrigger, Message, MessageConnection, MessageTransport,
    RequestTransport, StreamConnection, StreamTransport, disconnect_signal,
};
pub use types::{
    Axes, AxisLimits, BuildVolume, CameraKind, Capabilities, DetectedProfile, Heater, HeaterInfo,
    JobLocation, Jpeg, Leveling, LocalJob, PreparedJob, PrinterEvent, PrinterState, ProbeOffset,
    RelativeMove, Temperature, error_code,
};

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-driver");
    }
}
