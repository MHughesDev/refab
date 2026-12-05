//! The server supervisor (ADR-0028, `supervision-channel.md`).
//!
//! The tray starts `refab-api serve --supervised` as its child process, reads
//! `ready` from the child's standard output, hands the tray credential to
//! its HTTP client in memory only, and checks `/healthz` with it. The
//! server's logs (standard error) go to the tray's log. When the server
//! crashes, stops answering or exits, the supervisor starts it again with
//! backoff and says so in its status. On quit it sends `shutdown`.
//!
//! **Never mid-print.** The server applies its database migrations when it
//! starts. A restart after a crash runs the same binary with the same
//! settings, so it finds nothing to migrate. Every *planned* change (a new
//! server binary from an update, turning phone access on or off) needs a
//! restart, and the supervisor makes it only when no printer is printing
//! ([`BusyProbe`], the bridge core's state): until then the change waits,
//! and a crash restart meanwhile still uses the old binary and settings. So
//! migrations run at start-up and never mid-print.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use refab_bridge_core::link::Backoff;
use refab_bridge_core::protocol::{PairingCode, Timestamp};
use serde::Serialize;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until, timeout};

use crate::channel::{self, ChannelError, MAX_LINE, Notification, Ready, ServerLine};
use crate::http::TrayClient;

/// Whether any printer is printing (or has a job, or is preparing or
/// finishing). The host answers from the bridge core's snapshot.
pub trait BusyProbe: Send + Sync + 'static {
    /// `true` while a restart would land mid-print.
    fn printing(&self) -> bool;
}

impl<F: Fn() -> bool + Send + Sync + 'static> BusyProbe for F {
    fn printing(&self) -> bool {
        self()
    }
}

/// How the server is started.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// The `refab-api` binary (the sidecar next to the tray's executable).
    pub program: PathBuf,
    /// Its arguments: `serve --supervised`.
    pub args: Vec<String>,
    /// `REFAB_DATA_DIR`.
    pub data_dir: PathBuf,
    /// `REFAB_LISTEN_ADDR`: always a loopback address.
    pub listen_addr: SocketAddr,
    /// `REFAB_LAN_ADDR`: the phones' listener, once a person turned it on.
    pub lan_addr: Option<SocketAddr>,
    /// `RUST_LOG`.
    pub log_filter: String,
}

impl ServerConfig {
    /// `program serve --supervised` on 127.0.0.1:47100, no phone access.
    pub fn new(program: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        ServerConfig {
            program: program.into(),
            args: vec!["serve".into(), "--supervised".into()],
            data_dir: data_dir.into(),
            listen_addr: SocketAddr::from(([127, 0, 0, 1], 47100)),
            lan_addr: None,
            log_filter: refab_bridge_core::logging::filter_directives(tracing::Level::INFO),
        }
    }
}

/// The supervisor's timings.
#[derive(Clone, Debug)]
pub struct Timing {
    /// How long the server may take to send `ready`.
    pub ready_timeout: Duration,
    /// How often `/healthz` is checked.
    pub health_interval: Duration,
    /// How long one check may take.
    pub health_timeout: Duration,
    /// Failed checks in a row before the server is restarted.
    pub health_failures: u32,
    /// The first wait before a restart.
    pub backoff_min: Duration,
    /// The longest wait before a restart.
    pub backoff_max: Duration,
    /// Running this long resets the backoff.
    pub stable_after: Duration,
    /// How long the server may take to stop after `shutdown`.
    pub stop_grace: Duration,
    /// How often a waiting change looks at the printers again.
    pub busy_poll: Duration,
    /// How long a bridge pairing code request may take.
    pub request_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            ready_timeout: Duration::from_secs(60),
            health_interval: Duration::from_secs(10),
            health_timeout: Duration::from_secs(5),
            health_failures: 3,
            backoff_min: Duration::from_millis(500),
            backoff_max: Duration::from_secs(30),
            stable_after: Duration::from_secs(60),
            stop_grace: Duration::from_secs(10),
            busy_poll: Duration::from_secs(2),
            request_timeout: Duration::from_secs(10),
        }
    }
}

/// A change that needs the server restarted. Applied only when no printer
/// is printing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Turn the phones' listener on (at this address) or off.
    PhoneAccess(Option<SocketAddr>),
    /// Run another server binary from now on (an update). It migrates the
    /// database when it starts.
    ServerBinary(PathBuf),
    /// Move the restore the server staged into place (`jobs-api.md`, "Back-up
    /// and restore"; [`crate::data::apply_staged_restore`]) while the server
    /// is stopped.
    ApplyRestore,
    /// Restart the server (Settings › Diagnostics), changing nothing.
    Restart,
}

