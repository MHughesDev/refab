//! One task per printer (architecture parts `printer-manager` and
//! `job-runner`): it owns the printer's driver, its state with the pause
//! reason, its prepared and running job, and the after-print and failure
//! behaviour (safety policy, "After-print and failure behavior").
//!
//! The task receives only commands the gate has accepted (from
//! [`crate::BridgeCore`]) and the core's own stop-direction reactions:
//! - after a print (finished, failed or cancelled): heaters off and motors
//!   off, as the printer's `safety.after_print` says (default both);
//! - a fault event while printing (runout, thermal warning, printer error):
//!   pause and notify, or only notify, as `safety.on_filament_runout` /
//!   `safety.on_error` say (default pause);
//! - the printer lost mid-print (USB unplugged, serial timeout): the job is
//!   held as a fault pause (`error`, or `interrupted` around a PC sleep) and
//!   the user is notified; a USB stream cannot continue, so a resume fails
//!   the job and a cancel ends it;
//! - the cloud lost with `bridge.on_server_disconnect: pause`: a pause the
//!   core commands (`command`).
//!
//! An emergency stop never waits behind another driver call: the call in
//! flight is dropped and `emergency_stop` goes to the driver at once.
//!
//! After each connect, while the printer is idle with no job, the task asks
//! the driver to detect what the printer can tell about itself (ADR-0033).
//! Every query the driver would send passes the gate's
//! [`refab_gate::check_query`] first (only `M115`, `M503`, `M420 V`, only
//! while idle), and an emergency stop cuts detection short like any call.
//! The result goes to the cloud as `printer.capabilities` when it changed.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use refab_config::{FaultResponse, ResolvedPrinter};
use refab_driver::{
    Axes, BoxStream, Capabilities, DriverError, Heater as DriverHeater, LocalJob, PreparedJob,
    PrinterDriver, PrinterEvent, PrinterQuery, PrinterState as DriverState, QueryAnswer,
    RelativeMove, error_code,
};
use refab_gate::{PrinterSettings, SyncedConfig};
use refab_protocol::commands::QueryName;
use refab_protocol::events::{
    CapabilitiesReport, Heater, JobFailed, JobFinished, JobProgress, Log, LogLevel, PauseReason,
    PrinterState, PrinterStateChanged, QueryAnswer as ProtocolQueryAnswer, QueryData, Telemetry,
    TempReading,
};
use refab_protocol::{BridgeBody, CommandResult, JobId, MessageId, Outcome, PrinterId, Sha256Hex};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::blocking::blocking_async;
use crate::keep_awake::KeepAwake;
use crate::pause::{PauseTracker, fault_reason};
use crate::registry::{JobRecord, PreparedRecord, Registry};
use crate::sink::EventSink;

/// How long the task waits between attempts to reach a lost printer.
pub const RECONNECT_INTERVAL: Duration = Duration::from_secs(5);

/// Whether a failed try's reason is new since the last one logged at info
/// (and remembers it). A success or a Reconnect clears it, so the next
/// failure is logged again.
pub(crate) fn new_failure(last: &mut Option<String>, reason: String) -> bool {
    if last.as_deref() == Some(reason.as_str()) {
        return false;
    }
    *last = Some(reason);
    true
}

/// After the PC wakes, how long a lost printer still counts as lost to the
/// sleep (`interrupted`) rather than to a cable (`error`).
pub const SLEEP_GRACE: Duration = Duration::from_secs(120);

/// Feed rate for a `printer.move` that names none, mm/min. The firmware
/// clamps it to each axis's own maximum.
pub const DEFAULT_FEEDRATE_MM_MIN: f32 = 1200.0;

/// Whether the PC is asleep, or woke a moment ago.
#[derive(Debug, Default)]
pub struct SleepWatch {
    suspended: AtomicBool,
    resumed_at: Mutex<Option<Instant>>,
}

impl SleepWatch {
    /// The PC is going to sleep.
    pub fn suspend(&self) {
        self.suspended.store(true, Ordering::SeqCst);
    }

    /// The PC woke up.
    pub fn resume(&self) {
        self.suspended.store(false, Ordering::SeqCst);
        *self.resumed_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    /// Asleep, or woke within [`SLEEP_GRACE`].
    pub fn in_window(&self) -> bool {
        self.suspended.load(Ordering::SeqCst)
            || self
                .resumed_at
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some_and(|t| t.elapsed() < SLEEP_GRACE)
    }
}

/// What every printer task shares with the core.
pub(crate) struct Env {
    pub(crate) sink: Arc<dyn EventSink>,
    pub(crate) registry: Arc<Registry>,
    pub(crate) keep_awake: Arc<KeepAwake>,
    pub(crate) config: Arc<RwLock<Option<SyncedConfig>>>,
    pub(crate) sleep: Arc<SleepWatch>,
}

impl Env {
    fn settings(&self, printer: &PrinterId) -> Option<ResolvedPrinter> {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        match config.as_ref()?.printer(printer) {
            PrinterSettings::Synced(p) => Some(p.clone()),
            _ => None,
        }
    }
}

/// A prepared job: downloaded, hash-checked, and checked by the driver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedInfo {
    pub(crate) job_id: JobId,
    pub(crate) gcode_sha256: Sha256Hex,
    pub(crate) path: PathBuf,
}

/// The running (or held) job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningJob {
    pub(crate) job_id: JobId,
    pub(crate) gcode_sha256: Sha256Hex,
}

/// What the core reads about a printer: for the gate, the snapshot and the
/// tray.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PrinterView {
    pub(crate) state: PrinterState,
    pub(crate) job: Option<RunningJob>,
    pub(crate) prepared: Option<PreparedInfo>,
    pub(crate) telemetry: Option<Telemetry>,
    pub(crate) capabilities: Option<Capabilities>,
    /// The last `printer.capabilities` sent (sent again after every
    /// `state.snapshot`).
    pub(crate) capabilities_report: Option<CapabilitiesReport>,
}

