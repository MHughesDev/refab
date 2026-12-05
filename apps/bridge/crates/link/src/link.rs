//! The connection loop (spec "Connection lifecycle", "Delivery rules").
//!
//! Connect (challenge, session token, upgrade) → `hello` → `state.snapshot`
//! → flush the outbox → then, until the socket drops: hand each command to
//! the [`CommandHandler`] as it is read and send back its ack when it is
//! ready, without a slow check holding up a stop ([`crate::dispatch`],
//! G-07), record each `pong` in the
//! [`Clock`], `ping` every 20 s, drop a socket silent for 60 s. Between
//! connections, wait with jittered backoff (1 s → 60 s).
//!
//! The link holds no command: one that was not read when a socket drops is
//! lost, and the cloud never re-sends it. Only bridge messages wait in the
//! bounded [`Outbox`].

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use refab_protocol::envelope::PongBody;
use refab_protocol::events::{Hello, Ping};
use refab_protocol::{
    Ack, AckStatus, BridgeBody, BridgeMessage, EnvelopeError, HubMessage, MessageId, PrinterId,
    RejectReason, peek_message_id,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{self, Message};

use crate::backoff::{BACKOFF_MAX, BACKOFF_MIN, Backoff};
use crate::buffer::{DEFAULT_BUFFER_CAPACITY, Outbox};
use crate::clock::Clock;
use crate::cloud::{Cloud, ConnectError, HubSocket};
use crate::dispatch::Lanes;
use crate::handler::{CommandHandler, SnapshotProvider};
use crate::identity::DeviceKeyStore;

/// How often the bridge pings the hub.
pub const PING_INTERVAL: Duration = Duration::from_secs(20);
/// How long the hub may stay silent before the bridge reconnects.
pub const SILENCE_TIMEOUT: Duration = Duration::from_secs(60);

/// How the link behaves. [`LinkConfig::new`] gives the spec's values.
#[derive(Clone, Debug)]
pub struct LinkConfig {
    /// What `hello` says.
    pub hello: Hello,
    /// Outbox bound, in messages.
    pub buffer_capacity: usize,
    /// Shortest wait between connection attempts.
    pub backoff_min: Duration,
    /// Longest wait between connection attempts.
    pub backoff_max: Duration,
    /// `ping` interval.
    pub ping_interval: Duration,
    /// Reconnect after this long without a frame from the hub.
    pub silence_timeout: Duration,
    /// The clock the offset is measured with (shared with the handle).
    pub clock: Clock,
}

impl LinkConfig {
    /// The spec's values: backoff 1 s → 60 s, ping every 20 s, silence 60 s.
    pub fn new(hello: Hello) -> Self {
        LinkConfig {
            hello,
            buffer_capacity: DEFAULT_BUFFER_CAPACITY,
            backoff_min: BACKOFF_MIN,
            backoff_max: BACKOFF_MAX,
            ping_interval: PING_INTERVAL,
            silence_timeout: SILENCE_TIMEOUT,
            clock: Clock::default(),
        }
    }
}

/// What the link is doing, for the tray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkStatus {
    /// Not started.
    Idle,
    /// No device identity: pair first.
    NotPaired,
    /// Authenticating and opening the socket.
    Connecting,
    /// Connected to the hub.
    Connected,
    /// Disconnected; the next attempt is after `retry_in`.
    Waiting {
        /// The backoff wait.
        retry_in: Duration,
    },
    /// The device was revoked: pair again.
    Revoked,
    /// Stopped by [`LinkHandle::stop`].
    Stopped,
}

/// Why [`Link::run`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkExit {
    /// No device identity in the store.
    NotPaired,
    /// The hub said the device is revoked.
    Revoked,
    /// [`LinkHandle::stop`] was called.
    Stopped,
}

/// How one connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionEnd {
    Stopped,
    Dropped,
}

/// The rest of the bridge's side of the link: report events, read the clock
/// offset and the status, stop the link.
#[derive(Clone, Debug)]
pub struct LinkHandle {
    outbox: Outbox,
    clock: Clock,
    status: watch::Receiver<LinkStatus>,
    stop: Arc<watch::Sender<bool>>,
}

