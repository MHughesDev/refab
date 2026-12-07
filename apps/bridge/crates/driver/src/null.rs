//! `NullPrinter`: a trivial simulated printer and its driver, in-crate.
//!
//! It proves the conformance suite can be passed and shows how a driver
//! crate wires a simulator: a driver talking a protocol over a
//! [`StreamTransport`], with time from an injected [`Clock`](crate::Clock), and a simulated
//! device on the other end of an in-memory [`stream_link`].
//!
//! The protocol is one text line each way (not Marlin):
//!
//! | Host → device | Device → host |
//! |---|---|
//! | `HELLO` | `ok FIRMWARE <name> <version>` |
//! | `G <gcode>` (one job line) | `ok` after `line_time` |
//! | `TEMP <heater> <celsius>`, `HOME <axes>`, `MOVE <x> <y> <z> <f>`, `RAW <gcode>` | `ok` |
//! | `ESTOP` | nothing; the device halts until the next connection |
//!
//! The driver streams one job line at a time and waits for its `ok`; a reply
//! that does not come within `reply_timeout` is a `timeout` error.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::future::BoxFuture;
use futures::stream::{self, BoxStream};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::clock::{ClockExt, SharedClock, TokioClock};
use crate::conformance::{SimPrinter, Simulator};
use crate::driver::PrinterDriver;
use crate::error::{DriverError, Result};
use crate::transport::memory::{DeviceConnection, DevicePort, stream_link};
use crate::transport::{ByteStream, DisconnectSignal, StreamTransport};
use crate::types::{
    Axes, BuildVolume, CameraKind, Capabilities, Heater, HeaterInfo, JobLocation, Jpeg, LocalJob,
    PreparedJob, PrinterEvent, PrinterState, RelativeMove, error_code,
};

/// Firmware name the simulated device reports.
pub const FIRMWARE_NAME: &str = "NullPrinter";
/// Firmware version the simulated device reports.
pub const FIRMWARE_VERSION: &str = "1.0";

/// How the simulated printer and its driver behave.
#[derive(Clone, Debug)]
pub struct NullConfig {
    /// Simulated time the device takes per job line.
    pub line_time: Duration,
    /// How long the driver waits for any reply.
    pub reply_timeout: Duration,
    /// The device never answers (not even `HELLO`).
    pub silent: bool,
    /// The device stops answering after this many job lines.
    pub silent_after_lines: Option<usize>,
    /// Advertised in `Capabilities::supports_raw_gcode`.
    pub supports_raw_gcode: bool,
}