impl Default for PrinterView {
    fn default() -> Self {
        PrinterView {
            state: PrinterState::Offline,
            job: None,
            prepared: None,
            telemetry: None,
            capabilities: None,
            capabilities_report: None,
        }
    }
}

/// A command the gate accepted, for the printer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    /// Start the prepared job the gate checked: its ID, and the file (hash
    /// and cached path) the gate scanned.
    Start(PreparedInfo),
    Pause,
    Resume,
    Cancel,
    EmergencyStop,
    SetTemperature(DriverHeater, f32),
    Home(Axes),
    Move(RelativeMove),
    Gcode(String),
    /// A named read-only question (`printer.query`).
    Query(QueryName),
}

/// What the task is told.
pub(crate) enum Op {
    /// Run an accepted command and report its `result`.
    Exec {
        command_id: MessageId,
        action: Action,
    },
    /// The file of `job.prepare` is cached and hash-checked: let the driver
    /// check it, then report the `result`.
    Prepared {
        command_id: MessageId,
        job: PreparedInfo,
    },
    /// `job.prepare` failed before reaching the printer.
    PrepareFailed {
        command_id: MessageId,
        code: &'static str,
        message: String,
    },
    /// The cloud is gone and `on_server_disconnect` is `pause`.
    CloudPause,
    /// Disconnect and stop the task.
    Shutdown(oneshot::Sender<()>),
    /// The printer is forgotten (absent from a `config.sync`, G-07): cancel
    /// its job on the printer and turn its heaters off first, then
    /// disconnect and stop the task.
    Forget(oneshot::Sender<()>),
    /// A person's Reconnect (the tray): drop the connection and connect
    /// again now. Answers `false`, doing nothing, while a job runs on the
    /// printer and is not held.
    Reconnect(oneshot::Sender<bool>),
}

impl Op {
    fn is_emergency_stop(&self) -> bool {
        matches!(
            self,
            Op::Exec {
                action: Action::EmergencyStop,
                ..
            }
        )
    }
}

/// A driver call, owned, so the future borrows only the driver.
enum Call {
    Prepare(LocalJob),
    Start(Option<LocalJob>, Option<PreparedJob>),
    Pause,
    Resume,
    Cancel,
    SetTemperature(DriverHeater, f32),
    Home(Axes),
    Move(RelativeMove),
    Gcode(String),
    /// A printer query, and the gate's check of the one line or request
    /// the driver would send for it.
    Query(PrinterQuery, Box<dyn Fn(&str) -> bool + Send + Sync>),
}

/// What a driver call gave back.
enum Done {
    Nothing,
    Prepared(PreparedJob),
    Answer(QueryAnswer),
}

/// A printer query may take this long (spec `bridge-hub-protocol.md`,
/// "Printer queries"); the server waits 15 s for the answer.
pub(crate) const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

fn call<'a>(
    driver: &'a mut dyn PrinterDriver,
    call: &'a Call,
) -> BoxFuture<'a, refab_driver::Result<Done>> {
    Box::pin(async move {
        let nothing = |()| Done::Nothing;
        match call {
            // The Marlin driver reads the file here: blocking I/O.
            Call::Prepare(job) => blocking_async(driver.prepare_job(job))
                .await
                .map(Done::Prepared),
            Call::Start(local, prepared) => {
                let prepared = match (prepared, local) {
                    (Some(p), _) => p.clone(),
                    (None, Some(local)) => blocking_async(driver.prepare_job(local)).await?,
                    (None, None) => {
                        return Err(DriverError::InvalidArgument("no prepared job".into()));
                    }
                };
                blocking_async(driver.start_job(&prepared)).await?;
                Ok(Done::Prepared(prepared))
            }
            Call::Pause => driver.pause().await.map(nothing),
            Call::Resume => driver.resume().await.map(nothing),
            Call::Cancel => driver.cancel().await.map(nothing),
            Call::SetTemperature(h, c) => driver.set_temperature(*h, *c).await.map(nothing),
            Call::Home(axes) => driver.home(*axes).await.map(nothing),
            Call::Move(mv) => driver.move_axes(*mv).await.map(nothing),
            Call::Gcode(line) => driver.send_gcode(line).await.map(nothing),
            Call::Query(query, allow) => {
                match tokio::time::timeout(QUERY_TIMEOUT, driver.query(*query, allow.as_ref()))
                    .await
                {
                    Ok(answer) => answer.map(Done::Answer),
                    Err(_) => Err(DriverError::Timeout(format!("the {query} query"))),
                }
            }
        }
    })
}

/// The `result` error of a failed printer query: as [`error_outcome`], but
/// a printer without power answers `no_power` (spec
/// `bridge-hub-protocol.md`, "Printer queries").
pub(crate) fn query_error_outcome(e: &DriverError) -> Outcome {
    match e {
        DriverError::Printer { code, .. } if code == "no_power" => Outcome::Error {
            code: "no_power".into(),
            message: e.to_string(),
        },
        _ => error_outcome(e),
    }
}

/// The driver's name for a protocol query.
pub(crate) fn printer_query(query: QueryName) -> PrinterQuery {
    match query {
        QueryName::FirmwareInfo => PrinterQuery::FirmwareInfo,
        QueryName::Position => PrinterQuery::Position,
        QueryName::Endstops => PrinterQuery::Endstops,
        QueryName::Temperatures => PrinterQuery::Temperatures,
        QueryName::Settings => PrinterQuery::Settings,
        QueryName::BedMesh => PrinterQuery::BedMesh,
    }
}