impl LinkHandle {
    /// Queue an event for the hub (sent at once when connected, buffered
    /// otherwise). Returns its message ID.
    pub fn send(
        &self,
        printer_id: Option<PrinterId>,
        body: BridgeBody,
    ) -> Result<MessageId, EnvelopeError> {
        let message = new_message(&self.clock, printer_id, body)?;
        let id = message.id().clone();
        self.outbox.push(message);
        Ok(id)
    }

    /// The clock offset, for the gate (known and within 30 s, ADR-0016).
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// The outbox (to inspect what is waiting).
    pub fn outbox(&self) -> &Outbox {
        &self.outbox
    }

    /// The link's status, to watch.
    pub fn status(&self) -> watch::Receiver<LinkStatus> {
        self.status.clone()
    }

    /// Stop the link: it closes the socket and [`Link::run`] returns.
    pub fn stop(&self) {
        self.stop.send_replace(true);
    }
}

/// The bridge's cloud link. Build it with [`Link::new`], then await
/// [`Link::run`].
pub struct Link<H, S> {
    cloud: Cloud,
    store: Arc<dyn DeviceKeyStore>,
    handler: Arc<H>,
    snapshots: Arc<S>,
    config: LinkConfig,
    outbox: Outbox,
    /// Commands still being checked, which later ones may have to follow.
    lanes: std::sync::Mutex<Lanes>,
    backoff: Backoff,
    status: watch::Sender<LinkStatus>,
    stop: Arc<watch::Sender<bool>>,
}

impl<H: CommandHandler, S: SnapshotProvider> Link<H, S> {
    /// A link and its handle.
    pub fn new(
        cloud: Cloud,
        store: Arc<dyn DeviceKeyStore>,
        handler: Arc<H>,
        snapshots: Arc<S>,
        config: LinkConfig,
    ) -> (Self, LinkHandle) {
        let outbox = Outbox::new(config.buffer_capacity);
        let (status, status_rx) = watch::channel(LinkStatus::Idle);
        let stop = Arc::new(watch::channel(false).0);
        let handle = LinkHandle {
            outbox: outbox.clone(),
            clock: config.clock.clone(),
            status: status_rx,
            stop: stop.clone(),
        };
        let link = Link {
            cloud,
            store,
            handler,
            snapshots,
            backoff: Backoff::new(config.backoff_min, config.backoff_max),
            config,
            outbox,
            lanes: std::sync::Mutex::new(Lanes::default()),
            status,
            stop,
        };
        (link, handle)
    }

    /// Replace the backoff (tests use a fixed jitter).
    pub fn with_backoff(mut self, backoff: Backoff) -> Self {
        self.backoff = backoff;
        self
    }

    fn set_status(&self, status: LinkStatus) {
        self.status.send_replace(status);
    }

