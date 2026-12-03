//! The Device Hub: the server end of the bridge protocol
//! (`docs/specs/bridge-hub-protocol.md`; ADR-0002, ADR-0003, ADR-0004,
//! ADR-0015, ADR-0016, ADR-0028).
//!
//! The bridge on this PC connects out to the server on 127.0.0.1; the hub
//! never connects anywhere. Its parts:
//! - [`keys`]: the server's approval-token signing key, created at first
//!   start and kept in the secret store; its public key set is what a bridge
//!   pins at pairing ([`TokenKeySource`]). The hub never mints a token.
//! - [`codes`]: bridge pairing codes, issued to the tray through
//!   [`BridgePairingCodes`] (never over the network).
//! - [`auth`]: pairing (`/devices/pair`), the signed challenge
//!   (`/devices/challenge`, `/devices/session`), single-use session tokens,
//!   and removing a bridge (tray-only).
//! - [`routes`]: the HTTP endpoints and the `/hub` WebSocket upgrade, served
//!   only to a loopback peer.
//! - [`session`]: one live session per bridge, bound to the install's fixed
//!   ID and the device; presence (offline after 60 s of silence); `pong`
//!   with `server_time`; event ingest with dedupe; the snapshot replacing the
//!   shadow copy; `config.sync` after the snapshot.
//! - [`dispatch`]: every command stamped with a ULID and an expiry of at most
//!   10 minutes, written once to the live session, never queued and never
//!   re-sent; acks and results matched back; `not_delivered` at expiry.
//! - [`fanout`]: live events for everyone watching (the app's sockets).

pub mod auth;
pub mod codes;
pub mod dispatch;
pub mod fanout;
pub mod keys;
pub mod routes;
pub mod session;
mod shadow;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use refab_protocol::token::TokenKeySet;
use refab_protocol::{AccountId, DeviceId, MessageId};
use tokio::sync::broadcast;

use crate::clock::Clock;
use crate::db::Db;
use crate::install::Install;
use crate::secrets::SecretStore;
use crate::state::AppState;

pub use auth::SessionGrant;
pub use codes::{BridgePairingCodes, CodeError, IssuedCode};
pub use dispatch::{Delivery, DispatchError, Dispatched};
pub use fanout::LiveEvent;
pub use keys::{ApprovalKey, TokenKeySource};
pub use routes::routes;
pub use session::SessionInfo;

/// The hub's timings. [`Timing::default`] is the spec's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// A session with no traffic for this long is closed and its device is
    /// offline (60 s).
    pub silence: Duration,
    /// How long after its expiry a command's asker still hears a late ack
    /// or a result (the database keeps recording them after that).
    pub result_window: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            silence: Duration::from_secs(60),
            result_window: Duration::from_secs(600),
        }
    }
}

/// The Device Hub. Build it with [`Hub::start`]; it is the server's
/// [`CommandRelay`](crate::fleet::relay::CommandRelay).
pub struct Hub {
    me: Weak<Hub>,
    install: Arc<Install>,
    db: Db,
    clock: Arc<dyn Clock>,
    key: Arc<ApprovalKey>,
    codes: codes::PairingCodes,
    auth: Mutex<auth::AuthState>,
    sessions: Mutex<HashMap<DeviceId, session::SessionHandle>>,
    /// What each bridge said it can do in its last `hello` (`usb`,
    /// `network`).
    capabilities: Mutex<HashMap<DeviceId, Vec<String>>>,
    pending: Mutex<HashMap<MessageId, dispatch::Pending>>,
    live: broadcast::Sender<LiveEvent>,
    timing: Timing,
    next_session: AtomicU64,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub")
            .field("install", &self.install.install_id)
            .field("kid", self.key.kid())
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Hub {
    /// The hub for `state`'s install, database, clock and secret store, with
    /// the spec's timings. Loads (or creates) the signing key and closes the
    /// books on commands a previous run left open.
    pub async fn start(state: &AppState) -> Result<Arc<Hub>, String> {
        Hub::with_timing(
            state.install.clone(),
            state.db.clone(),
            state.clock.clone(),
            state.secrets.as_ref(),
            Timing::default(),
        )
        .await
    }

    /// The hub with chosen timings (tests).
    pub async fn with_timing(
        install: Arc<Install>,
        db: Db,
        clock: Arc<dyn Clock>,
        secrets: &dyn SecretStore,
        timing: Timing,
    ) -> Result<Arc<Hub>, String> {
        let key = ApprovalKey::load_or_create(secrets)
            .await
            .map_err(|e| e.to_string())?;
        let hub = Arc::new_cyclic(|me| Hub {
            me: me.clone(),
            install,
            db,
            codes: codes::PairingCodes::new(clock.clone()),
            clock,
            key: Arc::new(key),
            auth: Mutex::new(auth::AuthState::default()),
            sessions: Mutex::new(HashMap::new()),
            capabilities: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            live: broadcast::channel(fanout::CAPACITY).0,
            timing,
            next_session: AtomicU64::new(1),
        });
        // No session survives a restart: every bridge is offline until it
        // connects again.
        sqlx::query("UPDATE devices SET online = 0 WHERE online = 1")
            .execute(hub.db.pool())
            .await
            .map_err(|e| e.to_string())?;
        hub.recover_open_commands()
            .await
            .map_err(|e| e.to_string())?;
        Ok(hub)
    }

    /// The fixed install ID every session and token is bound to (ADR-0028:
    /// the protocol's `account_id`).
    pub fn account_id(&self) -> &AccountId {
        &self.install.install_id
    }

    /// The approval-token signing key (M1-10 mints with it).
    pub fn approval_key(&self) -> Arc<ApprovalKey> {
        self.key.clone()
    }

    /// Live events, for the app's sockets and the job service.
    pub fn subscribe(&self) -> broadcast::Receiver<LiveEvent> {
        self.live.subscribe()
    }

    fn publish(&self, event: LiveEvent) {
        // No subscriber is fine.
        let _ = self.live.send(event);
    }
}

impl TokenKeySource for Hub {
    fn token_keys(&self) -> TokenKeySet {
        self.key.token_keys()
    }
}

impl BridgePairingCodes for Hub {
    fn issue(&self) -> Result<IssuedCode, CodeError> {
        self.codes.issue()
    }
}
