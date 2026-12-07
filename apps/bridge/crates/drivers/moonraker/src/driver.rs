//! `MoonrakerDriver`: the `PrinterDriver` for Klipper through Moonraker.
//!
//! `connect` reads Moonraker's and Klipper's information over HTTP, opens
//! the WebSocket and subscribes to Klipper's objects; a connection task (see
//! `conn.rs`) then keeps the state. Commands go over HTTP, each checked here
//! first (spec: printer-driver-interface › `moonraker` specifics).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::{self, BoxStream};
use refab_driver::transport::net::{Endpoint, HttpTransport, NetConfig, WsTransport};
use refab_driver::transport::{Body, Request, RequestTransport};
use refab_driver::{
    Axes, Capabilities, ClockExt, DriverError, Heater, JobLocation, Jpeg, LocalJob, Message,
    MessageTransport, PreparedJob, PrinterDriver, PrinterEvent, PrinterQuery, PrinterState,
    QueryAnswer, RelativeMove, Result, SharedClock,
};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::api::{self, encode_query_value, is_unreachable};
use crate::caps::{
    self, HeaterNames, KlipperConfig, PrinterInfo, ServerInfo, identity_from_system_info,
};
use crate::config::{MoonrakerConfig, UserCaps, check_target};
use crate::conn::{ConnTask, Shared};
use crate::gcode;
use crate::rpc::{self, Incoming};
use crate::status::{StatusStore, subscription_objects};

const EVENT_CAPACITY: usize = 4096;

/// The read-only queries `detect` sends, each through the gate's `allow`
/// first, exactly these strings (spec: Detection).
pub const DETECTION_QUERIES: &[&str] = &[QUERY_CONFIG, QUERY_BED_MESH, QUERY_SYSTEM_INFO];
/// Klipper's configuration (also read by `connect`).
pub const QUERY_CONFIG: &str = "GET /printer/objects/query?configfile=settings";
/// The bed mesh and its saved profiles.
pub const QUERY_BED_MESH: &str = "GET /printer/objects/query?bed_mesh";
/// The host's identity.
pub const QUERY_SYSTEM_INFO: &str = "GET /machine/system_info";

/// The header Moonraker reads its API key from.
pub const API_KEY_HEADER: &str = "X-Api-Key";

/// Moonraker's optional API key. A secret: `Debug` never shows it, and
/// there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(key: impl Into<String>) -> Self {
        ApiKey(key.into())
    }

    /// The key itself, for the transport that sends it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

/// What `connect` and `detect` learned besides the capabilities.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoonrakerInfo {
    pub moonraker_version: String,
    pub klipper_version: String,
    pub hostname: String,
    /// `cpu:<serial>` or `mac:<address>`, from `connect` and `detect` (spec:
    /// Identity).
    pub identity: Option<String>,
}

