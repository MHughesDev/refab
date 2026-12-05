//! The injected clock (ADR-0020).
//!
//! Drivers read time only through a [`Clock`], never from `std::time` or
//! `tokio::time` directly. [`TokioClock`] is built on tokio time, so a test
//! under `#[tokio::test(start_paused = true)]` makes every driver timeout
//! deterministic and instant.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::time::Instant;

/// A source of time for drivers.
pub trait Clock: Send + Sync + fmt::Debug {
    fn now(&self) -> Instant;
    fn sleep_until(&self, deadline: Instant) -> BoxFuture<'static, ()>;
}

/// The clock drivers are handed: shared and dyn.
pub type SharedClock = Arc<dyn Clock>;

/// The production clock: tokio time (pausable in tests).
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioClock;

impl TokioClock {
    pub fn shared() -> SharedClock {
        Arc::new(TokioClock)
    }
}

impl Clock for TokioClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep_until(&self, deadline: Instant) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep_until(deadline))
    }
}

/// The deadline passed before the future completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elapsed;

impl fmt::Display for Elapsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("deadline elapsed")
    }
}

impl std::error::Error for Elapsed {}

/// Helpers on any clock.
pub trait ClockExt: Clock {
    /// Sleeps for `duration` on this clock.
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        self.sleep_until(self.now() + duration)
    }

    /// Runs `fut`, giving up after `duration` on this clock.
    fn timeout<F>(
        &self,
        duration: Duration,
        fut: F,
    ) -> impl Future<Output = Result<F::Output, Elapsed>> + Send
    where
        F: Future + Send,
    {
        let sleep = self.sleep(duration);
        async move {
            tokio::select! {
                biased;
                out = fut => Ok(out),
                () = sleep => Err(Elapsed),
            }
        }
    }
}

impl<C: Clock + ?Sized> ClockExt for C {}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn timeout_fires_at_deadline_with_paused_time() {
        let clock = TokioClock::shared();
        let start = clock.now();
        let out = clock
            .timeout(Duration::from_secs(30), std::future::pending::<()>())
            .await;
        assert_eq!(out, Err(Elapsed));
        // Paused time auto-advances exactly to the deadline: no real sleeping.
        assert_eq!(clock.now() - start, Duration::from_secs(30));
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_passes_value_through_before_deadline() {
        let clock = TokioClock::shared();
        let c2 = clock.clone();
        let out = clock
            .timeout(Duration::from_secs(5), async move {
                c2.sleep(Duration::from_secs(4)).await;
                7
            })
            .await;
        assert_eq!(out, Ok(7));
    }
}
