//! [`OctoPrintDriver`]: the `PrinterDriver` for printers run by OctoPrint
//! (spec: printer-driver-interface › `octoprint` specifics).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::stream::{self, BoxStream};
use refab_driver::transport::{Body, Request};
use refab_driver::{
    Axes, Capabilities, ClockExt, DriverError, Heater, JobLocation, Jpeg, LocalJob,
    MessageConnection, MessageTransport, PreparedJob, PrinterDriver, PrinterEvent, PrinterQuery,
    PrinterState, QueryAnswer, RelativeMove, RequestTransport, Result, SharedClock, async_trait,
    error_code,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::address::{AddressError, BaseUrl};
use crate::api::{Connection, Login, Printer, Profile, Profiles, Upload, Version};
use crate::caps::{FirmwareInfo, capabilities};
use crate::client::{Client, ERROR_KEY_REQUIRED, check_status, encode_path, parse};
use crate::config::{ApiKey, OctoPrintConfig};
use crate::http::HttpTransport;
use crate::identify::{Identification, identify};
use crate::monitor::Monitor;
use crate::push::PushSocketTransport;
use crate::state::Snapshot;
use crate::tracker::Tracker;

/// Capacity of the event channel; a slow subscriber skips old events.
const EVENT_CAPACITY: usize = 1024;

/// The state of one driver, shared with its monitor task.
pub(crate) struct Shared {
    inner: Mutex<Inner>,
    events: broadcast::Sender<PrinterEvent>,
}

pub(crate) struct Inner {
    pub tracker: Tracker,
    /// A session is open and usable (not lost, not disconnected).
    pub live: bool,
    /// The push socket is delivering messages.
    pub push_active: bool,
    pub firmware: Option<FirmwareInfo>,
    /// Bumped whenever a firmware report arrives.
    pub firmware_seq: u64,
}

impl Shared {
    fn new(start_grace: Duration) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Shared {
            inner: Mutex::new(Inner {
                tracker: Tracker::new(start_grace),
                live: false,
                push_active: false,
                firmware: None,
                firmware_seq: 0,
            }),
            events,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` on the state and sends the events it returns, in order,
    /// while still holding the lock (so events never interleave).
    pub fn update(&self, f: impl FnOnce(&mut Inner) -> Vec<PrinterEvent>) {
        let mut inner = self.lock();
        for ev in f(&mut inner) {
            let _ = self.events.send(ev);
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&Inner) -> R) -> R {
        f(&self.lock())
    }

    pub fn set_firmware(&self, fw: FirmwareInfo) {
        let mut inner = self.lock();
        inner.firmware = Some(fw);
        inner.firmware_seq += 1;
    }

    /// The host cannot be reached: `Error{code:"disconnected"}`, and the
    /// session is over. No `JobFinished` or `JobFailed`: OctoPrint may
    /// still be printing.
    pub fn lost(&self, why: &str) {
        self.update(|i| {
            i.live = false;
            i.push_active = false;
            i.tracker.force_state(PrinterState::error(
                error_code::DISCONNECTED,
                format!("OctoPrint cannot be reached: {why}"),
            ))
        });
    }
}

struct Session {
    caps: Capabilities,
    version: Version,
    profile: Option<Profile>,
    monitor: JoinHandle<()>,
}

/// The OctoPrint driver. Talks to OctoPrint's REST API through a
/// [`RequestTransport`] and, when given one, to its push socket through a
/// [`MessageTransport`]; polls when the socket is missing, fails or is quiet.
pub struct OctoPrintDriver {
    client: Client,
    push: Option<Box<dyn MessageTransport>>,
    clock: SharedClock,
    config: OctoPrintConfig,
    shared: Arc<Shared>,
    session: Option<Session>,
}

impl std::fmt::Debug for OctoPrintDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OctoPrintDriver")
            .field("client", &self.client)
            .field("push", &self.push.is_some())
            .field("connected", &self.session.is_some())
            .finish_non_exhaustive()
    }
}

impl Drop for OctoPrintDriver {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            s.monitor.abort();
        }
    }
}

/// Characters allowed in the uploaded file's name; others become `_`.
fn upload_name(job_id: &str) -> String {
    let safe: String = job_id
        .chars()
        .take(100)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("refab-{safe}.gcode")
}

/// Errors that mean OctoPrint cannot be reached.
pub(crate) fn is_unreachable(e: &DriverError) -> bool {
    matches!(
        e,
        DriverError::Transport(_) | DriverError::Timeout(_) | DriverError::Disconnected
    )
}

/// One look at OctoPrint by polling: `/api/printer` (or `/api/connection`
/// when it has no operational printer) and `/api/job`.
pub(crate) async fn poll_snapshot(client: &Client) -> Result<Snapshot> {
    let resp = client
        .send_within(Request::get("/api/printer"), client_timeout(client))
        .await?;
    if resp.status == 409 {
        let conn: Connection = client.get_json("/api/connection").await?;
        return Ok(Snapshot::without_printer(conn.current.state.as_deref()));
    }
    check_status(&resp, "GET /api/printer")?;
    let printer: Printer = parse(&resp, "/api/printer")?;
    let job: crate::api::Job = client.get_json("/api/job").await?;
    let mut info = printer.state;
    if info.error.as_deref().is_none_or(str::is_empty) {
        info.error = job.error.clone();
    }
    Ok(Snapshot::new(
        &info,
        &printer.temperature,
        &job.job,
        &job.progress,
    ))
}

fn client_timeout(client: &Client) -> Duration {
    client.timeout()
}

impl OctoPrintDriver {
    /// A driver over the given transports. `push` is the push socket
    /// (`/sockjs/websocket`); without it the driver polls.
    pub fn new(
        http: Arc<dyn RequestTransport>,
        push: Option<Box<dyn MessageTransport>>,
        api_key: ApiKey,
        clock: SharedClock,
        config: OctoPrintConfig,
    ) -> Self {
        let client = Client::new(http, api_key, clock.clone(), config.request_timeout);
        OctoPrintDriver {
            client,
            push,
            shared: Arc::new(Shared::new(config.start_grace)),
            clock,
            config,
            session: None,
        }
    }

    /// A driver for the OctoPrint at `base_url` (`http://host[:port]`, a
    /// loopback or private-network address only), with the production
    /// HTTP and push socket transports.
    pub fn for_address(
        base_url: &str,
        api_key: ApiKey,
        clock: SharedClock,
        config: OctoPrintConfig,
    ) -> std::result::Result<Self, AddressError> {
        let base = BaseUrl::parse(base_url)?;
        base.check_not_refused(&config.refused_addresses)?;
        let http = HttpTransport::with_refused(base.clone(), config.refused_addresses.clone())
            .map_err(|e| AddressError::Invalid(e.to_string()))?;
        let push = PushSocketTransport::new(base, config.request_timeout)
            .with_refused(config.refused_addresses.clone());
        Ok(OctoPrintDriver::new(
            Arc::new(http),
            Some(Box::new(push)),
            api_key,
            clock,
            config,
        ))
    }

    /// The read-only identification (no key; spec: `octoprint` specifics ›
    /// Identification): what a scan or a probe sends before the printer is
    /// added. Changes nothing on OctoPrint or the printer.
    pub async fn identify(&self) -> Result<Identification> {
        identify(
            self.client.http(),
            self.clock.clone(),
            self.config.request_timeout,
        )
        .await
    }

    /// [`Self::identify`] at `base_url`, with the production transport (the
    /// address rules apply).
    pub async fn identify_address(
        base_url: &str,
        clock: SharedClock,
        timeout: Duration,
    ) -> Result<Identification> {
        Self::identify_address_with(base_url, clock, timeout, Vec::new()).await
    }

    /// [`Self::identify_address`], refusing Refab's own listeners in
    /// `refused` (the bridge core's probe; ADR-0045).
    pub async fn identify_address_with(
        base_url: &str,
        clock: SharedClock,
        timeout: Duration,
        refused: Vec<SocketAddr>,
    ) -> Result<Identification> {
        let refused_address = |e: AddressError| DriverError::Printer {
            code: crate::address::ERROR_ADDRESS_NOT_ALLOWED.into(),
            message: e.to_string(),
        };
        let base = BaseUrl::parse(base_url).map_err(refused_address)?;
        base.check_not_refused(&refused).map_err(refused_address)?;
        let http = HttpTransport::with_refused(base, refused)?;
        identify(Arc::new(http), clock, timeout).await
    }

    /// The session's capabilities, or `NotConnected`.
    fn live(&self) -> Result<Capabilities> {
        match &self.session {
            Some(s) if self.shared.read(|i| i.live) => Ok(s.caps.clone()),
            _ => Err(DriverError::NotConnected),
        }
    }

    fn current_state(&self) -> PrinterState {
        self.shared.read(|i| i.tracker.state().clone())
    }

    fn wrong(&self, action: &'static str) -> DriverError {
        DriverError::WrongState {
            action,
            state: self.current_state(),
        }
    }

    /// Logs in passively and opens the push socket, authenticated with the
    /// session. `None` if any step fails: the driver then polls.
    async fn open_push(&mut self) -> Option<MessageConnection> {
        let transport = self.push.as_mut()?;
        let resp = match self
            .client
            .post_json("/api/login", &json!({"passive": true}))
            .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(error = %e, "octoprint: passive login failed; polling instead");
                return None;
            }
        };
        let login: Login = parse(&resp, "/api/login").ok()?;
        let (Some(name), Some(session)) = (login.name, login.session) else {
            tracing::debug!("octoprint: login gave no session; polling instead");
            return None;
        };
        let session = Zeroizing::new(session);
        let conn = match self
            .clock
            .timeout(self.config.request_timeout, transport.open())
            .await
        {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "octoprint: push socket did not open; polling instead");
                return None;
            }
            Err(_) => {
                tracing::debug!("octoprint: push socket timed out; polling instead");
                return None;
            }
        };
        let auth =
            Zeroizing::new(json!({ "auth": format!("{name}:{}", session.as_str()) }).to_string());
        if conn
            .outgoing
            .send(refab_driver::Message::Text(auth.as_str().to_owned()))
            .await
            .is_err()
        {
            return None;
        }
        Some(conn)
    }

    async fn end_session(&mut self) {
        if let Some(s) = self.session.take() {
            s.monitor.abort();
        }
        if let Some(p) = self.push.as_mut() {
            let _ = p.close().await;
        }
    }

    /// `POST /api/job` with `body`.
    async fn job_command(&self, body: Value) -> Result<()> {
        self.client.post_json("/api/job", &body).await.map(|_| ())
    }

    fn refuse_while_printing(&self, action: &'static str) -> Result<()> {
        match self.current_state() {
            PrinterState::Printing | PrinterState::Preparing | PrinterState::Finishing => {
                Err(self.wrong(action))
            }
            _ => Ok(()),
        }
    }
}

