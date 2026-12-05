//! The driver conformance suite (spec: printer-driver-interface › Testing ›
//! Conformance suite; ADR-0020).
//!
//! Every driver crate calls [`run`] from its own tests against its simulator:
//!
//! ```ignore
//! #[tokio::test(start_paused = true)]
//! async fn conformance() {
//!     refab_driver::conformance::run(MySimulator::default()).await.unwrap();
//! }
//! ```
//!
//! Each scenario gets a fresh simulated printer. On failure, [`run`] returns a
//! [`ConformanceFailure`] naming the scenario and the step that failed.
//!
//! The suite is written for paused tokio time: simulated printing takes
//! simulated time, and the suite's waits (all measured in tokio time) then
//! cost no wall-clock time.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::time::Instant;

use crate::driver::PrinterDriver;
use crate::error::DriverError;
use crate::transport::memory::PlugHandle;
use crate::types::{
    Axes, CameraKind, Capabilities, Heater, LocalJob, PreparedJob, PrinterEvent, PrinterState,
    RelativeMove, error_code,
};

/// Controls a simulated printer from the outside.
pub trait SimControl: Send {
    /// The cable is pulled or the host disappears.
    fn unplug(&mut self);
    /// The cable is plugged back in. Nothing reconnects by itself.
    fn replug(&mut self);
}

impl SimControl for PlugHandle {
    fn unplug(&mut self) {
        PlugHandle::unplug(self);
    }

    fn replug(&mut self) {
        PlugHandle::replug(self);
    }
}

/// A driver wired to a new simulated printer that is powered on and idle.
pub struct SimPrinter {
    pub driver: Box<dyn PrinterDriver>,
    pub control: Box<dyn SimControl>,
}

/// Makes fresh simulated printers. `create` is called inside the tokio
/// runtime, so it may spawn the simulator's tasks.
pub trait Simulator: Send {
    fn create(&mut self) -> SimPrinter;
}

/// Every scenario, in the order [`run`] runs them.
pub const SCENARIOS: &[&str] = &[
    "before_connect",
    "connect_capabilities",
    "short_file_to_completion",
    "pause_resume",
    "cancel",
    "emergency_stop",
    "disconnect_mid_job",
    "manual_control_guards",
];

/// The scenarios that passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConformanceReport {
    pub passed: Vec<&'static str>,
}

/// Which scenario and step failed, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConformanceFailure {
    pub scenario: &'static str,
    pub step: String,
    pub detail: String,
}

impl fmt::Display for ConformanceFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "driver conformance: scenario `{}` failed at step `{}`: {}",
            self.scenario, self.step, self.detail
        )
    }
}

impl std::error::Error for ConformanceFailure {}

/// Runs every scenario against fresh printers from `sim`. Stops at the first
/// failure.
pub async fn run<S: Simulator>(mut sim: S) -> Result<ConformanceReport, ConformanceFailure> {
    let mut passed = Vec::new();
    for &scenario in SCENARIOS {
        run_scenario(&mut sim, scenario).await?;
        passed.push(scenario);
    }
    Ok(ConformanceReport { passed })
}

/// Runs one scenario by name (see [`SCENARIOS`]); useful while building a
/// driver.
pub async fn run_scenario<S: Simulator + ?Sized>(
    sim: &mut S,
    scenario: &str,
) -> Result<(), ConformanceFailure> {
    let Some(&name) = SCENARIOS.iter().find(|s| **s == scenario) else {
        return Err(ConformanceFailure {
            scenario: "unknown",
            step: "select scenario".into(),
            detail: format!("no scenario named `{scenario}`"),
        });
    };
    let printer = sim.create();
    let mut t = Harness::new(printer);
    let outcome = match name {
        "before_connect" => before_connect(&mut t).await,
        "connect_capabilities" => connect_capabilities(&mut t).await,
        "short_file_to_completion" => short_file_to_completion(&mut t).await,
        "pause_resume" => pause_resume(&mut t).await,
        "cancel" => cancel(&mut t).await,
        "emergency_stop" => emergency_stop(&mut t).await,
        "disconnect_mid_job" => disconnect_mid_job(&mut t).await,
        "manual_control_guards" => manual_control_guards(&mut t).await,
        _ => unreachable!("every name in SCENARIOS is matched"),
    };
    outcome.map_err(|f| ConformanceFailure {
        scenario: name,
        step: f.step,
        detail: f.detail,
    })
}