    /// Connect, and reconnect after every drop, until stopped, revoked or
    /// not paired.
    pub async fn run(mut self) -> LinkExit {
        let mut stop = self.stop.subscribe();
        loop {
            if *stop.borrow() {
                self.set_status(LinkStatus::Stopped);
                return LinkExit::Stopped;
            }
            match self.store.load() {
                Ok(None) => {
                    tracing::warn!("no device identity: pair the bridge first");
                    self.set_status(LinkStatus::NotPaired);
                    return LinkExit::NotPaired;
                }
                Err(e) => tracing::warn!(error = %e, "cannot load the device identity"),
                Ok(Some(identity)) => {
                    self.set_status(LinkStatus::Connecting);
                    let connected = tokio::select! {
                        result = self.cloud.connect(&identity) => result,
                        _ = stopped(&mut stop) => {
                            self.set_status(LinkStatus::Stopped);
                            return LinkExit::Stopped;
                        }
                    };
                    match connected {
                        Ok(socket) => {
                            tracing::info!(device_id = %identity.device_id, "connected to the hub");
                            self.set_status(LinkStatus::Connected);
                            let (end, healthy) = self.session(socket).await;
                            if healthy {
                                self.backoff.reset();
                            }
                            if end == SessionEnd::Stopped {
                                self.set_status(LinkStatus::Stopped);
                                return LinkExit::Stopped;
                            }
                            tracing::info!("disconnected from the hub");
                        }
                        Err(ConnectError::Revoked) => {
                            tracing::warn!(device_id = %identity.device_id, "the device was revoked: pair again");
                            self.set_status(LinkStatus::Revoked);
                            return LinkExit::Revoked;
                        }
                        Err(ConnectError::Retry(e)) => {
                            tracing::warn!(error = %e, "cannot connect to the hub");
                        }
                    }
                }
            }
            let delay = self.backoff.next_delay();
            self.set_status(LinkStatus::Waiting { retry_in: delay });
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = stopped(&mut stop) => {
                    self.set_status(LinkStatus::Stopped);
                    return LinkExit::Stopped;
                }
            }
        }
    }

    /// One connection. Returns how it ended and whether it got a `pong`.
    async fn session(&self, socket: HubSocket) -> (SessionEnd, bool) {
        let (mut sink, mut stream) = socket.split();
        let mut stop = self.stop.subscribe();

        // hello, then state.snapshot, before anything else (ADR-0004).
        let hello = self.message(None, BridgeBody::Hello(self.config.hello.clone()));
        if send(&mut sink, &hello).await.is_err() {
            return (SessionEnd::Dropped, false);
        }
        let snapshot = self.snapshots.snapshot().await;
        let snapshot = self.message(None, BridgeBody::StateSnapshot(snapshot));
        if send(&mut sink, &snapshot).await.is_err() {
            return (SessionEnd::Dropped, false);
        }
        if self.flush(&mut sink).await.is_err() {
            return (SessionEnd::Dropped, false);
        }

        let every = self.config.ping_interval;
        // The first ping goes at once: until a pong gives the gate the hub's
        // clock offset, it refuses starts (`clock_skew`), so a start approved
        // just after connecting would otherwise wait a whole interval.
        let mut ping_timer = tokio::time::interval(every);
        ping_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_heard = Instant::now();
        let mut pending_ping: Option<(MessageId, Instant)> = None;
        let mut got_pong = false;
        let end = loop {
            let silent_at = last_heard + self.config.silence_timeout;
            tokio::select! {
                _ = stopped(&mut stop) => break SessionEnd::Stopped,
                frame = stream.next() => match frame {
                    None => break SessionEnd::Dropped,
                    Some(Err(e)) => {
                        tracing::info!(error = %e, "the hub socket failed");
                        break SessionEnd::Dropped;
                    }
                    Some(Ok(Message::Close(_))) => break SessionEnd::Dropped,
                    Some(Ok(Message::Text(text))) => {
                        last_heard = Instant::now();
                        match self.on_text(text.as_str(), &mut sink, &mut pending_ping).await {
                            Ok(pong) => got_pong |= pong,
                            Err(()) => break SessionEnd::Dropped,
                        }
                    }
                    Some(Ok(_)) => last_heard = Instant::now(),
                },
                _ = self.outbox.notified() => {}
                _ = ping_timer.tick() => {
                    let ping = self.message(None, BridgeBody::Ping(Ping {}));
                    pending_ping = Some((ping.id().clone(), Instant::now()));
                    if send(&mut sink, &ping).await.is_err() {
                        break SessionEnd::Dropped;
                    }
                }
                _ = tokio::time::sleep_until(silent_at) => {
                    tracing::info!("the hub was silent too long; reconnecting");
                    break SessionEnd::Dropped;
                }
            }
            if self.flush(&mut sink).await.is_err() {
                break SessionEnd::Dropped;
            }
        };
        if end == SessionEnd::Stopped {
            let _ = sink.close().await;
        }
        (end, got_pong)
    }

    /// Send what waits in the outbox, oldest first. A message leaves the
    /// outbox only once it was written to the socket.
    async fn flush(&self, sink: &mut Sink) -> Result<(), tungstenite::Error> {
        while let Some(message) = self.outbox.with(|b| b.front().cloned()) {
            send(sink, &message).await?;
            self.outbox.with(|b| {
                if b.front().map(BridgeMessage::id) == Some(message.id()) {
                    b.pop_front();
                }
            });
        }
        Ok(())
    }

    /// One text frame from the hub. `Ok(true)` for a `pong`; `Err` when the
    /// socket failed while answering.
    async fn on_text(
        &self,
        text: &str,
        sink: &mut Sink,
        pending_ping: &mut Option<(MessageId, Instant)>,
    ) -> Result<bool, ()> {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            tracing::warn!("the hub sent a frame that is not JSON; ignored");
            return Ok(false);
        };
        match HubMessage::deserialize(&value) {
            Ok(HubMessage::Pong(pong)) => {
                let PongBody::Pong(pong) = pong.body;
                let now = Instant::now();
                let sent = match pending_ping.take() {
                    Some((id, at)) if id == pong.ping_id => at,
                    other => {
                        *pending_ping = other;
                        now
                    }
                };
                self.config.clock.record(pong.server_time, sent, now);
                tracing::debug!(offset = %self.config.clock.status(), "pong");
                Ok(true)
            }
            Ok(HubMessage::Command(command)) => {
                tracing::debug!(command_id = %command.id(), kind = command.body().type_name(), "command to the gate");
                // Handed over now; the ack follows through the outbox.
                self.lanes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .dispatch(&*self.handler, *command, &self.outbox, &self.config.clock);
                Ok(false)
            }
            Err(_) => {
                // Never log the parse error or the text: either may hold a secret.
                if value.get("type").and_then(Value::as_str) == Some("pong") {
                    tracing::warn!("the hub sent a malformed pong; ignored");
                    return Ok(false);
                }
                let Some(command_id) = peek_message_id(&value) else {
                    tracing::warn!(
                        "the hub sent a malformed message without a readable id; ignored"
                    );
                    return Ok(false);
                };
                tracing::warn!(%command_id, "malformed command: acked rejected/malformed");
                let printer_id = value
                    .get("printer_id")
                    .and_then(Value::as_str)
                    .and_then(|s| PrinterId::parse(s).ok());
                let ack = Ack {
                    command_id,
                    status: AckStatus::Rejected {
                        reason: RejectReason::Malformed,
                    },
                    detail: Some("the command did not parse".into()),
                };
                self.send_ack(sink, printer_id, ack).await.map(|()| false)
            }
        }
    }

    /// Send an ack at once; if the socket fails, it waits in the outbox for
    /// the next connection (events are at-least-once).
    async fn send_ack(
        &self,
        sink: &mut Sink,
        printer_id: Option<PrinterId>,
        ack: Ack,
    ) -> Result<(), ()> {
        let message = self.message(printer_id, BridgeBody::Ack(ack));
        if send(sink, &message).await.is_err() {
            self.outbox.push(message);
            return Err(());
        }
        Ok(())
    }

    fn message(&self, printer_id: Option<PrinterId>, body: BridgeBody) -> BridgeMessage {
        new_message(&self.config.clock, printer_id, body)
            .expect("the link builds only device-scoped messages and acks")
    }
}

