//! The approval token (ADR-0015, ADR-0023; safety policy "Cloud policy
//! (layer 1)"): claims, canonical encoding, minting and verification.
//!
//! The cloud mints; the bridge verifies against keys pinned at pairing. The
//! exact byte layout is in `docs/specs/bridge-hub-protocol.md`, "Approval
//! token". Signing keys come in as bytes from the caller (the cloud's secrets
//! manager); this crate never generates or stores one.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ids::{
    AccountId, AgentId, DeviceId, JobId, KeyId, PrinterId, Sha256Hex, TokenId, UserId,
};
use crate::time::Timestamp;

#[cfg(test)]
use proptest_derive::Arbitrary;

/// Longest allowed token life, in seconds (10 minutes).
pub const MAX_TOKEN_LIFETIME_SECS: i64 = 600;

/// Longest life of a `standing` token, in seconds (M2, ADR-0047).
pub const MAX_STANDING_LIFETIME_SECS: i64 = 120;

/// Domain tag, the first field of the canonical encoding.
pub const CANONICAL_TAG: &str = "refab.approval_token.v0";

/// The auto-approve limits that applied to a `standing` approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct AutoApproveLimits {
    /// The auto-approved agent (it was on the printer's allowed agents).
    pub agent_id: AgentId,
    /// Allowed materials.
    pub materials: Vec<String>,
    /// Max nozzle temperature, °C.
    pub max_nozzle_c: u16,
    /// Max bed temperature, °C.
    pub max_bed_c: u16,
    /// Max print duration, seconds.
    pub max_duration_s: u32,
}

/// Who approved the start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Approval {
    /// A person tapped Approve.
    Human {
        /// The user.
        by_user: UserId,
        /// When.
        at: Timestamp,
    },
    /// The printer's auto-approve policy (ADR-0023).
    Standing {
        /// The user who accepted the standing bed-clear acknowledgment.
        ack_by_user: UserId,
        /// When it was accepted.
        ack_at: Timestamp,
        /// The limits that applied.
        limits: AutoApproveLimits,
    },
}

impl Approval {
    /// `true` for a `human` approval.
    pub fn is_human(&self) -> bool {
        matches!(self, Approval::Human { .. })
    }
}

/// Bed-clear evidence carried by the token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BedClear {
    /// A person confirmed, for this print, that the bed is clear.
    Confirmed {
        /// The user.
        by_user: UserId,
        /// When.
        at: Timestamp,
    },
    /// The standing acknowledgment (only with a `standing` approval).
    StandingAck {
        /// The user who accepted it.
        by_user: UserId,
        /// When.
        at: Timestamp,
    },
}

/// The signed claims. Every field is bound by the signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(test, derive(Arbitrary))]
pub struct ApprovalClaims {
    /// Unique token ID; each token starts at most one print.
    pub token_id: TokenId,
    /// The account.
    pub account_id: AccountId,
    /// The bridge it is for.
    pub device_id: DeviceId,
    /// The printer it is for.
    pub printer_id: PrinterId,
    /// The job it is for.
    pub job_id: JobId,
    /// SHA-256 of the job's G-code.
    pub gcode_sha256: Sha256Hex,
    /// Who approved.
    pub approval: Approval,
    /// Bed-clear evidence; absent when the printer does not require it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bed_clear: Option<BedClear>,
    /// When it was minted.
    pub issued_at: Timestamp,
    /// When it expires (at most 10 minutes after `issued_at`).
    pub expires_at: Timestamp,
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let len = u32::try_from(s.len()).expect("token field longer than 4 GiB");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn put_time(out: &mut Vec<u8>, t: Timestamp) {
    out.extend_from_slice(&t.unix_seconds().to_be_bytes());
}

impl ApprovalClaims {
    /// The canonical encoding: the exact bytes that are signed (spec,
    /// "Approval token", "Canonical encoding").
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(512);
        put_str(&mut out, CANONICAL_TAG);
        put_str(&mut out, self.token_id.as_str());
        put_str(&mut out, self.account_id.as_str());
        put_str(&mut out, self.device_id.as_str());
        put_str(&mut out, self.printer_id.as_str());
        put_str(&mut out, self.job_id.as_str());
        put_str(&mut out, self.gcode_sha256.as_str());
        match &self.approval {
            Approval::Human { by_user, at } => {
                put_str(&mut out, "human");
                put_str(&mut out, by_user.as_str());
                put_time(&mut out, *at);
            }
            Approval::Standing {
                ack_by_user,
                ack_at,
                limits,
            } => {
                put_str(&mut out, "standing");
                put_str(&mut out, ack_by_user.as_str());
                put_time(&mut out, *ack_at);
                put_str(&mut out, limits.agent_id.as_str());
                let count = u32::try_from(limits.materials.len()).expect("too many materials");
                out.extend_from_slice(&count.to_be_bytes());
                for material in &limits.materials {
                    put_str(&mut out, material);
                }
                out.extend_from_slice(&limits.max_nozzle_c.to_be_bytes());
                out.extend_from_slice(&limits.max_bed_c.to_be_bytes());
                out.extend_from_slice(&limits.max_duration_s.to_be_bytes());
            }
        }
        match &self.bed_clear {
            None => put_str(&mut out, "none"),
            Some(BedClear::Confirmed { by_user, at }) => {
                put_str(&mut out, "confirmed");
                put_str(&mut out, by_user.as_str());
                put_time(&mut out, *at);
            }
            Some(BedClear::StandingAck { by_user, at }) => {
                put_str(&mut out, "standing_ack");
                put_str(&mut out, by_user.as_str());
                put_time(&mut out, *at);
            }
        }
        put_time(&mut out, self.issued_at);
        put_time(&mut out, self.expires_at);
        out
    }

