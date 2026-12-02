//! Where the core reads the time for the gate.
//!
//! The gate takes `now` on the bridge's own clock and the measured offset to
//! hub time, and works in hub time itself when the offset is known (gate
//! rules 1, 3 and 6). In the bridge both come from the cloud link's
//! [`refab_link::Clock`]; tests use a fake.

use refab_link::{Clock, ClockStatus};
use refab_protocol::Timestamp;

/// The bridge clock and its measured offset to the hub.
pub trait TimeSource: Send + Sync + 'static {
    /// Now, on the bridge's own wall clock.
    fn now(&self) -> Timestamp;
    /// Hub time minus bridge time, in whole seconds; `None` while unknown.
    fn clock_offset_s(&self) -> Option<i64>;
}

impl TimeSource for Clock {
    fn now(&self) -> Timestamp {
        self.local_timestamp()
    }

    fn clock_offset_s(&self) -> Option<i64> {
        match self.status() {
            ClockStatus::Unknown => None,
            ClockStatus::Known { offset_secs } => Some(offset_secs),
        }
    }
}
