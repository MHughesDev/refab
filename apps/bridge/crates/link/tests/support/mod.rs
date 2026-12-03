//! An in-process fake Device Hub for the link's tests: the pairing and
//! device-auth requests over plain HTTP/1.1 on 127.0.0.1, and the `/hub`
//! WebSocket. Test-only keys and tokens; nothing here is a real secret.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use refab_link::handler::{CommandHandler, SnapshotProvider};
use refab_link::{ApiBase, Cloud, DeviceIdentity, MemoryKeyStore};
use refab_protocol::events::StateSnapshot;
use refab_protocol::pairing::{
    AuthErrorBody, AuthErrorCode, Challenge, ChallengeRequest, ChallengeResponse, DevicePublicKey,
    PairRequest, PairResponse, PairingCode, SessionRequest, SessionResponse,
};
use refab_protocol::token::{TokenKeySet, TokenSigner};
use refab_protocol::{Ack, AckStatus, Command, DeviceId, KeyId, MessageId, Secret, Timestamp};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

/// The pairing code the fake hub accepts.
pub const PAIRING_CODE: &str = "7K3M9QXZ";
/// The device ID it hands out.
pub const DEVICE_ID: &str = "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W";
/// How long a test waits for anything.
pub const WAIT: Duration = Duration::from_secs(10);

/// A test-only approval-token signer. Never use it anywhere else.
pub fn test_only_signer() -> TokenSigner {
    TokenSigner::from_secret_bytes(KeyId::parse("test-only-1").unwrap(), &[42; 32])
}

/// The key set the fake hub pins on the bridge.
pub fn test_key_set() -> TokenKeySet {
    TokenKeySet {
        keys: vec![test_only_signer().public_key()],
    }
}

pub fn device_id() -> DeviceId {
    DeviceId::parse(DEVICE_ID).unwrap()
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn ts(secs: i64) -> Value {
    serde_json::to_value(Timestamp::from_unix_seconds(secs).unwrap()).unwrap()
}

/// A cloud client for `hub` and a store paired with it.
pub async fn paired(hub: &FakeHub) -> (Cloud, Arc<MemoryKeyStore>, DeviceIdentity) {
    let cloud = Cloud::new(hub.api()).unwrap();
    let store = Arc::new(MemoryKeyStore::new());
    let code = PairingCode::parse(PAIRING_CODE).unwrap();
    let identity = cloud
        .pair(code, None, &test_key_set(), store.as_ref())
        .await
        .unwrap();
    (cloud, store, identity)
}

/// What the fake hub saw and how it behaves. Tests read and change it.
pub struct HubState {
    /// The key set `/devices/pair` answers with.
    pub key_set: TokenKeySet,
    /// The public key paired last.
    pub paired_key: Option<DevicePublicKey>,
    /// Names sent with pairing requests.
    pub pair_names: Vec<Option<String>>,
    /// Challenges handed out and not yet used.
    pub challenges: HashMap<String, DeviceId>,
    /// Session tokens handed out and not yet used.
    pub sessions: HashSet<String>,
    /// Every session token ever handed out.
    pub issued_tokens: Vec<String>,
    /// Signatures that verified.
    pub verified_signatures: u32,
    /// Signatures that did not.
    pub bad_signatures: u32,
    /// Upgrades refused for a missing or used token.
    pub refused_upgrades: u32,
    /// Answer `revoked` to challenges.
    pub revoked: bool,
    /// Auto-answer pings with this offset (seconds); `None`: no pong.
    pub pong_offset_secs: Option<i64>,
    /// Every request, as `METHOD /path`.
    pub requests: Vec<String>,
    counter: u64,
}

/// One WebSocket connection, from the hub's side.
pub struct HubConn {
    from_bridge: mpsc::UnboundedReceiver<Value>,
    to_bridge: mpsc::UnboundedSender<HubOut>,
}

/// What the hub does on a connection.
pub enum HubOut {
    Text(String),
    Close,
    /// Drop the TCP connection without a close frame.
    Drop,
}

impl HubConn {
    /// The next message from the bridge.
    pub async fn recv(&mut self) -> Value {
        tokio::time::timeout(WAIT, self.from_bridge.recv())
            .await
            .expect("the bridge sent nothing in time")
            .expect("the connection ended")
    }

    /// The next message other than a ping.
    pub async fn recv_no_ping(&mut self) -> Value {
        loop {
            let v = self.recv().await;
            if v["type"] != "ping" {
                return v;
            }
        }
    }

    /// Whatever arrives within `quiet`, pings left out.
    pub async fn drain(&mut self, quiet: Duration) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(Some(v)) = tokio::time::timeout(quiet, self.from_bridge.recv()).await {
            if v["type"] != "ping" {
                out.push(v);
            }
        }
        out
    }

    pub fn send(&self, v: Value) {
        let _ = self.to_bridge.send(HubOut::Text(v.to_string()));
    }

    pub fn send_text(&self, text: &str) {
        let _ = self.to_bridge.send(HubOut::Text(text.to_owned()));
    }

    pub fn close(&self) {
        let _ = self.to_bridge.send(HubOut::Close);
    }

    pub fn drop_tcp(&self) {
        let _ = self.to_bridge.send(HubOut::Drop);
    }
}