#[async_trait]
impl PrinterDriver for OctoPrintDriver {
    async fn connect(&mut self) -> Result<Capabilities> {
        self.end_session().await;
        self.shared.update(|i| {
            i.live = false;
            i.push_active = false;
            i.firmware = None;
            i.tracker.force_state(PrinterState::Offline)
        });

        if !self.client.has_key() {
            return Err(DriverError::Printer {
                code: ERROR_KEY_REQUIRED.into(),
                message: "OctoPrint needs an API key; none is stored for this printer".into(),
            });
        }
        let version: Version = self.client.get_json("/api/version").await?;
        let conn: Connection = self.client.get_json("/api/connection").await?;
        let profiles: Profiles = match self.client.get_json("/api/printerprofiles").await {
            Ok(p) => p,
            Err(e) if is_unreachable(&e) => return Err(e),
            Err(e) => {
                tracing::debug!(error = %e, "octoprint: no printer profiles");
                Profiles::default()
            }
        };
        let profile = profiles
            .pick(conn.current.printer_profile.as_deref())
            .cloned();
        let first = poll_snapshot(&self.client).await?;
        let push = self.open_push().await;

        let caps = capabilities(&version, profile.as_ref(), None, &self.config);
        let now = self.clock.now();
        let push_active = push.is_some();
        self.shared.update(|i| {
            i.live = true;
            i.push_active = push_active;
            i.tracker.observe(&first, now)
        });
        let monitor = Monitor::new(
            self.client.clone(),
            self.shared.clone(),
            self.clock.clone(),
            self.config.clone(),
            push,
        );
        self.session = Some(Session {
            caps: caps.clone(),
            version,
            profile,
            monitor: tokio::spawn(monitor.run()),
        });
        Ok(caps)
    }