/// The `result` error code of a driver error.
pub(crate) fn error_outcome(e: &DriverError) -> Outcome {
    let code = match e {
        DriverError::NotConnected => "not_connected",
        DriverError::Unsupported(_) => "unsupported",
        DriverError::WrongState { .. } => "wrong_state",
        DriverError::InvalidArgument(_) => "invalid_argument",
        DriverError::Timeout(_) => "timeout",
        DriverError::Disconnected => "disconnected",
        DriverError::Printer { .. } => "printer_error",
        DriverError::Protocol(_) => "protocol",
        DriverError::Transport(_) => "transport",
        DriverError::Io(_) => "io",
    };
    Outcome::Error {
        code: code.into(),
        message: e.to_string(),
    }
}

fn is_lost(state: &DriverState) -> bool {
    match state {
        DriverState::Offline => true,
        DriverState::Error { code, .. } => {
            code == error_code::DISCONNECTED
                || code == error_code::TIMEOUT
                // A network printer refused at connect (ADR-0045) is tried
                // again later; nothing is sent to it meanwhile.
                || crate::network::is_connection_refusal(code)
        }
        _ => false,
    }
}

fn readings(temps: &[refab_driver::Temperature]) -> Vec<TempReading> {
    temps
        .iter()
        .filter(|t| t.actual_c.is_finite())
        .map(|t| {
            let (heater, index) = match t.heater {
                DriverHeater::Nozzle(n) => (Heater::Nozzle, n),
                DriverHeater::Bed => (Heater::Bed, 0),
                DriverHeater::Chamber => (Heater::Chamber, 0),
            };
            TempReading {
                heater,
                index,
                actual_c: f64::from(t.actual_c),
                target_c: t.target_c.is_finite().then_some(f64::from(t.target_c)),
            }
        })
        .collect()
}

/// Reactions the task runs once the driver is free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reaction {
    FaultPause(PauseReason),
    AfterPrint,
}

/// The task's state, apart from the driver (so it can follow events while a
/// driver call is in flight).
struct St {
    id: PrinterId,
    usb: bool,
    env: Arc<Env>,
    view: Arc<Mutex<PrinterView>>,
    driver_state: DriverState,
    caps: Option<Capabilities>,
    /// Detection after the last connect is over: `caps` may be reported.
    caps_ready: bool,
    /// The last `printer.capabilities` sent.
    caps_report: Option<CapabilitiesReport>,
    job: Option<RunningJob>,
    /// The job was lost with the printer (or a restart): reported paused for
    /// this fault reason whatever the driver says now.
    held: Option<PauseReason>,
    pause: PauseTracker,
    prepared: Option<PreparedInfo>,
    driver_prepared: Option<PreparedJob>,
    cancelling: bool,
    telemetry: Option<Telemetry>,
    sent: Option<(PrinterState, Option<JobId>)>,
    persisted: Option<(Option<JobRecord>, Option<PreparedRecord>)>,
    queue: VecDeque<Op>,
    reactions: VecDeque<Reaction>,
    next_connect: Option<Instant>,
    /// Why the last connection try failed, logged once per new reason.
    connect_failure: Option<String>,
}

impl St {
    fn send(&self, body: BridgeBody) {
        self.env.sink.send(Some(self.id.clone()), body);
    }

    fn result(&self, command_id: MessageId, outcome: Outcome) {
        self.send(BridgeBody::Result(CommandResult {
            command_id,
            outcome,
        }));
    }

    fn notify(&self, message: String) {
        tracing::warn!(printer = %self.id, "{message}");
        self.send(BridgeBody::Log(Log {
            level: LogLevel::Warn,
            message,
            target: Some("printer".into()),
        }));
    }

    fn reported(&self) -> PrinterState {
        if let Some(reason) = self.held {
            return PrinterState::Paused { reason };
        }
        match &self.driver_state {
            DriverState::Offline => PrinterState::Offline,
            DriverState::Idle => PrinterState::Idle,
            DriverState::Preparing => PrinterState::Preparing,
            DriverState::Printing => PrinterState::Printing,
            DriverState::Paused => PrinterState::Paused {
                reason: self.pause.reason().unwrap_or(PauseReason::Panel),
            },
            DriverState::Finishing => PrinterState::Finishing,
            DriverState::Error { code, message } => PrinterState::Error {
                code: code.clone(),
                message: message.clone(),
            },
            DriverState::Busy => PrinterState::Busy,
        }
    }

    /// Update the shared view (what the gate, the snapshot and the tray
    /// read).
    fn update_view(&self) -> PrinterState {
        let state = self.reported();
        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        view.state = state.clone();
        view.job = self.job.clone();
        view.prepared = self.prepared.clone();
        view.telemetry = self.telemetry.clone();
        view.capabilities = self.caps.clone();
        view.capabilities_report = self.caps_report.clone();
        state
    }

    /// Update the shared view, report a state change, and persist the job.
    fn publish(&mut self) {
        // What the printer reported about itself, when it changed (ADR-0033).
        if self.caps_ready
            && let Some(caps) = &self.caps
        {
            let report = crate::capabilities::report(caps);
            if self.caps_report.as_ref() != Some(&report) {
                self.send(BridgeBody::PrinterCapabilities(Box::new(report.clone())));
                self.caps_report = Some(report);
            }
        }
        let state = self.update_view();
        let job_id = self.job.as_ref().map(|j| j.job_id.clone());
        let now = (state.clone(), job_id.clone());
        if self.sent.as_ref() != Some(&now) {
            self.sent = Some(now);
            self.send(BridgeBody::PrinterState(PrinterStateChanged {
                state,
                job_id,
            }));
        }
        let record = (
            self.job.as_ref().map(|j| JobRecord {
                job_id: j.job_id.clone(),
                gcode_sha256: j.gcode_sha256.clone(),
                pause_reason: match self.reported() {
                    PrinterState::Paused { reason } => Some(reason),
                    _ => None,
                },
            }),
            self.prepared.as_ref().map(|p| PreparedRecord {
                job_id: p.job_id.clone(),
                gcode_sha256: p.gcode_sha256.clone(),
                path: p.path.clone(),
            }),
        );
        if self.persisted.as_ref() != Some(&record) {
            let (job, prepared) = record.clone();
            self.env.registry.modify(&self.id, |r| {
                r.job = job;
                r.prepared = prepared;
            });
            self.persisted = Some(record);
        }
    }

