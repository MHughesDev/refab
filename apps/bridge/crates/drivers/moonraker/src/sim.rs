//! The fake Moonraker: answers the driver's HTTP requests from the recorded
//! responses in [`crate::fixtures`], and runs a small simulated Klipper
//! behind the WebSocket (spec: printer-driver-interface › Testing).
//!
//! A print takes simulated time ([`FakeMoonrakerConfig::line_time`] per
//! G-code line), status diffs go to subscribed WebSockets every
//! [`FakeMoonrakerConfig::status_interval`] and after every command, and the
//! test can make the printer do what a real one does on its own: pause from
//! its screen, run out of filament, shut down, lose Klipper, lose power.
//!
//! It answers over the in-memory transports ([`FakeMoonraker::wire`]) and,
//! through [`FakeMoonraker::handle_http`] and [`FakeMoonraker::serve_peer`],
//! behind a real server in tests.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use refab_driver::conformance::{SimControl, SimPrinter, Simulator};
use refab_driver::transport::memory::{
    MemoryMessageTransport, MemoryRequestTransport, MessagePeer, PeerConnection, PlugHandle,
    message_link,
};
use refab_driver::transport::{Body, Method, Request, Response};
use refab_driver::{Message, TokioClock, TransportError};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::api::split_query;
use crate::config::MoonrakerConfig;
use crate::driver::{API_KEY_HEADER, MoonrakerDriver};
use crate::fixtures;
use crate::rpc::{self, Incoming};

/// Which made-up printer the fake Moonraker is (see [`crate::fixtures`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SimModel {
    /// CoreXY 350 mm, probe and mesh, chamber heater, filament sensor.
    #[default]
    Voron,
    /// Cartesian 235 mm, no probe.
    Ender3,
}

/// How the fake Moonraker behaves.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeMoonrakerConfig {
    pub model: SimModel,
    /// When set, every request (and the WebSocket upgrade, behind a real
    /// server) needs this in `X-Api-Key`.
    pub api_key: Option<String>,
    /// Simulated time per G-code line of a print.
    pub line_time: Duration,
    /// How often status diffs go out.
    pub status_interval: Duration,
}

impl Default for FakeMoonrakerConfig {
    fn default() -> Self {
        FakeMoonrakerConfig {
            model: SimModel::Voron,
            api_key: None,
            line_time: Duration::from_millis(5),
            status_interval: Duration::from_millis(250),
        }
    }
}

struct SimPeer {
    id: u64,
    tx: mpsc::Sender<Message>,
    /// Subscribed objects (empty until `printer.objects.subscribe`).
    objects: Vec<String>,
    /// What this peer was last sent, per object.
    last: Map<String, Value>,
}

struct SimJob {
    lines: usize,
    pos: usize,
    size: u64,
}

struct SimState {
    cfg: FakeMoonrakerConfig,
    klippy_connected: bool,
    webhooks_state: String,
    webhooks_message: String,
    print_state: String,
    print_message: String,
    filename: String,
    print_duration: f64,
    job: Option<SimJob>,
    /// The last job's progress stays after it ends, as Klipper's does.
    last_progress: f64,
    is_paused: bool,
    idle_state: String,
    heaters: BTreeMap<String, (f64, f64)>,
    filament_detected: bool,
    /// Uploaded files: name → (lines, size).
    files: BTreeMap<String, (usize, u64)>,
    requests: Vec<String>,
    scripts: Vec<String>,
    peers: Vec<SimPeer>,
    next_peer: u64,
    eventtime: f64,
}

/// The fake Moonraker. Cheap to clone; every clone is the same printer.
#[derive(Clone)]
pub struct FakeMoonraker {
    st: Arc<Mutex<SimState>>,
}

impl std::fmt::Debug for FakeMoonraker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.lock();
        f.debug_struct("FakeMoonraker")
            .field("webhooks", &st.webhooks_state)
            .field("print_state", &st.print_state)
            .finish_non_exhaustive()
    }
}