// ---------------------------------------------------------------------------
// Timing (tokio time; instant under paused time)
// ---------------------------------------------------------------------------

/// Longest a single wait may take (a job to finish, a state to arrive).
const WAIT: Duration = Duration::from_secs(600);
/// A command that must be prompt (emergency stop).
const PROMPT: Duration = Duration::from_secs(2);
/// Time for in-flight work to drain after pause or cancel (a printer's own
/// move buffer may still run after the host stops sending).
const SETTLE: Duration = Duration::from_secs(5);
/// How long the suite watches for progress that must not happen.
const QUIET: Duration = Duration::from_secs(20);

const SHORT_JOB_MOVES: usize = 20;
const LONG_JOB_MOVES: usize = 400;

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Fail {
    step: String,
    detail: String,
}

type Step<T = ()> = Result<T, Fail>;

fn fail<T>(step: &str, detail: impl fmt::Display) -> Step<T> {
    Err(Fail {
        step: step.to_owned(),
        detail: detail.to_string(),
    })
}

/// Turns a driver error into a step failure.
fn ok<T>(step: &str, r: Result<T, DriverError>) -> Step<T> {
    r.or_else(|e| fail(step, format!("returned an error: {e}")))
}

struct Harness {
    driver: Box<dyn PrinterDriver>,
    control: Box<dyn SimControl>,
    events: BoxStream<'static, PrinterEvent>,
    ended: bool,
    /// Every event seen so far, in order.
    seen: Vec<PrinterEvent>,
    files: Vec<TempFile>,
}

impl Harness {
    fn new(p: SimPrinter) -> Self {
        let events = p.driver.events();
        Harness {
            driver: p.driver,
            control: p.control,
            events,
            ended: false,
            seen: Vec::new(),
            files: Vec::new(),
        }
    }

    /// Index into `seen`: events after this point are "new".
    fn mark(&self) -> usize {
        self.seen.len()
    }

    /// Waits for the next event until `deadline`. `None` on timeout or when
    /// the stream has ended.
    async fn next_event(&mut self, deadline: Instant) -> Option<PrinterEvent> {
        if self.ended {
            tokio::time::sleep_until(deadline).await;
            return None;
        }
        match tokio::time::timeout_at(deadline, self.events.next()).await {
            Ok(Some(ev)) => {
                self.seen.push(ev.clone());
                Some(ev)
            }
            Ok(None) => {
                self.ended = true;
                None
            }
            Err(_) => None,
        }
    }

    /// Records every event for `window`.
    async fn watch(&mut self, window: Duration) {
        let deadline = Instant::now() + window;
        while Instant::now() < deadline {
            if self.next_event(deadline).await.is_none() && !self.ended {
                break;
            }
        }
    }

    /// Waits until an event (new since `from`) matches `pred`.
    async fn wait_event(
        &mut self,
        step: &str,
        from: usize,
        what: &str,
        pred: impl Fn(&PrinterEvent) -> bool,
    ) -> Step<PrinterEvent> {
        if let Some(ev) = self.seen[from..].iter().find(|e| pred(e)) {
            return Ok(ev.clone());
        }
        let deadline = Instant::now() + WAIT;
        loop {
            match self.next_event(deadline).await {
                Some(ev) if pred(&ev) => return Ok(ev),
                Some(_) => {}
                None => {
                    return fail(
                        step,
                        format!(
                            "no {what} event within {WAIT:?}; events: {}",
                            self.tail(from)
                        ),
                    );
                }
            }
        }
    }