impl Default for NullConfig {
    fn default() -> Self {
        NullConfig {
            line_time: Duration::from_millis(10),
            reply_timeout: Duration::from_secs(10),
            silent: false,
            silent_after_lines: None,
            supports_raw_gcode: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Simulated device
// ---------------------------------------------------------------------------

/// The simulated device. Serve it on the device end of a [`stream_link`].
#[derive(Debug)]
pub struct NullPrinter {
    config: NullConfig,
    clock: SharedClock,
    lines_answered: usize,
}

impl NullPrinter {
    pub fn new(config: NullConfig, clock: SharedClock) -> Self {
        NullPrinter {
            config,
            clock,
            lines_answered: 0,
        }
    }

    /// Serves every connection the driver opens, until the transport is
    /// dropped.
    pub async fn serve(mut self, mut port: DevicePort) {
        while let Some(conn) = port.accept().await {
            self.serve_connection(conn).await;
        }
    }

    async fn serve_connection(&mut self, conn: DeviceConnection) {
        let DeviceConnection { stream, mut closed } = conn;
        let (r, mut w) = tokio::io::split(stream);
        let mut lines = BufReader::new(r).lines();
        // A new connection resets the device (like a USB reset of a Marlin
        // board), so an emergency stop lasts until the next connection.
        let mut halted = false;
        loop {
            let line = tokio::select! {
                biased;
                () = closed.wait() => return,
                l = lines.next_line() => match l {
                    Ok(Some(l)) => l,
                    _ => return,
                },
            };
            if halted || self.config.silent {
                continue;
            }
            let (cmd, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
            let reply = match cmd {
                "HELLO" => format!("ok FIRMWARE {FIRMWARE_NAME} {FIRMWARE_VERSION}"),
                "ESTOP" => {
                    halted = true;
                    continue;
                }
                "G" => {
                    if self
                        .config
                        .silent_after_lines
                        .is_some_and(|n| self.lines_answered >= n)
                    {
                        continue;
                    }
                    tokio::select! {
                        biased;
                        () = closed.wait() => return,
                        () = self.clock.sleep(self.config.line_time) => {}
                    }
                    self.lines_answered += 1;
                    "ok".to_owned()
                }
                "TEMP" | "HOME" | "MOVE" => "ok".to_owned(),
                "RAW" if self.config.supports_raw_gcode && !rest.is_empty() => "ok".to_owned(),
                _ => format!("err unknown command {cmd}"),
            };
            if w.write_all(format!("{reply}\n").as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

/// The conformance [`Simulator`] for `NullPrinter`.
#[derive(Clone, Debug, Default)]
pub struct NullSimulator {
    pub config: NullConfig,
}

impl Simulator for NullSimulator {
    fn create(&mut self) -> SimPrinter {
        let (driver, plug) = spawn_null_printer(self.config.clone());
        SimPrinter {
            driver: Box::new(driver),
            control: Box::new(plug),
        }
    }
}

/// Spawns a simulated `NullPrinter` and returns a driver wired to it, plus
/// the cable. Must be called inside a tokio runtime.
pub fn spawn_null_printer(
    config: NullConfig,
) -> (NullDriver, crate::transport::memory::PlugHandle) {
    let clock = TokioClock::shared();
    let (transport, port, plug) = stream_link();
    tokio::spawn(NullPrinter::new(config.clone(), clock.clone()).serve(port));
    (NullDriver::new(Box::new(transport), clock, config), plug)
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

const EVENT_CAPACITY: usize = 4096;

type LineReader = Lines<BufReader<ReadHalf<Box<dyn ByteStream>>>>;
type LineWriter = WriteHalf<Box<dyn ByteStream>>;

/// State and events shared between the driver and its connection task.
#[derive(Debug)]
struct Shared {
    state: Mutex<PrinterState>,
    events: broadcast::Sender<PrinterEvent>,
}

impl Shared {
    fn state(&self) -> PrinterState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_state(&self, s: PrinterState) {
        let mut cur = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if *cur != s {
            *cur = s.clone();
            drop(cur);
            self.emit(PrinterEvent::State(s));
        }
    }

    fn emit(&self, e: PrinterEvent) {
        // No subscribers is fine.
        let _ = self.events.send(e);
    }
}

type Reply = oneshot::Sender<Result<()>>;

#[derive(Debug)]
enum Cmd {
    Start(Vec<String>, Reply),
    Pause(Reply),
    Resume(Reply),
    Cancel(Reply),
    EmergencyStop(Reply),
    /// A manual line (`TEMP`, `HOME`, `MOVE`, `RAW`) that waits for `ok`.
    Manual {
        line: String,
        refuse_while_printing: Option<&'static str>,
        reply: Reply,
    },
    Shutdown(oneshot::Sender<()>),
}

struct Connection {
    cmds: mpsc::Sender<Cmd>,
    task: JoinHandle<()>,
}

/// The driver for `NullPrinter`.
pub struct NullDriver {
    transport: Box<dyn StreamTransport>,
    clock: SharedClock,
    config: NullConfig,
    shared: Arc<Shared>,
    caps: Option<Capabilities>,
    conn: Option<Connection>,
}

impl std::fmt::Debug for NullDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NullDriver")
            .field("state", &self.shared.state())
            .field("connected", &self.conn.is_some())
            .finish_non_exhaustive()
    }
}

impl NullDriver {
    pub fn new(
        transport: Box<dyn StreamTransport>,
        clock: SharedClock,
        config: NullConfig,
    ) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        NullDriver {
            transport,
            clock,
            config,
            shared: Arc::new(Shared {
                state: Mutex::new(PrinterState::Offline),
                events,
            }),
            caps: None,
            conn: None,
        }
    }

    fn capabilities(&self, firmware_name: &str, firmware_version: &str) -> Capabilities {
        Capabilities {
            firmware_name: firmware_name.to_owned(),
            firmware_version: firmware_version.to_owned(),
            build_volume: BuildVolume {
                x_mm: 220.0,
                y_mm: 220.0,
                z_mm: 250.0,
            },
            nozzle_count: 1,
            heaters: vec![
                HeaterInfo {
                    heater: Heater::Nozzle(0),
                    max_temp_c: 260.0,
                },
                HeaterInfo {
                    heater: Heater::Bed,
                    max_temp_c: 110.0,
                },
            ],
            sd_upload: false,
            auto_temp_report: false,
            filament_sensor: false,
            auto_bed_leveling: false,
            camera: CameraKind::None,
            material_slots: 0,
            supports_raw_gcode: self.config.supports_raw_gcode,
            detected: Default::default(),
        }
    }

    fn connected_caps(&self) -> Result<&Capabilities> {
        match (&self.conn, &self.caps) {
            (Some(_), Some(c)) => Ok(c),
            _ => Err(DriverError::NotConnected),
        }
    }

    async fn call(&self, make: impl FnOnce(Reply) -> Cmd) -> Result<()> {
        let conn = self.conn.as_ref().ok_or(DriverError::NotConnected)?;
        let (tx, rx) = oneshot::channel();
        conn.cmds
            .send(make(tx))
            .await
            .map_err(|_| DriverError::Disconnected)?;
        rx.await.map_err(|_| DriverError::Disconnected)?
    }

    async fn manual(
        &self,
        line: String,
        refuse_while_printing: Option<&'static str>,
    ) -> Result<()> {
        self.call(|reply| Cmd::Manual {
            line,
            refuse_while_printing,
            reply,
        })
        .await
    }

    async fn shut_down_connection(&mut self) {
        if let Some(conn) = self.conn.take() {
            let (tx, rx) = oneshot::channel();
            if conn.cmds.send(Cmd::Shutdown(tx)).await.is_ok() {
                let _ = rx.await;
            }
            let _ = conn.task.await;
        }
        let _ = self.transport.close().await;
    }

    async fn handshake(
        &self,
        stream: Box<dyn ByteStream>,
    ) -> Result<(Capabilities, LineReader, LineWriter)> {
        let (r, mut w) = tokio::io::split(stream);
        let mut lines = BufReader::new(r).lines();
        w.write_all(b"HELLO\n").await?;
        w.flush().await?;
        let reply = self
            .clock
            .timeout(self.config.reply_timeout, lines.next_line())
            .await
            .map_err(|_| DriverError::Timeout("no answer to HELLO".into()))??
            .ok_or(DriverError::Disconnected)?;
        let mut parts = reply.split_whitespace();
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some("ok"), Some("FIRMWARE"), Some(name), Some(version)) => {
                Ok((self.capabilities(name, version), lines, w))
            }
            _ => Err(DriverError::Protocol(format!(
                "unexpected HELLO reply: {reply}"
            ))),
        }
    }
}

#[async_trait]
impl PrinterDriver for NullDriver {
    async fn connect(&mut self) -> Result<Capabilities> {
        // A new connection starts clean: nothing from a previous one is
        // resumed or replayed.
        self.shut_down_connection().await;
        self.caps = None;
        self.shared.set_state(PrinterState::Offline);

        let conn = self.transport.open().await?;
        let disconnected = conn.disconnected.clone();
        let (caps, lines, writer) = match self.handshake(conn.stream).await {
            Ok(v) => v,
            Err(e) => {
                let _ = self.transport.close().await;
                return Err(e);
            }
        };
        let (cmds, cmd_rx) = mpsc::channel(16);
        let task = tokio::spawn(
            ConnectionTask {
                shared: self.shared.clone(),
                clock: self.clock.clone(),
                reply_timeout: self.config.reply_timeout,
                lines,
                writer,
                cmds: cmd_rx,
                disconnected,
                job: None,
                pending: VecDeque::new(),
                deadline: None,
                halted: false,
                job_seq: 0,
            }
            .run(),
        );
        self.conn = Some(Connection { cmds, task });
        self.caps = Some(caps.clone());
        self.shared.set_state(PrinterState::Idle);
        Ok(caps)
    }

    async fn disconnect(&mut self) -> Result<()> {
        self.shut_down_connection().await;
        self.caps = None;
        self.shared.set_state(PrinterState::Offline);
        Ok(())
    }

    fn events(&self) -> BoxStream<'static, PrinterEvent> {
        let rx = self.shared.events.subscribe();
        Box::pin(stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => return Some((ev, rx)),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        }))
    }

    async fn state(&self) -> Result<PrinterState> {
        Ok(self.shared.state())
    }

    async fn prepare_job(&mut self, job: &LocalJob) -> Result<PreparedJob> {
        self.connected_caps()?;
        let meta = std::fs::metadata(&job.path)?;
        Ok(PreparedJob {
            job_id: job.job_id.clone(),
            location: JobLocation::Local(job.path.clone()),
            size_bytes: meta.len(),
        })
    }

    async fn start_job(&mut self, job: &PreparedJob) -> Result<()> {
        self.connected_caps()?;
        let JobLocation::Local(path) = &job.location else {
            return Err(DriverError::InvalidArgument(
                "NullPrinter streams local files only".into(),
            ));
        };
        let text = std::fs::read_to_string(path)?;
        let lines: Vec<String> = text
            .lines()
            .map(|l| l.split(';').next().unwrap_or("").trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            return Err(DriverError::InvalidArgument("job has no G-code".into()));
        }
        self.call(|reply| Cmd::Start(lines, reply)).await
    }

    async fn pause(&mut self) -> Result<()> {
        self.call(Cmd::Pause).await
    }

    async fn resume(&mut self) -> Result<()> {
        self.call(Cmd::Resume).await
    }

    async fn cancel(&mut self) -> Result<()> {
        self.call(Cmd::Cancel).await
    }

    async fn emergency_stop(&mut self) -> Result<()> {
        self.call(Cmd::EmergencyStop).await
    }

    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()> {
        let caps = self.connected_caps()?;
        caps.check_temperature(heater, celsius)
            .map_err(DriverError::InvalidArgument)?;
        self.manual(format!("TEMP {heater} {celsius}"), None).await
    }

    async fn home(&mut self, axes: Axes) -> Result<()> {
        self.connected_caps()?;
        if axes.is_empty() {
            return Err(DriverError::InvalidArgument("no axes to home".into()));
        }
        let mut which = String::new();
        for (on, name) in [(axes.x, 'X'), (axes.y, 'Y'), (axes.z, 'Z')] {
            if on {
                which.push(name);
            }
        }
        self.manual(format!("HOME {which}"), Some("home")).await
    }

    async fn move_axes(&mut self, mv: RelativeMove) -> Result<()> {
        self.connected_caps()?;
        if !mv.is_valid() {
            return Err(DriverError::InvalidArgument(format!("invalid move {mv:?}")));
        }
        self.manual(
            format!(
                "MOVE {} {} {} {}",
                mv.x_mm, mv.y_mm, mv.z_mm, mv.feedrate_mm_min
            ),
            Some("move axes"),
        )
        .await
    }

    async fn send_gcode(&mut self, line: &str) -> Result<()> {
        let caps = self.connected_caps()?;
        if !caps.supports_raw_gcode {
            return Err(DriverError::Unsupported("raw G-code".into()));
        }
        if line.contains(['\n', '\r']) || line.trim().is_empty() {
            return Err(DriverError::InvalidArgument(
                "raw G-code must be exactly one line".into(),
            ));
        }
        self.manual(format!("RAW {}", line.trim()), None).await
    }

    async fn snapshot(&self) -> Result<Option<Jpeg>> {
        self.connected_caps()?;
        Ok(None)
    }
}

// ---------------------------------------------------------------------------
// Connection task: owns the stream while connected
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Job {
    /// Tells this job's replies from a cancelled job's late ones.
    seq: u64,
    lines: Vec<String>,
    next: usize,
    acked: usize,
    in_flight: bool,
    paused: bool,
    last_pct: Option<u32>,
}

#[derive(Debug)]
enum Pending {
    /// A line of job `seq`; that job may have been cancelled since.
    JobLine(u64),
    Manual(Reply),
}

struct ConnectionTask {
    shared: Arc<Shared>,
    clock: SharedClock,
    reply_timeout: Duration,
    lines: LineReader,
    writer: LineWriter,
    cmds: mpsc::Receiver<Cmd>,
    disconnected: DisconnectSignal,
    job: Option<Job>,
    pending: VecDeque<Pending>,
    /// When the oldest pending reply is overdue.
    deadline: Option<Instant>,
    /// After an emergency stop: nothing more is sent until reconnect.
    halted: bool,
    job_seq: u64,
}

/// Why the connection ended.
enum End {
    Shutdown(oneshot::Sender<()>),
    Lost(&'static str, String),
}

impl ConnectionTask {
    async fn run(mut self) {
        let end = self.serve().await;
        // Fail whatever still waits for a reply.
        let shutdown = matches!(end, End::Shutdown(_));
        let timeout = matches!(&end, End::Lost(code, _) if *code == error_code::TIMEOUT);
        let err = || {
            if shutdown {
                DriverError::NotConnected
            } else if timeout {
                DriverError::Timeout("printer stopped answering".into())
            } else {
                DriverError::Disconnected
            }
        };
        for p in self.pending.drain(..) {
            if let Pending::Manual(reply) = p {
                let _ = reply.send(Err(err()));
            }
        }
        // The job is dropped: it is never resumed or replayed.
        self.job = None;
        match end {
            End::Shutdown(done) => {
                let _ = done.send(());
            }
            End::Lost(code, message) => {
                self.shared.set_state(PrinterState::error(code, message));
            }
        }
    }