/// The fake hub.
pub struct FakeHub {
    pub addr: SocketAddr,
    pub state: Arc<Mutex<HubState>>,
    conns: mpsc::UnboundedReceiver<HubConn>,
}

impl FakeHub {
    pub async fn start() -> FakeHub {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(HubState {
            key_set: test_key_set(),
            paired_key: None,
            pair_names: Vec::new(),
            challenges: HashMap::new(),
            sessions: HashSet::new(),
            issued_tokens: Vec::new(),
            verified_signatures: 0,
            bad_signatures: 0,
            refused_upgrades: 0,
            revoked: false,
            pong_offset_secs: Some(0),
            requests: Vec::new(),
            counter: 0,
        }));
        let (conn_tx, conns) = mpsc::unbounded_channel();
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, shared.clone(), conn_tx.clone()));
            }
        });
        FakeHub { addr, state, conns }
    }

    pub fn api(&self) -> ApiBase {
        ApiBase::parse(&format!("http://{}", self.addr)).unwrap()
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.state.lock().unwrap()
    }

    /// The next WebSocket connection the bridge opens.
    pub async fn next_conn(&mut self) -> HubConn {
        tokio::time::timeout(WAIT, self.conns.recv())
            .await
            .expect("the bridge did not connect in time")
            .unwrap()
    }

    /// A connection that arrives within `within`, if any.
    pub async fn maybe_conn(&mut self, within: Duration) -> Option<HubConn> {
        tokio::time::timeout(within, self.conns.recv())
            .await
            .ok()
            .flatten()
    }
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::new();
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let mut chunk = [0u8; 1024];
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        let mut chunk = [0u8; 1024];
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

async fn respond(stream: &mut TcpStream, status: u16, body: &Value) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        _ => "Error",
    };
    let body = body.to_string();
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn refusal(code: AuthErrorCode) -> Value {
    serde_json::to_value(AuthErrorBody {
        error: code,
        message: None,
    })
    .unwrap()
}

async fn serve(
    mut stream: TcpStream,
    state: Arc<Mutex<HubState>>,
    conns: mpsc::UnboundedSender<HubConn>,
) {
    let Some(request) = read_request(&mut stream).await else {
        return;
    };
    state
        .lock()
        .unwrap()
        .requests
        .push(format!("{} {}", request.method, request.path));
    let (status, answer) = match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/devices/pair") => pair(&state, &request.body),
        ("POST", "/devices/challenge") => challenge(&state, &request.body),
        ("POST", "/devices/session") => session(&state, &request.body),
        ("GET", "/hub") => {
            return upgrade(stream, &state, &request, conns).await;
        }
        _ => (404, json!({})),
    };
    respond(&mut stream, status, &answer).await;
}

fn pair(state: &Mutex<HubState>, body: &[u8]) -> (u16, Value) {
    let Ok(request) = serde_json::from_slice::<PairRequest>(body) else {
        return (400, refusal(AuthErrorCode::Malformed));
    };
    if request.code.expose() != PAIRING_CODE {
        return (400, refusal(AuthErrorCode::InvalidCode));
    }
    let mut s = state.lock().unwrap();
    s.paired_key = Some(request.public_key);
    s.pair_names.push(request.name);
    let answer = PairResponse {
        device_id: device_id(),
        token_keys: s.key_set.clone(),
    };
    (200, serde_json::to_value(answer).unwrap())
}

fn challenge(state: &Mutex<HubState>, body: &[u8]) -> (u16, Value) {
    let Ok(request) = serde_json::from_slice::<ChallengeRequest>(body) else {
        return (400, refusal(AuthErrorCode::Malformed));
    };
    let mut s = state.lock().unwrap();
    if s.revoked || request.device_id != device_id() || s.paired_key.is_none() {
        return (401, refusal(AuthErrorCode::Revoked));
    }
    s.counter += 1;
    let mut bytes = [0u8; 32];
    bytes[..8].copy_from_slice(&s.counter.to_be_bytes());
    bytes[8..16].copy_from_slice(&(now_secs() as u64).to_be_bytes());
    let challenge = Challenge::from_bytes(bytes);
    s.challenges
        .insert(challenge.to_string(), request.device_id);
    (
        200,
        serde_json::to_value(ChallengeResponse { challenge }).unwrap(),
    )
}

