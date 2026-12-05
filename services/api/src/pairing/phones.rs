//! Paired phones (safety policy, "Pairing a phone").
//!
//! Each phone has an ID (`pho_…`), a person ID (`usr_…`) given at pairing,
//! a name, when it was paired and when it was last seen, and the SHA-256 of
//! its device credential `rfp.<phone_id>.<64 hex>`. The records are held
//! with DPAPI in the secret store (`phones`), never in the database, and the
//! credential itself is never kept. Removing a phone refuses its credential
//! at once and closes its local-network connections.
//!
//! The remote link (ADR-0055, `remote-link.md`) adds to each record the
//! phone's link key (its Ed25519 public key, given at the claim), its link
//! secret `S` (made here at the claim), whether a person turned its
//! **Remote access** on (and when), and the keyed hashes of the networks it
//! connected from remotely (never an address). Phones paired before the
//! link have none of these (`serde(default)`): their records read as
//! before, with no remote access. Removing a phone, or turning its remote
//! access off, also cuts its remote connections at once ([`Phones::on_cut`]).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};

use refab_remote_link::LinkSecret;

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
    /// The phone's link key (Ed25519 public key), hex; none for a phone
    /// paired without one (it has no remote access).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link_key: Option<String>,
    /// The link secret `S`, hex (held with DPAPI with the rest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link_secret: Option<String>,
    /// A person turned its remote access on.
    #[serde(default)]
    remote: bool,
    /// When they last turned it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_on_at: Option<i64>,
    /// Keyed hashes of the networks it connected from remotely, newest
    /// last (at most [`MAX_NETWORKS`]); never an address.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    networks: Vec<String>,
}

impl Record {
    /// Not seen (nor turned on, nor paired) for [`REMOTE_LAPSE_S`].
    fn lapsed(&self, now: i64) -> bool {
        let last = [Some(self.paired_at), self.last_seen, self.remote_on_at]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(self.paired_at);
        now - last > REMOTE_LAPSE_S
    }

    fn remote_now(&self, now: i64) -> bool {
        self.remote && self.link_key.is_some() && self.link_secret.is_some() && !self.lapsed(now)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Stored {
    v: u32,
    phones: Vec<Record>,
}

/// A phone with remote access now: what the remote link needs of it.
pub struct RemotePhone {
    /// Its ID.
    pub phone_id: String,
    /// Its name (for the tray's notification).
    pub name: String,
    /// Its link key.
    pub link_key: [u8; 32],
    /// Its link secret `S`.
    pub secret: LinkSecret,
}

impl std::fmt::Debug for RemotePhone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemotePhone")
            .field("phone_id", &self.phone_id)
            .finish_non_exhaustive()
    }
}

/// How long a phone may go unseen before its remote access lapses: 30 days.
pub const REMOTE_LAPSE_S: i64 = 30 * 24 * 3600;

/// How many network hashes a phone keeps.
pub const MAX_NETWORKS: usize = 16;

/// Called with a phone's ID when its remote access ends (removed, or
/// turned off).
pub type Cutter = Arc<dyn Fn(&str) + Send + Sync>;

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
    /// It was paired with a link key, so it can be given remote access.
    pub link_key: bool,
    /// Its remote access is on now (turned on, and not lapsed).
    pub remote: bool,
    /// Its remote access was turned on but lapsed: not seen for 30 days.
    pub remote_lapsed: bool,
}

