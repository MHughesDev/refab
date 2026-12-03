//! Handing commands to a bridge. The Device Hub (M1-08) implements
//! [`CommandRelay`]: it stamps each command with a fresh ID and an expiry,
//! sends it once over the bridge's live loopback session and never re-sends
//! it (ADR-0003, ADR-0016, ADR-0028). Until a hub is wired in, [`NoHub`]
//! refuses every send as not connected.
//!
//! A command for a printer's work (a manual control, Stop Printer,
//! `printer.remove`) is sent with [`CommandRelay::send_with_lifetime`] and
//! the printer's command lifetime (`command_expiry_s`), like the job
//! runtime's commands; configuration and discovery use [`CommandRelay::send`]
//! and the hub's default of 60 s (jobs-api spec, "One command lifetime").

use std::time::Duration;

use async_trait::async_trait;
use refab_protocol::{CommandBody, DeviceId, PrinterId};

/// Why a command could not be handed over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayError {
    /// The bridge has no live session.
    NotConnected,
    /// The hub refused or failed (no secret in the message).
    Failed(String),
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RelayError::NotConnected => f.write_str("the bridge is not connected"),
            RelayError::Failed(why) => write!(f, "the command could not be sent: {why}"),
        }
    }
}

impl std::error::Error for RelayError {}

/// Sends commands to bridges.
#[async_trait]
pub trait CommandRelay: Send + Sync + 'static {
    /// Send `body` to `device` (for `printer`, when printer-scoped), once.
    /// The body may hold a secret (`printer.add`'s access code): the relay
    /// sends it over the bridge's loopback session and never stores or logs
    /// it.
    async fn send(
        &self,
        device: &DeviceId,
        printer: Option<&PrinterId>,
        body: CommandBody,
    ) -> Result<(), RelayError>;

    /// [`CommandRelay::send`] with the command's lifetime: `expires_at` is
    /// `ts` + `lifetime` (clamped to 1–600 s by the hub; `None` is the
    /// hub's default). A relay that does not stamp commands itself (a test
    /// double) has nothing to apply it to and sends as `send` does.
    async fn send_with_lifetime(
        &self,
        device: &DeviceId,
        printer: Option<&PrinterId>,
        body: CommandBody,
        lifetime: Option<Duration>,
    ) -> Result<(), RelayError> {
        let _ = lifetime;
        self.send(device, printer, body).await
    }
}

/// No Device Hub: every bridge is offline.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHub;

#[async_trait]
impl CommandRelay for NoHub {
    async fn send(
        &self,
        _device: &DeviceId,
        _printer: Option<&PrinterId>,
        _body: CommandBody,
    ) -> Result<(), RelayError> {
        Err(RelayError::NotConnected)
    }
}
