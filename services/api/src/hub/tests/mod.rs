//! Device Hub tests: a fresh database, a hub with a clock the test sets, and
//! a fake bridge that speaks the protocol from `refab-protocol` (the bridge's
//! own `refab-link` is an apps crate the server may not depend on,
//! ADR-0018). Device keys are generated per test; nothing secret is
//! committed.

mod dispatch;
mod ingest;
mod pairing;
mod sessions;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use refab_protocol::events::{Hello, LocalSettings, PrinterSnapshot, PrinterState, StateSnapshot};
use refab_protocol::pairing::{Challenge, DevicePublicKey, device_auth_message};
use refab_protocol::{
    Ack, AckStatus, BridgeBody, BridgeMessage, Command, DeviceId, HubMessage, MessageId, PrinterId,
    Timestamp,
};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;
use tower::ServiceExt;

use super::{Hub, Timing, routes};
use crate::clock::FixedClock;
use crate::db::Db;
use crate::install::{self, Install};
use crate::secrets::MemorySecretStore;

pub const LOOPBACK: &str = "127.0.0.1:50200";
pub const LAN: &str = "192.168.1.50:50200";

/// 2026-12-02T15:00:00Z.
pub fn t0() -> Timestamp {
    "2026-12-02T15:00:00Z".parse().unwrap()
}

/// A folder removed when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        let dir = std::env::temp_dir().join(format!("refab-hub-{}", crate::ids::ulid()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct H {
    pub hub: Arc<Hub>,
    pub db: Db,
    pub clock: FixedClock,
    pub install: Arc<Install>,
    pub secrets: Arc<MemorySecretStore>,
    pub _dir: TempDir,
}

impl H {
    pub async fn new() -> H {
        let dir = TempDir::new();
        let db = Db::open(&dir.0.join("refab.db")).await.unwrap();
        let install = Arc::new(install::bootstrap_with_time_zone(&db, None).await.unwrap());
        let clock = FixedClock::new(t0());
        let secrets = Arc::new(MemorySecretStore::default());
        let hub = Hub::with_timing(
            install.clone(),
            db.clone(),
            Arc::new(clock.clone()),
            secrets.as_ref(),
            Timing::default(),
        )
        .await
        .unwrap();
        H {
            hub,
            db,
            clock,
            install,
            secrets,
            _dir: dir,
        }
    }

    /// The hub's routes as a client at `peer` reaches them.
    pub fn router_at(&self, peer: &str) -> Router {
        routes(self.hub.clone()).layer(MockConnectInfo(peer.parse::<SocketAddr>().unwrap()))
    }

