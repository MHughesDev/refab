//! The moonraker driver over real sockets: the shared HTTP and WebSocket
//! transports against the fake Moonraker behind a small server on
//! 127.0.0.1 (reachable only through the test-only
//! `NetConfig::loopback_for_tests`; printers on loopback are otherwise
//! refused, ADR-0045).

mod common;

use std::io::Write as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{JobFile, wait_for};
use futures::{SinkExt, StreamExt};
use refab_driver::transport::memory::PeerConnection;
use refab_driver::transport::{Body, Method, Request, disconnect_signal};
use refab_driver::{DriverError, Message, PrinterDriver, PrinterEvent, TokioClock};
use refab_driver_moonraker::sim::{FakeMoonraker, FakeMoonrakerConfig};
use refab_driver_moonraker::{
    ApiKey, ERROR_KEY_REFUSED, ERROR_KEY_REQUIRED, ERROR_REDIRECT, Endpoint, MoonrakerConfig,
    MoonrakerDriver, NetConfig, identify_at,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message as WsMessage;

const KEY: &str = "mr-key-7f3a9c0d5e1b42a8";

// ---------------------------------------------------------------------------
// A small server around the fake Moonraker
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The fake Moonraker.
    Moonraker,
    /// `302 Found` to `location` for everything.
    RedirectAll,
    /// The fake Moonraker, but `302 Found` on the WebSocket upgrade.
    RedirectWebSocket,
}

struct Server {
    addr: SocketAddr,
    connections: Arc<AtomicUsize>,
    /// The `X-Api-Key` of every request and upgrade (`-` for none).
    keys: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn endpoint(&self) -> Endpoint {
        Endpoint::new(self.addr.ip().to_string(), self.addr.port()).unwrap()
    }
}

