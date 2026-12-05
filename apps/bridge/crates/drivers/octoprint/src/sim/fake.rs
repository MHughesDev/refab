//! The fake OctoPrint's state machine, REST handler and push socket.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use refab_driver::conformance::SimControl;
use refab_driver::transport::memory::{
    MemoryMessageTransport, MemoryRequestTransport, MessagePeer, PeerConnection, PlugHandle,
    message_link,
};
use refab_driver::transport::{Body, Method, Request, Response};
use refab_driver::{Message, TransportError};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::fixtures;

/// How the fake behaves.
#[derive(Clone, Debug)]
pub struct FakeConfig {
    /// The only API key it accepts (`403` otherwise).
    pub api_key: String,
    /// Simulated time per G-code line while printing.
    pub line_time: Duration,
    /// How often `current` messages go out on the push socket.
    pub push_interval: Duration,
    /// Serve the push socket (otherwise it hangs up at once).
    pub push_socket: bool,
    /// OctoPrint is connected to its printer.
    pub printer_connected: bool,
    /// The printer's `M115` reply line, shown in the terminal log.
    pub m115_reply: Option<String>,
    /// Send a `FirmwareData` event when the socket is authenticated.
    pub firmware_data_event: bool,
    /// Answer every request with this redirect (a `Location`).
    pub redirect_to: Option<String>,
}

impl Default for FakeConfig {
    fn default() -> Self {
        FakeConfig {
            api_key: "FAKEOCTOPRINTAPIKEY0123456789ABC".into(),
            line_time: Duration::from_millis(10),
            push_interval: Duration::from_millis(20),
            push_socket: true,
            printer_connected: true,
            m115_reply: Some(
                "FIRMWARE_NAME:Marlin 2.1.2.1 (Jun 20 2023 00:00:00) SOURCE_CODE_URL:github.com/MarlinFirmware/Marlin PROTOCOL_VERSION:1.0 MACHINE_TYPE:Ender-3 EXTRUDER_COUNT:1 UUID:00000000-0000-4000-8000-000000000000"
                    .into(),
            ),
            firmware_data_event: false,
            redirect_to: None,
        }
    }
}

/// What the fake's printer is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    NoPrinter,
    Operational,
    Printing,
    Paused,
    /// Cancelling, for this many more ticks.
    Cancelling(u32),
    Error(String),
}

/// One request the fake received.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: Method,
    pub path: String,
    /// The JSON body, if any.
    pub json: Option<Value>,
    /// The uploaded file's name and its multipart form fields, if an upload.
    pub upload: Option<String>,
    /// It carried the right API key.
    pub key_ok: bool,
}

#[derive(Debug)]
struct Job {
    path: String,
    total: usize,
    line: usize,
}

#[derive(Debug)]
struct State {
    cfg: FakeConfig,
    phase: Phase,
    job: Option<Job>,
    /// The selected file and the last job's completion (kept after it ends).
    selected: Option<String>,
    completion: Option<f64>,
    /// Uploaded files: path → G-code line count.
    files: BTreeMap<String, usize>,
    tool: (f64, f64),
    bed: (f64, f64),
    requests: Vec<Recorded>,
    sessions: Vec<String>,
    peers: Vec<(u64, mpsc::Sender<Message>)>,
    next_peer: u64,
    logs: Vec<String>,
    events: Vec<Value>,
}

impl State {
    fn new(cfg: FakeConfig) -> Self {
        let phase = if cfg.printer_connected {
            Phase::Operational
        } else {
            Phase::NoPrinter
        };
        State {
            cfg,
            phase,
            job: None,
            selected: None,
            completion: None,
            files: BTreeMap::new(),
            tool: (21.0, 0.0),
            bed: (20.5, 0.0),
            requests: Vec::new(),
            sessions: Vec::new(),
            peers: Vec::new(),
            next_peer: 0,
            logs: Vec::new(),
            events: Vec::new(),
        }
    }

    fn connected(&self) -> bool {
        !matches!(self.phase, Phase::NoPrinter | Phase::Error(_))
    }

    fn state_text(&self) -> String {
        match &self.phase {
            Phase::NoPrinter => "Offline".into(),
            Phase::Operational => "Operational".into(),
            Phase::Printing => "Printing".into(),
            Phase::Paused => "Paused".into(),
            Phase::Cancelling(_) => "Cancelling".into(),
            Phase::Error(_) => "Error".into(),
        }
    }

