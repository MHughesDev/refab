//! Phone pairing (safety policy, "Pairing a phone"; ADR-0028).
//!
//! The tray asks for a QR code ([`Pairing::qr`]):
//! `refab://pair?v=1&a=<host:port>&c=<code>&f=<fingerprint>`, holding the
//! local-network listener's address, a one-time code and the SHA-256 of the
//! server's certificate. The code is 16 random bytes as 32 lower-case hex
//! characters, valid 10 minutes, single use; a new QR code cancels any
//! unused one, and only the code's hash is kept. The phone sends it over
//! HTTPS ([`Pairing::claim`]) and receives its device credential
//! ([`phones`]). A used, expired or unknown code gets the same refusal, and
//! attempts are rate-limited (10 a minute from one address, 30 in all).
//! Neither the code nor the credential is ever logged.
//!
//! A phone that sends its link key (`remote-link.md`) also gets the PC's
//! link key and its own link secret `S` in the claim's answer, once; it is
//! paired with its remote access off, unless the code was made with the
//! welcome screen's tick (`remote`, W-09, ADR-0058): then [`Claimed`] says
//! so and the claim route turns the link and that phone's remote access on.

pub mod http;
pub mod phones;

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use refab_protocol::{Secret, Timestamp};

use crate::auth::{ct_eq, is_lower_hex, random_hex, sha256};
use crate::clock::Clock;
use crate::db::from_epoch;
use crate::remote::RemoteLink;
use crate::secrets::SecretError;
pub use phones::{PhoneInfo, Phones, RemotePhone};
use refab_remote_link::LinkSecret;

/// How long a pairing code is valid (seconds).
pub const CODE_TTL_S: i64 = 10 * 60;
/// Random bytes in a pairing code.
pub const CODE_BYTES: usize = 16;
/// The QR payload's version.
pub const PAYLOAD_VERSION: u32 = 1;
/// Claims allowed from one address in a minute.
pub const MAX_PER_PEER_PER_MIN: usize = 10;
/// Claims allowed in all in a minute.
pub const MAX_PER_MIN: usize = 30;

const WINDOW_S: i64 = 60;

/// What the tray shows as a QR code.
#[derive(Clone, Debug)]
pub struct Qr {
    /// `refab://pair?v=1&a=…&c=…&f=…`; it holds the code, so it is a secret.
    pub payload: Secret,
    /// When the code expires.
    pub expires_at: Timestamp,
}

/// Why no QR code could be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QrError {
    /// There is no local-network listener (`REFAB_LAN_ADDR` is not set).
    LanOff,
}

/// Why a claim was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimError {
    /// Too many attempts in the last minute.
    RateLimited,
    /// The code is used, expired or unknown (never told apart).
    InvalidCode,
    /// The phone's name is not 1 to 64 characters.
    BadName,
    /// The phone could not be stored.
    Unavailable(SecretError),
}

struct Pending {
    hash: [u8; 32],
    expires_at: i64,
    /// The person at the PC ticked "Also let this phone reach Refab away
    /// from home" for this code.
    remote: bool,
}

#[derive(Default)]
struct State {
    pending: Option<Pending>,
    attempts: VecDeque<(i64, IpAddr)>,
}

/// Pairing codes and the paired phones.
pub struct Pairing {
    clock: Arc<dyn Clock>,
    phones: Arc<Phones>,
    lan: Option<SocketAddr>,
    fingerprint: String,
    state: Mutex<State>,
    remote: OnceLock<Arc<RemoteLink>>,
}

/// What a successful claim hands the phone, this once.
pub struct Claimed {
    /// The paired phone.
    pub phone: PhoneInfo,
    /// Its device credential.
    pub credential: Secret,
    /// With a link key: the PC's link key and the phone's link secret.
    pub link: Option<([u8; 32], LinkSecret)>,
    /// The code was made with `remote` and the phone has a link key: the
    /// caller turns the link and this phone's remote access on.
    pub remote: bool,
}

/// Parse the QR payload (what the phone does); `None` if it is not exactly
/// version 1 with the four parameters in order. Returns (address, code,
/// fingerprint).
pub fn parse_payload(payload: &str) -> Option<(SocketAddr, String, String)> {
    let query = payload.strip_prefix("refab://pair?")?;
    let mut parts = query.split('&');
    let mut take = |key: &str| parts.next()?.strip_prefix(key)?.strip_prefix('=');
    let v = take("v")?;
    let a = take("a")?;
    let c = take("c")?;
    let f = take("f")?;
    if v != PAYLOAD_VERSION.to_string() || parts.next().is_some() {
        return None;
    }
    let ok = |s: &str, len: usize| s.len() == len && is_lower_hex(s);
    if !ok(c, CODE_BYTES * 2) || !ok(f, 64) {
        return None;
    }
    Some((a.parse().ok()?, c.to_owned(), f.to_owned()))
}

