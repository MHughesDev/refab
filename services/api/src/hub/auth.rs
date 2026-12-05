//! Pairing and device authentication (spec "Authentication and pairing",
//! "Requests").
//!
//! - **Pair**: a pairing code the tray handed the bridge, and the bridge's
//!   new Ed25519 public key, become a device (`dev_…`) bound to this
//!   install; the answer carries the approval-token key set to pin. No
//!   shared secret is ever issued.
//! - **Challenge**: 32 random bytes, single use, valid 60 s, bound to the
//!   device that asked.
//! - **Session**: the device's strict Ed25519 signature over the challenge
//!   buys a single-use session token, valid 60 s, for one `/hub` upgrade.
//! - **Remove**: only a person at the tray removes a bridge's pairing; its
//!   session is closed and its credential stops working at once.
//!
//! Challenges and session tokens live only in memory; tokens only as their
//! SHA-256. None of them, and no pairing code, is ever logged.

use std::collections::HashMap;

use refab_protocol::pairing::{
    AuthErrorCode, Challenge, ChallengeRequest, ChallengeResponse, DevicePublicKey, PairRequest,
    PairResponse, SessionRequest, SessionResponse,
};
use refab_protocol::{AccountId, DeviceId, Secret, Timestamp};
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::codes::CodeError;
use super::keys::TokenKeySource;
use super::{Hub, lock};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::fleet;
use crate::principal::{Person, PersonVia};

/// How long a challenge is valid, in seconds.
pub const CHALLENGE_LIFETIME_SECS: i64 = 60;
/// How long a session token is valid, in seconds.
pub const SESSION_TOKEN_LIFETIME_SECS: i64 = 60;
/// Outstanding challenges per device; asking for more drops the oldest.
pub const MAX_CHALLENGES_PER_DEVICE: usize = 4;
/// Outstanding session tokens per device; issuing more drops the oldest.
pub const MAX_TOKENS_PER_DEVICE: usize = 4;
/// The name a bridge gets when it pairs without one.
pub const DEFAULT_DEVICE_NAME: &str = "Bridge";

type TokenHash = [u8; 32];

fn token_hash(token: &str) -> TokenHash {
    Sha256::digest(token.as_bytes()).into()
}

/// Challenges and session tokens, in memory.
#[derive(Default)]
pub(crate) struct AuthState {
    challenges: HashMap<Challenge, (DeviceId, Timestamp)>,
    tokens: HashMap<TokenHash, (DeviceId, Timestamp)>,
}

/// Keep at most `max` entries for `device` (after inserting one more).
fn bound<K: Copy + Eq + std::hash::Hash>(
    map: &mut HashMap<K, (DeviceId, Timestamp)>,
    device: &DeviceId,
    max: usize,
) {
    loop {
        let mine: Vec<(K, Timestamp)> = map
            .iter()
            .filter(|(_, (d, _))| d == device)
            .map(|(k, (_, t))| (*k, *t))
            .collect();
        if mine.len() < max {
            return;
        }
        if let Some((oldest, _)) = mine.iter().min_by_key(|(_, t)| *t) {
            map.remove(oldest);
        }
    }
}

impl AuthState {
    fn prune(&mut self, now: Timestamp) {
        self.challenges.retain(|_, (_, expires)| now < *expires);
        self.tokens.retain(|_, (_, expires)| now < *expires);
    }

    fn forget(&mut self, device: &DeviceId) {
        self.challenges.retain(|_, (d, _)| d != device);
        self.tokens.retain(|_, (d, _)| d != device);
    }
}

/// Why a pairing or auth request was refused.
#[derive(Debug)]
pub enum Refusal {
    /// A protocol error code (`{error}` in a `4xx`).
    Code(AuthErrorCode),
    /// The server failed (`500`); the bridge retries.
    Internal(ServiceError),
}

impl From<AuthErrorCode> for Refusal {
    fn from(code: AuthErrorCode) -> Self {
        Refusal::Code(code)
    }
}

impl From<ServiceError> for Refusal {
    fn from(e: ServiceError) -> Self {
        Refusal::Internal(e)
    }
}

impl From<sqlx::Error> for Refusal {
    fn from(e: sqlx::Error) -> Self {
        Refusal::Internal(ServiceError::Sql(e))
    }
}

/// What a session token proved: the connection it opens belongs to this
/// install and this device. Only the hub makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionGrant {
    pub(crate) account_id: AccountId,
    pub(crate) device_id: DeviceId,
}

impl SessionGrant {
    /// The install (the protocol's `account_id`).
    pub fn account_id(&self) -> &AccountId {
        &self.account_id
    }

    /// The device.
    pub fn device_id(&self) -> &DeviceId {
        &self.device_id
    }
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, Refusal> {
    let mut bytes = Zeroizing::new([0u8; N]);
    getrandom::fill(bytes.as_mut())
        .map_err(|_| Refusal::Internal(ServiceError::internal("the OS random generator failed")))?;
    Ok(bytes)
}

impl Hub {
    /// The paired, not removed device's public key; `revoked` otherwise.
    async fn active_key(&self, device: &DeviceId) -> Result<DevicePublicKey, Refusal> {
        let mut tx = self.db.read().await?;
        let row: Option<(Option<String>,)> = sqlx::query_as(
            "SELECT public_key FROM devices WHERE device_id = ? AND revoked_at IS NULL",
        )
        .bind(device.as_str())
        .fetch_optional(&mut *tx)
        .await?;
        tx.rollback().await?;
        row.and_then(|(k,)| k)
            .and_then(|k| DevicePublicKey::parse(&k).ok())
            .ok_or(Refusal::Code(AuthErrorCode::Revoked))
    }

