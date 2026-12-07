//! A network printer known by the identity it reports (ADR-0045, "Identity
//! and changed addresses"): at its stored address, a printer that reports
//! another identity is never driven.
//!
//! [`IdentityGuard`] wraps the driver. After every `connect` (and
//! `detect`, which reads the identity again) it compares the identity the
//! driver read with the one stored in the printer's discovery key. On a
//! mismatch it disconnects at once and refuses everything but the
//! stop-direction calls, with `different_printer`; `connect` fails with the
//! same code, so the printer's state is `error` `different_printer`.

use futures::stream::BoxStream;
use refab_driver::{
    Axes, Capabilities, DriverError, Heater, Jpeg, LocalJob, PreparedJob, PrinterDriver,
    PrinterEvent, PrinterQuery, PrinterState, QueryAnswer, RelativeMove, Result, async_trait,
};

use super::{code, identity_hash};

/// The identity a driver read, if any.
pub type IdentityOf<D> = fn(&D) -> Option<String>;

/// A driver whose identity must hash to `expected`.
pub struct IdentityGuard<D> {
    inner: D,
    expected: String,
    identity: IdentityOf<D>,
    mismatch: bool,
}

impl<D: PrinterDriver> IdentityGuard<D> {
    /// Guards `inner`: `expected` is the SHA-256 (hex) from the discovery
    /// key, `identity` reads what the driver last learned.
    pub fn new(inner: D, expected: String, identity: IdentityOf<D>) -> Self {
        IdentityGuard {
            inner,
            expected,
            identity,
            mismatch: false,
        }
    }

    fn different() -> DriverError {
        DriverError::Printer {
            code: code::DIFFERENT_PRINTER.into(),
            message: "another printer answers at this address; it is not driven".into(),
        }
    }

    fn refuse_if_different(&self) -> Result<()> {
        if self.mismatch {
            Err(Self::different())
        } else {
            Ok(())
        }
    }

    /// After a read of the identity: a different one ends the connection.
    async fn check(&mut self) -> Result<()> {
        match (self.identity)(&self.inner) {
            Some(id) if identity_hash(&id) != self.expected => {
                self.mismatch = true;
                tracing::warn!("a different printer answers at the stored address; not driven");
                let _ = self.inner.disconnect().await;
                Err(Self::different())
            }
            _ => Ok(()),
        }
    }
}

#[async_trait]
impl<D: PrinterDriver> PrinterDriver for IdentityGuard<D> {
    async fn connect(&mut self) -> Result<Capabilities> {
        self.mismatch = false;
        let caps = self.inner.connect().await?;
        self.check().await?;
        Ok(caps)
    }

    async fn disconnect(&mut self) -> Result<()> {
        self.inner.disconnect().await
    }

    async fn detect(
        &mut self,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<Capabilities> {
        self.refuse_if_different()?;
        let caps = self.inner.detect(allow).await?;
        self.check().await?;
        Ok(caps)
    }

    fn events(&self) -> BoxStream<'static, PrinterEvent> {
        self.inner.events()
    }

    async fn state(&self) -> Result<PrinterState> {
        if self.mismatch {
            return Ok(PrinterState::error(
                code::DIFFERENT_PRINTER,
                "another printer answers at this address",
            ));
        }
        self.inner.state().await
    }

    async fn prepare_job(&mut self, job: &LocalJob) -> Result<PreparedJob> {
        self.refuse_if_different()?;
        self.inner.prepare_job(job).await
    }

    async fn start_job(&mut self, job: &PreparedJob) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.start_job(job).await
    }

    async fn pause(&mut self) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.pause().await
    }

    async fn resume(&mut self) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.resume().await
    }

    async fn cancel(&mut self) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.cancel().await
    }

    /// Always passed on: stopping is the safe direction.
    async fn emergency_stop(&mut self) -> Result<()> {
        self.inner.emergency_stop().await
    }

    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.set_temperature(heater, celsius).await
    }

    async fn home(&mut self, axes: Axes) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.home(axes).await
    }

    async fn move_axes(&mut self, mv: RelativeMove) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.move_axes(mv).await
    }

    async fn send_gcode(&mut self, line: &str) -> Result<()> {
        self.refuse_if_different()?;
        self.inner.send_gcode(line).await
    }

    async fn query(
        &mut self,
        query: PrinterQuery,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<QueryAnswer> {
        self.refuse_if_different()?;
        self.inner.query(query, allow).await
    }

    async fn snapshot(&self) -> Result<Option<Jpeg>> {
        self.refuse_if_different()?;
        self.inner.snapshot().await
    }
}