    fn settings(&self) -> Option<ResolvedPrinter> {
        self.env.settings(&self.id)
    }

    /// The job is over (finished, failed, cancelled, stopped).
    fn end_job(&mut self, after_print: bool) {
        if self.job.take().is_none() && self.held.is_none() {
            return;
        }
        self.held = None;
        self.pause.on_job_end();
        self.cancelling = false;
        if self.usb {
            self.env.keep_awake.usb_print(&self.id, false);
        }
        if after_print {
            self.reactions.push_back(Reaction::AfterPrint);
        }
    }

    fn observe(&mut self, event: PrinterEvent) {
        if let Some(reason) = fault_reason(&event) {
            self.on_fault(reason, &event);
            self.publish();
            return;
        }
        match event {
            PrinterEvent::State(state) => self.on_state(state),
            PrinterEvent::Telemetry {
                temps,
                progress_pct,
                layer,
                eta_s,
            } => {
                let job_id = self.job.as_ref().map(|j| j.job_id.clone());
                let progress = progress_pct
                    .filter(|p| p.is_finite())
                    .map(|p| f64::from(p.clamp(0.0, 100.0)));
                let eta = eta_s.map(|e| u32::try_from(e).unwrap_or(u32::MAX));
                let telemetry = Telemetry {
                    temps: readings(&temps),
                    progress_pct: progress,
                    layer,
                    eta_s: eta,
                    job_id: job_id.clone(),
                };
                self.send(BridgeBody::PrinterTelemetry(telemetry.clone()));
                if let (Some(job_id), Some(progress_pct)) = (job_id, progress) {
                    self.send(BridgeBody::JobProgress(JobProgress {
                        job_id,
                        progress_pct,
                        layer,
                        eta_s: eta,
                    }));
                }
                self.telemetry = Some(telemetry);
            }
            PrinterEvent::JobFinished => {
                if let Some(job) = self.job.clone()
                    && self.held.is_none()
                {
                    tracing::info!(printer = %self.id, job = %job.job_id, "job finished");
                    self.send(BridgeBody::JobFinished(JobFinished { job_id: job.job_id }));
                    self.end_job(true);
                }
            }
            PrinterEvent::JobFailed { reason } => {
                if let Some(job) = self.job.clone()
                    && self.held.is_none()
                {
                    self.send(BridgeBody::JobFailed(JobFailed {
                        job_id: job.job_id,
                        code: "printer".into(),
                        message: reason,
                    }));
                    self.end_job(true);
                }
            }
            PrinterEvent::Log { line } => {
                tracing::debug!(printer = %self.id, line = %line, "printer");
            }
            // Fault events are handled above.
            PrinterEvent::FilamentRunout
            | PrinterEvent::ThermalWarning { .. }
            | PrinterEvent::PrinterError { .. } => {}
        }
        self.publish();
    }

    fn on_fault(&mut self, reason: PauseReason, event: &PrinterEvent) {
        let message = match event {
            PrinterEvent::FilamentRunout => "filament runout".to_owned(),
            PrinterEvent::ThermalWarning { message, .. } => format!("thermal warning: {message}"),
            PrinterEvent::PrinterError { message, .. } => format!("printer error: {message}"),
            _ => "fault".to_owned(),
        };
        self.notify(message);
        if self.held.is_some() {
            return;
        }
        let paused = self.driver_state == DriverState::Paused;
        self.pause.on_fault(reason, paused);
        if !paused && self.job.is_some() {
            self.reactions.push_back(Reaction::FaultPause(reason));
        } else if !paused {
            self.pause.drop_pending_fault();
        }
    }

    fn on_state(&mut self, state: DriverState) {
        let was = std::mem::replace(&mut self.driver_state, state.clone());
        match &state {
            DriverState::Paused => {
                self.pause.on_paused();
            }
            DriverState::Printing => {
                if was == DriverState::Paused {
                    self.pause.on_running();
                }
            }
            DriverState::Idle => {
                if self.job.is_some() && self.held.is_none() {
                    if self.cancelling {
                        self.end_job(true);
                    } else if was != DriverState::Idle {
                        // Stopped without a finished or failed event.
                        let job = self.job.clone().expect("checked");
                        self.send(BridgeBody::JobFailed(JobFailed {
                            job_id: job.job_id,
                            code: "stopped".into(),
                            message: "the printer stopped the job".into(),
                        }));
                        self.end_job(true);
                    }
                }
            }
            DriverState::Error { code, message } => {
                if self.job.is_some() && self.held.is_none() {
                    if is_lost(&state) {
                        self.hold_lost();
                    } else {
                        let job = self.job.clone().expect("checked");
                        self.send(BridgeBody::JobFailed(JobFailed {
                            job_id: job.job_id,
                            code: code.clone(),
                            message: message.clone(),
                        }));
                        // The printer halted: nothing can be sent to it.
                        self.end_job(false);
                    }
                }
            }
            DriverState::Offline => {
                if self.job.is_some() && self.held.is_none() {
                    self.hold_lost();
                }
            }
            DriverState::Preparing | DriverState::Finishing | DriverState::Busy => {}
        }
    }

    /// The printer was lost mid-print: a fault pause, held until a person
    /// decides.
    fn hold_lost(&mut self) {
        let reason = if self.env.sleep.in_window() {
            PauseReason::Interrupted
        } else {
            PauseReason::Error
        };
        self.held = Some(reason);
        if self.usb {
            self.env.keep_awake.usb_print(&self.id, false);
        }
        self.notify(format!(
            "lost the printer mid-print ({}); the print is paused and needs a person",
            if reason == PauseReason::Interrupted {
                "the PC slept"
            } else {
                "disconnected or not answering"
            }
        ));
    }
}