    /// `POST /devices/pair`.
    pub async fn pair(&self, req: PairRequest) -> Result<PairResponse, Refusal> {
        // A bad key is refused before the code is used up.
        if req.public_key.check().is_err() {
            return Err(AuthErrorCode::Malformed.into());
        }
        self.codes.redeem(&req.code).map_err(|e| match e {
            CodeError::RateLimited => AuthErrorCode::RateLimited,
            CodeError::Invalid | CodeError::Random => AuthErrorCode::InvalidCode,
        })?;
        let name = req.name.as_deref().unwrap_or(DEFAULT_DEVICE_NAME);
        let mut tx = self.db.write().await?;
        let device = fleet::create_device(&mut tx, name, Some(&req.public_key.to_string())).await?;
        tx.commit().await?;
        tracing::info!(device_id = %device, "bridge paired");
        Ok(PairResponse {
            device_id: device,
            token_keys: self.key.token_keys(),
        })
    }

    /// `POST /devices/challenge`.
    pub async fn challenge(&self, req: ChallengeRequest) -> Result<ChallengeResponse, Refusal> {
        self.active_key(&req.device_id).await?;
        let challenge = Challenge::from_bytes(*random::<32>()?);
        let now = self.clock.now();
        let expires = now
            .checked_add_seconds(CHALLENGE_LIFETIME_SECS)
            .unwrap_or(Timestamp::MAX);
        let mut auth = lock(&self.auth);
        auth.prune(now);
        bound(
            &mut auth.challenges,
            &req.device_id,
            MAX_CHALLENGES_PER_DEVICE,
        );
        auth.challenges
            .insert(challenge, (req.device_id.clone(), expires));
        Ok(ChallengeResponse { challenge })
    }

    /// `POST /devices/session`.
    pub async fn session_token(&self, req: SessionRequest) -> Result<SessionResponse, Refusal> {
        let key = self.active_key(&req.device_id).await?;
        let now = self.clock.now();
        {
            let mut auth = lock(&self.auth);
            auth.prune(now);
            // Single use; a request naming another device does not use it up.
            match auth.challenges.get(&req.challenge) {
                Some((device, _)) if *device == req.device_id => {
                    auth.challenges.remove(&req.challenge);
                }
                _ => return Err(AuthErrorCode::ChallengeInvalid.into()),
            }
        }
        key.verify_auth(&req.device_id, &req.challenge, &req.signature)
            .map_err(|_| AuthErrorCode::BadSignature)?;
        let bytes = random::<32>()?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let expires = now
            .checked_add_seconds(SESSION_TOKEN_LIFETIME_SECS)
            .unwrap_or(Timestamp::MAX);
        {
            let mut auth = lock(&self.auth);
            bound(&mut auth.tokens, &req.device_id, MAX_TOKENS_PER_DEVICE);
            auth.tokens
                .insert(token_hash(&token), (req.device_id.clone(), expires));
        }
        Ok(SessionResponse {
            session_token: Secret::new(token),
        })
    }

    /// Use up a session token for a `/hub` upgrade. `None` for a missing,
    /// used or expired token, or a device removed since.
    pub async fn accept_session_token(&self, token: &str) -> Option<SessionGrant> {
        let now = self.clock.now();
        let device = {
            let mut auth = lock(&self.auth);
            auth.prune(now);
            auth.tokens.remove(&token_hash(token)).map(|(d, _)| d)?
        };
        self.active_key(&device).await.ok()?;
        Some(SessionGrant {
            account_id: self.install.install_id.clone(),
            device_id: device,
        })
    }

    /// Remove a bridge's pairing: tray-only (a person at the PC). The device
    /// is revoked, its live session closed, its outstanding challenges and
    /// session tokens voided; it must pair again.
    pub async fn remove_device(
        &self,
        person: &Person,
        device: &DeviceId,
    ) -> Result<(), ServiceError> {
        if *person.via() != PersonVia::Tray {
            return Err(ServiceError::Forbidden {
                code: "tray_only",
                message: "removing a bridge is done in the tray on the PC".into(),
            });
        }
        let mut tx = self.db.write().await?;
        let removed = sqlx::query(
            "UPDATE devices SET revoked_at = ?, online = 0, last_seen_at = coalesce(last_seen_at, ?)
             WHERE device_id = ? AND revoked_at IS NULL",
        )
        .bind(self.clock.now().unix_seconds())
        .bind(self.clock.now().unix_seconds())
        .bind(device.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if removed == 0 {
            tx.rollback().await?;
            return Err(ServiceError::NotFound("bridge"));
        }
        activity::record(
            &mut tx,
            Entry::new(ActorRef::from(person), "bridge.removed", Outcome::Ok)
                .subject(device.as_str())
                .detail(json!({"was_online": self.is_online(device)})),
        )
        .await?;
        tx.commit().await?;
        lock(&self.auth).forget(device);
        if self.is_online(device) {
            self.close_session(device);
            self.publish(super::LiveEvent::Presence {
                device_id: device.clone(),
                online: false,
            });
        }
        tracing::info!(device_id = %device, "bridge pairing removed");
        Ok(())
    }
}