    /// `expires_at − issued_at` in seconds.
    pub fn lifetime_secs(&self) -> i64 {
        self.issued_at.seconds_until(self.expires_at)
    }

    /// Expired at `now` (`now ≥ expires_at`).
    pub fn is_expired_at(&self, now: Timestamp) -> bool {
        now >= self.expires_at
    }

    fn check_lifetime(&self) -> Result<(), TokenError> {
        match self.lifetime_secs() {
            s if s <= 0 => Err(TokenError::LifetimeNotPositive),
            s if s > MAX_TOKEN_LIFETIME_SECS => Err(TokenError::LifetimeTooLong),
            _ => Ok(()),
        }
    }
}

/// Why a token could not be minted or verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// `expires_at − issued_at` is over 600 s.
    LifetimeTooLong,
    /// `expires_at` is not after `issued_at`.
    LifetimeNotPositive,
    /// `bed_clear: standing_ack` without a `standing` approval by the same user at the same time.
    StandingAckMismatch,
    /// `kid` is not in the pinned key set.
    UnknownKey,
    /// The signature does not verify.
    BadSignature,
    /// A `standing` token's `expires_at − issued_at` is over 120 s (M2).
    StandingLifetimeTooLong,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TokenError::LifetimeTooLong => "token lifetime over 10 minutes",
            TokenError::LifetimeNotPositive => "token expires before it is issued",
            TokenError::StandingAckMismatch => {
                "standing_ack bed-clear needs the matching standing approval"
            }
            TokenError::UnknownKey => "token signed with a key that is not pinned",
            TokenError::BadSignature => "token signature does not verify",
            TokenError::StandingLifetimeTooLong => "standing token lifetime over 120 seconds",
        })
    }
}

impl std::error::Error for TokenError {}

/// A fixed-size byte array written as lower-case hex.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Hex<const N: usize>([u8; N]);

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

impl<const N: usize> Hex<N> {
    fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() != 2 * N {
            return None;
        }
        let mut out = [0u8; N];
        for (i, pair) in b.chunks_exact(2).enumerate() {
            out[i] = hex_value(pair[0])? << 4 | hex_value(pair[1])?;
        }
        Some(Hex(out))
    }
}

impl<const N: usize> fmt::Display for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl<const N: usize> Serialize for Hex<N> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de, const N: usize> Deserialize<'de> for Hex<N> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = Cow::<str>::deserialize(deserializer)?;
        Hex::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format_args!("expected {} lower-case hex characters", 2 * N))
        })
    }
}

/// An Ed25519 signature, 128 lower-case hex characters on the wire.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SignatureHex(Hex<64>);

impl JsonSchema for SignatureHex {
    fn schema_name() -> Cow<'static, str> {
        "SignatureHex".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Ed25519 signature, 128 lower-case hex characters.",
            "type": "string",
            "pattern": "^[0-9a-f]{128}$",
        })
    }
}

