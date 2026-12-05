//! Running the slicer as a separate process (job-lifecycle spec,
//! "Slicing"; `licensing.md`: the user's slicer, unmodified, through its
//! command line). [`ProcessRunner`] is the real one; the tests stand in for
//! it with [`Runner`].
//!
//! The process gets an environment built from nothing but what a program
//! needs to start (no Refab secret is ever in it), its run folder as its
//! working folder, home and temp, no stdin, and a time limit. On the limit
//! or a cancel it is killed, with its children on Linux (its own process
//! group) and on Windows (its own job object).
//
// `kill` of a process group and the job object calls are FFI calls, so this
// module allows `unsafe` (the workspace denies it by default). Each call is
// one `unsafe` block with its safety argument next to it.
#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::AsyncReadExt;
use tokio::sync::watch;

/// One run of the slicer.
#[derive(Clone, Debug)]
pub struct RunSpec {
    /// The slicer's program.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<String>,
    /// The run folder.
    pub dir: PathBuf,
    /// The time limit.
    pub timeout: Duration,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    /// It exited with `code`; `tail` is the end of what it wrote.
    Exited {
        /// The exit code.
        code: i32,
        /// The last lines of its stderr, else its stdout.
        tail: String,
    },
    /// It ended by a signal or a crash code.
    Crashed(String),
    /// It ran past the time limit and was killed.
    TimedOut,
    /// The job was cancelled and it was killed.
    Cancelled,
    /// It could not be started.
    NotStarted(String),
}

/// Runs slicer processes.
#[async_trait]
pub trait Runner: Send + Sync {
    /// `program --help`, in `scratch`: what it printed (stdout, then
    /// stderr), or `None` if it could not run in `timeout`.
    async fn identify(&self, program: &Path, scratch: &Path, timeout: Duration) -> Option<String>;
    /// One slicer run; `cancel` turning true kills it.
    async fn run(&self, spec: &RunSpec, cancel: watch::Receiver<bool>) -> RunOutcome;
}

/// Resolves once `cancel` turns true; never if its sender is dropped.
pub async fn until_cancelled(mut cancel: watch::Receiver<bool>) {
    let cancelled = {
        let seen = cancel.wait_for(|v| *v).await;
        seen.is_ok()
    };
    if !cancelled {
        std::future::pending::<()>().await;
    }
}

/// The real runner.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessRunner;

/// Environment variables passed through from the server's own, by name:
/// what Windows and a C++ program need to start and find their libraries.
const PASS_THROUGH: &[&str] = &[
    "PATH",
    "SystemRoot",
    "SYSTEMROOT",
    "windir",
    "WINDIR",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "LANG",
    "LC_ALL",
];

/// How much of each output is kept.
const KEEP: usize = 8 * 1024;

fn command(program: &Path, args: &[String], dir: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for name in PASS_THROUGH {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "TMPDIR",
    ] {
        cmd.env(name, dir);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: no console flashes on the person's screen.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Read a pipe to its end, keeping the last [`KEEP`] bytes.
async fn drain(pipe: Option<impl tokio::io::AsyncRead + Unpin>) -> Vec<u8> {
    let Some(mut pipe) = pipe else {
        return Vec::new();
    };
    let mut kept = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                kept.extend_from_slice(&buf[..n]);
                if kept.len() > 2 * KEEP {
                    kept.drain(..kept.len() - KEEP);
                }
            }
        }
    }
    if kept.len() > KEEP {
        kept.drain(..kept.len() - KEEP);
    }
    kept
}

/// The last few non-empty lines of `bytes`.
fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let from = lines.len().saturating_sub(3);
    lines[from..].join(" / ")
}

/// Kill the process and everything it started.
fn kill_tree(child: &mut tokio::process::Child, guard: &Tree) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // The child leads its own process group (`process_group(0)`).
        // SAFETY: kill(2) with a negative pid signals that group only.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    guard.kill();
    let _ = child.start_kill();
}

