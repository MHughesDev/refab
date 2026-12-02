//! Bridge pairing codes (spec "Authentication and pairing", step 1).
//!
//! The tray asks the server for a code over its supervision channel (M1-16)
//! and hands it to the bridge core; nobody types it and there is no HTTP
//! route that issues one. A code is 8 Crockford base-32 characters, valid 10
//! minutes, single use. Only its SHA-256 is kept, in memory: a server restart
//! voids every code. Used, expired and unknown codes get the same refusal.
//! A code is never logged ([`PairingCode`] prints `<redacted>`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use refab_protocol::Timestamp;
use refab_protocol::pairing::{PAIRING_CODE_LEN, PairingCode};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::clock::Clock;

/// How long a code is valid, in seconds.
pub const CODE_LIFETIME_SECS: i64 = 600;
/// At most this many codes are outstanding; issuing another drops the oldest.
pub const MAX_OUTSTANDING_CODES: usize = 8;
/// Refused pairing attempts allowed per window before `rate_limited`.
pub const MAX_FAILED_ATTEMPTS: u32 = 10;
/// The rate-limit window, in seconds.
pub const RATE_WINDOW_SECS: i64 = 60;

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A code handed to the tray.
#[derive(Clone, Debug)]
pub struct IssuedCode {
    /// The code (redacted in `Debug`). Hand it to the bridge core; never log it.
    pub code: PairingCode,
    /// When it stops being valid.
    pub expires_at: Timestamp,
}

/// Issues bridge pairing codes. The tray's supervision channel (M1-16)
/// calls this; there is no network route to it.
pub trait BridgePairingCodes: Send + Sync + 'static {
    /// A new code, valid 10 minutes, single use.
    fn issue(&self) -> Result<IssuedCode, CodeError>;
}

/// Why a code could not be issued or redeemed. Never holds a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeError {
    /// Unknown, expired or used (not told apart).
    Invalid,
    /// Too many refused attempts; wait for the window to pass.
    RateLimited,
    /// The OS random generator failed.
    Random,
}

impl std::fmt::Display for CodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CodeError::Invalid => "the pairing code is unknown, expired or used",
            CodeError::RateLimited => "too many pairing attempts; wait a minute",
            CodeError::Random => "the OS random generator failed",
        })
    }
}

impl std::error::Error for CodeError {}

type CodeHash = [u8; 32];

fn hash(code: &PairingCode) -> CodeHash {
    Sha256::digest(code.expose().as_bytes()).into()
}

#[derive(Default)]
struct Inner {
    codes: HashMap<CodeHash, Timestamp>,
    window_start: Option<Timestamp>,
    failures: u32,
}

/// The outstanding codes and the failed-attempt counter, in memory.
pub struct PairingCodes {
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
}

impl PairingCodes {
    /// No codes yet.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        PairingCodes {
            clock,
            inner: Mutex::new(Inner::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Redeem `code`: valid, unexpired and unused, it is used up now.
    /// Checked against the rate limit first; every refusal counts.
    pub fn redeem(&self, code: &PairingCode) -> Result<(), CodeError> {
        let now = self.clock.now();
        let mut inner = self.lock();
        let window_over = inner
            .window_start
            .is_none_or(|start| start.seconds_until(now) >= RATE_WINDOW_SECS);
        if window_over {
            inner.window_start = Some(now);
            inner.failures = 0;
        }
        if inner.failures >= MAX_FAILED_ATTEMPTS {
            return Err(CodeError::RateLimited);
        }
        inner.codes.retain(|_, expires| now < *expires);
        if inner.codes.remove(&hash(code)).is_some() {
            Ok(())
        } else {
            inner.failures += 1;
            Err(CodeError::Invalid)
        }
    }

    /// How many codes are outstanding (expired ones included until pruned).
    pub fn outstanding(&self) -> usize {
        self.lock().codes.len()
    }
}

impl BridgePairingCodes for PairingCodes {
    fn issue(&self) -> Result<IssuedCode, CodeError> {
        let mut random = Zeroizing::new([0u8; PAIRING_CODE_LEN]);
        getrandom::fill(random.as_mut()).map_err(|_| CodeError::Random)?;
        // 256 is a multiple of 32, so `b & 31` is uniform.
        let text = Zeroizing::new(
            random
                .iter()
                .map(|b| CROCKFORD[usize::from(b & 31)] as char)
                .collect::<String>(),
        );
        let code = PairingCode::parse(&text).expect("8 Crockford characters");
        let now = self.clock.now();
        let expires_at = now
            .checked_add_seconds(CODE_LIFETIME_SECS)
            .unwrap_or(Timestamp::MAX);
        let mut inner = self.lock();
        inner.codes.retain(|_, expires| now < *expires);
        while inner.codes.len() >= MAX_OUTSTANDING_CODES {
            let oldest = inner
                .codes
                .iter()
                .min_by_key(|(_, expires)| **expires)
                .map(|(h, _)| *h);
            match oldest {
                Some(h) => inner.codes.remove(&h),
                None => break,
            };
        }
        inner.codes.insert(hash(&code), expires_at);
        drop(inner);
        tracing::info!(expires_at = %expires_at, "bridge pairing code issued");
        Ok(IssuedCode { code, expires_at })
    }
}
