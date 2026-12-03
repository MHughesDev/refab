//! One attempt: one worker process in its run folder, spoken to over its
//! pipes (`worker-protocol.md`, "The worker process", "Framing",
//! "Messages", "Limits"). The process is contained (`sys_windows`'s job
//! object, `sys_unix`'s process group) before it runs any code of its own;
//! its environment is built from nothing; its standard error is its log.
//!
//! The attempt ends with the worker's `result`, its `error`, or an outcome
//! the host records itself: `start_timeout`, `stalled`, `crashed`,
//! `timed_out`, `memory_exceeded`, `disk_exceeded`, `protocol_error`,
//! `unsupported_task` or `cancelled`. Whatever happens, every process of
//! the attempt is ended before this returns.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use refab_protocol::worker::{
    Cancel, CancelReason, ErrorCode, HostMessage, JsonObject, MAX_LINE_BYTES, Progress, Run,
    RunResult, WorkerMessage, decode_line, encode_line,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until};

#[cfg(unix)]
use super::sys_unix as sys;
#[cfg(windows)]
use super::sys_windows as sys;

/// A worker's standard error is kept up to this many bytes.
pub const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;

/// The host's waits (`worker-protocol.md`); tests shorten them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// `hello` within this long of the start (`start_timeout`), 30 s.
    pub hello: Duration,
    /// A message at least this often (`stalled`), 120 s.
    pub stalled: Duration,
    /// After `cancel` or its last message, the worker exits within this
    /// long, or its job is ended; 10 s.
    pub exit_grace: Duration,
    /// How often the memory is checked (Linux and macOS), 1 s.
    pub memory_poll: Duration,
    /// How often the run folder's size is checked, 10 s.
    pub disk_poll: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        use refab_protocol::worker::{EXIT_GRACE_S, HELLO_TIMEOUT_S, STALLED_AFTER_S};
        Timing {
            hello: Duration::from_secs(HELLO_TIMEOUT_S),
            stalled: Duration::from_secs(STALLED_AFTER_S),
            exit_grace: Duration::from_secs(EXIT_GRACE_S),
            memory_poll: Duration::from_secs(1),
            disk_poll: Duration::from_secs(10),
        }
    }
}

/// What to start and how.
pub struct AttemptSpec {
    /// The program (the workers' `python.exe`).
    pub program: PathBuf,
    /// Its arguments (`-I -B -X utf8 -m refab_workers`).
    pub args: Vec<String>,
    /// The attempt's run folder (the working folder).
    pub run_dir: PathBuf,
    /// Where its standard error goes.
    pub log_path: PathBuf,
    /// The whole environment (nothing is inherited).
    pub env: Vec<(String, String)>,
    /// The `run` message, sent after `hello`; its `limits` are enforced.
    pub run: Run,
    /// The waits.
    pub timing: Timing,
}

/// Something the attempt reports while it runs.
#[derive(Clone, Debug)]
pub enum AttemptEvent {
    /// The worker said `hello` and was sent its `run`.
    Running {
        /// The workers' version.
        worker_version: String,
    },
    /// A `progress` message.
    Progress(Progress),
}

/// How an attempt ended badly.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The code (the worker's or the host's).
    pub code: ErrorCode,
    /// One sentence for people.
    pub message: String,
    /// Whether the same run may succeed if tried again.
    pub retryable: bool,
    /// A GPU stage failed; the CPU tier may succeed.
    pub retry_on_cpu: bool,
    /// The worker's detail, if any.
    pub detail: Option<JsonObject>,
}

impl Failure {
    /// A failure the host records itself, retryable as "Errors" says.
    pub fn host(code: ErrorCode, message: impl Into<String>) -> Failure {
        let retryable = matches!(
            code,
            ErrorCode::StartTimeout
                | ErrorCode::Stalled
                | ErrorCode::Crashed
                | ErrorCode::Interrupted
        );
        Failure {
            code,
            message: message.into(),
            retryable,
            retry_on_cpu: false,
            detail: None,
        }
    }
}

/// How an attempt ended.
#[derive(Clone, Debug)]
pub struct AttemptEnd {
    /// The workers' version from `hello`, if one came.
    pub worker_version: Option<String>,
    /// The worker's `result`, or why there is none.
    pub outcome: Result<RunResult, Failure>,
    /// The cancel that ended it, if one did.
    pub cancelled: Option<CancelReason>,
}

enum Line {
    Bytes(Vec<u8>),
    TooLong,
    Partial,
}

/// Read standard output line by line (each at most 64 KiB) into `tx`;
/// closing `tx` means the end of output.
async fn read_lines(stdout: impl AsyncRead + Unpin, tx: mpsc::Sender<Line>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut buf = Vec::new();
        let limit = MAX_LINE_BYTES as u64 + 1;
        match (&mut reader).take(limit).read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let line = if buf.ends_with(b"\n") {
            if buf.len() > MAX_LINE_BYTES {
                Line::TooLong
            } else {
                Line::Bytes(buf)
            }
        } else if buf.len() > MAX_LINE_BYTES {
            Line::TooLong
        } else {
            Line::Partial
        };
        let stop = !matches!(line, Line::Bytes(_));
        if tx.send(line).await.is_err() || stop {
            return;
        }
    }
}

