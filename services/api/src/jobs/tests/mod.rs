//! Job, approval, token and kill-switch tests (M1-10): a fresh database, the
//! Device Hub with a clock the test sets, the job runtime on it, and a fake
//! bridge that speaks `refab-protocol` over an in-memory socket (the
//! bridge's own crate is not a server dependency, ADR-0018). Device keys are
//! generated per test; nothing secret is committed.

mod auto_approve;
mod controls;
mod flow;
mod kill;
mod people;
mod removed;
mod routing;
mod status;
mod tokens;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, StatusCode};
use bytes::Bytes;
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use refab_config::{AgentAccess, AgentGrant, GrantScope};
use refab_protocol::events::{
    Hello, LocalSettings, PrinterSnapshot, PrinterState, PrinterStateChanged, StateSnapshot,
};
use refab_protocol::pairing::{Challenge, DevicePublicKey, device_auth_message};
use refab_protocol::{
    Ack, AckStatus, BridgeBody, BridgeMessage, Command, CommandBody, CommandResult, DeviceId,
    HubMessage, JobId, MessageId, Outcome, PrinterId, Timestamp,
};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::store;
use super::{JobState, JobView, QueueJob};
use crate::clock::{Clock, FixedClock};
use crate::files::{FileKind, NewFile};
use crate::grants;
use crate::hub::{Hub, Timing};
use crate::listen::conns::Connections;
use crate::listen::testing::TempDir;
use crate::pairing::Phones;
use crate::principal::{AgentKind, Person, PersonVia, Principal};
use crate::secrets::MemorySecretStore;
use crate::state::AppState;

pub const LOOPBACK: &str = "127.0.0.1:50300";

/// 2026-12-02T15:00:00Z.
pub fn t0() -> Timestamp {
    "2026-12-02T15:00:00Z".parse().unwrap()
}

/// A PLA print: 210/60 °C, 100×100×50 mm, 0.4 mm nozzle, 10 minutes.
pub const PLA: &str = ";FLAVOR:Marlin\n;TIME:600\n;MATERIAL:PLA\n; nozzle_diameter = 0.4\n\
M140 S60\nM104 S210\nM190 S60\nM109 S210\nG28\nG1 X100 Y100 Z0.2\nG1 Z50\n";

/// The same with a 190 °C nozzle.
pub const PLA_190: &str = ";TIME:600\n;MATERIAL:PLA\n; nozzle_diameter = 0.4\n\
M140 S60\nM104 S190\nG1 X100 Y100 Z50\n";

/// An Ender 3 with PLA loaded and caps of 260/110 °C; no bed-clear.
pub fn ender3() -> Value {
    json!({
        "machine.build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
        "machine.nozzle_diameter_mm": 0.4,
        "machine.max_nozzle_c": 260,
        "machine.max_bed_c": 110,
        "materials_loaded": [
            {"slot": 0, "material": "PLA", "color": null, "brand": null, "remaining_g": null}
        ],
        "safety.require_bed_clear": false,
    })
}

/// [`ender3`] with `key` set to `value`.
pub fn ender3_with(key: &str, value: Value) -> Value {
    let mut s = ender3();
    s[key] = value;
    s
}

pub struct T {
    pub app: AppState,
    pub hub: Arc<Hub>,
    pub clock: FixedClock,
    pub _dir: TempDir,
}

impl T {
    pub async fn new() -> T {
        let dir = TempDir::new("jobs");
        let clock = FixedClock::new(t0());
        let secrets = Arc::new(MemorySecretStore::default());
        let mut app =
            crate::listen::testing::state(&dir, Arc::new(clock.clone()), secrets.clone()).await;
        let hub = Hub::with_timing(
            app.install.clone(),
            app.db.clone(),
            app.clock.clone(),
            secrets.as_ref(),
            Timing::default(),
        )
        .await
        .unwrap();
        app.relay = hub.clone();
        let rt = super::Runtime::start(&app, hub.clone()).await.unwrap();
        app.jobs.set(rt).unwrap();
        T {
            app,
            hub,
            clock,
            _dir: dir,
        }
    }

