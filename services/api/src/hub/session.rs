//! Sessions, presence, heartbeat and event ingest (spec "Connection
//! lifecycle", "Delivery rules"; ADR-0004).
//!
//! One live session per bridge, bound to the install's fixed ID and the
//! device the session token proved; a new connection for the device closes
//! the earlier one. The first message must be `hello`, then the bridge sends
//! `state.snapshot`, which replaces the shadow copy of its printers, and the
//! hub answers with the bridge's current `config.sync`. A session with no
//! traffic for 60 s is closed and the device is offline. Every `ping` gets a
//! `pong` with `server_time`.
//!
//! Bridge messages are at-least-once: each `id` is recorded per device in
//! the same transaction as its effect, and a message whose `id` is already
//! there is dropped. Printer-scoped messages about a printer that is not
//! this device's are dropped. A state report older than the session's
//! snapshot is history and does not replace the snapshot's state.
//!
//! Frames are never logged: a command may carry a secret.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use futures_util::{SinkExt, StreamExt};
use refab_protocol::commands::{ConfigSync, Pong};
use refab_protocol::envelope::{PongBody, ProtocolVersion};
use refab_protocol::events::Log;
use refab_protocol::{
    AccountId, BridgeBody, BridgeMessage, CommandBody, DeviceId, MessageId, PongMessage, PrinterId,
    Timestamp,
};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::auth::SessionGrant;
use super::dispatch::AckEffect;
use super::fanout::LiveEvent;
use super::{Hub, lock, shadow};
use crate::config;
use crate::db::Tx;
use crate::error::ServiceError;
use crate::fleet;
use crate::ids;

/// Commands waiting to be written to one session's socket.
pub const OUTBOX: usize = 256;
/// Bridge message IDs are kept this long for dedupe, in seconds.
pub const DEDUPE_SECS: i64 = 24 * 3600;
/// How long closing a socket may take.
const CLOSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// A live session, as the hub holds it.
pub(crate) struct SessionHandle {
    pub(crate) id: u64,
    pub(crate) account_id: AccountId,
    pub(crate) connected_at: Timestamp,
    pub(crate) outbox: mpsc::Sender<String>,
    pub(crate) close: Arc<Notify>,
}

/// A live session, for the tray and the tests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionInfo {
    /// Unique within this server run.
    pub session_id: u64,
    /// The install it is bound to (the protocol's `account_id`).
    pub account_id: AccountId,
    /// The device it is bound to.
    pub device_id: DeviceId,
    /// When it opened.
    pub connected_at: Timestamp,
}

/// How a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// The bridge closed or the socket failed.
    Dropped,
    /// No traffic for the silence timeout.
    Silent,
    /// Closed by the hub (a newer session, or the pairing was removed).
    Closed,
    /// The bridge broke the protocol (first message not `hello`).
    Violation,
}

/// Per-connection state.
#[derive(Debug, Default)]
struct Conn {
    got_hello: bool,
    snapshot_ts: Option<Timestamp>,
    synced: bool,
}

impl Conn {
    /// Is a report made at `ts` older than this connection's snapshot?
    fn stale(&self, ts: Timestamp) -> bool {
        self.snapshot_ts.is_some_and(|s| ts < s)
    }
}

/// What to do once a message's transaction committed.
enum Effect {
    Live(LiveEvent),
    Ack(AckEffect),
    Log(Log),
    SendConfigSync,
    /// A fresh `config.sync` after a change the bridge itself caused (its
    /// printer's detected settings), whatever was sent on connect.
    ConfigSyncs(Vec<(DeviceId, ConfigSync)>),
}

fn new_hub_id() -> MessageId {
    MessageId::parse(&ids::new_id("hub")).expect("a fresh ULID is a valid message ID")
}

impl Hub {
    /// Is the device's session live right now?
    pub fn is_online(&self, device: &DeviceId) -> bool {
        lock(&self.sessions).contains_key(device)
    }

    /// Did `device` say in its `hello` that it can do `capability`?
    pub fn has_capability(&self, device: &DeviceId, capability: &str) -> bool {
        lock(&self.capabilities)
            .get(device)
            .is_some_and(|c| c.iter().any(|x| x == capability))
    }