/// Copy standard error to the log file, at most [`MAX_LOG_BYTES`]; the
/// rest is read and dropped so the worker never blocks on it.
async fn keep_log(stderr: impl AsyncRead + Unpin, path: PathBuf) {
    let mut stderr = stderr;
    let mut file = match tokio::fs::File::create(&path).await {
        Ok(f) => Some(f),
        Err(e) => {
            tracing::warn!(error = %e, "cannot open a worker log");
            None
        }
    };
    let mut written = 0u64;
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = match stderr.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if let Some(f) = file.as_mut() {
            let room = MAX_LOG_BYTES.saturating_sub(written) as usize;
            let take = n.min(room);
            if take > 0 && f.write_all(&buf[..take]).await.is_ok() {
                written += take as u64;
            }
        }
    }
    if let Some(mut f) = file {
        let _ = f.flush().await;
    }
}

/// The size of everything under `dir`, bytes (links are not followed).
pub fn folder_bytes(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

async fn send(stdin: &mut Option<ChildStdin>, message: &HostMessage) -> bool {
    let Some(pipe) = stdin.as_mut() else {
        return false;
    };
    let Ok(line) = encode_line(message) else {
        return false;
    };
    pipe.write_all(&line).await.is_ok() && pipe.flush().await.is_ok()
}

fn fail(code: ErrorCode, message: &str) -> Result<RunResult, Failure> {
    Err(Failure::host(code, message))
}

/// Run one attempt to its end. `cancel` carries a cancel; `events` gets
/// `hello` and each `progress`.
pub async fn run_attempt(
    spec: AttemptSpec,
    mut cancel: watch::Receiver<Option<CancelReason>>,
    events: mpsc::UnboundedSender<AttemptEvent>,
) -> AttemptEnd {
    let mut command = std::process::Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.run_dir)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    sys::prepare(&mut command);
    let mut command = Command::from(command);
    command.kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "a worker could not start");
            return AttemptEnd {
                worker_version: None,
                outcome: fail(ErrorCode::Crashed, "The worker could not start."),
                cancelled: None,
            };
        }
    };
    let pid = child.id().unwrap_or(0);
    #[cfg(unix)]
    let attached = sys::Containment::attach(pid, spec.run.limits.memory_mb);
    #[cfg(windows)]
    let attached = match child.raw_handle() {
        Some(h) => sys::Containment::attach(h as isize, pid, spec.run.limits.memory_mb),
        None => Err(std::io::Error::other("the worker exited at once")),
    };
    let mut containment = match attached {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "a worker could not be contained; it is ended");
            let _ = child.start_kill();
            let _ = child.wait().await;
            return AttemptEnd {
                worker_version: None,
                outcome: fail(
                    ErrorCode::Crashed,
                    "The worker could not be started safely.",
                ),
                cancelled: None,
            };
        }
    };

    let mut stdin = child.stdin.take();
    let (line_tx, mut lines) = mpsc::channel(16);
    if let Some(out) = child.stdout.take() {
        tokio::spawn(read_lines(out, line_tx));
    }
    let log = child
        .stderr
        .take()
        .map(|err| tokio::spawn(keep_log(err, spec.log_path.clone())));

    let timing = spec.timing;
    let run_id = spec.run.run_id.clone();
    let started = Instant::now();
    let mut running = false;
    let mut worker_version = None;
    let mut last_message = started;
    let mut deadline = started + timing.hello;
    let mut cancelled: Option<CancelReason> = None;
    let mut cancel_by: Option<Instant> = None;
    let mut memory_tick = tokio::time::interval(timing.memory_poll);
    let mut disk_tick = tokio::time::interval(timing.disk_poll);
    let disk_limit = spec.run.limits.disk_mb.saturating_mul(1024 * 1024);
    let time_limit = Duration::from_secs(spec.run.limits.time_s);
    let mut final_message = false;

    let outcome: Result<RunResult, Failure> = loop {
        let timer = if running {
            let mut t = (last_message + timing.stalled).min(deadline);
            if let Some(c) = cancel_by {
                t = t.min(c);
            }
            t
        } else {
            cancel_by.map_or(deadline, |c| c.min(deadline))
        };
        tokio::select! {
            line = lines.recv() => {
                let bytes = match line {
                    Some(Line::Bytes(b)) => b,
                    Some(Line::TooLong) => break fail(ErrorCode::ProtocolError, "The worker sent a line that is too long."),
                    Some(Line::Partial) => break fail(ErrorCode::ProtocolError, "The worker sent an unfinished line."),
                    None => {
                        if containment.memory_limit_hit() {
                            break fail(ErrorCode::MemoryExceeded, "The run used more memory than its limit.");
                        }
                        if cancelled.is_some() {
                            break fail(ErrorCode::Cancelled, "The run was cancelled.");
                        }
                        break fail(ErrorCode::Crashed, "The worker stopped without a result.");
                    }
                };
                let message: WorkerMessage = match decode_line(&bytes) {
                    Ok(m) => m,
                    Err(_) => break fail(ErrorCode::ProtocolError, "The worker sent a message that is not in the protocol."),
                };
                last_message = Instant::now();
                match (running, message) {
                    (false, WorkerMessage::Hello(hello)) => {
                        worker_version = Some(hello.worker_version.clone());
                        if !hello.tasks.contains(&spec.run.task) {
                            break fail(ErrorCode::UnsupportedTask, "The installed workers cannot run this task.");
                        }
                        if !send(&mut stdin, &HostMessage::Run(Box::new(spec.run.clone()))).await {
                            break fail(ErrorCode::Crashed, "The worker stopped before its run was sent.");
                        }
                        running = true;
                        deadline = Instant::now() + time_limit;
                        let _ = events.send(AttemptEvent::Running { worker_version: hello.worker_version });
                    }
                    (true, WorkerMessage::Progress(p)) if p.run_id == run_id => {
                        let _ = events.send(AttemptEvent::Progress(p));
                    }
                    (true, WorkerMessage::Result(r)) if r.run_id == run_id => {
                        final_message = true;
                        if cancelled.is_some() {
                            break fail(ErrorCode::Cancelled, "The run was cancelled.");
                        }
                        break Ok(r);
                    }
                    (true, WorkerMessage::Error(e)) if e.run_id == run_id => {
                        final_message = true;
                        if containment.memory_limit_hit() {
                            break fail(ErrorCode::MemoryExceeded, "The run used more memory than its limit.");
                        }
                        if cancelled.is_some() {
                            break fail(ErrorCode::Cancelled, "The run was cancelled.");
                        }
                        if !e.code.sent_by_worker() {
                            break fail(ErrorCode::ProtocolError, "The worker sent an error code only the host may use.");
                        }
                        break Err(Failure {
                            code: e.code,
                            message: e.message,
                            retryable: e.retryable,
                            retry_on_cpu: e.retry_on_cpu,
                            detail: e.detail,
                        });
                    }
                    _ => break fail(ErrorCode::ProtocolError, "The worker sent a message out of order."),
                }
            }
            _ = sleep_until(timer) => {
                let now = Instant::now();
                if cancel_by.is_some_and(|c| now >= c) {
                    break fail(ErrorCode::Cancelled, "The run was cancelled.");
                }
                if !running {
                    break fail(ErrorCode::StartTimeout, "The worker did not start in time.");
                }
                if now >= deadline {
                    break fail(ErrorCode::TimedOut, "The run took longer than its time limit.");
                }
                break fail(ErrorCode::Stalled, "The worker stopped reporting progress.");
            }
            changed = cancel.changed(), if cancelled.is_none() => {
                let reason = if changed.is_ok() { *cancel.borrow_and_update() } else { None };
                let Some(reason) = reason else {
                    if changed.is_err() {
                        // The host dropped its side: it is stopping.
                        cancelled = Some(CancelReason::Shutdown);
                        break fail(ErrorCode::Cancelled, "The server stopped.");
                    }
                    continue;
                };
                cancelled = Some(reason);
                if !running {
                    break fail(ErrorCode::Cancelled, "The run was cancelled.");
                }
                let message = HostMessage::Cancel(Cancel { run_id: run_id.clone(), reason });
                let _ = send(&mut stdin, &message).await;
                cancel_by = Some(Instant::now() + timing.exit_grace);
            }
            _ = memory_tick.tick() => {
                if containment.over_memory() {
                    break fail(ErrorCode::MemoryExceeded, "The run used more memory than its limit.");
                }
            }
            _ = disk_tick.tick() => {
                let dir = spec.run_dir.clone();
                let used = tokio::task::spawn_blocking(move || folder_bytes(&dir)).await.unwrap_or(0);
                if used > disk_limit {
                    break fail(ErrorCode::DiskExceeded, "The run wrote more than its disk limit.");
                }
            }
        }
    };

    // After a last message the worker exits by itself within the grace;
    // otherwise, and after any other end, its whole job is ended now.
    drop(stdin);
    if !final_message
        || tokio::time::timeout(timing.exit_grace, child.wait())
            .await
            .is_err()
    {
        containment.kill();
    }
    let _ = child.wait().await;
    drop(containment);
    if let Some(log) = log {
        let _ = tokio::time::timeout(Duration::from_secs(5), log).await;
    }
    AttemptEnd {
        worker_version,
        outcome,
        cancelled,
    }
}