    // --- Who ------------------------------------------------------------------

    /// A person at the PC.
    pub fn tray(&self) -> Principal {
        Principal::Person(Person::new(
            PersonVia::Tray,
            self.app.install.person_id.clone(),
        ))
    }

    fn phones(&self) -> Phones {
        Phones::new(
            self.app.secrets.clone(),
            self.app.clock.clone(),
            Arc::new(Connections::default()),
        )
    }

    /// A newly paired phone: the person, its phone ID and its `usr_…`.
    pub async fn phone(&self) -> (Principal, String, String) {
        let (info, _credential) = self.phones().add("Pixel").await.unwrap();
        let who = Principal::Person(Person::new(
            PersonVia::Phone(info.phone_id.clone()),
            self.app.install.person_id.clone(),
        ));
        (who, info.phone_id, info.user_id)
    }

    /// Remove a paired phone.
    pub async fn remove_phone(&self, phone_id: &str) {
        assert!(self.phones().remove(phone_id).await.unwrap());
    }

    /// The Refab Assistant, as its grant stands now.
    pub async fn assistant(&self) -> Principal {
        let mut tx = self.app.db.read().await.unwrap();
        let all = grants::list(&mut tx).await.unwrap();
        tx.rollback().await.unwrap();
        let g = all.into_iter().find(|g| g.kind == "assistant").unwrap();
        Principal::Agent(g.principal())
    }

    /// The install's agent access level, set as a person at the PC would
    /// (ADR-0059).
    pub async fn set_access(&self, level: AgentAccess) {
        let person = crate::principal::Person::new(
            crate::principal::PersonVia::Tray,
            self.app.install.person_id.clone(),
        );
        grants::set_access(&self.app.db, &person, level)
            .await
            .unwrap();
    }

    /// A new outside MCP agent; its scopes are the access level's (Full by
    /// default).
    pub async fn mcp_agent(&self, name: &str) -> AgentGrant {
        let grant = AgentGrant::new(crate::ids::agent(), name);
        let mut tx = self.app.db.write().await.unwrap();
        grants::insert(&mut tx, &grant, AgentKind::Mcp)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        grant
    }

    // --- Bridges and printers ---------------------------------------------------

    fn hub_router(&self) -> Router {
        crate::hub::routes(self.hub.clone())
            .layer(MockConnectInfo(LOOPBACK.parse::<SocketAddr>().unwrap()))
    }

    async fn hub_post(&self, path: &str, body: Value) -> Value {
        let (status, body) =
            crate::listen::testing::call(&self.hub_router(), Method::POST, path, None, Some(body))
                .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// Pair a new fake bridge.
    pub async fn pair(&self) -> FakeBridge {
        let code = crate::hub::BridgePairingCodes::issue(self.hub.as_ref()).unwrap();
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).unwrap();
        let key = SigningKey::from_bytes(&seed);
        let body = self
            .hub_post(
                "/devices/pair",
                json!({
                    "code": code.code.expose(),
                    "public_key": DevicePublicKey::from_bytes(key.verifying_key().to_bytes()).to_string(),
                    "name": "Workshop PC",
                }),
            )
            .await;
        FakeBridge {
            key,
            device_id: DeviceId::parse(body["device_id"].as_str().unwrap()).unwrap(),
        }
    }

