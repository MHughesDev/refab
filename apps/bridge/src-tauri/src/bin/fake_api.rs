//! `refab-fake-api`: a test-only stand-in for `refab-api serve --supervised`.
//! Never shipped.
//!
//! It speaks the supervision channel (`supervision-channel.md`): `ready` on
//! standard output, then `bridge_pairing_code` answers; `shutdown` or a
//! closed standard input stops it. Over HTTP on its loopback listener it
//! serves `GET /healthz` (with the tray credential), `POST /devices/pair`
//! (with a code it handed out) and, for the tests, `POST /fake/crash` (exit
//! at once), `POST /fake/hang` (stop answering `/healthz`) and
//! `POST /fake/notify` (send notification lines).
//!
//! It records each start in `<REFAB_DATA_DIR>/fake-starts.log` (the binary's
//! file name, as a stand-in for "this binary migrated the database", and
//! `REFAB_LAN_ADDR`), and every code it hands out in `fake-codes.log`.
//! `<REFAB_DATA_DIR>/fake-config.json` changes its behaviour:
//! `{"codes": "unavailable"}` answers code requests with `error`
//! (as `refab-api` does until the Device Hub is in), `{"pair_keys":
//! "other"}` answers pairing with a key set other than the one in `ready`.
//!
//! `refab-fake-api mcp` stands in for the stdio launcher `refab-api mcp`
//! (`mcp-tools.md`, "Transports"; the W-07 extension test): it needs
//! `REFAB_AGENT_TOKEN` shaped like a grant token, reads only the port of
//! `REFAB_LISTEN_ADDR` (default 47100; the address is always 127.0.0.1),
//! and forwards each line of standard input to `POST /v1/mcp` with the
//! token as the bearer, writing each answer's body as one line.
//!
//! W-08: with the tray credential, `GET`, `POST` and `DELETE
//! /v1/grants/local` stand in for the local grant (kept in
//! `<REFAB_DATA_DIR>/fake-local-grant`, so it survives a restart; each
//! creation and deletion is a line `local-grant created` or `local-grant
//! deleted` in `fake-starts.log`), and `PATCH /v1/grants/{agent_id}`
//! revokes a grant (the local one too). No token is ever made or answered.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use refab_bridge_core::protocol::{KeyId, Timestamp, TokenKeySet, TokenSigner};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

struct State {
    credential: String,
    codes: Mutex<HashSet<String>>,
    hang: AtomicBool,
    pair_keys: TokenKeySet,
    data: PathBuf,
}

fn key_set(seed: u8, kid: &str) -> TokenKeySet {
    // Test-only keys: public halves of fixed seeds.
    let signer = TokenSigner::from_secret_bytes(KeyId::parse(kid).unwrap(), &[seed; 32]);
    TokenKeySet {
        keys: vec![signer.public_key()],
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).unwrap();
    b
}

fn append(path: &Path, line: &str) {
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(f, "{line}").unwrap();
}