async fn serve(sim: Option<FakeMoonraker>, mode: Mode, location: String) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let keys = Arc::new(Mutex::new(Vec::new()));
    if let Some(sim) = &sim {
        sim.start();
    }
    let (c, k) = (connections.clone(), keys.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            c.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(handle(
                stream,
                sim.clone(),
                mode,
                location.clone(),
                k.clone(),
            ));
        }
    });
    Server {
        addr,
        connections,
        keys,
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The request head, peeked (left in the stream for the WebSocket handshake).
async fn peek_head(stream: &TcpStream) -> Option<String> {
    let mut buf = vec![0u8; 16 * 1024];
    for _ in 0..2000 {
        let n = stream.peek(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        if let Some(end) = find(&buf[..n], b"\r\n\r\n") {
            return Some(String::from_utf8_lossy(&buf[..end + 4]).into_owned());
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    None
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

async fn reply(stream: &mut TcpStream, status: u16, extra: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

async fn handle(
    mut stream: TcpStream,
    sim: Option<FakeMoonraker>,
    mode: Mode,
    location: String,
    keys: Arc<Mutex<Vec<String>>>,
) {
    let Some(head) = peek_head(&stream).await else {
        return;
    };
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_owned();
    let path = first.next().unwrap_or("").to_owned();
    let key = header(&head, "x-api-key").unwrap_or("-").to_owned();
    keys.lock().unwrap().push(key.clone());
    let redirect = format!("Location: {location}\r\n");

    if path.starts_with("/websocket") {
        let want = sim.as_ref().and_then(FakeMoonraker::api_key);
        if mode != Mode::Moonraker || want.is_some_and(|w| w != key) {
            let _ = stream.read_exact(&mut vec![0; head.len()]).await;
            let status = if mode == Mode::Moonraker { 401 } else { 302 };
            reply(&mut stream, status, &redirect, b"").await;
            return;
        }
        let Some(sim) = sim else { return };
        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let (to_sim, incoming) = tokio::sync::mpsc::channel(256);
        let (outgoing, mut from_sim) = tokio::sync::mpsc::channel(256);
        let (trigger, closed) = disconnect_signal();
        tokio::spawn(sim.serve_peer(PeerConnection {
            incoming,
            outgoing,
            closed,
        }));
        loop {
            tokio::select! {
                m = ws.next() => match m {
                    Some(Ok(WsMessage::Text(t))) => {
                        let _ = to_sim.send(Message::Text(t.to_string())).await;
                    }
                    Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
                m = from_sim.recv() => match m {
                    Some(Message::Text(t)) => {
                        if ws.send(WsMessage::Text(t.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(Message::Binary(_)) => {}
                    None => break,
                },
            }
        }
        trigger.fire();
        return;
    }

    let _ = stream.read_exact(&mut vec![0; head.len()]).await;
    let len: usize = header(&head, "content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; len];
    if stream.read_exact(&mut body).await.is_err() {
        return;
    }
    let Some(sim) = sim.filter(|_| mode != Mode::RedirectAll) else {
        reply(&mut stream, 302, &redirect, b"").await;
        return;
    };
    let method = match method.as_str() {
        "POST" => Method::Post,
        "PUT" => Method::Put,
        "DELETE" => Method::Delete,
        _ => Method::Get,
    };
    let mut req = Request::new(method, path);
    if key != "-" {
        req = req.header("X-Api-Key", key);
    }
    let mut upload = None;
    if let Some(ct) = header(&head, "content-type").filter(|c| c.starts_with("multipart/")) {
        let boundary = ct.split("boundary=").nth(1).unwrap_or("").to_owned();
        let (file_name, path) = save_upload(&body, &boundary);
        upload = Some(path.clone());
        req = req.body(Body::FileUpload { file_name, path });
    } else if !body.is_empty() {
        req = req.body(Body::Bytes(body));
    }
    let resp = sim.handle_http(req);
    if let Some(p) = upload {
        let _ = std::fs::remove_file(p);
    }
    reply(&mut stream, resp.status, "", &resp.body).await;
}

/// The one file of a multipart body, saved to a temp file.
fn save_upload(body: &[u8], boundary: &str) -> (String, std::path::PathBuf) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let at = find(body, b"filename=\"").expect("a file part") + 10;
    let name_len = find(&body[at..], b"\"").unwrap();
    let file_name = String::from_utf8_lossy(&body[at..at + name_len]).into_owned();
    let start = at + find(&body[at..], b"\r\n\r\n").unwrap() + 4;
    let end = start + find(&body[start..], format!("\r\n--{boundary}").as_bytes()).unwrap();
    let path = std::env::temp_dir().join(format!(
        "refab-mr-net-{}-{}.gcode",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::File::create(&path)
        .unwrap()
        .write_all(&body[start..end])
        .unwrap();
    (file_name, path)
}

fn fake(api_key: Option<&str>) -> FakeMoonraker {
    FakeMoonraker::new(FakeMoonrakerConfig {
        api_key: api_key.map(str::to_owned),
        ..FakeMoonrakerConfig::default()
    })
}

fn driver(endpoint: Endpoint, key: Option<&str>, net: NetConfig) -> MoonrakerDriver {
    MoonrakerDriver::over_network_with(
        endpoint,
        key.map(ApiKey::new),
        TokioClock::shared(),
        MoonrakerConfig::default(),
        net,
    )
}

fn code(e: &DriverError) -> &str {
    match e {
        DriverError::Printer { code, .. } => code,
        _ => "",
    }
}

// ---------------------------------------------------------------------------
// Log capture
// ---------------------------------------------------------------------------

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

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// The key goes to Moonraker in its header and nowhere else: not in any
/// `Debug`, event or log line (everything at TRACE, `log` records included),
/// through a whole print over real sockets and the refusals.
#[tokio::test]
async fn moonraker_api_key_never_in_debug_or_logs() {
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(logs.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let _ = tracing_log::LogTracer::init();
    tracing::info!("log capture is on");

    let sim = fake(Some(KEY));
    let server = serve(Some(sim.clone()), Mode::Moonraker, String::new()).await;
    let mut d = driver(
        server.endpoint(),
        Some(KEY),
        NetConfig::loopback_for_tests(),
    );
    let mut seen = Vec::new();
    let mut events = d.events();
    d.connect().await.unwrap();
    let file = JobFile::new(20);
    let prepared = d.prepare_job(&file.job).await.unwrap();
    d.start_job(&prepared).await.unwrap();
    seen.extend(
        wait_for(&mut events, "JobFinished", |e| {
            *e == PrinterEvent::JobFinished
        })
        .await,
    );
    let shown = format!("{d:?} {:?} {seen:?}", ApiKey::new(KEY));
    d.disconnect().await.unwrap();

    // The key did reach Moonraker, on every request and the upgrade.
    let sent = server.keys.lock().unwrap().clone();
    assert!(sent.len() > 4 && sent.iter().all(|k| k == KEY), "{sent:?}");

    // No key, and a wrong key.
    let mut none = driver(server.endpoint(), None, NetConfig::loopback_for_tests());
    let e = none.connect().await.unwrap_err();
    assert_eq!(code(&e), ERROR_KEY_REQUIRED, "{e}");
    let wrong = "mr-key-wrong-0000";
    let mut bad = driver(
        server.endpoint(),
        Some(wrong),
        NetConfig::loopback_for_tests(),
    );
    let e = bad.connect().await.unwrap_err();
    assert_eq!(code(&e), ERROR_KEY_REFUSED, "{e}");
    let shown = format!("{shown} {e:?} {e} {bad:?}");

    let logs = logs.text();
    assert!(logs.contains("log capture is on"), "capture did not work");
    for text in [&shown, &logs] {
        assert!(!text.contains(KEY), "key leaked: {text}");
        assert!(!text.contains(wrong), "key leaked: {text}");
    }
}

#[tokio::test]
async fn moonraker_refuses_a_public_address() {
    let clock = TokioClock::shared();
    for host in [
        "8.8.8.8",
        "1.1.1.1",
        "2606:4700::1111",
        "::ffff:8.8.8.8",
        "169.254.169.254",
    ] {
        let ep = Endpoint::new(host, 7125).unwrap();
        let mut d = driver(ep.clone(), Some(KEY), NetConfig::default());
        let e = d.connect().await.unwrap_err();
        assert!(
            matches!(&e, DriverError::Transport(t) if t.to_string().contains("refused")),
            "{host}: {e}"
        );
        assert!(!e.to_string().contains(KEY));
        let e = identify_at(ep, clock.clone(), NetConfig::default())
            .await
            .unwrap_err();
        assert!(e.to_string().contains("refused"), "{host}: {e}");
    }

    // Loopback (this PC) is refused too, by default: the listener is never
    // even connected to.
    let server = serve(Some(fake(None)), Mode::Moonraker, String::new()).await;
    let mut d = driver(server.endpoint(), None, NetConfig::default());
    let e = d.connect().await.unwrap_err();
    assert!(e.to_string().contains("loopback"), "{e}");
    let e = identify_at(server.endpoint(), clock.clone(), NetConfig::default())
        .await
        .unwrap_err();
    assert!(e.to_string().contains("loopback"), "{e}");
    // And Refab's own server listener, wherever it is.
    let net = NetConfig {
        refused_addresses: vec![server.addr],
        ..NetConfig::loopback_for_tests()
    };
    let e = driver(server.endpoint(), None, net)
        .connect()
        .await
        .unwrap_err();
    assert!(e.to_string().contains("own server"), "{e}");
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn moonraker_never_follows_redirects() {
    // Where the redirects point: must never be connected to.
    let elsewhere = serve(Some(fake(None)), Mode::Moonraker, String::new()).await;
    let location = format!("http://{}/server/info", elsewhere.addr);

    // HTTP: the 302 is the answer (code `redirect`), not followed.
    let server = serve(Some(fake(None)), Mode::RedirectAll, location.clone()).await;
    let mut d = driver(server.endpoint(), None, NetConfig::loopback_for_tests());
    let e = d.connect().await.unwrap_err();
    assert_eq!(code(&e), ERROR_REDIRECT, "{e}");
    let e = identify_at(
        server.endpoint(),
        TokioClock::shared(),
        NetConfig::loopback_for_tests(),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), ERROR_REDIRECT, "{e}");
    assert_eq!(server.keys.lock().unwrap().len(), 2, "one request each");

    // WebSocket: a 302 on the upgrade fails the connect.
    let server = serve(Some(fake(None)), Mode::RedirectWebSocket, location).await;
    let mut d = driver(server.endpoint(), None, NetConfig::loopback_for_tests());
    let e = d.connect().await.unwrap_err();
    assert!(e.to_string().contains("302"), "{e}");

    assert_eq!(elsewhere.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn identification_over_the_network_is_read_only() {
    let sim = fake(None);
    let server = serve(Some(sim.clone()), Mode::Moonraker, String::new()).await;
    let found = identify_at(
        server.endpoint(),
        TokioClock::shared(),
        NetConfig::loopback_for_tests(),
    )
    .await
    .unwrap();
    assert!(!found.needs_key);
    assert_eq!(found.identity.as_deref(), Some("cpu:10000000a1b2c3d4"));
    assert!(sim.requests().iter().all(|r| r.starts_with("GET ")));
    assert!(server.keys.lock().unwrap().iter().all(|k| k == "-"));

    // With a key set on Moonraker: it needs one; still no key sent.
    let server = serve(Some(fake(Some(KEY))), Mode::Moonraker, String::new()).await;
    let found = identify_at(
        server.endpoint(),
        TokioClock::shared(),
        NetConfig::loopback_for_tests(),
    )
    .await
    .unwrap();
    assert!(found.needs_key);
}
