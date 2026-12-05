//! From Klipper's objects to the normalized state and events (spec:
//! printer-driver-interface › `moonraker` specifics › States, Faults).
//!
//! [`Tracker`] is pure: the connection task feeds it each merged status and
//! the driver tells it what Refab commanded (start, pause, resume, cancel,
//! emergency stop). It returns the events to emit, in order: fault and job
//! events first, then the state change, then telemetry.

use std::time::Duration;

use refab_driver::{PrinterEvent, PrinterState, error_code};
use tokio::time::Instant;

use crate::status::{KlipperStatus, Klippy};

/// Moonraker is up but Klipper is not connected to it.
pub const ERROR_KLIPPY_DISCONNECTED: &str = "klippy_disconnected";
/// A pause Refab did not command (a fault; same code as `marlin_usb`).
pub const ERROR_PRINTER_PAUSED: &str = "printer_paused";

/// A job this driver started on this connection.
#[derive(Clone, Debug)]
struct JobTrack {
    /// When it fails if `print_stats` has not shown it running.
    deadline: Instant,
    /// `print_stats` has shown it printing or paused.
    seen: bool,
    /// Progress is reported once `virtual_sdcard` has moved off the last
    /// job's value.
    progress_ready: bool,
}

/// The normalized state of one printer, and what Refab asked of it.
#[derive(Debug)]
pub struct Tracker {
    state: PrinterState,
    job: Option<JobTrack>,
    pause_commanded: bool,
    cancel_commanded: bool,
    /// Emergency stop: the state stays `Error{emergency_stop}` until a
    /// reconnect, whatever Klipper reports.
    stopped: bool,
    /// The highest progress reported in the current job (0..=100).
    max_progress: Option<f32>,
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker::new()
    }
}

impl Tracker {
    /// `Offline`, nothing commanded.
    pub fn new() -> Self {
        Tracker {
            state: PrinterState::Offline,
            job: None,
            pause_commanded: false,
            cancel_commanded: false,
            stopped: false,
            max_progress: None,
        }
    }

    pub fn state(&self) -> &PrinterState {
        &self.state
    }

    /// A job Refab started is on the printer (or about to be).
    pub fn has_job(&self) -> bool {
        self.job.is_some()
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    fn set(&mut self, s: PrinterState, ev: &mut Vec<PrinterEvent>) {
        if self.state != s {
            self.state = s.clone();
            ev.push(PrinterEvent::State(s));
        }
    }

    fn clear_job(&mut self) {
        self.job = None;
        self.pause_commanded = false;
        self.cancel_commanded = false;
        self.max_progress = None;
    }

    /// A new connection: nothing from before it carries over (rule 2).
    pub fn connected(&mut self) {
        self.clear_job();
        self.stopped = false;
    }

    /// The driver disconnected on purpose.
    pub fn offline(&mut self) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        self.clear_job();
        self.stopped = false;
        self.set(PrinterState::Offline, &mut ev);
        ev
    }

