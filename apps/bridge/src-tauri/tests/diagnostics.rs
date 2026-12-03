//! M4-01, Settings › About › `Save diagnostics…` (`desktop-app.md`, "Save
//! diagnostics"): the command takes its own press before anything else,
//! only the shell's command saves, no window route reaches the server's
//! diagnostics, and what is written is exactly the server's redacted answer,
//! or nothing.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use refab_bridge::channel::Ready;
use refab_bridge::diagnostics;
use refab_bridge::http::TrayClient;
use refab_bridge::window::routes::ROUTES;
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};
use refab_bridge_core::protocol::{Secret, TokenKeySet};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const CREDENTIAL: &str = "rft.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

#[test]
fn save_diagnostics_needs_a_press() {
    assert!(COMMANDS.contains(&"save_diagnostics"));
    assert!(
        PRESS_COMMANDS.contains(&"save_diagnostics"),
        "save_diagnostics acts without a press"
    );
    let caps = read(&manifest_dir().join("capabilities/default.json"));
    assert!(caps.contains("\"allow-save-diagnostics\""));

    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    let start = shell
        .find("async fn save_diagnostics(")
        .expect("the shell has save_diagnostics");
    let body = &shell[start..start + shell[start..].find("\n}\n").unwrap()];
    let check = body
        .find("pressed(&guard, \"save_diagnostics\", activation.as_ref())?")
        .expect("save_diagnostics checks its own press");
    let dialog = body.find("choose_file(").expect("it opens the save dialog");
    let facts = body
        .find("diagnostics::facts(")
        .expect("it gathers the facts");
    let save = body
        .find("diagnostics::save(")
        .expect("it saves the server's answer");
    assert!(
        check < dialog,
        "the dialog opens before the press is checked"
    );
    assert!(
        dialog < facts && facts < save,
        "something is read or sent before the dialog"
    );
    // A cancelled dialog returns before anything is read or sent.
    let cancelled = body.find("return Ok(None);").expect("cancelling returns");
    assert!(cancelled < facts);
    assert!(
        shell.contains("            save_diagnostics,\n"),
        "not registered"
    );

    // Only the shell's command saves diagnostics.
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
                if text.contains("diagnostics::save(") {
                    callers.push(
                        path.strip_prefix(&src)
                            .unwrap()
                            .display()
                            .to_string()
                            .replace('\\', "/"),
                    );
                }
            }
        }
    }
    assert_eq!(callers, vec!["shell/mod.rs".to_owned()]);

    // The window's `api` never reaches the server's diagnostics.
    for r in ROUTES {
        assert!(
            !r.pattern.contains("diagnostics"),
            "{} {} is a window route",
            r.method,
            r.pattern
        );
    }

    // The window calls it from Settings › About only (the UI's own test,
    // `only_about_calls_save_diagnostics`, checks the press handler).
    let ui = read(&manifest_dir().join("../ui/src/api.ts"));
    assert!(ui.contains("saveDiagnostics: () => acting(\"save_diagnostics\")"));
}

/// A stand-in server: answers `POST /v1/diagnostics` with `answer` and
/// records each request line and body.
async fn stand_in(status: u16, answer: Value) -> (SocketAddr, Arc<Mutex<Vec<(String, String)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let rec = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let rec = rec.clone();
            let answer = answer.to_string();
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
                rec.lock()
                    .unwrap()
                    .push((line, String::from_utf8_lossy(&body).into_owned()));
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (addr, seen)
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

fn facts() -> Value {
    json!({"app_version": "0.1.0", "windows": "test", "logs": diagnostics::split_logs(&[
        format!("x INFO refab_bridge::host: cred {CREDENTIAL}"),
    ])})
}

#[tokio::test]
async fn save_writes_the_servers_answer_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("refab-diagnostics-20261203.json");
    let document = json!({"refab_diagnostics": 1, "printers": [{"printer": "printer 1"}]});
    let (addr, seen) = stand_in(200, json!({"diagnostics": document})).await;
    diagnostics::save(&client_for(addr), facts(), &dest)
        .await
        .unwrap();
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&dest).unwrap()).unwrap();
    assert_eq!(written, document);
    assert!(
        !dir.path()
            .join("refab-diagnostics-20261203.json.partial")
            .exists()
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0].0.starts_with("POST /v1/diagnostics "),
        "{}",
        seen[0].0
    );
    // The tray's own log lines leave it already redacted.
    assert!(!seen[0].1.contains(CREDENTIAL), "{}", seen[0].1);
    assert!(seen[0].1.contains("<redacted>"));
}

#[tokio::test]
async fn save_writes_nothing_on_a_refusal_or_a_leak() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("d.json");

    let (addr, _) = stand_in(
        403,
        json!({"error": {"code": "tray_only", "message": "No."}}),
    )
    .await;
    let e = diagnostics::save(&client_for(addr), facts(), &dest)
        .await
        .unwrap_err();
    assert_eq!(e.message, "No.");
    assert!(!dest.exists());

    // An answer holding the tray credential is never written.
    let (addr, _) = stand_in(200, json!({"diagnostics": {"leak": CREDENTIAL}})).await;
    let e = diagnostics::save(&client_for(addr), facts(), &dest)
        .await
        .unwrap_err();
    assert_eq!(e.code, "bad_answer");
    assert!(!dest.exists());

    // Nor is an answer without the document.
    let (addr, _) = stand_in(200, json!({"ok": true})).await;
    assert!(
        diagnostics::save(&client_for(addr), facts(), &dest)
            .await
            .is_err()
    );
    assert!(!dest.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