    async fn serve(&mut self) -> End {
        loop {
            if let Err(e) = self.feed().await {
                return e;
            }
            let overdue: BoxFuture<'static, ()> = match self.deadline {
                Some(d) => self.clock.sleep_until(d),
                None => Box::pin(std::future::pending()),
            };
            tokio::select! {
                biased;
                () = self.disconnected.wait() => {
                    return End::Lost(error_code::DISCONNECTED, "the printer was disconnected".into());
                }
                cmd = self.cmds.recv() => match cmd {
                    None => return End::Shutdown(oneshot::channel().0),
                    Some(Cmd::Shutdown(done)) => return End::Shutdown(done),
                    Some(cmd) => {
                        if let Err(e) = self.command(cmd).await {
                            return e;
                        }
                    }
                },
                line = self.lines.next_line() => match line {
                    Ok(Some(line)) => self.reply(line),
                    _ => return End::Lost(error_code::DISCONNECTED, "the printer closed the connection".into()),
                },
                () = overdue => {
                    return End::Lost(error_code::TIMEOUT, "the printer stopped answering".into());
                }
            }
        }
    }

    async fn write(&mut self, line: &str) -> Result<(), End> {
        let lost = |_| {
            End::Lost(
                error_code::DISCONNECTED,
                "write to the printer failed".into(),
            )
        };
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .map_err(lost)?;
        self.writer.flush().await.map_err(lost)
    }