impl PhoneInfo {
    fn of(r: &Record, now: i64) -> Self {
        PhoneInfo {
            phone_id: r.phone_id.clone(),
            user_id: r.user_id.clone(),
            name: r.name.clone(),
            paired_at: from_epoch(r.paired_at),
            last_seen: r.last_seen.map(from_epoch),
            link_key: r.link_key.is_some(),
            remote: r.remote_now(now),
            remote_lapsed: r.remote && r.link_key.is_some() && r.lapsed(now),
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

/// `name`, or `name (2)`, `name (3)`… when another phone has it (compared
/// without case), at most [`MAX_NAME_CHARS`] characters.
pub fn unique_name(taken: &[&str], name: &str) -> String {
    let free = |n: &str| !taken.iter().any(|t| t.to_lowercase() == n.to_lowercase());
    if free(name) {
        return name.to_owned();
    }
    (2..)
        .map(|i| {
            let suffix = format!(" ({i})");
            let room = MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
            let base: String = name.chars().take(room).collect();
            format!("{}{suffix}", base.trim_end())
        })
        .find(|n| free(n))
        .expect("a free name")
}

/// The paired phones.
pub struct Phones {
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
    conns: Arc<Connections>,
    cache: Mutex<Option<Stored>>,
    cutters: StdMutex<Vec<Cutter>>,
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
            cutters: StdMutex::new(Vec::new()),
        }
    }

    /// Call `cut` whenever a phone's remote access ends (the remote link
    /// closes its connections and forgets its keys at once).
    pub fn on_cut(&self, cut: Cutter) {
        self.cutters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(cut);
    }

    fn cut(&self, phone_id: &str) {
        let cutters = self
            .cutters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for cut in cutters {
            cut(phone_id);
        }
    }

    fn now(&self) -> i64 {
        self.clock.now().unix_seconds()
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
        self.add_with_link(name, None)
            .await
            .map(|(info, credential, _)| (info, credential))
    }

    /// [`Phones::add`] with the phone's link key: the phone also gets a new
    /// link secret `S`, returned this once (with the credential). Its
    /// remote access starts off. A name another paired phone has (in any
    /// case) gets ` (2)`, ` (3)`… (W-11: the name is the device model).
    pub async fn add_with_link(
        &self,
        name: &str,
        link_key: Option<[u8; 32]>,
    ) -> Result<(PhoneInfo, Secret, Option<LinkSecret>), SecretError> {
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        let phone_id = ids::new_id("pho");
        let credential = Secret::new(format!(
            "{PHONE_PREFIX}.{phone_id}.{}",
            random_hex(SECRET_BYTES)
        ));
        let secret = link_key.map(|_| {
            let mut s = [0u8; 32];
            getrandom::fill(&mut s).expect("the operating system's random source works");
            let secret = LinkSecret::new(s);
            zeroize::Zeroize::zeroize(&mut s);
            secret
        });
        let taken: Vec<&str> = cache
            .as_ref()
            .map(|s| s.phones.iter().map(|p| p.name.as_str()).collect())
            .unwrap_or_default();
        let name = unique_name(&taken, name);
        let record = Record {
            phone_id,
            user_id: ids::user().to_string(),
            name,
            paired_at: self.now(),
            last_seen: None,
            hash: hex(&sha256(credential.expose().as_bytes())),
            link_key: link_key.map(|k| hex(&k)),
            link_secret: secret.as_ref().map(LinkSecret::to_hex),
            remote: false,
            remote_on_at: None,
            networks: Vec::new(),
        };
        let mut next = cache.clone().unwrap_or_default();
        next.v = 1;
        next.phones.push(record.clone());
        self.save(&next).await?;
        *cache = Some(next);
        Ok((PhoneInfo::of(&record, self.now()), credential, secret))
    }

    /// Turn a phone's remote access on or off (tray only, human only).
    /// Off cuts its remote connections at once, even if writing the change
    /// fails. `Ok(None)` if there is no such phone; turning it on for a
    /// phone without a link key changes nothing (the caller refuses it).
    pub async fn set_remote(
        &self,
        phone_id: &str,
        on: bool,
    ) -> Result<Option<PhoneInfo>, SecretError> {
        let now = self.now();
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        let Some(stored) = cache.as_mut() else {
            return Ok(None);
        };
        let Some(record) = stored.phones.iter_mut().find(|p| p.phone_id == phone_id) else {
            return Ok(None);
        };
        if on && record.link_key.is_none() {
            return Ok(Some(PhoneInfo::of(record, now)));
        }
        record.remote = on;
        if on {
            record.remote_on_at = Some(now);
        }
        let info = PhoneInfo::of(record, now);
        let snapshot = stored.clone();
        if !on {
            self.cut(phone_id);
        }
        self.save(&snapshot).await?;
        Ok(Some(info))
    }

    /// The phones with remote access now, with their link keys and
    /// secrets (for the remote link only; never logged).
    pub async fn remote_phones(&self) -> Result<Vec<RemotePhone>, SecretError> {
        let now = self.now();
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        Ok(cache
            .as_ref()
            .map(|s| {
                s.phones
                    .iter()
                    .filter(|r| r.remote_now(now))
                    .filter_map(|r| {
                        Some(RemotePhone {
                            phone_id: r.phone_id.clone(),
                            name: r.name.clone(),
                            link_key: from_hex::<32>(r.link_key.as_deref()?)?,
                            secret: LinkSecret::from_hex(r.link_secret.as_deref()?)?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Note that `phone_id` connected remotely from the network `network`
    /// (a keyed hash, never an address). Returns (its first remote
    /// connection ever, a network it had not used before).
    pub async fn note_network(
        &self,
        phone_id: &str,
        network: &str,
    ) -> Result<(bool, bool), SecretError> {
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        let Some(stored) = cache.as_mut() else {
            return Ok((false, false));
        };
        let Some(record) = stored.phones.iter_mut().find(|p| p.phone_id == phone_id) else {
            return Ok((false, false));
        };
        let first = record.networks.is_empty();
        let known = record.networks.iter().position(|n| n == network);
        if let Some(i) = known {
            let n = record.networks.remove(i);
            record.networks.push(n);
        } else {
            record.networks.push(network.to_owned());
            while record.networks.len() > MAX_NETWORKS {
                record.networks.remove(0);
            }
        }
        let snapshot = stored.clone();
        self.save(&snapshot).await?;
        Ok((first, known.is_none()))
    }

    /// Every paired phone, oldest first.
    pub async fn list(&self) -> Result<Vec<PhoneInfo>, SecretError> {
        let now = self.now();
        let mut cache = self.cache.lock().await;
        self.load(&mut cache).await?;
        Ok(cache
            .as_ref()
            .map(|s| s.phones.iter().map(|r| PhoneInfo::of(r, now)).collect())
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
        let info = PhoneInfo::of(record, self.now());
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
        self.cut(phone_id);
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
