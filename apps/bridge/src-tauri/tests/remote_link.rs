//! R-03 (ADR-0055; `remote-link.md`, "The Windows app" and "Security
//! requirements"): **Reach from anywhere** in Phones & agents, its Windows
//! Firewall rule with one administrator prompt, a phone's **Remote access**
//! and **Disconnect**, and **Stop everything** turning the link off. All of
//! it the tray's own, behind a person's press; never a window route, a tool
//! or the Assistant.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use refab_bridge::channel::Ready;
use refab_bridge::firewall::{
    Elevated, Firewall, FirewallStatus, FirewallTool, REMOTE_DECLINED, REMOTE_NOT_ADDED,
    REMOTE_RULE_LEFT, RemoteRule,
};
use refab_bridge::http::{ApiError, Phone, TrayClient};
use refab_bridge::remote_link::{LinkServer, link_off_after_stop, port_of, switch};
use refab_bridge::window::activation::{Activation, ActivationGuard};
use refab_bridge::window::gateway::{WindowRequest, forward};
use refab_bridge::window::routes::ROUTES;
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};
use refab_bridge_core::protocol::{Secret, TokenKeySet};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// What happened, in order: the prompts and the server's requests.
type Log = Arc<Mutex<Vec<String>>>;

/// Windows Firewall, in memory: how the person answers the prompt.
struct FakeFirewall {
    log: Log,
    on_add: Elevated,
    on_remove: Elevated,
    windows: bool,
}

impl FirewallTool for FakeFirewall {
    fn status(&self) -> Result<FirewallStatus, String> {
        Ok(FirewallStatus {
            rules: vec![],
            public_network: false,
        })
    }
    fn add_elevated(&self) -> Elevated {
        self.log.lock().unwrap().push("firewall add".into());
        Elevated::Exited(0)
    }
    fn can_fix(&self) -> bool {
        self.windows
    }
    fn remote_rule_elevated(&self, change: RemoteRule) -> Elevated {
        self.log.lock().unwrap().push(format!("prompt {change:?}"));
        match change {
            RemoteRule::Add { .. } => self.on_add.clone(),
            RemoteRule::Remove => self.on_remove.clone(),
        }
    }
}

fn firewall(log: &Log, on_add: Elevated, on_remove: Elevated) -> Arc<Firewall> {
    Firewall::new(Arc::new(FakeFirewall {
        log: log.clone(),
        on_add,
        on_remove,
        windows: true,
    }))
}

/// The server's remote-link routes, in memory.
struct FakeServer {
    log: Log,
    status_body: String,
    set_status: u16,
}

impl FakeServer {
    fn new(log: &Log) -> FakeServer {
        FakeServer {
            log: log.clone(),
            status_body: r#"{"enabled":false,"port":47555,"addresses":[],"nat":"unknown","phones_connected":0}"#.into(),
            set_status: 200,
        }
    }
}

impl LinkServer for FakeServer {
    async fn read(&self) -> Result<(u16, Vec<u8>), ApiError> {
        self.log.lock().unwrap().push("GET /v1/remote-link".into());
        Ok((200, self.status_body.clone().into_bytes()))
    }
    async fn set(&self, enabled: bool) -> Result<(u16, Vec<u8>), ApiError> {
        self.log
            .lock()
            .unwrap()
            .push(format!("POST /v1/remote-link enabled={enabled}"));
        let body = format!(
            r#"{{"enabled":{enabled},"port":47555,"addresses":[],"nat":"unknown","phones_connected":0}}"#
        );
        Ok((self.set_status, body.into_bytes()))
    }
    fn holds_credential(&self, _bytes: &[u8]) -> bool {
        false
    }
}

fn log() -> Log {
    Arc::new(Mutex::new(Vec::new()))
}

fn seen(log: &Log) -> Vec<String> {
    log.lock().unwrap().clone()
}

