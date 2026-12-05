//! Turns OctoPrint snapshots and push events into normalized driver events
//! (spec: printer-driver-interface › `octoprint` specifics › State, Faults).
//!
//! Pure: no I/O, and time is passed in. The same logic runs for the push
//! socket and for polling, so both report the same events.

use std::time::Duration;

use refab_driver::{PrinterEvent, PrinterState};
use tokio::time::Instant;

use crate::api;
use crate::state::Snapshot;

/// The error code of a pause the driver did not command.
pub const ERROR_PRINTER_PAUSED: &str = "printer_paused";

/// Progress at or above this counts as complete.
const COMPLETE_PCT: f32 = 99.9;

#[derive(Clone, Debug)]
struct JobTrack {
    /// The driver started it in this connection.
    ours: bool,
    /// Its file on OctoPrint, when the driver started it.
    path: Option<String>,
    /// When the driver asked OctoPrint to start it (until it is seen running).
    requested_at: Option<Instant>,
    /// OctoPrint has reported it running.
    seen_active: bool,
    /// Highest progress reported (progress never goes down).
    max_progress: f32,
    /// OctoPrint reported `PrintDone`.
    done: bool,
    /// Why OctoPrint said it failed (`PrintFailed`, `PrintCancelled`).
    failed: Option<String>,
    /// `JobFailed` already sent (e.g. at `Cancelling`).
    reported: bool,
}

/// What the driver knows of the job and the state between snapshots.
#[derive(Clone, Debug)]
pub struct Tracker {
    state: PrinterState,
    job: Option<JobTrack>,
    expect_pause: bool,
    expect_cancel: bool,
    /// How long a started job may take to show up as running.
    start_grace: Duration,
}

impl Tracker {
    pub fn new(start_grace: Duration) -> Self {
        Tracker {
            state: PrinterState::Offline,
            job: None,
            expect_pause: false,
            expect_cancel: false,
            start_grace,
        }
    }

    pub fn state(&self) -> &PrinterState {
        &self.state
    }

    /// A job is running, starting, or was just asked to start.
    pub fn has_job(&self) -> bool {
        self.job.is_some() || self.state.has_active_job()
    }

    /// The driver asked OctoPrint to start a job.
    pub fn job_requested(&mut self, path: &str, now: Instant) {
        self.job = Some(JobTrack {
            ours: true,
            path: Some(path.to_owned()),
            requested_at: Some(now),
            seen_active: false,
            max_progress: 0.0,
            done: false,
            failed: None,
            reported: false,
        });
        self.expect_pause = false;
        self.expect_cancel = false;
    }

    /// The start request failed: nothing was started.
    pub fn job_request_failed(&mut self) {
        if self.job.as_ref().is_some_and(|j| j.ours && !j.seen_active) {
            self.job = None;
        }
    }

    /// The driver is about to pause (`true`) or the pause request failed.
    pub fn expect_pause(&mut self, on: bool) {
        self.expect_pause = on;
    }

    /// The driver is about to cancel (`true`) or the cancel request failed.
    pub fn expect_cancel(&mut self, on: bool) {
        self.expect_cancel = on;
    }

    /// Sets the state outright (connect, disconnect, lost host, emergency
    /// stop): the job is forgotten without `JobFinished` or `JobFailed`.
    pub fn force_state(&mut self, state: PrinterState) -> Vec<PrinterEvent> {
        self.job = None;
        self.expect_pause = false;
        self.expect_cancel = false;
        if self.state == state {
            return Vec::new();
        }
        self.state = state.clone();
        vec![PrinterEvent::State(state)]
    }