impl Pairing {
    /// Pairing for the local-network listener at `lan` (none: phones cannot
    /// pair), with the server certificate's `fingerprint`.
    pub fn new(
        clock: Arc<dyn Clock>,
        phones: Arc<Phones>,
        lan: Option<SocketAddr>,
        fingerprint: String,
    ) -> Self {
        Pairing {
            clock,
            phones,
            lan,
            fingerprint,
            state: Mutex::new(State::default()),
            remote: OnceLock::new(),
        }
    }

    /// The remote link (set once, when the server starts).
    pub fn set_remote(&self, link: Arc<RemoteLink>) {
        let _ = self.remote.set(link);
    }

    /// The remote link, if the server has one.
    pub fn remote(&self) -> Option<&Arc<RemoteLink>> {
        self.remote.get()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The paired phones.
    pub fn phones(&self) -> &Arc<Phones> {
        &self.phones
    }

    /// The local-network listener's address, if there is one.
    pub fn lan_addr(&self) -> Option<SocketAddr> {
        self.lan
    }

    /// The certificate fingerprint the QR code carries.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// A new QR code. Any unused code is cancelled.
    pub fn qr(&self) -> Result<Qr, QrError> {
        self.qr_with(false)
    }

    /// A new QR code whose claim also gives the phone remote access when
    /// `remote` (the welcome screen's tick). Any unused code is cancelled.
    pub fn qr_with(&self, remote: bool) -> Result<Qr, QrError> {
        let addr = self.lan.ok_or(QrError::LanOff)?;
        let code = Secret::new(random_hex(CODE_BYTES));
        let expires_at = self.clock.now().unix_seconds() + CODE_TTL_S;
        self.lock().pending = Some(Pending {
            hash: sha256(code.expose().as_bytes()),
            expires_at,
            remote,
        });
        let payload = Secret::new(format!(
            "refab://pair?v={PAYLOAD_VERSION}&a={addr}&c={}&f={}",
            code.expose(),
            self.fingerprint
        ));
        Ok(Qr {
            payload,
            expires_at: from_epoch(expires_at),
        })
    }

    /// Count an attempt from `peer`; false if over the limit.
    fn admit(&self, state: &mut State, now: i64, peer: IpAddr) -> bool {
        while state
            .attempts
            .front()
            .is_some_and(|(at, _)| now - at >= WINDOW_S)
        {
            state.attempts.pop_front();
        }
        let from_peer = state.attempts.iter().filter(|(_, ip)| *ip == peer).count();
        if state.attempts.len() >= MAX_PER_MIN || from_peer >= MAX_PER_PEER_PER_MIN {
            return false;
        }
        state.attempts.push_back((now, peer));
        true
    }

    /// A phone at `peer` sends `code` and its `name`: on success it is
    /// paired and gets its device credential, shown this once.
    pub async fn claim(
        &self,
        peer: Option<SocketAddr>,
        code: &Secret,
        name: &str,
    ) -> Result<(PhoneInfo, Secret), ClaimError> {
        self.claim_with_link(peer, code, name, None)
            .await
            .map(|c| (c.phone, c.credential))
    }

    /// [`Pairing::claim`] with the phone's link key, if it sent one. The
    /// phone gets the PC's link key and a new link secret only when the
    /// server has a remote link (it always does once started).
    pub async fn claim_with_link(
        &self,
        peer: Option<SocketAddr>,
        code: &Secret,
        name: &str,
        link_key: Option<[u8; 32]>,
    ) -> Result<Claimed, ClaimError> {
        let now = self.clock.now().unix_seconds();
        let ip = peer.map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |p| p.ip());
        {
            let mut state = self.lock();
            if !self.admit(&mut state, now, ip) {
                return Err(ClaimError::RateLimited);
            }
        }
        let name = phones::clean_name(name).ok_or(ClaimError::BadName)?;
        let remote_asked;
        {
            let mut state = self.lock();
            let presented = sha256(code.expose().as_bytes());
            let valid = state
                .pending
                .as_ref()
                .is_some_and(|p| now < p.expires_at && ct_eq(&p.hash, &presented));
            if !valid {
                if state.pending.as_ref().is_some_and(|p| now >= p.expires_at) {
                    state.pending = None;
                }
                return Err(ClaimError::InvalidCode);
            }
            remote_asked = state.pending.as_ref().is_some_and(|p| p.remote);
            // Single use: gone before the phone is stored.
            state.pending = None;
        }
        let pc_key = self.remote().map(|r| r.pc_public_key());
        let link_key = link_key.filter(|_| pc_key.is_some());
        let (phone, credential, secret) = self
            .phones
            .add_with_link(&name, link_key)
            .await
            .map_err(ClaimError::Unavailable)?;
        let link = pc_key.zip(secret);
        Ok(Claimed {
            phone,
            credential,
            remote: remote_asked && link.is_some(),
            link,
        })
    }
}

#[cfg(test)]
mod tests;