type Sink = SplitSink<HubSocket, Message>;

/// Resolves once the link is told to stop.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

async fn send(sink: &mut Sink, message: &BridgeMessage) -> Result<(), tungstenite::Error> {
    let text = serde_json::to_string(message).expect("a bridge message serializes");
    sink.send(Message::text(text)).await
}

pub(crate) fn new_message(
    clock: &Clock,
    printer_id: Option<PrinterId>,
    body: BridgeBody,
) -> Result<BridgeMessage, EnvelopeError> {
    BridgeMessage::new(
        new_event_id(clock),
        clock.local_timestamp(),
        printer_id,
        body,
    )
}

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A fresh `evt_<ULID>`: 48 bits of milliseconds, 80 random bits.
fn new_event_id(clock: &Clock) -> MessageId {
    static FALLBACK: AtomicU64 = AtomicU64::new(0);
    let ms = clock
        .local_now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
        .min((1u128 << 48) - 1);
    let mut random = [0u8; 16];
    if getrandom::fill(&mut random[6..]).is_err() {
        // Unique within the process even without the OS generator.
        let n = FALLBACK.fetch_add(1, Ordering::Relaxed);
        random[8..].copy_from_slice(&n.to_be_bytes());
    }
    let value = (ms << 80) | (u128::from_be_bytes(random) & ((1u128 << 80) - 1));
    let mut text = String::with_capacity(30);
    text.push_str("evt_");
    for i in 0..26 {
        let shift = 125 - 5 * i;
        text.push(CROCKFORD[((value >> shift) & 31) as usize] as char);
    }
    MessageId::parse(&text).expect("a ULID is a valid message ID")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_ids_are_ulids_and_unique() {
        let clock = Clock::default();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            let id = new_event_id(&clock);
            assert!(id.as_str().starts_with("evt_"), "{id}");
            assert!(seen.insert(id));
        }
    }
}