fn say(value: &Value) {
    let mut out = std::io::stdout().lock();
    let mut line = serde_json::to_vec(value).unwrap();
    line.push(b'\n');
    out.write_all(&line).unwrap();
    out.flush().unwrap();
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1..) == Some(&["mcp".to_owned()][..]) {
        return mcp().await;
    }
    if args.get(1..) != Some(&["serve".to_owned(), "--supervised".to_owned()][..]) {
        eprintln!("usage: refab-fake-api serve --supervised | refab-fake-api mcp");
        std::process::exit(2);
    }
    let data = PathBuf::from(std::env::var("REFAB_DATA_DIR").expect("REFAB_DATA_DIR"));
    std::fs::create_dir_all(&data).unwrap();
    let listen: SocketAddr = std::env::var("REFAB_LISTEN_ADDR")
        .expect("REFAB_LISTEN_ADDR")
        .parse()
        .unwrap();
    assert!(listen.ip().is_loopback(), "loopback only");
    let lan = std::env::var("REFAB_LAN_ADDR").ok();
    let config: Value = std::fs::read(data.join("fake-config.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default();
    append(
        &data.join("fake-starts.log"),
        &format!("start exe={exe} lan={}", lan.as_deref().unwrap_or("-")),
    );

    let listener = TcpListener::bind(listen).await.unwrap();
    let ready_keys = key_set(42, "fake-key-1");
    let state = Arc::new(State {
        credential: format!(
            "rft.{}",
            random_bytes::<32>()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ),
        codes: Mutex::new(HashSet::new()),
        hang: AtomicBool::new(false),
        pair_keys: if config["pair_keys"] == "other" {
            key_set(43, "fake-key-2")
        } else {
            ready_keys.clone()
        },
        data: data.clone(),
    });
    say(&json!({
        "type": "ready", "v": 1,
        "loopback": {"addr": listener.local_addr().unwrap().to_string()},
        "lan": lan.as_ref().map(|a| json!({"addr": a})),
        "cert_fingerprint": "ab".repeat(32),
        "tray_credential": state.credential,
        "token_keys": ready_keys,
    }));
    eprintln!("fake refab-api ready");

    let http_state = state.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                continue;
            };
            tokio::spawn(serve_http(socket, http_state.clone()));
        }
    });

    let codes_unavailable = config["codes"] == "unavailable";
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            say(&json!({"type": "error", "id": null, "error": "malformed", "message": "not JSON"}));
            continue;
        };
        let id = request["id"].clone();
        match request["type"].as_str() {
            Some("shutdown") => {
                append(&data.join("fake-starts.log"), "shutdown");
                std::process::exit(0);
            }
            Some("bridge_pairing_code") if codes_unavailable => say(&json!({
                "type": "error", "id": id, "error": "unavailable",
                "message": "no bridge pairing code is available now",
            })),
            Some("bridge_pairing_code") => {
                let code: String = random_bytes::<8>()
                    .iter()
                    .map(|b| CROCKFORD[(*b & 31) as usize] as char)
                    .collect();
                state.codes.lock().unwrap().insert(code.clone());
                append(&state.data.join("fake-codes.log"), &code);
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs() as i64;
                say(&json!({
                    "type": "bridge_pairing_code", "id": id, "code": code,
                    "expires_at": Timestamp::from_unix_seconds(now + 600).unwrap(),
                }));
            }
            _ => say(&json!({
                "type": "error", "id": id, "error": "unknown_type", "message": "unknown request type",
            })),
        }
    }
    // Standard input closed: the tray is gone.
    std::process::exit(0);
}

/// The local grant's routes (W-08), or `None` for any other request.
fn local_grant(state: &State, method: &str, path: &str) -> Option<(&'static str, Value)> {
    let file = state.data.join("fake-local-grant");
    let current = std::fs::read_to_string(&file).ok();
    let grant = |id: &str| {
        json!({
            "agent_id": id, "name": "Claude on this PC",
            "scopes": ["view", "design", "prepare", "print"], "printers": null,
            "revoked": false, "suspended": false, "kind": "mcp",
        })
    };
    let log = state.data.join("fake-starts.log");
    match (method, path) {
        ("GET", "/v1/grants/local") => {
            Some(("200 OK", json!({"grant": current.as_deref().map(grant)})))
        }
        ("POST", "/v1/grants/local") => Some(match current {
            Some(id) => ("200 OK", json!({"grant": grant(&id), "created": false})),
            None => {
                let id = "agt_01JD7X8K3M5N6P7Q8R9S0LOCAL";
                std::fs::write(&file, id).unwrap();
                append(&log, "local-grant created");
                ("201 Created", json!({"grant": grant(id), "created": true}))
            }
        }),
        ("DELETE", "/v1/grants/local") => {
            let revoked = current.is_some();
            if revoked {
                let _ = std::fs::remove_file(&file);
                append(&log, "local-grant deleted");
            }
            Some(("200 OK", json!({"revoked": revoked})))
        }
        ("PATCH", p) if p.starts_with("/v1/grants/") => {
            let id = p.trim_start_matches("/v1/grants/");
            if current.as_deref() == Some(id) {
                let _ = std::fs::remove_file(&file);
                append(&log, "local-grant deleted");
            }
            let mut g = grant(id);
            g["revoked"] = json!(true);
            Some(("200 OK", json!({"grant": g})))
        }
        _ => None,
    }
}