    fn flags(&self) -> Value {
        let p = &self.phase;
        json!({
            "operational": self.connected(),
            "printing": *p == Phase::Printing,
            "cancelling": matches!(p, Phase::Cancelling(_)),
            "pausing": false,
            "resuming": false,
            "finishing": false,
            "paused": *p == Phase::Paused,
            "error": matches!(p, Phase::Error(_)),
            "ready": *p == Phase::Operational,
            "closedOrError": matches!(p, Phase::NoPrinter | Phase::Error(_)),
            "sdReady": false,
        })
    }

    fn error_text(&self) -> String {
        match &self.phase {
            Phase::Error(e) => e.clone(),
            _ => String::new(),
        }
    }

    fn state_json(&self) -> Value {
        json!({"text": self.state_text(), "flags": self.flags(), "error": self.error_text()})
    }

    fn file_json(&self) -> Value {
        match &self.selected {
            Some(p) => json!({"name": p, "path": p, "display": p, "origin": "local",
                              "size": 1000, "date": 1764720000}),
            None => json!({"name": null, "path": null, "display": null, "origin": null,
                           "size": null, "date": null}),
        }
    }

    fn progress_json(&self) -> Value {
        let left = self.job.as_ref().map(|j| (j.total - j.line) as f64 * 0.01);
        json!({"completion": self.completion, "filepos": null, "printTime": null,
               "printTimeLeft": left, "printTimeLeftOrigin": "estimate"})
    }

    fn reading(r: (f64, f64)) -> Value {
        json!({"actual": r.0, "target": r.1, "offset": 0})
    }

    fn printer_json(&self) -> Value {
        let mut v: Value = serde_json::from_str(fixtures::PRINTER_OPERATIONAL).expect("fixture");
        v["state"] = self.state_json();
        v["temperature"]["tool0"] = State::reading(self.tool);
        v["temperature"]["bed"] = State::reading(self.bed);
        v
    }

    fn job_json(&self) -> Value {
        let mut v: Value = serde_json::from_str(fixtures::JOB_PRINTING).expect("fixture");
        v["job"]["file"] = self.file_json();
        v["progress"] = self.progress_json();
        v["state"] = json!(self.state_text());
        v["error"] = json!(self.error_text());
        v
    }

    fn connection_json(&self) -> Value {
        let fixture = if self.connected() {
            fixtures::CONNECTION_OPERATIONAL
        } else {
            fixtures::CONNECTION_CLOSED
        };
        let mut v: Value = serde_json::from_str(fixture).expect("fixture");
        v["current"]["state"] = json!(match &self.phase {
            Phase::NoPrinter => "Closed".to_owned(),
            _ => self.state_text(),
        });
        v
    }

    fn current_json(&mut self) -> Value {
        let mut v: Value = serde_json::from_str(fixtures::PUSH_CURRENT_PRINTING).expect("fixture");
        let c = &mut v["current"];
        c["state"] = self.state_json();
        c["job"]["file"] = self.file_json();
        c["progress"] = self.progress_json();
        c["temps"] = json!([{
            "time": 1764721985,
            "tool0": {"actual": self.tool.0, "target": self.tool.1},
            "bed": {"actual": self.bed.0, "target": self.bed.1},
        }]);
        c["logs"] = json!(std::mem::take(&mut self.logs));
        c["busyFiles"] = json!([]);
        v
    }

    /// Sends to every authenticated push socket; a full or closed one is
    /// skipped (OctoPrint throttles too).
    fn broadcast(&mut self, msg: &Value) {
        let text = msg.to_string();
        self.peers.retain(|(_, tx)| {
            !matches!(
                tx.try_send(Message::Text(text.clone())),
                Err(mpsc::error::TrySendError::Closed(_))
            )
        });
    }

    fn tick(&mut self) {
        for (r, step) in [(&mut self.tool, 2.0), (&mut self.bed, 1.0)] {
            let goal = if r.1 > 0.0 { r.1 } else { 21.0 };
            if (r.0 - goal).abs() <= step {
                r.0 = goal;
            } else if r.0 < goal {
                r.0 += step;
            } else {
                r.0 -= step;
            }
        }
        match self.phase.clone() {
            Phase::Printing => {
                if let Some(job) = self.job.as_mut() {
                    job.line += 1;
                    self.completion = Some(job.line as f64 * 100.0 / job.total as f64);
                    if job.line >= job.total {
                        let path = job.path.clone();
                        self.job = None;
                        self.completion = Some(100.0);
                        self.phase = Phase::Operational;
                        let mut ev: Value =
                            serde_json::from_str(fixtures::PUSH_EVENT_PRINT_DONE).expect("fixture");
                        ev["event"]["payload"]["name"] = json!(path);
                        ev["event"]["payload"]["path"] = json!(path);
                        self.events.push(ev);
                    }
                }
            }
            Phase::Cancelling(n) if n > 0 => self.phase = Phase::Cancelling(n - 1),
            Phase::Cancelling(_) => {
                self.job = None;
                self.phase = Phase::Operational;
                self.events
                    .push(json!({"event": {"type": "PrintCancelled", "payload": {}}}));
            }
            _ => {}
        }
    }