struct Connection {
    outgoing: mpsc::Sender<Message>,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

/// The Moonraker (Klipper) driver.
pub struct MoonrakerDriver {
    http: Box<dyn RequestTransport>,
    ws: Box<dyn MessageTransport>,
    clock: SharedClock,
    config: MoonrakerConfig,
    shared: Arc<Shared>,
    caps: Option<Capabilities>,
    info: MoonrakerInfo,
    conn: Option<Connection>,
    /// Whether the transports carry an API key: decides between
    /// `key_required` and `key_refused` on a 401 or 403.
    key_sent: bool,
}

impl fmt::Debug for MoonrakerDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MoonrakerDriver")
            .field("state", &self.shared.state())
            .field("connected", &self.conn.is_some())
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl MoonrakerDriver {
    /// A driver on `http` and `ws` (the network transports in production,
    /// the fake Moonraker's in-memory ones in tests), with time from `clock`.
    pub fn new(
        http: Box<dyn RequestTransport>,
        ws: Box<dyn MessageTransport>,
        clock: SharedClock,
        config: MoonrakerConfig,
    ) -> Self {
        MoonrakerDriver {
            http,
            ws,
            clock,
            config,
            shared: Arc::new(Shared::new(EVENT_CAPACITY)),
            caps: None,
            info: MoonrakerInfo::default(),
            conn: None,
            key_sent: false,
        }
    }

    /// Marks the transports as carrying an API key (`over_network` does
    /// this itself), so a 401 or 403 reads as `key_refused`.
    pub fn with_api_key_sent(mut self, sent: bool) -> Self {
        self.key_sent = sent;
        self
    }

    /// The driver for the Moonraker at `endpoint` (port 7125 by default),
    /// with its API key if it has one. Builds the shared network transports:
    /// the address is checked at every connection, redirects are never
    /// followed, and the key goes only in the `X-Api-Key` header.
    pub fn over_network(
        endpoint: Endpoint,
        api_key: Option<ApiKey>,
        clock: SharedClock,
        config: MoonrakerConfig,
    ) -> Self {
        Self::over_network_with(endpoint, api_key, clock, config, NetConfig::default())
    }

    /// [`over_network`](Self::over_network) with the transports' own
    /// settings: the bridge core passes Refab's own server listener in
    /// `net.refused_addresses` (ADR-0045). The request timeout is raised to
    /// the G-code timeout.
    pub fn over_network_with(
        endpoint: Endpoint,
        api_key: Option<ApiKey>,
        clock: SharedClock,
        config: MoonrakerConfig,
        net: NetConfig,
    ) -> Self {
        let net = NetConfig {
            // `printer/gcode/script` answers only when the commands finish
            // (homing a large printer takes a while).
            request_timeout: config.gcode_timeout.max(config.request_timeout),
            ..net
        };
        let mut http = HttpTransport::new(endpoint.clone(), clock.clone()).with_config(net.clone());
        let mut ws = WsTransport::new(endpoint, "/websocket", clock.clone()).with_config(net);
        if let Some(key) = &api_key {
            http = http.with_secret_header(API_KEY_HEADER, key.expose());
            ws = ws.with_secret_header(API_KEY_HEADER, key.expose());
        }
        MoonrakerDriver::new(Box::new(http), Box::new(ws), clock, config)
            .with_api_key_sent(api_key.is_some())
    }

    pub fn config(&self) -> &MoonrakerConfig {
        &self.config
    }

    /// Versions, host name and (after `detect`) the stable identity.
    pub fn info(&self) -> &MoonrakerInfo {
        &self.info
    }

    /// The host's stable identity (spec: Identity), read by `connect` and
    /// again by `detect`: `cpu:<serial>` or `mac:<address>`. The bridge
    /// compares it with the one stored for the printer; a different one is
    /// `different_printer`.
    pub fn identity(&self) -> Option<&str> {
        self.info.identity.as_deref()
    }

    /// Capabilities while the connection is up.
    fn live(&self) -> Result<&Capabilities> {
        match (&self.conn, &self.caps) {
            (Some(c), Some(caps)) if !c.task.is_finished() && self.shared.read(|i| i.live) => {
                Ok(caps)
            }
            _ => Err(DriverError::NotConnected),
        }
    }

    /// Refuses everything but disconnecting after an emergency stop.
    fn not_stopped(&self, action: &'static str) -> Result<()> {
        if self.shared.read(|i| i.tracker.is_stopped()) {
            return Err(DriverError::WrongState {
                action,
                state: self.shared.state(),
            });
        }
        Ok(())
    }

    async fn request(&self, req: Request, timeout: Duration) -> Result<Value> {
        api::call(self.http.as_ref(), &self.clock, timeout, req, self.key_sent).await
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.request(Request::get(path), self.config.request_timeout)
            .await
    }

    async fn post(&self, path: &str) -> Result<Value> {
        self.request(Request::post(path), self.config.request_timeout)
            .await
    }

    async fn script(&self, script: &str) -> Result<()> {
        let path = format!(
            "/printer/gcode/script?script={}",
            encode_query_value(script)
        );
        self.request(Request::post(path), self.config.gcode_timeout)
            .await
            .map(|_| ())
    }

    async fn shut_down_connection(&mut self) {
        if let Some(mut conn) = self.conn.take() {
            if let Some(stop) = conn.stop.take() {
                let _ = stop.send(());
            }
            let _ = conn.task.await;
        }
        let _ = self.ws.close().await;
    }

    /// Opens the WebSocket and subscribes. Returns the connection's channels
    /// and the full status (`None` when Klipper is not ready to answer).
    async fn open_and_subscribe(
        &mut self,
        objects: &[String],
    ) -> Result<(refab_driver::MessageConnection, Option<Value>)> {
        let mut conn = self.ws.open().await.map_err(DriverError::Transport)?;
        let id = self.shared.next_id();
        conn.outgoing
            .send(Message::Text(rpc::subscribe(id, objects)))
            .await
            .map_err(|_| DriverError::Disconnected)?;
        let deadline = self.clock.now() + self.config.subscribe_timeout;
        loop {
            let left = deadline.saturating_duration_since(self.clock.now());
            let msg = self
                .clock
                .timeout(left, conn.incoming.recv())
                .await
                .map_err(|_| {
                    DriverError::Timeout("Moonraker did not answer the subscription".into())
                })?;
            match msg {
                None => return Err(DriverError::Disconnected),
                Some(Message::Text(t)) => match rpc::parse(&t) {
                    Incoming::Response { id: got, result } if got == id => {
                        return Ok((conn, result.ok().and_then(|r| r.get("status").cloned())));
                    }
                    // Anything before the answer is from before it: skip.
                    _ => continue,
                },
                Some(Message::Binary(_)) => continue,
            }
        }
    }

    fn require_state(
        &self,
        action: &'static str,
        ok: impl Fn(&PrinterState) -> bool,
    ) -> Result<()> {
        let s = self.shared.state();
        if ok(&s) {
            Ok(())
        } else {
            Err(DriverError::WrongState { action, state: s })
        }
    }

    fn heaters(&self) -> HeaterNames {
        self.shared.read(|i| i.heaters.clone())
    }
}

#[async_trait]
impl PrinterDriver for MoonrakerDriver {
    async fn connect(&mut self) -> Result<Capabilities> {
        self.shut_down_connection().await;
        self.caps = None;

        let server = ServerInfo::parse(&self.get("/server/info").await?);
        let mut printer = None;
        let mut objects: Vec<String> = Vec::new();
        let mut klipper = None;
        if server.klippy_connected {
            printer = self
                .get("/printer/info")
                .await
                .ok()
                .map(|v| PrinterInfo::parse(&v));
            objects = self
                .get("/printer/objects/list")
                .await
                .ok()
                .and_then(|v| serde_json::from_value(v.get("objects")?.clone()).ok())
                .unwrap_or_default();
            klipper = self
                .get(&QUERY_CONFIG["GET ".len()..])
                .await
                .ok()
                .and_then(|v| KlipperConfig::from_query(&v));
        }
        // The host's identity, also when Klipper is down (a read; spec:
        // Identity).
        let identity = self
            .get(&QUERY_SYSTEM_INFO["GET ".len()..])
            .await
            .ok()
            .as_ref()
            .and_then(identity_from_system_info);
        let caps = caps::capabilities(printer.as_ref(), klipper.as_ref(), &objects, &self.config);
        let heaters = match &klipper {
            Some(k) if !k.nozzles.is_empty() => k.heater_names(),
            // The defaults' heaters (spec: Connect).
            _ => HeaterNames {
                nozzles: vec!["extruder".into()],
                bed: Some("heater_bed".into()),
                chamber: None,
            },
        };
        let sub_objects = subscription_objects(&objects, &heaters);

        let (conn, status) = match self.open_and_subscribe(&sub_objects).await {
            Ok(v) => v,
            Err(e) => {
                let _ = self.ws.close().await;
                return Err(e);
            }
        };

        self.shared.update(|i| {
            i.heaters = heaters;
            i.store = StatusStore::new(false);
            if let Some(s) = &status {
                i.store.replace(s);
            }
            i.live = true;
            i.tracker.connected();
            let st = i.store.read(&i.heaters);
            ((), i.tracker.apply(&st))
        });
        self.info = MoonrakerInfo {
            moonraker_version: server.moonraker_version.clone(),
            klipper_version: printer
                .as_ref()
                .map(|p| p.software_version.clone())
                .unwrap_or_default(),
            hostname: printer
                .as_ref()
                .map(|p| p.hostname.clone())
                .unwrap_or_default(),
            identity,
        };
        self.shared.log(format!(
            "Moonraker {}, Klipper {}",
            non_empty(&self.info.moonraker_version),
            non_empty(&self.info.klipper_version)
        ));

        let (stop_tx, stop_rx) = oneshot::channel();
        let outgoing = conn.outgoing.clone();
        let task = ConnTask {
            shared: self.shared.clone(),
            clock: self.clock.clone(),
            tick: self.config.tick,
            outgoing: conn.outgoing,
            incoming: conn.incoming,
            disconnected: conn.disconnected,
            stop: stop_rx,
            objects: sub_objects,
            pending_subscribe: None,
        };
        self.conn = Some(Connection {
            outgoing,
            stop: Some(stop_tx),
            task: tokio::spawn(task.run()),
        });
        self.caps = Some(caps.clone());
        Ok(caps)
    }

