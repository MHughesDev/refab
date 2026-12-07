//! The connection task: owns the serial stream while connected.
//!
//! One numbered line is in flight at a time; the next goes only after the
//! printer's `ok` (architecture part `marlin-flow`). What goes next, in
//! order: lines to resend after a `Resend:`, then queued manual commands and
//! temperature polls, then the next line of the running job (part
//! `marlin-streamer`). An emergency stop skips all of it: `M112` is written
//! the moment it is asked for, unnumbered, so the printer's emergency parser
//! acts on it at once (part `marlin-estop`).
//!
//! Every reply wait has a deadline from the injected clock. `busy:`
//! keepalives (and temperature reports while a heat-and-wait command runs)
//! move it on (part `marlin-busy`); silence past it ends the connection with
//! the `timeout` error. A lost transport ends it with `disconnected`. Neither
//! is followed by any resume or replay: a later `connect` starts clean.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use refab_driver::transport::ByteStream;
use refab_driver::{
    Capabilities, DisconnectSignal, DriverError, PrinterEvent, PrinterState, Result, SharedClock,
    Temperature, error_code,
};
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::Instant;

use crate::actions::HostAction;
use crate::config::MarlinConfig;
use crate::flow::{Flow, Framed};
use crate::framing::command_word;
use crate::job::JobFile;
use crate::lines::LineReader;
use crate::response::{Incoming, PrinterErrorKind, classify};
use crate::temps::{Reading, Temps, parse_report};

/// `PrinterState::Error` code when the line numbers can no longer be
/// matched with the printer (a resend request outside the window).
pub const ERROR_PROTOCOL: &str = "protocol";
/// `PrinterEvent::PrinterError` code when the printer paused the print
/// itself for a reason other than runout (its screen, an `M600`, a prompt).
pub const ERROR_PRINTER_PAUSED: &str = "printer_paused";

pub(crate) type Reader = LineReader<ReadHalf<Box<dyn ByteStream>>>;
pub(crate) type Writer = WriteHalf<Box<dyn ByteStream>>;
pub(crate) type Reply = oneshot::Sender<Result<()>>;
/// The reply to a read-only query: the lines the printer sent before `ok`.
pub(crate) type QueryReply = oneshot::Sender<Result<Vec<String>>>;

// ---------------------------------------------------------------------------
// State shared with the driver
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) struct Shared {
    state: Mutex<PrinterState>,
    /// The last temperature report (empty until the first one).
    temps: Mutex<Vec<Temperature>>,
    pub(crate) events: broadcast::Sender<PrinterEvent>,
}

impl Shared {
    pub(crate) fn new(capacity: usize) -> Self {
        let (events, _) = broadcast::channel(capacity);
        Shared {
            state: Mutex::new(PrinterState::Offline),
            temps: Mutex::new(Vec::new()),
            events,
        }
    }

    pub(crate) fn temps(&self) -> Vec<Temperature> {
        self.temps.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn set_temps(&self, temps: Vec<Temperature>) {
        *self.temps.lock().unwrap_or_else(|e| e.into_inner()) = temps;
    }

    pub(crate) fn state(&self) -> PrinterState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn set_state(&self, s: PrinterState) {
        let mut cur = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if *cur != s {
            *cur = s.clone();
            drop(cur);
            self.emit(PrinterEvent::State(s));
        }
    }

    pub(crate) fn emit(&self, e: PrinterEvent) {
        // No subscribers is fine.
        let _ = self.events.send(e);
    }

    pub(crate) fn log(&self, line: impl Into<String>) {
        self.emit(PrinterEvent::Log { line: line.into() });
    }
}

// ---------------------------------------------------------------------------
// Commands from the driver
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) enum Cmd {
    Start(Box<JobFile>, Reply),
    Pause(Reply),
    Resume(Reply),
    Cancel(Reply),
    /// Manual G-code lines, sent together; the reply comes with the last
    /// line's `ok`.
    Manual {
        lines: Vec<String>,
        /// Refused while a job is printing (home, move).
        refuse_while_printing: Option<&'static str>,
        /// Append lines that put the positioning modes back as the job (or
        /// the idle printer) had them (after a relative jog).
        restore_positioning: bool,
        reply: Reply,
    },
    /// One read-only query: a detection query (`crate::detect::QUERIES`),
    /// only while idle with no job, or with `paused_ok` a printer query
    /// (`crate::query::QUERY_LINES`), also while paused. The reply carries
    /// the lines before its `ok` (and the `ok` when it carries the answer,
    /// as `M105`'s does).
    Query {
        line: String,
        paused_ok: bool,
        reply: QueryReply,
    },
    Shutdown(oneshot::Sender<()>),
}