async fn respond(socket: &mut TcpStream, status: &str, body: &Value) {
    let body = serde_json::to_vec(body).unwrap();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = socket.write_all(head.as_bytes()).await;
    let _ = socket.write_all(&body).await;
    let _ = socket.shutdown().await;
}

async fn serve_http(mut socket: TcpStream, state: Arc<State>) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match socket.read(&mut byte).await {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
        if head.len() > 16 * 1024 {
            return;
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_owned();
    let mut length = 0usize;
    let mut bearer = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if name == "content-length" {
                length = value.parse().unwrap_or(0);
            } else if name == "authorization" {
                bearer = value.strip_prefix("Bearer ").map(str::to_owned);
            }
        }
    }
    let mut body = vec![0u8; length.min(64 * 1024)];
    if socket.read_exact(&mut body).await.is_err() {
        return;
    }
    let mut parts = request_line.split(' ');
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let authorized = bearer.as_deref() == Some(state.credential.as_str());
    if authorized && let Some(answer) = local_grant(&state, method, path) {
        let (status, body) = answer;
        respond(&mut socket, status, &body).await;
        return;
    }
    match (method, path) {
        ("GET", "/healthz") => {
            if state.hang.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
            if authorized {
                respond(&mut socket, "200 OK", &json!("ok")).await;
            } else {
                respond(
                    &mut socket,
                    "401 Unauthorized",
                    &json!({"error": {"code": "unauthenticated", "message": "no credential"}}),
                )
                .await;
            }
        }
        ("POST", "/fake/crash") => std::process::exit(70),
        // A type the tray does not know, an unreadable notification, then
        // the sample notification agreed with M1-10, sent twice.
        ("POST", "/fake/notify") => {
            say(&json!({"type": "news", "v": 1}));
            say(&json!({"type": "notification", "v": 1, "kind": "job.started"}));
            for _ in 0..2 {
                say(&json!({
                    "type": "notification", "v": 1,
                    "event_id": "evt_01JD7X8K3M5N6P7Q8R9S0T1V2W", "kind": "done",
                    "title": "Benchy finished", "detail": "Prusa MK4 is idle.",
                }));
            }
            respond(&mut socket, "200 OK", &json!({})).await;
        }
        ("POST", "/fake/hang") => {
            state.hang.store(true, Ordering::SeqCst);
            respond(&mut socket, "200 OK", &json!({})).await;
        }
        ("POST", "/devices/pair") => {
            let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let code = request["code"].as_str().unwrap_or_default().to_owned();
            let known = state.codes.lock().unwrap().remove(&code);
            if known && request["public_key"].is_string() {
                append(&state.data.join("fake-starts.log"), "paired");
                respond(
                    &mut socket,
                    "200 OK",
                    &json!({"device_id": "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W", "token_keys": state.pair_keys}),
                )
                .await;
            } else {
                respond(
                    &mut socket,
                    "403 Forbidden",
                    &json!({"error": "invalid_code"}),
                )
                .await;
            }
        }
        _ => {
            respond(
                &mut socket,
                "404 Not Found",
                &json!({"error": {"code": "not_found", "message": "not found"}}),
            )
            .await
        }
    }
}

/// The stdio launcher's stand-in (see the module's documentation).
async fn mcp() {
    let token = match std::env::var("REFAB_AGENT_TOKEN") {
        Ok(t) if t.starts_with("rfa.") && t.len() > 4 => t,
        _ => {
            eprintln!("REFAB_AGENT_TOKEN is not set to an agent token");
            std::process::exit(1);
        }
    };
    let port: u16 = std::env::var("REFAB_LISTEN_ADDR")
        .ok()
        .and_then(|a| a.rsplit_once(':').and_then(|(_, p)| p.parse().ok()))
        .unwrap_or(47100);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(mut socket) = TcpStream::connect(addr).await else {
            eprintln!("Refab is not running on this PC");
            continue;
        };
        let request = format!(
            "POST /v1/mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{line}",
            line.len()
        );
        if socket.write_all(request.as_bytes()).await.is_err() {
            continue;
        }
        let mut answer = Vec::new();
        let _ = socket.read_to_end(&mut answer).await;
        let answer = String::from_utf8_lossy(&answer);
        let body = answer.split_once("\r\n\r\n").map_or("", |(_, b)| b).trim();
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{body}");
        let _ = out.flush();
    }
}
