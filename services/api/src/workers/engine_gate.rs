//! The engine pack's gate (`worker-protocol.md`, "Adding, updating and
//! removing it"; P1-26): the tray changes `<install>\engines\alicevision\`
//! only while no scan is queued, starting, running or being submitted, and
//! no scan starts while it does.
//!
//! The tray asks for a hold (`POST /v1/compute/engine/hold`), renames the
//! folders, then asks the server to read the manifest again
//! (`POST /v1/compute/engine/reload`), which ends the hold. A hold the tray
//! never ends lapses after [`HOLD_FOR`].
//!
//! The race between a scan being submitted and a hold is closed by order: a
//! submission takes a ticket ([`EngineGate::begin_scan`]) before it plans
//! and keeps it until its run is in the host's table; a hold counts the
//! tickets out and the scans in the table under the same lock. Whichever
//! comes first, the other sees it.

use std::time::{Duration, Instant};

/// How long a hold lasts at most.
pub const HOLD_FOR: Duration = Duration::from_secs(120);

/// A scan is queued, starting, running or being submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanRunning;

impl std::fmt::Display for ScanRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("A scan is running. Try again once it is done.")
    }
}

/// The hold and the scans being submitted.
#[derive(Debug, Default)]
pub struct EngineGate {
    held_until: Option<Instant>,
    submitting: usize,
}

impl EngineGate {
    /// The engine is held at `now`.
    pub fn held(&self, now: Instant) -> bool {
        self.held_until.is_some_and(|until| now < until)
    }

    /// A scan is being submitted: `false` (and nothing counted) while the
    /// engine is held. Each `true` is matched by one [`Self::end_scan`].
    pub fn begin_scan(&mut self, now: Instant) -> bool {
        if self.held(now) {
            return false;
        }
        self.submitting += 1;
        true
    }

    /// The submission ended: its run is in the table, or it was refused.
    pub fn end_scan(&mut self) {
        self.submitting = self.submitting.saturating_sub(1);
    }

    /// Scans being submitted.
    pub fn submitting(&self) -> usize {
        self.submitting
    }

    /// Hold the engine for [`HOLD_FOR`] from `now`, unless a scan is being
    /// submitted or `scans_live` (queued, starting or running) is not 0. A
    /// hold already in place is renewed.
    pub fn hold(&mut self, now: Instant, scans_live: usize) -> Result<(), ScanRunning> {
        if scans_live > 0 || self.submitting > 0 {
            return Err(ScanRunning);
        }
        self.held_until = Some(now + HOLD_FOR);
        Ok(())
    }

    /// End the hold.
    pub fn release(&mut self) {
        self.held_until = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_pack_never_changes_while_a_scan_runs_gate() {
        let now = Instant::now();
        let mut gate = EngineGate::default();
        // A scan in the table refuses a hold.
        assert_eq!(gate.hold(now, 1), Err(ScanRunning));
        assert!(!gate.held(now));
        // A scan being submitted refuses it too.
        assert!(gate.begin_scan(now));
        assert_eq!(gate.hold(now, 0), Err(ScanRunning));
        gate.end_scan();
        // With none, the hold is taken and a new scan is refused.
        gate.hold(now, 0).unwrap();
        assert!(gate.held(now));
        assert!(!gate.begin_scan(now));
        assert_eq!(gate.submitting(), 0);
        // Released: scans go again.
        gate.release();
        assert!(gate.begin_scan(now));
        gate.end_scan();
    }

    #[test]
    fn a_hold_lapses() {
        let now = Instant::now();
        let mut gate = EngineGate::default();
        gate.hold(now, 0).unwrap();
        assert!(gate.held(now + HOLD_FOR - Duration::from_millis(1)));
        assert!(!gate.held(now + HOLD_FOR));
        assert!(gate.begin_scan(now + HOLD_FOR));
    }
}
