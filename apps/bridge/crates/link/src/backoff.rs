//! Reconnect backoff (spec "Connection lifecycle"): retry `n` (from 0) waits
//! a random time between `d/2` and `d`, where `d = min(max, min·2ⁿ)`, and
//! never less than `min`. Defaults: 1 s to 60 s. The link resets the count
//! once a connection has received a `pong`.

use std::fmt;
use std::time::Duration;

/// Shortest wait between connection attempts.
pub const BACKOFF_MIN: Duration = Duration::from_secs(1);
/// Longest wait between connection attempts.
pub const BACKOFF_MAX: Duration = Duration::from_secs(60);

/// A uniform random number in `[0, 1)`.
pub type JitterSource = Box<dyn FnMut() -> f64 + Send + Sync>;

/// A uniform number in `[0, 1)` from the OS generator; `1.0`'s neighbour
/// (the longest wait) if the OS generator fails.
fn os_unit() -> f64 {
    let mut bytes = [0u8; 8];
    match getrandom::fill(&mut bytes) {
        Ok(()) => (u64::from_le_bytes(bytes) >> 11) as f64 / (1u64 << 53) as f64,
        Err(_) => 1.0 - f64::EPSILON,
    }
}

/// Jittered exponential backoff.
pub struct Backoff {
    attempt: u32,
    min: Duration,
    max: Duration,
    jitter: JitterSource,
}

impl fmt::Debug for Backoff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Backoff")
            .field("attempt", &self.attempt)
            .field("min", &self.min)
            .field("max", &self.max)
            .finish_non_exhaustive()
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Backoff::new(BACKOFF_MIN, BACKOFF_MAX)
    }
}

impl Backoff {
    /// Backoff from `min` to `max`, jittered by the OS random generator.
    pub fn new(min: Duration, max: Duration) -> Self {
        Backoff::with_jitter(min, max, Box::new(os_unit))
    }

    /// Backoff with a given jitter source (tests).
    pub fn with_jitter(min: Duration, max: Duration, jitter: JitterSource) -> Self {
        let min = min.max(Duration::from_millis(1));
        Backoff {
            attempt: 0,
            min,
            max: max.max(min),
            jitter,
        }
    }

    /// How many waits since the last reset.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// The ceiling `d` for retry `n`: `min(max, min·2ⁿ)`.
    pub fn ceiling(&self, n: u32) -> Duration {
        let factor = 1u32.checked_shl(n.min(31)).unwrap_or(u32::MAX);
        self.min.saturating_mul(factor).min(self.max)
    }

    /// The next wait, and count it.
    pub fn next_delay(&mut self) -> Duration {
        let ceiling = self.ceiling(self.attempt);
        let floor = (ceiling / 2).max(self.min);
        let unit = (self.jitter)().clamp(0.0, 1.0);
        let delay = floor + (ceiling - floor).mul_f64(unit);
        self.attempt = self.attempt.saturating_add(1);
        delay.clamp(self.min, self.max)
    }

    /// Sleep for the next wait (tokio time, so tests can pause it).
    pub async fn wait(&mut self) -> Duration {
        let delay = self.next_delay();
        tokio::time::sleep(delay).await;
        delay
    }

    /// Start again from `min` (after a healthy connection).
    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::time::Instant;

    /// A jitter source that replays `values`, then repeats the last one.
    fn scripted(values: &[f64]) -> JitterSource {
        let values = Arc::new(Mutex::new(values.to_vec()));
        Box::new(move || {
            let mut v = values.lock().unwrap();
            if v.len() > 1 { v.remove(0) } else { v[0] }
        })
    }

    #[tokio::test(start_paused = true)]
    async fn backoff_1s_to_60s_jittered() {
        // Lowest jitter: the floor of each step, d/2 but never under 1 s.
        let mut low = Backoff::with_jitter(BACKOFF_MIN, BACKOFF_MAX, scripted(&[0.0]));
        // Highest jitter: the ceiling d = min(60 s, 2ⁿ s).
        let mut high = Backoff::with_jitter(BACKOFF_MIN, BACKOFF_MAX, scripted(&[1.0]));
        let lows = [1, 1, 2, 4, 8, 16, 30, 30, 30];
        let highs = [1, 2, 4, 8, 16, 32, 60, 60, 60];
        for (n, (lo, hi)) in lows.iter().zip(highs).enumerate() {
            let start = Instant::now();
            let waited = low.wait().await;
            assert_eq!(waited, Duration::from_secs(*lo), "low, retry {n}");
            // Paused time: the sleep advanced the clock by exactly the wait.
            assert_eq!(Instant::now() - start, waited);
            let start = Instant::now();
            let waited = high.wait().await;
            assert_eq!(waited, Duration::from_secs(hi), "high, retry {n}");
            assert_eq!(Instant::now() - start, waited);
        }

        // Jitter spreads within [d/2, d] and never leaves 1 s to 60 s.
        let mut real = Backoff::default();
        let mut seen = std::collections::BTreeSet::new();
        for n in 0..40 {
            let ceiling = real.ceiling(n);
            let waited = real.wait().await;
            assert!(
                waited >= (ceiling / 2).max(BACKOFF_MIN),
                "retry {n}: {waited:?}"
            );
            assert!(waited <= ceiling, "retry {n}: {waited:?}");
            assert!((BACKOFF_MIN..=BACKOFF_MAX).contains(&waited));
            if n >= 10 {
                seen.insert(waited.as_millis());
            }
        }
        assert!(seen.len() > 1, "jitter varies the wait: {seen:?}");

        // A mid value lands mid-range; reset starts again at 1 s.
        let mut mid = Backoff::with_jitter(BACKOFF_MIN, BACKOFF_MAX, scripted(&[0.5]));
        for _ in 0..4 {
            mid.next_delay();
        }
        assert_eq!(mid.next_delay(), Duration::from_secs(12)); // d = 16: 8 + 4
        mid.reset();
        assert_eq!(mid.attempt(), 0);
        let start = Instant::now();
        assert_eq!(mid.wait().await, Duration::from_secs(1));
        assert_eq!(Instant::now() - start, Duration::from_secs(1));
    }

    #[test]
    fn huge_attempt_counts_stay_at_the_cap() {
        let mut b = Backoff::with_jitter(BACKOFF_MIN, BACKOFF_MAX, scripted(&[1.0]));
        b.attempt = u32::MAX - 1;
        assert_eq!(b.next_delay(), BACKOFF_MAX);
        assert_eq!(b.next_delay(), BACKOFF_MAX);
        assert!(os_unit() < 1.0);
    }
}