    /// Every live session.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        let mut out: Vec<SessionInfo> = lock(&self.sessions)
            .iter()
            .map(|(device, s)| SessionInfo {
                session_id: s.id,
                account_id: s.account_id.clone(),
                device_id: device.clone(),
                connected_at: s.connected_at,
            })
            .collect();
        out.sort_by_key(|s| s.session_id);
        out
    }

    /// Close the device's live session, if any.
    pub(crate) fn close_session(&self, device: &DeviceId) {
        if let Some(old) = lock(&self.sessions).remove(device) {
            old.close.notify_one();
        }
    }

    /// Write one frame to the device's live session (the dispatcher).
    pub(crate) fn write_to_session(&self, device: &DeviceId, text: String) -> bool {
        lock(&self.sessions)
            .get(device)
            .is_some_and(|s| s.outbox.try_send(text).is_ok())
    }

    fn register(&self, grant: &SessionGrant) -> (u64, mpsc::Receiver<String>, Arc<Notify>) {
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        let (outbox, rx) = mpsc::channel(OUTBOX);
        let close = Arc::new(Notify::new());
        let handle = SessionHandle {
            id,
            account_id: grant.account_id.clone(),
            connected_at: self.clock.now(),
            outbox,
            close: close.clone(),
        };
        if let Some(old) = lock(&self.sessions).insert(grant.device_id.clone(), handle) {
            tracing::info!(device_id = %grant.device_id, "a newer session replaces the device's earlier one");
            old.close.notify_one();
        }
        (id, rx, close)
    }

    /// Forget session `id` if it is still the device's live one.
    fn unregister(&self, device: &DeviceId, id: u64) -> bool {
        let mut sessions = lock(&self.sessions);
        if sessions.get(device).is_some_and(|s| s.id == id) {
            sessions.remove(device);
            true
        } else {
            false
        }
    }

    async fn record_presence(&self, device: &DeviceId, online: bool) {
        let result = async {
            let mut tx = self.db.write().await?;
            fleet::set_presence(&mut tx, device, online).await?;
            tx.commit().await?;
            Ok::<(), ServiceError>(())
        }
        .await;
        if let Err(e) = result {
            tracing::error!(device_id = %device, error = %e, "cannot record presence");
        }
        self.publish(LiveEvent::Presence {
            device_id: device.clone(),
            online,
        });
    }

    /// Run one bridge connection until it ends. `grant` comes from a used-up
    /// session token; the socket is already upgraded.
    pub async fn run_session<S>(self: Arc<Self>, grant: SessionGrant, mut ws: WebSocketStream<S>)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let device = grant.device_id.clone();
        let (id, mut outbox, close) = self.register(&grant);
        tracing::info!(device_id = %device, session = id, "bridge connected");
        self.record_presence(&device, true).await;

        let mut conn = Conn::default();
        let mut last_heard = Instant::now();
        let end = loop {
            let silent_at = last_heard + self.timing.silence;
            tokio::select! {
                biased;
                _ = close.notified() => break End::Closed,
                _ = tokio::time::sleep_until(silent_at) => break End::Silent,
                out = outbox.recv() => match out {
                    Some(text) => {
                        if ws.send(Message::text(text)).await.is_err() {
                            break End::Dropped;
                        }
                    }
                    None => break End::Closed,
                },
                frame = ws.next() => match frame {
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break End::Dropped,
                    Some(Ok(Message::Text(text))) => {
                        last_heard = Instant::now();
                        match self.on_text(&device, &mut conn, text.as_str()).await {
                            Ok(replies) => {
                                let mut failed = false;
                                for reply in replies {
                                    if ws.send(Message::text(reply)).await.is_err() {
                                        failed = true;
                                        break;
                                    }
                                }
                                if failed {
                                    break End::Dropped;
                                }
                            }
                            Err(end) => break end,
                        }
                    }
                    Some(Ok(_)) => last_heard = Instant::now(),
                },
            }
        };

        // Offline first (in memory), then close the socket, then record it.
        let was_current = self.unregister(&device, id);
        let frame = match end {
            End::Violation => Some(CloseFrame {
                code: CloseCode::Policy,
                reason: "hello must come first".into(),
            }),
            End::Silent => Some(CloseFrame {
                code: CloseCode::Away,
                reason: "no traffic for 60 s".into(),
            }),
            End::Closed => Some(CloseFrame {
                code: CloseCode::Normal,
                reason: "session closed by the hub".into(),
            }),
            End::Dropped => None,
        };
        if end != End::Dropped {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, ws.close(frame)).await;
        }
        tracing::info!(device_id = %device, session = id, reason = ?end, "bridge disconnected");
        if was_current {
            self.record_presence(&device, false).await;
        }
    }

    /// One text frame. `Ok` holds the frames to write back (a `pong`);
    /// `Err` ends the session.
    async fn on_text(
        &self,
        device: &DeviceId,
        conn: &mut Conn,
        text: &str,
    ) -> Result<Vec<String>, End> {
        let message: BridgeMessage = match serde_json::from_str(text) {
            Ok(m) => m,
            Err(_) if !conn.got_hello => return Err(End::Violation),
            Err(_) => {
                // Never log the text or the parse error: either may hold data
                // the bridge did not mean for a log.
                tracing::warn!(device_id = %device, "a bridge message did not parse; ignored");
                return Ok(vec![]);
            }
        };
        if !conn.got_hello {
            let BridgeBody::Hello(hello) = message.body() else {
                return Err(End::Violation);
            };
            conn.got_hello = true;
            lock(&self.capabilities).insert(device.clone(), hello.capabilities.clone());
            tracing::info!(device_id = %device, bridge_version = %hello.bridge_version, os = %hello.os, "hello");
            self.prune_events().await;
        }
        match message.body() {
            BridgeBody::Hello(_) => return Ok(vec![]),
            BridgeBody::Ping(_) => {
                let pong = PongMessage {
                    v: ProtocolVersion,
                    id: new_hub_id(),
                    ts: self.clock.now(),
                    body: PongBody::Pong(Pong {
                        server_time: self.clock.now(),
                        ping_id: message.id().clone(),
                    }),
                };
                let text = serde_json::to_string(&pong).expect("a pong serializes");
                return Ok(vec![text]);
            }
            _ => {}
        }
        match self.ingest(device, conn, message).await {
            Ok(effects) => {
                for effect in effects {
                    self.run_effect(device, conn, effect).await;
                }
            }
            Err(e) => {
                tracing::error!(device_id = %device, error = %e, "cannot ingest a bridge message");
            }
        }
        Ok(vec![])
    }

    async fn run_effect(&self, device: &DeviceId, conn: &mut Conn, effect: Effect) {
        match effect {
            Effect::Live(event) => self.publish(event),
            Effect::Ack(ack) => self.deliver(ack),
            Effect::Log(log) => {
                let target = log.target.as_deref().unwrap_or("");
                match log.level {
                    refab_protocol::events::LogLevel::Error => {
                        tracing::error!(device_id = %device, bridge_target = target, "bridge: {}", log.message)
                    }
                    refab_protocol::events::LogLevel::Warn => {
                        tracing::warn!(device_id = %device, bridge_target = target, "bridge: {}", log.message)
                    }
                    refab_protocol::events::LogLevel::Info => {
                        tracing::info!(device_id = %device, bridge_target = target, "bridge: {}", log.message)
                    }
                    refab_protocol::events::LogLevel::Debug => {
                        tracing::debug!(device_id = %device, bridge_target = target, "bridge: {}", log.message)
                    }
                }
            }
            Effect::ConfigSyncs(syncs) => {
                for (to, sync) in syncs {
                    if let Err(e) = self
                        .dispatch(&to, None, CommandBody::ConfigSync(sync), None)
                        .await
                    {
                        tracing::info!(device_id = %to, error = %e, "config.sync not sent now; the bridge gets it on connect");
                    }
                }
            }
            Effect::SendConfigSync => {
                if conn.synced {
                    return;
                }
                conn.synced = true;
                let sync = async {
                    let mut tx = self.db.read().await?;
                    let sync = config::build_sync(&mut tx, device).await?;
                    tx.rollback().await?;
                    Ok::<_, ServiceError>(sync)
                }
                .await;
                match sync {
                    Ok(sync) => {
                        if let Err(e) = self
                            .dispatch(device, None, CommandBody::ConfigSync(sync), None)
                            .await
                        {
                            tracing::warn!(device_id = %device, error = %e, "config.sync not sent on connect");
                        }
                    }
                    Err(e) => {
                        tracing::error!(device_id = %device, error = %e, "cannot build config.sync")
                    }
                }
            }
        }
    }

    /// Drop dedupe records older than 24 h.
    async fn prune_events(&self) {
        let cutoff = self.clock.now().unix_seconds() - DEDUPE_SECS;
        let result = async {
            let mut tx = self.db.write().await?;
            sqlx::query("DELETE FROM hub_events WHERE received_at < ?")
                .bind(cutoff)
                .execute(&mut *tx)
                .await?;
            tx.commit().await
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "cannot prune the event dedupe records");
        }
    }

    /// Record the message's ID and apply it, in one transaction. A duplicate
    /// changes nothing.
    async fn ingest(
        &self,
        device: &DeviceId,
        conn: &mut Conn,
        message: BridgeMessage,
    ) -> Result<Vec<Effect>, ServiceError> {
        let mut tx = self.db.write().await?;
        let fresh = sqlx::query(
            "INSERT INTO hub_events (device_id, event_id, received_at) VALUES (?, ?, ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(device.as_str())
        .bind(message.id().as_str())
        .bind(self.clock.now().unix_seconds())
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if !fresh {
            tx.rollback().await?;
            tracing::debug!(device_id = %device, event_id = %message.id(), "duplicate bridge message dropped");
            return Ok(vec![]);
        }
        let effects = self.apply(&mut tx, device, conn, message).await?;
        tx.commit().await?;
        Ok(effects)
    }

    async fn apply(
        &self,
        tx: &mut Tx,
        device: &DeviceId,
        conn: &mut Conn,
        message: BridgeMessage,
    ) -> Result<Vec<Effect>, ServiceError> {
        let ts = message.ts();
        let printer = message.printer_id().cloned();
        let live = |body: BridgeBody, printer: Option<PrinterId>| {
            Effect::Live(LiveEvent::Bridge {
                device_id: device.clone(),
                printer_id: printer,
                ts,
                body,
            })
        };
        // A printer-scoped message must be about one of this device's printers.
        if let Some(p) = &printer
            && !matches!(
                message.body(),
                BridgeBody::Ack(_) | BridgeBody::Result(_) | BridgeBody::Log(_)
            )
            && !shadow::owns(tx, device, p).await?
        {
            tracing::warn!(device_id = %device, printer_id = %p, kind = message.body().type_name(), "message about a printer that is not this bridge's; dropped");
            return Ok(vec![]);
        }
        let body = message.into_body();
        let effects = match body {
            BridgeBody::Hello(_) | BridgeBody::Ping(_) => vec![],
            BridgeBody::StateSnapshot(mut snapshot) => {
                if conn.stale(ts) {
                    return Ok(vec![]);
                }
                // Only this bridge's printers; another's are not its to report.
                let mut owned = Vec::with_capacity(snapshot.printers.len());
                for p in snapshot.printers {
                    if shadow::owns(tx, device, &p.printer_id).await? {
                        owned.push(p);
                    } else {
                        tracing::warn!(device_id = %device, printer_id = %p.printer_id, "snapshot names a printer that is not this bridge's; ignored");
                    }
                }
                snapshot.printers = owned;
                fleet::apply_snapshot(tx, device, &snapshot).await?;
                let kept: Vec<&PrinterId> =
                    snapshot.printers.iter().map(|p| &p.printer_id).collect();
                shadow::clear_missing(tx, device, &kept).await?;
                conn.snapshot_ts = Some(ts);
                vec![
                    live(BridgeBody::StateSnapshot(snapshot), None),
                    Effect::SendConfigSync,
                ]
            }
            BridgeBody::PrinterState(change) => {
                let p = printer.clone().expect("printer-scoped");
                if conn.stale(ts) {
                    vec![]
                } else {
                    fleet::apply_state(tx, &p, &change, self.clock.now()).await?;
                    vec![live(BridgeBody::PrinterState(change), printer)]
                }
            }
            BridgeBody::PrinterTelemetry(t) => {
                let p = printer.clone().expect("printer-scoped");
                if conn.stale(ts) {
                    vec![]
                } else {
                    shadow::set_telemetry(tx, &p, &t).await?;
                    vec![live(BridgeBody::PrinterTelemetry(t), printer)]
                }
            }
            BridgeBody::PrinterLocalSettings(l) => {
                let p = printer.clone().expect("printer-scoped");
                if conn.stale(ts) {
                    vec![]
                } else {
                    shadow::set_local_settings(tx, &p, &l).await?;
                    vec![live(BridgeBody::PrinterLocalSettings(l), printer)]
                }
            }
            BridgeBody::PrinterCapabilities(report) => {
                // The whole set each time, applied in arrival order: not
                // subject to the snapshot rule (bridge-hub protocol,
                // "Delivery rules"; ADR-0033).
                let p = printer.clone().expect("printer-scoped");
                let stored =
                    fleet::profile::store_capabilities(tx, device, &p, &report, self.clock.now())
                        .await?;
                let mut effects = vec![live(BridgeBody::PrinterCapabilities(report), printer)];
                if let Some(syncs) = stored {
                    effects.push(Effect::ConfigSyncs(syncs));
                }
                effects
            }
            // A printer query's answer: for the request waiting on it
            // (`fleet::query_printer`), never stored.
            body @ (BridgeBody::PrinterDiscovered(_)
            | BridgeBody::PrinterQueryAnswer(_)
            | BridgeBody::JobProgress(_)
            | BridgeBody::JobFinished(_)
            | BridgeBody::JobFailed(_)
            | BridgeBody::CameraSnapshot(_)) => vec![live(body, printer)],
            BridgeBody::Ack(ack) => self
                .record_ack(tx, device, &ack)
                .await?
                .map(Effect::Ack)
                .into_iter()
                .collect(),
            BridgeBody::Result(result) => self
                .record_result(tx, device, &result)
                .await?
                .map(Effect::Ack)
                .into_iter()
                .collect(),
            BridgeBody::Log(log) => vec![Effect::Log(log)],
        };
        Ok(effects)
    }
}