/// On: the port from the server, the rule with one prompt, then the
/// server. The rule is for that port.
#[tokio::test(flavor = "multi_thread")]
async fn switch_on_adds_the_rule_then_turns_the_link_on() {
    let log = log();
    let fw = firewall(&log, Elevated::Exited(0), Elevated::Exited(0));
    let server = FakeServer::new(&log);
    let a = switch(&fw, Some(&server), true).await.unwrap();
    assert_eq!(a.status, 200);
    assert!(a.body.contains(r#""enabled":true"#));
    assert_eq!(a.note, None);
    assert_eq!(
        seen(&log),
        [
            "GET /v1/remote-link",
            "prompt Add { port: 47555 }",
            "POST /v1/remote-link enabled=true"
        ]
    );
    assert!(!fw.view().fixing, "the prompt is over");
}

/// Declined (or not added): nothing is sent to the server, the switch
/// stays off and says why.
#[tokio::test(flavor = "multi_thread")]
async fn switch_on_declined_prompt_leaves_it_off() {
    let log = log();
    let fw = firewall(&log, Elevated::Declined, Elevated::Exited(0));
    let e = switch(&fw, Some(&FakeServer::new(&log)), true)
        .await
        .unwrap_err();
    assert_eq!(e.code, "firewall_declined");
    assert_eq!(e.message, REMOTE_DECLINED);
    assert!(
        !seen(&log).iter().any(|l| l.starts_with("POST")),
        "{:?}",
        seen(&log)
    );

    let log2 = self::log();
    let fw = firewall(&log2, Elevated::Exited(1), Elevated::Exited(0));
    let e = switch(&fw, Some(&FakeServer::new(&log2)), true)
        .await
        .unwrap_err();
    assert_eq!(e.code, "firewall_not_added");
    assert_eq!(e.message, REMOTE_NOT_ADDED);
    assert!(!seen(&log2).iter().any(|l| l.starts_with("POST")));

    let log3 = self::log();
    let fw = firewall(
        &log3,
        Elevated::Failed("Windows error 2".into()),
        Elevated::Exited(0),
    );
    let e = switch(&fw, Some(&FakeServer::new(&log3)), true)
        .await
        .unwrap_err();
    assert_eq!(e.code, "firewall_not_added");
    assert!(e.message.contains("stays off"));
    assert!(!seen(&log3).iter().any(|l| l.starts_with("POST")));
}

/// Off: the link off first, then the rule removed with one prompt; a
/// declined prompt leaves the rule and says so, the link is off anyway.
#[tokio::test(flavor = "multi_thread")]
async fn switch_off_turns_the_link_off_then_removes_the_rule() {
    let log = log();
    let fw = firewall(&log, Elevated::Exited(0), Elevated::Exited(0));
    let a = switch(&fw, Some(&FakeServer::new(&log)), false)
        .await
        .unwrap();
    assert_eq!(a.status, 200);
    assert_eq!(a.note, None);
    assert_eq!(
        seen(&log),
        ["POST /v1/remote-link enabled=false", "prompt Remove"]
    );

    let log = self::log();
    let fw = firewall(&log, Elevated::Exited(0), Elevated::Declined);
    let a = switch(&fw, Some(&FakeServer::new(&log)), false)
        .await
        .unwrap();
    assert_eq!(a.status, 200);
    assert_eq!(a.note.as_deref(), Some(REMOTE_RULE_LEFT));

    // The server refused: the rule is left alone, the answer says why.
    let log = self::log();
    let fw = firewall(&log, Elevated::Exited(0), Elevated::Exited(0));
    let mut server = FakeServer::new(&log);
    server.set_status = 403;
    let a = switch(&fw, Some(&server), false).await.unwrap();
    assert_eq!(a.status, 403);
    assert_eq!(seen(&log), ["POST /v1/remote-link enabled=false"]);
}

/// Off Windows there is no firewall: no prompt, the server alone; with
/// the server down nothing happens.
#[tokio::test(flavor = "multi_thread")]
async fn switch_without_windows_firewall_or_server() {
    let log = log();
    let fw = Firewall::new(Arc::new(FakeFirewall {
        log: log.clone(),
        on_add: Elevated::Exited(0),
        on_remove: Elevated::Exited(0),
        windows: false,
    }));
    let a = switch(&fw, Some(&FakeServer::new(&log)), true)
        .await
        .unwrap();
    assert_eq!(a.status, 200);
    assert_eq!(seen(&log), ["POST /v1/remote-link enabled=true"]);

    let log = self::log();
    let fw = firewall(&log, Elevated::Exited(0), Elevated::Exited(0));
    let e = switch::<FakeServer>(&fw, None, true).await.unwrap_err();
    assert_eq!(e.code, "server_down");
    assert!(seen(&log).is_empty());
}

/// One administrator prompt at a time, shared with `Fix`.
#[tokio::test(flavor = "multi_thread")]
async fn one_prompt_at_a_time() {
    struct Slow(Arc<tokio::sync::Notify>, AtomicUsize);
    impl FirewallTool for Slow {
        fn status(&self) -> Result<FirewallStatus, String> {
            Ok(FirewallStatus {
                rules: vec![],
                public_network: false,
            })
        }
        fn add_elevated(&self) -> Elevated {
            Elevated::Exited(0)
        }
        fn can_fix(&self) -> bool {
            true
        }
        fn remote_rule_elevated(&self, _: RemoteRule) -> Elevated {
            self.1.fetch_add(1, Ordering::SeqCst);
            tokio::runtime::Handle::current().block_on(self.0.notified());
            Elevated::Exited(0)
        }
    }
    let gate = Arc::new(tokio::sync::Notify::new());
    let tool = Arc::new(Slow(gate.clone(), AtomicUsize::new(0)));
    let fw = Firewall::new(tool.clone());
    let first = {
        let fw = fw.clone();
        tokio::spawn(async move { fw.remote_rule(RemoteRule::Remove).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !fw.view().fixing {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        fw.remote_rule(RemoteRule::Remove).await.unwrap_err().code,
        "fix_running"
    );
    assert_eq!(fw.fix().await.unwrap_err().code, "fix_running");
    gate.notify_one();
    assert_eq!(first.await.unwrap().unwrap(), Elevated::Exited(0));
    assert_eq!(tool.1.load(Ordering::SeqCst), 1);
}

#[test]
fn the_status_port_is_read_from_either_shape() {
    assert_eq!(port_of(br#"{"enabled":true,"port":47102}"#), Some(47102));
    assert_eq!(port_of(br#"{"remote_link":{"port":50000}}"#), Some(50000));
    assert_eq!(port_of(br#"{"port":80}"#), None);
    assert_eq!(port_of(b"nonsense"), None);
}

/// The phone rows' link fields (assumed from the spec until R-01's server
/// lands): absent from an older server, they read as off.
#[test]
fn phone_rows_read_the_link_fields() {
    let old: Phone = serde_json::from_str(
        r#"{"phone_id":"phn_1","name":"Pixel","paired_at":"2026-12-01T09:00:00Z","last_seen":null}"#,
    )
    .unwrap();
    assert!(!old.link_key && !old.remote && !old.remote_lapsed && !old.connected_remotely);
    let new: Phone = serde_json::from_str(
        r#"{"phone_id":"phn_1","name":"Pixel","paired_at":"2026-12-01T09:00:00Z","last_seen":null,"link_key":true,"remote":true,"remote_lapsed":false,"connected_remotely":true}"#,
    )
    .unwrap();
    assert!(new.link_key && new.remote && new.connected_remotely);
}

// --- The tray's own commands, each behind its own press ------------------------

#[test]
fn remote_link_controls_are_tray_only_and_need_a_press() {
    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    let caps = read(&manifest_dir().join("capabilities/default.json"));
    for (c, call) in [
        ("set_remote_link", "commands::set_remote_link("),
        ("set_phone_remote", "commands::set_phone_remote("),
        (
            "disconnect_remote_phone",
            "commands::disconnect_remote_phone(",
        ),
    ] {
        assert!(COMMANDS.contains(&c), "{c}");
        assert!(PRESS_COMMANDS.contains(&c), "{c} acts without a press");
        assert!(
            caps.contains(&format!("\"allow-{}\"", c.replace('_', "-"))),
            "{c}"
        );
        let start = shell
            .find(&format!("async fn {c}("))
            .unwrap_or_else(|| panic!("the shell has {c}"));
        let body = &shell[start..start + shell[start..].find("\n}\n").unwrap()];
        let check = body
            .find(&format!("pressed(&guard, \"{c}\", activation.as_ref())?"))
            .unwrap_or_else(|| panic!("{c} checks its press"));
        let acts = body.find(call).unwrap_or_else(|| panic!("{c} acts"));
        assert!(check < acts, "{c} acts before its press");
        assert!(
            shell.contains(&format!("            {c},\n")),
            "{c} not registered"
        );
    }
    // The switch's command and the rule are only the shell's, through
    // `commands`: nothing else in the tray calls them.
    let src = manifest_dir().join("src");
    let mut stack = vec![src.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let rel = path
                .strip_prefix(&src)
                .unwrap()
                .display()
                .to_string()
                .replace('\\', "/");
            let text = read(&path);
            if text.contains("commands::set_remote_link(") {
                assert_eq!(rel, "shell/mod.rs");
            }
            if text.contains("remote_link::switch(") {
                assert_eq!(rel, "commands.rs");
            }
            if text.contains(".remote_rule(") {
                assert_eq!(rel, "remote_link.rs", "{rel} changes the remote rule");
            }
        }
    }
    // No window route changes the link, a phone's remote access or its
    // connections; the only remote-link route is the status read.
    for r in ROUTES {
        if r.pattern.contains("remote") {
            assert_eq!((r.method, r.pattern), ("GET", "/v1/remote-link"));
        }
    }
}

// --- Stop everything turns the link off ---------------------------------------

const CREDENTIAL: &str = "rft.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn recording_server() -> (SocketAddr, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let rec = log();
    let seen = rec.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut byte = [0u8; 1];
                while !buf.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    buf.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                let line = head.split("\r\n").next().unwrap_or_default().to_owned();
                let length = head
                    .split("\r\n")
                    .filter_map(|l| l.split_once(':'))
                    .find(|(n, _)| n.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0usize);
                let mut body = vec![0u8; length];
                let _ = socket.read_exact(&mut body).await;
                let path = line.split(' ').take(2).collect::<Vec<_>>().join(" ");
                seen.lock().unwrap().push(
                    format!("{path} {}", String::from_utf8_lossy(&body))
                        .trim()
                        .to_owned(),
                );
                let answer = r#"{"ok":true}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (addr, rec)
}

fn client_for(addr: SocketAddr) -> TrayClient {
    TrayClient::new(&Ready {
        loopback: addr,
        lan: None,
        cert_fingerprint: "0".repeat(64),
        tray_credential: Secret::new(CREDENTIAL.to_owned()),
        token_keys: TokenKeySet { keys: vec![] },
    })
}

fn press() -> Activation {
    static N: AtomicUsize = AtomicUsize::new(0);
    Activation {
        trusted: true,
        at_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
        nonce: format!("remote-press-{:08}", N.fetch_add(1, Ordering::SeqCst)),
    }
}

/// The window's Stop everything (and its card) is `POST /v1/kill-switch`
/// through `api`: once it is engaged the tray turns the link off too, with
/// its own credential and no prompt. Releasing does not turn it on.
#[tokio::test(flavor = "multi_thread")]
async fn stop_everything_turns_the_link_off() {
    let (addr, rec) = recording_server().await;
    let client = client_for(addr);
    let guard = ActivationGuard::new();
    let one = press();
    let a = forward(
        Some(&client),
        &guard,
        &WindowRequest {
            method: "POST".into(),
            path: "/v1/kill-switch".into(),
            body: Some("{}".into()),
        },
        Some(&one),
    )
    .await
    .unwrap();
    assert_eq!(a.status, 200);
    assert_eq!(
        seen(&rec),
        [
            "POST /v1/kill-switch {}",
            r#"POST /v1/remote-link {"enabled":false}"#
        ]
    );

    let two = press();
    forward(
        Some(&client),
        &guard,
        &WindowRequest {
            method: "POST".into(),
            path: "/v1/kill-switch/release".into(),
            body: Some("{}".into()),
        },
        Some(&two),
    )
    .await
    .unwrap();
    assert_eq!(seen(&rec).len(), 3, "{:?}", seen(&rec));

    // The tray menu's Stop everything goes through the same call.
    let commands = read(&manifest_dir().join("src/commands.rs"));
    let start = commands.find("pub async fn kill_switch(").unwrap();
    let body = &commands[start..start + commands[start..].find("\n}\n").unwrap()];
    assert!(body.contains("remote_link::link_off_after_stop(&client)"));

    // And the call itself is one POST with `enabled: false`.
    let (addr, rec) = recording_server().await;
    link_off_after_stop(&client_for(addr)).await;
    assert_eq!(seen(&rec), [r#"POST /v1/remote-link {"enabled":false}"#]);
}

/// The uninstaller removes the remote link's rule, by the name the tray
/// gives it, only when it is there, and never during an update.
#[test]
fn uninstall_removes_the_remote_rule() {
    let hooks = read(&manifest_dir().join("windows/hooks.nsh"));
    assert!(hooks.contains(&format!(
        "!define REFAB_REMOTE_RULE \"{}\"",
        refab_bridge::firewall::REMOTE_RULE_NAME
    )));
    let start = hooks.find("!macro NSIS_HOOK_PREUNINSTALL").unwrap();
    let body = &hooks[start..start + hooks[start..].find("!macroend").unwrap()];
    let guard = body.find("${If} $UpdateMode <> 1").unwrap();
    let check = body
        .find("Get-NetFirewallRule -DisplayName '${REFAB_REMOTE_RULE}'")
        .expect("the rule is looked for first");
    let remove = body
        .find("ExecShellWait \"runas\" \"${REFAB_POWERSHELL}\"")
        .expect("removed as administrator");
    assert!(guard < check && check < remove, "{body}");
    assert!(body[remove..].contains("Remove-NetFirewallRule -DisplayName '${REFAB_REMOTE_RULE}'"));
    // The installer adds it only through the server program's `firewall
    // add`, never by name here (W-09).
    let post = hooks.find("!macro NSIS_HOOK_POSTINSTALL").unwrap();
    let post_body = &hooks[post..post + hooks[post..].find("!macroend").unwrap()];
    assert!(!post_body.contains("REFAB_REMOTE_RULE"));
}

/// W-09: the installer's one elevated step adds the remote link's rule
/// with the others (`refab-api firewall add`), after `firewall check`
/// found the phones' or workers' rules missing.
#[test]
fn installer_adds_the_remote_rule_with_the_others() {
    let hooks = read(&manifest_dir().join("windows/hooks.nsh"));
    let post = hooks.find("!macro NSIS_HOOK_POSTINSTALL").unwrap();
    let body = &hooks[post..post + hooks[post..].find("!macroend").unwrap()];
    let check = body.find("firewall check").expect("checked first");
    let add = body
        .find(r#"ExecShellWait "runas" "$INSTDIR\refab-api.exe" "firewall add""#)
        .expect("one elevated add");
    assert!(check < add, "{body}");
    assert_eq!(body.matches("runas").count(), 1, "one prompt");
    assert!(hooks[..post].contains("remote link's inbound UDP rule included"));
}

/// W-09: with the installer's rule in place, `Reach from anywhere` turns
/// the link on without a prompt; off still removes it.
#[tokio::test(flavor = "multi_thread")]
async fn switch_on_skips_the_prompt_when_the_install_rule_is_in_place() {
    use refab_bridge::firewall::{REMOTE_RULE_NAME, RuleGroup, RuleState, RuleStatus};
    struct Installed(Log);
    impl FirewallTool for Installed {
        fn status(&self) -> Result<FirewallStatus, String> {
            Ok(FirewallStatus {
                rules: vec![RuleStatus {
                    name: REMOTE_RULE_NAME.into(),
                    group: RuleGroup::Remote,
                    state: RuleState::InPlace,
                    problem: None,
                }],
                public_network: false,
            })
        }
        fn add_elevated(&self) -> Elevated {
            self.0.lock().unwrap().push("firewall add".into());
            Elevated::Exited(0)
        }
        fn can_fix(&self) -> bool {
            true
        }
        fn remote_rule_elevated(&self, change: RemoteRule) -> Elevated {
            self.0.lock().unwrap().push(format!("prompt {change:?}"));
            Elevated::Exited(0)
        }
    }
    let log = log();
    let fw = Firewall::new(Arc::new(Installed(log.clone())));
    fw.refresh().await;
    assert_eq!(fw.view().remote, RuleState::InPlace);
    let server = FakeServer::new(&log);
    let a = switch(&fw, Some(&server), true).await.unwrap();
    assert_eq!(a.status, 200);
    assert_eq!(seen(&log), ["POST /v1/remote-link enabled=true"]);
    let a = switch(&fw, Some(&server), false).await.unwrap();
    assert_eq!(a.status, 200);
    assert_eq!(
        seen(&log)[1..],
        ["POST /v1/remote-link enabled=false", "prompt Remove"]
    );
}
