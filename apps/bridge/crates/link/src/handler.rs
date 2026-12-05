//! What the link needs from the rest of the bridge.
//!
//! The link never executes, stores or retries a command. It hands each parsed
//! command to a [`CommandHandler`] (the bridge core, which runs the dedupe
//! store and the local safety gate, then the driver) as it is read, and
//! sends back the ack the handler returns. The state snapshot it sends on every connect comes
//! from a [`SnapshotProvider`].

use std::future::Future;

use refab_protocol::events::StateSnapshot;
use refab_protocol::{Ack, Command};

/// Receives every command from the hub, once, as it arrives.
pub trait CommandHandler: Send + Sync + 'static {
    /// Decide on `command` and return its ack. Expiry, dedupe and the safety
    /// gate are the handler's (spec "Delivery rules"); the link checks none of
    /// them. Return promptly: run the command elsewhere and report its
    /// `result` through the link's outbox. The ack's `command_id` must be the
    /// command's ID.
    ///
    /// Called the moment the command is read, in the order read; what runs
    /// before the future is polled is the handler's receipt. The future runs
    /// on its own task: at once for a stop-direction command, otherwise
    /// once the earlier commands it must follow are decided
    /// ([`crate::dispatch`], G-07).
    fn handle(&self, command: Command) -> impl Future<Output = Ack> + Send + 'static;
}

/// Supplies the full state of every printer, sent after `hello` on every
/// connect (ADR-0004).
pub trait SnapshotProvider: Send + Sync + 'static {
    /// The current state of every configured printer.
    fn snapshot(&self) -> impl Future<Output = StateSnapshot> + Send;
}