    fn expect_reply(&mut self, p: Pending) {
        if self.pending.is_empty() {
            self.deadline = Some(self.clock.now() + self.reply_timeout);
        }
        self.pending.push_back(p);
    }

    /// Sends the next job line if the job is running and none is in flight.
    async fn feed(&mut self) -> Result<(), End> {
        let (seq, line) = match &mut self.job {
            Some(job) if !job.paused && !job.in_flight && job.next < job.lines.len() => {
                job.in_flight = true;
                job.next += 1;
                (job.seq, format!("G {}", job.lines[job.next - 1]))
            }
            _ => return Ok(()),
        };
        self.expect_reply(Pending::JobLine(seq));
        self.write(&line).await
    }

    async fn command(&mut self, cmd: Cmd) -> Result<(), End> {
        let state = self.shared.state();
        let wrong = |action: &'static str| DriverError::WrongState {
            action,
            state: state.clone(),
        };
        match cmd {
            Cmd::Shutdown(_) => unreachable!("handled by serve"),
            Cmd::EmergencyStop(reply) => {
                // Ahead of everything: written at once, whatever is queued.
                let sent = self.write("ESTOP").await;
                self.halted = true;
                self.job = None;
                self.deadline = None;
                for p in self.pending.drain(..) {
                    if let Pending::Manual(r) = p {
                        let _ = r.send(Err(DriverError::Printer {
                            code: error_code::EMERGENCY_STOP.into(),
                            message: "emergency stop".into(),
                        }));
                    }
                }
                self.shared.set_state(PrinterState::error(
                    error_code::EMERGENCY_STOP,
                    "emergency stop: reconnect the printer to use it again",
                ));
                let _ = reply.send(match &sent {
                    Ok(()) => Ok(()),
                    Err(_) => Err(DriverError::Disconnected),
                });
                sent?;
            }
            _ if self.halted => {
                let reply = match cmd {
                    Cmd::Start(_, r)
                    | Cmd::Pause(r)
                    | Cmd::Resume(r)
                    | Cmd::Cancel(r)
                    | Cmd::EmergencyStop(r)
                    | Cmd::Manual { reply: r, .. } => r,
                    Cmd::Shutdown(_) => unreachable!("handled by serve"),
                };
                let _ = reply.send(Err(wrong("run commands after an emergency stop")));
            }
            Cmd::Start(lines, reply) => {
                if state != PrinterState::Idle || self.job.is_some() {
                    let _ = reply.send(Err(wrong("start a job")));
                    return Ok(());
                }
                self.job_seq += 1;
                self.job = Some(Job {
                    seq: self.job_seq,
                    lines,
                    next: 0,
                    acked: 0,
                    in_flight: false,
                    paused: false,
                    last_pct: None,
                });
                self.shared.set_state(PrinterState::Printing);
                self.progress();
                let _ = reply.send(Ok(()));
            }
            Cmd::Pause(reply) => match &mut self.job {
                Some(job) if state == PrinterState::Printing => {
                    job.paused = true;
                    self.shared.set_state(PrinterState::Paused);
                    let _ = reply.send(Ok(()));
                }
                _ => {
                    let _ = reply.send(Err(wrong("pause")));
                }
            },
            Cmd::Resume(reply) => match &mut self.job {
                Some(job) if state == PrinterState::Paused => {
                    job.paused = false;
                    self.shared.set_state(PrinterState::Printing);
                    let _ = reply.send(Ok(()));
                }
                _ => {
                    let _ = reply.send(Err(wrong("resume")));
                }
            },
            Cmd::Cancel(reply) => {
                if self.job.take().is_some() {
                    // An in-flight line's `ok` is still expected; it is
                    // matched and ignored.
                    self.shared.set_state(PrinterState::Idle);
                    let _ = reply.send(Ok(()));
                } else {
                    let _ = reply.send(Err(wrong("cancel")));
                }
            }
            Cmd::Manual {
                line,
                refuse_while_printing,
                reply,
            } => {
                if let Some(action) = refuse_while_printing
                    && matches!(state, PrinterState::Printing | PrinterState::Finishing)
                {
                    let _ = reply.send(Err(wrong(action)));
                    return Ok(());
                }
                self.expect_reply(Pending::Manual(reply));
                self.write(&line).await?;
            }
        }
        Ok(())
    }

