//! The command dispatcher (spec "Delivery rules", "Command lifetime";
//! ADR-0003, ADR-0016).
//!
//! - **Stamp**: each command gets a fresh `cmd_<ULID>`, `ts` from the
//!   server's clock and `expires_at` = `ts` + its lifetime: 60 s unless the
//!   caller asks otherwise, clamped to 1–600 s.
//! - **Send once**: it is recorded (without its body) and written to the
//!   device's live session, once. With no live session the caller is told at
//!   once and nothing is kept for later. Nothing ever sends a recorded
//!   command again, after a reconnect or otherwise.
//! - **Ack**: `ack` and `result` are matched to the command by ID and
//!   device, from whichever session of the device carries them. A
//!   `duplicate`, `expired` or `rejected` ack means the command did not run.
//! - **Expire**: no ack by `expires_at` makes it `not_delivered`, reported
//!   once to the caller; a late ack is still recorded and reported.
//!
//! The caller is responsible for the policy check (layer 1) before asking
//! for a physical command; the bridge's gate checks again (layer 2).

use std::time::Duration;

use async_trait::async_trait;
use refab_protocol::{
    Ack, AckStatus, Command, CommandBody, CommandResult, DEFAULT_COMMAND_LIFETIME, DeviceId,
    MAX_COMMAND_LIFETIME, MessageId, Outcome, PrinterId, Timestamp,
};
use tokio::sync::mpsc;

use super::{Hub, lock};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::fleet::relay::{CommandRelay, RelayError};
use crate::ids;

/// What became of a dispatched command, as its caller hears it.
#[derive(Clone, Debug, PartialEq)]
pub enum Delivery {
    /// The bridge's ack. `late` when it came after the command was already
    /// reported `not_delivered`.
    Ack {
        /// The bridge's verdict.
        status: AckStatus,
        /// The bridge's detail, if any (never a secret).
        detail: Option<String>,
        /// Arrived after `NotDelivered`.
        late: bool,
    },
    /// How an accepted command ended.
    Result(Outcome),
    /// No ack by `expires_at`. Nothing is sent again; the user or the agent
    /// decides what next.
    NotDelivered,
}

impl Delivery {
    /// The command did not run: not delivered, or acked `expired`,
    /// `duplicate` (ADR-0016: "not run", never re-sent) or `rejected`.
    pub fn not_run(&self) -> bool {
        match self {
            Delivery::NotDelivered => true,
            Delivery::Ack { status, .. } => !matches!(status, AckStatus::Accepted),
            Delivery::Result(_) => false,
        }
    }
}

/// A command written to a bridge's session.
#[derive(Debug)]
pub struct Dispatched {
    /// Its ID (`cmd_…`).
    pub command_id: MessageId,
    /// When it was stamped.
    pub ts: Timestamp,
    /// When it expires.
    pub expires_at: Timestamp,
    /// Its ack, result or `NotDelivered`, as they happen (until a while after
    /// expiry; the database keeps them for good).
    pub deliveries: mpsc::UnboundedReceiver<Delivery>,
}

/// Why a command was not sent. Nothing was kept for later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchError {
    /// The device has no live session.
    NotConnected,
    /// The command breaks the envelope rules (e.g. its scope).
    Invalid(String),
    /// The server failed.
    Failed(String),
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DispatchError::NotConnected => f.write_str("the bridge is not connected"),
            DispatchError::Invalid(why) => write!(f, "invalid command: {why}"),
            DispatchError::Failed(why) => write!(f, "cannot send the command: {why}"),
        }
    }
}

impl std::error::Error for DispatchError {}

impl From<ServiceError> for DispatchError {
    fn from(e: ServiceError) -> Self {
        DispatchError::Failed(e.to_string())
    }
}

impl From<sqlx::Error> for DispatchError {
    fn from(e: sqlx::Error) -> Self {
        DispatchError::Failed(e.to_string())
    }
}

/// A command waiting for its ack or result, in memory.
pub(crate) struct Pending {
    device: DeviceId,
    acked: bool,
    not_delivered: bool,
    tx: mpsc::UnboundedSender<Delivery>,
}

/// An ack or result to hand to the caller, once its transaction committed.
pub(crate) struct AckEffect {
    command_id: MessageId,
    device: DeviceId,
    kind: AckKind,
}

enum AckKind {
    Ack(AckStatus, Option<String>),
    Result(Outcome),
}

/// The lifetime in whole seconds: `requested` (default 60 s) clamped to
/// 1–600 s (ADR-0016).
pub fn lifetime_secs(requested: Option<Duration>) -> i64 {
    let max = MAX_COMMAND_LIFETIME.as_secs() as i64;
    let secs = requested
        .unwrap_or(DEFAULT_COMMAND_LIFETIME)
        .as_secs()
        .min(max as u64) as i64;
    secs.clamp(1, max)
}

