//! Refab's Windows Firewall rules, as the tray shows them, and `Fix`
//! (ADR-0045, ADR-0042; `desktop-app.md`, Home › This PC; G-03).
//!
//! The rules themselves are the server program's: the workers' outbound
//! blocks and the server's inbound rule for phones (Private profile only,
//! the local subnet only, the listener's port). The tray never builds a
//! rule. It reads their state with `refab-api firewall status` (no
//! administrator needed), when it starts, every [`REFRESH_EVERY`] and after
//! `Fix`, and keeps the last answer for the window's status.
//!
//! `Fix` is the tray's own command (`fix_firewall`), taken only with the
//! press of its own button: it runs `<install>\refab-api.exe firewall add`,
//! the command the installer runs, through Windows' administrator prompt,
//! then reads the state again. One at a time. No agent reaches it: there is
//! no server route and no tool for it.
//!
//! [`FirewallTool`] is the boundary: [`SystemFirewall`] on Windows (the
//! sidecar and `ShellExecuteExW` with `runas`), a fake in tests. Off
//! Windows nothing is run and every rule is not checkable.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::commands::UiError;

/// How often the tray reads the rules again on its own.
pub const REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);

/// How long `refab-api firewall status` may take.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(20);

/// What a rule does (`refab-api firewall status`'s `group`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleGroup {
    /// The workers' outbound blocks (P1-22).
    Workers,
    /// The server's inbound rule for phones (G-03).
    Phones,
}

/// A rule's state (`refab-api firewall status`'s `state`), and a group's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleState {
    /// Present and exactly as Refab adds it.
    InPlace,
    /// Not there.
    Missing,
    /// There, but not as Refab adds it.
    Wrong,
    /// Could not be read.
    Unchecked,
}

/// One rule, as `refab-api firewall status` prints it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleStatus {
    /// The rule's name.
    pub name: String,
    /// What it does.
    pub group: RuleGroup,
    /// Its state.
    pub state: RuleState,
    /// Why it is not in place, if it is not.
    pub problem: Option<String>,
}

/// What `refab-api firewall status` prints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallStatus {
    /// Each rule.
    pub rules: Vec<RuleStatus>,
}

/// Read `refab-api firewall status`'s one line.
pub fn parse_status(stdout: &str) -> Result<FirewallStatus, String> {
    let line = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .ok_or("the server program printed no status")?;
    serde_json::from_str(line.trim()).map_err(|e| format!("the status cannot be read: {e}"))
}

/// The state of a group: in place when every rule is; not checkable when
/// any is not or there are none; else wrong when any is wrong; else
/// missing.
pub fn group_state(status: &FirewallStatus, group: RuleGroup) -> RuleState {
    let states: Vec<RuleState> = status
        .rules
        .iter()
        .filter(|r| r.group == group)
        .map(|r| r.state)
        .collect();
    if states.is_empty() || states.contains(&RuleState::Unchecked) {
        RuleState::Unchecked
    } else if states.iter().all(|s| *s == RuleState::InPlace) {
        RuleState::InPlace
    } else if states.contains(&RuleState::Wrong) {
        RuleState::Wrong
    } else {
        RuleState::Missing
    }
}

/// The firewall, for the window (`TrayStatus.firewall`). No secret, no path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FirewallView {
    /// The rules were read at least once (else the window says `Checking`).
    pub checked: bool,
    /// The server's rule for phones.
    pub phones: RuleState,
    /// The workers' rules.
    pub workers: RuleState,
    /// `Fix` can run on this PC (Windows).
    pub can_fix: bool,
    /// `Fix` is running: Windows' administrator prompt is up.
    pub fixing: bool,
    /// What the last `Fix` did, in words.
    pub message: Option<String>,
    /// Each rule (Settings › Diagnostics).
    pub rules: Vec<RuleStatus>,
}