    async fn disconnect(&mut self) -> Result<()> {
        self.end_session().await;
        self.shared.update(|i| {
            i.live = false;
            i.push_active = false;
            i.tracker.force_state(PrinterState::Offline)
        });
        Ok(())
    }

    async fn detect(
        &mut self,
        allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<Capabilities> {
        self.live()?;
        let (state, has_job, push_active) = self.shared.read(|i| {
            (
                i.tracker.state().clone(),
                i.tracker.has_job(),
                i.push_active,
            )
        });
        if state != PrinterState::Idle || has_job {
            return Err(DriverError::WrongState {
                action: "read the printer's details",
                state,
            });
        }
        // The reply to M115 is only visible in the push socket's terminal
        // log: without the socket, the query is not sent.
        if push_active && allow("M115") {
            let seq = self.shared.read(|i| i.firmware_seq);
            match self
                .client
                .post_json("/api/printer/command", &json!({"commands": ["M115"]}))
                .await
            {
                Ok(_) => {
                    let deadline = self.clock.now() + self.config.detect_timeout;
                    while self.shared.read(|i| i.firmware_seq) == seq && self.clock.now() < deadline
                    {
                        self.clock.sleep(Duration::from_millis(50)).await;
                    }
                }
                Err(e) if is_unreachable(&e) => return Err(e),
                Err(e) => tracing::debug!(error = %e, "octoprint: M115 not sent"),
            }
        }
        let firmware = self.shared.read(|i| i.firmware.clone());
        let session = self.session.as_mut().ok_or(DriverError::NotConnected)?;
        session.caps = capabilities(
            &session.version,
            session.profile.as_ref(),
            firmware.as_ref(),
            &self.config,
        );
        Ok(session.caps.clone())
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
        Ok(self.current_state())
    }

    async fn prepare_job(&mut self, job: &LocalJob) -> Result<PreparedJob> {
        self.live()?;
        let meta = tokio::fs::metadata(&job.path).await?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(DriverError::InvalidArgument(
                "the job file is empty or missing".into(),
            ));
        }
        let name = upload_name(&job.job_id);
        let req = Request::post("/api/files/local").body(Body::FileUpload {
            file_name: name.clone(),
            path: job.path.clone(),
        });
        let resp = self.client.call(req, self.config.upload_timeout).await?;
        let upload: Upload = parse(&resp, "/api/files/local")?;
        if upload.effective_print == Some(true) || upload.effective_select == Some(true) {
            return Err(DriverError::Protocol(
                "OctoPrint selected or started the file on upload, which the driver never asks for"
                    .into(),
            ));
        }
        let remote = upload
            .files
            .local
            .and_then(|f| f.path.or(f.name))
            .filter(|p| !p.is_empty())
            .unwrap_or(name);
        Ok(PreparedJob {
            job_id: job.job_id.clone(),
            location: JobLocation::Remote(remote),
            size_bytes: meta.len(),
        })
    }