fn session(state: &Mutex<HubState>, body: &[u8]) -> (u16, Value) {
    let Ok(request) = serde_json::from_slice::<SessionRequest>(body) else {
        return (400, refusal(AuthErrorCode::Malformed));
    };
    let mut s = state.lock().unwrap();
    // Single use: the challenge is gone whatever happens next.
    match s.challenges.remove(&request.challenge.to_string()) {
        Some(owner) if owner == request.device_id => {}
        _ => return (401, refusal(AuthErrorCode::ChallengeInvalid)),
    }
    let key = s.paired_key.expect("paired");
    if key
        .verify_auth(&request.device_id, &request.challenge, &request.signature)
        .is_err()
    {
        s.bad_signatures += 1;
        return (401, refusal(AuthErrorCode::BadSignature));
    }
    s.verified_signatures += 1;
    s.counter += 1;
    let token = format!("test-session-token-{}-{}", s.counter, now_secs());
    s.sessions.insert(token.clone());
    s.issued_tokens.push(token.clone());
    let answer = SessionResponse {
        session_token: Secret::new(token),
    };
    (200, serde_json::to_value(answer).unwrap())
}

async fn upgrade(
    mut stream: TcpStream,
    state: &Arc<Mutex<HubState>>,
    request: &Request,
    conns: mpsc::UnboundedSender<HubConn>,
) {
    let token = request
        .headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned);
    let accepted = token.is_some_and(|t| state.lock().unwrap().sessions.remove(&t));
    let key = request.headers.get("sec-websocket-key").cloned();
    let (true, Some(key)) = (accepted, key) else {
        state.lock().unwrap().refused_upgrades += 1;
        respond(&mut stream, 401, &json!({})).await;
        return;
    };
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
        derive_accept_key(key.as_bytes())
    );
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let mut ws = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
    let (from_tx, from_bridge) = mpsc::unbounded_channel();
    let (to_bridge, mut to_rx) = mpsc::unbounded_channel();
    let _ = conns.send(HubConn {
        from_bridge,
        to_bridge,
    });
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                frame = ws.next() => match frame {
                    Some(Ok(Message::Text(text))) => {
                        let value: Value = serde_json::from_str(text.as_str()).unwrap();
                        if value["type"] == "ping" {
                            let offset = state.lock().unwrap().pong_offset_secs;
                            if let Some(offset) = offset {
                                let pong = pong(&value["id"], now_secs() + offset);
                                if ws.send(Message::text(pong.to_string())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        if from_tx.send(value).is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                out = to_rx.recv() => match out {
                    Some(HubOut::Text(text)) => {
                        if ws.send(Message::text(text)).await.is_err() {
                            break;
                        }
                    }
                    Some(HubOut::Close) => {
                        let _ = ws.close(None).await;
                        break;
                    }
                    Some(HubOut::Drop) | None => break,
                },
            }
        }
    });
}

static HUB_IDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A fresh `hub_…` message ID.
pub fn hub_id() -> Value {
    let n = HUB_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    json!(format!("hub_01JD7X8K3M5N6P7Q8R9S{n:06}"))
}

/// A `pong` answering `ping_id` with `server_time` (Unix seconds).
pub fn pong(ping_id: &Value, server_time: i64) -> Value {
    json!({
        "v": 0, "type": "pong", "id": hub_id(), "ts": ts(now_secs()),
        "payload": {"server_time": ts(server_time), "ping_id": ping_id},
    })
}

/// A command ID `cmd_…` numbered `n` (0..100).
pub fn cmd_id(n: u32) -> String {
    format!("cmd_01JD7X8K3M5N6P7Q8R9S0T1V{n:02}")
}

pub const PRINTER: &str = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
pub const JOB: &str = "job_01JD7X8K3M5N6P7Q8R9S0T1V2W";

/// A `job.pause` command, valid for 60 s from now.
pub fn pause_command(n: u32) -> Value {
    json!({
        "v": 0, "type": "job.pause", "id": cmd_id(n),
        "ts": ts(now_secs()), "expires_at": ts(now_secs() + 60),
        "printer_id": PRINTER, "payload": {"job_id": JOB},
    })
}

