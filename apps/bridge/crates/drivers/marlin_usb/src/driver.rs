//! `MarlinDriver`: the `PrinterDriver` for Marlin over USB serial
//! (architecture part `marlin-impl`).
//!
//! `connect` opens the transport and does the handshake: `M110` (repeated
//! while the board is still resetting), a quiet period, `M115` for the
//! capabilities and, where the firmware has it, `M155` for automatic
//! temperature reports. A connection task then owns the stream (see
//! `conn.rs`); the driver's methods check their arguments and hand it
//! commands.

use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::{self, BoxStream};
use refab_driver::{
    Axes, Capabilities, DisconnectSignal, DriverError, Heater, JobLocation, Jpeg, LocalJob,
    PreparedJob, PrinterDriver, PrinterEvent, PrinterState, RelativeMove, Result, SharedClock,
    StreamTransport, error_code,
};
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::caps::M115Report;
use crate::config::MarlinConfig;
use crate::conn::{Cmd, Conn, Reader, Reply, Shared, Writer};
use crate::detect::{self, M420Report, M503Report};
use crate::flow::{Flow, Framed};
use crate::framing::{check_line, command_word, strip_comment};
use crate::job::{JobFile, scan};
use crate::lines::LineReader;
use crate::response::{Incoming, PrinterErrorKind, classify};
use crate::temps::{Temps, parse_report};

const EVENT_CAPACITY: usize = 4096;

struct Connection {
    cmds: mpsc::Sender<Cmd>,
    estop: mpsc::Sender<Reply>,
    task: JoinHandle<()>,
}

/// The Marlin USB driver.
pub struct MarlinDriver {
    transport: Box<dyn StreamTransport>,
    clock: SharedClock,
    config: MarlinConfig,
    shared: Arc<Shared>,
    caps: Option<Capabilities>,
    report: Option<M115Report>,
    conn: Option<Connection>,
}

impl std::fmt::Debug for MarlinDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarlinDriver")
            .field("state", &self.shared.state())
            .field("connected", &self.conn.is_some())
            .finish_non_exhaustive()
    }
}

impl MarlinDriver {
    /// A driver on `transport` (the serial port in production, an in-memory
    /// link to the fake device in tests), with time from `clock`.
    pub fn new(
        transport: Box<dyn StreamTransport>,
        clock: SharedClock,
        config: MarlinConfig,
    ) -> Self {
        MarlinDriver {
            transport,
            clock,
            config,
            shared: Arc::new(Shared::new(EVENT_CAPACITY)),
            caps: None,
            report: None,
            conn: None,
        }
    }

    /// What the firmware reported to `M115` on the last `connect`.
    pub fn firmware_report(&self) -> Option<&M115Report> {
        self.report.as_ref()
    }

    pub fn config(&self) -> &MarlinConfig {
        &self.config
    }

