//! The DHT records: the TXT value `base64url(nonce12 ‖ ChaCha20-Poly1305(
//! K_rec, nonce12, body, aad = "refab-link" ‖ kind))`, unpadded, with a JSON
//! body of at most 600 bytes.
//!
//! A reader rejects a value longer than [`MAX_TXT`] before decoding it, one
//! that does not decrypt, a body over [`MAX_BODY`], an unknown `v`, an `at`
//! more than 2 hours (PC record) or 120 s (knock) from now either way, more
//! than [`MAX_ADDRS`] addresses, or any address that is not global unicast.

use std::net::{IpAddr, SocketAddr};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::keys::Derived;
use crate::{KNOCK_RECORD_MAX_AGE_S, PC_RECORD_MAX_AGE_S, from_hex, is_global, to_hex};

/// The most addresses a record carries.
pub const MAX_ADDRS: usize = 8;
/// The largest JSON body.
pub const MAX_BODY: usize = 600;
/// The longest TXT value: base64url of 12 + 600 + 16 bytes, unpadded.
pub const MAX_TXT: usize = (12 + MAX_BODY + 16).div_ceil(3) * 4;

const VERSION: u64 = 1;

/// Which record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordKind {
    /// The PC's addresses (`P`).
    Pc,
    /// A phone's knock (`K`).
    Knock,
}

impl RecordKind {
    fn aad(self) -> [u8; 11] {
        let mut aad = *b"refab-link?";
        aad[10] = match self {
            RecordKind::Pc => b'P',
            RecordKind::Knock => b'K',
        };
        aad
    }
}

/// The PC's public addresses, published for one phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcRecord {
    /// Where the phone may reach the PC.
    pub addrs: Vec<SocketAddr>,
    /// When it was made (unix seconds).
    pub at: u64,
}

/// A phone's request to connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnockRecord {
    /// The phone's public addresses.
    pub addrs: Vec<SocketAddr>,
    /// A fresh nonce; a knock whose nonce was already seen is ignored.
    pub nonce: [u8; 16],
    /// When it was made (unix seconds).
    pub at: u64,
}

/// Why a record was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    /// The TXT value is longer than [`MAX_TXT`].
    TooLong,
    /// Not unpadded base64url, or shorter than a nonce and a tag.
    Encoding,
    /// It does not decrypt with this key and kind.
    Decrypt,
    /// The body is over [`MAX_BODY`] bytes.
    BodyTooLarge,
    /// The body is not the expected JSON.
    Malformed,
    /// `v` is not 1.
    UnknownVersion,
    /// `at` is too far from now.
    Stale,
    /// More than [`MAX_ADDRS`] addresses.
    TooManyAddresses,
    /// An address is not global unicast, or has port 0.
    BadAddress,
}

#[derive(Serialize, Deserialize)]
struct Body {
    v: u64,
    addrs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,
    at: u64,
}

#[derive(Deserialize)]
struct VersionOnly {
    v: u64,
}

fn addr_text(a: &SocketAddr) -> String {
    // Never a scope ID: records carry global addresses only.
    match a {
        SocketAddr::V4(v4) => format!("{}:{}", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => format!("[{}]:{}", v6.ip(), v6.port()),
    }
}

fn seal(d: &Derived, kind: RecordKind, body: &Body, nonce12: [u8; 12]) -> String {
    let mut json = serde_json::to_vec(body).expect("a record body always serializes");
    debug_assert!(json.len() <= MAX_BODY);
    let cipher = ChaCha20Poly1305::new(&Key::from(d.k_rec));
    let aad = kind.aad();
    let ct = cipher
        .encrypt(
            &Nonce::from(nonce12),
            Payload {
                msg: &json,
                aad: &aad,
            },
        )
        .expect("ChaCha20-Poly1305 encrypts a short body");
    json.zeroize();
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce12);
    out.extend_from_slice(&ct);
    URL_SAFE_NO_PAD.encode(out)
}

