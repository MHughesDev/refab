//! The `PrinterDriver` trait (spec: printer-driver-interface, ADR-0011).
//!
//! The signature matches the spec exactly. `async_trait` keeps the trait
//! dyn-compatible, so the printer manager holds `Box<dyn PrinterDriver>`.

use async_trait::async_trait;
use futures::stream::BoxStream;

use crate::error::{DriverError, Result};
use crate::types::{
    Axes, Capabilities, Heater, Jpeg, LocalJob, PreparedJob, PrinterEvent, PrinterQuery,
    PrinterState, QueryAnswer, RelativeMove,
};

/// One printer brand's driver. Behaviour every implementation guarantees is
/// listed in the spec ("Behaviour every driver guarantees") and checked by
/// [`crate::conformance::run`].
#[async_trait]
pub trait PrinterDriver: Send + Sync {
    /// Static info + what this printer can do. Re-detected on connect.
    async fn connect(&mut self) -> Result<Capabilities>;
    async fn disconnect(&mut self) -> Result<()>;
    /// Reads everything the printer reports about itself, through
    /// read-only queries only, each one passed to `allow` (the bridge's
    /// gate) before it is sent; a refused query is not sent. Only while
    /// idle with no job. Default: `Unsupported`.
    async fn detect(
        &mut self,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<Capabilities> {
        let _ = allow;
        Err(DriverError::Unsupported("detection".into()))
    }

    /// Stream of normalized state/telemetry updates.
    fn events(&self) -> BoxStream<'static, PrinterEvent>;
    async fn state(&self) -> Result<PrinterState>;

    /// Jobs. `prepare` makes the file available to the printer
    /// (upload for Wi-Fi printers, local cache for USB streaming).
    async fn prepare_job(&mut self, job: &LocalJob) -> Result<PreparedJob>;
    async fn start_job(&mut self, job: &PreparedJob) -> Result<()>;
    async fn pause(&mut self) -> Result<()>;
    async fn resume(&mut self) -> Result<()>;
    async fn cancel(&mut self) -> Result<()>;
    async fn emergency_stop(&mut self) -> Result<()>;

    /// Manual control (each gated by capabilities and the safety gate).
    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()>;
    async fn home(&mut self, axes: Axes) -> Result<()>;
    async fn move_axes(&mut self, mv: RelativeMove) -> Result<()>;
    async fn send_gcode(&mut self, line: &str) -> Result<()>; // only if allowed

    /// One named, read-only question (`printer.query`). Each request the
    /// driver would send goes to `allow` (the bridge's gate) first; a
    /// refused one is not sent (`WrongState`). Only while `Idle` or
    /// `Paused`. Changes nothing the driver reports. Default: `Unsupported`.
    async fn query(
        &mut self,
        query: PrinterQuery,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<QueryAnswer> {
        let _ = allow;
        Err(DriverError::Unsupported(format!(
            "the {query} query: this printer's driver answers no printer queries"
        )))
    }

    /// Camera, if any.
    async fn snapshot(&self) -> Result<Option<Jpeg>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Compile-time proof that the trait is dyn-compatible and that a boxed
    // driver can move between tasks, as the printer manager needs.
    #[allow(dead_code)]
    fn assert_object_safe(driver: Box<dyn PrinterDriver>) -> Box<dyn PrinterDriver + Send + Sync> {
        driver
    }

    #[test]
    fn trait_is_object_safe() {
        fn is_send_sync<T: Send + Sync + ?Sized>() {}
        is_send_sync::<dyn PrinterDriver>();
        let f: fn(Box<dyn PrinterDriver>) -> Box<dyn PrinterDriver + Send + Sync> =
            assert_object_safe;
        let _ = f;
    }
}