    /// A push `event` message.
    pub fn on_event(&mut self, ev: &api::Event) {
        let Some(job) = self.job.as_mut() else {
            return;
        };
        match ev.kind.as_deref() {
            Some("PrintDone") => {
                // Also when it ran start to end between two looks.
                job.done = true;
                job.seen_active = true;
                job.requested_at = None;
            }
            Some("PrintFailed") => {
                let why = ev
                    .payload
                    .get("reason")
                    .and_then(|r| r.as_str())
                    .unwrap_or("unknown");
                job.failed = Some(format!("OctoPrint reports the print failed ({why})"));
            }
            Some("PrintCancelled") if !self.expect_cancel => {
                job.failed = Some("the print was cancelled on OctoPrint".into());
            }
            _ => {}
        }
    }

    /// One snapshot of OctoPrint at `now`.
    pub fn observe(&mut self, snap: &Snapshot, now: Instant) -> Vec<PrinterEvent> {
        let mut out = Vec::new();
        let prev = self.state.clone();
        let mut new = snap.state.clone();
        let active = new.has_active_job();

        if active {
            let job = self.job.get_or_insert(JobTrack {
                ours: false,
                path: None,
                requested_at: None,
                seen_active: false,
                max_progress: 0.0,
                done: false,
                failed: None,
                reported: false,
            });
            job.seen_active = true;
            job.requested_at = None;
        }
        // Our job ran start to end between two looks: OctoPrint shows its
        // file at 100 %.
        if let Some(job) = self.job.as_mut()
            && !job.seen_active
            && job.path.is_some()
            && job.path == snap.file
            && snap.completion.is_some_and(|c| c >= COMPLETE_PCT)
        {
            job.seen_active = true;
            job.requested_at = None;
        }
        if let Some(job) = self.job.as_mut()
            && job.seen_active
            && let Some(c) = snap.completion
            && (active || snap.cancelling || c >= COMPLETE_PCT)
        {
            job.max_progress = job.max_progress.max(c);
        }

        // A job the driver started that OctoPrint has not shown running yet:
        // keep waiting, up to the grace period.
        if let Some(job) = self.job.as_ref()
            && !job.seen_active
            && let Some(at) = job.requested_at
        {
            if now.duration_since(at) < self.start_grace && !new.is_error() {
                // Report the state OctoPrint shows, but keep the job.
                if new != prev {
                    self.state = new.clone();
                    out.push(PrinterEvent::State(new));
                }
                self.push_telemetry(&mut out, snap, false);
                return out;
            }
            self.job = None;
            out.push(PrinterEvent::JobFailed {
                reason: "OctoPrint did not start the print".into(),
            });
        }

        // An uncommanded pause is a fault, reported before the state.
        if new == PrinterState::Paused && prev != PrinterState::Paused {
            if self.expect_pause {
                self.expect_pause = false;
            } else {
                out.push(PrinterEvent::PrinterError {
                    code: ERROR_PRINTER_PAUSED.into(),
                    message: "the print was paused on OctoPrint or by the printer, not by Refab"
                        .into(),
                });
            }
        }
        if new == PrinterState::Printing && prev == PrinterState::Paused {
            self.expect_pause = false;
        }

        // The job ended.
        if !active && let Some(job) = self.job.as_mut() {
            let ours_cancel = self.expect_cancel;
            if snap.cancelling {
                if !ours_cancel && !job.reported {
                    job.reported = true;
                    out.push(PrinterEvent::JobFailed {
                        reason: job
                            .failed
                            .clone()
                            .unwrap_or_else(|| "the print was cancelled on OctoPrint".into()),
                    });
                }
            } else {
                let job = self.job.take().expect("checked above");
                if !job.reported && !ours_cancel {
                    if let PrinterState::Error { message, .. } = &new {
                        out.push(PrinterEvent::JobFailed {
                            reason: job.failed.clone().unwrap_or_else(|| message.clone()),
                        });
                    } else if job.failed.is_none()
                        && (job.done
                            || job.max_progress >= COMPLETE_PCT
                            || snap.completion.is_some_and(|c| c >= COMPLETE_PCT))
                    {
                        // The last progress reading of a finished job is 100.
                        {
                            out.push(PrinterEvent::Telemetry {
                                temps: snap.temps.clone(),
                                progress_pct: Some(100.0),
                                layer: None,
                                eta_s: Some(0),
                            });
                        }
                        out.push(PrinterEvent::JobFinished);
                    } else {
                        out.push(PrinterEvent::JobFailed {
                            reason: job
                                .failed
                                .clone()
                                .unwrap_or_else(|| "the print ended before it was complete".into()),
                        });
                    }
                }
                self.expect_cancel = false;
                self.expect_pause = false;
            }
        }

        // Cancelling shows as Busy: never Idle while OctoPrint still works.
        if snap.cancelling && new == PrinterState::Idle {
            new = PrinterState::Busy;
        }
        if new != prev {
            self.state = new.clone();
            out.push(PrinterEvent::State(new));
        }
        self.push_telemetry(&mut out, snap, active);
        out
    }