/// The printer task.
pub(crate) struct Actor {
    driver: Box<dyn PrinterDriver>,
    events: BoxStream<'static, PrinterEvent>,
    events_open: bool,
    rx: mpsc::UnboundedReceiver<Op>,
    rx_open: bool,
    st: St,
}

/// How a restored printer starts.
pub(crate) struct Restore {
    pub(crate) job: Option<JobRecord>,
    pub(crate) prepared: Option<PreparedRecord>,
}

impl Actor {
    pub(crate) fn new(
        id: PrinterId,
        usb: bool,
        driver: Box<dyn PrinterDriver>,
        rx: mpsc::UnboundedReceiver<Op>,
        env: Arc<Env>,
        view: Arc<Mutex<PrinterView>>,
        restore: Restore,
    ) -> Self {
        // Subscribe before connecting, so no event is missed.
        let events = driver.events();
        let (job, held, pause) = match restore.job {
            // A job the bridge was running when it stopped. Its stream (USB)
            // is gone: a fault pause that keeps a fault reason it had, or
            // `interrupted` (gate rule 8: resuming needs a person).
            Some(record) => {
                let reason = match record.pause_reason {
                    Some(r) if r.is_fault() => r,
                    _ => PauseReason::Interrupted,
                };
                (
                    Some(RunningJob {
                        job_id: record.job_id,
                        gcode_sha256: record.gcode_sha256,
                    }),
                    Some(reason),
                    PauseTracker::paused(reason),
                )
            }
            None => (None, None, PauseTracker::default()),
        };
        let prepared = restore.prepared.map(|p| PreparedInfo {
            job_id: p.job_id,
            gcode_sha256: p.gcode_sha256,
            path: p.path,
        });
        let actor = Actor {
            driver,
            events,
            events_open: true,
            rx,
            rx_open: true,
            st: St {
                id,
                usb,
                env,
                view,
                driver_state: DriverState::Offline,
                caps: None,
                caps_ready: false,
                caps_report: None,
                job,
                held,
                pause,
                prepared,
                driver_prepared: None,
                cancelling: false,
                telemetry: None,
                sent: None,
                persisted: None,
                queue: VecDeque::new(),
                reactions: VecDeque::new(),
                next_connect: Some(Instant::now()),
                connect_failure: None,
            },
        };
        // A restored job is reported held from the first snapshot on.
        actor.st.update_view();
        actor
    }

    pub(crate) async fn run(mut self) {
        if self.st.held.is_some() {
            self.st.notify(
                "a print was interrupted by a bridge restart; it is paused and needs a person"
                    .into(),
            );
        }
        self.st.publish();
        loop {
            self.drain_events();
            if let Some(reaction) = self.st.reactions.pop_front() {
                self.react(reaction).await;
                continue;
            }
            if let Some(op) = self.st.queue.pop_front() {
                if let Some(done) = self.op(op).await {
                    let _ = self.driver.disconnect().await;
                    let _ = done.send(());
                    return;
                }
                continue;
            }
            if self.st.next_connect.is_none()
                && is_lost(&self.st.driver_state)
                && !self.st.queue.iter().any(Op::is_emergency_stop)
            {
                self.st.next_connect = Some(Instant::now() + RECONNECT_INTERVAL);
            }
            let reconnect_at = self.st.next_connect;
            tokio::select! {
                event = self.events.next(), if self.events_open => match event {
                    Some(event) => self.st.observe(event),
                    None => self.events_open = false,
                },
                op = self.rx.recv(), if self.rx_open => match op {
                    Some(op) => self.st.queue.push_back(op),
                    None => self.rx_open = false,
                },
                _ = tokio::time::sleep_until(reconnect_at.unwrap_or_else(Instant::now)),
                    if reconnect_at.is_some() => self.reconnect().await,
                else => return,
            }
        }
    }

    /// Follow every event already waiting, so reactions see the newest state.
    fn drain_events(&mut self) {
        while self.events_open {
            match self.events.next().now_or_never() {
                Some(Some(event)) => self.st.observe(event),
                Some(None) => self.events_open = false,
                None => break,
            }
        }
    }

    async fn reconnect(&mut self) {
        self.st.next_connect = None;
        // Only a printer that is still lost; never one that came back (a
        // reconnect would end a running print).
        let state = self.driver.state().await.unwrap_or(DriverState::Offline);
        if !is_lost(&state) {
            return;
        }
        match self.driver.connect().await {
            Ok(caps) => {
                tracing::info!(printer = %self.st.id, firmware = %caps.firmware_name, "printer connected");
                self.st.connect_failure = None;
                self.st.caps = Some(caps);
                self.st.caps_ready = false;
                self.drain_events();
                self.st
                    .on_state(self.driver.state().await.unwrap_or(DriverState::Offline));
                self.st.driver_prepared = None;
                if self.st.held.is_some() {
                    // The interrupted print cannot continue: heaters off now
                    // (stop direction) rather than when a person cancels.
                    self.st.reactions.push_back(Reaction::AfterPrint);
                } else if self.st.job.is_none()
                    && self.st.driver_state == DriverState::Idle
                    && self.detect().await
                {
                    // Stopped by an emergency stop: done.
                    return;
                }
                self.st.caps_ready = true;
            }
            Err(e) => {
                // Logged at info once per new reason, so the log says why a
                // printer stays offline without a line every 5 s.
                if new_failure(&mut self.st.connect_failure, e.to_string()) {
                    tracing::info!(printer = %self.st.id, error = %e, "printer not reachable; trying again every 5 s");
                } else {
                    tracing::debug!(printer = %self.st.id, error = %e, "printer not reachable");
                }
                self.drain_events();
                // A network refusal (an address outside the private ranges,
                // a redirect, a refused key, another printer at the address)
                // is the printer's `error` state with its code (ADR-0045). A
                // USB port that opened but never answered is `timeout` with
                // the driver's words (the board may have halted), so the app
                // can say why; anything else is `offline`. Tries go on.
                let code = crate::network::failure_code(&e);
                self.st.driver_state = if crate::network::is_connection_refusal(code) {
                    DriverState::error(code, e.to_string())
                } else if self.st.usb && matches!(e, DriverError::Timeout(_)) {
                    DriverState::error(error_code::TIMEOUT, e.to_string())
                } else {
                    DriverState::Offline
                };
                self.st.next_connect = Some(Instant::now() + RECONNECT_INTERVAL);
            }
        }
        self.st.publish();
    }

