//! Paired phones (safety policy, "Pairing a phone").
//!
//! Each phone has an ID (`pho_…`), a person ID (`usr_…`) given at pairing,
//! a name, when it was paired and when it was last seen, and the SHA-256 of
//! its device credential `rfp.<phone_id>.<64 hex>`. The records are held
//! with DPAPI in the secret store (`phones`), never in the database, and the
//! credential itself is never kept. Removing a phone refuses its credential
//! at once and closes its local-network connections.

use std::net::SocketAddr;
use std::sync::Arc;

use refab_protocol::{Secret, Timestamp};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::auth::{Kind, PHONE_PREFIX, SECRET_BYTES, ct_eq, from_hex, hex, random_hex, sha256};
use crate::clock::Clock;
use crate::db::from_epoch;
use crate::ids;
use crate::listen::conns::Connections;
use crate::principal::{AuthError, Identity};
use crate::secrets::{SecretError, SecretName, SecretStore};

/// The secret holding the phone records.
pub const SECRET: &str = "phones";

/// How often "last seen" is written back, at most (seconds).
const LAST_SEEN_EVERY_S: i64 = 60;

/// The longest phone name, in characters.
pub const MAX_NAME_CHARS: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    phone_id: String,
    user_id: String,
    name: String,
    paired_at: i64,
    last_seen: Option<i64>,
    /// SHA-256 of the device credential, hex.
    hash: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Stored {
    v: u32,
    phones: Vec<Record>,
}

/// A paired phone, as the tray lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhoneInfo {
    /// The phone's ID.
    pub phone_id: String,
    /// The person ID it acts as (approvals, `by_user`).
    pub user_id: String,
    /// Its name.
    pub name: String,
    /// When it was paired.
    pub paired_at: Timestamp,
    /// When it last made a request (to the minute), if ever.
    pub last_seen: Option<Timestamp>,
}

impl From<&Record> for PhoneInfo {
    fn from(r: &Record) -> Self {
        PhoneInfo {
            phone_id: r.phone_id.clone(),
            user_id: r.user_id.clone(),
            name: r.name.clone(),
            paired_at: from_epoch(r.paired_at),
            last_seen: r.last_seen.map(from_epoch),
        }
    }
}