    fn push_telemetry(&self, out: &mut Vec<PrinterEvent>, snap: &Snapshot, active: bool) {
        let progress = if active {
            self.job.as_ref().map(|j| j.max_progress)
        } else {
            None
        };
        if snap.temps.is_empty() && progress.is_none() {
            return;
        }
        out.push(PrinterEvent::Telemetry {
            temps: snap.temps.clone(),
            progress_pct: progress,
            layer: None,
            eta_s: if active { snap.eta_s } else { None },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use refab_driver::{Heater, Temperature, error_code};

    const GRACE: Duration = Duration::from_secs(30);

    fn snap(state: PrinterState, completion: Option<f32>) -> Snapshot {
        Snapshot {
            state,
            cancelling: false,
            temps: vec![Temperature {
                heater: Heater::Nozzle(0),
                actual_c: 200.0,
                target_c: 200.0,
            }],
            completion,
            eta_s: None,
            file: Some("refab-j.gcode".into()),
        }
    }

    fn kinds(evs: &[PrinterEvent]) -> Vec<String> {
        evs.iter()
            .filter(|e| !matches!(e, PrinterEvent::Telemetry { .. }))
            .map(|e| format!("{e:?}"))
            .collect()
    }

    fn idle_tracker() -> (Tracker, Instant) {
        let mut t = Tracker::new(GRACE);
        let now = Instant::now();
        t.force_state(PrinterState::Idle);
        (t, now)
    }

    #[test]
    fn our_job_runs_to_job_finished() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        // Still Operational right after the request: no failure yet.
        assert!(kinds(&t.observe(&snap(PrinterState::Idle, None), now)).is_empty());
        let ev = t.observe(&snap(PrinterState::Printing, Some(10.0)), now);
        assert_eq!(kinds(&ev), vec!["State(Printing)"]);
        t.observe(&snap(PrinterState::Printing, Some(97.0)), now);
        let ev = t.observe(&snap(PrinterState::Idle, Some(100.0)), now);
        assert_eq!(kinds(&ev), vec!["JobFinished", "State(Idle)"]);
        // A 100 % reading comes before JobFinished.
        assert!(matches!(
            ev[0],
            PrinterEvent::Telemetry {
                progress_pct: Some(p),
                ..
            } if p == 100.0
        ));
    }

    #[test]
    fn progress_never_goes_down() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(40.0)), now);
        let ev = t.observe(&snap(PrinterState::Printing, Some(30.0)), now);
        assert!(ev.iter().any(|e| matches!(
            e,
            PrinterEvent::Telemetry { progress_pct: Some(p), .. } if *p == 40.0
        )));
    }

    #[test]
    fn job_that_never_starts_fails_after_the_grace_period() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        let later = now + GRACE + Duration::from_secs(1);
        let ev = t.observe(&snap(PrinterState::Idle, None), later);
        assert_eq!(
            kinds(&ev),
            vec!["JobFailed { reason: \"OctoPrint did not start the print\" }"]
        );
        assert!(!t.has_job());
    }

    #[test]
    fn commanded_pause_and_cancel_are_not_faults() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(10.0)), now);
        t.expect_pause(true);
        let ev = t.observe(&snap(PrinterState::Paused, Some(10.0)), now);
        assert_eq!(kinds(&ev), vec!["State(Paused)"]);
        t.observe(&snap(PrinterState::Printing, Some(11.0)), now);
        t.expect_cancel(true);
        let mut c = snap(PrinterState::Busy, Some(12.0));
        c.cancelling = true;
        assert_eq!(kinds(&t.observe(&c, now)), vec!["State(Busy)"]);
        let ev = t.observe(&snap(PrinterState::Idle, Some(12.0)), now);
        assert_eq!(kinds(&ev), vec!["State(Idle)"]);
    }

    /// Required name (M2-03), tracker part: a pause the driver did not
    /// command is a fault, reported before the state.
    #[test]
    fn octoprint_uncommanded_pause_is_a_fault() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(10.0)), now);
        let ev = t.observe(&snap(PrinterState::Paused, Some(10.0)), now);
        let k = kinds(&ev);
        assert_eq!(k.len(), 2, "{k:?}");
        assert!(k[0].starts_with("PrinterError { code: \"printer_paused\""));
        assert_eq!(k[1], "State(Paused)");
        assert!(ev[0].is_fault());
    }

    #[test]
    fn cancel_on_octoprint_is_job_failed_once() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(10.0)), now);
        let mut c = snap(PrinterState::Busy, Some(10.0));
        c.cancelling = true;
        let ev = t.observe(&c, now);
        assert_eq!(
            kinds(&ev),
            vec![
                "JobFailed { reason: \"the print was cancelled on OctoPrint\" }",
                "State(Busy)"
            ]
        );
        let ev = t.observe(&snap(PrinterState::Idle, Some(10.0)), now);
        assert_eq!(kinds(&ev), vec!["State(Idle)"]);
    }

    #[test]
    fn error_mid_job_is_job_failed_then_error() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(10.0)), now);
        let err = PrinterState::error(error_code::FIRMWARE, "Thermal Runaway");
        let ev = t.observe(&snap(err.clone(), Some(10.0)), now);
        assert_eq!(
            kinds(&ev),
            vec![
                "JobFailed { reason: \"Thermal Runaway\" }".to_string(),
                format!("State({err:?})")
            ]
        );
    }

    #[test]
    fn print_done_event_finishes_even_below_100() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(90.0)), now);
        t.on_event(&api::Event {
            kind: Some("PrintDone".into()),
            payload: serde_json::json!({}),
        });
        let ev = t.observe(&snap(PrinterState::Idle, None), now);
        assert_eq!(kinds(&ev), vec!["JobFinished", "State(Idle)"]);
    }

    #[test]
    fn a_job_done_between_two_looks_finishes() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        let ev = t.observe(&snap(PrinterState::Idle, Some(100.0)), now);
        assert_eq!(kinds(&ev), vec!["JobFinished"]);
        assert!(!t.has_job());
    }

    #[test]
    fn early_end_is_job_failed() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(50.0)), now);
        let ev = t.observe(&snap(PrinterState::Idle, Some(50.0)), now);
        assert_eq!(
            kinds(&ev),
            vec![
                "JobFailed { reason: \"the print ended before it was complete\" }",
                "State(Idle)"
            ]
        );
    }

    #[test]
    fn force_state_forgets_the_job_silently() {
        let (mut t, now) = idle_tracker();
        t.job_requested("refab-j.gcode", now);
        t.observe(&snap(PrinterState::Printing, Some(50.0)), now);
        let lost = PrinterState::error(error_code::DISCONNECTED, "gone");
        let ev = t.force_state(lost.clone());
        assert_eq!(ev, vec![PrinterEvent::State(lost)]);
        assert!(!t.has_job());
    }
}
