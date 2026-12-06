//! G-03 (ADR-0048): the firewall's state in the tray's status, and `Fix`,
//! against a stand-in for the server program. `Fix` is a tray command with
//! the press of its own button; nothing else reaches it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_bridge::firewall::{
    DECLINED, Elevated, FIXED, Firewall, FirewallStatus, FirewallTool, NOT_ALL, RuleGroup,
    RuleState, RuleStatus,
};
use refab_bridge::window::routes::ROUTES;
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &std::path::Path) -> String {
    // Windows checkouts may have CRLF line ends; the checks below look for "\n}\n".
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

fn rule(name: &str, group: RuleGroup, state: RuleState) -> RuleStatus {
    RuleStatus {
        name: name.into(),
        group,
        state,
        problem: (state != RuleState::InPlace).then(|| format!("{name}: missing")),
    }
}

fn status(phones: RuleState, workers: RuleState) -> FirewallStatus {
    FirewallStatus {
        rules: vec![
            rule(
                r"Refab worker network block: workers\python\python.exe",
                RuleGroup::Workers,
                workers,
            ),
            rule(
                "Refab phone access: refab-api.exe",
                RuleGroup::Phones,
                phones,
            ),
        ],
        public_network: false,
    }
}

/// The server program, in memory: its status, and what the elevated `add`
/// does (the person allows or declines the prompt).
struct FakeTool {
    now: Mutex<FirewallStatus>,
    on_add: Mutex<Elevated>,
    adds: AtomicUsize,
    wait: Option<Arc<tokio::sync::Notify>>,
}

impl FakeTool {
    fn new(now: FirewallStatus, on_add: Elevated) -> Arc<FakeTool> {
        Arc::new(FakeTool {
            now: Mutex::new(now),
            on_add: Mutex::new(on_add),
            adds: AtomicUsize::new(0),
            wait: None,
        })
    }
}

impl FirewallTool for FakeTool {
    fn status(&self) -> Result<FirewallStatus, String> {
        Ok(self.now.lock().unwrap().clone())
    }

    fn add_elevated(&self) -> Elevated {
        self.adds.fetch_add(1, Ordering::SeqCst);
        if let Some(wait) = &self.wait {
            // The person takes their time with the prompt.
            tokio::runtime::Handle::current().block_on(wait.notified());
        }
        let outcome = self.on_add.lock().unwrap().clone();
        if outcome == Elevated::Exited(0) {
            *self.now.lock().unwrap() = status(RuleState::InPlace, RuleState::InPlace);
        }
        outcome
    }

    fn can_fix(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn firewall_view_shows_each_group() {
    let tool = FakeTool::new(
        status(RuleState::Missing, RuleState::InPlace),
        Elevated::Exited(0),
    );
    let fw = Firewall::new(tool.clone());
    // Nothing read yet: `Checking`.
    let v = fw.view();
    assert!(!v.checked);
    assert_eq!(v.phones, RuleState::Unchecked);
    fw.refresh().await;
    let v = fw.view();
    assert!(v.checked && v.can_fix && !v.fixing);
    assert_eq!(v.phones, RuleState::Missing);
    assert_eq!(v.workers, RuleState::InPlace);
    assert_eq!(v.rules.len(), 2);
    assert_eq!(v.message, None);
    // The window's JSON: snake_case states, no path.
    let json = serde_json::to_value(&v).unwrap();
    assert_eq!(json["phones"], "missing");
    assert_eq!(json["workers"], "in_place");
    assert!(!json.to_string().contains(":\\\\"), "{json}");
    assert_eq!(json["public_network"], false);
}

/// A Public network reaches the window (desktop-app.md, Home › This PC):
/// every rule in place, and still phones can't connect.
#[tokio::test]
async fn a_public_network_reaches_the_window() {
    let mut now = status(RuleState::InPlace, RuleState::InPlace);
    now.public_network = true;
    let fw = Firewall::new(FakeTool::new(now, Elevated::Exited(0)));
    assert!(!fw.view().public_network, "not read yet");
    fw.refresh().await;
    let v = fw.view();
    assert!(v.public_network);
    assert_eq!(v.phones, RuleState::InPlace);
    assert_eq!(serde_json::to_value(&v).unwrap()["public_network"], true);
}

/// `Fix` (ADR-0048): the elevated `add` once, then the rules read again;
/// what happened in words; one at a time.
#[tokio::test(flavor = "multi_thread")]
async fn fix_adds_the_rules_and_reads_them_again() {
    // Allowed: every rule in place.
    let tool = FakeTool::new(
        status(RuleState::Missing, RuleState::Missing),
        Elevated::Exited(0),
    );
    let fw = Firewall::new(tool.clone());
    fw.refresh().await;
    let v = fw.fix().await.unwrap();
    assert_eq!(tool.adds.load(Ordering::SeqCst), 1);
    assert_eq!(v.phones, RuleState::InPlace);
    assert_eq!(v.workers, RuleState::InPlace);
    assert!(!v.fixing);
    assert_eq!(v.message.as_deref(), Some(FIXED));

    // Declined: nothing changed, and the window says so.
    let tool = FakeTool::new(
        status(RuleState::Missing, RuleState::InPlace),
        Elevated::Declined,
    );
    let fw = Firewall::new(tool.clone());
    let v = fw.fix().await.unwrap();
    assert_eq!(v.phones, RuleState::Missing);
    assert_eq!(v.message.as_deref(), Some(DECLINED));

    // It ran, but the rules are still not all there.
    let tool = FakeTool::new(
        status(RuleState::Wrong, RuleState::InPlace),
        Elevated::Exited(1),
    );
    let fw = Firewall::new(tool.clone());
    let v = fw.fix().await.unwrap();
    assert_eq!(v.phones, RuleState::Wrong);
    assert_eq!(v.message.as_deref(), Some(NOT_ALL));

    // Could not start.
    let tool = FakeTool::new(
        status(RuleState::Missing, RuleState::InPlace),
        Elevated::Failed("Windows error 2".into()),
    );
    let fw = Firewall::new(tool);
    let v = fw.fix().await.unwrap();
    assert!(v.message.unwrap().contains("could not be shown"));

    // One at a time: while the prompt is up, a second `Fix` is refused.
    let gate = Arc::new(tokio::sync::Notify::new());
    let tool = Arc::new(FakeTool {
        now: Mutex::new(status(RuleState::Missing, RuleState::InPlace)),
        on_add: Mutex::new(Elevated::Exited(0)),
        adds: AtomicUsize::new(0),
        wait: Some(gate.clone()),
    });
    let fw = Firewall::new(tool.clone());
    let first = {
        let fw = fw.clone();
        tokio::spawn(async move { fw.fix().await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fw.view().fixing {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the first Fix started");
    let e = fw.fix().await.unwrap_err();
    assert_eq!(e.code, "fix_running");
    gate.notify_one();
    let v = first.await.unwrap().unwrap();
    assert_eq!(v.phones, RuleState::InPlace);
    assert_eq!(tool.adds.load(Ordering::SeqCst), 1);
}

/// Off Windows there is nothing to fix: refused, nothing run.
#[tokio::test]
async fn fix_is_refused_where_there_is_no_windows_firewall() {
    struct NoFirewall(AtomicUsize);
    impl FirewallTool for NoFirewall {
        fn status(&self) -> Result<FirewallStatus, String> {
            Err("Windows Firewall is only on Windows".into())
        }
        fn add_elevated(&self) -> Elevated {
            self.0.fetch_add(1, Ordering::SeqCst);
            Elevated::Exited(0)
        }
        fn can_fix(&self) -> bool {
            false
        }
    }
    let tool = Arc::new(NoFirewall(AtomicUsize::new(0)));
    let fw = Firewall::new(tool.clone());
    fw.refresh().await;
    let v = fw.view();
    assert!(v.checked && !v.can_fix);
    assert_eq!(v.phones, RuleState::Unchecked);
    assert_eq!(fw.fix().await.unwrap_err().code, "not_available");
    assert_eq!(tool.0.load(Ordering::SeqCst), 0);
}

/// `Fix` is a tray command that acts: listed, allowed, registered, and it
/// checks the press of its own button before it runs anything. No window
/// route reaches it (it has none), and only the shell calls it.
#[test]
fn fix_needs_a_press() {
    assert!(COMMANDS.contains(&"fix_firewall"));
    assert!(
        PRESS_COMMANDS.contains(&"fix_firewall"),
        "fix_firewall acts without a press"
    );
    let caps = read(&manifest_dir().join("capabilities/default.json"));
    assert!(caps.contains("\"allow-fix-firewall\""));

    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    let start = shell
        .find("async fn fix_firewall(")
        .expect("the shell has fix_firewall");
    let body = &shell[start..start + shell[start..].find("\n}\n").unwrap()];
    let check = body
        .find("pressed(&guard, \"fix_firewall\", activation.as_ref())?")
        .expect("fix_firewall checks its own press");
    let acts = body
        .find("commands::fix_firewall(")
        .expect("fix_firewall runs the fix");
    assert!(check < acts, "fix_firewall acts before its press");
    assert!(
        shell.contains("            fix_firewall,\n"),
        "not registered"
    );

    // Only the shell's command calls `fix`, through `commands::fix_firewall`.
    let src = manifest_dir().join("src");
    let mut callers = Vec::new();
    let mut stack = vec![src.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = read(&path);
                let rel = path
                    .strip_prefix(&src)
                    .unwrap()
                    .display()
                    .to_string()
                    .replace('\\', "/");
                if text.contains("commands::fix_firewall(") {
                    callers.push(rel.clone());
                }
                if text.contains(".fix().await") && rel != "commands.rs" {
                    panic!("{rel} runs Fix outside its command");
                }
            }
        }
    }
    assert_eq!(callers, vec!["shell/mod.rs".to_owned()]);

    // The firewall is never a window route.
    for r in ROUTES {
        assert!(
            !r.pattern.contains("firewall"),
            "{} {} is a window route",
            r.method,
            r.pattern
        );
    }
}

/// The listener's port the server's rule allows is the port the tray
/// gives the listener (ADR-0048).
#[test]
fn the_rule_port_is_the_listeners_port() {
    let listen = read(&manifest_dir().join("../../../services/api/src/listen/mod.rs"));
    assert!(listen.contains(&format!(
        "pub const DEFAULT_LAN_PORT: u16 = {};",
        refab_bridge::lan::LAN_PORT
    )));
}