    /// Connect `bridge`, say hello, report `printers` idle and ack the
    /// `config.sync` the hub answers with.
    pub async fn online(&self, bridge: &FakeBridge, printers: &[PrinterId]) -> Client {
        let body = self
            .hub_post("/devices/challenge", json!({"device_id": bridge.device_id}))
            .await;
        let challenge = Challenge::parse(body["challenge"].as_str().unwrap()).unwrap();
        let sig = bridge
            .key
            .sign(&device_auth_message(&bridge.device_id, &challenge));
        let sig: String = sig.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let body = self
            .hub_post(
                "/devices/session",
                json!({"device_id": bridge.device_id, "challenge": challenge, "signature": sig}),
            )
            .await;
        let grant = self
            .hub
            .accept_session_token(body["session_token"].as_str().unwrap())
            .await
            .unwrap();
        let (server_io, client_io) = tokio::io::duplex(1 << 16);
        let server = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
        tokio::spawn(self.hub.clone().run_session(grant, server));
        let ws = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        let mut client = Client {
            ws,
            clock: self.clock.clone(),
        };
        client
            .send(
                None,
                BridgeBody::Hello(Hello {
                    bridge_version: "0.0.0".into(),
                    os: "test".into(),
                    capabilities: vec!["usb".into()],
                }),
            )
            .await;
        client
            .send(
                None,
                BridgeBody::StateSnapshot(snapshot(printers, PrinterState::Idle)),
            )
            .await;
        until(async || self.hub.is_online(&bridge.device_id)).await;
        // The session is registered before its snapshot is ingested: wait
        // until every printer's shadow says idle, or a test that acts at
        // once can see the printer as offline under load.
        for printer in printers {
            until(async || {
                let state: Option<(Option<String>,)> =
                    sqlx::query_as("SELECT state FROM printer_shadow WHERE printer_id = ?")
                        .bind(printer.as_str())
                        .fetch_optional(self.app.db.pool())
                        .await
                        .unwrap();
                matches!(state, Some((Some(s),)) if s.contains("idle"))
            })
            .await;
        }
        client
    }

    /// Add a printer to `device` with these printer-layer settings, and an
    /// `offline` shadow until its bridge reports.
    pub async fn add_printer(&self, device: &DeviceId, settings: Value) -> PrinterId {
        let printer = crate::ids::printer();
        let mut tx = self.app.db.write().await.unwrap();
        sqlx::query(
            "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
             VALUES (?, ?, 'Ender 3', 'marlin_usb', '{\"kind\":\"usb\",\"port\":\"COM3\"}', unixepoch())",
        )
        .bind(printer.as_str())
        .bind(device.as_str())
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
             VALUES ('printer', ?, ?, 0, unixepoch())",
        )
        .bind(printer.as_str())
        .bind(settings.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        printer
    }

    /// Replace a printer's layer directly (as if a person changed it).
    pub async fn set_printer_layer(&self, printer: &PrinterId, settings: Value) {
        sqlx::query(
            "UPDATE settings_layers SET settings = ? WHERE scope = 'printer' AND scope_id = ?",
        )
        .bind(settings.to_string())
        .bind(printer.as_str())
        .execute(self.app.db.pool())
        .await
        .unwrap();
    }

    /// A printer's stored layer.
    pub async fn printer_layer(&self, printer: &PrinterId) -> Value {
        let (s,): (String,) = sqlx::query_as(
            "SELECT settings FROM settings_layers WHERE scope = 'printer' AND scope_id = ?",
        )
        .bind(printer.as_str())
        .fetch_one(self.app.db.pool())
        .await
        .unwrap();
        serde_json::from_str(&s).unwrap()
    }

    /// One bridge, one printer, online.
    pub async fn setup(&self, settings: Value) -> (FakeBridge, PrinterId, Client) {
        let bridge = self.pair().await;
        let printer = self.add_printer(&bridge.device_id, settings).await;
        let client = self.online(&bridge, std::slice::from_ref(&printer)).await;
        (bridge, printer, client)
    }

    // --- Jobs -----------------------------------------------------------------

    /// Upload a G-code file as the tray person.
    pub async fn upload(&self, gcode: &str) -> (String, String) {
        let rec = crate::files::store(
            &self.app,
            &self.tray(),
            &NewFile {
                kind: FileKind::Gcode,
                name: "bracket.gcode".into(),
                content_type: None,
            },
            Bytes::from(gcode.to_owned()),
        )
        .await
        .unwrap();
        (rec.file_id, rec.sha256)
    }

