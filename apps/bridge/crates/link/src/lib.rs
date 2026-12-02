//! Bridge cloud link for Refab (ADR-0002, ADR-0004, ADR-0015, ADR-0016,
//! ADR-0018).
//!
//! The bridge side of the Device Hub connection
//! (`docs/specs/bridge-hub-protocol.md`). Being built by M1-04:
//! - [`clock`]: the offset to the hub's time, for the gate's clock rule.
//!
//! The bridge only makes outbound connections; this crate never listens.

pub mod clock;

pub use clock::{Clock, ClockStatus, MAX_CLOCK_SKEW, SystemWallClock, WallClock};