/// An Ed25519 public key, 64 lower-case hex characters on the wire.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PublicKeyHex(Hex<32>);

impl PublicKeyHex {
    /// The key bytes.
    pub fn to_bytes(self) -> [u8; 32] {
        self.0.0
    }
}

impl fmt::Debug for PublicKeyHex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKeyHex({})", self.0)
    }
}

impl JsonSchema for PublicKeyHex {
    fn schema_name() -> Cow<'static, str> {
        "PublicKeyHex".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Ed25519 public key, 64 lower-case hex characters.",
            "type": "string",
            "pattern": "^[0-9a-f]{64}$",
        })
    }
}

/// A signed approval token, as carried by `job.start` and `job.resume`.
///
/// It can be built only by [`ApprovalToken::mint`] or by parsing, and must be
/// checked with [`ApprovalToken::verify`] before its claims are trusted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApprovalToken {
    claims: ApprovalClaims,
    kid: KeyId,
    sig: SignatureHex,
}

impl fmt::Debug for ApprovalToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApprovalToken")
            .field("claims", &self.claims)
            .field("kid", &self.kid)
            .field("sig", &"<redacted>")
            .finish()
    }
}

impl ApprovalToken {
    /// Mint (sign) a token. Refuses a lifetime over 10 minutes or not
    /// positive, a `standing` token living over 120 s (ADR-0047), and a `standing_ack` bed-clear that does not match a
    /// `standing` approval.
    pub fn mint(claims: ApprovalClaims, signer: &TokenSigner) -> Result<Self, TokenError> {
        claims.check_lifetime()?;
        if matches!(claims.approval, Approval::Standing { .. })
            && claims.lifetime_secs() > MAX_STANDING_LIFETIME_SECS
        {
            return Err(TokenError::StandingLifetimeTooLong);
        }
        if let Some(BedClear::StandingAck { by_user, at }) = &claims.bed_clear {
            match &claims.approval {
                Approval::Standing {
                    ack_by_user,
                    ack_at,
                    ..
                } if ack_by_user == by_user && ack_at == at => {}
                _ => return Err(TokenError::StandingAckMismatch),
            }
        }
        let sig = signer.key.sign(&claims.canonical_bytes());
        Ok(ApprovalToken {
            claims,
            kid: signer.kid.clone(),
            sig: SignatureHex(Hex(sig.to_bytes())),
        })
    }

    /// Check the signature against the pinned keys, and the lifetime bound.
    /// The caller (the bridge gate) then checks the bindings, expiry,
    /// `token_id` reuse, bed-clear and the approval kind.
    pub fn verify(&self, keys: &TokenVerifier) -> Result<&ApprovalClaims, TokenError> {
        let key = keys.keys.get(&self.kid).ok_or(TokenError::UnknownKey)?;
        let sig = Signature::from_bytes(&self.sig.0.0);
        key.verify_strict(&self.claims.canonical_bytes(), &sig)
            .map_err(|_| TokenError::BadSignature)?;
        self.claims.check_lifetime()?;
        Ok(&self.claims)
    }

    /// The claims, **not yet verified**. Use [`ApprovalToken::verify`] before trusting them.
    pub fn unverified_claims(&self) -> &ApprovalClaims {
        &self.claims
    }

    /// The signing key's ID.
    pub fn kid(&self) -> &KeyId {
        &self.kid
    }

    /// The signature bytes.
    pub fn signature_bytes(&self) -> [u8; 64] {
        self.sig.0.0
    }
}

/// The cloud's signing key. Built from bytes the caller loads from the
/// secrets manager; zeroed on drop; redacted in Debug.
pub struct TokenSigner {
    kid: KeyId,
    key: SigningKey,
}

impl fmt::Debug for TokenSigner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSigner")
            .field("kid", &self.kid)
            .field("key", &"<redacted>")
            .finish()
    }
}

impl TokenSigner {
    /// From a 32-byte Ed25519 secret key (seed).
    pub fn from_secret_bytes(kid: KeyId, secret: &[u8; 32]) -> Self {
        TokenSigner {
            kid,
            key: SigningKey::from_bytes(secret),
        }
    }

