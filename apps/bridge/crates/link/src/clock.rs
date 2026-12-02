//! Clock offset between this PC and the hub (ADR-0016; spec "Connection
//! lifecycle").
//!
//! Every `pong` carries the hub's `server_time`. The offset is `server_time`
//! minus the midpoint of the `ping`'s send and the `pong`'s arrival, on this
//! PC's clock. The measurement is anchored to the monotonic clock, so a change
//! of the PC clock after it shows at once. The offset is unknown until the
//! first `pong` and stays known across reconnects.
//!
//! The link only measures. The gate (layer 2) decides: it refuses heat, move,
//! start and resume while [`Clock::status`] is unknown or over
//! [`MAX_CLOCK_SKEW`] (gate rule 3).

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use refab_protocol::Timestamp;
use tokio::time::Instant;

/// Largest offset at which heat, move and start are allowed (ADR-0016).
pub const MAX_CLOCK_SKEW: Duration = Duration::from_secs(30);

/// The PC's wall clock. Tests use a fake one.
pub trait WallClock: Send + Sync + 'static {
    /// The current time.
    fn now(&self) -> SystemTime;
}

/// The real wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemWallClock;

impl WallClock for SystemWallClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// What the link knows about the offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockStatus {
    /// No `pong` yet.
    Unknown,
    /// Hub time minus PC time, in whole seconds (positive: the PC is behind).
    Known {
        /// The offset.
        offset_secs: i64,
    },
}

impl ClockStatus {
    /// Known and at most `max` either way.
    pub fn is_within(self, max: Duration) -> bool {
        match self {
            ClockStatus::Unknown => false,
            ClockStatus::Known { offset_secs } => offset_secs.unsigned_abs() <= max.as_secs(),
        }
    }
}

impl fmt::Display for ClockStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClockStatus::Unknown => f.write_str("unknown"),
            ClockStatus::Known { offset_secs } => write!(f, "{offset_secs:+} s"),
        }
    }
}

/// One measurement: the hub's time at a monotonic instant.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    /// Hub time at `at`, in Unix milliseconds.
    hub_ms: i128,
    at: Instant,
}

/// The measured clock offset, shared between the link and its readers.
#[derive(Clone)]
pub struct Clock {
    anchor: Arc<Mutex<Option<Anchor>>>,
    wall: Arc<dyn WallClock>,
}

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clock")
            .field("status", &self.status())
            .finish()
    }
}

impl Default for Clock {
    fn default() -> Self {
        Clock::new(Arc::new(SystemWallClock))
    }
}

fn unix_ms(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i128,
        Err(e) => -(e.duration().as_millis() as i128),
    }
}

impl Clock {
    /// A clock with no measurement yet.
    pub fn new(wall: Arc<dyn WallClock>) -> Self {
        Clock {
            anchor: Arc::new(Mutex::new(None)),
            wall,
        }
    }

    /// The PC's wall-clock time now.
    pub fn local_now(&self) -> SystemTime {
        self.wall.now()
    }

    /// The PC's wall-clock time now as a protocol timestamp (whole seconds).
    pub fn local_timestamp(&self) -> Timestamp {
        let secs = unix_ms(self.wall.now()).div_euclid(1000);
        i64::try_from(secs)
            .ok()
            .and_then(Timestamp::from_unix_seconds)
            .unwrap_or(if secs < 0 {
                Timestamp::MIN
            } else {
                Timestamp::MAX
            })
    }

    /// Record a `pong`: the hub said `server_time`; the `ping` it answers left
    /// at `ping_sent` and the `pong` arrived at `pong_received` (monotonic).
    /// Use the arrival for both when the `ping` is not known.
    pub fn record(&self, server_time: Timestamp, ping_sent: Instant, pong_received: Instant) {
        let sent = ping_sent.min(pong_received);
        let midpoint = sent + (pong_received - sent) / 2;
        let hub_ms = i128::from(server_time.unix_seconds()) * 1000;
        *self.anchor.lock().unwrap_or_else(|e| e.into_inner()) = Some(Anchor {
            hub_ms,
            at: midpoint,
        });
    }