    /// Detect what the printer can tell about itself, through the gate: each
    /// query the driver would send is checked against the printer's state
    /// as the gate sees it (idle, no job) and the read-only list. Returns
    /// `true` if an emergency stop cut it short (and ran).
    async fn detect(&mut self) -> bool {
        enum End {
            Done(refab_driver::Result<Capabilities>),
            Stopped(MessageId),
        }
        // The gate reads the view: make it current.
        self.st.publish();
        let view = self.st.view.clone();
        let id = self.st.id.clone();
        let allow = move |line: &str| {
            let view = view.lock().unwrap_or_else(|e| e.into_inner());
            match refab_gate::check_query(line, Some(&view.state), view.job.is_some()) {
                Ok(()) => true,
                // A network driver's read-only detection request, under the
                // same rule: idle, no job (see `drivers::is_network_query`).
                Err(refab_gate::QueryRefusal::NotAQuery(_))
                    if crate::drivers::is_network_query(line) =>
                {
                    let ok = view.state == PrinterState::Idle && view.job.is_none();
                    if !ok {
                        tracing::warn!(printer = %id, line, "detection query refused: not idle");
                    }
                    ok
                }
                Err(refusal) => {
                    tracing::warn!(printer = %id, line, %refusal, "detection query refused by the gate");
                    false
                }
            }
        };
        let Actor {
            driver,
            events,
            events_open,
            rx,
            rx_open,
            st,
        } = self;
        let end = {
            let fut = driver.detect(&allow);
            tokio::pin!(fut);
            loop {
                tokio::select! {
                    biased;
                    op = rx.recv(), if *rx_open => match op {
                        Some(Op::Exec { command_id: stop_id, action: Action::EmergencyStop }) => {
                            break End::Stopped(stop_id);
                        }
                        Some(op) => st.queue.push_back(op),
                        None => *rx_open = false,
                    },
                    event = events.next(), if *events_open => match event {
                        Some(event) => st.observe(event),
                        None => *events_open = false,
                    },
                    result = &mut fut => break End::Done(result),
                }
            }
        };
        match end {
            End::Done(Ok(caps)) => {
                self.st.caps = Some(caps);
                false
            }
            End::Done(Err(DriverError::Unsupported(_))) => false,
            End::Done(Err(e)) => {
                tracing::info!(printer = %self.st.id, error = %e, "printer detection incomplete");
                self.drain_events();
                false
            }
            End::Stopped(stop_id) => {
                self.emergency_stop(stop_id).await;
                self.st.caps_ready = true;
                true
            }
        }
    }

    async fn react(&mut self, reaction: Reaction) {
        match reaction {
            Reaction::FaultPause(reason) => {
                if !self.st.pause.has_pending_fault() {
                    // The printer paused itself already.
                    return;
                }
                let response = self
                    .st
                    .settings()
                    .map_or(FaultResponse::PauseAndNotify, |s| {
                        if reason == PauseReason::Runout {
                            s.safety.on_filament_runout
                        } else {
                            s.safety.on_error
                        }
                    });
                if response == FaultResponse::PauseAndNotify
                    && self.st.driver_state == DriverState::Printing
                {
                    if let Err(e) = self.driver.pause().await {
                        tracing::warn!(printer = %self.st.id, error = %e, "fault pause failed");
                    }
                    self.drain_events();
                }
                if self.st.driver_state != DriverState::Paused {
                    self.st.pause.drop_pending_fault();
                }
                self.st.publish();
            }
            Reaction::AfterPrint => {
                let (cool_down, motors_off) = self.st.settings().map_or((true, true), |s| {
                    (
                        s.safety.after_print.cool_down,
                        s.safety.after_print.motors_off,
                    )
                });
                let Some(caps) = self.st.caps.clone() else {
                    return;
                };
                if is_lost(&self.st.driver_state) {
                    return;
                }
                if cool_down {
                    for heater in &caps.heaters {
                        if let Err(e) = self.driver.set_temperature(heater.heater, 0.0).await {
                            tracing::warn!(printer = %self.st.id, heater = %heater.heater, error = %e, "after print: heater off failed");
                        }
                    }
                }
                // The driver interface has no motors-off call; M84 (disable
                // steppers) is the common G-code every v1 firmware takes.
                if motors_off
                    && caps.supports_raw_gcode
                    && let Err(e) = self.driver.send_gcode("M84").await
                {
                    tracing::warn!(printer = %self.st.id, error = %e, "after print: motors off failed");
                }
                self.drain_events();
                self.st.publish();
            }
        }
    }

    /// Run one op. `Some` when the task must stop.
    async fn op(&mut self, op: Op) -> Option<oneshot::Sender<()>> {
        match op {
            Op::Shutdown(done) => return Some(done),
            Op::Forget(done) => {
                self.forget().await;
                return Some(done);
            }
            Op::CloudPause => {
                if self.st.job.is_some()
                    && self.st.held.is_none()
                    && self.st.driver_state == DriverState::Printing
                {
                    tracing::info!(printer = %self.st.id, "cloud lost: pausing (on_server_disconnect: pause)");
                    self.st.pause.expect_command_pause();
                    if self.driver.pause().await.is_err() {
                        self.st.pause.command_pause_failed();
                    }
                    self.drain_events();
                    self.st.publish();
                }
            }
            Op::PrepareFailed {
                command_id,
                code,
                message,
            } => self.st.result(
                command_id,
                Outcome::Error {
                    code: code.into(),
                    message,
                },
            ),
            Op::Prepared { command_id, job } => {
                let local = LocalJob {
                    job_id: job.job_id.as_str().to_owned(),
                    name: format!("{}.gcode", job.job_id.as_str()),
                    path: job.path.clone(),
                };
                if let Some(prepared) = self.call(command_id.clone(), Call::Prepare(local)).await {
                    self.st.prepared = Some(job);
                    self.st.driver_prepared = prepared;
                    self.st.result(command_id, Outcome::Ok);
                    self.st.publish();
                }
            }
            Op::Exec { command_id, action } => self.exec(command_id, action).await,
            Op::Reconnect(reply) => {
                let accepted = self.reconnect_now().await;
                let _ = reply.send(accepted);
            }
        }
        None
    }