    /// Queue a job for `gcode` on `printer` as `who` (it is `ready`).
    pub async fn queue(&self, who: &Principal, printer: &PrinterId, gcode: &str) -> JobView {
        let (file_id, _) = self.upload(gcode).await;
        let view = super::queue(
            &self.app,
            who,
            QueueJob {
                printer_id: printer.clone(),
                file_id,
                name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(view.state, JobState::Ready);
        view
    }

    /// Queue and request a job as the tray person: it is `queued`.
    pub async fn queued(&self, printer: &PrinterId, gcode: &str) -> JobId {
        let job = self.queue(&self.tray(), printer, gcode).await.job_id;
        let view = super::request_print(&self.app, &self.tray(), &job)
            .await
            .unwrap();
        assert!(
            !matches!(
                view.state,
                JobState::Ready | JobState::AwaitingApproval | JobState::Failed
            ),
            "{view:?}"
        );
        job
    }

    pub async fn state(&self, job: &JobId) -> JobState {
        super::view_of(&self.app, job).await.unwrap().state
    }

    pub async fn view(&self, job: &JobId) -> JobView {
        super::view_of(&self.app, job).await.unwrap()
    }

    /// Wait until the job is in `state`.
    pub async fn wait(&self, job: &JobId, state: JobState) {
        let mut last = None;
        // 10 s: Windows CI runners can be slow (a slice restart took over 3 s).
        for _ in 0..1000 {
            let s = self.state(job).await;
            if s == state {
                return;
            }
            last = Some(s);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("job never reached {state:?}; it is {last:?}");
    }

    pub async fn transitions(&self, job: &JobId) -> Vec<store::TransitionRecord> {
        let mut tx = self.app.db.read().await.unwrap();
        let t = store::transitions(&mut tx, job).await.unwrap();
        tx.rollback().await.unwrap();
        t
    }

    /// The stored events, oldest first.
    pub async fn events(&self) -> Vec<crate::notifications::AppEvent> {
        crate::notifications::recent(&self.app, None).await.unwrap()
    }

    /// Wait until an event of `kind` for `job` was stored.
    pub async fn wait_event(&self, kind: &str, job: &JobId) -> crate::notifications::AppEvent {
        for _ in 0..300 {
            if let Some(e) = self
                .events()
                .await
                .into_iter()
                .find(|e| e.kind.name() == kind && e.job_id.as_ref() == Some(job))
            {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {kind} event for {job}");
    }

    /// Activity entries with this action, as JSON.
    pub async fn activity(
        &self,
        action: &str,
    ) -> Vec<(String, Option<String>, Option<String>, String)> {
        sqlx::query_as(
            "SELECT actor_kind, actor_id, subject, detail FROM activity WHERE action = ? ORDER BY seq",
        )
        .bind(action)
        .fetch_all(self.app.db.pool())
        .await
        .unwrap()
    }

    /// Drive a queued job through `job.prepare` and `job.start` to
    /// `printing`; returns the `job.start` command.
    pub async fn to_printing(&self, client: &mut Client, job: &JobId) -> Command {
        let prepare = client.command_of("job.prepare").await;
        self.to_printing_from(client, job, prepare).await
    }

    /// [`T::to_printing`] from a `job.prepare` already read.
    pub async fn to_printing_from(
        &self,
        client: &mut Client,
        job: &JobId,
        prepare: Command,
    ) -> Command {
        assert_eq!(&job_of(&prepare), job);
        client.ack(&prepare, AckStatus::Accepted).await;
        client.result(&prepare, Outcome::Ok).await;
        let start = client.command_of("job.start").await;
        self.wait(job, JobState::Starting).await;
        client.ack(&start, AckStatus::Accepted).await;
        self.wait(job, JobState::Printing).await;
        start
    }
}

/// Wait (real time) until `f` holds.
pub async fn until<F: AsyncFnMut() -> bool>(mut f: F) {
    for _ in 0..300 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not reached");
}

pub fn snapshot(printers: &[PrinterId], state: PrinterState) -> StateSnapshot {
    StateSnapshot {
        printers: printers
            .iter()
            .map(|p| PrinterSnapshot {
                printer_id: p.clone(),
                state: state.clone(),
                local_settings: LocalSettings {
                    allow_auto_approve: false,
                    interrupted_at: None,
                },
                job_id: None,
                telemetry: None,
            })
            .collect(),
    }
}

/// A paired fake bridge.
pub struct FakeBridge {
    pub key: SigningKey,
    pub device_id: DeviceId,
}

/// The bridge's end of a session.
pub struct Client {
    pub ws: WebSocketStream<DuplexStream>,
    pub clock: FixedClock,
}

impl Client {
    pub async fn send(&mut self, printer: Option<PrinterId>, body: BridgeBody) {
        let id = MessageId::parse(&crate::ids::new_id("evt")).unwrap();
        let message = BridgeMessage::new(id, self.clock.now(), printer, body).unwrap();
        self.ws
            .send(Message::text(serde_json::to_string(&message).unwrap()))
            .await
            .unwrap();
    }

    pub async fn ack(&mut self, command: &Command, status: AckStatus) {
        self.send(
            command.printer_id().cloned(),
            BridgeBody::Ack(Ack {
                command_id: command.id().clone(),
                status,
                detail: None,
            }),
        )
        .await;
    }

    pub async fn result(&mut self, command: &Command, outcome: Outcome) {
        self.send(
            command.printer_id().cloned(),
            BridgeBody::Result(CommandResult {
                command_id: command.id().clone(),
                outcome,
            }),
        )
        .await;
    }

    /// Report a printer state.
    pub async fn state(&mut self, printer: &PrinterId, state: PrinterState, job: Option<&JobId>) {
        self.send(
            Some(printer.clone()),
            BridgeBody::PrinterState(PrinterStateChanged {
                state,
                job_id: job.cloned(),
            }),
        )
        .await;
    }

    /// The next command from the hub within `ms`, acking any `config.sync`.
    pub async fn next_command(&mut self, ms: u64) -> Option<Command> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
        loop {
            let frame = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .ok()??;
            let text = match frame.ok()? {
                Message::Text(t) => t,
                Message::Close(_) => return None,
                _ => continue,
            };
            match serde_json::from_str::<HubMessage>(text.as_str()).unwrap() {
                HubMessage::Command(c) if c.body().type_name() == "config.sync" => {
                    self.ack(&c, AckStatus::Accepted).await;
                }
                HubMessage::Command(c) => return Some(*c),
                _ => continue,
            }
        }
    }

    /// The next command, which must be of `kind`.
    pub async fn command_of(&mut self, kind: &str) -> Command {
        let c = self
            .next_command(5000)
            .await
            .unwrap_or_else(|| panic!("no {kind} command"));
        assert_eq!(c.body().type_name(), kind, "{:?}", c.body().type_name());
        c
    }

    /// No command (other than `config.sync`) within `ms`.
    pub async fn quiet(&mut self, ms: u64) -> bool {
        match self.next_command(ms).await {
            None => true,
            Some(c) => panic!("unexpected {}", c.body().type_name()),
        }
    }
}

/// The token in a `job.start` or `job.resume`.
pub fn token_of(c: &Command) -> Option<refab_protocol::token::ApprovalToken> {
    match c.body() {
        CommandBody::JobStart(s) => Some(s.token.clone()),
        CommandBody::JobResume(r) => r.token.clone(),
        _ => None,
    }
}

/// The job a job command names.
pub fn job_of(c: &Command) -> JobId {
    match c.body() {
        CommandBody::JobStart(s) => s.job_id.clone(),
        CommandBody::JobPrepare(p) => p.job_id.clone(),
        CommandBody::JobResume(r) => r.job_id.clone(),
        CommandBody::JobCancel(r) => r.job_id.clone(),
        other => panic!("not a job command: {}", other.type_name()),
    }
}

/// The error's code.
pub fn code(e: &crate::error::ServiceError) -> &'static str {
    e.code()
}