    /// Handles one line from the device.
    fn reply(&mut self, line: String) {
        let outcome = if line == "ok" {
            Ok(())
        } else if let Some(msg) = line.strip_prefix("err ") {
            Err(msg.to_owned())
        } else {
            self.shared.emit(PrinterEvent::Log { line });
            return;
        };
        if self.halted {
            return;
        }
        let Some(p) = self.pending.pop_front() else {
            self.shared.emit(PrinterEvent::Log { line });
            return;
        };
        self.deadline = if self.pending.is_empty() {
            None
        } else {
            Some(self.clock.now() + self.reply_timeout)
        };
        match p {
            Pending::Manual(reply) => {
                let _ = reply.send(outcome.map_err(|message| DriverError::Printer {
                    code: "rejected".into(),
                    message,
                }));
            }
            Pending::JobLine(seq) => {
                // A cancelled job's late reply is matched and ignored.
                let Some(job) = self.job.as_mut().filter(|j| j.seq == seq) else {
                    return;
                };
                job.in_flight = false;
                match outcome {
                    Ok(()) => {
                        job.acked += 1;
                        self.progress();
                        self.finish_if_done();
                    }
                    Err(reason) => {
                        self.job = None;
                        self.shared.emit(PrinterEvent::JobFailed { reason });
                        self.shared.set_state(PrinterState::Idle);
                    }
                }
            }
        }
    }

