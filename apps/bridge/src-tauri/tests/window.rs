//! The Windows app's window (W-03; `desktop-app.md`, ADR-0035): the
//! commands it may call, the press behind the ones that act, its one way to
//! the server, the content security policy, and what closing and quitting
//! do.

mod support;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use refab_bridge::channel::Ready;
use refab_bridge::http::TrayClient;
use refab_bridge::supervisor::Supervisor;
use refab_bridge::window::activation::{Activation, ActivationGuard};
use refab_bridge::window::gateway::{WindowRequest, add_network_printer, forward};
use refab_bridge::window::lifecycle::{
    self, Closed, QuitAsked, QuitQuestion, WindowControl, active_names, is_active,
};
use refab_bridge::window::routes::{Access, ROUTES};
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};
use refab_bridge::{Host, HostConfig, host::NoNotifier};
use refab_bridge_core::protocol::events::{
    Heater, LocalSettings, PauseReason, PrinterSnapshot, PrinterState, StateSnapshot, Telemetry,
    TempReading,
};
use refab_bridge_core::protocol::{PrinterId, Secret, TokenKeySet};
use serde_json::Value;
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const CREDENTIAL: &str = "rft.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_root() -> PathBuf {
    manifest_dir().join("../../..")
}

/// A source file's text with `\n` line ends: a Windows checkout has
/// `\r\n`, and the scans below look for `\n}\n`.
fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

static NONCES: AtomicUsize = AtomicUsize::new(0);

/// A fresh press of a control, as the window sends it.
fn press() -> Activation {
    Activation {
        trusted: true,
        at_ms: now_ms(),
        nonce: format!("test-press-{:08}", NONCES.fetch_add(1, Ordering::SeqCst)),
    }
}

/// A tiny stand-in for the server: records every request line and its
/// `Authorization`, answers `/v1/echo-auth`-like paths with the header it
/// got (a server that leaks), and everything else with `{"ok": true}`.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<Seen>>>);

/// A request line and its `Authorization`.
type Seen = (String, Option<String>);

impl Recorder {
    fn requests(&self) -> Vec<Seen> {
        self.0.lock().unwrap().clone()
    }
}