    /// Capabilities while the connection is up.
    fn live(&self) -> Result<&Capabilities> {
        match (&self.conn, &self.caps) {
            (Some(c), Some(caps)) if !c.task.is_finished() => Ok(caps),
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
        lines: Vec<String>,
        refuse_while_printing: Option<&'static str>,
        restore_positioning: bool,
    ) -> Result<()> {
        self.call(|reply| Cmd::Manual {
            lines,
            refuse_while_printing,
            restore_positioning,
            reply,
        })
        .await
    }

    /// Sends one read-only query (one of [`detect::QUERIES`]) and returns
    /// the lines the printer answered before its `ok`.
    pub(crate) async fn query(&self, line: &str) -> Result<Vec<String>> {
        let conn = self.conn.as_ref().ok_or(DriverError::NotConnected)?;
        let (tx, rx) = oneshot::channel();
        conn.cmds
            .send(Cmd::Query {
                line: line.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DriverError::Disconnected)?;
        rx.await.map_err(|_| DriverError::Disconnected)?
    }

    /// [`Self::query`] if the gate let it through (`allowed`); `Ok(None)` if
    /// it did not.
    /// A query the printer could not answer in a usable way (`Unsupported`,
    /// a refusal of its own) is `Ok(None)` too; a lost connection or a
    /// change of state ends detection.
    async fn ask(&self, line: &'static str, allowed: bool) -> Result<Option<Vec<String>>> {
        if !allowed {
            self.shared.log(format!(
                "detection: {line} not allowed by the gate; skipped"
            ));
            return Ok(None);
        }
        match self.query(line).await {
            Ok(lines) => Ok(Some(lines)),
            Err(e @ (DriverError::InvalidArgument(_) | DriverError::Unsupported(_))) => {
                self.shared.log(format!("detection: {line}: {e}"));
                Ok(None)
            }
            Err(e) => Err(e),
        }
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
}

// ---------------------------------------------------------------------------
// Handshake
// ---------------------------------------------------------------------------

/// The words for a port that opened but never answered `M110`: the likely
/// cause (a halted board, which only a reset brings back) and what to do.
pub(crate) fn silent_port(waited: std::time::Duration) -> String {
    format!(
        "its USB port opened, but nothing answered for {} s. If the printer's screen says it halted, press its reset button, or switch it off and unplug its USB cable for 10 seconds, then reconnect",
        waited.as_secs()
    )
}

/// Why a wait in the handshake ended without an `ok`.
enum Wait {
    Elapsed,
    Failed(DriverError),
}

struct Handshake<'a> {
    clock: &'a SharedClock,
    config: &'a MarlinConfig,
    shared: &'a Shared,
    reader: &'a mut Reader,
    writer: &'a mut Writer,
    disconnected: &'a mut DisconnectSignal,
    flow: &'a mut Flow,
    temps: &'a mut Temps,
}

impl Handshake<'_> {
    async fn run(&mut self) -> Result<M115Report> {
        let give_up = self.clock.now() + self.config.connect_timeout;
        // 1. Reset the line number. Opening the port usually resets the
        //    board, which ignores input while it boots: repeat until it
        //    answers. Not every board resets (an Ender-3 V2 Neo does not):
        //    one halted by `kill()` stays silent until a person resets it,
        //    so the timeout says how.
        loop {
            let reset = self.flow.reset();
            self.write(&reset.text).await?;
            let wait = (self.clock.now() + self.config.hello_interval).min(give_up);
            match self.exchange(&reset, wait, true).await {
                Ok(_) => break,
                Err(Wait::Elapsed) if self.clock.now() < give_up => continue,
                Err(Wait::Elapsed) => {
                    return Err(DriverError::Timeout(silent_port(
                        self.config.connect_timeout,
                    )));
                }
                Err(Wait::Failed(e)) => return Err(e),
            }
        }
        // 2. Let boot messages and answers to repeated M110s drain.
        self.settle(give_up).await?;
        // 3. Capabilities.
        let m115 = self.flow.frame("M115");
        self.write(&m115.text).await?;
        let deadline = self.clock.now() + self.config.reply_timeout;
        let lines = self
            .exchange(&m115, deadline, false)
            .await
            .map_err(|w| match w {
                Wait::Elapsed => DriverError::Timeout("no answer to M115".into()),
                Wait::Failed(e) => e,
            })?;
        let report = M115Report::parse(lines.iter().map(String::as_str)).ok_or_else(|| {
            DriverError::Protocol(
                "the M115 reply has no FIRMWARE_NAME: not a Marlin printer?".into(),
            )
        })?;
        // 4. Automatic temperature reports, where the firmware has them.
        if report.auto_temp_report() {
            let m155 = self
                .flow
                .frame(&format!("M155 S{}", self.config.temp_report_secs()));
            self.write(&m155.text).await?;
            let deadline = self.clock.now() + self.config.reply_timeout;
            self.exchange(&m155, deadline, true)
                .await
                .map_err(|w| match w {
                    Wait::Elapsed => DriverError::Timeout("no answer to M155".into()),
                    Wait::Failed(e) => e,
                })?;
        }
        if !report.emergency_parser() {
            self.shared.log(
                "firmware has no emergency parser (Cap:EMERGENCY_PARSER): M112 waits for room in the printer's command buffer",
            );
        }
        Ok(report)
    }

    async fn write(&mut self, line: &str) -> Result<()> {
        let out = format!("{line}\n");
        self.writer
            .write_all(out.as_bytes())
            .await
            .map_err(|_| DriverError::Disconnected)?;
        self.writer
            .flush()
            .await
            .map_err(|_| DriverError::Disconnected)
    }

    async fn next_line(&mut self, deadline: Instant) -> std::result::Result<String, Wait> {
        let sleep = self.clock.sleep_until(deadline);
        tokio::select! {
            biased;
            () = self.disconnected.wait() => Err(Wait::Failed(DriverError::Disconnected)),
            line = self.reader.next_line() => match line {
                Ok(Some(l)) => Ok(l),
                _ => Err(Wait::Failed(DriverError::Disconnected)),
            },
            () = sleep => Err(Wait::Elapsed),
        }
    }

    /// Waits for the `ok` to `sent`, collecting the lines before it.
    async fn exchange(
        &mut self,
        sent: &Framed,
        first_deadline: Instant,
        log: bool,
    ) -> std::result::Result<Vec<String>, Wait> {
        let mut deadline = first_deadline;
        let mut swallow = 0u32;
        let mut got = Vec::new();
        loop {
            let line = self.next_line(deadline).await?;
            match classify(&line) {
                Incoming::Ok(rest) => {
                    if let Some(r) = parse_report(&rest) {
                        self.temps.update(&r);
                    }
                    if swallow > 0 {
                        swallow -= 1;
                        continue;
                    }
                    return Ok(got);
                }
                Incoming::Resend(n) if n == sent.number => {
                    self.write(&sent.text).await.map_err(Wait::Failed)?;
                    if self.config.ok_after_resend {
                        swallow += 1;
                    }
                    deadline = deadline.max(self.clock.now() + self.config.reply_timeout);
                }
                Incoming::Resend(n) => {
                    return Err(Wait::Failed(DriverError::Protocol(format!(
                        "the printer asked to resend line {n} during the handshake"
                    ))));
                }
                Incoming::Busy(_) => {
                    deadline = deadline.max(self.clock.now() + self.config.reply_timeout);
                }
                Incoming::Error(PrinterErrorKind::Halted, text) => {
                    return Err(Wait::Failed(DriverError::Printer {
                        code: error_code::FIRMWARE.into(),
                        message: format!(
                            "the printer is halted ({text}); reset or power-cycle it, then connect again"
                        ),
                    }));
                }
                Incoming::Temperatures(r) => self.temps.update(&r),
                _ => {
                    if log {
                        self.shared.log(line.trim());
                    }
                    got.push(line);
                }
            }
        }
    }

    /// Reads until the line has been quiet for `settle`.
    async fn settle(&mut self, give_up: Instant) -> Result<()> {
        loop {
            let quiet_until = (self.clock.now() + self.config.settle).min(give_up);
            match self.next_line(quiet_until).await {
                Err(Wait::Elapsed) => return Ok(()),
                Err(Wait::Failed(e)) => return Err(e),
                Ok(line) => match classify(&line) {
                    Incoming::Ok(_) | Incoming::Busy(_) | Incoming::Temperatures(_) => {}
                    Incoming::Error(PrinterErrorKind::Halted, text) => {
                        return Err(DriverError::Printer {
                            code: error_code::FIRMWARE.into(),
                            message: format!("the printer is halted ({text})"),
                        });
                    }
                    _ => self.shared.log(line.trim()),
                },
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The trait
// ---------------------------------------------------------------------------

fn fmt_num(v: f32) -> String {
    // Up to 3 decimals, no trailing zeros: 200 → "200", 1.5 → "1.5".
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_owned() }
}

#[async_trait]
impl PrinterDriver for MarlinDriver {
    async fn connect(&mut self) -> Result<Capabilities> {
        // A new connection starts clean: nothing from a previous one is
        // resumed or replayed.
        self.shut_down_connection().await;
        self.caps = None;
        self.report = None;
        self.shared.set_state(PrinterState::Offline);

        let conn = self.transport.open().await?;
        let mut disconnected = conn.disconnected.clone();
        let (r, w) = tokio::io::split(conn.stream);
        let mut reader = LineReader::new(r);
        let mut writer = w;
        let mut flow = Flow::new(self.config.resend_window);
        let mut temps = Temps::default();
        let outcome = Handshake {
            clock: &self.clock,
            config: &self.config,
            shared: &self.shared,
            reader: &mut reader,
            writer: &mut writer,
            disconnected: &mut disconnected,
            flow: &mut flow,
            temps: &mut temps,
        }
        .run()
        .await;
        let report = match outcome {
            Ok(r) => r,
            Err(e) => {
                let _ = self.transport.close().await;
                return Err(e);
            }
        };
        let caps = report.capabilities(&self.config);

        let (cmds, cmd_rx) = mpsc::channel(32);
        let (estop, estop_rx) = mpsc::channel(4);
        self.shared.set_state(PrinterState::Idle);
        let task = tokio::spawn(
            Conn {
                shared: self.shared.clone(),
                clock: self.clock.clone(),
                config: self.config.clone(),
                caps: caps.clone(),
                reader,
                writer,
                cmds: cmd_rx,
                estop: estop_rx,
                disconnected,
                flow,
                temps,
            }
            .run(),
        );
        self.conn = Some(Connection { cmds, estop, task });
        self.caps = Some(caps.clone());
        self.report = Some(report);
        Ok(caps)
    }

    async fn detect(
        &mut self,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<Capabilities> {
        let mut caps = self.live()?.clone();
        let state = self.shared.state();
        if state != PrinterState::Idle {
            return Err(DriverError::WrongState {
                action: "read the printer's settings",
                state,
            });
        }
        // M115 again: what the firmware says now about itself.
        let mut m115 = self.report.clone().unwrap_or_default();
        if let Some(lines) = self.ask(detect::M115, allow(detect::M115)).await?
            && let Some(r) = M115Report::parse(lines.iter().map(String::as_str))
        {
            m115 = r;
        }
        let m503 = self
            .ask(detect::M503, allow(detect::M503))
            .await?
            .map(|lines| M503Report::parse(lines.iter().map(String::as_str)));
        // `M420 V` only where the settings show levelling (elsewhere it is an
        // unknown command).
        let m420 = match &m503 {
            Some(s) if s.leveling.is_some() => self
                .ask(detect::M420_V, allow(detect::M420_V))
                .await?
                .map(|lines| M420Report::parse(lines.iter().map(String::as_str))),
            _ => None,
        };
        caps.detected = detect::profile(&m115, m503.as_ref(), m420.as_ref());
        self.caps = Some(caps.clone());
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
        let caps = self.live()?;
        let scanned = scan(&job.path, caps).map_err(DriverError::InvalidArgument)?;
        Ok(PreparedJob {
            job_id: job.job_id.clone(),
            location: JobLocation::Local(job.path.clone()),
            size_bytes: scanned.size_bytes,
        })
    }

    async fn start_job(&mut self, job: &PreparedJob) -> Result<()> {
        self.live()?;
        let JobLocation::Local(path) = &job.location else {
            return Err(DriverError::InvalidArgument(
                "a USB printer streams a file from the local cache".into(),
            ));
        };
        let file = JobFile::open(path)?;
        if file.size() == 0 {
            return Err(DriverError::InvalidArgument("the job file is empty".into()));
        }
        self.call(|reply| Cmd::Start(Box::new(file), reply)).await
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
        let conn = self.conn.as_ref().ok_or(DriverError::NotConnected)?;
        let (tx, rx) = oneshot::channel();
        conn.estop
            .send(tx)
            .await
            .map_err(|_| DriverError::Disconnected)?;
        rx.await.map_err(|_| DriverError::Disconnected)?
    }

    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()> {
        let caps = self.live()?;
        caps.check_temperature(heater, celsius)
            .map_err(DriverError::InvalidArgument)?;
        let c = fmt_num(celsius);
        let line = match heater {
            Heater::Nozzle(n) => format!("M104 T{n} S{c}"),
            Heater::Bed => format!("M140 S{c}"),
            Heater::Chamber => format!("M141 S{c}"),
        };
        self.manual(vec![line], None, false).await
    }

    async fn home(&mut self, axes: Axes) -> Result<()> {
        self.live()?;
        if axes.is_empty() {
            return Err(DriverError::InvalidArgument("no axes to home".into()));
        }
        let mut line = String::from("G28");
        for (on, name) in [(axes.x, " X"), (axes.y, " Y"), (axes.z, " Z")] {
            if on {
                line.push_str(name);
            }
        }
        self.manual(vec![line], Some("home"), false).await
    }

    async fn move_axes(&mut self, mv: RelativeMove) -> Result<()> {
        self.live()?;
        if !mv.is_valid() {
            return Err(DriverError::InvalidArgument(format!("invalid move {mv:?}")));
        }
        let mut g1 = String::from("G1");
        for (letter, v) in [('X', mv.x_mm), ('Y', mv.y_mm), ('Z', mv.z_mm)] {
            if v != 0.0 {
                g1.push_str(&format!(" {letter}{}", fmt_num(v)));
            }
        }
        if g1 == "G1" {
            // Nothing to move; still checked against the state.
            return self.manual(vec![], Some("move axes"), false).await;
        }
        g1.push_str(&format!(" F{}", fmt_num(mv.feedrate_mm_min)));
        // Relative jog, then the positioning modes are put back as they were
        // (the job's, when paused mid-print).
        self.manual(vec!["G91".into(), g1], Some("move axes"), true)
            .await
    }

    async fn send_gcode(&mut self, line: &str) -> Result<()> {
        let caps = self.live()?;
        if !caps.supports_raw_gcode {
            return Err(DriverError::Unsupported("raw G-code".into()));
        }
        if line.contains(['\n', '\r']) {
            return Err(DriverError::InvalidArgument(
                "raw G-code must be exactly one line".into(),
            ));
        }
        let Some(code) = strip_comment(line) else {
            return Err(DriverError::InvalidArgument("no G-code on the line".into()));
        };
        check_line(code).map_err(|p| DriverError::InvalidArgument(p.to_string()))?;
        match command_word(code).as_deref() {
            Some("M110") => {
                return Err(DriverError::InvalidArgument(
                    "line numbers are managed by the driver (M110)".into(),
                ));
            }
            Some("M112") => {
                return Err(DriverError::InvalidArgument(
                    "use emergency stop, not raw M112".into(),
                ));
            }
            _ => {}
        }
        self.manual(vec![code.to_owned()], None, false).await
    }

    async fn snapshot(&self) -> Result<Option<Jpeg>> {
        self.live()?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_formatted_for_gcode() {
        assert_eq!(fmt_num(200.0), "200");
        assert_eq!(fmt_num(1.5), "1.5");
        assert_eq!(fmt_num(-0.25), "-0.25");
        assert_eq!(fmt_num(0.0), "0");
        assert_eq!(fmt_num(-0.0001), "0");
        assert_eq!(fmt_num(600.0), "600");
    }
}