    /// Waits until `state()` matches `pred`, re-checking on every event.
    async fn wait_state(
        &mut self,
        step: &str,
        what: &str,
        pred: impl Fn(&PrinterState) -> bool,
    ) -> Step<PrinterState> {
        let deadline = Instant::now() + WAIT;
        loop {
            let s = ok(step, self.driver.state().await)?;
            if pred(&s) {
                return Ok(s);
            }
            if Instant::now() >= deadline {
                return fail(
                    step,
                    format!("state is {s}, expected {what} within {WAIT:?}"),
                );
            }
            // Re-check on the next event, or poll if events are quiet.
            let poll = (Instant::now() + Duration::from_millis(250)).min(deadline);
            self.next_event(poll).await;
        }
    }

    /// Waits until the job has made some progress (mid-job).
    async fn wait_mid_job(&mut self, step: &str, from: usize) -> Step {
        self.wait_event(step, from, "Telemetry with progress > 0", |e| {
            progress(e).is_some_and(|p| p > 0.0)
        })
        .await
        .map(|_| ())
    }

    fn tail(&self, from: usize) -> String {
        let new = &self.seen[from.min(self.seen.len())..];
        let skip = new.len().saturating_sub(8);
        let shown: Vec<String> = new[skip..].iter().map(|e| format!("{e:?}")).collect();
        if shown.is_empty() {
            "none".into()
        } else {
            format!(
                "[{}{}]",
                if skip > 0 { "…, " } else { "" },
                shown.join(", ")
            )
        }
    }

    fn job_file(&mut self, step: &str, moves: usize) -> Step<LocalJob> {
        match TempFile::gcode(moves) {
            Ok(f) => {
                let job = LocalJob {
                    job_id: f.job_id.clone(),
                    name: format!("{}.gcode", f.job_id),
                    path: f.path.clone(),
                };
                self.files.push(f);
                Ok(job)
            }
            Err(e) => fail(step, format!("could not write the test G-code file: {e}")),
        }
    }

    async fn connect(&mut self) -> Step<Capabilities> {
        let caps = ok("connect", self.driver.connect().await)?;
        self.wait_state("connect reaches Idle", "Idle", |s| *s == PrinterState::Idle)
            .await?;
        Ok(caps)
    }

    /// Prepares and starts a job of `moves` moves and waits for `Printing`.
    async fn start(&mut self, moves: usize) -> Step<PreparedJob> {
        let job = self.job_file("write job file", moves)?;
        let prepared = ok("prepare_job", self.driver.prepare_job(&job).await)?;
        if prepared.job_id != job.job_id {
            return fail(
                "prepare_job",
                format!("job_id {} does not match {}", prepared.job_id, job.job_id),
            );
        }
        if prepared.size_bytes == 0 {
            return fail("prepare_job", "size_bytes is 0 for a non-empty file");
        }
        ok("start_job", self.driver.start_job(&prepared).await)?;
        self.wait_state("start_job reaches Printing", "Printing", |s| {
            *s == PrinterState::Printing
        })
        .await?;
        Ok(prepared)
    }
}

fn progress(e: &PrinterEvent) -> Option<f32> {
    match e {
        PrinterEvent::Telemetry { progress_pct, .. } => *progress_pct,
        _ => None,
    }
}

fn max_progress(events: &[PrinterEvent]) -> Option<f32> {
    events.iter().filter_map(progress).reduce(f32::max)
}

fn is_stopped_state(s: &PrinterState) -> bool {
    matches!(s, PrinterState::Offline | PrinterState::Error { .. })
}