    /// The WebSocket closed or went quiet. No `JobFailed`: Klipper may still
    /// be printing; the bridge core decides.
    pub fn connection_lost(&mut self) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        self.clear_job();
        if !self.stopped {
            self.set(
                PrinterState::error(error_code::DISCONNECTED, "lost the connection to Moonraker"),
                &mut ev,
            );
        }
        ev
    }

    /// `start_job` sent the start: `Preparing` until `print_stats` shows it.
    pub fn job_started(&mut self, now: Instant, start_timeout: Duration) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        self.clear_job();
        self.job = Some(JobTrack {
            deadline: now + start_timeout,
            seen: false,
            progress_ready: false,
        });
        self.set(PrinterState::Preparing, &mut ev);
        ev
    }

    /// The start request failed: the job never existed.
    pub fn start_failed(&mut self) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        if self.job.as_ref().is_some_and(|j| !j.seen) {
            self.clear_job();
            if self.state == PrinterState::Preparing {
                self.set(PrinterState::Idle, &mut ev);
            }
        }
        ev
    }

    pub fn pause_requested(&mut self) {
        self.pause_commanded = true;
    }

    pub fn pause_failed(&mut self) {
        self.pause_commanded = false;
    }

    pub fn resume_requested(&mut self) {
        self.pause_commanded = false;
    }

    pub fn cancel_requested(&mut self) {
        self.cancel_commanded = true;
    }

    pub fn cancel_failed(&mut self) {
        self.cancel_commanded = false;
    }

    /// Emergency stop sent: latched until a reconnect.
    pub fn emergency_stopped(&mut self) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        if self.job.is_some() {
            ev.push(PrinterEvent::JobFailed {
                reason: "emergency stop".into(),
            });
        }
        self.clear_job();
        self.stopped = true;
        self.set(
            PrinterState::error(
                error_code::EMERGENCY_STOP,
                "emergency stop: Klipper is shut down until a FIRMWARE_RESTART",
            ),
            &mut ev,
        );
        ev
    }

    /// Neither HTTP nor the WebSocket reached the printer with the stop.
    pub fn emergency_stop_unreached(&mut self) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        self.stopped = false;
        self.set(
            PrinterState::error(
                error_code::DISCONNECTED,
                "the emergency stop could not reach the printer",
            ),
            &mut ev,
        );
        ev
    }

    /// Deadlines: a job that has not started in time fails.
    pub fn tick(&mut self, now: Instant) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        if let Some(j) = &self.job
            && !j.seen
            && now >= j.deadline
        {
            ev.push(PrinterEvent::JobFailed {
                reason: "the printer did not start the job".into(),
            });
            self.clear_job();
            if self.state == PrinterState::Preparing {
                self.set(PrinterState::Idle, &mut ev);
            }
        }
        ev
    }

    /// A job Refab started ended early: `JobFailed` with the reason.
    fn fail_job(&mut self, reason: String, ev: &mut Vec<PrinterEvent>) {
        if self.job.is_some() {
            ev.push(PrinterEvent::JobFailed { reason });
        }
        self.clear_job();
    }

    /// Klipper's status, as now merged: the events it causes.
    pub fn apply(&mut self, st: &KlipperStatus) -> Vec<PrinterEvent> {
        let mut ev = Vec::new();
        if self.stopped {
            if !st.temps.is_empty() {
                ev.push(telemetry(st, None, None, None));
            }
            return ev;
        }
        let prev = self.state.clone();
        let target = match &st.klippy {
            Klippy::Startup => {
                self.fail_job("Klipper restarted during the job".into(), &mut ev);
                PrinterState::Busy
            }
            Klippy::Shutdown(msg) => {
                let msg = non_empty(msg, "Klipper shut down");
                self.fail_job(format!("Klipper shut down: {msg}"), &mut ev);
                PrinterState::error(error_code::FIRMWARE, msg)
            }
            Klippy::Error(msg) => {
                let msg = non_empty(msg, "Klipper reported an error");
                self.fail_job(format!("Klipper error: {msg}"), &mut ev);
                PrinterState::error(error_code::FIRMWARE, msg)
            }
            Klippy::Disconnected => {
                self.fail_job("Klipper disconnected from Moonraker".into(), &mut ev);
                PrinterState::error(
                    ERROR_KLIPPY_DISCONNECTED,
                    "Klipper is not connected to Moonraker",
                )
            }
            Klippy::Ready => self.ready_state(st, &prev, &mut ev),
        };
        self.set(target, &mut ev);

        let active = matches!(self.state, PrinterState::Printing | PrinterState::Paused);
        let progress = if active { self.progress(st) } else { None };
        if !st.temps.is_empty() || progress.is_some() {
            let eta = progress.and_then(|p| eta_s(st.print_duration, p));
            let layer = if active { st.layer } else { None };
            ev.push(telemetry(st, progress, layer, eta));
        }
        ev
    }

    fn ready_state(
        &mut self,
        st: &KlipperStatus,
        prev: &PrinterState,
        ev: &mut Vec<PrinterEvent>,
    ) -> PrinterState {
        let unseen = self.job.as_ref().is_some_and(|j| !j.seen);
        let ps = st.print_state.as_deref().unwrap_or("standby");
        match ps {
            "printing" => {
                if let Some(j) = &mut self.job {
                    j.seen = true;
                } else if !prev.has_active_job() {
                    // A job Refab did not start (another client, or one
                    // still running after a reconnect): reported, not adopted.
                    self.max_progress = None;
                }
                PrinterState::Printing
            }
            "paused" => {
                if let Some(j) = &mut self.job {
                    j.seen = true;
                }
                if *prev != PrinterState::Paused && !self.pause_commanded {
                    if st.runout {
                        ev.push(PrinterEvent::FilamentRunout);
                    } else {
                        ev.push(PrinterEvent::PrinterError {
                            code: ERROR_PRINTER_PAUSED.into(),
                            message: non_empty(
                                &st.print_message,
                                "the print was paused on the printer, not by Refab",
                            ),
                        });
                    }
                }
                PrinterState::Paused
            }
            "complete" | "cancelled" | "error" if unseen => PrinterState::Preparing,
            "complete" | "cancelled" | "error" => {
                if self.job.is_some() {
                    match ps {
                        "complete" => {
                            self.max_progress = Some(100.0);
                            ev.push(telemetry(st, Some(100.0), st.layer, Some(0)));
                            ev.push(PrinterEvent::JobFinished);
                        }
                        "cancelled" if self.cancel_commanded => {}
                        "cancelled" => ev.push(PrinterEvent::JobFailed {
                            reason: "the job was cancelled on the printer".into(),
                        }),
                        _ => ev.push(PrinterEvent::JobFailed {
                            reason: non_empty(&st.print_message, "the print stopped with an error"),
                        }),
                    }
                } else if prev.has_active_job() {
                    ev.push(PrinterEvent::Log {
                        line: format!("a job Refab did not start ended on the printer ({ps})"),
                    });
                }
                self.clear_job();
                PrinterState::Idle
            }
            _ if unseen => PrinterState::Preparing,
            _ => {
                if self.job.is_some() {
                    self.fail_job("the printer dropped the job".into(), ev);
                } else {
                    self.max_progress = None;
                }
                if st.idle_state.as_deref() == Some("Printing") {
                    PrinterState::Busy
                } else {
                    PrinterState::Idle
                }
            }
        }
    }

    /// Progress in percent, never going down within a job.
    fn progress(&mut self, st: &KlipperStatus) -> Option<f32> {
        let p = (st.progress?.clamp(0.0, 1.0)) * 100.0;
        if let Some(j) = &mut self.job
            && !j.progress_ready
        {
            // Still the last job's 100 %: wait until the new file starts.
            if p >= 99.9 {
                return None;
            }
            j.progress_ready = true;
        }
        let m = self.max_progress.map_or(p, |m| m.max(p));
        self.max_progress = Some(m);
        Some(m)
    }
}