    async fn disconnect(&mut self) -> Result<()> {
        self.shut_down_connection().await;
        self.caps = None;
        self.shared.update(|i| {
            i.live = false;
            ((), i.tracker.offline())
        });
        Ok(())
    }

    async fn detect(
        &mut self,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<Capabilities> {
        let mut caps = self.live()?.clone();
        self.not_stopped("detect")?;
        let busy = self.shared.read(|i| i.tracker.has_job());
        let state = self.shared.state();
        if state != PrinterState::Idle || busy {
            return Err(DriverError::WrongState {
                action: "detect",
                state,
            });
        }
        let mut answers: Vec<Option<Value>> = Vec::new();
        for q in DETECTION_QUERIES {
            if !allow(q) {
                self.shared
                    .log(format!("detection: {q} not allowed by the gate; skipped"));
                answers.push(None);
                continue;
            }
            match self.get(&q["GET ".len()..]).await {
                Ok(v) => answers.push(Some(v)),
                Err(e) if is_unreachable(&e) => return Err(e),
                Err(e) => {
                    self.shared.log(format!("detection: {q}: {e}"));
                    answers.push(None);
                }
            }
        }
        let config = answers[0].as_ref().and_then(KlipperConfig::from_query);
        caps::apply_detection(&mut caps.detected, config.as_ref(), answers[1].as_ref());
        if let Some(id) = answers[2].as_ref().and_then(identity_from_system_info) {
            self.info.identity = Some(id);
        }
        self.caps = Some(caps.clone());
        Ok(caps)
    }

    fn events(&self) -> BoxStream<'static, PrinterEvent> {
        let rx = self.shared.events.subscribe();
        Box::pin(stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => return Some((ev, rx)),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        }))
    }

    async fn state(&self) -> Result<PrinterState> {
        Ok(self.shared.state())
    }

    async fn prepare_job(&mut self, job: &LocalJob) -> Result<PreparedJob> {
        let caps = self.live()?.clone();
        self.not_stopped("prepare a job")?;
        let heaters = self.heaters();
        let user = self.config.user_caps.as_ref().map(UserCaps::get);
        let size = gcode::scan(&job.path, &caps, &heaters, user)
            .await
            .map_err(DriverError::InvalidArgument)?;
        let name = gcode::remote_name(&job.job_id);
        let rate = self.config.upload_bytes_per_second.max(1);
        let timeout = self.config.request_timeout + Duration::from_secs(size.div_ceil(rate));
        let req = Request::post("/server/files/upload").body(Body::FileUpload {
            file_name: name.clone(),
            path: job.path.clone(),
        });
        let answer = self.request(req, timeout).await?;
        let path = answer
            .pointer("/item/path")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .unwrap_or(name);
        Ok(PreparedJob {
            job_id: job.job_id.clone(),
            location: JobLocation::Remote(path),
            size_bytes: size,
        })
    }

    async fn start_job(&mut self, job: &PreparedJob) -> Result<()> {
        self.live()?;
        self.not_stopped("start a job")?;
        let JobLocation::Remote(path) = &job.location else {
            return Err(DriverError::InvalidArgument(
                "the job was not uploaded to the printer (prepare_job)".into(),
            ));
        };
        let now = self.clock.now();
        let timeout = self.config.start_timeout;
        // Checked and marked under one lock: never two jobs at once.
        self.shared.update(|i| {
            let s = i.tracker.state().clone();
            if s != PrinterState::Idle || i.tracker.has_job() {
                return (
                    Err(DriverError::WrongState {
                        action: "start a job",
                        state: s,
                    }),
                    Vec::new(),
                );
            }
            (Ok(()), i.tracker.job_started(now, timeout))
        })?;
        let req = format!("/printer/print/start?filename={}", encode_query_value(path));
        match self.post(&req).await {
            Ok(_) => Ok(()),
            Err(e) => {
                self.shared.update(|i| ((), i.tracker.start_failed()));
                Err(e)
            }
        }
    }

    async fn pause(&mut self) -> Result<()> {
        self.live()?;
        self.not_stopped("pause")?;
        self.require_state("pause", |s| *s == PrinterState::Printing)?;
        self.shared.update(|i| {
            i.tracker.pause_requested();
            ((), Vec::new())
        });
        match self.post("/printer/print/pause").await {
            Ok(_) => Ok(()),
            Err(e) => {
                self.shared.update(|i| {
                    i.tracker.pause_failed();
                    ((), Vec::new())
                });
                Err(e)
            }
        }
    }

    async fn resume(&mut self) -> Result<()> {
        self.live()?;
        self.not_stopped("resume")?;
        self.require_state("resume", |s| *s == PrinterState::Paused)?;
        self.shared.update(|i| {
            i.tracker.resume_requested();
            ((), Vec::new())
        });
        self.post("/printer/print/resume").await.map(|_| ())
    }

    async fn cancel(&mut self) -> Result<()> {
        self.live()?;
        self.not_stopped("cancel")?;
        self.require_state("cancel", PrinterState::has_active_job)?;
        self.shared.update(|i| {
            i.tracker.cancel_requested();
            ((), Vec::new())
        });
        match self.post("/printer/print/cancel").await {
            Ok(_) => Ok(()),
            Err(e) => {
                self.shared.update(|i| {
                    i.tracker.cancel_failed();
                    ((), Vec::new())
                });
                Err(e)
            }
        }
    }

    async fn emergency_stop(&mut self) -> Result<()> {
        let Some(conn) = &self.conn else {
            return Err(DriverError::NotConnected);
        };
        if !self.shared.read(|i| i.live) {
            return Err(DriverError::NotConnected);
        }
        let outgoing = conn.outgoing.clone();
        // Latched first: nothing reported after this counts as progress.
        self.shared.update(|i| ((), i.tracker.emergency_stopped()));
        let http = self
            .request(
                Request::post("/printer/emergency_stop"),
                self.config.estop_timeout,
            )
            .await;
        if http.is_ok() {
            return Ok(());
        }
        // HTTP failed: the same over the WebSocket, at once.
        let id = self.shared.next_id();
        let ws = outgoing.try_send(Message::Text(rpc::request(
            id,
            "printer.emergency_stop",
            serde_json::json!({}),
        )));
        if ws.is_ok() {
            self.shared
                .log("emergency stop sent over the WebSocket (HTTP failed)");
            return Ok(());
        }
        self.shared
            .update(|i| ((), i.tracker.emergency_stop_unreached()));
        Err(http.err().unwrap_or(DriverError::Disconnected))
    }

    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()> {
        let caps = self.live()?;
        let user = self.config.user_caps.as_ref().map(UserCaps::get);
        check_target(caps, user, heater, celsius).map_err(DriverError::InvalidArgument)?;
        self.not_stopped("set a temperature")?;
        let heaters = self.heaters();
        let Some(object) = heaters.name_of(heater) else {
            return Err(DriverError::InvalidArgument(format!(
                "printer has no heater {heater}"
            )));
        };
        self.script(&gcode::heater_script(object, celsius)).await
    }

    async fn home(&mut self, axes: Axes) -> Result<()> {
        self.live()?;
        if axes.is_empty() {
            return Err(DriverError::InvalidArgument("no axes to home".into()));
        }
        self.not_stopped("home")?;
        self.require_state("home", |s| !s.has_active_job())?;
        self.script(&gcode::home_script(axes)).await
    }

    async fn move_axes(&mut self, mv: RelativeMove) -> Result<()> {
        self.live()?;
        if !mv.is_valid() {
            return Err(DriverError::InvalidArgument(format!("invalid move {mv:?}")));
        }
        self.not_stopped("move")?;
        self.require_state("move", |s| !s.has_active_job())?;
        self.script(&gcode::move_script(&mv)).await
    }

    async fn send_gcode(&mut self, line: &str) -> Result<()> {
        let caps = self.live()?;
        if !caps.supports_raw_gcode {
            return Err(DriverError::Unsupported("raw G-code".into()));
        }
        let code = gcode::check_raw_line(line).map_err(DriverError::InvalidArgument)?;
        // The heater commands of a raw line meet the same limits as a job's.
        let user = self.config.user_caps.as_ref().map(UserCaps::get);
        gcode::check_heater_line(&code, caps, &self.heaters(), user)
            .map_err(DriverError::InvalidArgument)?;
        self.not_stopped("send G-code")?;
        self.script(&code).await
    }

    async fn query(
        &mut self,
        query: PrinterQuery,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<QueryAnswer> {
        self.live()?;
        self.not_stopped("ask the printer")?;
        self.require_state("ask the printer", |s| {
            matches!(s, PrinterState::Idle | PrinterState::Paused)
        })?;
        let request = crate::query::request(query);
        if !allow(request) {
            self.shared.log(format!(
                "query: {request} not allowed by the gate; not sent"
            ));
            return Err(DriverError::WrongState {
                action: "ask the printer",
                state: self.shared.state(),
            });
        }
        let result = self.get(&request["GET ".len()..]).await?;
        Ok(crate::query::answer(query, &result))
    }

    async fn snapshot(&self) -> Result<Option<Jpeg>> {
        // Webcams are not read yet (camera: None).
        self.live()?;
        Ok(None)
    }
}

fn non_empty(s: &str) -> &str {
    if s.is_empty() { "(unknown version)" } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_debug_is_redacted() {
        let k = ApiKey::new("0123456789abcdef");
        assert_eq!(format!("{k:?}"), "ApiKey(<redacted>)");
        assert_eq!(k.expose(), "0123456789abcdef");
    }

    #[test]
    fn detection_queries_are_reads() {
        for q in DETECTION_QUERIES {
            assert!(q.starts_with("GET /"), "{q}");
        }
    }
}