    /// The host restarted: no job, no sockets, no sessions.
    fn reset_host(&mut self) {
        self.job = None;
        self.selected = None;
        self.completion = None;
        self.phase = if self.cfg.printer_connected {
            Phase::Operational
        } else {
            Phase::NoPrinter
        };
        self.peers.clear();
        self.sessions.clear();
        self.logs.clear();
        self.events.clear();
        self.tool.1 = 0.0;
        self.bed.1 = 0.0;
    }
}

type Shared = Arc<Mutex<State>>;

fn lock(s: &Mutex<State>) -> MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// The fake OctoPrint. Dropping every handle (and the driver's transports)
/// stops its tasks.
#[derive(Clone, Debug)]
pub struct FakeOctoPrint {
    state: Shared,
    http_plug: PlugHandle,
    push_plug: PlugHandle,
}

/// Pulls the fake's "cable": the host goes away, and comes back restarted.
#[derive(Clone, Debug)]
pub struct FakeControl(FakeOctoPrint);

impl SimControl for FakeControl {
    fn unplug(&mut self) {
        self.0.http_plug.unplug();
        self.0.push_plug.unplug();
        lock(&self.0.state).reset_host();
    }

    fn replug(&mut self) {
        self.0.http_plug.replug();
        self.0.push_plug.replug();
    }
}

fn response(status: u16, body: &Value) -> Response {
    let mut r = Response::new(status, body.to_string().into_bytes());
    r.headers
        .push(("Content-Type".into(), "application/json".into()));
    r
}

fn status(status: u16, text: &str) -> Response {
    Response::new(status, text.as_bytes().to_vec())
}