    /// Forget the measurement (only for tests and a re-pair).
    pub fn reset(&self) {
        *self.anchor.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn hub_ms_now(&self) -> Option<i128> {
        let anchor = (*self.anchor.lock().unwrap_or_else(|e| e.into_inner()))?;
        let now = Instant::now();
        let elapsed = if now >= anchor.at {
            (now - anchor.at).as_millis() as i128
        } else {
            -((anchor.at - now).as_millis() as i128)
        };
        Some(anchor.hub_ms + elapsed)
    }

    /// Unknown, or the offset (hub minus PC) in whole seconds.
    pub fn status(&self) -> ClockStatus {
        match self.hub_ms_now() {
            None => ClockStatus::Unknown,
            Some(hub_ms) => {
                let diff = hub_ms - unix_ms(self.wall.now());
                // Round half away from zero to whole seconds.
                let secs = (diff + diff.signum() * 500) / 1000;
                ClockStatus::Known {
                    offset_secs: i64::try_from(secs).unwrap_or(if secs < 0 {
                        i64::MIN
                    } else {
                        i64::MAX
                    }),
                }
            }
        }
    }

    /// The hub's time now, estimated from the last measurement.
    pub fn hub_now(&self) -> Option<Timestamp> {
        let secs = self.hub_ms_now()?.div_euclid(1000);
        i64::try_from(secs)
            .ok()
            .and_then(Timestamp::from_unix_seconds)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A wall clock tests set by hand.
    #[derive(Clone)]
    pub(crate) struct FakeWall(pub Arc<Mutex<SystemTime>>);

    impl FakeWall {
        pub(crate) fn at_unix(secs: u64) -> Self {
            FakeWall(Arc::new(Mutex::new(UNIX_EPOCH + Duration::from_secs(secs))))
        }

        pub(crate) fn advance(&self, by: Duration) {
            *self.0.lock().unwrap() += by;
        }

        pub(crate) fn set_back(&self, by: Duration) {
            *self.0.lock().unwrap() -= by;
        }
    }

    impl WallClock for FakeWall {
        fn now(&self) -> SystemTime {
            *self.0.lock().unwrap()
        }
    }

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_unix_seconds(secs).unwrap()
    }

    const T0: u64 = 1_796_000_000;

    #[tokio::test(start_paused = true)]
    async fn clock_offset_from_pong_server_time() {
        let wall = FakeWall::at_unix(T0);
        let clock = Clock::new(Arc::new(wall.clone()));
        assert_eq!(clock.status(), ClockStatus::Unknown);
        assert!(!clock.status().is_within(MAX_CLOCK_SKEW));
        assert_eq!(clock.hub_now(), None);

        // Ping out, 2 s round trip, the hub answers 45 s ahead of the PC.
        let sent = Instant::now();
        tokio::time::advance(Duration::from_secs(2)).await;
        wall.advance(Duration::from_secs(2));
        let received = Instant::now();
        // Hub time at the midpoint (T0 + 1 s) is T0 + 46.
        clock.record(ts(T0 as i64 + 46), sent, received);
        assert_eq!(clock.status(), ClockStatus::Known { offset_secs: 45 });
        assert!(!clock.status().is_within(MAX_CLOCK_SKEW));
        assert_eq!(clock.hub_now(), Some(ts(T0 as i64 + 47)));

        // Time passes on both clocks: the offset holds.
        tokio::time::advance(Duration::from_secs(100)).await;
        wall.advance(Duration::from_secs(100));
        assert_eq!(clock.status(), ClockStatus::Known { offset_secs: 45 });

        // The user sets the PC clock back 40 s: seen at once, no pong needed.
        wall.set_back(Duration::from_secs(40));
        assert_eq!(clock.status(), ClockStatus::Known { offset_secs: 85 });

        // A new pong replaces the measurement: now 5 s behind the hub.
        let now_pc = unix_ms(wall.now()) / 1000;
        let at = Instant::now();
        clock.record(ts(now_pc as i64 + 5), at, at);
        assert_eq!(clock.status(), ClockStatus::Known { offset_secs: 5 });
        assert!(clock.status().is_within(MAX_CLOCK_SKEW));

        // The hub behind the PC: negative offset; exactly 30 s is still within.
        clock.record(ts(now_pc as i64 - 30), at, at);
        assert_eq!(clock.status(), ClockStatus::Known { offset_secs: -30 });
        assert!(clock.status().is_within(MAX_CLOCK_SKEW));
        clock.record(ts(now_pc as i64 - 31), at, at);
        assert!(!clock.status().is_within(MAX_CLOCK_SKEW));

        clock.reset();
        assert_eq!(clock.status(), ClockStatus::Unknown);
    }

    #[test]
    fn local_timestamp_is_whole_seconds() {
        let wall = FakeWall::at_unix(T0);
        wall.advance(Duration::from_millis(999));
        let clock = Clock::new(Arc::new(wall));
        assert_eq!(clock.local_timestamp(), ts(T0 as i64));
    }
}