// ---------------------------------------------------------------------------
// Task state
// ---------------------------------------------------------------------------

/// What a line in flight is for.
#[derive(Debug)]
enum Kind {
    /// `M110` before a job's first line.
    JobReset,
    /// A line of job `seq`; the job may have been cancelled since.
    Job {
        seq: u64,
        end_offset: u64,
        layer: Option<u32>,
    },
    /// `M400` after job `seq`'s last line: done when the moves are.
    Finish {
        seq: u64,
    },
    Manual(Option<Reply>),
    /// A detection query and the lines answered so far.
    Query {
        reply: Option<QueryReply>,
        lines: Vec<String>,
    },
    Poll,
    /// A line resent after `Resend:` that was already acknowledged once.
    Replay,
    /// `M110` to get back in step after a protocol error.
    Resync,
}

#[derive(Debug)]
struct InFlight {
    framed: Framed,
    kind: Kind,
    /// A heat-and-wait command: temperature reports count as signs of life.
    waits_for_heat: bool,
}

#[derive(Debug)]
struct Queued {
    gcode: String,
    kind: Kind,
}

#[derive(Debug)]
struct Job {
    seq: u64,
    file: Box<JobFile>,
    size: u64,
    /// Bytes of the file the printer has acknowledged.
    acked: u64,
    layer: Option<u32>,
    paused: bool,
    reset_sent: bool,
    finish_sent: bool,
    last_whole_pct: Option<u32>,
}

impl Job {
    fn pct(&self) -> f32 {
        if self.size == 0 {
            return 0.0;
        }
        (self.acked.min(self.size) as f64 * 100.0 / self.size as f64) as f32
    }
}

/// The positioning modes the printer is in, as far as the lines sent show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Positioning {
    relative_xyz: bool,
    /// `None` until an `M82`/`M83` was sent.
    relative_e: Option<bool>,
}

impl Positioning {
    fn observe(&mut self, gcode: &str) {
        match command_word(gcode).as_deref() {
            Some("G90") => self.relative_xyz = false,
            Some("G91") => self.relative_xyz = true,
            Some("M82") => self.relative_e = Some(false),
            Some("M83") => self.relative_e = Some(true),
            _ => {}
        }
    }

    /// Lines that put these modes back after a relative jog (`G91` changes
    /// the extruder mode too, so it is restored explicitly when known).
    fn restore_lines(&self) -> Vec<String> {
        let mut lines = vec![if self.relative_xyz { "G91" } else { "G90" }.to_owned()];
        if let Some(rel) = self.relative_e {
            lines.push(if rel { "M83" } else { "M82" }.to_owned());
        }
        lines
    }
}

