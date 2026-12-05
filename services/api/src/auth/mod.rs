//! Credentials and the verifier (safety policy, "Phone pairing and agent
//! credentials"; ADR-0028).
//!
//! Three kinds of credential reach the server, each holding 32 random bytes:
//! - the tray's, `rft.<64 hex>`, made fresh at each start and handed to the
//!   tray over the supervision channel; only its hash is kept, in memory;
//! - a paired phone's device credential, `rfp.<phone_id>.<64 hex>`
//!   (`crate::pairing`);
//! - an agent grant token, `rfa.<agent_id>.<64 hex>` ([`tokens`]).
//!
//! The server keeps only SHA-256 hashes, held with DPAPI (the secret store)
//! for phones and agents, and compares them in constant time.
//!
//! [`ListenerVerifier`] is the [`CredentialVerifier`] each listener installs.
//! It applies the peer rules: the tray's credential and agent tokens only on
//! the loopback listener and only from a loopback peer; phone credentials
//! only on the local-network listener. Anything else is refused like an
//! unknown credential.

pub mod access;
pub mod local;
pub mod tokens;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::StatusCode;
use refab_policy::{HumanOnlyAction, Reason};
use refab_protocol::Secret;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::http::error::ApiError;
use crate::listen::Side;
use crate::pairing::Phones;
use crate::principal::{AuthError, CredentialVerifier, Identity, Person, PersonVia, Presented};
use crate::secrets::SecretStore;
use crate::state::AppState;

/// The prefix of the tray's credential.
pub const TRAY_PREFIX: &str = "rft";
/// The prefix of a phone's device credential.
pub const PHONE_PREFIX: &str = "rfp";
/// The prefix of an agent grant token.
pub const AGENT_PREFIX: &str = "rfa";

/// Random bytes in every credential.
pub const SECRET_BYTES: usize = 32;

/// `n` random bytes as lower-case hex.
pub(crate) fn random_hex(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).expect("the operating system's random source works");
    let out = hex(&bytes);
    bytes.fill(0);
    out
}

/// Lower-case hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lower-case hex back into bytes.
pub(crate) fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !is_lower_hex(s) {
        return None;
    }
    s.as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect()
}

/// Lower-case hex back into exactly `N` bytes.
pub(crate) fn from_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    hex_bytes(s)?.try_into().ok()
}

/// Only `0-9a-f`.
pub(crate) fn is_lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// SHA-256.
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Compare two hashes in constant time.
pub(crate) fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

/// Which kind of credential, read from its prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The tray's.
    Tray,
    /// A paired phone's.
    Phone,
    /// An agent grant token.
    Agent,
}

/// A credential split into its parts: `<prefix>.<id>.<secret>` (the tray's
/// has no ID). Nothing is checked but the shape.
#[derive(Clone, Copy, Debug)]
pub struct Parsed<'a> {
    /// The kind.
    pub kind: Kind,
    /// The phone or agent ID (empty for the tray).
    pub id: &'a str,
}

/// Read a credential's kind and ID. `None` if it has no known shape.
pub fn parse(bearer: &str) -> Option<Parsed<'_>> {
    let mut parts = bearer.split('.');
    let prefix = parts.next()?;
    let (kind, id, secret) = match prefix {
        TRAY_PREFIX => (Kind::Tray, "", parts.next()?),
        PHONE_PREFIX => (Kind::Phone, parts.next()?, parts.next()?),
        AGENT_PREFIX => (Kind::Agent, parts.next()?, parts.next()?),
        _ => return None,
    };
    let id_ok = id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-');
    if parts.next().is_some() || secret.len() != SECRET_BYTES * 2 || !is_lower_hex(secret) || !id_ok
    {
        return None;
    }
    if kind != Kind::Tray && id.is_empty() {
        return None;
    }
    Some(Parsed { kind, id })
}

/// Is the peer on this PC?
pub fn is_loopback_peer(peer: Option<SocketAddr>) -> bool {
    peer.is_some_and(|p| match p.ip() {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    })
}