/// Checks progress values in `events` are in 0..=100 and never go down.
fn check_progress(step: &str, events: &[PrinterEvent]) -> Step<Option<f32>> {
    let mut last: Option<f32> = None;
    for p in events.iter().filter_map(progress) {
        if !(0.0..=100.0).contains(&p) {
            return fail(step, format!("progress {p} is outside 0..=100"));
        }
        if let Some(l) = last
            && p < l
        {
            return fail(step, format!("progress went down from {l} to {p}"));
        }
        last = Some(p);
    }
    Ok(last)
}

fn no_job_finished(step: &str, events: &[PrinterEvent]) -> Step {
    if events.contains(&PrinterEvent::JobFinished) {
        return fail(step, "JobFinished was emitted");
    }
    Ok(())
}

/// Any progress in `events` above `baseline`.
fn progress_after(step: &str, events: &[PrinterEvent], baseline: Option<f32>) -> Step {
    let base = baseline.unwrap_or(0.0);
    if let Some(p) = max_progress(events)
        && p > base + 1e-3
    {
        return fail(step, format!("progress moved from {base} to {p}"));
    }
    Ok(())
}

fn expect_err<T: fmt::Debug>(
    step: &str,
    r: Result<T, DriverError>,
    want: &str,
    pred: impl Fn(&DriverError) -> bool,
) -> Step {
    match r {
        Err(e) if pred(&e) => Ok(()),
        Err(e) => fail(step, format!("expected {want}, got error: {e}")),
        Ok(v) => fail(step, format!("expected {want}, got Ok({v:?})")),
    }
}

fn not_connected(e: &DriverError) -> bool {
    matches!(e, DriverError::NotConnected)
}

fn invalid_argument(e: &DriverError) -> bool {
    matches!(e, DriverError::InvalidArgument(_))
}

fn wrong_state(e: &DriverError) -> bool {
    matches!(e, DriverError::WrongState { .. })
}

// ---------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------

async fn before_connect(t: &mut Harness) -> Step {
    let s = ok("state before connect", t.driver.state().await)?;
    if s != PrinterState::Offline {
        return fail(
            "state before connect",
            format!("state is {s}, expected Offline"),
        );
    }
    let job = t.job_file("write job file", SHORT_JOB_MOVES)?;
    let prepared = PreparedJob {
        job_id: job.job_id.clone(),
        location: crate::types::JobLocation::Local(job.path.clone()),
        size_bytes: 1,
    };
    let want = "NotConnected";
    expect_err(
        "prepare_job before connect",
        t.driver.prepare_job(&job).await,
        want,
        not_connected,
    )?;
    expect_err(
        "start_job before connect",
        t.driver.start_job(&prepared).await,
        want,
        not_connected,
    )?;
    expect_err(
        "pause before connect",
        t.driver.pause().await,
        want,
        not_connected,
    )?;
    expect_err(
        "resume before connect",
        t.driver.resume().await,
        want,
        not_connected,
    )?;
    expect_err(
        "cancel before connect",
        t.driver.cancel().await,
        want,
        not_connected,
    )?;
    expect_err(
        "emergency_stop before connect",
        t.driver.emergency_stop().await,
        want,
        not_connected,
    )?;
    expect_err(
        "set_temperature before connect",
        t.driver.set_temperature(Heater::Nozzle(0), 0.0).await,
        want,
        not_connected,
    )?;
    expect_err(
        "home before connect",
        t.driver.home(Axes::ALL).await,
        want,
        not_connected,
    )?;
    expect_err(
        "move_axes before connect",
        t.driver.move_axes(small_move()).await,
        want,
        not_connected,
    )?;
    expect_err(
        "send_gcode before connect",
        t.driver.send_gcode("M105").await,
        want,
        not_connected,
    )?;
    expect_err(
        "snapshot before connect",
        t.driver.snapshot().await,
        want,
        not_connected,
    )?;
    Ok(())
}