    async fn start_job(&mut self, job: &PreparedJob) -> Result<()> {
        self.live()?;
        let (state, has_job) = self
            .shared
            .read(|i| (i.tracker.state().clone(), i.tracker.has_job()));
        if state != PrinterState::Idle || has_job {
            return Err(DriverError::WrongState {
                action: "start a job",
                state,
            });
        }
        let JobLocation::Remote(path) = &job.location else {
            return Err(DriverError::InvalidArgument(
                "an OctoPrint job must be uploaded first (prepare_job)".into(),
            ));
        };
        let now = self.clock.now();
        self.shared.update(|i| {
            i.tracker.job_requested(path, now);
            Vec::new()
        });
        let result = self
            .client
            .post_json(
                &format!("/api/files/local/{}", encode_path(path)),
                &json!({"command": "select", "print": true}),
            )
            .await;
        if result.is_err() {
            self.shared.update(|i| {
                i.tracker.job_request_failed();
                Vec::new()
            });
        }
        result.map(|_| ())
    }

    async fn pause(&mut self) -> Result<()> {
        self.live()?;
        if self.current_state() != PrinterState::Printing {
            return Err(self.wrong("pause"));
        }
        self.shared.update(|i| {
            i.tracker.expect_pause(true);
            Vec::new()
        });
        let r = self
            .job_command(json!({"command": "pause", "action": "pause"}))
            .await;
        if r.is_err() {
            self.shared.update(|i| {
                i.tracker.expect_pause(false);
                Vec::new()
            });
        }
        r
    }

    async fn resume(&mut self) -> Result<()> {
        self.live()?;
        if self.current_state() != PrinterState::Paused {
            return Err(self.wrong("resume"));
        }
        self.job_command(json!({"command": "pause", "action": "resume"}))
            .await
    }