/// A phone name: trimmed, 1 to 64 characters, no control characters.
pub fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    let count = name.chars().count();
    ((1..=MAX_NAME_CHARS).contains(&count) && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

/// The paired phones.
pub struct Phones {
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
    conns: Arc<Connections>,
    cache: Mutex<Option<Stored>>,
}

fn secret_name() -> SecretName {
    SecretName::new(SECRET).expect("a valid name")
}

impl Phones {
    /// The phones kept in `secrets`.
    pub fn new(
        secrets: Arc<dyn SecretStore>,
        clock: Arc<dyn Clock>,
        conns: Arc<Connections>,
    ) -> Self {
        Phones {
            secrets,
            clock,
            conns,
            cache: Mutex::new(None),
        }
    }

    /// The open local-network connections.
    pub fn connections(&self) -> &Arc<Connections> {
        &self.conns
    }

    async fn load(&self, cache: &mut Option<Stored>) -> Result<(), SecretError> {
        if cache.is_none() {
            let stored = match self.secrets.get(&secret_name()).await? {
                Some(s) => serde_json::from_str(s.expose())
                    .map_err(|_| SecretError("the paired phones are not readable".into()))?,
                None => Stored {
                    v: 1,
                    phones: Vec::new(),
                },
            };
            *cache = Some(stored);
        }
        Ok(())
    }

    async fn save(&self, stored: &Stored) -> Result<(), SecretError> {
        let text = serde_json::to_string(stored).map_err(|e| SecretError(e.to_string()))?;
        self.secrets.put(&secret_name(), &Secret::new(text)).await
    }

    /// Pair a new phone named `name` (already cleaned). Returns it and its
    /// device credential, which is never shown again.
    pub async fn add(&self, name: &str) -> Result<(PhoneInfo, Secret), SecretError> {
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        let phone_id = ids::new_id("pho");
        let credential = Secret::new(format!(
            "{PHONE_PREFIX}.{phone_id}.{}",
            random_hex(SECRET_BYTES)
        ));
        let record = Record {
            phone_id,
            user_id: ids::user().to_string(),
            name: name.to_owned(),
            paired_at: self.clock.now().unix_seconds(),
            last_seen: None,
            hash: hex(&sha256(credential.expose().as_bytes())),
        };
        let mut next = cache.clone().unwrap_or_default();
        next.v = 1;
        next.phones.push(record.clone());
        self.save(&next).await?;
        *cache = Some(next);
        Ok((PhoneInfo::from(&record), credential))
    }

    /// Every paired phone, oldest first.
    pub async fn list(&self) -> Result<Vec<PhoneInfo>, SecretError> {
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        Ok(cache
            .as_ref()
            .map(|s| s.phones.iter().map(PhoneInfo::from).collect())
            .unwrap_or_default())
    }

    /// Rename a phone; `None` if there is no such phone.
    pub async fn rename(
        &self,
        phone_id: &str,
        name: &str,
    ) -> Result<Option<PhoneInfo>, SecretError> {
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        let mut next = cache.clone().unwrap_or_default();
        let Some(record) = next.phones.iter_mut().find(|p| p.phone_id == phone_id) else {
            return Ok(None);
        };
        record.name = name.to_owned();
        let info = PhoneInfo::from(&*record);
        self.save(&next).await?;
        *cache = Some(next);
        Ok(Some(info))
    }

    /// Remove a phone: its credential is refused from now on and its
    /// connections are closed, even if writing the change fails (the error
    /// is still returned). `Ok(false)` if there is no such phone.
    pub async fn remove(&self, phone_id: &str) -> Result<bool, SecretError> {
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        let Some(stored) = cache.as_mut() else {
            return Ok(false);
        };
        let before = stored.phones.len();
        stored.phones.retain(|p| p.phone_id != phone_id);
        if stored.phones.len() == before {
            return Ok(false);
        }
        let closed = self.conns.close_phone(phone_id);
        tracing::info!(phone_id, closed, "phone removed");
        let snapshot = stored.clone();
        self.save(&snapshot).await?;
        Ok(true)
    }

    /// Check a phone's device credential. Notes the phone on its connection
    /// (so removal can close it) and updates "last seen".
    pub async fn verify(
        &self,
        bearer: &str,
        peer: Option<SocketAddr>,
    ) -> Result<Identity, AuthError> {
        let invalid = AuthError::Invalid("unknown credential");
        let parsed = crate::auth::parse(bearer)
            .filter(|p| p.kind == Kind::Phone)
            .ok_or(invalid.clone())?;
        let presented = sha256(bearer.as_bytes());
        let mut cache = self.cache.lock().await;
        self.load(&mut cache)
            .await
            .map_err(|_| AuthError::Unavailable)?;
        let stored = cache.as_mut().ok_or(AuthError::Unavailable)?;
        let record = stored
            .phones
            .iter_mut()
            .find(|p| p.phone_id == parsed.id)
            .ok_or(invalid.clone())?;
        let hash = from_hex::<32>(&record.hash).ok_or(invalid.clone())?;
        if !ct_eq(&hash, &presented) {
            return Err(invalid);
        }
        let phone_id = record.phone_id.clone();
        if let Some(peer) = peer {
            self.conns.tag(peer, &phone_id);
        }
        let now = self.clock.now().unix_seconds();
        if record
            .last_seen
            .is_none_or(|seen| now - seen >= LAST_SEEN_EVERY_S)
        {
            record.last_seen = Some(now - now.rem_euclid(LAST_SEEN_EVERY_S));
            let snapshot = stored.clone();
            if let Err(e) = self.save(&snapshot).await {
                tracing::warn!(error = %e, "could not record when a phone was last seen");
            }
        }
        Ok(Identity::Phone { phone_id })
    }
}