fn check_capabilities(caps: &Capabilities) -> Step {
    let step = "capabilities are sane";
    if caps.firmware_name.trim().is_empty() {
        return fail(step, "firmware_name is empty");
    }
    let v = caps.build_volume;
    if ![v.x_mm, v.y_mm, v.z_mm]
        .iter()
        .all(|d| d.is_finite() && *d > 0.0)
    {
        return fail(step, format!("build volume {v:?} is not positive"));
    }
    if caps.nozzle_count == 0 {
        return fail(step, "nozzle_count is 0");
    }
    if caps.max_temp(Heater::Nozzle(0)).is_none() {
        return fail(step, "no heater for nozzle 0");
    }
    for h in &caps.heaters {
        if !(h.max_temp_c.is_finite() && h.max_temp_c > 0.0) {
            return fail(
                step,
                format!("heater {} max {} is not positive", h.heater, h.max_temp_c),
            );
        }
        if let Heater::Nozzle(n) = h.heater
            && n >= caps.nozzle_count
        {
            return fail(
                step,
                format!(
                    "heater {} but nozzle_count is {}",
                    h.heater, caps.nozzle_count
                ),
            );
        }
    }
    Ok(())
}

async fn connect_capabilities(t: &mut Harness) -> Step {
    let caps = t.connect().await?;
    check_capabilities(&caps)?;

    let snap = ok("snapshot", t.driver.snapshot().await)?;
    match (caps.camera, &snap) {
        (CameraKind::None, None) => {}
        (CameraKind::None, Some(_)) => {
            return fail("snapshot", "returned an image but camera is None");
        }
        (_, Some(j)) if !j.0.is_empty() => {}
        (kind, _) => return fail("snapshot", format!("camera is {kind:?} but no image")),
    }

    let from = t.mark();
    ok("disconnect", t.driver.disconnect().await)?;
    t.wait_state("disconnect reaches Offline", "Offline", |s| {
        *s == PrinterState::Offline
    })
    .await?;
    t.wait_event(
        "disconnect emits State(Offline)",
        from,
        "State(Offline)",
        |e| *e == PrinterEvent::State(PrinterState::Offline),
    )
    .await?;
    expect_err(
        "pause after disconnect",
        t.driver.pause().await,
        "NotConnected",
        not_connected,
    )?;

    // Capabilities are re-detected on every connect.
    let again = t.connect().await?;
    check_capabilities(&again)?;
    ok("disconnect again", t.driver.disconnect().await)?;
    Ok(())
}

async fn short_file_to_completion(t: &mut Harness) -> Step {
    t.connect().await?;
    let from = t.mark();
    let prepared = t.start(SHORT_JOB_MOVES).await?;

    expect_err(
        "second start_job while printing",
        t.driver.start_job(&prepared).await,
        "WrongState",
        wrong_state,
    )?;

    t.wait_event("job finishes", from, "JobFinished", |e| {
        *e == PrinterEvent::JobFinished
    })
    .await?;
    let job_events = t.seen[from..].to_vec();
    let last = check_progress("progress during job", &job_events)?;
    match last {
        None => return fail("progress during job", "no Telemetry with progress_pct"),
        Some(p) if p < 99.9 => {
            return fail(
                "progress during job",
                format!("progress ended at {p}, not 100"),
            );
        }
        Some(_) => {}
    }
    if let Some(PrinterEvent::State(s)) = job_events
        .iter()
        .find(|e| matches!(e, PrinterEvent::State(s) if s.is_error()))
    {
        return fail("job runs without errors", format!("state went to {s}"));
    }
    if job_events
        .iter()
        .any(|e| matches!(e, PrinterEvent::JobFailed { .. }))
    {
        return fail("job runs without errors", "JobFailed was emitted");
    }
    t.wait_state("printer returns to Idle", "Idle", |s| {
        *s == PrinterState::Idle
    })
    .await?;
    Ok(())
}