/// Why the connection ended.
#[derive(Debug)]
pub(crate) enum End {
    Shutdown(Option<oneshot::Sender<()>>),
    Lost(&'static str, String),
}

fn lost_write(_: std::io::Error) -> End {
    End::Lost(
        error_code::DISCONNECTED,
        "writing to the printer failed (USB unplugged?)".into(),
    )
}

fn heat_wait(gcode: &str) -> bool {
    matches!(
        command_word(gcode).as_deref(),
        Some("M109" | "M190" | "M191" | "M116" | "M303")
    )
}

/// Everything the connection task owns.
pub(crate) struct Conn {
    pub(crate) shared: Arc<Shared>,
    pub(crate) clock: SharedClock,
    pub(crate) config: MarlinConfig,
    pub(crate) caps: Capabilities,
    pub(crate) reader: Reader,
    pub(crate) writer: Writer,
    pub(crate) cmds: mpsc::Receiver<Cmd>,
    pub(crate) estop: mpsc::Receiver<Reply>,
    pub(crate) disconnected: DisconnectSignal,
    pub(crate) flow: Flow,
    pub(crate) temps: Temps,
}

struct Task {
    c: Conn,
    in_flight: Option<InFlight>,
    resend: VecDeque<(Framed, Kind)>,
    swallow_ok: u32,
    queue: VecDeque<Queued>,
    job: Option<Job>,
    job_seq: u64,
    deadline: Option<Instant>,
    /// After an emergency stop or a firmware halt: nothing more is sent
    /// until the printer is reconnected (which resets it).
    halted: bool,
    /// The printer's last `echo:` message (or non-fatal `Error:`). Marlin
    /// says why it halts only on its screen or in the line before the halt
    /// (`echo:Homing Failed`), so the halt's message carries it.
    last_said: Option<String>,
    poll_at: Option<Instant>,
    poll_pending: bool,
    positioning: Positioning,
}

impl Conn {
    pub(crate) async fn run(self) {
        let poll_at = (!self.caps.auto_temp_report)
            .then(|| self.clock.now() + self.config.temp_report_interval);
        let mut task = Task {
            c: self,
            in_flight: None,
            resend: VecDeque::new(),
            swallow_ok: 0,
            queue: VecDeque::new(),
            job: None,
            job_seq: 0,
            deadline: None,
            halted: false,
            last_said: None,
            poll_at,
            poll_pending: false,
            positioning: Positioning::default(),
        };
        let end = task.serve().await;
        task.finish(end);
    }
}

impl Task {
    fn shared(&self) -> &Shared {
        &self.c.shared
    }

    fn state(&self) -> PrinterState {
        self.c.shared.state()
    }

    async fn serve(&mut self) -> End {
        loop {
            if let Err(end) = self.pump().await {
                return end;
            }
            let overdue = sleep_until(&self.c.clock, self.deadline);
            let poll = sleep_until(&self.c.clock, self.poll_at);
            tokio::select! {
                biased;
                stop = self.c.estop.recv() => match stop {
                    Some(reply) => {
                        if let Err(end) = self.emergency_stop(reply).await {
                            return end;
                        }
                    }
                    None => return End::Shutdown(None),
                },
                () = self.c.disconnected.wait() => {
                    return End::Lost(
                        error_code::DISCONNECTED,
                        "the printer was disconnected (USB unplugged?)".into(),
                    );
                }
                cmd = self.c.cmds.recv() => match cmd {
                    None => return End::Shutdown(None),
                    Some(Cmd::Shutdown(done)) => return End::Shutdown(Some(done)),
                    Some(cmd) => self.command(cmd),
                },
                line = self.c.reader.next_line() => match line {
                    Ok(Some(line)) => self.on_line(&line),
                    _ => {
                        return End::Lost(
                            error_code::DISCONNECTED,
                            "the printer closed the connection".into(),
                        );
                    }
                },
                () = overdue => {
                    return End::Lost(error_code::TIMEOUT, "the printer stopped answering".into());
                }
                () = poll => self.poll_tick(),
            }
        }
    }

    /// Fails whatever still waits and sets the final state.
    fn finish(&mut self, end: End) {
        let err = || match &end {
            End::Shutdown(_) => DriverError::NotConnected,
            End::Lost(code, _) if *code == error_code::TIMEOUT => {
                DriverError::Timeout("the printer stopped answering".into())
            }
            End::Lost(..) => DriverError::Disconnected,
        };
        self.fail_pending(err);
        // The job is dropped: it is never resumed or replayed.
        self.job = None;
        match end {
            End::Shutdown(done) => {
                if let Some(done) = done {
                    let _ = done.send(());
                }
            }
            End::Lost(code, message) => {
                self.shared().set_state(PrinterState::error(code, message));
            }
        }
    }