/// A Windows job object holding the slicer and its children; nothing
/// elsewhere.
struct Tree {
    #[cfg(windows)]
    job: Option<isize>,
}

impl Tree {
    #[cfg(windows)]
    fn new(child: &tokio::process::Child) -> Tree {
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        let Some(handle) = child.raw_handle() else {
            return Tree { job: None };
        };
        // SAFETY: plain Win32 calls on a handle the child owns while it
        // runs; the job handle is closed in Drop.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Tree { job: None };
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            AssignProcessToJobObject(job, handle as _);
            Tree {
                job: Some(job as isize),
            }
        }
    }

    #[cfg(not(windows))]
    fn new(_child: &tokio::process::Child) -> Tree {
        Tree {}
    }

    fn kill(&self) {
        #[cfg(windows)]
        if let Some(job) = self.job {
            // SAFETY: the job handle is ours and still open.
            unsafe {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(job as _, 1);
            }
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            // SAFETY: closing the job handle we created; KILL_ON_JOB_CLOSE
            // ends anything still in it.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(job as _);
            }
        }
    }
}

/// Did `status` end in a crash rather than an exit the program chose?
fn crash(status: &std::process::ExitStatus) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return Some(format!("ended by signal {sig}"));
        }
    }
    #[cfg(windows)]
    if let Some(code) = status.code() {
        // NTSTATUS error codes (0xC0000000 and up): an access violation,
        // a stack overflow, an abort.
        if (code as u32) >= 0xC000_0000 {
            return Some(format!("crashed with code {:#010x}", code as u32));
        }
    }
    let _ = status;
    None
}

#[async_trait]
impl Runner for ProcessRunner {
    async fn identify(&self, program: &Path, scratch: &Path, timeout: Duration) -> Option<String> {
        let _ = tokio::fs::create_dir_all(scratch).await;
        let mut child = command(program, &["--help".to_owned()], scratch)
            .spawn()
            .ok()?;
        let tree = Tree::new(&child);
        let out = tokio::spawn(drain(child.stdout.take()));
        let err = tokio::spawn(drain(child.stderr.take()));
        if tokio::time::timeout(timeout, child.wait()).await.is_err() {
            kill_tree(&mut child, &tree);
            let _ = child.wait().await;
            return None;
        }
        let mut text = out.await.unwrap_or_default();
        text.push(b'\n');
        text.extend(err.await.unwrap_or_default());
        Some(String::from_utf8_lossy(&text[..text.len().min(4096)]).into_owned())
    }

    async fn run(&self, spec: &RunSpec, cancel: watch::Receiver<bool>) -> RunOutcome {
        let mut child = match command(&spec.program, &spec.args, &spec.dir).spawn() {
            Ok(c) => c,
            Err(e) => return RunOutcome::NotStarted(e.kind().to_string()),
        };
        let tree = Tree::new(&child);
        let out = tokio::spawn(drain(child.stdout.take()));
        let err = tokio::spawn(drain(child.stderr.take()));
        let cancelled = until_cancelled(cancel);
        let ended = tokio::select! {
            status = child.wait() => Some(status),
            () = tokio::time::sleep(spec.timeout) => None,
            () = cancelled => {
                kill_tree(&mut child, &tree);
                let _ = child.wait().await;
                return RunOutcome::Cancelled;
            }
        };
        let Some(status) = ended else {
            kill_tree(&mut child, &tree);
            let _ = child.wait().await;
            return RunOutcome::TimedOut;
        };
        // Whatever it left running in its group goes too.
        kill_tree(&mut child, &tree);
        let out = out.await.unwrap_or_default();
        let err = err.await.unwrap_or_default();
        let status = match status {
            Ok(s) => s,
            Err(e) => return RunOutcome::Crashed(e.kind().to_string()),
        };
        if let Some(why) = crash(&status) {
            return RunOutcome::Crashed(why);
        }
        let t = tail(&err);
        RunOutcome::Exited {
            code: status.code().unwrap_or(-1),
            tail: if t.is_empty() { tail(&out) } else { t },
        }
    }
}