/// Another printer.
pub const PRINTER_B: &str = "prn_01JD7X8K3M5N6P7Q8R9S0T1V3X";

/// A `job.start` for `printer`, valid for 60 s, with a test-only token (the
/// test handler does not verify it).
pub fn start_command(n: u32, printer: &str) -> Value {
    use refab_protocol::token::{Approval, ApprovalClaims, ApprovalToken};
    use refab_protocol::{AccountId, JobId, PrinterId, Sha256Hex, TokenId, UserId};
    let now = now_secs();
    let at = |s| Timestamp::from_unix_seconds(s).unwrap();
    let claims = ApprovalClaims {
        token_id: TokenId::parse("tok_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
        account_id: AccountId::parse("acc_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
        device_id: DeviceId::parse(DEVICE_ID).unwrap(),
        printer_id: PrinterId::parse(printer).unwrap(),
        job_id: JobId::parse(JOB).unwrap(),
        gcode_sha256: Sha256Hex::parse(&"ab".repeat(32)).unwrap(),
        approval: Approval::Human {
            by_user: UserId::parse("usr_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
            at: at(now),
        },
        bed_clear: None,
        issued_at: at(now),
        expires_at: at(now + 60),
    };
    let token = ApprovalToken::mint(claims, &test_only_signer()).unwrap();
    json!({
        "v": 0, "type": "job.start", "id": cmd_id(n),
        "ts": ts(now), "expires_at": ts(now + 60),
        "printer_id": printer, "payload": {"job_id": JOB, "token": token},
    })
}

/// A `printer.home` (X) for `printer`, valid for 60 s.
pub fn home_command(n: u32, printer: &str) -> Value {
    let now = now_secs();
    json!({
        "v": 0, "type": "printer.home", "id": cmd_id(n),
        "ts": ts(now), "expires_at": ts(now + 60),
        "printer_id": printer, "payload": {"axes": ["x"]},
    })
}

/// A `discovery.scan` (device-scoped), valid for 60 s.
pub fn scan_command(n: u32) -> Value {
    let now = now_secs();
    json!({
        "v": 0, "type": "discovery.scan", "id": cmd_id(n),
        "ts": ts(now), "expires_at": ts(now + 60), "payload": {},
    })
}

/// What a test handler does with each command.
pub type Decide = Box<dyn Fn(&Command) -> AckStatus + Send + Sync>;

/// A handler that records every command and acks as `decide` says. It can
/// hold one command type until released.
pub struct TestHandler {
    pub seen: Arc<Mutex<Vec<MessageId>>>,
    decide: Arc<Decide>,
    hold_type: Option<&'static str>,
    pub entered: Arc<Notify>,
    pub release: Arc<Notify>,
    /// IDs in the order their checks finished.
    pub decided: Arc<Mutex<Vec<MessageId>>>,
}

impl TestHandler {
    pub fn new(decide: Decide) -> Self {
        TestHandler {
            seen: Arc::new(Mutex::new(Vec::new())),
            decide: Arc::new(decide),
            hold_type: None,
            entered: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
            decided: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn accepting() -> Self {
        TestHandler::new(Box::new(|_| AckStatus::Accepted))
    }

    pub fn holding(mut self, kind: &'static str) -> Self {
        self.hold_type = Some(kind);
        self
    }

    /// IDs in the order their checks finished.
    pub fn decided(&self) -> Vec<String> {
        self.decided
            .lock()
            .unwrap()
            .iter()
            .map(|id| id.to_string())
            .collect()
    }

    pub fn seen(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|id| id.to_string())
            .collect()
    }
}

impl CommandHandler for TestHandler {
    fn handle(&self, command: Command) -> impl std::future::Future<Output = Ack> + Send + 'static {
        // Seen at receipt, in the order read.
        self.seen.lock().unwrap().push(command.id().clone());
        let hold = self.hold_type == Some(command.body().type_name());
        let (entered, release) = (self.entered.clone(), self.release.clone());
        let (decide, decided) = (self.decide.clone(), self.decided.clone());
        async move {
            if hold {
                entered.notify_one();
                release.notified().await;
            }
            decided.lock().unwrap().push(command.id().clone());
            Ack {
                command_id: command.id().clone(),
                status: decide(&command),
                detail: None,
            }
        }
    }
}

/// A snapshot provider with a fixed answer.
pub struct FixedSnapshot(pub StateSnapshot);

impl SnapshotProvider for FixedSnapshot {
    fn snapshot(&self) -> impl std::future::Future<Output = StateSnapshot> + Send {
        let snapshot = self.0.clone();
        async move { snapshot }
    }
}