    fn fail_pending(&mut self, err: impl Fn() -> DriverError) {
        let mut kinds: Vec<Kind> = Vec::new();
        kinds.extend(self.in_flight.take().map(|f| f.kind));
        kinds.extend(self.resend.drain(..).map(|(_, kind)| kind));
        kinds.extend(self.queue.drain(..).map(|q| q.kind));
        for kind in kinds {
            match kind {
                Kind::Manual(Some(r)) => {
                    let _ = r.send(Err(err()));
                }
                Kind::Query { reply: Some(r), .. } => {
                    let _ = r.send(Err(err()));
                }
                _ => {}
            }
        }
        self.deadline = None;
        self.swallow_ok = 0;
        self.poll_pending = false;
    }

    // -- sending ------------------------------------------------------------

    /// Sends the next line if none is in flight.
    async fn pump(&mut self) -> Result<(), End> {
        if self.halted || self.in_flight.is_some() {
            return Ok(());
        }
        let next = if let Some(r) = self.resend.pop_front() {
            Some(r)
        } else if let Some(q) = self.queue.pop_front() {
            Some(self.frame_queued(q))
        } else {
            self.next_job_line()
        };
        match next {
            Some((framed, kind)) => self.send(framed, kind).await,
            None => Ok(()),
        }
    }

    fn frame_queued(&mut self, q: Queued) -> (Framed, Kind) {
        let framed = match q.kind {
            Kind::Resync => self.c.flow.reset(),
            _ => {
                self.positioning.observe(&q.gcode);
                self.c.flow.frame(&q.gcode)
            }
        };
        (framed, q.kind)
    }

    /// The running job's next line: `M110` first, then the file's G-code,
    /// then `M400` (the job is done when the printer has finished moving).
    fn next_job_line(&mut self) -> Option<(Framed, Kind)> {
        let job = self.job.as_mut()?;
        if job.paused || job.finish_sent {
            return None;
        }
        if !job.reset_sent {
            job.reset_sent = true;
            return Some((self.c.flow.reset(), Kind::JobReset));
        }
        match job.file.next_line() {
            Ok(Some(line)) => {
                self.positioning.observe(&line.gcode);
                let kind = Kind::Job {
                    seq: job.seq,
                    end_offset: line.end_offset,
                    layer: line.layer,
                };
                Some((self.c.flow.frame(&line.gcode), kind))
            }
            Ok(None) => {
                job.finish_sent = true;
                let seq = job.seq;
                self.shared().set_state(PrinterState::Finishing);
                Some((self.c.flow.frame("M400"), Kind::Finish { seq }))
            }
            Err(e) => {
                self.fail_job(format!("cannot read the job file: {e}"));
                self.shared().set_state(PrinterState::Idle);
                None
            }
        }
    }

    async fn send(&mut self, framed: Framed, kind: Kind) -> Result<(), End> {
        let waits_for_heat = framed
            .text
            .split_once(' ')
            .is_some_and(|(_, rest)| heat_wait(rest));
        let line = format!("{}\n", framed.text);
        self.in_flight = Some(InFlight {
            framed,
            kind,
            waits_for_heat,
        });
        self.deadline = Some(self.c.clock.now() + self.c.config.reply_timeout);
        self.c
            .writer
            .write_all(line.as_bytes())
            .await
            .map_err(lost_write)?;
        self.c.writer.flush().await.map_err(lost_write)
    }

    // -- emergency stop -----------------------------------------------------