fn non_empty(s: &str, fallback: &str) -> String {
    if s.trim().is_empty() {
        fallback.to_owned()
    } else {
        s.trim().to_owned()
    }
}

fn telemetry(
    st: &KlipperStatus,
    progress_pct: Option<f32>,
    layer: Option<u32>,
    eta_s: Option<u64>,
) -> PrinterEvent {
    PrinterEvent::Telemetry {
        temps: st.temps.clone(),
        progress_pct,
        layer,
        eta_s,
    }
}

/// Time left from the time printed so far and the progress.
fn eta_s(print_duration: Option<f64>, pct: f32) -> Option<u64> {
    let d = print_duration?;
    if !(1.0..100.0).contains(&pct) || !(d.is_finite() && d > 0.0) {
        return None;
    }
    let p = f64::from(pct) / 100.0;
    Some((d * (1.0 - p) / p).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use refab_driver::{Heater, Temperature};

    fn status(print_state: &str) -> KlipperStatus {
        KlipperStatus {
            print_state: Some(print_state.into()),
            ..KlipperStatus::ready_idle()
        }
    }

    fn klippy(k: Klippy) -> KlipperStatus {
        KlipperStatus {
            klippy: k,
            ..KlipperStatus::ready_idle()
        }
    }

    fn states(ev: &[PrinterEvent]) -> Vec<PrinterState> {
        ev.iter()
            .filter_map(|e| match e {
                PrinterEvent::State(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    fn connected() -> Tracker {
        let mut t = Tracker::new();
        t.connected();
        t.apply(&KlipperStatus::ready_idle());
        assert_eq!(*t.state(), PrinterState::Idle);
        t
    }

    fn now() -> Instant {
        Instant::now()
    }

    /// Every Klipper state, from an idle printer with no job of Refab's.
    #[test]
    fn moonraker_maps_every_klipper_state() {
        let cases: Vec<(KlipperStatus, PrinterState)> = vec![
            (status("standby"), PrinterState::Idle),
            (
                KlipperStatus {
                    idle_state: Some("Printing".into()),
                    ..status("standby")
                },
                PrinterState::Busy,
            ),
            (status("printing"), PrinterState::Printing),
            (status("paused"), PrinterState::Paused),
            (status("complete"), PrinterState::Idle),
            (status("cancelled"), PrinterState::Idle),
            (status("error"), PrinterState::Idle),
            (klippy(Klippy::Startup), PrinterState::Busy),
            (
                klippy(Klippy::Shutdown(
                    "MCU 'mcu' shutdown: Timer too close".into(),
                )),
                PrinterState::error("firmware", "MCU 'mcu' shutdown: Timer too close"),
            ),
            (
                klippy(Klippy::Error("mcu 'mcu': Unable to connect".into())),
                PrinterState::error("firmware", "mcu 'mcu': Unable to connect"),
            ),
            (
                klippy(Klippy::Shutdown(String::new())),
                PrinterState::error("firmware", "Klipper shut down"),
            ),
            (
                klippy(Klippy::Disconnected),
                PrinterState::error(
                    ERROR_KLIPPY_DISCONNECTED,
                    "Klipper is not connected to Moonraker",
                ),
            ),
        ];
        for (st, want) in cases {
            let mut t = connected();
            t.apply(&st);
            assert_eq!(*t.state(), want, "{st:?}");
        }

        // A job Refab started, through its whole life.
        let mut t = connected();
        let ev = t.job_started(now(), Duration::from_secs(30));
        assert_eq!(states(&ev), vec![PrinterState::Preparing]);
        // The last job's `complete` does not end the new one.
        t.apply(&KlipperStatus {
            progress: Some(1.0),
            ..status("complete")
        });
        assert_eq!(*t.state(), PrinterState::Preparing);
        let ev = t.apply(&KlipperStatus {
            progress: Some(0.0),
            ..status("printing")
        });
        assert_eq!(states(&ev), vec![PrinterState::Printing]);
        t.pause_requested();
        let ev = t.apply(&status("paused"));
        assert_eq!(states(&ev), vec![PrinterState::Paused]);
        assert!(!ev.iter().any(PrinterEvent::is_fault), "commanded pause");
        t.resume_requested();
        t.apply(&KlipperStatus {
            progress: Some(0.5),
            ..status("printing")
        });
        let ev = t.apply(&KlipperStatus {
            progress: Some(1.0),
            ..status("complete")
        });
        let finished = ev
            .iter()
            .position(|e| *e == PrinterEvent::JobFinished)
            .expect("JobFinished");
        let idle = ev
            .iter()
            .position(|e| *e == PrinterEvent::State(PrinterState::Idle))
            .unwrap();
        assert!(finished < idle);
        assert!(matches!(
            ev[..finished].last(),
            Some(PrinterEvent::Telemetry { progress_pct: Some(p), .. }) if *p == 100.0
        ));
        assert!(!t.has_job());

        // Cancelled by Refab: no JobFailed. Cancelled on the printer: JobFailed.
        for (commanded, failed) in [(true, false), (false, true)] {
            let mut t = connected();
            t.job_started(now(), Duration::from_secs(30));
            t.apply(&status("printing"));
            if commanded {
                t.cancel_requested();
            }
            let ev = t.apply(&status("cancelled"));
            assert_eq!(
                ev.iter()
                    .any(|e| matches!(e, PrinterEvent::JobFailed { .. })),
                failed
            );
            assert!(!ev.contains(&PrinterEvent::JobFinished));
            assert_eq!(*t.state(), PrinterState::Idle);
        }

        // A print error ends the job with its message.
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        let ev = t.apply(&KlipperStatus {
            print_message: "Move out of range: 400.000 10.000 0.300 [12.0]".into(),
            ..status("error")
        });
        assert!(ev.contains(&PrinterEvent::JobFailed {
            reason: "Move out of range: 400.000 10.000 0.300 [12.0]".into()
        }));
        assert_eq!(*t.state(), PrinterState::Idle);

        // The job vanishing (standby while printing) fails it.
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        let ev = t.apply(&status("standby"));
        assert!(
            ev.iter()
                .any(|e| matches!(e, PrinterEvent::JobFailed { .. }))
        );
    }

    #[test]
    fn moonraker_uncommanded_pause_is_a_fault() {
        // From the printer's screen or a macro: PrinterError, then Paused.
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        let ev = t.apply(&KlipperStatus {
            print_message: "Paused by M600".into(),
            ..status("paused")
        });
        assert_eq!(
            ev[..2],
            [
                PrinterEvent::PrinterError {
                    code: ERROR_PRINTER_PAUSED.into(),
                    message: "Paused by M600".into()
                },
                PrinterEvent::State(PrinterState::Paused)
            ]
        );
        // Still paused: no second fault.
        assert!(
            !t.apply(&status("paused"))
                .iter()
                .any(PrinterEvent::is_fault)
        );

        // Filament sensor empty: FilamentRunout, then Paused.
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        let ev = t.apply(&KlipperStatus {
            runout: true,
            ..status("paused")
        });
        assert_eq!(
            ev[..2],
            [
                PrinterEvent::FilamentRunout,
                PrinterEvent::State(PrinterState::Paused)
            ]
        );

        // A pause after a resume Refab commanded is a fault again.
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        t.pause_requested();
        assert!(
            !t.apply(&status("paused"))
                .iter()
                .any(PrinterEvent::is_fault)
        );
        t.resume_requested();
        t.apply(&status("printing"));
        assert!(
            t.apply(&status("paused"))
                .iter()
                .any(PrinterEvent::is_fault)
        );

        // A pause that failed to send leaves the next pause uncommanded.
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        t.pause_requested();
        t.pause_failed();
        assert!(
            t.apply(&status("paused"))
                .iter()
                .any(PrinterEvent::is_fault)
        );

        // Pausing a job Refab did not start is a fault too.
        let mut t = connected();
        t.apply(&status("printing"));
        assert!(
            t.apply(&status("paused"))
                .iter()
                .any(PrinterEvent::is_fault)
        );
    }

    #[test]
    fn moonraker_shutdown_is_an_error_with_its_message() {
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        let msg = "MCU 'mcu' shutdown: Timer too close";
        let ev = t.apply(&KlipperStatus {
            klippy: Klippy::Shutdown(msg.into()),
            ..status("error")
        });
        let failed = ev
            .iter()
            .position(|e| matches!(e, PrinterEvent::JobFailed { reason } if reason.contains(msg)))
            .expect("JobFailed with the message");
        let state = ev
            .iter()
            .position(|e| *e == PrinterEvent::State(PrinterState::error("firmware", msg)))
            .expect("Error state with the message");
        assert!(failed < state);
        assert!(!ev.contains(&PrinterEvent::JobFinished));
        assert!(!t.has_job());
    }

    #[test]
    fn job_that_never_starts_fails_after_the_deadline() {
        let mut t = connected();
        let start = now();
        t.job_started(start, Duration::from_secs(30));
        assert!(t.tick(start + Duration::from_secs(29)).is_empty());
        let ev = t.tick(start + Duration::from_secs(30));
        assert_eq!(
            ev,
            vec![
                PrinterEvent::JobFailed {
                    reason: "the printer did not start the job".into()
                },
                PrinterEvent::State(PrinterState::Idle)
            ]
        );
    }

    #[test]
    fn progress_never_goes_down_and_ignores_the_last_jobs_value() {
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        let pct = |ev: Vec<PrinterEvent>| {
            ev.into_iter().find_map(|e| match e {
                PrinterEvent::Telemetry { progress_pct, .. } => progress_pct,
                _ => None,
            })
        };
        // The last job's 1.0 is still there as the new one starts.
        assert_eq!(
            pct(t.apply(&KlipperStatus {
                progress: Some(1.0),
                ..status("printing")
            })),
            None
        );
        assert_eq!(
            pct(t.apply(&KlipperStatus {
                progress: Some(0.4),
                print_duration: Some(40.0),
                ..status("printing")
            })),
            Some(40.0)
        );
        assert_eq!(
            pct(t.apply(&KlipperStatus {
                progress: Some(0.3),
                ..status("printing")
            })),
            Some(40.0)
        );
        let ev = t.apply(&KlipperStatus {
            progress: Some(0.5),
            print_duration: Some(50.0),
            temps: vec![Temperature {
                heater: Heater::Nozzle(0),
                actual_c: 210.0,
                target_c: 210.0,
            }],
            layer: Some(7),
            ..status("printing")
        });
        assert!(ev.contains(&PrinterEvent::Telemetry {
            temps: vec![Temperature {
                heater: Heater::Nozzle(0),
                actual_c: 210.0,
                target_c: 210.0
            }],
            progress_pct: Some(50.0),
            layer: Some(7),
            eta_s: Some(50),
        }));
    }

    #[test]
    fn emergency_stop_latches_until_reconnect_and_loss_is_disconnected() {
        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        let ev = t.emergency_stopped();
        assert!(ev.contains(&PrinterEvent::State(PrinterState::error(
            "emergency_stop",
            "emergency stop: Klipper is shut down until a FIRMWARE_RESTART"
        ))));
        // Klipper reporting shutdown, or even ready, changes nothing.
        assert!(states(&t.apply(&klippy(Klippy::Shutdown("x".into())))).is_empty());
        assert!(states(&t.apply(&status("standby"))).is_empty());
        assert!(t.state().is_error());
        // A reconnect starts clean.
        t.connected();
        t.apply(&status("standby"));
        assert_eq!(*t.state(), PrinterState::Idle);

        let mut t = connected();
        t.job_started(now(), Duration::from_secs(30));
        t.apply(&status("printing"));
        let ev = t.connection_lost();
        assert_eq!(
            states(&ev),
            vec![PrinterState::error(
                "disconnected",
                "lost the connection to Moonraker"
            )]
        );
        assert!(!ev.iter().any(|e| matches!(
            e,
            PrinterEvent::JobFinished | PrinterEvent::JobFailed { .. }
        )));
        assert!(!t.has_job());
    }
}
