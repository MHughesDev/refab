//! Pairing the bridge with the server the tray started, without typing
//! (`bridge-hub-protocol.md`, "Authentication and pairing", steps 1–2).
//!
//! The tray asks the server for a bridge pairing code over the supervision
//! channel and hands it, with the approval-token key set it read in `ready`,
//! to the link. The link pairs over 127.0.0.1 and pins the key set the
//! server returns only if it equals the one the tray read; otherwise it
//! stores nothing. Nobody sees or types the code, and it is never logged.

use std::fmt;

use refab_bridge_core::link::cloud::{ApiBase, ClientError};
use refab_bridge_core::link::{Cloud, DeviceIdentity, DeviceKeyStore, PairError};
use refab_bridge_core::protocol::TokenKeySet;
use refab_bridge_core::protocol::pairing::MAX_DEVICE_NAME_CHARS;

use crate::supervisor::{CodeError, ServerSession, Supervisor};

/// Why the bridge could not pair.
#[derive(Debug)]
pub enum BridgePairError {
    /// No pairing code from the server (not running, or `unavailable` until
    /// the Device Hub is in).
    Code(CodeError),
    /// The link refused or failed (a key set the tray did not read is
    /// [`PairError::KeysDiffer`]).
    Pair(PairError),
    /// The client could not be built.
    Client(String),
}

impl fmt::Display for BridgePairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgePairError::Code(e) => write!(f, "{e}"),
            BridgePairError::Pair(e) => write!(f, "{e}"),
            BridgePairError::Client(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BridgePairError {}

impl From<ClientError> for BridgePairError {
    fn from(e: ClientError) -> Self {
        BridgePairError::Client(e.to_string())
    }
}

/// The name the server shows for this PC: the computer's name, at most 64
/// characters.
pub fn pc_name() -> Option<String> {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .map(|n| {
            n.trim()
                .chars()
                .take(MAX_DEVICE_NAME_CHARS)
                .collect::<String>()
        })
        .find(|n| !n.is_empty())
}

/// Whether two key sets hold the same keys, in any order.
pub fn same_keys(a: &TokenKeySet, b: &TokenKeySet) -> bool {
    let sorted = |set: &TokenKeySet| {
        let mut keys = set.keys.clone();
        keys.sort_by(|x, y| x.kid.as_str().cmp(y.kid.as_str()));
        keys
    };
    sorted(a) == sorted(b)
}

/// Pair the bridge with the server of `session`: a code over the channel,
/// then `/devices/pair` on its loopback listener, pinning only the key set
/// the tray read in `ready`. The identity goes to `store`.
pub async fn pair_bridge(
    supervisor: &Supervisor,
    session: &ServerSession,
    store: &dyn DeviceKeyStore,
    name: Option<String>,
) -> Result<DeviceIdentity, BridgePairError> {
    let (code, _expires_at) = supervisor
        .bridge_pairing_code()
        .await
        .map_err(BridgePairError::Code)?;
    // The channel checked that this is a loopback address; ApiBase refuses
    // plain http to anything else.
    let api = ApiBase::parse(&format!("http://{}", session.ready.loopback))
        .map_err(|e| BridgePairError::Client(e.to_string()))?;
    let cloud = Cloud::new(api)?;
    let identity = cloud
        .pair(code, name, &session.ready.token_keys, store)
        .await
        .map_err(BridgePairError::Pair)?;
    tracing::info!(device_id = %identity.device_id, "the bridge is paired with the local server");
    Ok(identity)
}