    async fn emergency_stop(&mut self, reply: Reply) -> Result<(), End> {
        // Ahead of everything: written now, unnumbered, whatever is in
        // flight or queued. Marlin's emergency parser acts on `M112` as it
        // arrives; without the parser it runs when the printer reads it.
        let sent = async {
            self.c.writer.write_all(b"M112\n").await?;
            self.c.writer.flush().await
        }
        .await;
        self.halted = true;
        self.job = None;
        self.fail_pending(|| DriverError::Printer {
            code: error_code::EMERGENCY_STOP.into(),
            message: "emergency stop".into(),
        });
        self.poll_at = None;
        self.shared().set_state(PrinterState::error(
            error_code::EMERGENCY_STOP,
            "emergency stop: reconnect the printer to use it again",
        ));
        match sent {
            Ok(()) => {
                let _ = reply.send(Ok(()));
                Ok(())
            }
            Err(e) => {
                let _ = reply.send(Err(DriverError::Disconnected));
                Err(lost_write(e))
            }
        }
    }

    // -- commands -----------------------------------------------------------

    fn command(&mut self, cmd: Cmd) {
        let state = self.state();
        let wrong = |action: &'static str| {
            Err(DriverError::WrongState {
                action,
                state: state.clone(),
            })
        };
        if self.halted {
            let (reply, action) = match cmd {
                Cmd::Start(_, r) => (r, "start a job"),
                Cmd::Pause(r) => (r, "pause"),
                Cmd::Resume(r) => (r, "resume"),
                Cmd::Cancel(r) => (r, "cancel"),
                Cmd::Manual { reply, .. } => (reply, "send commands"),
                Cmd::Query { reply, .. } => {
                    let _ = reply.send(Err(DriverError::WrongState {
                        action: "read the printer's settings",
                        state: state.clone(),
                    }));
                    return;
                }
                Cmd::Shutdown(_) => unreachable!("handled by serve"),
            };
            let _ = reply.send(wrong(action));
            return;
        }
        match cmd {
            Cmd::Shutdown(_) => unreachable!("handled by serve"),
            Cmd::Query {
                line,
                paused_ok,
                reply,
            } => {
                // Defence in depth: the bridge's gate allowed this line
                // already; the driver sends nothing but a read-only query,
                // and only while idle with no job (a printer query: or
                // paused).
                let listed = if paused_ok {
                    crate::query::QUERY_LINES.contains(&line.as_str())
                } else {
                    crate::detect::QUERIES.contains(&line.as_str())
                };
                if !listed {
                    let _ = reply.send(Err(DriverError::InvalidArgument(format!(
                        "{line:?} is not a read-only query"
                    ))));
                    return;
                }
                let idle = state == PrinterState::Idle && self.job.is_none();
                let paused = paused_ok && state == PrinterState::Paused;
                if !(idle || paused) {
                    let _ = reply.send(Err(DriverError::WrongState {
                        action: "read the printer's settings",
                        state: state.clone(),
                    }));
                    return;
                }
                self.queue.push_back(Queued {
                    gcode: line,
                    kind: Kind::Query {
                        reply: Some(reply),
                        lines: Vec::new(),
                    },
                });
            }
            Cmd::Start(file, reply) => {
                if state != PrinterState::Idle || self.job.is_some() {
                    let _ = reply.send(wrong("start a job"));
                    return;
                }
                self.job_seq += 1;
                let size = file.size();
                self.job = Some(Job {
                    seq: self.job_seq,
                    file,
                    size,
                    acked: 0,
                    layer: None,
                    paused: false,
                    reset_sent: false,
                    finish_sent: false,
                    last_whole_pct: None,
                });
                self.shared().set_state(PrinterState::Printing);
                self.progress(false);
                let _ = reply.send(Ok(()));
            }
            Cmd::Pause(reply) => match &mut self.job {
                Some(job) if state == PrinterState::Printing => {
                    job.paused = true;
                    self.shared().set_state(PrinterState::Paused);
                    let _ = reply.send(Ok(()));
                }
                _ => {
                    let _ = reply.send(wrong("pause"));
                }
            },
            Cmd::Resume(reply) => match &mut self.job {
                Some(job) if state == PrinterState::Paused => {
                    job.paused = false;
                    self.shared().set_state(PrinterState::Printing);
                    let _ = reply.send(Ok(()));
                }
                _ => {
                    let _ = reply.send(wrong("resume"));
                }
            },
            Cmd::Cancel(reply) => {
                if self.job.take().is_some() {
                    // A line in flight is still answered; its `ok` is matched
                    // and ignored. The printer finishes the few moves it has
                    // buffered.
                    self.shared().set_state(PrinterState::Idle);
                    let _ = reply.send(Ok(()));
                } else {
                    let _ = reply.send(wrong("cancel"));
                }
            }
            Cmd::Manual {
                mut lines,
                refuse_while_printing,
                restore_positioning,
                reply,
            } => {
                if let Some(action) = refuse_while_printing
                    && matches!(
                        state,
                        PrinterState::Printing | PrinterState::Finishing | PrinterState::Preparing
                    )
                {
                    let _ = reply.send(wrong(action));
                    return;
                }
                if restore_positioning {
                    lines.extend(self.positioning.restore_lines());
                }
                let last = lines.len().saturating_sub(1);
                let mut reply = Some(reply);
                for (i, gcode) in lines.into_iter().enumerate() {
                    let kind = Kind::Manual(if i == last { reply.take() } else { None });
                    self.queue.push_back(Queued { gcode, kind });
                }
                if let Some(r) = reply {
                    let _ = r.send(Ok(()));
                }
            }
        }
    }