/// How the elevated `refab-api firewall add` ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Elevated {
    /// It ran and exited with this code (0: every rule in place).
    Exited(u32),
    /// The person declined Windows' administrator prompt.
    Declined,
    /// It could not be started.
    Failed(String),
}

/// Reads the rules and adds them, through the server program.
pub trait FirewallTool: Send + Sync + 'static {
    /// `refab-api firewall status`. Blocking.
    fn status(&self) -> Result<FirewallStatus, String>;
    /// `refab-api firewall add` through Windows' administrator prompt,
    /// until it ends. Blocking.
    fn add_elevated(&self) -> Elevated;
    /// Whether [`add_elevated`](Self::add_elevated) can run here.
    fn can_fix(&self) -> bool;
}

/// The words for an elevated `add` that did not leave every rule in place.
pub const DECLINED: &str = "The administrator prompt was declined, so nothing changed. Phones cannot connect and designs and scans stay off until the rules are added.";
/// The words when every rule is in place after `Fix`.
pub const FIXED: &str = "Refab's firewall rules are in place.";
/// The words when `add` ran but the rules are still not all in place.
pub const NOT_ALL: &str = "Windows did not add every rule. Press Fix again, or run the Refab installer again and allow the administrator prompt.";

struct State {
    status: Option<Result<FirewallStatus, String>>,
    fixing: bool,
    message: Option<String>,
}

/// The tray's view of the firewall, and `Fix`.
pub struct Firewall {
    tool: Arc<dyn FirewallTool>,
    state: Mutex<State>,
    watch: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for Firewall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Firewall").finish_non_exhaustive()
    }
}

impl Firewall {
    /// Over `tool`; nothing is read until [`refresh`](Self::refresh).
    pub fn new(tool: Arc<dyn FirewallTool>) -> Arc<Firewall> {
        Arc::new(Firewall {
            tool,
            state: Mutex::new(State {
                status: None,
                fixing: false,
                message: None,
            }),
            watch: Mutex::new(None),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The last state read.
    pub fn view(&self) -> FirewallView {
        let s = self.lock();
        let (checked, phones, workers, rules) = match &s.status {
            None => (
                false,
                RuleState::Unchecked,
                RuleState::Unchecked,
                Vec::new(),
            ),
            Some(Err(_)) => (true, RuleState::Unchecked, RuleState::Unchecked, Vec::new()),
            Some(Ok(status)) => (
                true,
                group_state(status, RuleGroup::Phones),
                group_state(status, RuleGroup::Workers),
                status.rules.clone(),
            ),
        };
        FirewallView {
            checked,
            phones,
            workers,
            can_fix: self.tool.can_fix(),
            fixing: s.fixing,
            message: s.message.clone(),
            rules,
        }
    }

    /// Read the rules again.
    pub async fn refresh(&self) {
        let tool = self.tool.clone();
        let read = tokio::task::spawn_blocking(move || tool.status())
            .await
            .unwrap_or_else(|e| Err(format!("the check stopped: {e}")));
        match &read {
            Ok(status) => {
                for r in status
                    .rules
                    .iter()
                    .filter(|r| r.state != RuleState::InPlace)
                {
                    tracing::info!(
                        rule = %r.name,
                        problem = r.problem.as_deref().unwrap_or(""),
                        "a firewall rule is not in place"
                    );
                }
            }
            Err(e) => tracing::debug!(error = %e, "the firewall rules cannot be checked"),
        }
        self.lock().status = Some(read);
    }

    /// Read the rules now and every [`REFRESH_EVERY`], until
    /// [`stop`](Self::stop). Must run inside a tokio runtime.
    pub fn watch(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            loop {
                let Some(fw) = me.upgrade() else { return };
                fw.refresh().await;
                drop(fw);
                tokio::time::sleep(REFRESH_EVERY).await;
            }
        });
        if let Some(old) = self
            .watch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(task)
        {
            old.abort();
        }
    }

    /// Stop reading on a timer.
    pub fn stop(&self) {
        if let Some(task) = self.watch.lock().unwrap_or_else(|e| e.into_inner()).take() {
            task.abort();
        }
    }

    /// `Fix`: `refab-api firewall add` through Windows' administrator
    /// prompt, then the rules read again. The caller has checked the press
    /// of its own button (the shell's `fix_firewall`). One at a time.
    pub async fn fix(&self) -> Result<FirewallView, UiError> {
        if !self.tool.can_fix() {
            return Err(UiError {
                code: "not_available".into(),
                message: "Windows Firewall is only on Windows.".into(),
            });
        }
        {
            let mut s = self.lock();
            if s.fixing {
                return Err(UiError {
                    code: "fix_running".into(),
                    message: "The administrator prompt is already open.".into(),
                });
            }
            s.fixing = true;
            s.message = None;
        }
        tracing::info!("Fix: asking for the administrator prompt to add the firewall rules");
        let tool = self.tool.clone();
        let outcome = tokio::task::spawn_blocking(move || tool.add_elevated())
            .await
            .unwrap_or_else(|e| Elevated::Failed(format!("it stopped: {e}")));
        self.refresh().await;
        let message = {
            let view = self.view();
            let all_in_place =
                view.phones == RuleState::InPlace && view.workers == RuleState::InPlace;
            match &outcome {
                Elevated::Declined => DECLINED.to_owned(),
                Elevated::Failed(e) => format!("The administrator prompt could not be shown: {e}"),
                Elevated::Exited(_) if all_in_place => FIXED.to_owned(),
                Elevated::Exited(_) => NOT_ALL.to_owned(),
            }
        };
        tracing::info!(outcome = ?outcome, "Fix: the firewall rules were asked for");
        {
            let mut s = self.lock();
            s.fixing = false;
            s.message = Some(message);
        }
        Ok(self.view())
    }
}

/// The server program in the install folder (`refab-api.exe`).
#[derive(Clone, Debug)]
pub struct SystemFirewall {
    program: PathBuf,
}

impl SystemFirewall {
    /// Over the `refab-api` sidecar at `program`.
    pub fn new(program: impl Into<PathBuf>) -> SystemFirewall {
        SystemFirewall {
            program: program.into(),
        }
    }
}

#[cfg(windows)]
impl FirewallTool for SystemFirewall {
    fn status(&self) -> Result<FirewallStatus, String> {
        win::status(&self.program)
    }