impl Change {
    fn describe(&self) -> &'static str {
        match self {
            Change::PhoneAccess(Some(_)) => "turning phone access on",
            Change::PhoneAccess(None) => "turning phone access off",
            Change::ServerBinary(_) => "updating the server",
            Change::ApplyRestore => "restoring a back-up",
            Change::Restart => "restarting the server",
        }
    }

    fn apply(self, config: &mut ServerConfig) {
        match self {
            Change::PhoneAccess(addr) => config.lan_addr = addr,
            Change::ServerBinary(program) => config.program = program,
            Change::ApplyRestore => {
                let stamp = crate::data::stamp_now();
                match crate::data::apply_staged_restore(&config.data_dir, &stamp) {
                    Ok(Some(_)) => {
                        tracing::info!("a back-up was restored; the old data was kept aside")
                    }
                    Ok(None) => {
                        tracing::warn!("no complete restore was staged; nothing was changed")
                    }
                    Err(e) => tracing::error!(error = %e, "the restore could not be applied"),
                }
            }
            Change::Restart => {}
        }
    }
}

/// What the server is doing, for the tray UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ServerState {
    /// Started; waiting for `ready`.
    Starting,
    /// Up and answering.
    Running {
        /// The loopback listener.
        loopback: String,
        /// The phones' listener, if on.
        lan: Option<String>,
    },
    /// It stopped or stopped answering; it is started again after a wait.
    Restarting {
        /// Restarts in a row.
        attempt: u32,
        /// The wait before the next start.
        retry_in_ms: u64,
        /// What happened (never a secret).
        reason: String,
    },
    /// Stopping on quit.
    Stopping,
    /// Stopped on quit.
    Stopped,
    /// It cannot be run (an unknown channel version): stopped until the
    /// server is updated.
    Failed {
        /// Why.
        reason: String,
    },
}

/// The status the UI shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ServerStatus {
    /// The state.
    #[serde(flatten)]
    pub state: ServerState,
    /// A change that waits for the printers to finish, e.g. "turning phone
    /// access on".
    pub waiting_for_prints: Option<String>,
    /// How many times the server was started.
    pub starts: u64,
}

/// One run of the server, from its `ready`.
#[derive(Debug)]
pub struct ServerSession {
    /// Counts the runs, from 1.
    pub generation: u64,
    /// What `ready` said (the tray credential is redacted in `Debug`).
    pub ready: Ready,
}

/// Why no bridge pairing code came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeError {
    /// The server is not running now.
    NotRunning,
    /// The server answered `error` (e.g. `unavailable`).
    Refused(String),
    /// No answer in time.
    Timeout,
}

impl std::fmt::Display for CodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CodeError::NotRunning => f.write_str("the server is not running"),
            CodeError::Refused(why) => write!(f, "the server gave no pairing code ({why})"),
            CodeError::Timeout => f.write_str("the server did not answer in time"),
        }
    }
}

impl std::error::Error for CodeError {}

type CodeReply = oneshot::Sender<Result<(PairingCode, Timestamp), CodeError>>;

enum Control {
    PairingCode(CodeReply),
    Change(Change),
    Shutdown(oneshot::Sender<()>),
}

/// The supervisor's handle. Cheap to clone.
#[derive(Clone)]
pub struct Supervisor {
    tx: mpsc::Sender<Control>,
    status: watch::Receiver<ServerStatus>,
    session: watch::Receiver<Option<Arc<ServerSession>>>,
    notifications: broadcast::Sender<Notification>,
    timing: Timing,
}

impl std::fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor").finish_non_exhaustive()
    }
}

impl Supervisor {
    /// Start supervising: the server is started at once. Must run inside a
    /// tokio runtime.
    pub fn start(config: ServerConfig, timing: Timing, busy: Arc<dyn BusyProbe>) -> Supervisor {
        let (tx, rx) = mpsc::channel(32);
        let (status_tx, status) = watch::channel(ServerStatus {
            state: ServerState::Starting,
            waiting_for_prints: None,
            starts: 0,
        });
        let (session_tx, session) = watch::channel(None);
        let (notifications, _) = broadcast::channel(64);
        let task = Task {
            config,
            timing: timing.clone(),
            busy,
            rx,
            status: status_tx,
            session: session_tx,
            notifications: notifications.clone(),
            pending: Vec::new(),
            starts: 0,
            generation: 0,
            next_id: 0,
            http: TrayClient::http(),
        };
        tokio::spawn(task.run());
        Supervisor {
            tx,
            status,
            session,
            notifications,
            timing,
        }
    }