async fn test_server(leak_on: &'static str) -> (SocketAddr, Recorder) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let rec = Recorder::default();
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
                let mut lines = head.split("\r\n");
                let line = lines.next().unwrap_or_default().to_owned();
                let mut auth = None;
                let mut length = 0usize;
                for l in lines {
                    if let Some((n, v)) = l.split_once(':') {
                        match n.trim().to_ascii_lowercase().as_str() {
                            "authorization" => auth = Some(v.trim().to_owned()),
                            "content-length" => length = v.trim().parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
                let mut body = vec![0u8; length];
                let _ = socket.read_exact(&mut body).await;
                seen.0.lock().unwrap().push((line.clone(), auth.clone()));
                let answer = if line.contains(leak_on) {
                    serde_json::json!({ "printers": [], "debug": auth })
                } else {
                    serde_json::json!({ "ok": true })
                }
                .to_string();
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

fn request(method: &str, path: &str, body: Option<&str>) -> WindowRequest {
    WindowRequest {
        method: method.into(),
        path: path.into(),
        body: body.map(str::to_owned),
    }
}

/// A concrete path for a route pattern.
fn concrete(pattern: &str) -> String {
    pattern
        .split('/')
        .map(|s| {
            if s.starts_with('{') {
                "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W"
            } else {
                s
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

// --- The credential stays in Rust --------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn tray_credential_never_reaches_webview() {
    // 1. The gateway: the credential goes to the server on every request,
    //    and never comes back to the window, even from a server that
    //    echoes it.
    let (addr, rec) = test_server("/v1/printers ").await;
    let client = client_for(addr);
    let guard = ActivationGuard::new();
    let mut payloads = Vec::new();
    for route in ROUTES {
        let path = concrete(route.pattern);
        let body = (route.access == Access::Press).then_some("{}");
        let act = (route.access == Access::Press).then(press);
        match forward(
            Some(&client),
            &guard,
            &request(route.method, &path, body),
            act.as_ref(),
        )
        .await
        {
            Ok(answer) => payloads.push(serde_json::to_string(&answer).unwrap()),
            Err(e) => {
                assert_eq!(route.pattern, "/v1/printers", "{e:?}");
                assert_eq!(e.code, "bad_answer");
                payloads.push(serde_json::to_string(&e).unwrap());
            }
        }
    }
    let requests = rec.requests();
    // One each, and `POST /v1/remote-link {enabled: false}` after the kill
    // switch: Stop everything also turns the remote link off (R-03).
    assert_eq!(requests.len(), ROUTES.len() + 1);
    assert_eq!(
        requests
            .iter()
            .filter(|(l, _)| l.starts_with("POST /v1/remote-link "))
            .count(),
        1
    );
    for (line, auth) in &requests {
        assert_eq!(
            auth.as_deref(),
            Some(format!("Bearer {CREDENTIAL}").as_str()),
            "{line}"
        );
    }
    let random = CREDENTIAL.trim_start_matches("rft.");
    for p in &payloads {
        assert!(
            !p.contains(random),
            "the credential reached the window: {p}"
        );
    }

    // 2. The window cannot name a header, an address or a credential: the
    //    request has a method, a path and a body, nothing else.
    let with_header = serde_json::json!({
        "method": "GET", "path": "/v1/printers",
        "headers": {"Authorization": "Bearer something"}
    });
    assert!(serde_json::from_value::<WindowRequest>(with_header).is_err());
    let elsewhere = request("GET", "http://203.0.113.5/v1/printers", None);
    let refused = forward(Some(&client), &guard, &elsewhere, None)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "not_allowed");

    // 3. An IPC payload scan of the tray's own commands on a running
    //    install: every answer the window can read, serialized as Tauri
    //    sends it, holds neither the credential nor its random part.
    let dir = tempfile::tempdir().unwrap();
    let mut config = HostConfig::for_install(dir.path(), fake_server());
    config.listen_addr = SocketAddr::from(([127, 0, 0, 1], 0));
    config.timing = fast();
    let host = Host::start(config, Arc::new(NoNotifier)).await.unwrap();
    let session = generation(host.supervisor(), 1).await;
    let credential = session.ready.tray_credential.expose().to_owned();
    let secret_part = credential.rsplit('.').next().unwrap().to_owned();
    let mut ipc: Vec<String> = vec![
        serde_json::to_string(&refab_bridge::commands::status(&host)).unwrap(),
        serde_json::to_string(&refab_bridge::commands::printers(&host).await).unwrap(),
        serde_json::to_string(
            &refab_bridge::commands::phones(&host)
                .await
                .map_err(|e| e.code),
        )
        .unwrap(),
        serde_json::to_string(
            &refab_bridge::commands::grants(&host)
                .await
                .map_err(|e| e.code),
        )
        .unwrap(),
        serde_json::to_string(&refab_bridge::commands::window_settings(&host)).unwrap(),
        serde_json::to_string(&refab_bridge::commands::logs(&host, 2000)).unwrap(),
    ];
    let client = host.client();
    for route in ROUTES {
        let path = concrete(route.pattern);
        let body = (route.access == Access::Press).then_some("{}");
        let act = (route.access == Access::Press).then(press);
        let answer = forward(
            client.as_ref(),
            &guard,
            &request(route.method, &path, body),
            act.as_ref(),
        )
        .await;
        ipc.push(match answer {
            Ok(a) => serde_json::to_string(&a).unwrap(),
            Err(e) => serde_json::to_string(&e).unwrap(),
        });
    }
    for p in &ipc {
        assert!(
            !p.contains(&secret_part),
            "the credential reached the window: {p}"
        );
    }
    host.shutdown().await;
}

/// A stand-in server for adding a network printer: keeps every body it got
/// and answers `/v1/printers` with `answer(body)`.
async fn key_server(echo: bool) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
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
                let head = String::from_utf8_lossy(&buf).to_ascii_lowercase();
                let length = head
                    .split("\r\n")
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0usize);
                let mut body = vec![0u8; length];
                let _ = socket.read_exact(&mut body).await;
                let body = String::from_utf8_lossy(&body).into_owned();
                seen.lock().unwrap().push(body.clone());
                let answer = if echo {
                    // A server that leaks what it was sent.
                    serde_json::json!({ "printer": {"printer_id": "prn_x"}, "debug": body })
                } else {
                    serde_json::json!({ "printer": {"printer_id": "prn_x", "name": "Voron"} })
                }
                .to_string();
                let reply = format!(
                    "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (addr, bodies)
}

#[tokio::test(flavor = "multi_thread")]
async fn network_key_never_reaches_the_web_view() {
    const KEY: &str = "moonraker-key-0f3c9a7d2b";
    let add = r#"{"device_id":"dev_01PC","name":"Voron","driver":"moonraker","connection":{"kind":"network","host":"192.168.1.50","port":7125},"discovery_key":"net:moonraker:192.168.1.50:7125"}"#;
    let guard = ActivationGuard::new();

    // 1. The generic gateway refuses any body that carries a key, and sends
    //    nothing: the key has its own field and its own command.
    let (addr, bodies) = key_server(false).await;
    let client = client_for(addr);
    let with_key = add.replacen('{', &format!(r#"{{"access_code":"{KEY}","#), 1);
    for path in ["/v1/printers", "/v1/printers/probe"] {
        let refused = forward(
            Some(&client),
            &guard,
            &request("POST", path, Some(&with_key)),
            Some(&press()),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "bad_request", "{path}");
        assert!(!serde_json::to_string(&refused).unwrap().contains(KEY));
    }
    assert!(bodies.lock().unwrap().is_empty(), "nothing was sent");

    // 2. The secret field's command (its press is checked in the shell:
    //    `human_only_commands_refuse_without_activation`): refused for a
    //    request that is not a network printer or already holds a key.
    assert!(PRESS_COMMANDS.contains(&"add_network_printer"));
    let key = Secret::new(KEY.to_owned());
    let usb = r#"{"device_id":"dev_01PC","name":"Ender","driver":"marlin","connection":{"kind":"usb","port":"COM3","baud":115200}}"#;
    for bad in [usb, with_key.as_str(), "[]", "not json"] {
        let refused = add_network_printer(Some(&client), bad, &key)
            .await
            .unwrap_err();
        assert_eq!(refused.code, "bad_request", "{bad}");
    }
    for bad_key in ["", "two words", &"k".repeat(257)] {
        let refused = add_network_printer(Some(&client), add, &Secret::new(bad_key.to_owned()))
            .await
            .unwrap_err();
        assert_eq!(refused.code, "bad_request");
    }
    assert!(bodies.lock().unwrap().is_empty(), "nothing was sent");

    // 3. With a press: the key goes to the server once, inside the add; the
    //    answer the web view reads does not hold it.
    let answer = add_network_printer(Some(&client), add, &key).await.unwrap();
    assert_eq!(answer.status, 201);
    assert!(!serde_json::to_string(&answer).unwrap().contains(KEY));
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    let sent: Value = serde_json::from_str(&sent[0]).unwrap();
    assert_eq!(sent["access_code"], KEY);
    assert_eq!(sent["connection"]["host"], "192.168.1.50");

    // 4. A server that echoes the key: its answer is withheld.
    let (addr, _) = key_server(true).await;
    let leaky = client_for(addr);
    let withheld = add_network_printer(Some(&leaky), add, &key)
        .await
        .unwrap_err();
    assert_eq!(withheld.code, "bad_answer");
    assert!(!serde_json::to_string(&withheld).unwrap().contains(KEY));

    // 5. The window's own source sends the key only through this command.
    let api = read(&repo_root().join("apps/bridge/ui/src/api.ts"));
    assert!(api.contains(r#"acting("add_network_printer""#));
    let server = read(&repo_root().join("apps/bridge/ui/src/server.ts"));
    assert!(
        !server.contains("access_code"),
        "the window's API client never sends a key"
    );
}

// --- The press behind every command that acts -------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn human_only_commands_refuse_without_activation() {
    // The commands the done-when names, each a command or a route that
    // needs its own press.
    for c in ["stop_printer", "set_allow_auto_approve", "remove_phone"] {
        assert!(PRESS_COMMANDS.contains(&c), "{c}");
    }
    for (method, pattern) in [
        ("POST", "/v1/kill-switch"),
        ("POST", "/v1/kill-switch/release"),
        ("POST", "/v1/jobs/{job_id}/approve"),
        ("POST", "/v1/jobs/{job_id}/deny"),
        ("POST", "/v1/jobs/{job_id}/cancel"),
        ("POST", "/v1/jobs/{job_id}/bed-clear"),
        ("POST", "/v1/jobs/{job_id}/resume"),
        ("DELETE", "/v1/printers/{printer_id}"),
        ("PATCH", "/v1/settings/printer/{printer_id}"),
    ] {
        let r = ROUTES
            .iter()
            .find(|r| r.method == method && r.pattern == pattern)
            .unwrap_or_else(|| panic!("{method} {pattern} is not a window route"));
        assert_eq!(r.access, Access::Press, "{pattern}");
        assert!(r.human_only, "{pattern}");
    }

    // Each command that acts checks the press first, in the shell.
    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    for c in PRESS_COMMANDS {
        let start = shell
            .find(&format!("async fn {c}("))
            .unwrap_or_else(|| panic!("no command {c} in the shell"));
        let body = &shell[start..];
        let end = body[1..]
            .find("#[tauri::command]")
            .map_or(body.len(), |e| e + 1);
        let body = &body[..end];
        let check = body
            .find(&format!("pressed(&guard, \"{c}\", activation.as_ref())?"))
            .unwrap_or_else(|| panic!("{c} does not check the press"));
        let call = ["commands::", "desk::", "clipboard::", "Command::new"]
            .iter()
            .filter_map(|w| body.find(w))
            .min()
            .unwrap_or(body.len());
        let quit = body.find(".quit()").unwrap_or(body.len());
        let launcher = body.find("autolaunch()").unwrap_or(body.len());
        assert!(
            check < call.min(quit).min(launcher),
            "{c} acts before checking the press"
        );
    }
    // No command outside the list takes a press it ignores, and every
    // command that acts is in the list.
    for c in COMMANDS {
        let takes = shell.contains(&format!("pressed(&guard, \"{c}\""));
        assert_eq!(takes, PRESS_COMMANDS.contains(c), "{c}");
    }

    // Through the gateway: without a press, with an untrusted one, a stale
    // one or one used before, nothing reaches the server.
    let (addr, rec) = test_server("never").await;
    let client = client_for(addr);
    let guard = ActivationGuard::new();
    let mut untrusted = press();
    untrusted.trusted = false;
    let mut stale = press();
    stale.at_ms -= 10_000;
    for route in ROUTES.iter().filter(|r| r.access == Access::Press) {
        let req = request(route.method, &concrete(route.pattern), Some("{}"));
        for bad in [None, Some(&untrusted), Some(&stale)] {
            let e = forward(Some(&client), &guard, &req, bad).await.unwrap_err();
            assert_eq!(e.code, "not_user_activated", "{}", route.pattern);
        }
    }
    assert!(
        rec.requests().is_empty(),
        "a request without a press got through"
    );
    // One press, one request.
    let one = press();
    let req = request("POST", "/v1/kill-switch", Some("{}"));
    assert_eq!(
        forward(Some(&client), &guard, &req, Some(&one))
            .await
            .unwrap()
            .status,
        200
    );
    let again = forward(Some(&client), &guard, &req, Some(&one))
        .await
        .unwrap_err();
    assert_eq!(again.code, "not_user_activated");
    // The kill switch once, and the tray's own `POST /v1/remote-link
    // {enabled: false}` after it (Stop everything turns the link off, R-03).
    let lines: Vec<String> = rec.requests().into_iter().map(|(l, _)| l).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("POST /v1/kill-switch "));
    assert!(lines[1].starts_with("POST /v1/remote-link "));
    // Reads need no press.
    let read_req = request("GET", "/v1/kill-switch", None);
    assert_eq!(
        forward(Some(&client), &guard, &read_req, None)
            .await
            .unwrap()
            .status,
        200
    );
}

/// The "Allow auto-approve" tick is live (M2-06) and only a person's own
/// click changes it: the command is a press command, checked in the shell
/// before it acts, and the guard refuses no press, an untrusted, stale or
/// reused one.
#[test]
fn allow_auto_approve_tick_needs_a_click() {
    const { assert!(refab_bridge::commands::AUTO_APPROVE_AVAILABLE) };
    assert!(PRESS_COMMANDS.contains(&"set_allow_auto_approve"));
    let guard = ActivationGuard::new();
    let mut untrusted = press();
    untrusted.trusted = false;
    let mut stale = press();
    stale.at_ms -= 10_000;
    for bad in [None, Some(&untrusted), Some(&stale)] {
        let e = guard.require("set_allow_auto_approve", bad).unwrap_err();
        assert_eq!(e.code, "not_user_activated");
    }
    let one = press();
    guard.require("set_allow_auto_approve", Some(&one)).unwrap();
    assert!(guard.require("set_allow_auto_approve", Some(&one)).is_err());
    // No agent path reaches it: it is a tray command, never a window route
    // or a server route.
    assert!(!ROUTES.iter().any(|r| r.pattern.contains("allow")));
}

/// Phones & agents is tray-only (desktop-app.md; W-04): pairing, phones and
/// grants are the tray's own commands, each with its own press; no window
/// route reaches them, nor a secret; the set-up text's values come from the
/// tray (`install_info`, a read with no secret) and its `Copy` is a press.
#[tokio::test]
async fn phones_and_grants_tray_only() {
    for c in [
        "enable_phone_access",
        "remove_phone",
        "rename_phone",
        "create_grant",
        "revoke_grant",
        "copy_secret_text",
        "set_model_api_key",
        "set_openai_compatible_api_key",
        "remove_model_api_key",
    ] {
        assert!(COMMANDS.contains(&c), "{c}");
        assert!(PRESS_COMMANDS.contains(&c), "{c} acts without a press");
    }
    for c in ["phones", "grants", "pairing_qr", "install_info"] {
        assert!(COMMANDS.contains(&c), "{c}");
        assert!(!PRESS_COMMANDS.contains(&c), "{c}");
    }
    // W-10 (ADR-0059): no `Add to Claude Desktop` and no `New token`.
    for c in ["add_to_claude_desktop", "rotate_grant_token"] {
        assert!(!COMMANDS.contains(&c), "{c} is still a command");
        assert!(!PRESS_COMMANDS.contains(&c), "{c}");
    }
    // The agent access level is a press of its own option through `api`,
    // a human-only route (an agent gets `403 human_only`).
    let put = refab_bridge::window::routes::find("PUT", "/v1/agents/access").unwrap();
    assert!(put.human_only);
    assert_eq!(put.access, refab_bridge::window::routes::Access::Press);
    let get = refab_bridge::window::routes::find("GET", "/v1/agents/access").unwrap();
    assert_eq!(get.access, refab_bridge::window::routes::Access::Read);
    // No window route reaches pairing, phones, grants or secrets, whatever
    // the method.
    for r in ROUTES {
        for p in [
            "/v1/pairing",
            "/v1/phones",
            "/v1/grants",
            "/v1/secrets",
            "/devices/pair",
        ] {
            assert!(
                !r.pattern.starts_with(p),
                "{} {} is a window route",
                r.method,
                r.pattern
            );
        }
    }
    let (addr, rec) = test_server("never").await;
    let client = client_for(addr);
    let guard = ActivationGuard::new();
    for (method, path) in [
        ("GET", "/v1/grants"),
        ("POST", "/v1/grants"),
        ("POST", "/v1/grants/agt_1/token"),
        ("DELETE", "/v1/grants/agt_1"),
        // Claude on this PC's local grant (W-08): the tray's own switch.
        ("GET", "/v1/grants/local"),
        ("POST", "/v1/grants/local"),
        ("DELETE", "/v1/grants/local"),
        ("GET", "/v1/phones"),
        ("DELETE", "/v1/phones/phn_1"),
        ("POST", "/v1/pairing/qr"),
        ("PUT", "/v1/secrets/model-api-key"),
        ("PUT", "/v1/secrets/openai-compatible-api-key"),
        ("DELETE", "/v1/secrets/model-api-key"),
    ] {
        let one = press();
        let e = forward(
            Some(&client),
            &guard,
            &request(method, path, Some("{}")),
            Some(&one),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, "not_allowed", "{method} {path}");
    }
    assert!(
        rec.requests().is_empty(),
        "a tray-only request went through the gateway"
    );

    // The set-up values hold no secret: the server's path, port, folder and
    // version only.
    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    let start = shell.find("async fn install_info(").unwrap();
    let body = &shell[start..start + shell[start..].find("\n}\n").unwrap()];
    assert!(!body.contains("client"), "install_info reaches the server");
    let desk = read(&manifest_dir().join("src/window/desk.rs"));
    let start = desk.find("pub struct InstallInfo").unwrap();
    let fields = &desk[start..start + desk[start..].find('}').unwrap()];
    for secret in ["token", "credential", "key", "secret"] {
        assert!(
            !fields.to_lowercase().contains(&format!("pub {secret}")),
            "{fields}"
        );
    }
}

// --- The content security policy and the capability file --------------------

#[test]
fn csp_and_capabilities_allow_only_bundle_and_listed_commands() {
    let conf: Value = serde_json::from_str(&read(&manifest_dir().join("tauri.conf.json"))).unwrap();
    // The bundled app only.
    assert_eq!(conf["build"]["frontendDist"], "../ui/dist");
    assert!(
        conf["build"]["devUrl"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    assert_eq!(conf["app"]["withGlobalTauri"], false);
    let csp = conf["app"]["security"]["csp"].as_str().unwrap();
    let directives: Vec<(&str, Vec<&str>)> = csp
        .split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| {
            let mut parts = d.split_whitespace();
            (parts.next().unwrap(), parts.collect())
        })
        .collect();
    let get = |name: &str| {
        directives
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("CSP has no {name}"))
    };
    assert_eq!(get("default-src"), vec!["'self'"]);
    assert_eq!(get("script-src"), vec!["'self'"]);
    assert_eq!(get("connect-src"), vec!["ipc:", "http://ipc.localhost"]);
    assert_eq!(get("img-src"), vec!["'self'", "data:"]);
    assert_eq!(get("font-src"), vec!["'self'"]);
    assert_eq!(get("object-src"), vec!["'none'"]);
    assert_eq!(get("frame-src"), vec!["'none'"]);
    assert_eq!(get("base-uri"), vec!["'none'"]);
    assert!(!csp.contains("unsafe-eval"));
    assert!(!csp.contains("https:") && !csp.contains('*'));
    for (name, sources) in &directives {
        for s in sources {
            let allowed = s.starts_with('\'')
                || *s == "data:"
                || *s == "ipc:"
                || *s == "http://ipc.localhost";
            assert!(allowed, "{name} allows {s}");
        }
    }

    // One capability, for the one window, with exactly the listed commands.
    assert_eq!(
        conf["app"]["security"]["capabilities"],
        serde_json::json!(["default"])
    );
    let caps: Vec<_> = std::fs::read_dir(manifest_dir().join("capabilities"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(caps, vec!["default.json"]);
    let cap: Value =
        serde_json::from_str(&read(&manifest_dir().join("capabilities/default.json"))).unwrap();
    assert_eq!(cap["windows"], serde_json::json!(["main"]));
    assert!(
        cap.get("remote").is_none(),
        "no remote URL may call a command"
    );
    let mut granted: Vec<String> = cap["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().expect("plain permission names").to_owned())
        .collect();
    granted.sort();
    let mut wanted: Vec<String> = COMMANDS
        .iter()
        .map(|c| format!("allow-{}", c.replace('_', "-")))
        .chain([
            "core:event:allow-listen".into(),
            "core:event:allow-unlisten".into(),
        ])
        .collect();
    wanted.sort();
    assert_eq!(granted, wanted);

    // The shell registers exactly the listed commands.
    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    let start = shell.find("generate_handler![").unwrap() + "generate_handler![".len();
    let end = start + shell[start..].find(']').unwrap();
    let mut registered: Vec<&str> = shell[start..end]
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    registered.sort_unstable();
    let mut listed = COMMANDS.to_vec();
    listed.sort_unstable();
    assert_eq!(registered, listed);
    // And the build step gives Tauri the same list.
    let build = read(&manifest_dir().join("build.rs"));
    assert!(build.contains("include!(\"src/window/command_list.rs\")"));
    assert!(build.contains("AppManifest::new().commands("));

    // The page loads nothing from elsewhere.
    let index = read(&manifest_dir().join("../ui/index.html"));
    assert!(!index.contains("http://") && !index.contains("https://") && !index.contains("//"));
}

#[test]
fn every_window_route_is_in_a_spec() {
    for r in ROUTES {
        let (file, text) = r.spec;
        let spec = read(&repo_root().join("docs/specs").join(file));
        assert!(
            spec.contains(text),
            "{} {}: `{text}` is not in {file}",
            r.method,
            r.pattern
        );
    }
}

// --- Closing and quitting -----------------------------------------------------

#[derive(Default)]
struct FakeWindow {
    hidden: Mutex<bool>,
    asked: Mutex<Option<QuitQuestion>>,
    notes: Mutex<Vec<String>>,
    quit: Mutex<bool>,
}

impl WindowControl for FakeWindow {
    fn hide(&self) {
        *self.hidden.lock().unwrap() = true;
    }
    fn ask_to_quit(&self, q: &QuitQuestion) {
        *self.asked.lock().unwrap() = Some(q.clone());
    }
    fn notify(&self, title: &str, body: &str) {
        self.notes.lock().unwrap().push(format!("{title}: {body}"));
    }
    fn quit(&self) {
        *self.quit.lock().unwrap() = true;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn close_hides_and_server_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::start(config(dir.path()), fast(), idle());
    let session = generation(&sup, 1).await;

    // On by default: closing hides, nothing stops.
    let w = FakeWindow::default();
    assert_eq!(lifecycle::on_close(&w, true, &[]), Closed::Hidden);
    assert!(*w.hidden.lock().unwrap());
    assert!(!*w.quit.lock().unwrap());
    assert!(w.asked.lock().unwrap().is_none());

    // The same server run answers afterwards: it was never stopped.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let now = sup.session().expect("the server still runs");
    assert_eq!(now.generation, session.generation);
    TrayClient::new(&now.ready).health().await.unwrap();
    assert_eq!(starts(dir.path()).len(), 1);

    // With the setting off, a close while a printer is active still only
    // hides, and says why.
    let w = FakeWindow::default();
    assert_eq!(
        lifecycle::on_close(&w, false, &["Ender 3".into()]),
        Closed::HiddenWhileActive
    );
    assert!(*w.hidden.lock().unwrap());
    assert!(!*w.quit.lock().unwrap());
    assert!(w.notes.lock().unwrap()[0].contains("Ender 3 is active"));

    // With the setting off and nothing active, it asks; it never quits by
    // itself.
    let w = FakeWindow::default();
    assert_eq!(lifecycle::on_close(&w, false, &[]), Closed::Asked);
    assert!(!*w.quit.lock().unwrap());
    assert_eq!(
        w.asked.lock().unwrap().as_ref().unwrap().title,
        "Quit Refab?"
    );

    assert!(sup.session().is_some());
    sup.shutdown().await;
}

fn printer(id: &str, state: PrinterState, target: Option<f64>) -> PrinterSnapshot {
    PrinterSnapshot {
        printer_id: PrinterId::parse(id).unwrap(),
        state,
        local_settings: LocalSettings::default(),
        job_id: None,
        telemetry: Some(Telemetry {
            temps: vec![TempReading {
                heater: Heater::Nozzle,
                index: 0,
                actual_c: 24.0,
                target_c: target,
            }],
            progress_pct: None,
            layer: None,
            eta_s: None,
            job_id: None,
        }),
    }
}

#[test]
fn quit_asks_while_a_printer_is_active() {
    let ender = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
    let mk4 = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2X";
    let voron = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2Y";
    let names = |id: &str| {
        Some(
            match id {
                "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W" => "Ender 3",
                "prn_01JD7X8K3M5N6P7Q8R9S0T1V2X" => "MK4",
                _ => "Voron",
            }
            .to_owned(),
        )
    };

    // Ready and cold: nothing active, Quit quits at once.
    let idle = StateSnapshot {
        printers: vec![
            printer(ender, PrinterState::Idle, None),
            printer(mk4, PrinterState::Idle, Some(0.0)),
        ],
    };
    assert!(active_names(&idle, &names).is_empty());
    let w = FakeWindow::default();
    assert_eq!(
        lifecycle::on_quit(&w, &active_names(&idle, &names)),
        QuitAsked::Quit
    );
    assert!(*w.quit.lock().unwrap());

    // Printing, paused for a fault, or heating: each is active, and Quit
    // asks first, naming them.
    let busy = StateSnapshot {
        printers: vec![
            printer(ender, PrinterState::Printing, None),
            printer(
                mk4,
                PrinterState::Paused {
                    reason: PauseReason::Runout,
                },
                None,
            ),
            printer(voron, PrinterState::Idle, Some(60.0)),
        ],
    };
    assert!(busy.printers.iter().all(is_active));
    let active = active_names(&busy, &names);
    assert_eq!(active, vec!["Ender 3", "MK4", "Voron"]);
    let w = FakeWindow::default();
    assert_eq!(lifecycle::on_quit(&w, &active), QuitAsked::Asked);
    assert!(!*w.quit.lock().unwrap(), "Quit must ask first");
    let q = w.asked.lock().unwrap().clone().unwrap();
    assert_eq!(q.title, "Quit Refab?");
    assert_eq!(q.printers, active);
    assert!(q.body.starts_with("Ender 3, MK4 and Voron are active."));
    assert!(
        q.body
            .contains("nothing watches them or can stop them from Refab")
    );

    // The answer is the person's own click: `quit_app` needs a press.
    assert!(PRESS_COMMANDS.contains(&"quit_app"));
}

/// W-11 (ADR-0060 items 1, 2, 3 and 9): upkeep happens by itself, so the
/// commands of the controls it replaced are gone from every list (the
/// build's, the press list, the capability file and the shell), and the
/// window reads the upkeep status and the auto-add switch through `api`.
#[test]
fn upkeep_commands_removed() {
    let capabilities = read(&manifest_dir().join("capabilities/default.json"));
    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    for c in [
        "set_autostart",
        "set_keep_running",
        "set_update_check_daily",
        "install_update",
        "install_update_when_idle",
        "cancel_update_wait",
        "back_up",
        "add_scan_engine",
    ] {
        assert!(!COMMANDS.contains(&c), "{c} is still a command");
        assert!(!PRESS_COMMANDS.contains(&c), "{c} is still a press");
        let permission = format!("\"allow-{}\"", c.replace('_', "-"));
        assert!(!capabilities.contains(&permission), "{permission}");
        assert!(
            !shell.contains(&format!("async fn {c}(")),
            "{c} in the shell"
        );
    }
    // Kept: `Check now`, the scan engine's update and removal, restore.
    for c in [
        "check_for_updates",
        "update_scan_engine",
        "remove_scan_engine",
        "restore_backup",
    ] {
        assert!(COMMANDS.contains(&c) && PRESS_COMMANDS.contains(&c), "{c}");
    }
    let read_of = |path: &str| {
        ROUTES
            .iter()
            .find(|r| r.pattern == path && r.method == "GET")
            .unwrap_or_else(|| panic!("GET {path} is not a window route"))
    };
    assert_eq!(read_of("/v1/upkeep").access, Access::Read);
    assert_eq!(read_of("/v1/printers/auto-add").access, Access::Read);
    assert!(ROUTES.iter().any(|r| r.pattern == "/v1/printers/auto-add"
        && r.method == "PUT"
        && r.access == Access::Press));
    for r in ROUTES {
        assert!(!r.pattern.contains("auto-add-usb"), "{}", r.pattern);
        // The stored switch and the engine's progress stay out of `api`.
        assert!(
            r.pattern != "/v1/backups/auto" && r.pattern != "/v1/compute/engine/progress",
            "{} {}",
            r.method,
            r.pattern
        );
    }
}