async fn pause_resume(t: &mut Harness) -> Step {
    t.connect().await?;
    let from = t.mark();
    t.start(LONG_JOB_MOVES).await?;
    t.wait_mid_job("job makes progress", from).await?;

    let paused = t.mark();
    ok("pause", t.driver.pause().await)?;
    t.wait_state("pause reaches Paused", "Paused", |s| {
        *s == PrinterState::Paused
    })
    .await?;
    t.watch(SETTLE).await;
    let settled = t.mark();
    let baseline = max_progress(&t.seen[from..]);
    t.watch(QUIET).await;
    no_job_finished("no JobFinished while paused", &t.seen[paused..])?;
    progress_after("no progress while paused", &t.seen[settled..], baseline)?;
    let s = ok("still paused", t.driver.state().await)?;
    if s != PrinterState::Paused {
        return fail("still paused", format!("state is {s}"));
    }

    let resumed = t.mark();
    ok("resume", t.driver.resume().await)?;
    t.wait_state("resume reaches Printing or finishes", "Printing", |s| {
        matches!(
            s,
            PrinterState::Printing | PrinterState::Finishing | PrinterState::Idle
        )
    })
    .await?;
    t.wait_event("job finishes after resume", resumed, "JobFinished", |e| {
        *e == PrinterEvent::JobFinished
    })
    .await?;
    let last = check_progress("progress over the job", &t.seen[from..])?;
    if last.is_none_or(|p| p < 99.9) {
        return fail(
            "progress over the job",
            format!("progress ended at {last:?}, not 100"),
        );
    }
    t.wait_state("printer returns to Idle", "Idle", |s| {
        *s == PrinterState::Idle
    })
    .await?;
    Ok(())
}

async fn cancel(t: &mut Harness) -> Step {
    t.connect().await?;
    let from = t.mark();
    t.start(LONG_JOB_MOVES).await?;
    t.wait_mid_job("job makes progress", from).await?;

    let cancelled = t.mark();
    ok("cancel", t.driver.cancel().await)?;
    t.wait_state("cancel reaches Idle", "Idle", |s| *s == PrinterState::Idle)
        .await?;
    t.watch(SETTLE).await;
    let settled = t.mark();
    let baseline = max_progress(&t.seen[from..]);
    t.watch(QUIET).await;
    progress_after("no progress after cancel", &t.seen[settled..], baseline)?;
    no_job_finished("no JobFinished after cancel", &t.seen[cancelled..])?;
    let s = ok("still idle", t.driver.state().await)?;
    if s != PrinterState::Idle {
        return fail("still idle", format!("state is {s}"));
    }

    // The printer is usable again: a new job runs to completion.
    let next = t.mark();
    t.start(SHORT_JOB_MOVES).await?;
    t.wait_event("next job finishes", next, "JobFinished", |e| {
        *e == PrinterEvent::JobFinished
    })
    .await?;
    Ok(())
}

async fn emergency_stop(t: &mut Harness) -> Step {
    t.connect().await?;
    let from = t.mark();
    let prepared = t.start(LONG_JOB_MOVES).await?;
    t.wait_mid_job("job makes progress", from).await?;

    let stopped = t.mark();
    match tokio::time::timeout(PROMPT, t.driver.emergency_stop()).await {
        Err(_) => {
            return fail(
                "emergency_stop",
                format!("did not return within {PROMPT:?}"),
            );
        }
        Ok(r) => ok("emergency_stop", r)?,
    }
    let s = t
        .wait_state(
            "emergency_stop stops the printer",
            "Error or Offline",
            is_stopped_state,
        )
        .await?;
    if let PrinterState::Error { code, .. } = &s
        && code != error_code::EMERGENCY_STOP
    {
        return fail(
            "emergency_stop stops the printer",
            format!(
                "error code is `{code}`, expected `{}`",
                error_code::EMERGENCY_STOP
            ),
        );
    }
    // Progress is judged from the stop state event onwards.
    let ev = t
        .wait_event(
            "emergency_stop emits its state",
            stopped,
            "State(Error|Offline)",
            |e| matches!(e, PrinterEvent::State(s) if is_stopped_state(s)),
        )
        .await?;
    let at = stopped + t.seen[stopped..].iter().position(|e| *e == ev).unwrap_or(0);
    let baseline = max_progress(&t.seen[from..=at]);
    t.watch(QUIET).await;
    progress_after("no progress after emergency_stop", &t.seen[at..], baseline)?;
    no_job_finished("no JobFinished after emergency_stop", &t.seen[stopped..])?;

    let s = ok("stays stopped", t.driver.state().await)?;
    if !is_stopped_state(&s) {
        return fail(
            "stays stopped",
            format!("state is {s}, expected Error or Offline"),
        );
    }
    if t.driver.start_job(&prepared).await.is_ok() {
        return fail("start_job after emergency_stop", "a job was started");
    }
    Ok(())
}