    /// Emits progress when the whole percentage changes.
    fn progress(&mut self) {
        let Some(job) = &mut self.job else { return };
        let pct = job.acked as f32 * 100.0 / job.lines.len() as f32;
        let whole = pct.floor() as u32;
        if job.last_pct != Some(whole) {
            job.last_pct = Some(whole);
            self.shared.emit(PrinterEvent::Telemetry {
                temps: Vec::new(),
                progress_pct: Some(pct),
                layer: None,
                eta_s: None,
            });
        }
    }

    fn finish_if_done(&mut self) {
        if self.job.as_ref().is_some_and(|j| j.acked == j.lines.len()) {
            self.job = None;
            self.shared.set_state(PrinterState::Finishing);
            self.shared.emit(PrinterEvent::JobFinished);
            self.shared.set_state(PrinterState::Idle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance;
    use futures::StreamExt;

    #[tokio::test(start_paused = true)]
    async fn null_printer_passes_conformance() {
        let report = conformance::run(NullSimulator::default())
            .await
            .unwrap_or_else(|f| panic!("{f}"));
        assert_eq!(report.passed, conformance::SCENARIOS);
    }

    #[tokio::test(start_paused = true)]
    async fn null_printer_with_raw_gcode_passes_conformance() {
        let sim = NullSimulator {
            config: NullConfig {
                supports_raw_gcode: true,
                ..NullConfig::default()
            },
        };
        conformance::run(sim)
            .await
            .unwrap_or_else(|f| panic!("{f}"));
    }

    #[tokio::test(start_paused = true)]
    async fn injected_clock_connect_timeout_with_paused_time() {
        let timeout = Duration::from_secs(10);
        let (mut driver, _plug) = spawn_null_printer(NullConfig {
            silent: true,
            reply_timeout: timeout,
            ..NullConfig::default()
        });
        let start = Instant::now();
        let err = driver.connect().await.unwrap_err();
        assert!(matches!(err, DriverError::Timeout(_)), "{err}");
        // Exactly the configured timeout on the paused clock, no real wait.
        assert_eq!(Instant::now() - start, timeout);
        assert_eq!(driver.state().await.unwrap(), PrinterState::Offline);
    }

    #[tokio::test(start_paused = true)]
    async fn injected_clock_silent_printer_mid_job_is_timeout_error() {
        let config = NullConfig {
            silent_after_lines: Some(5),
            reply_timeout: Duration::from_secs(30),
            ..NullConfig::default()
        };
        let line_time = config.line_time;
        let (mut driver, _plug) = spawn_null_printer(config);
        let mut events = driver.events();
        driver.connect().await.unwrap();
        let file =
            std::env::temp_dir().join(format!("refab-null-timeout-{}.gcode", std::process::id()));
        std::fs::write(&file, "G1 X1\n".repeat(20)).unwrap();
        let job = LocalJob {
            job_id: "j1".into(),
            name: "j1.gcode".into(),
            path: file.clone(),
        };
        let prepared = driver.prepare_job(&job).await.unwrap();
        let start = Instant::now();
        driver.start_job(&prepared).await.unwrap();
        let state = loop {
            match events.next().await.unwrap() {
                PrinterEvent::State(s @ PrinterState::Error { .. }) => break s,
                _ => continue,
            }
        };
        let _ = std::fs::remove_file(&file);
        assert_eq!(
            state,
            PrinterState::error(error_code::TIMEOUT, "the printer stopped answering")
        );
        // Five lines answered, then exactly one reply timeout.
        assert_eq!(
            Instant::now() - start,
            line_time * 5 + Duration::from_secs(30)
        );
        assert!(driver.pause().await.is_err());
    }

    /// A driver whose emergency stop does nothing: the suite must catch it
    /// and name the scenario and step.
    struct NoEstop(NullDriver);

    #[async_trait]
    impl PrinterDriver for NoEstop {
        async fn connect(&mut self) -> Result<Capabilities> {
            self.0.connect().await
        }
        async fn disconnect(&mut self) -> Result<()> {
            self.0.disconnect().await
        }
        fn events(&self) -> BoxStream<'static, PrinterEvent> {
            self.0.events()
        }
        async fn state(&self) -> Result<PrinterState> {
            self.0.state().await
        }
        async fn prepare_job(&mut self, job: &LocalJob) -> Result<PreparedJob> {
            self.0.prepare_job(job).await
        }
        async fn start_job(&mut self, job: &PreparedJob) -> Result<()> {
            self.0.start_job(job).await
        }
        async fn pause(&mut self) -> Result<()> {
            self.0.pause().await
        }
        async fn resume(&mut self) -> Result<()> {
            self.0.resume().await
        }
        async fn cancel(&mut self) -> Result<()> {
            self.0.cancel().await
        }
        async fn emergency_stop(&mut self) -> Result<()> {
            if self.0.conn.is_none() {
                return Err(DriverError::NotConnected);
            }
            Ok(())
        }
        async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()> {
            self.0.set_temperature(heater, celsius).await
        }
        async fn home(&mut self, axes: Axes) -> Result<()> {
            self.0.home(axes).await
        }
        async fn move_axes(&mut self, mv: RelativeMove) -> Result<()> {
            self.0.move_axes(mv).await
        }
        async fn send_gcode(&mut self, line: &str) -> Result<()> {
            self.0.send_gcode(line).await
        }
        async fn query(
            &mut self,
            query: crate::PrinterQuery,
            allow: &(dyn Fn(&str) -> bool + Send + Sync),
        ) -> Result<crate::QueryAnswer> {
            self.0.query(query, allow).await
        }
        async fn snapshot(&self) -> Result<Option<Jpeg>> {
            self.0.snapshot().await
        }
    }

    struct BrokenSimulator;

    impl Simulator for BrokenSimulator {
        fn create(&mut self) -> SimPrinter {
            let (driver, plug) = spawn_null_printer(NullConfig::default());
            SimPrinter {
                driver: Box::new(NoEstop(driver)),
                control: Box::new(plug),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn conformance_reports_failing_scenario_and_step() {
        let failure = conformance::run(BrokenSimulator).await.unwrap_err();
        assert_eq!(failure.scenario, "emergency_stop");
        assert_eq!(failure.step, "emergency_stop stops the printer");
        let shown = failure.to_string();
        assert!(shown.contains("`emergency_stop`"), "{shown}");
        assert!(shown.contains("expected Error or Offline"), "{shown}");
    }

    #[tokio::test]
    async fn unknown_scenario_is_reported() {
        let err = conformance::run_scenario(&mut NullSimulator::default(), "nope")
            .await
            .unwrap_err();
        assert_eq!(err.scenario, "unknown");
    }
}