    fn poll_tick(&mut self) {
        self.poll_at = Some(self.c.clock.now() + self.c.config.temp_report_interval);
        if !self.poll_pending && !self.halted {
            self.poll_pending = true;
            self.queue.push_back(Queued {
                gcode: "M105".into(),
                kind: Kind::Poll,
            });
        }
    }

    // -- receiving ----------------------------------------------------------

    fn on_line(&mut self, line: &str) {
        match classify(line) {
            Incoming::Ok(rest) => {
                if let Some(readings) = parse_report(&rest) {
                    self.on_temps(&readings);
                    // `M105` answers on its `ok` line: keep it for the query.
                    if self.swallow_ok == 0
                        && let Some(InFlight {
                            kind: Kind::Query { lines, .. },
                            ..
                        }) = &mut self.in_flight
                    {
                        lines.push(line.trim().to_owned());
                    }
                }
                self.on_ok();
            }
            Incoming::Resend(n) => self.on_resend(n),
            Incoming::Busy(_) => self.alive(),
            Incoming::Temperatures(readings) => {
                if self.in_flight.as_ref().is_some_and(|f| f.waits_for_heat) {
                    self.alive();
                }
                self.on_temps(&readings);
            }
            Incoming::Action(action) => {
                self.shared().log(line.trim());
                self.on_action(action);
            }
            Incoming::Error(kind, text) => {
                self.shared().log(line.trim());
                self.on_error(kind, text);
            }
            Incoming::Start => {
                self.shared().log(line.trim());
                if !self.halted {
                    self.fatal(
                        error_code::FIRMWARE,
                        "the printer restarted; reconnect it".into(),
                    );
                }
            }
            Incoming::Other(text) => {
                if let Some(InFlight {
                    kind: Kind::Query { lines, .. },
                    ..
                }) = &mut self.in_flight
                {
                    // The answer to a detection query, kept for it.
                    if !text.is_empty() {
                        lines.push(text);
                    }
                } else if !text.is_empty() {
                    if let Some(said) = text.strip_prefix("echo:").map(str::trim)
                        && !said.is_empty()
                    {
                        self.last_said = Some(said.to_owned());
                    }
                    self.shared().log(text);
                }
            }
        }
    }

    /// The printer is alive and working on the line in flight.
    fn alive(&mut self) {
        if self.in_flight.is_some() {
            self.deadline = Some(self.c.clock.now() + self.c.config.reply_timeout);
        }
    }

