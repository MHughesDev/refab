//! Bridge cloud link for Refab (ADR-0002, ADR-0004, ADR-0015, ADR-0016,
//! ADR-0018).
//!
//! The bridge side of the Device Hub connection
//! (`docs/specs/bridge-hub-protocol.md`, "Authentication and pairing",
//! "Connection lifecycle", "Delivery rules"):
//! - [`cloud`]: pairing with a code, the signed challenge for a session token,
//!   and the outbound WebSocket (rustls with `ring`, the OS trust store);
//! - [`identity`]: the device key (redacted, behind [`DeviceKeyStore`]) and
//!   the approval-token keys pinned at pairing;
//! - [`link`]: the connection loop: `hello` then `state.snapshot` on every
//!   connect, ping/pong, reconnect with [`backoff`];
//! - [`dispatch`]: each command to the handler as it is read, a stop never
//!   waiting for another command's check (G-07);
//! - [`clock`]: the offset to the hub's time, for the gate's clock rule;
//! - [`buffer`]: the bounded outbox that keeps the latest state per printer.
//!
//! The bridge only makes outbound connections; this crate never listens. It
//! never executes, stores or retries a command: each one goes to the
//! [`CommandHandler`] (the gate, in the bridge core) as it is read, and the
//! link sends back the ack the handler returns.

pub mod backoff;
pub mod buffer;
pub mod clock;
pub mod cloud;
pub mod dispatch;
pub mod handler;
pub mod identity;
pub mod link;

pub use backoff::Backoff;
pub use buffer::{OutboundBuffer, Outbox};
pub use clock::{Clock, ClockStatus, MAX_CLOCK_SKEW, SystemWallClock, WallClock};
pub use cloud::{ApiBase, Cloud, ConnectError, PairError};
pub use dispatch::is_stop_direction;
pub use handler::{CommandHandler, SnapshotProvider};
pub use identity::{DeviceIdentity, DeviceKey, DeviceKeyStore, MemoryKeyStore, StoreError};
pub use link::{Link, LinkConfig, LinkExit, LinkHandle, LinkStatus};