    async fn cancel(&mut self) -> Result<()> {
        self.live()?;
        if !self.current_state().has_active_job() {
            return Err(self.wrong("cancel"));
        }
        self.shared.update(|i| {
            i.tracker.expect_cancel(true);
            Vec::new()
        });
        let r = self.job_command(json!({"command": "cancel"})).await;
        if r.is_err() {
            self.shared.update(|i| {
                i.tracker.expect_cancel(false);
                Vec::new()
            });
        }
        r
    }

    async fn emergency_stop(&mut self) -> Result<()> {
        self.live()?;
        // OctoPrint has no true emergency stop: M112 through its command
        // endpoint is the closest (spec: `octoprint` specifics).
        self.client
            .post_json_within(
                "/api/printer/command",
                &json!({"commands": ["M112"]}),
                self.config.stop_timeout,
            )
            .await?;
        if let Some(s) = self.session.as_ref() {
            s.monitor.abort();
        }
        self.shared.update(|i| {
            i.push_active = false;
            i.tracker.force_state(PrinterState::error(
                error_code::EMERGENCY_STOP,
                "emergency stop sent (M112); reconnect the printer",
            ))
        });
        Ok(())
    }

    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> Result<()> {
        let caps = self.live()?;
        caps.check_temperature(heater, celsius)
            .map_err(DriverError::InvalidArgument)?;
        let (path, body) = match heater {
            Heater::Nozzle(n) => (
                "/api/printer/tool",
                json!({"command": "target", "targets": { format!("tool{n}"): celsius }}),
            ),
            Heater::Bed => (
                "/api/printer/bed",
                json!({"command": "target", "target": celsius}),
            ),
            Heater::Chamber => (
                "/api/printer/chamber",
                json!({"command": "target", "target": celsius}),
            ),
        };
        self.client.post_json(path, &body).await.map(|_| ())
    }

    async fn home(&mut self, axes: Axes) -> Result<()> {
        self.live()?;
        if axes.is_empty() {
            return Err(DriverError::InvalidArgument("no axes to home".into()));
        }
        self.refuse_while_printing("home")?;
        let names: Vec<&str> = [(axes.x, "x"), (axes.y, "y"), (axes.z, "z")]
            .into_iter()
            .filter_map(|(on, n)| on.then_some(n))
            .collect();
        self.client
            .post_json(
                "/api/printer/printhead",
                &json!({"command": "home", "axes": names}),
            )
            .await
            .map(|_| ())
    }

    async fn move_axes(&mut self, mv: RelativeMove) -> Result<()> {
        self.live()?;
        if !mv.is_valid() {
            return Err(DriverError::InvalidArgument(format!("invalid move {mv:?}")));
        }
        self.refuse_while_printing("move axes")?;
        let mut body = serde_json::Map::new();
        body.insert("command".into(), json!("jog"));
        for (name, v) in [("x", mv.x_mm), ("y", mv.y_mm), ("z", mv.z_mm)] {
            if v != 0.0 {
                body.insert(name.into(), json!(v));
            }
        }
        if body.len() == 1 {
            return Ok(());
        }
        body.insert("absolute".into(), json!(false));
        body.insert("speed".into(), json!(mv.feedrate_mm_min));
        self.client
            .post_json("/api/printer/printhead", &Value::Object(body))
            .await
            .map(|_| ())
    }

    async fn send_gcode(&mut self, _line: &str) -> Result<()> {
        self.live()?;
        Err(DriverError::Unsupported(
            "raw G-code (OctoPrint printers use typed controls only)".into(),
        ))
    }

    async fn query(
        &mut self,
        query: PrinterQuery,
        _allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<QueryAnswer> {
        self.live()?;
        // OctoPrint has no typed route for these: they would need raw G-code
        // through its terminal, which Refab never sends (spec: Queries).
        Err(DriverError::Unsupported(format!(
            "the {query} query: Refab cannot ask a printer behind OctoPrint yet (it would need raw G-code through OctoPrint's terminal); its temperatures and state are in the printer's status"
        )))
    }

    async fn snapshot(&self) -> Result<Option<Jpeg>> {
        self.live()?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_names_are_safe() {
        assert_eq!(upload_name("job-1"), "refab-job-1.gcode");
        assert_eq!(upload_name("a/b c?.."), "refab-a_b_c_...gcode");
    }
}