    /// A person's Reconnect: drop the connection whatever its state (a
    /// halted or emergency-stopped printer, or a port an unplug left dead)
    /// and connect again at once. Refused while a job runs and is not held.
    async fn reconnect_now(&mut self) -> bool {
        if self.st.job.is_some() && self.st.held.is_none() {
            return false;
        }
        tracing::info!(printer = %self.st.id, "Reconnect pressed in the tray");
        let _ = self.driver.disconnect().await;
        self.drain_events();
        self.st.on_state(DriverState::Offline);
        self.st.caps_ready = false;
        self.st.connect_failure = None;
        self.st.next_connect = Some(Instant::now());
        self.st.publish();
        true
    }

    /// Run a driver call that an emergency stop may cut short. Returns the
    /// call's value on success; on failure the error `result` has been sent.
    async fn call(&mut self, command_id: MessageId, the_call: Call) -> Option<Option<PreparedJob>> {
        self.call_for(command_id, the_call)
            .await
            .map(|done| match done {
                Done::Prepared(prepared) => Some(prepared),
                Done::Nothing | Done::Answer(_) => None,
            })
    }

    /// [`Actor::call`], giving back what the call gave.
    async fn call_for(&mut self, command_id: MessageId, the_call: Call) -> Option<Done> {
        enum End {
            Done(refab_driver::Result<Done>),
            Stopped(MessageId),
        }
        let Actor {
            driver,
            events,
            events_open,
            rx,
            rx_open,
            st,
        } = self;
        let end = {
            let fut = call(driver.as_mut(), &the_call);
            tokio::pin!(fut);
            loop {
                tokio::select! {
                    biased;
                    op = rx.recv(), if *rx_open => match op {
                        Some(Op::Exec { command_id: stop_id, action: Action::EmergencyStop }) => {
                            break End::Stopped(stop_id);
                        }
                        Some(op) => st.queue.push_back(op),
                        None => *rx_open = false,
                    },
                    event = events.next(), if *events_open => match event {
                        Some(event) => st.observe(event),
                        None => *events_open = false,
                    },
                    result = &mut fut => break End::Done(result),
                }
            }
        };
        match end {
            End::Done(Ok(value)) => Some(value),
            End::Done(Err(e)) => {
                tracing::info!(printer = %self.st.id, error = %e, "printer command failed");
                let outcome = if matches!(the_call, Call::Query(..)) {
                    query_error_outcome(&e)
                } else {
                    error_outcome(&e)
                };
                self.st.result(command_id, outcome);
                None
            }
            End::Stopped(stop_id) => {
                self.st.result(
                    command_id,
                    Outcome::Error {
                        code: "interrupted".into(),
                        message: "interrupted by an emergency stop".into(),
                    },
                );
                self.emergency_stop(stop_id).await;
                None
            }
        }
    }

    /// Ask the printer a named read-only question (`printer.query`): the
    /// driver sends its one line or request only if the gate's list has it
    /// and the printer is idle or paused when it goes; the answer goes back
    /// as `printer.query_answer`, then the `result`.
    async fn query(&mut self, command_id: MessageId, query: QueryName) {
        // The gate reads the view: make it current.
        self.st.publish();
        let view = self.st.view.clone();
        let id = self.st.id.clone();
        let allow = move |line: &str| {
            let view = view.lock().unwrap_or_else(|e| e.into_inner());
            match refab_gate::check_printer_query(line, Some(&view.state)) {
                Ok(()) => true,
                // A network driver's read-only request, under the same rule.
                Err(refab_gate::QueryRefusal::NotAQuery(_))
                    if crate::drivers::is_network_printer_query(line) =>
                {
                    let ok = matches!(view.state, PrinterState::Idle | PrinterState::Paused { .. });
                    if !ok {
                        tracing::warn!(printer = %id, line, "printer query refused: not idle or paused");
                    }
                    ok
                }
                Err(refusal) => {
                    tracing::warn!(printer = %id, line, %refusal, "printer query refused by the gate");
                    false
                }
            }
        };
        let the_call = Call::Query(printer_query(query), Box::new(allow));
        let Some(Done::Answer(answer)) = self.call_for(command_id.clone(), the_call).await else {
            return;
        };
        self.st
            .send(BridgeBody::PrinterQueryAnswer(ProtocolQueryAnswer {
                command_id: command_id.clone(),
                query,
                data: QueryData(answer.data),
                lines: answer.lines,
                truncated: answer.truncated,
            }));
        self.st.result(command_id, Outcome::Ok);
    }

    async fn emergency_stop(&mut self, command_id: MessageId) {
        tracing::warn!(printer = %self.st.id, "emergency stop");
        let result = self.driver.emergency_stop().await;
        self.drain_events();
        if let Some(job) = self.st.job.clone() {
            self.st.send(BridgeBody::JobFailed(JobFailed {
                job_id: job.job_id,
                code: "emergency_stop".into(),
                message: "stopped by an emergency stop".into(),
            }));
        }
        // The board is halted: nothing more is sent to it.
        self.st.end_job(false);
        self.st.result(
            command_id,
            match &result {
                Ok(()) => Outcome::Ok,
                Err(e) => error_outcome(e),
            },
        );
        self.st.publish();
    }