    /// POST JSON from loopback.
    pub async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        call(&self.router_at(LOOPBACK), Method::POST, path, Some(body)).await
    }

    /// Pair a new fake bridge with a fresh code.
    pub async fn pair(&self) -> FakeBridge {
        let code = crate::hub::BridgePairingCodes::issue(self.hub.as_ref()).unwrap();
        let key = FakeBridge::new_key();
        let (status, body) = self
            .post(
                "/devices/pair",
                json!({
                    "code": code.code.expose(),
                    "public_key": DevicePublicKey::from_bytes(key.verifying_key().to_bytes()).to_string(),
                    "name": "Workshop PC",
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        FakeBridge {
            key,
            device_id: DeviceId::parse(body["device_id"].as_str().unwrap()).unwrap(),
        }
    }

    /// A session token for `bridge` through challenge and session.
    pub async fn session_token(&self, bridge: &FakeBridge) -> String {
        let (status, body) = self
            .post("/devices/challenge", json!({"device_id": bridge.device_id}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let challenge = Challenge::parse(body["challenge"].as_str().unwrap()).unwrap();
        let (status, body) = self
            .post(
                "/devices/session",
                json!({
                    "device_id": bridge.device_id,
                    "challenge": challenge,
                    "signature": bridge.sign(&challenge),
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["session_token"].as_str().unwrap().to_owned()
    }

    /// Connect `bridge` over an in-memory socket: a session token, then the
    /// hub's session loop on one end and the bridge's socket on the other.
    pub async fn connect(&self, bridge: &FakeBridge) -> Client {
        let token = self.session_token(bridge).await;
        self.connect_with_token(&token).await
    }

    /// Connect with a session token.
    pub async fn connect_with_token(&self, token: &str) -> Client {
        let grant = self
            .hub
            .accept_session_token(token)
            .await
            .expect("a fresh token");
        let (server_io, client_io) = tokio::io::duplex(1 << 16);
        let server = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
        let hub = self.hub.clone();
        tokio::spawn(hub.run_session(grant, server));
        let ws = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        Client {
            ws,
            clock: self.clock.clone(),
        }
    }

    /// Connect, send `hello` and an empty-state snapshot of `printers`, and
    /// read the `config.sync` the hub answers with.
    pub async fn online(&self, bridge: &FakeBridge, printers: &[PrinterId]) -> Client {
        let mut client = self.connect(bridge).await;
        client.hello().await;
        client.snapshot(printers).await;
        let sync = client.command().await;
        assert_eq!(sync.body().type_name(), "config.sync");
        assert!(self.hub.is_online(&bridge.device_id));
        // Ack it, so no command of the test's is left waiting.
        client.ack(&sync, AckStatus::Accepted).await;
        let id = sync.id().clone();
        self.until(async || self.command_status(&id).await.as_deref() == Some("accepted"))
            .await;
        client
    }

    /// Add a printer to `device` directly in the database.
    pub async fn add_printer(&self, device: &DeviceId) -> PrinterId {
        let printer = crate::ids::printer();
        let mut tx = self.db.write().await.unwrap();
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
             VALUES ('printer', ?, '{}', 0, unixepoch())",
        )
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        printer
    }

    /// A printer's shadow state (`kind`), if any.
    pub async fn shadow_kind(&self, printer: &PrinterId) -> Option<String> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT state FROM printer_shadow WHERE printer_id = ?")
                .bind(printer.as_str())
                .fetch_optional(self.db.pool())
                .await
                .unwrap();
        row.map(|(s,)| {
            serde_json::from_str::<Value>(&s).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_owned()
        })
    }

    /// A stored command's status.
    pub async fn command_status(&self, id: &MessageId) -> Option<String> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT status FROM hub_commands WHERE command_id = ?")
                .bind(id.as_str())
                .fetch_optional(self.db.pool())
                .await
                .unwrap();
        row.map(|(s,)| s)
    }

    /// The device's `online` flag in the database.
    pub async fn db_online(&self, device: &DeviceId) -> bool {
        let (online,): (bool,) = sqlx::query_as("SELECT online FROM devices WHERE device_id = ?")
            .bind(device.as_str())
            .fetch_one(self.db.pool())
            .await
            .unwrap();
        online
    }

    /// Wait (real time) until `f` holds.
    pub async fn until<F: AsyncFnMut() -> bool>(&self, mut f: F) {
        for _ in 0..200 {
            if f().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("condition not reached");
    }
}

/// Send a request to a router; the status and the JSON body (or `null`).
pub async fn call(
    router: &Router,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path);
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let res = router
        .clone()
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A paired fake bridge: its device ID and its key.
pub struct FakeBridge {
    pub key: SigningKey,
    pub device_id: DeviceId,
}

impl FakeBridge {
    pub fn new_key() -> SigningKey {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).unwrap();
        SigningKey::from_bytes(&seed)
    }

    pub fn sign(&self, challenge: &Challenge) -> String {
        let sig = self
            .key
            .sign(&device_auth_message(&self.device_id, challenge));
        sig.to_bytes().iter().map(|b| format!("{b:02x}")).collect()
    }
}

pub fn evt_id() -> MessageId {
    MessageId::parse(&crate::ids::new_id("evt")).unwrap()
}

/// The bridge's end of a session.
pub struct Client {
    pub ws: WebSocketStream<DuplexStream>,
    pub clock: FixedClock,
}

impl Client {
    /// Send a message with a fresh ID, made now; returns it.
    pub async fn send(&mut self, printer: Option<PrinterId>, body: BridgeBody) -> BridgeMessage {
        use crate::clock::Clock;
        let message = BridgeMessage::new(evt_id(), self.clock.now(), printer, body).unwrap();
        self.send_message(&message).await;
        message
    }

    pub async fn send_message(&mut self, message: &BridgeMessage) {
        self.ws
            .send(Message::text(serde_json::to_string(message).unwrap()))
            .await
            .unwrap();
    }

    pub async fn hello(&mut self) {
        self.send(
            None,
            BridgeBody::Hello(Hello {
                bridge_version: "0.0.0".into(),
                os: "test".into(),
                capabilities: vec!["usb".into()],
            }),
        )
        .await;
    }

    pub async fn snapshot(&mut self, printers: &[PrinterId]) -> BridgeMessage {
        self.send(
            None,
            BridgeBody::StateSnapshot(snapshot_of(printers, PrinterState::Idle)),
        )
        .await
    }

    /// Ack `command` (printer-scoped like it).
    pub async fn ack(&mut self, command: &Command, status: AckStatus) -> BridgeMessage {
        self.send(
            command.printer_id().cloned(),
            BridgeBody::Ack(Ack {
                command_id: command.id().clone(),
                status,
                detail: None,
            }),
        )
        .await
    }

    /// Nothing arrives from the hub within `ms` milliseconds (real time).
    pub async fn quiet_for(&mut self, ms: u64) -> bool {
        tokio::time::timeout(Duration::from_millis(ms), self.ws.next())
            .await
            .is_err()
    }

    /// The next frame from the hub, as a hub message (5 s at most).
    pub async fn next(&mut self) -> Option<HubMessage> {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(5), self.ws.next())
                .await
                .ok()??;
            match frame.ok()? {
                Message::Text(t) => return Some(serde_json::from_str(t.as_str()).unwrap()),
                Message::Close(_) => return None,
                _ => continue,
            }
        }
    }

    /// The next frame, which must be a command.
    pub async fn command(&mut self) -> Command {
        match self.next().await {
            Some(HubMessage::Command(c)) => *c,
            other => panic!("expected a command, got {other:?}"),
        }
    }

    /// Is the socket closed by the hub (within 5 s)?
    pub async fn closed(&mut self) -> bool {
        loop {
            match tokio::time::timeout(Duration::from_secs(5), self.ws.next()).await {
                Err(_) => return false,
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => return true,
                Ok(Some(Ok(_))) => continue,
            }
        }
    }
}

pub fn snapshot_of(printers: &[PrinterId], state: PrinterState) -> StateSnapshot {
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