/// What every listener's verifier shares: the tray's credential hash (only
/// when the server is supervised), the paired phones and the secret store
/// holding agent token hashes.
pub struct Credentials {
    tray: Option<[u8; 32]>,
    phones: Arc<Phones>,
    secrets: Arc<dyn SecretStore>,
}

impl Credentials {
    /// Credentials without a tray credential: nothing can act as the tray
    /// (an unsupervised development run).
    pub fn new(phones: Arc<Phones>, secrets: Arc<dyn SecretStore>) -> Self {
        Credentials {
            tray: None,
            phones,
            secrets,
        }
    }

    /// Credentials with a fresh tray credential, returned once to hand to
    /// the tray over the supervision channel. Only its hash is kept.
    pub fn with_tray(phones: Arc<Phones>, secrets: Arc<dyn SecretStore>) -> (Self, Secret) {
        let credential = Secret::new(format!("{TRAY_PREFIX}.{}", random_hex(SECRET_BYTES)));
        let creds = Credentials {
            tray: Some(sha256(credential.expose().as_bytes())),
            phones,
            secrets,
        };
        (creds, credential)
    }

    /// The paired phones.
    pub fn phones(&self) -> &Arc<Phones> {
        &self.phones
    }

    async fn verify(&self, side: Side, credential: Presented<'_>) -> Result<Identity, AuthError> {
        let parsed = parse(credential.bearer).ok_or(AuthError::Invalid("unknown credential"))?;
        let wrong_listener = AuthError::Invalid("not accepted on this listener");
        match (parsed.kind, side) {
            (Kind::Tray, Side::Loopback) if is_loopback_peer(credential.peer) => {
                let hash = sha256(credential.bearer.as_bytes());
                match &self.tray {
                    Some(tray) if ct_eq(tray, &hash) => Ok(Identity::Tray),
                    _ => Err(AuthError::Invalid("unknown credential")),
                }
            }
            (Kind::Agent, Side::Loopback) if is_loopback_peer(credential.peer) => {
                tokens::verify(&*self.secrets, credential.bearer).await
            }
            (Kind::Phone, Side::Lan) => {
                self.phones.verify(credential.bearer, credential.peer).await
            }
            _ => Err(wrong_listener),
        }
    }
}

/// The verifier one listener installs: [`Credentials`] seen from that side.
pub struct ListenerVerifier {
    side: Side,
    creds: Arc<Credentials>,
}

impl ListenerVerifier {
    /// The verifier for the `side` listener.
    pub fn new(side: Side, creds: Arc<Credentials>) -> Self {
        ListenerVerifier { side, creds }
    }
}

#[async_trait]
impl CredentialVerifier for ListenerVerifier {
    async fn verify(&self, credential: Presented<'_>) -> Result<Identity, AuthError> {
        self.creds.verify(self.side, credential).await
    }
}

/// A tray-only action (pairing and removing phones, agent grants): a
/// person on a paired phone gets `403 tray_only` (refab-policy's reason),
/// and the refusal is logged. Agents never get here: a [`Person`]
/// extractor already answered them `human_only`.
pub async fn tray_only(
    app: &AppState,
    person: &Person,
    action: HumanOnlyAction,
    route: &str,
) -> Result<(), ApiError> {
    if *person.via() == PersonVia::Tray {
        return Ok(());
    }
    let reason = Reason::TrayOnly { action };
    let entry = Entry::new(
        ActorRef::from(person),
        "tray_only.refused",
        Outcome::Refused,
    )
    .subject(route.to_owned())
    .detail(json!({"code": reason.code()}));
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::error!(error = %e, "could not log a refused tray-only request");
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        reason.code(),
        reason.to_string(),
    ))
}

/// A secret store failure as a response (the message holds no secret).
pub(crate) fn store_unavailable(e: crate::secrets::SecretError) -> ApiError {
    tracing::error!(error = %e, "secret store failed");
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "unavailable",
        "the credential store is not available",
    )
}

#[cfg(test)]
pub(crate) mod test_logs;

#[cfg(test)]
mod tests;
