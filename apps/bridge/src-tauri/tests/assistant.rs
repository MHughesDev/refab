//! The Assistant in the window (W-06; `desktop-app.md`, "As built (W-06):
//! the Assistant page"): the app socket is held in Rust with the tray
//! credential, frames reach the window through the sink, the window's
//! frames are checked and never queued or replayed, and the human-only
//! names Rust refuses are the catalog's.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use refab_bridge::channel::Ready;
use refab_bridge::http::TrayClient;
use refab_bridge::window::assistant::{self, AssistantLink, REFUSED_FLOOR};
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};
use refab_bridge_core::protocol::{Secret, TokenKeySet};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

const CREDENTIAL: &str = "rft.fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn client_for(addr: SocketAddr) -> TrayClient {
    TrayClient::new(&Ready {
        loopback: addr,
        lan: None,
        cert_fingerprint: "0".repeat(64),
        tray_credential: Secret::new(CREDENTIAL.to_owned()),
        token_keys: TokenKeySet { keys: vec![] },
    })
}

/// One accepted socket on the fake server: what it saw and how to talk.
struct Accepted {
    path: String,
    auth: Option<String>,
    to_app: mpsc::UnboundedSender<Option<String>>,
    from_app: mpsc::UnboundedReceiver<String>,
}

/// A fake server that accepts app sockets and hands each to the test.
async fn fake_server() -> (SocketAddr, mpsc::UnboundedReceiver<Accepted>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let seen = Arc::new(Mutex::new((String::new(), None::<String>)));
                let keep = seen.clone();
                let callback = move |req: &Request, resp: Response| {
                    let auth = req
                        .headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    *keep.lock().unwrap() = (req.uri().path().to_owned(), auth);
                    Ok(resp)
                };
                let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
                    return;
                };
                let (path, auth) = seen.lock().unwrap().clone();
                let (to_app, mut outgoing) = mpsc::unbounded_channel::<Option<String>>();
                let (incoming, from_app) = mpsc::unbounded_channel::<String>();
                let _ = tx.send(Accepted {
                    path,
                    auth,
                    to_app,
                    from_app,
                });
                let (mut write, mut read) = ws.split();
                loop {
                    tokio::select! {
                        m = read.next() => match m {
                            Some(Ok(Message::Text(t))) => { let _ = incoming.send(t.to_string()); }
                            Some(Ok(_)) => {}
                            _ => return,
                        },
                        o = outgoing.recv() => match o {
                            Some(Some(text)) => { let _ = write.send(Message::Text(text.into())).await; }
                            _ => { let _ = write.close().await; return; }
                        },
                    }
                }
            });
        }
    });
    (addr, rx)
}

type Seen = Arc<Mutex<Vec<Value>>>;

fn sink() -> (assistant::Sink, Seen) {
    let seen: Seen = Arc::default();
    let keep = seen.clone();
    (
        Arc::new(move |frame| keep.lock().unwrap().push(frame)),
        seen,
    )
}

async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..400 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

fn text(id: &str, t: &str) -> Value {
    json!({"type": "user.text", "message_id": id, "text": t})
}