    /// The status, to watch.
    pub fn status(&self) -> watch::Receiver<ServerStatus> {
        self.status.clone()
    }

    /// The current run of the server, if it is up.
    pub fn session(&self) -> Option<Arc<ServerSession>> {
        self.session.borrow().clone()
    }

    /// Every run of the server, to watch (`None` while it is down).
    pub fn sessions(&self) -> watch::Receiver<Option<Arc<ServerSession>>> {
        self.session.clone()
    }

    /// The server's `notification` lines, from now on (M1-10). A receiver
    /// that falls more than 64 behind loses the oldest.
    pub fn notifications(&self) -> broadcast::Receiver<Notification> {
        self.notifications.subscribe()
    }

    /// Wait up to `wait` for the server to be up; its run.
    pub async fn running(&self, wait: Duration) -> Option<Arc<ServerSession>> {
        let mut rx = self.session.clone();
        let found = timeout(wait, rx.wait_for(Option::is_some)).await;
        match found {
            Ok(Ok(session)) => session.clone(),
            _ => None,
        }
    }

    /// Ask the server for a bridge pairing code over the channel.
    pub async fn bridge_pairing_code(&self) -> Result<(PairingCode, Timestamp), CodeError> {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(Control::PairingCode(reply)).await.is_err() {
            return Err(CodeError::NotRunning);
        }
        match timeout(self.timing.request_timeout, answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CodeError::NotRunning),
            Err(_) => Err(CodeError::Timeout),
        }
    }

    /// Ask for a change that restarts the server. It is made when no
    /// printer is printing; the status says while it waits.
    pub async fn request(&self, change: Change) {
        let _ = self.tx.send(Control::Change(change)).await;
    }

    /// Stop the server (`shutdown`, then a kill after the grace time) and
    /// stop supervising. Returns once it has stopped.
    pub async fn shutdown(&self) {
        let (done, wait) = oneshot::channel();
        if self.tx.send(Control::Shutdown(done)).await.is_ok() {
            let _ = wait.await;
        }
    }
}

/// A started child.
struct Spawned {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Result<ServerLine, ChannelError>>,
}

enum Ended {
    /// The server exited or stopped answering: restart with backoff.
    Crashed(String),
    /// A planned change is due: restart now, without backoff.
    Planned,
    /// Quit.
    Shutdown(oneshot::Sender<()>),
}

struct Task {
    config: ServerConfig,
    timing: Timing,
    busy: Arc<dyn BusyProbe>,
    rx: mpsc::Receiver<Control>,
    status: watch::Sender<ServerStatus>,
    session: watch::Sender<Option<Arc<ServerSession>>>,
    notifications: broadcast::Sender<Notification>,
    pending: Vec<Change>,
    starts: u64,
    generation: u64,
    next_id: u64,
    http: reqwest::Client,
}

/// Read one line of at most [`MAX_LINE`] bytes; `Ok(None)` at the end.
async fn read_line<R: AsyncBufRead + Unpin>(
    input: &mut R,
) -> std::io::Result<Option<Result<Vec<u8>, ()>>> {
    let mut buf = Vec::new();
    let n = (&mut *input)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        return Ok(Some(Ok(buf)));
    }
    if buf.len() <= MAX_LINE {
        return Ok(Some(Ok(buf)));
    }
    loop {
        buf.clear();
        let n = (&mut *input)
            .take(MAX_LINE as u64)
            .read_until(b'\n', &mut buf)
            .await?;
        if n == 0 || buf.last() == Some(&b'\n') {
            return Ok(Some(Err(())));
        }
    }
}

fn exit_text(status: std::io::Result<ExitStatus>) -> String {
    match status {
        Ok(s) => format!("the server exited ({s})"),
        Err(e) => format!("the server could not be watched: {e}"),
    }
}

impl Task {
    fn set_state(&self, state: ServerState) {
        let waiting = self
            .pending
            .last()
            .map(|c| c.describe().to_owned())
            .filter(|_| !matches!(state, ServerState::Stopped | ServerState::Stopping));
        self.status.send_replace(ServerStatus {
            state,
            waiting_for_prints: waiting,
            starts: self.starts,
        });
    }