    fn add_elevated(&self) -> Elevated {
        win::add_elevated(&self.program)
    }

    fn can_fix(&self) -> bool {
        true
    }
}

/// Off Windows (development): nothing is run, nothing can be checked.
#[cfg(not(windows))]
impl FirewallTool for SystemFirewall {
    fn status(&self) -> Result<FirewallStatus, String> {
        let _ = &self.program;
        Err("Windows Firewall is only on Windows".into())
    }

    fn add_elevated(&self) -> Elevated {
        Elevated::Failed("Windows Firewall is only on Windows".into())
    }

    fn can_fix(&self) -> bool {
        false
    }
}

#[cfg(windows)]
mod win {
    //! The sidecar's `firewall status`, and `firewall add` through
    //! `ShellExecuteExW` with the `runas` verb (Windows' administrator
    //! prompt). `unsafe_code` stays denied for the crate; only
    //! [`add_elevated`] allows it, each block with its reason.

    use std::os::windows::process::CommandExt as _;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::{Elevated, FirewallStatus, STATUS_TIMEOUT, parse_status};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// `<program> firewall status`, its one line of JSON.
    pub fn status(program: &Path) -> Result<FirewallStatus, String> {
        let mut child = Command::new(program)
            .args(["firewall", "status"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("cannot run the server program: {e}"))?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() > STATUS_TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("the firewall check took too long".into());
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                Err(e) => return Err(format!("the firewall check: {e}")),
            }
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("the firewall check: {e}"))?;
        if !out.status.success() {
            return Err(format!("the firewall check failed ({})", out.status));
        }
        parse_status(&String::from_utf8_lossy(&out.stdout))
    }