/// Everything written to the log.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn socket_is_held_in_rust_with_the_tray_credential() {
    // Every level of every crate, for the whole test: neither the
    // credential nor a frame's text is ever logged.
    let captured = Captured::default();
    let writer = captured.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .unwrap();

    let (addr, mut accepted) = fake_server().await;
    let link = AssistantLink::with_retry(Duration::from_millis(50));
    let (sink, seen) = sink();
    let client = client_for(addr);
    link.start(Arc::new(move || Some(client.clone())), sink.clone());
    // A second start does nothing.
    link.start(Arc::new(|| None), sink);

    let mut first = accepted.recv().await.unwrap();
    assert_eq!(first.path, "/v1/app/socket");
    assert_eq!(
        first.auth.as_deref(),
        Some(format!("Bearer {CREDENTIAL}").as_str())
    );
    until("open", || link.is_open()).await;

    // Server frames of known types reach the window; others, and any that
    // hold the credential, do not.
    for f in [
        json!({"type": "assistant.status", "available": true, "provider": "anthropic"}),
        json!({"type": "assistant.text", "message_id": "asm_1", "text": "Hello"}),
        json!({"type": "not.a.frame"}),
        json!({"type": "assistant.text", "message_id": "asm_2", "text": CREDENTIAL}),
        json!({"type": "assistant.a2ui", "payload": {"version": "1.0", "createSurface": {"surfaceId": "srf_1"}}}),
    ] {
        first.to_app.send(Some(f.to_string())).unwrap();
    }
    until("frames", || seen.lock().unwrap().len() >= 4).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let frames = seen.lock().unwrap().clone();
    let kinds: Vec<&str> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        vec![
            "window.link",
            "assistant.status",
            "assistant.text",
            "assistant.a2ui"
        ]
    );
    assert!(!serde_json::to_string(&frames).unwrap().contains(CREDENTIAL));

    // The window's frames go out, checked.
    link.send(&text("m1", "Print the benchy")).unwrap();
    let got: Value = serde_json::from_str(&first.from_app.recv().await.unwrap()).unwrap();
    assert_eq!(got, text("m1", "Print the benchy"));
    let refused = link
        .send(&json!({"type": "a2ui", "message": {"version": "1.0", "callAgentFunction": {"approveJob": {}}}}))
        .unwrap_err();
    assert_eq!(refused.code, "not_allowed");

    // The server goes away: the window hears, and nothing is queued.
    first.to_app.send(None).unwrap();
    until("closed", || !link.is_open()).await;
    let e = link.send(&text("m2", "Are you there?")).unwrap_err();
    assert_eq!(e.code, "not_connected");

    // It connects again by itself; the unsent message is never replayed.
    let mut second = accepted.recv().await.unwrap();
    until("open again", || link.is_open()).await;
    link.send(&text("m3", "Now?")).unwrap();
    let got: Value = serde_json::from_str(&second.from_app.recv().await.unwrap()).unwrap();
    assert_eq!(got["message_id"], "m3");
    assert!(second.from_app.try_recv().is_err());
    assert!(first.from_app.try_recv().is_err());
    let links: Vec<bool> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|f| f["type"] == "window.link")
        .map(|f| f["open"].as_bool().unwrap())
        .collect();
    assert_eq!(links, vec![true, false, true]);

    let log = String::from_utf8_lossy(&captured.0.lock().unwrap()).into_owned();
    assert!(log.contains("refused"), "the refusal is logged");
    for secret in [CREDENTIAL, "fedcba9876543210", "Print the benchy", "Hello"] {
        assert!(!log.contains(secret), "the log holds {secret}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_server_no_socket_and_nothing_sent() {
    let link = AssistantLink::with_retry(Duration::from_millis(20));
    let (sink, seen) = sink();
    link.start(Arc::new(|| None), sink);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!link.is_open());
    assert_eq!(
        link.send(&text("m1", "Hi")).unwrap_err().code,
        "not_connected"
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn assistant_send_needs_a_press_and_connect_is_a_read() {
    assert!(COMMANDS.contains(&"assistant_connect"));
    assert!(COMMANDS.contains(&"assistant_send"));
    assert!(PRESS_COMMANDS.contains(&"assistant_send"));
    assert!(!PRESS_COMMANDS.contains(&"assistant_connect"));
}

/// The names Rust refuses cover every human-only function and component of
/// the Refab catalog, the contract (read from its source).
#[test]
fn refused_names_cover_the_catalog() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../mobile/src/a2ui/catalogs/refab-catalog.ts");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut names = Vec::new();
    for marker in ["humanOnlyFunction('", "humanOnlyComponent('"] {
        for (i, _) in source.match_indices(marker) {
            let rest = &source[i + marker.len()..];
            let name = &rest[..rest.find('\'').unwrap()];
            // Skip the helpers' own definitions.
            if name.chars().all(|c| c.is_ascii_alphanumeric()) {
                names.push(name.to_owned());
            }
        }
    }
    let start = source.find("HUMAN_ONLY_COMPONENTS").unwrap();
    for (i, _) in source[start..].match_indices("['") {
        let rest = &source[start + i + 2..];
        let name = &rest[..rest.find('\'').unwrap()];
        if name.starts_with(char::is_uppercase) {
            names.push(name.to_owned());
        }
        if rest
            .find("]);")
            .is_some_and(|end| end < rest.find("['").unwrap_or(usize::MAX))
        {
            break;
        }
    }
    assert!(names.len() >= 16, "{names:?}");
    for n in &names {
        assert!(assistant::is_human_only_name(n), "{n} is not refused");
        // Refused as an agent card action's name (a person's own chat text
        // may say anything).
        let act = serde_json::json!({"type": "a2ui", "message": {"version": "1.0", "action": {
            "name": n, "surfaceId": "s1", "sourceComponentId": "root", "timestamp": "2027-01-01T00:00:00Z", "context": {}}}});
        assert!(assistant::check_outbound(&act).is_err(), "{n} as an action");
    }
    // The floor is kept whatever the catalog says.
    for n in REFUSED_FLOOR {
        assert!(assistant::is_human_only_name(n), "{n}");
    }
}

/// The refused names come from the catalog source, so a human-only card or
/// function the catalog gains is refused with no change in Rust.
#[test]
fn refused_names_follow_the_catalog_source() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../mobile/src/a2ui/catalogs/refab-catalog.ts");
    let source = std::fs::read_to_string(&path).unwrap();
    let names = assistant::catalog_human_only_names(&source);
    for n in [
        "detectCompute",
        "ComputeTierCard",
        "ProjectCard",
        "ProjectImportCard",
        "approveJob",
        "KillSwitch",
    ] {
        assert!(names.iter().any(|x| x == n), "{n}: {names:?}");
    }
    // A new one in the source is picked up.
    let grown = source.replace(
        "  detectCompute: humanOnlyFunction(",
        "  futureThing: humanOnlyFunction('futureThing', 'x', {}),\n  detectCompute: humanOnlyFunction(",
    );
    let grown = grown.replace(
        "  ['ProjectCard', ['projectId']],",
        "  ['ProjectCard', ['projectId']],\n  ['FutureCard', []],",
    );
    let more = assistant::catalog_human_only_names(&grown);
    assert!(more.iter().any(|x| x == "futureThing"), "{more:?}");
    assert!(more.iter().any(|x| x == "FutureCard"), "{more:?}");
    // Agent cards and functions are not refused.
    for n in [
        "PrinterPicker",
        "SliceSummary",
        "PrintProgress",
        "DesignPreview",
    ] {
        assert!(!names.iter().any(|x| x == n), "{n}");
    }
}