    fn refresh_waiting(&self) {
        let state = self.status.borrow().state.clone();
        self.set_state(state);
    }

    fn spawn(&mut self) -> std::io::Result<Spawned> {
        let c = &self.config;
        let mut cmd = Command::new(&c.program);
        cmd.args(&c.args)
            .env("REFAB_DATA_DIR", &c.data_dir)
            .env("REFAB_LISTEN_ADDR", c.listen_addr.to_string())
            .env("RUST_LOG", &c.log_filter)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        match c.lan_addr {
            Some(addr) => cmd.env("REFAB_LAN_ADDR", addr.to_string()),
            None => cmd.env_remove("REFAB_LAN_ADDR"),
        };
        // No console window for the child on Windows (CREATE_NO_WINDOW).
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let mut child = cmd.spawn()?;
        self.starts += 1;
        let stdin = child.stdin.take();
        let (line_tx, lines) = mpsc::channel(16);
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                // The lines are parsed, never logged: they hold secrets.
                while let Ok(Some(line)) = read_line(&mut reader).await {
                    let parsed = match line {
                        Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => continue,
                        Ok(bytes) => channel::parse_line(&bytes),
                        Err(()) => Err(ChannelError::TooLong),
                    };
                    if line_tx.send(parsed).await.is_err() {
                        return;
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr);
                while let Ok(Some(line)) = read_line(&mut reader).await {
                    if let Ok(bytes) = line {
                        let text = String::from_utf8_lossy(&bytes);
                        let text = text.trim_end();
                        if !text.is_empty() {
                            tracing::info!(target: "refab_api", "{text}");
                        }
                    }
                }
            });
        }
        Ok(Spawned {
            child,
            stdin,
            lines,
        })
    }

    /// Wait for `ready`. `Err((reason, fatal))`.
    async fn await_ready(&self, child: &mut Spawned) -> Result<Ready, (String, bool)> {
        let deadline = Instant::now() + self.timing.ready_timeout;
        loop {
            tokio::select! {
                line = child.lines.recv() => match line {
                    Some(Ok(ServerLine::Ready(ready))) => return Ok(ready),
                    Some(Ok(_)) => tracing::warn!("the server sent a message before ready; ignored"),
                    Some(Err(ChannelError::Version(v))) => {
                        return Err((format!("the server speaks supervision channel version {v}; this tray knows {}", channel::VERSION), true));
                    }
                    Some(Err(e @ ChannelError::BadAddress(_))) => return Err((e.to_string(), true)),
                    Some(Err(e)) => tracing::warn!(error = %e, "unreadable line from the server"),
                    None => {
                        let status = child.child.wait().await;
                        return Err((exit_text(status), false));
                    }
                },
                status = child.child.wait() => return Err((exit_text(status), false)),
                _ = sleep_until(deadline) => return Err(("the server did not get ready in time".into(), false)),
            }
        }
    }

    /// Ask the server to stop; kill it after the grace time.
    async fn stop_child(&self, mut child: Spawned) {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&channel::shutdown_request()).await;
            let _ = stdin.flush().await;
            // Closing standard input stops it too.
            drop(stdin);
        }
        match timeout(self.timing.stop_grace, child.child.wait()).await {
            Ok(_) => {}
            Err(_) => {
                tracing::warn!("the server did not stop in time; killing it");
                let _ = child.child.kill().await;
            }
        }
    }

    fn take_pending_if_idle(&mut self) {
        if !self.pending.is_empty() && !self.busy.printing() {
            for change in std::mem::take(&mut self.pending) {
                tracing::info!(
                    change = change.describe(),
                    "applying a change before the start"
                );
                change.apply(&mut self.config);
            }
        }
    }

    async fn run(mut self) {
        let mut backoff = Backoff::new(self.timing.backoff_min, self.timing.backoff_max);
        loop {
            // A planned change is applied only while no printer prints; a
            // restart after a crash otherwise keeps the old binary and
            // settings, so nothing migrates mid-print.
            self.take_pending_if_idle();
            self.set_state(ServerState::Starting);
            let started = Instant::now();
            let ended = match self.spawn() {
                Err(e) => Ended::Crashed(format!("the server could not be started: {e}")),
                Ok(mut child) => match self.await_ready(&mut child).await {
                    Err((reason, true)) => {
                        tracing::error!(%reason, "refusing to run the server");
                        self.stop_child(child).await;
                        self.set_state(ServerState::Failed { reason });
                        match self.park().await {
                            Some(done) => return self.finish(done),
                            None => continue,
                        }
                    }
                    Err((reason, false)) => {
                        let _ = child.child.kill().await;
                        Ended::Crashed(reason)
                    }
                    Ok(ready) => self.serve(child, ready).await,
                },
            };
            self.session.send_replace(None);
            match ended {
                Ended::Shutdown(done) => return self.finish(done),
                Ended::Planned => {
                    backoff.reset();
                }
                Ended::Crashed(reason) => {
                    if started.elapsed() >= self.timing.stable_after {
                        backoff.reset();
                    }
                    let delay = backoff.next_delay();
                    tracing::warn!(%reason, retry_in_ms = delay.as_millis() as u64, "the server stopped; restarting");
                    self.set_state(ServerState::Restarting {
                        attempt: backoff.attempt(),
                        retry_in_ms: delay.as_millis() as u64,
                        reason,
                    });
                    if let Some(done) = self.wait_down(delay).await {
                        return self.finish(done);
                    }
                }
            }
        }
    }

    fn finish(&self, done: oneshot::Sender<()>) {
        self.session.send_replace(None);
        self.set_state(ServerState::Stopped);
        tracing::info!("server supervision stopped");
        let _ = done.send(());
    }

    /// While the server is down: answer controls until `delay` passed.
    /// `Some` = quit.
    async fn wait_down(&mut self, delay: Duration) -> Option<oneshot::Sender<()>> {
        let deadline = Instant::now() + delay;
        loop {
            tokio::select! {
                _ = sleep_until(deadline) => return None,
                control = self.rx.recv() => match control {
                    None => return Some(oneshot::channel().0),
                    Some(Control::Shutdown(done)) => return Some(done),
                    Some(Control::PairingCode(reply)) => {
                        let _ = reply.send(Err(CodeError::NotRunning));
                    }
                    Some(Control::Change(change)) => {
                        self.pending.push(change);
                        self.refresh_waiting();
                    }
                },
            }
        }
    }

    /// After a fatal start: wait for a change (an update) or quit. `Some` =
    /// quit.
    async fn park(&mut self) -> Option<oneshot::Sender<()>> {
        loop {
            match self.rx.recv().await {
                None => return Some(oneshot::channel().0),
                Some(Control::Shutdown(done)) => return Some(done),
                Some(Control::PairingCode(reply)) => {
                    let _ = reply.send(Err(CodeError::NotRunning));
                }
                Some(Control::Change(change)) => {
                    // Nothing is running, so nothing can be interrupted.
                    change.apply(&mut self.config);
                    return None;
                }
            }
        }
    }

    /// The server is up: publish it, check its health, answer controls,
    /// route its answers, until it ends.
    async fn serve(&mut self, mut child: Spawned, ready: Ready) -> Ended {
        self.generation += 1;
        let loopback = ready.loopback;
        let lan = ready.lan;
        let client = TrayClient::with_http(self.http.clone(), &ready);
        self.session.send_replace(Some(Arc::new(ServerSession {
            generation: self.generation,
            ready,
        })));
        self.set_state(ServerState::Running {
            loopback: loopback.to_string(),
            lan: lan.map(|a| a.to_string()),
        });
        tracing::info!(%loopback, lan = ?lan, generation = self.generation, "the server is ready");

        let mut waiting: HashMap<String, CodeReply> = HashMap::new();
        let mut failures = 0u32;
        let mut health = tokio::time::interval_at(
            Instant::now() + self.timing.health_interval,
            self.timing.health_interval,
        );
        health.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut poll = tokio::time::interval(self.timing.busy_poll);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        let ended = loop {
            tokio::select! {
                status = child.child.wait() => break Ended::Crashed(exit_text(status)),
                line = child.lines.recv() => match line {
                    Some(Ok(ServerLine::BridgePairingCode { id, code, expires_at })) => {
                        if let Some(reply) = id.and_then(|id| waiting.remove(&id)) {
                            let _ = reply.send(Ok((code, expires_at)));
                        }
                    }
                    Some(Ok(ServerLine::Error { id, error, message })) => {
                        tracing::warn!(%error, %message, "the server refused a request");
                        if let Some(reply) = id.and_then(|id| waiting.remove(&id)) {
                            let _ = reply.send(Err(CodeError::Refused(error)));
                        }
                    }
                    Some(Ok(ServerLine::Notification(n))) => {
                        // The kind and ID only: the text is for the screen.
                        tracing::info!(event_id = %n.event_id, kind = n.kind.as_str(), "notification from the server");
                        // No receiver (no window yet) is fine.
                        let _ = self.notifications.send(n);
                    }
                    Some(Ok(ServerLine::Ready(_))) => tracing::warn!("a second ready; ignored"),
                    Some(Ok(ServerLine::Unknown(kind))) => tracing::debug!(%kind, "unknown message; ignored"),
                    Some(Err(e)) => tracing::warn!(error = %e, "unreadable line from the server"),
                    // Standard output closed: the exit follows.
                    None => {
                        let status = child.child.wait().await;
                        break Ended::Crashed(exit_text(status));
                    }
                },
                _ = health.tick() => {
                    let ok = matches!(
                        timeout(self.timing.health_timeout, client.health()).await,
                        Ok(Ok(()))
                    );
                    if ok {
                        failures = 0;
                    } else {
                        failures += 1;
                        tracing::warn!(failures, "the server's health check failed");
                        if failures >= self.timing.health_failures {
                            let _ = child.child.kill().await;
                            break Ended::Crashed("the server stopped answering its health check".into());
                        }
                    }
                }
                _ = poll.tick(), if !self.pending.is_empty() => {
                    if !self.busy.printing() {
                        break Ended::Planned;
                    }
                }
                control = self.rx.recv() => match control {
                    None => break Ended::Shutdown(oneshot::channel().0),
                    Some(Control::Shutdown(done)) => break Ended::Shutdown(done),
                    Some(Control::PairingCode(reply)) => {
                        self.next_id += 1;
                        let id = self.next_id.to_string();
                        let sent = match child.stdin.as_mut() {
                            Some(stdin) => {
                                stdin.write_all(&channel::pairing_code_request(&id)).await.is_ok()
                                    && stdin.flush().await.is_ok()
                            }
                            None => false,
                        };
                        if sent {
                            waiting.insert(id, reply);
                        } else {
                            let _ = reply.send(Err(CodeError::NotRunning));
                        }
                    }
                    Some(Control::Change(change)) => {
                        tracing::info!(change = change.describe(), "a change needs the server restarted");
                        self.pending.push(change);
                        if self.busy.printing() {
                            tracing::info!("a printer is printing: the restart waits");
                            self.refresh_waiting();
                        } else {
                            break Ended::Planned;
                        }
                    }
                },
            }
        };
        for (_, reply) in waiting.drain() {
            let _ = reply.send(Err(CodeError::NotRunning));
        }
        self.session.send_replace(None);
        match ended {
            Ended::Crashed(reason) => Ended::Crashed(reason),
            Ended::Planned => {
                self.set_state(ServerState::Stopping);
                self.stop_child(child).await;
                Ended::Planned
            }
            Ended::Shutdown(done) => {
                self.set_state(ServerState::Stopping);
                self.stop_child(child).await;
                Ended::Shutdown(done)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_bounded_lines() {
        let mut long = vec![b'x'; MAX_LINE + 10];
        long.push(b'\n');
        let mut input: Vec<u8> = b"one\n".to_vec();
        input.extend_from_slice(&long);
        input.extend_from_slice(b"two");
        let mut reader = BufReader::new(&input[..]);
        assert_eq!(
            read_line(&mut reader).await.unwrap(),
            Some(Ok(b"one".to_vec()))
        );
        assert_eq!(read_line(&mut reader).await.unwrap(), Some(Err(())));
        assert_eq!(
            read_line(&mut reader).await.unwrap(),
            Some(Ok(b"two".to_vec()))
        );
        assert_eq!(read_line(&mut reader).await.unwrap(), None);
    }

    #[test]
    fn changes_apply_to_the_config() {
        let mut config = ServerConfig::new("refab-api", "/data");
        assert_eq!(config.args, ["serve", "--supervised"]);
        assert!(config.listen_addr.ip().is_loopback());
        Change::PhoneAccess(Some("192.168.1.20:47101".parse().unwrap())).apply(&mut config);
        assert_eq!(config.lan_addr.unwrap().to_string(), "192.168.1.20:47101");
        Change::ServerBinary("refab-api-2".into()).apply(&mut config);
        assert_eq!(config.program, PathBuf::from("refab-api-2"));
        Change::PhoneAccess(None).apply(&mut config);
        assert_eq!(config.lan_addr, None);
    }
}