fn count_lines(content: &[u8]) -> usize {
    String::from_utf8_lossy(content)
        .lines()
        .map(|l| l.split(';').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .count()
}

impl FakeOctoPrint {
    /// Starts the fake (inside a tokio runtime): its REST transport and its
    /// push socket transport, for the driver.
    pub fn start(cfg: FakeConfig) -> (Self, MemoryRequestTransport, MemoryMessageTransport) {
        let state: Shared = Arc::new(Mutex::new(State::new(cfg.clone())));
        let weak = Arc::downgrade(&state);
        let (http, http_plug) = MemoryRequestTransport::new(move |req: Request| {
            let weak = weak.clone();
            async move {
                match weak.upgrade() {
                    Some(s) => handle(&s, req).await,
                    None => Err(TransportError::Unavailable("fake stopped".into())),
                }
            }
        });
        let (push, peer, push_plug) = message_link(64);
        tokio::spawn(accept(Arc::downgrade(&state), peer));
        tokio::spawn(ticker(Arc::downgrade(&state), cfg));
        (
            FakeOctoPrint {
                state,
                http_plug,
                push_plug,
            },
            http,
            push,
        )
    }

    pub fn control(&self) -> FakeControl {
        FakeControl(self.clone())
    }

    /// Every request received so far.
    pub fn requests(&self) -> Vec<Recorded> {
        lock(&self.state).requests.clone()
    }

    pub fn clear_requests(&self) {
        lock(&self.state).requests.clear();
    }

    pub fn phase(&self) -> Phase {
        lock(&self.state).phase.clone()
    }

    /// Someone pauses the print on OctoPrint's screen (or a plugin does).
    pub fn pause_from_panel(&self) {
        let mut s = lock(&self.state);
        if s.phase == Phase::Printing {
            s.phase = Phase::Paused;
        }
    }

    /// Someone cancels the print on OctoPrint.
    pub fn cancel_from_panel(&self) {
        let mut s = lock(&self.state);
        if matches!(s.phase, Phase::Printing | Phase::Paused) {
            s.phase = Phase::Cancelling(3);
        }
    }

    /// OctoPrint connects to (or loses) its printer.
    pub fn set_printer_connected(&self, on: bool) {
        let mut s = lock(&self.state);
        s.cfg.printer_connected = on;
        if on && !s.connected() {
            s.phase = Phase::Operational;
        } else if !on {
            s.job = None;
            s.phase = Phase::NoPrinter;
        }
    }

    /// The printer reports a fatal error.
    pub fn set_error(&self, message: &str) {
        let mut s = lock(&self.state);
        s.job = None;
        s.phase = Phase::Error(message.into());
    }

    /// Number of authenticated push sockets.
    pub fn push_clients(&self) -> usize {
        lock(&self.state).peers.len()
    }

    pub fn tool_target(&self) -> f64 {
        lock(&self.state).tool.1
    }
}

async fn ticker(state: Weak<Mutex<State>>, cfg: FakeConfig) {
    let per_push = (cfg.push_interval.as_nanos() / cfg.line_time.as_nanos().max(1)).max(1) as u64;
    let mut n: u64 = 0;
    loop {
        tokio::time::sleep(cfg.line_time).await;
        let Some(s) = state.upgrade() else { return };
        let mut s = lock(&s);
        s.tick();
        n += 1;
        let events = std::mem::take(&mut s.events);
        for ev in &events {
            s.broadcast(ev);
        }
        if n.is_multiple_of(per_push) || !events.is_empty() {
            let cur = s.current_json();
            s.broadcast(&cur);
        }
    }
}

async fn accept(state: Weak<Mutex<State>>, mut peer: MessagePeer) {
    while let Some(conn) = peer.accept().await {
        tokio::spawn(serve_peer(state.clone(), conn));
    }
}

async fn serve_peer(state: Weak<Mutex<State>>, mut conn: PeerConnection) {
    let serve = state
        .upgrade()
        .map(|s| lock(&s).cfg.push_socket)
        .unwrap_or(false);
    if !serve {
        return; // hangs up at once
    }
    let mut id = None;
    loop {
        tokio::select! {
            () = conn.closed.wait() => break,
            msg = conn.incoming.recv() => {
                let Some(Message::Text(text)) = msg else { break };
                let Some(s) = state.upgrade() else { break };
                let mut s = lock(&s);
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                if let Some(auth) = v.get("auth").and_then(Value::as_str) {
                    let ok = auth
                        .split_once(':')
                        .is_some_and(|(_, session)| s.sessions.iter().any(|x| x == session));
                    if ok && id.is_none() {
                        let n = s.next_peer;
                        s.next_peer += 1;
                        id = Some(n);
                        let _ = conn.outgoing.try_send(Message::Text(
                            fixtures::PUSH_CONNECTED.to_owned(),
                        ));
                        if s.cfg.firmware_data_event {
                            let _ = conn.outgoing.try_send(Message::Text(
                                fixtures::PUSH_EVENT_FIRMWARE_DATA.to_owned(),
                            ));
                        }
                        let cur = s.current_json();
                        let _ = conn.outgoing.try_send(Message::Text(cur.to_string()));
                        s.peers.push((n, conn.outgoing.clone()));
                    }
                }
            }
        }
    }
    if let (Some(n), Some(s)) = (id, state.upgrade()) {
        lock(&s).peers.retain(|(p, _)| *p != n);
    }
}

async fn handle(state: &Shared, req: Request) -> Result<Response, TransportError> {
    let key_ok = {
        let s = lock(state);
        req.header_value("X-Api-Key") == Some(s.cfg.api_key.as_str())
    };
    // Read an upload outside the lock.
    let (upload, content) = match &req.body {
        Body::FileUpload { file_name, path } => {
            let content = tokio::fs::read(path).await.map_err(TransportError::Io)?;
            (Some(file_name.clone()), Some(content))
        }
        _ => (None, None),
    };
    let json: Option<Value> = match &req.body {
        Body::Bytes(b) => serde_json::from_slice(b).ok(),
        _ => None,
    };
    let mut s = lock(state);
    s.requests.push(Recorded {
        method: req.method,
        path: req.path.clone(),
        json: json.clone(),
        upload: upload.clone(),
        key_ok,
    });
    if let Some(to) = s.cfg.redirect_to.clone() {
        let mut r = status(302, "");
        r.headers.push(("Location".into(), to));
        return Ok(r);
    }
    // OctoPrint's login page needs no key (hand-written, not OctoPrint's).
    if req.method == Method::Get && req.path == "/login/" {
        return Ok(status(
            200,
            "<!doctype html><title>OctoPrint Login</title><form></form>",
        ));
    }
    if !key_ok {
        return Ok(status(403, "Forbidden"));
    }
    let body = json.unwrap_or(Value::Null);
    let cmd = body.get("command").and_then(Value::as_str).unwrap_or("");
    let path = req.path.as_str();
    let r = match (req.method, path) {
        (Method::Get, "/api/version") => response(
            200,
            &serde_json::from_str(fixtures::VERSION).expect("fixture"),
        ),
        (Method::Get, "/api/connection") => response(200, &s.connection_json()),
        (Method::Get, "/api/printerprofiles") => response(
            200,
            &serde_json::from_str(fixtures::PRINTER_PROFILES).expect("fixture"),
        ),
        (Method::Get, "/api/printer") if s.connected() => response(200, &s.printer_json()),
        (Method::Get, "/api/printer") => status(409, "Printer is not operational"),
        (Method::Get, "/api/job") => response(200, &s.job_json()),
        (Method::Post, "/api/login") if body.get("passive") == Some(&json!(true)) => {
            let v: Value = serde_json::from_str(fixtures::LOGIN).expect("fixture");
            let session = v["session"].as_str().unwrap_or("").to_owned();
            s.sessions.push(session);
            response(200, &v)
        }
        (Method::Post, "/api/files/local") => match (upload, content) {
            (Some(name), Some(content)) => {
                if s.job.as_ref().is_some_and(|j| j.path == name) {
                    status(409, "file is being printed")
                } else {
                    let lines = count_lines(&content);
                    s.files.insert(name.clone(), lines);
                    let mut v: Value = serde_json::from_str(fixtures::UPLOAD).expect("fixture");
                    let f = &mut v["files"]["local"];
                    f["name"] = json!(name);
                    f["path"] = json!(name);
                    f["display"] = json!(name);
                    response(201, &v)
                }
            }
            _ => status(400, "no file"),
        },
        (Method::Post, p) if p.starts_with("/api/files/local/") => {
            let name = p.trim_start_matches("/api/files/local/").to_owned();
            match s.files.get(&name).copied() {
                None => status(404, "Not Found"),
                Some(_) if cmd != "select" => status(400, "unknown command"),
                Some(_) if s.phase != Phase::Operational => status(409, "printer busy"),
                Some(lines) => {
                    s.selected = Some(name.clone());
                    s.completion = Some(0.0);
                    if body.get("print") == Some(&json!(true)) {
                        s.job = Some(Job {
                            path: name,
                            total: lines.max(1),
                            line: 0,
                        });
                        s.phase = Phase::Printing;
                    }
                    status(204, "")
                }
            }
        }
        (Method::Post, "/api/job") => {
            let action = body.get("action").and_then(Value::as_str);
            match (cmd, action, s.phase.clone()) {
                ("pause", Some("pause"), Phase::Printing) => {
                    s.phase = Phase::Paused;
                    status(204, "")
                }
                ("pause", Some("resume"), Phase::Paused) => {
                    s.phase = Phase::Printing;
                    status(204, "")
                }
                ("cancel", _, Phase::Printing | Phase::Paused) => {
                    s.phase = Phase::Cancelling(3);
                    status(204, "")
                }
                _ => status(409, "Printer is not printing"),
            }
        }
        (Method::Post, "/api/printer/command") if s.connected() => {
            let mut cmds: Vec<String> = body
                .get("commands")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(c) = body.get("command").and_then(Value::as_str) {
                cmds.push(c.to_owned());
            }
            for c in cmds {
                s.logs.push(format!("Send: {c}"));
                match c.trim() {
                    "M112" => {
                        s.job = None;
                        s.phase = Phase::Error("Printer halted. kill() called!".into());
                    }
                    "M115" => {
                        if let Some(reply) = s.cfg.m115_reply.clone() {
                            s.logs.push(format!("Recv: {reply}"));
                        }
                        s.logs.push("Recv: ok".into());
                    }
                    _ => s.logs.push("Recv: ok".into()),
                }
            }
            status(204, "")
        }
        (Method::Post, "/api/printer/command") => status(409, "Printer is not operational"),
        (Method::Post, "/api/printer/tool") if s.connected() && cmd == "target" => {
            if let Some(t) = body["targets"].get("tool0").and_then(Value::as_f64) {
                s.tool.1 = t;
            }
            status(204, "")
        }
        (Method::Post, "/api/printer/bed") if s.connected() && cmd == "target" => {
            if let Some(t) = body.get("target").and_then(Value::as_f64) {
                s.bed.1 = t;
            }
            status(204, "")
        }
        (Method::Post, "/api/printer/printhead") if s.connected() => {
            if matches!(s.phase, Phase::Printing | Phase::Cancelling(_)) {
                status(409, "Printer is currently printing")
            } else if matches!(cmd, "home" | "jog") {
                status(204, "")
            } else {
                status(400, "unknown command")
            }
        }
        (Method::Post, "/api/printer/tool" | "/api/printer/bed" | "/api/printer/printhead") => {
            status(409, "Printer is not operational")
        }
        _ => status(404, "Not Found"),
    };
    Ok(r)
}