fn status_text(status: &AckStatus) -> (&'static str, Option<String>) {
    match status {
        AckStatus::Accepted => ("accepted", None),
        AckStatus::Expired => ("expired", None),
        AckStatus::Duplicate => ("duplicate", None),
        AckStatus::Rejected { reason } => (
            "rejected",
            serde_json::to_value(reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned)),
        ),
    }
}

impl Hub {
    /// Stamp `body` and write it once to `device`'s live session. `lifetime`
    /// defaults to 60 s and is clamped to 1–600 s.
    pub async fn dispatch(
        &self,
        device: &DeviceId,
        printer: Option<&PrinterId>,
        body: CommandBody,
        lifetime: Option<Duration>,
    ) -> Result<Dispatched, DispatchError> {
        if !self.is_online(device) {
            return Err(DispatchError::NotConnected);
        }
        // A network printer held for an identity check gets no start,
        // resume, heat, move or raw G-code, whoever asks (printers-api
        // spec, "A changed address"); a backstop behind the services' own
        // refusals.
        if let Some(p) = printer
            && crate::fleet::network::held_back(&body)
        {
            let mut tx = self.db.read().await?;
            let held = crate::fleet::network::identity_check(&mut tx, p).await?;
            tx.rollback().await?;
            if held {
                return Err(DispatchError::Invalid(
                    "identity_check: confirm in the app that it is still the same printer".into(),
                ));
            }
        }
        let secs = lifetime_secs(lifetime);
        let ts = self.clock.now();
        let expires_at = ts
            .checked_add_seconds(secs)
            .ok_or_else(|| DispatchError::Invalid("expiry out of range".into()))?;
        let command_id =
            MessageId::parse(&ids::new_id("cmd")).expect("a fresh ULID is a valid message ID");
        let command = Command::new(command_id.clone(), ts, expires_at, printer.cloned(), body)
            .map_err(|e| DispatchError::Invalid(e.to_string()))?;
        let kind = command.body().type_name();
        // The text may hold a secret (an access code, a signed URL): it goes
        // to the socket and nowhere else.
        let text = serde_json::to_string(&command)
            .map_err(|_| DispatchError::Failed("the command does not serialize".into()))?;
        drop(command);

        // Recorded before it is written, so an ack that comes at once finds it.
        let mut tx = self.db.write().await?;
        sqlx::query(
            "INSERT INTO hub_commands (command_id, device_id, printer_id, type, ts, expires_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(command_id.as_str())
        .bind(device.as_str())
        .bind(printer.map(PrinterId::as_str))
        .bind(kind)
        .bind(ts.unix_seconds())
        .bind(expires_at.unix_seconds())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        let (sender, deliveries) = mpsc::unbounded_channel();
        lock(&self.pending).insert(
            command_id.clone(),
            Pending {
                device: device.clone(),
                acked: false,
                not_delivered: false,
                tx: sender,
            },
        );
        if !self.write_to_session(device, text) {
            lock(&self.pending).remove(&command_id);
            let mut tx = self.db.write().await?;
            sqlx::query("DELETE FROM hub_commands WHERE command_id = ?")
                .bind(command_id.as_str())
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Err(DispatchError::NotConnected);
        }
        tracing::debug!(device_id = %device, command_id = %command_id, kind, lifetime_s = secs, "command sent");
        self.spawn_expiry(command_id.clone(), Duration::from_secs(secs as u64), true);
        Ok(Dispatched {
            command_id,
            ts,
            expires_at,
            deliveries,
        })
    }

    /// At expiry: `not_delivered` unless acked; later, forget the caller.
    fn spawn_expiry(&self, command_id: MessageId, after: Duration, has_caller: bool) {
        let me = self.me.clone();
        let window = self.timing.result_window;
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let Some(hub) = me.upgrade() else { return };
            hub.expire(&command_id).await;
            drop(hub);
            if has_caller {
                tokio::time::sleep(window).await;
                if let Some(hub) = me.upgrade() {
                    lock(&hub.pending).remove(&command_id);
                }
            }
        });
    }

    async fn expire(&self, command_id: &MessageId) {
        let caller = {
            let mut pending = lock(&self.pending);
            match pending.get_mut(command_id) {
                // Acked in time: nothing to record.
                Some(p) if p.acked => return,
                Some(p) => {
                    p.not_delivered = true;
                    Some(p.tx.clone())
                }
                // A command a previous run left open: only the record.
                None => None,
            }
        };
        // The caller hears first; the record follows (a late ack never
        // overwrites an ack, nor this an ack: `status = 'sent'`).
        if let Some(caller) = caller {
            let _ = caller.send(Delivery::NotDelivered);
        }
        let result = async {
            let mut tx = self.db.write().await?;
            let n = sqlx::query(
                "UPDATE hub_commands SET status = 'not_delivered', not_delivered_at = ?
                 WHERE command_id = ? AND status = 'sent'",
            )
            .bind(self.clock.now().unix_seconds())
            .bind(command_id.as_str())
            .execute(&mut *tx)
            .await?
            .rows_affected();
            tx.commit().await?;
            Ok::<u64, sqlx::Error>(n)
        }
        .await;
        match result {
            Ok(1) => tracing::info!(command_id = %command_id, "no ack by expiry: not delivered"),
            Ok(_) => {}
            Err(e) => {
                tracing::error!(command_id = %command_id, error = %e, "cannot record not_delivered")
            }
        }
    }

    /// Commands a previous run left `sent`: `not_delivered` at their expiry.
    pub(crate) async fn recover_open_commands(&self) -> Result<(), sqlx::Error> {
        let mut tx = self.db.read().await?;
        let open: Vec<(String, i64)> =
            sqlx::query_as("SELECT command_id, expires_at FROM hub_commands WHERE status = 'sent'")
                .fetch_all(&mut *tx)
                .await?;
        tx.rollback().await?;
        let now = self.clock.now().unix_seconds();
        for (id, expires_at) in open {
            let Ok(id) = MessageId::parse(&id) else {
                continue;
            };
            let wait = Duration::from_secs(expires_at.saturating_sub(now).max(0) as u64);
            self.spawn_expiry(id, wait, false);
        }
        Ok(())
    }

    /// Record an ack in the ingest transaction. `Some` when it is the
    /// command's first ack from its own device.
    pub(crate) async fn record_ack(
        &self,
        tx: &mut Tx,
        device: &DeviceId,
        ack: &Ack,
    ) -> Result<Option<AckEffect>, ServiceError> {
        let (status, reason) = status_text(&ack.status);
        let n = sqlx::query(
            "UPDATE hub_commands SET status = ?, reason = ?, acked_at = ?
             WHERE command_id = ? AND device_id = ? AND status IN ('sent', 'not_delivered')",
        )
        .bind(status)
        .bind(reason.as_deref())
        .bind(self.clock.now().unix_seconds())
        .bind(ack.command_id.as_str())
        .bind(device.as_str())
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if n == 0 {
            tracing::debug!(device_id = %device, command_id = %ack.command_id, "ack for no open command of this bridge; ignored");
            return Ok(None);
        }
        tracing::debug!(device_id = %device, command_id = %ack.command_id, status, reason = reason.as_deref().unwrap_or(""), "ack");
        Ok(Some(AckEffect {
            command_id: ack.command_id.clone(),
            device: device.clone(),
            kind: AckKind::Ack(ack.status, ack.detail.clone()),
        }))
    }

    /// Record a result in the ingest transaction. `Some` for the command's
    /// first result from its own device.
    pub(crate) async fn record_result(
        &self,
        tx: &mut Tx,
        device: &DeviceId,
        result: &CommandResult,
    ) -> Result<Option<AckEffect>, ServiceError> {
        let (outcome, code) = match &result.outcome {
            Outcome::Ok => ("ok", None),
            Outcome::Error { code, .. } => ("error", Some(code.as_str())),
        };
        let n = sqlx::query(
            "UPDATE hub_commands SET result = ?, result_code = ?, finished_at = ?
             WHERE command_id = ? AND device_id = ? AND result IS NULL",
        )
        .bind(outcome)
        .bind(code)
        .bind(self.clock.now().unix_seconds())
        .bind(result.command_id.as_str())
        .bind(device.as_str())
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if n == 0 {
            return Ok(None);
        }
        Ok(Some(AckEffect {
            command_id: result.command_id.clone(),
            device: device.clone(),
            kind: AckKind::Result(result.outcome.clone()),
        }))
    }

    /// Hand a committed ack or result to the command's caller.
    pub(crate) fn deliver(&self, effect: AckEffect) {
        let mut pending = lock(&self.pending);
        let Some(p) = pending.get_mut(&effect.command_id) else {
            return;
        };
        if p.device != effect.device {
            return;
        }
        let delivery = match effect.kind {
            AckKind::Ack(status, detail) => {
                if p.acked {
                    return;
                }
                p.acked = true;
                Delivery::Ack {
                    status,
                    detail,
                    late: p.not_delivered,
                }
            }
            AckKind::Result(outcome) => Delivery::Result(outcome),
        };
        let _ = p.tx.send(delivery);
    }
}

#[async_trait]
impl CommandRelay for Hub {
    async fn send(
        &self,
        device: &DeviceId,
        printer: Option<&PrinterId>,
        body: CommandBody,
    ) -> Result<(), RelayError> {
        self.send_with_lifetime(device, printer, body, None).await
    }

    async fn send_with_lifetime(
        &self,
        device: &DeviceId,
        printer: Option<&PrinterId>,
        body: CommandBody,
        lifetime: Option<Duration>,
    ) -> Result<(), RelayError> {
        self.dispatch(device, printer, body, lifetime)
            .await
            .map(|_| ())
            .map_err(|e| match e {
                DispatchError::NotConnected => RelayError::NotConnected,
                other => RelayError::Failed(other.to_string()),
            })
    }
}