    /// The public key entry to publish in the key set.
    pub fn public_key(&self) -> TokenKey {
        TokenKey {
            kid: self.kid.clone(),
            alg: KeyAlgorithm::Ed25519,
            public_key: PublicKeyHex(Hex(self.key.verifying_key().to_bytes())),
        }
    }
}

/// Signature algorithm of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum KeyAlgorithm {
    /// Ed25519.
    Ed25519,
}

/// One public key in the key set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TokenKey {
    /// Key ID, as in the token's `kid`.
    pub kid: KeyId,
    /// Algorithm.
    pub alg: KeyAlgorithm,
    /// The public key.
    pub public_key: PublicKeyHex,
}

/// The approval-token public key set, delivered at pairing and pinned by the bridge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TokenKeySet {
    /// The keys.
    pub keys: Vec<TokenKey>,
}

/// Why a key set cannot be pinned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeySetError {
    /// Two keys share a `kid`.
    DuplicateKid(KeyId),
    /// A public key is not a valid Ed25519 point, or is weak (small order).
    InvalidKey(KeyId),
}

impl fmt::Display for KeySetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeySetError::DuplicateKid(kid) => write!(f, "duplicate key id {kid}"),
            KeySetError::InvalidKey(kid) => write!(f, "invalid public key {kid}"),
        }
    }
}

impl std::error::Error for KeySetError {}

/// Pinned keys, ready to verify tokens.
#[derive(Clone, Debug)]
pub struct TokenVerifier {
    keys: BTreeMap<KeyId, VerifyingKey>,
}

impl TokenKeySet {
    /// Check every key and build a verifier.
    pub fn verifier(&self) -> Result<TokenVerifier, KeySetError> {
        let mut keys = BTreeMap::new();
        for key in &self.keys {
            let vk = VerifyingKey::from_bytes(&key.public_key.to_bytes())
                .ok()
                .filter(|vk| !vk.is_weak())
                .ok_or_else(|| KeySetError::InvalidKey(key.kid.clone()))?;
            if keys.insert(key.kid.clone(), vk).is_some() {
                return Err(KeySetError::DuplicateKid(key.kid.clone()));
            }
        }
        Ok(TokenVerifier { keys })
    }
}

#[cfg(test)]
pub(crate) mod test_keys {
    //! Test-only keys. Never use these anywhere else.
    use super::*;

    /// A test-only signer derived from a one-byte pattern.
    pub fn test_only_signer(kid: &str, fill: u8) -> TokenSigner {
        TokenSigner::from_secret_bytes(KeyId::parse(kid).unwrap(), &[fill; 32])
    }

    pub fn verifier_for(signers: &[&TokenSigner]) -> TokenVerifier {
        TokenKeySet {
            keys: signers.iter().map(|s| s.public_key()).collect(),
        }
        .verifier()
        .unwrap()
    }
}

#[cfg(test)]
#[path = "token_tests.rs"]
mod tests;

#[cfg(test)]
impl proptest::arbitrary::Arbitrary for ApprovalToken {
    type Parameters = ();
    type Strategy = proptest::strategy::BoxedStrategy<Self>;

    fn arbitrary_with((): ()) -> Self::Strategy {
        use proptest::prelude::*;
        (any::<ApprovalClaims>(), any::<u8>(), "[a-z0-9]{1,8}")
            .prop_map(|(claims, fill, kid)| {
                // Shape the claims so mint accepts them; signature bytes are real.
                let mut claims = claims;
                claims.expires_at = claims
                    .issued_at
                    .checked_add_seconds(60)
                    .unwrap_or(claims.issued_at);
                if claims.expires_at == claims.issued_at {
                    claims.issued_at = claims.issued_at.checked_add_seconds(-60).unwrap();
                }
                if matches!(claims.bed_clear, Some(BedClear::StandingAck { .. })) {
                    claims.bed_clear = match &claims.approval {
                        Approval::Standing {
                            ack_by_user,
                            ack_at,
                            ..
                        } => Some(BedClear::StandingAck {
                            by_user: ack_by_user.clone(),
                            at: *ack_at,
                        }),
                        Approval::Human { .. } => None,
                    };
                }
                ApprovalToken::mint(claims, &test_keys::test_only_signer(&kid, fill)).unwrap()
            })
            .boxed()
    }
}