async fn disconnect_mid_job(t: &mut Harness) -> Step {
    t.connect().await?;
    let from = t.mark();
    let prepared = t.start(LONG_JOB_MOVES).await?;
    t.wait_mid_job("job makes progress", from).await?;

    let lost = t.mark();
    t.control.unplug();
    let ev = t
        .wait_event(
            "unplug emits Error or Offline",
            lost,
            "State(Error|Offline)",
            |e| matches!(e, PrinterEvent::State(s) if is_stopped_state(s)),
        )
        .await?;
    if let PrinterEvent::State(PrinterState::Error { code, .. }) = &ev
        && code != error_code::DISCONNECTED
    {
        return fail(
            "unplug emits Error or Offline",
            format!(
                "error code is `{code}`, expected `{}`",
                error_code::DISCONNECTED
            ),
        );
    }
    let s = ok("state after unplug", t.driver.state().await)?;
    if !is_stopped_state(&s) {
        return fail(
            "state after unplug",
            format!("state is {s}, expected Error or Offline"),
        );
    }
    t.watch(SETTLE).await;
    no_job_finished("no JobFinished after unplug", &t.seen[lost..])?;
    if t.driver.pause().await.is_ok() {
        return fail("commands fail after unplug", "pause returned Ok");
    }
    if t.driver.start_job(&prepared).await.is_ok() {
        return fail("commands fail after unplug", "start_job returned Ok");
    }

    // Reconnecting starts clean: the old job is never resumed or replayed.
    t.control.replug();
    let back = t.mark();
    t.connect().await?;
    t.watch(QUIET).await;
    let after = &t.seen[back..];
    if let Some(e) = after.iter().find(|e| {
        matches!(
            e,
            PrinterEvent::State(
                PrinterState::Preparing | PrinterState::Printing | PrinterState::Paused
            )
        )
    }) {
        return fail("reconnect does not resume the job", format!("saw {e:?}"));
    }
    if let Some(p) = max_progress(after)
        && p > 0.0
    {
        return fail(
            "reconnect does not resume the job",
            format!("progress {p} reported after reconnect"),
        );
    }
    no_job_finished("reconnect does not resume the job", after)?;
    let s = ok("idle after reconnect", t.driver.state().await)?;
    if s.has_active_job() {
        return fail("idle after reconnect", format!("state is {s}"));
    }
    Ok(())
}

fn small_move() -> RelativeMove {
    RelativeMove {
        x_mm: 1.0,
        y_mm: 1.0,
        z_mm: 0.0,
        feedrate_mm_min: 600.0,
    }
}