    fn on_ok(&mut self) {
        if self.halted {
            return;
        }
        if self.swallow_ok > 0 {
            // The `ok` Marlin sends after its `Resend:` request.
            self.swallow_ok -= 1;
            return;
        }
        let Some(done) = self.in_flight.take() else {
            self.shared().log("ok (not expected)");
            return;
        };
        self.deadline = None;
        match done.kind {
            Kind::Manual(Some(reply)) => {
                let _ = reply.send(Ok(()));
            }
            Kind::Query { reply, lines } => {
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(lines));
                }
            }
            Kind::Manual(None) | Kind::JobReset | Kind::Replay | Kind::Resync => {}
            Kind::Poll => self.poll_pending = false,
            Kind::Job {
                seq,
                end_offset,
                layer,
            } => {
                if let Some(job) = self.job.as_mut().filter(|j| j.seq == seq) {
                    job.acked = end_offset;
                    job.layer = layer;
                    self.progress(false);
                }
            }
            Kind::Finish { seq } => {
                if self.job.as_ref().is_some_and(|j| j.seq == seq) {
                    self.progress(true);
                    self.job = None;
                    self.shared().emit(PrinterEvent::JobFinished);
                    self.shared().set_state(PrinterState::Idle);
                }
            }
        }
    }

    fn on_resend(&mut self, requested: u32) {
        if self.halted {
            return;
        }
        let lines = match self.c.flow.rewind(requested) {
            Ok(lines) => lines,
            Err(e) => {
                self.out_of_step(e.to_string());
                return;
            }
        };
        if lines.is_empty() {
            self.shared()
                .log(format!("Resend: {requested} (nothing to resend)"));
            return;
        }
        if self.c.config.ok_after_resend {
            self.swallow_ok += 1;
        }
        let mut current = self.in_flight.take();
        for framed in lines {
            let kind = match &current {
                Some(f) if f.framed.number == framed.number => {
                    current.take().map(|f| f.kind).unwrap_or(Kind::Replay)
                }
                _ => Kind::Replay,
            };
            self.resend.push_back((framed, kind));
        }
        if let Some(still) = current {
            // The printer asked for lines up to one before the line in
            // flight; that line goes again after them.
            self.resend.push_back((still.framed, still.kind));
        }
        self.deadline = None;
    }

    /// The printer and the driver disagree about line numbers: the job
    /// cannot continue safely. Stop it and get back in step with `M110`.
    fn out_of_step(&mut self, reason: String) {
        self.shared().log(reason.clone());
        self.fail_job(reason.clone());
        self.fail_pending(|| DriverError::Protocol("line numbers out of step".into()));
        self.queue.push_front(Queued {
            gcode: String::new(),
            kind: Kind::Resync,
        });
        self.shared()
            .set_state(PrinterState::error(ERROR_PROTOCOL, reason));
    }

    fn on_temps(&mut self, readings: &[Reading]) {
        self.c.temps.update(readings);
        self.c.shared.set_temps(self.c.temps.current());
        let (progress_pct, layer) = match &self.job {
            Some(job) => (Some(job.pct()), job.layer),
            None => (None, None),
        };
        self.shared().emit(PrinterEvent::Telemetry {
            temps: self.c.temps.current(),
            progress_pct,
            layer,
            eta_s: None,
        });
    }

    /// Emits progress when the whole percentage changes (`done`: 100).
    fn progress(&mut self, done: bool) {
        let temps = self.c.temps.current();
        let Some(job) = &mut self.job else { return };
        let pct = if done { 100.0 } else { job.pct() };
        let whole = pct.floor() as u32;
        if job.last_whole_pct != Some(whole) {
            job.last_whole_pct = Some(whole);
            let layer = job.layer;
            self.shared().emit(PrinterEvent::Telemetry {
                temps,
                progress_pct: Some(pct),
                layer,
                eta_s: None,
            });
        }
    }

    fn on_action(&mut self, action: HostAction) {
        if self.halted {
            return;
        }
        match action {
            HostAction::Runout { .. } => {
                if self.job.is_some() {
                    self.shared().emit(PrinterEvent::FilamentRunout);
                    self.printer_paused();
                }
            }
            HostAction::Pause { detail } => {
                if self.job.is_some() {
                    let message = if detail.is_empty() {
                        "the printer paused the print".to_owned()
                    } else {
                        format!("the printer paused the print: {detail}")
                    };
                    self.shared().emit(PrinterEvent::PrinterError {
                        code: ERROR_PRINTER_PAUSED.into(),
                        message,
                    });
                    self.printer_paused();
                }
            }
            HostAction::Resume => {
                // Never resumed on the printer's say-so: resuming is the
                // bridge core's decision (and after a fault, a person's).
                self.shared()
                    .log("the printer asked to resume; resume it from Refab");
            }
            HostAction::Cancel => {
                if self.job.is_some() {
                    self.fail_job("cancelled on the printer".into());
                    self.shared().set_state(PrinterState::Idle);
                }
            }
            HostAction::Other(_) => {}
        }
    }

    /// Stops sending job lines after the printer paused (the fault event has
    /// been emitted already).
    fn printer_paused(&mut self) {
        if let Some(job) = &mut self.job {
            job.paused = true;
            if self.state() == PrinterState::Printing {
                self.shared().set_state(PrinterState::Paused);
            }
        }
    }

    fn on_error(&mut self, kind: PrinterErrorKind, text: String) {
        if self.halted {
            return;
        }
        match kind {
            // Comes with a `Resend:`, which does the work.
            PrinterErrorKind::Framing => {}
            PrinterErrorKind::Halted => {
                let message = match self.last_said.take() {
                    Some(said) => format!("{text} The printer said: {said}"),
                    None => text,
                };
                self.fatal(error_code::FIRMWARE, message)
            }
            PrinterErrorKind::Thermal(heater) => {
                self.shared().emit(PrinterEvent::ThermalWarning {
                    heater,
                    message: text,
                });
            }
            PrinterErrorKind::Other => {
                self.last_said = Some(text.clone());
                self.shared().emit(PrinterEvent::PrinterError {
                    code: error_code::FIRMWARE.into(),
                    message: text,
                });
            }
        }
    }

    /// The printer has stopped for good (halted, restarted): nothing more is
    /// sent until it is reconnected.
    fn fatal(&mut self, code: &'static str, message: String) {
        if self.job.is_some() {
            self.fail_job(message.clone());
        }
        self.halted = true;
        self.poll_at = None;
        self.fail_pending(|| DriverError::Printer {
            code: code.into(),
            message: message.clone(),
        });
        self.shared().set_state(PrinterState::error(code, message));
    }

    /// The driver abandons the job while the connection stays up.
    fn fail_job(&mut self, reason: String) {
        if self.job.take().is_some() {
            self.shared().emit(PrinterEvent::JobFailed { reason });
        }
    }
}

fn sleep_until(clock: &SharedClock, at: Option<Instant>) -> BoxFuture<'static, ()> {
    match at {
        Some(at) => clock.sleep_until(at),
        None => Box::pin(std::future::pending()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positioning_restore_lines() {
        let mut p = Positioning::default();
        assert_eq!(p.restore_lines(), vec!["G90"]);
        p.observe("M83");
        p.observe("G91");
        assert_eq!(p.restore_lines(), vec!["G91", "M83"]);
        p.observe("G90");
        p.observe("M82");
        assert_eq!(p.restore_lines(), vec!["G90", "M82"]);
    }

    #[test]
    fn heat_and_wait_commands() {
        assert!(heat_wait("M109 S200"));
        assert!(heat_wait("M190 S60"));
        assert!(!heat_wait("M104 S200"));
        assert!(!heat_wait("G1 X1"));
    }
}