fn json_response(status: u16, v: &Value) -> Response {
    let mut r = Response::new(status, v.to_string().into_bytes());
    r.headers
        .push(("Content-Type".into(), "application/json".into()));
    r
}

fn error_response(status: u16, message: &str) -> Response {
    json_response(
        status,
        &json!({"error": {"code": status, "message": message}}),
    )
}

fn ok_response() -> Response {
    json_response(200, &json!({"result": "ok"}))
}

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

impl FakeMoonraker {
    /// A powered-on, idle printer with Klipper ready.
    pub fn new(cfg: FakeMoonrakerConfig) -> Self {
        let mut heaters = BTreeMap::new();
        heaters.insert("extruder".to_owned(), (24.6, 0.0));
        heaters.insert("heater_bed".to_owned(), (23.9, 0.0));
        if cfg.model == SimModel::Voron {
            heaters.insert("heater_generic chamber_heater".to_owned(), (22.1, 0.0));
        }
        FakeMoonraker {
            st: Arc::new(Mutex::new(SimState {
                cfg,
                klippy_connected: true,
                webhooks_state: "ready".into(),
                webhooks_message: "Printer is ready".into(),
                print_state: "standby".into(),
                print_message: String::new(),
                filename: String::new(),
                print_duration: 0.0,
                job: None,
                last_progress: 0.0,
                is_paused: false,
                idle_state: "Idle".into(),
                heaters,
                filament_detected: true,
                files: BTreeMap::new(),
                requests: Vec::new(),
                scripts: Vec::new(),
                peers: Vec::new(),
                next_peer: 0,
                eventtime: 31571.0,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, SimState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The in-memory transports for a driver, and the cable. Starts the
    /// simulated Klipper (it stops when every handle is gone).
    pub fn wire(&self) -> (MemoryRequestTransport, MemoryMessageTransport, SimCable) {
        let me = self.clone();
        let (http, http_plug) = MemoryRequestTransport::new(move |req: Request| {
            let me = me.clone();
            async move { Ok(me.handle_http(req)) }
        });
        let (ws, peer, ws_plug) = message_link(256);
        self.serve(peer);
        self.start();
        (
            http,
            ws,
            SimCable {
                http_plug,
                ws_plug,
                sim: self.clone(),
            },
        )
    }

    /// A driver wired to this printer, and the cable.
    pub fn driver(&self, config: MoonrakerConfig) -> (MoonrakerDriver, SimCable) {
        let (http, ws, cable) = self.wire();
        (
            MoonrakerDriver::new(Box::new(http), Box::new(ws), TokioClock::shared(), config),
            cable,
        )
    }

    /// Runs the simulated Klipper: prints advance, heaters move, status
    /// goes out. Stops once every handle to this printer is gone.
    pub fn start(&self) {
        let weak: Weak<Mutex<SimState>> = Arc::downgrade(&self.st);
        let (line_time, interval) = {
            let st = self.lock();
            (st.cfg.line_time, st.cfg.status_interval)
        };
        tokio::spawn(async move {
            let mut since_push = Duration::ZERO;
            loop {
                tokio::time::sleep(line_time).await;
                let Some(st) = weak.upgrade() else {
                    return;
                };
                let me = FakeMoonraker { st };
                me.step(line_time);
                since_push += line_time;
                if since_push >= interval {
                    since_push = Duration::ZERO;
                    me.push();
                }
            }
        });
    }

    fn step(&self, dt: Duration) {
        let mut st = self.lock();
        st.eventtime += dt.as_secs_f64();
        for (temp, target) in st.heaters.values_mut() {
            let goal = if *target > 0.0 { *target } else { 22.0 };
            *temp = round1(*temp + (goal - *temp) * 0.05);
        }
        if st.print_state == "printing"
            && let Some(job) = &mut st.job
        {
            job.pos += 1;
            let done = job.pos >= job.lines;
            st.print_duration += dt.as_secs_f64();
            if done {
                st.print_state = "complete".into();
                st.last_progress = 1.0;
                st.job = None;
                st.idle_state = "Ready".into();
            }
        }
    }

    /// Every request the fake received, in order (`METHOD path` for HTTP,
    /// `WS method` for JSON-RPC).
    pub fn requests(&self) -> Vec<String> {
        self.lock().requests.clone()
    }

    /// Every `printer/gcode/script` script, in order.
    pub fn scripts(&self) -> Vec<String> {
        self.lock().scripts.clone()
    }

    /// `print_stats.state` and `webhooks.state`.
    pub fn klipper_state(&self) -> (String, String) {
        let st = self.lock();
        (st.print_state.clone(), st.webhooks_state.clone())
    }

    /// The names of the uploaded files.
    /// The API key this Moonraker wants, if any.
    pub fn api_key(&self) -> Option<String> {
        self.lock().cfg.api_key.clone()
    }

    pub fn files(&self) -> Vec<String> {
        self.lock().files.keys().cloned().collect()
    }

    /// A heater's target, by Klipper object name.
    pub fn target(&self, heater: &str) -> Option<f64> {
        self.lock().heaters.get(heater).map(|(_, t)| *t)
    }

    // -----------------------------------------------------------------------
    // What a real printer does on its own
    // -----------------------------------------------------------------------

    /// Someone pauses the print on the printer (its screen, a macro).
    pub fn panel_pause(&self, message: &str) {
        {
            let mut st = self.lock();
            if st.print_state == "printing" {
                st.print_state = "paused".into();
                st.print_message = message.into();
                st.is_paused = true;
            }
        }
        self.push();
    }

    /// The filament sensor reports no filament and Klipper pauses.
    pub fn runout(&self) {
        {
            let mut st = self.lock();
            st.filament_detected = false;
            if st.print_state == "printing" {
                st.print_state = "paused".into();
                st.is_paused = true;
            }
        }
        self.push();
    }

    /// Someone cancels the print on the printer.
    pub fn cancel_on_printer(&self) {
        {
            let mut st = self.lock();
            if matches!(st.print_state.as_str(), "printing" | "paused") {
                st.print_state = "cancelled".into();
                st.job = None;
                st.is_paused = false;
            }
        }
        self.push();
    }

    /// Klipper shuts down (an MCU error, or an emergency stop) with `message`.
    pub fn shutdown(&self, message: &str) {
        {
            let mut st = self.lock();
            Self::shut_down(&mut st, message);
        }
        // Moonraker learns of the shutdown from Klipper's own status
        // update, passes that on, then announces it.
        self.push();
        self.notify_all("notify_klippy_shutdown");
    }

    fn shut_down(st: &mut SimState, message: &str) {
        st.webhooks_state = "shutdown".into();
        st.webhooks_message = message.into();
        if matches!(st.print_state.as_str(), "printing" | "paused") {
            st.print_state = "error".into();
            st.print_message = message.into();
        }
        st.job = None;
        st.is_paused = false;
        for (_, target) in st.heaters.values_mut() {
            *target = 0.0;
        }
    }

    /// Klipper's host process goes away (Moonraker stays up).
    pub fn klippy_disconnect(&self) {
        {
            let mut st = self.lock();
            st.klippy_connected = false;
            st.job = None;
            st.print_state = "standby".into();
            for p in &mut st.peers {
                p.objects.clear();
                p.last.clear();
            }
        }
        self.notify_all("notify_klippy_disconnected");
    }

    /// Klipper comes back, ready.
    pub fn klippy_ready(&self) {
        {
            let mut st = self.lock();
            st.klippy_connected = true;
            st.webhooks_state = "ready".into();
            st.webhooks_message = "Printer is ready".into();
        }
        self.notify_all("notify_klippy_ready");
    }

    /// The printer loses power and comes back: no job, Klipper ready, files
    /// still on its disk.
    pub fn power_cycle(&self) {
        let mut st = self.lock();
        st.klippy_connected = true;
        st.webhooks_state = "ready".into();
        st.webhooks_message = "Printer is ready".into();
        st.print_state = "standby".into();
        st.print_message.clear();
        st.filename.clear();
        st.job = None;
        st.last_progress = 0.0;
        st.is_paused = false;
        st.idle_state = "Idle".into();
        st.filament_detected = true;
        for (_, target) in st.heaters.values_mut() {
            *target = 0.0;
        }
        st.peers.clear();
    }

    /// Sends a raw message to every connected WebSocket.
    pub fn send_raw(&self, text: &str) {
        let st = self.lock();
        for p in &st.peers {
            let _ = p.tx.try_send(Message::Text(text.to_owned()));
        }
    }

    fn notify_all(&self, method: &str) {
        self.send_raw(&json!({"jsonrpc": "2.0", "method": method}).to_string());
    }

    // -----------------------------------------------------------------------
    // Status
    // -----------------------------------------------------------------------

    fn object(st: &SimState, name: &str) -> Option<Value> {
        let progress = match &st.job {
            Some(j) => j.pos as f64 / j.lines.max(1) as f64,
            None => st.last_progress,
        };
        Some(match name {
            "webhooks" => json!({"state": st.webhooks_state, "state_message": st.webhooks_message}),
            "print_stats" => json!({
                "filename": st.filename,
                "total_duration": round1(st.print_duration),
                "print_duration": round1(st.print_duration),
                "filament_used": 0.0,
                "state": st.print_state,
                "message": st.print_message,
                "info": {"total_layer": null, "current_layer": null},
            }),
            "virtual_sdcard" => json!({
                "file_path": if st.filename.is_empty() { Value::Null } else { json!(format!("/home/pi/printer_data/gcodes/{}", st.filename)) },
                "progress": (progress * 1000.0).round() / 1000.0,
                "is_active": st.print_state == "printing",
                "file_position": st.job.as_ref().map_or(0, |j| j.pos),
                "file_size": st.job.as_ref().map_or(0, |j| j.size),
            }),
            "idle_timeout" => json!({"state": st.idle_state, "printing_time": 0.0}),
            "pause_resume" => json!({"is_paused": st.is_paused}),
            "toolhead" => json!({"homed_axes": "xyz", "position": [0.0, 0.0, 0.0, 0.0]}),
            "gcode_move" => {
                json!({"gcode_position": [0.0, 0.0, 0.0, 0.0], "homing_origin": [0.0, 0.0, 0.0, 0.0]})
            }
            "filament_switch_sensor runout" if st.cfg.model == SimModel::Voron => {
                json!({"filament_detected": st.filament_detected, "enabled": true})
            }
            h => {
                let (temp, target) = st.heaters.get(h)?;
                json!({"temperature": temp, "target": target, "power": 0.0})
            }
        })
    }

    /// Sends each subscribed peer what changed since it was last sent.
    pub fn push(&self) {
        let mut st = self.lock();
        let eventtime = st.eventtime;
        let mut objects: BTreeMap<String, Value> = BTreeMap::new();
        for p in &st.peers {
            for o in &p.objects {
                if !objects.contains_key(o)
                    && let Some(v) = Self::object(&st, o)
                {
                    objects.insert(o.clone(), v);
                }
            }
        }
        st.peers.retain(|p| !p.tx.is_closed());
        for p in &mut st.peers {
            let mut diff = Map::new();
            for o in &p.objects {
                let Some(now) = objects.get(o) else { continue };
                let before = p.last.get(o);
                let mut changed = Map::new();
                if let Some(fields) = now.as_object() {
                    for (k, v) in fields {
                        if before.and_then(|b| b.get(k)) != Some(v) {
                            changed.insert(k.clone(), v.clone());
                        }
                    }
                }
                if !changed.is_empty() {
                    diff.insert(o.clone(), Value::Object(changed));
                }
            }
            if diff.is_empty() {
                continue;
            }
            let msg = json!({"jsonrpc": "2.0", "method": "notify_status_update", "params": [diff, eventtime]});
            if p.tx.try_send(Message::Text(msg.to_string())).is_ok() {
                for o in &p.objects {
                    if let Some(v) = objects.get(o) {
                        p.last.insert(o.clone(), v.clone());
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // HTTP
    // -----------------------------------------------------------------------

    /// Answers one HTTP request as Moonraker would.
    pub fn handle_http(&self, req: Request) -> Response {
        let method = match req.method {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        };
        let resp = {
            let mut st = self.lock();
            st.requests.push(format!("{method} {}", req.path));
            if let Some(key) = &st.cfg.api_key
                && req.header_value(API_KEY_HEADER) != Some(key.as_str())
            {
                return error_response(401, "Unauthorized");
            }
            Self::route(&mut st, method, req)
        };
        self.push();
        resp
    }

    fn route(st: &mut SimState, method: &str, req: Request) -> Response {
        let (path, query) = split_query(&req.path);
        let param = |k: &str| {
            query
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
        };
        let ready = st.klippy_connected && st.webhooks_state == "ready";
        match (method, path) {
            ("GET", "/server/info") => {
                let mut v = fixture(fixtures::SERVER_INFO);
                v["result"]["klippy_connected"] = json!(st.klippy_connected);
                v["result"]["klippy_state"] = json!(if st.klippy_connected {
                    st.webhooks_state.as_str()
                } else {
                    "disconnected"
                });
                json_response(200, &v)
            }
            ("GET", "/printer/info") if !st.klippy_connected => {
                error_response(503, "Klippy Disconnected")
            }
            ("GET", "/printer/info") => {
                let mut v = fixture(fixtures::PRINTER_INFO);
                v["result"]["state"] = json!(st.webhooks_state);
                v["result"]["state_message"] = json!(st.webhooks_message);
                json_response(200, &v)
            }
            ("GET", "/printer/objects/list") if st.klippy_connected => json_response(
                200,
                &fixture(match st.cfg.model {
                    SimModel::Voron => fixtures::OBJECTS_LIST_VORON,
                    SimModel::Ender3 => fixtures::OBJECTS_LIST_ENDER3,
                }),
            ),
            ("GET", "/printer/query_endstops/status") if ready => json_response(
                200,
                &json!({"result": {"x": "open", "y": "open", "z": "TRIGGERED"}}),
            ),
            ("GET", "/printer/objects/query") if st.klippy_connected => {
                let mut status = Map::new();
                for (k, _) in &query {
                    let v = match k.as_str() {
                        "configfile" => fixture(match st.cfg.model {
                            SimModel::Voron => fixtures::CONFIGFILE_VORON,
                            SimModel::Ender3 => fixtures::CONFIGFILE_ENDER3,
                        })["result"]["status"]["configfile"]
                            .clone(),
                        "bed_mesh" if st.cfg.model == SimModel::Voron => {
                            fixture(fixtures::BED_MESH_VORON)["result"]["status"]["bed_mesh"]
                                .clone()
                        }
                        other => match Self::object(st, other) {
                            Some(v) => v,
                            None => continue,
                        },
                    };
                    status.insert(k.clone(), v);
                }
                json_response(
                    200,
                    &json!({"result": {"eventtime": st.eventtime, "status": status}}),
                )
            }
            ("GET", "/machine/system_info") => json_response(200, &fixture(fixtures::SYSTEM_INFO)),
            ("POST", "/server/files/upload") => {
                let Body::FileUpload { file_name, path } = req.body else {
                    return error_response(400, "No file uploaded");
                };
                let Ok(bytes) = std::fs::read(&path) else {
                    return error_response(400, "Upload failed");
                };
                let text = String::from_utf8_lossy(&bytes);
                let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
                st.files
                    .insert(file_name.clone(), (lines, bytes.len() as u64));
                let mut v = fixture(fixtures::UPLOAD_CREATED);
                v["result"]["item"]["path"] = json!(file_name);
                v["result"]["item"]["size"] = json!(bytes.len());
                json_response(201, &v)
            }
            ("POST", "/printer/print/start") => {
                if !ready {
                    return error_response(503, "Klippy not ready");
                }
                if matches!(st.print_state.as_str(), "printing" | "paused") {
                    return error_response(400, "Printer is already printing");
                }
                let Some(name) = param("filename") else {
                    return error_response(400, "No filename");
                };
                let Some((lines, size)) = st.files.get(&name).copied() else {
                    return error_response(404, &format!("File {name} does not exist"));
                };
                st.job = Some(SimJob {
                    lines,
                    pos: 0,
                    size,
                });
                st.filename = name;
                st.print_state = "printing".into();
                st.print_message.clear();
                st.print_duration = 0.0;
                st.last_progress = 0.0;
                st.is_paused = false;
                st.idle_state = "Printing".into();
                ok_response()
            }
            ("POST", "/printer/print/pause") if ready => {
                if st.print_state == "printing" {
                    st.print_state = "paused".into();
                    st.is_paused = true;
                }
                ok_response()
            }
            ("POST", "/printer/print/resume") if ready => {
                if st.print_state == "paused" {
                    st.print_state = "printing".into();
                    st.is_paused = false;
                }
                ok_response()
            }
            ("POST", "/printer/print/cancel") if ready => {
                if matches!(st.print_state.as_str(), "printing" | "paused") {
                    st.print_state = "cancelled".into();
                    st.last_progress = st
                        .job
                        .as_ref()
                        .map_or(0.0, |j| j.pos as f64 / j.lines.max(1) as f64);
                    st.job = None;
                    st.is_paused = false;
                    st.idle_state = "Ready".into();
                }
                ok_response()
            }
            ("POST", "/printer/emergency_stop") if st.klippy_connected => {
                Self::shut_down(st, "Shutdown due to webhooks request");
                ok_response()
            }
            ("POST", "/printer/gcode/script") => {
                let script = param("script").unwrap_or_default();
                st.scripts.push(script.clone());
                if script.trim().eq_ignore_ascii_case("FIRMWARE_RESTART") && st.klippy_connected {
                    st.webhooks_state = "ready".into();
                    st.webhooks_message = "Printer is ready".into();
                    st.print_state = "standby".into();
                    st.print_message.clear();
                    return ok_response();
                }
                if !ready {
                    return error_response(400, "Printer is shutdown");
                }
                for line in script.lines() {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    if words
                        .first()
                        .is_some_and(|w| w.eq_ignore_ascii_case("SET_HEATER_TEMPERATURE"))
                    {
                        let get = |k: &str| {
                            words.iter().find_map(|w| {
                                let (a, b) = w.split_once('=')?;
                                a.eq_ignore_ascii_case(k).then_some(b.to_owned())
                            })
                        };
                        let (Some(h), Some(t)) = (get("HEATER"), get("TARGET")) else {
                            return error_response(400, "Malformed command");
                        };
                        let key = if st.heaters.contains_key(&h) {
                            h
                        } else {
                            format!("heater_generic {h}")
                        };
                        let Some(entry) = st.heaters.get_mut(&key) else {
                            return error_response(400, &format!("Unknown heater '{key}'"));
                        };
                        entry.1 = t.parse().unwrap_or(0.0);
                    }
                }
                ok_response()
            }
            (_, p) if p.starts_with("/printer/") && !ready => {
                error_response(503, "Klippy not ready")
            }
            _ => error_response(404, "Not Found"),
        }
    }

    // -----------------------------------------------------------------------
    // WebSocket
    // -----------------------------------------------------------------------

    /// Serves every WebSocket connection the driver opens on `peer`.
    pub fn serve(&self, mut peer: MessagePeer) {
        let me = self.clone();
        tokio::spawn(async move {
            while let Some(conn) = peer.accept().await {
                tokio::spawn(me.clone().serve_peer(conn));
            }
        });
    }

    /// Serves one WebSocket connection until it closes.
    pub async fn serve_peer(self, conn: PeerConnection) {
        let PeerConnection {
            mut incoming,
            outgoing,
            mut closed,
        } = conn;
        let id = {
            let mut st = self.lock();
            st.next_peer += 1;
            let id = st.next_peer;
            st.peers.push(SimPeer {
                id,
                tx: outgoing.clone(),
                objects: Vec::new(),
                last: Map::new(),
            });
            id
        };
        loop {
            tokio::select! {
                () = closed.wait() => break,
                m = incoming.recv() => match m {
                    Some(Message::Text(t)) => self.handle_rpc(id, &outgoing, &t),
                    Some(Message::Binary(_)) => {}
                    None => break,
                },
            }
        }
        self.lock().peers.retain(|p| p.id != id);
    }

    fn handle_rpc(&self, peer: u64, out: &mpsc::Sender<Message>, text: &str) {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let (Some(method), Some(id)) = (
            v.get("method").and_then(Value::as_str),
            v.get("id").cloned(),
        ) else {
            return;
        };
        let reply = |result: Result<Value, (i64, &str)>| {
            let msg = match result {
                Ok(r) => json!({"jsonrpc": "2.0", "result": r, "id": id}),
                Err((code, m)) => {
                    json!({"jsonrpc": "2.0", "error": {"code": code, "message": m}, "id": id})
                }
            };
            let _ = out.try_send(Message::Text(msg.to_string()));
        };
        let mut st = self.lock();
        st.requests.push(format!("WS {method}"));
        match method {
            "printer.objects.subscribe" => {
                if !st.klippy_connected {
                    drop(st);
                    reply(Err((503, "Klippy Disconnected")));
                    return;
                }
                let names: Vec<String> = v
                    .pointer("/params/objects")
                    .and_then(Value::as_object)
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                let mut status = Map::new();
                for n in &names {
                    if let Some(o) = Self::object(&st, n) {
                        status.insert(n.clone(), o);
                    }
                }
                let eventtime = st.eventtime;
                if let Some(p) = st.peers.iter_mut().find(|p| p.id == peer) {
                    p.objects = status.keys().cloned().collect();
                    p.last = status.clone();
                }
                drop(st);
                reply(Ok(json!({"eventtime": eventtime, "status": status})));
            }
            "printer.emergency_stop" => {
                Self::shut_down(&mut st, "Shutdown due to webhooks request");
                drop(st);
                reply(Ok(json!("ok")));
                self.push();
            }
            _ => {
                drop(st);
                reply(Err((-32601, "Method not found")));
            }
        }
    }
}

/// The cable to the fake Moonraker: pulling it is the printer's host
/// losing power (the print is gone when it comes back).
#[derive(Debug)]
pub struct SimCable {
    pub http_plug: PlugHandle,
    pub ws_plug: PlugHandle,
    pub sim: FakeMoonraker,
}

impl SimControl for SimCable {
    fn unplug(&mut self) {
        self.http_plug.unplug();
        self.ws_plug.unplug();
        self.sim.power_cycle();
    }

    fn replug(&mut self) {
        self.http_plug.replug();
        self.ws_plug.replug();
    }
}

/// Makes fresh fake Moonrakers with a driver wired to each, for the
/// conformance suite.
#[derive(Clone, Debug, Default)]
pub struct MoonrakerSimulator {
    pub printer: FakeMoonrakerConfig,
    pub driver: MoonrakerConfig,
}

impl Simulator for MoonrakerSimulator {
    fn create(&mut self) -> SimPrinter {
        let fake = FakeMoonraker::new(self.printer.clone());
        let (driver, cable) = fake.driver(self.driver.clone());
        SimPrinter {
            driver: Box::new(driver),
            control: Box::new(cable),
        }
    }
}

/// `incoming` text as JSON-RPC, for tests reading what the driver sent.
pub fn parse_rpc(text: &str) -> Incoming {
    rpc::parse(text)
}

/// Shorthand: is this a transport error saying the host is unreachable?
pub fn is_unavailable(e: &TransportError) -> bool {
    matches!(e, TransportError::Unavailable(_))
}