async fn manual_control_guards(t: &mut Harness) -> Step {
    let caps = t.connect().await?;
    let nozzle = Heater::Nozzle(0);
    let max = caps.max_temp(nozzle).unwrap_or(0.0);

    let ia = "InvalidArgument";
    expect_err(
        "set_temperature above the heater's max",
        t.driver.set_temperature(nozzle, max + 1.0).await,
        ia,
        invalid_argument,
    )?;
    expect_err(
        "set_temperature NaN",
        t.driver.set_temperature(nozzle, f32::NAN).await,
        ia,
        invalid_argument,
    )?;
    expect_err(
        "set_temperature infinite",
        t.driver.set_temperature(nozzle, f32::INFINITY).await,
        ia,
        invalid_argument,
    )?;
    expect_err(
        "set_temperature below 0",
        t.driver.set_temperature(nozzle, -5.0).await,
        ia,
        invalid_argument,
    )?;
    expect_err(
        "set_temperature on a nozzle the printer does not have",
        t.driver
            .set_temperature(Heater::Nozzle(caps.nozzle_count), 200.0)
            .await,
        ia,
        invalid_argument,
    )?;
    for missing in [Heater::Bed, Heater::Chamber] {
        if caps.max_temp(missing).is_none() {
            expect_err(
                "set_temperature on a heater the printer does not have",
                t.driver.set_temperature(missing, 50.0).await,
                ia,
                invalid_argument,
            )?;
        }
    }
    ok(
        "set_temperature 0 (heater off) is allowed",
        t.driver.set_temperature(nozzle, 0.0).await,
    )?;

    expect_err(
        "move_axes with a NaN distance",
        t.driver
            .move_axes(RelativeMove {
                x_mm: f32::NAN,
                ..small_move()
            })
            .await,
        ia,
        invalid_argument,
    )?;
    expect_err(
        "move_axes with feed rate 0",
        t.driver
            .move_axes(RelativeMove {
                feedrate_mm_min: 0.0,
                ..small_move()
            })
            .await,
        ia,
        invalid_argument,
    )?;
    ok("home while idle", t.driver.home(Axes::ALL).await)?;
    ok(
        "move_axes while idle",
        t.driver.move_axes(small_move()).await,
    )?;

    if caps.supports_raw_gcode {
        ok("send_gcode (supported)", t.driver.send_gcode("M105").await)?;
        expect_err(
            "send_gcode with two lines",
            t.driver.send_gcode("M105\nM500").await,
            ia,
            invalid_argument,
        )?;
    } else {
        expect_err(
            "send_gcode without supports_raw_gcode",
            t.driver.send_gcode("M105").await,
            "Unsupported",
            |e| matches!(e, DriverError::Unsupported(_)),
        )?;
    }

    let from = t.mark();
    t.start(LONG_JOB_MOVES).await?;
    t.wait_mid_job("job makes progress", from).await?;
    let ws = "WrongState";
    expect_err(
        "home while printing",
        t.driver.home(Axes::ALL).await,
        ws,
        wrong_state,
    )?;
    expect_err(
        "move_axes while printing",
        t.driver.move_axes(small_move()).await,
        ws,
        wrong_state,
    )?;
    ok("cancel", t.driver.cancel().await)?;
    t.wait_state("cancel reaches Idle", "Idle", |s| *s == PrinterState::Idle)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Test G-code files
// ---------------------------------------------------------------------------

/// A G-code file in the temp directory, removed on drop. Plain moves only:
/// nothing heats.
struct TempFile {
    job_id: String,
    path: PathBuf,
}

impl TempFile {
    fn gcode(moves: usize) -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let job_id = format!("conformance-{}-{n}", std::process::id());
        let path = std::env::temp_dir().join(format!("refab-{job_id}.gcode"));
        let mut text =
            String::from("; refab driver conformance job\nG90\nG92 E0\nM117 conformance\n");
        for i in 0..moves {
            let x = 10 + (i % 100);
            let y = 10 + ((i / 100) % 100);
            text.push_str(&format!("G1 X{x}.000 Y{y}.000 F3000 ; move {i}\n"));
        }
        std::fs::write(&path, text)?;
        Ok(TempFile { job_id, path })
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