fn open(d: &Derived, kind: RecordKind, txt: &str) -> Result<Body, RecordError> {
    if txt.len() > MAX_TXT {
        return Err(RecordError::TooLong);
    }
    let raw = URL_SAFE_NO_PAD
        .decode(txt)
        .map_err(|_| RecordError::Encoding)?;
    if raw.len() < 12 + 16 {
        return Err(RecordError::Encoding);
    }
    let (nonce, ct) = raw.split_at(12);
    let cipher = ChaCha20Poly1305::new(&Key::from(d.k_rec));
    let aad = kind.aad();
    let mut plain = cipher
        .decrypt(
            &Nonce::try_from(nonce).map_err(|_| RecordError::Encoding)?,
            Payload { msg: ct, aad: &aad },
        )
        .map_err(|_| RecordError::Decrypt)?;
    let result = parse_body(&plain);
    plain.zeroize();
    result
}

fn parse_body(plain: &[u8]) -> Result<Body, RecordError> {
    if plain.len() > MAX_BODY {
        return Err(RecordError::BodyTooLarge);
    }
    let v: VersionOnly = serde_json::from_slice(plain).map_err(|_| RecordError::Malformed)?;
    if v.v != VERSION {
        return Err(RecordError::UnknownVersion);
    }
    serde_json::from_slice(plain).map_err(|_| RecordError::Malformed)
}

fn check(
    body: &Body,
    now: u64,
    max_age: u64,
    accept: fn(IpAddr) -> bool,
) -> Result<Vec<SocketAddr>, RecordError> {
    if body.at.abs_diff(now) > max_age {
        return Err(RecordError::Stale);
    }
    if body.addrs.len() > MAX_ADDRS {
        return Err(RecordError::TooManyAddresses);
    }
    body.addrs
        .iter()
        .map(|s| {
            let a: SocketAddr = s.parse().map_err(|_| RecordError::BadAddress)?;
            let scoped = matches!(a, SocketAddr::V6(v6) if v6.scope_id() != 0);
            if a.port() == 0 || scoped || !accept(a.ip()) {
                return Err(RecordError::BadAddress);
            }
            Ok(a)
        })
        .collect()
}

/// Seal a PC record (only its first [`MAX_ADDRS`] addresses).
pub fn seal_pc(d: &Derived, r: &PcRecord, nonce12: [u8; 12]) -> String {
    let body = Body {
        v: VERSION,
        addrs: r.addrs.iter().take(MAX_ADDRS).map(addr_text).collect(),
        nonce: None,
        at: r.at,
    };
    seal(d, RecordKind::Pc, &body, nonce12)
}

/// Open a PC record read at `now`.
pub fn open_pc(d: &Derived, txt: &str, now: u64) -> Result<PcRecord, RecordError> {
    open_pc_with(d, txt, now, is_global)
}

/// [`open_pc`] with another address rule (tests on loopback only; every
/// real reader uses [`is_global`]).
pub fn open_pc_with(
    d: &Derived,
    txt: &str,
    now: u64,
    accept: fn(IpAddr) -> bool,
) -> Result<PcRecord, RecordError> {
    let body = open(d, RecordKind::Pc, txt)?;
    if body.nonce.is_some() {
        return Err(RecordError::Malformed);
    }
    let addrs = check(&body, now, PC_RECORD_MAX_AGE_S, accept)?;
    Ok(PcRecord { addrs, at: body.at })
}

/// Seal a knock record (only its first [`MAX_ADDRS`] addresses).
pub fn seal_knock(d: &Derived, r: &KnockRecord, nonce12: [u8; 12]) -> String {
    let body = Body {
        v: VERSION,
        addrs: r.addrs.iter().take(MAX_ADDRS).map(addr_text).collect(),
        nonce: Some(to_hex(&r.nonce)),
        at: r.at,
    };
    seal(d, RecordKind::Knock, &body, nonce12)
}

/// Open a knock record read at `now`.
pub fn open_knock(d: &Derived, txt: &str, now: u64) -> Result<KnockRecord, RecordError> {
    open_knock_with(d, txt, now, is_global)
}

/// [`open_knock`] with another address rule (tests on loopback only; every
/// real reader uses [`is_global`]).
pub fn open_knock_with(
    d: &Derived,
    txt: &str,
    now: u64,
    accept: fn(IpAddr) -> bool,
) -> Result<KnockRecord, RecordError> {
    let body = open(d, RecordKind::Knock, txt)?;
    let nonce = body
        .nonce
        .as_deref()
        .and_then(from_hex::<16>)
        .ok_or(RecordError::Malformed)?;
    let addrs = check(&body, now, KNOCK_RECORD_MAX_AGE_S, accept)?;
    Ok(KnockRecord {
        addrs,
        nonce,
        at: body.at,
    })
}