    /// Before the task stops for good: a job still on the printer is
    /// cancelled there, and the after-print reaction turns the heaters off
    /// (stop direction; nothing is reported for the forgotten printer).
    async fn forget(&mut self) {
        if self.st.job.is_none() && self.st.held.is_none() {
            return;
        }
        tracing::info!(printer = %self.st.id, "printer forgotten with a job: cancelling it");
        if self.st.held.is_none() && !is_lost(&self.st.driver_state) {
            self.st.cancelling = true;
            if let Err(e) = self.driver.cancel().await {
                tracing::warn!(printer = %self.st.id, error = %e, "cancel of a forgotten printer's job failed");
            }
            self.st.cancelling = false;
            self.drain_events();
        }
        self.st.end_job(true);
        while let Some(reaction) = self.st.reactions.pop_front() {
            if matches!(reaction, Reaction::AfterPrint) {
                self.react(reaction).await;
            }
        }
    }

    async fn exec(&mut self, command_id: MessageId, action: Action) {
        let ok = |st: &St, id: MessageId| st.result(id, Outcome::Ok);
        match action {
            Action::EmergencyStop => self.emergency_stop(command_id).await,
            Action::Start(gated) => {
                // Exactly the file the gate scanned: a re-prepare of the same
                // job ID that landed after the gate is refused, never started.
                let Some(prepared) = self.st.prepared.clone().filter(|p| *p == gated) else {
                    self.st.result(
                        command_id,
                        Outcome::Error {
                            code: "not_prepared".into(),
                            message: "the file the gate checked is no longer the one prepared"
                                .into(),
                        },
                    );
                    return;
                };
                let job_id = prepared.job_id.clone();
                let local = LocalJob {
                    job_id: job_id.as_str().to_owned(),
                    name: format!("{}.gcode", job_id.as_str()),
                    path: prepared.path.clone(),
                };
                self.st.pause.on_job_end();
                self.st.held = None;
                self.st.job = Some(RunningJob {
                    job_id: job_id.clone(),
                    gcode_sha256: prepared.gcode_sha256.clone(),
                });
                if self.st.usb {
                    self.st.env.keep_awake.usb_print(&self.st.id, true);
                }
                // Published before the driver starts it (a USB printer's power
                // check takes seconds): a cancel or pause sent meanwhile is
                // for this job, and runs once the start is done.
                self.st.publish();
                let driver_prepared = self.st.driver_prepared.clone();
                match self
                    .call(
                        command_id.clone(),
                        Call::Start(Some(local), driver_prepared),
                    )
                    .await
                {
                    Some(_) => {
                        tracing::info!(printer = %self.st.id, job = %job_id, "job started");
                        self.st.prepared = None;
                        self.st.driver_prepared = None;
                        ok(&self.st, command_id);
                    }
                    None => {
                        if self.st.job.as_ref().is_some_and(|j| j.job_id == job_id)
                            && self.st.driver_state == DriverState::Idle
                        {
                            self.st.job = None;
                            if self.st.usb {
                                self.st.env.keep_awake.usb_print(&self.st.id, false);
                            }
                        }
                    }
                }
                self.st.publish();
            }
            Action::Pause => {
                if self.st.held.is_some() {
                    // Already paused (held after a fault).
                    ok(&self.st, command_id);
                    return;
                }
                self.st.pause.expect_command_pause();
                match self.call(command_id.clone(), Call::Pause).await {
                    Some(_) => ok(&self.st, command_id),
                    None => self.st.pause.command_pause_failed(),
                }
                self.st.publish();
            }
            Action::Resume => {
                if self.st.held.is_some() {
                    // The stream was lost: a USB print cannot pick up where
                    // it stopped. The job fails (job lifecycle: "or failed if
                    // it cannot resume").
                    let job = self.st.job.clone();
                    self.st.result(
                        command_id,
                        Outcome::Error {
                            code: "cannot_resume".into(),
                            message: "the print was interrupted and cannot continue".into(),
                        },
                    );
                    if let Some(job) = job {
                        self.st.send(BridgeBody::JobFailed(JobFailed {
                            job_id: job.job_id,
                            code: "interrupted".into(),
                            message: "the print was interrupted and cannot continue".into(),
                        }));
                    }
                    self.st.end_job(true);
                    self.st.publish();
                    return;
                }
                if self.call(command_id.clone(), Call::Resume).await.is_some() {
                    ok(&self.st, command_id);
                }
                self.st.publish();
            }
            Action::Cancel => {
                if self.st.held.is_some() {
                    self.st.end_job(true);
                    ok(&self.st, command_id);
                    self.st.publish();
                    return;
                }
                self.st.cancelling = true;
                if self.call(command_id.clone(), Call::Cancel).await.is_some() {
                    self.drain_events();
                    self.st.end_job(true);
                    ok(&self.st, command_id);
                }
                self.st.cancelling = false;
                self.st.publish();
            }
            Action::SetTemperature(heater, c) => {
                if self
                    .call(command_id.clone(), Call::SetTemperature(heater, c))
                    .await
                    .is_some()
                {
                    ok(&self.st, command_id);
                }
            }
            Action::Home(axes) => {
                if self
                    .call(command_id.clone(), Call::Home(axes))
                    .await
                    .is_some()
                {
                    ok(&self.st, command_id);
                }
            }
            Action::Move(mv) => {
                if self
                    .call(command_id.clone(), Call::Move(mv))
                    .await
                    .is_some()
                {
                    ok(&self.st, command_id);
                }
            }
            Action::Gcode(line) => {
                if self
                    .call(command_id.clone(), Call::Gcode(line))
                    .await
                    .is_some()
                {
                    ok(&self.st, command_id);
                }
            }
            Action::Query(query) => self.query(command_id, query).await,
        }
    }
}