    /// `<program> firewall add` as administrator: Windows shows its prompt;
    /// waits for the program to end.
    #[allow(unsafe_code)]
    pub fn add_elevated(program: &Path) -> Elevated {
        use std::os::windows::ffi::OsStrExt as _;
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, INFINITE, WaitForSingleObject,
        };
        use windows_sys::Win32::UI::Shell::{
            SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

        let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() };
        let verb = wide("runas".as_ref());
        let file = wide(program.as_os_str());
        let params = wide("firewall add".as_ref());
        // SAFETY: a plain C struct; zeroed is its documented initial state.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_HIDE;
        // SAFETY: `info` is initialised, its size set, and the three strings
        // are NUL-terminated and outlive the call.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            // SAFETY: no argument; reads this thread's last error.
            let error = unsafe { GetLastError() };
            if error == ERROR_CANCELLED {
                return Elevated::Declined;
            }
            return Elevated::Failed(format!("Windows error {error}"));
        }
        if info.hProcess.is_null() {
            return Elevated::Failed("Windows gave no process to wait for".into());
        }
        let mut code = 1u32;
        // SAFETY: `hProcess` is the process ShellExecuteExW started (we asked
        // for it with SEE_MASK_NOCLOSEPROCESS) and is closed once, here.
        unsafe {
            WaitForSingleObject(info.hProcess, INFINITE);
            if GetExitCodeProcess(info.hProcess, &mut code) == 0 {
                code = 1;
            }
            CloseHandle(info.hProcess);
        }
        Elevated::Exited(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(group: RuleGroup, state: RuleState) -> RuleStatus {
        RuleStatus {
            name: format!("{group:?}"),
            group,
            state,
            problem: None,
        }
    }

    #[test]
    fn the_server_programs_line_is_read() {
        let line = r#"{"rules":[{"name":"Refab worker network block: workers\\python\\python.exe","group":"workers","state":"in_place","problem":null},{"name":"Refab phone access: refab-api.exe","group":"phones","state":"missing","problem":"Refab phone access: refab-api.exe: missing"}]}"#;
        let status = parse_status(&format!("\n{line}\n")).unwrap();
        assert_eq!(status.rules.len(), 2);
        assert_eq!(status.rules[1].group, RuleGroup::Phones);
        assert_eq!(status.rules[1].state, RuleState::Missing);
        assert_eq!(group_state(&status, RuleGroup::Phones), RuleState::Missing);
        assert_eq!(group_state(&status, RuleGroup::Workers), RuleState::InPlace);
        assert!(parse_status("").is_err());
        assert!(parse_status("not json").is_err());
    }

    #[test]
    fn a_group_is_in_place_only_when_every_rule_is() {
        let of = |states: &[RuleState]| FirewallStatus {
            rules: states
                .iter()
                .map(|s| rule(RuleGroup::Workers, *s))
                .collect(),
        };
        use RuleState::*;
        for (states, want) in [
            (vec![InPlace, InPlace], InPlace),
            (vec![InPlace, Missing], Missing),
            (vec![Missing, Wrong], Wrong),
            (vec![Wrong, Unchecked], Unchecked),
            (vec![], Unchecked),
        ] {
            assert_eq!(
                group_state(&of(&states), RuleGroup::Workers),
                want,
                "{states:?}"
            );
        }
        assert_eq!(
            group_state(&of(&[InPlace]), RuleGroup::Phones),
            Unchecked,
            "no rule of the group"
        );
    }

    #[test]
    fn off_windows_nothing_is_run_or_checkable() {
        #[cfg(not(windows))]
        {
            let tool = SystemFirewall::new("/nonexistent/refab-api");
            assert!(tool.status().is_err());
            assert!(!tool.can_fix());
            assert!(matches!(tool.add_elevated(), Elevated::Failed(_)));
        }
    }
}
