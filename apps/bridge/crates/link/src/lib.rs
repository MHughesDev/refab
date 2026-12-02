//! Bridge cloud link for Refab (ADR-0002, ADR-0004, ADR-0015, ADR-0016,
//! ADR-0018).
//!
//! The bridge side of the Device Hub connection
//! (`docs/specs/bridge-hub-protocol.md`). Being built by M1-04:
//! - [`backoff`]: jittered reconnect backoff, 1 s → 60 s;
//! - [`buffer`]: the bounded outbox that keeps the latest state per printer;
//! - [`clock`]: the offset to the hub's time, for the gate's clock rule.
//!
//! The bridge only makes outbound connections; this crate never listens.

pub mod backoff;
pub mod buffer;
pub mod clock;

pub use backoff::Backoff;
pub use buffer::{OutboundBuffer, Outbox};
pub use clock::{Clock, ClockStatus, MAX_CLOCK_SKEW, SystemWallClock, WallClock};
