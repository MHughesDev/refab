//! Pairing and device authentication (spec `docs/specs/bridge-hub-protocol.md`,
//! "Authentication and pairing", "Requests").
//!
//! The bridge pairs once with a code (`POST /devices/pair`) and receives its
//! device ID and the approval-token key set it pins. Every WebSocket
//! connection then signs a fresh hub challenge with the device's Ed25519 key
//! and exchanges it for a single-use session token, sent on the `/hub`
//! upgrade. This module holds the request and answer bodies, the bytes the
//! device signs, and the check the hub runs. The device's private key never
//! enters this crate: the bridge signs [`device_auth_message`] itself.

use std::borrow::Cow;
use std::fmt;

use ed25519_dalek::{Signature, VerifyingKey};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroize;

use crate::ids::{DeviceId, FormatError};
use crate::secret::Secret;
use crate::token::TokenKeySet;

/// `POST`: pair with a code.
pub const PAIR_PATH: &str = "/devices/pair";
/// `POST`: ask for a challenge.
pub const CHALLENGE_PATH: &str = "/devices/challenge";
/// `POST`: exchange a signed challenge for a session token.
pub const SESSION_PATH: &str = "/devices/session";
/// `GET`: the WebSocket upgrade, with `Authorization: Bearer <session token>`.
pub const HUB_PATH: &str = "/hub";

/// Domain tag, the first field of the signed challenge bytes.
pub const DEVICE_AUTH_TAG: &str = "refab.device_auth.v0";

/// Length of a pairing code, in characters.
pub const PAIRING_CODE_LEN: usize = 8;

/// Longest PC name, in characters.
pub const MAX_DEVICE_NAME_CHARS: usize = 64;

const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A pairing code: 8 upper-case Crockford base-32 characters, valid 10
/// minutes, single use.
///
/// A secret: `Debug` and `Display` print `<redacted>`, the value is read only
/// through [`PairingCode::expose`], and the memory is zeroed on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingCode(String);

impl PairingCode {
    /// Parse the wire form (exactly 8 upper-case Crockford characters).
    pub fn parse(s: &str) -> Result<Self, FormatError> {
        if s.len() == PAIRING_CODE_LEN && s.bytes().all(|c| CROCKFORD.contains(&c)) {
            Ok(PairingCode(s.to_owned()))
        } else {
            Err(FormatError {
                kind: "PairingCode",
                expected: "8 upper-case Crockford base-32 characters",
            })
        }
    }

    /// Parse what the user typed: upper-cased, spaces and hyphens dropped.
    pub fn from_user_input(typed: &str) -> Result<Self, FormatError> {
        let mut cleaned: String = typed
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let code = PairingCode::parse(&cleaned);
        cleaned.zeroize();
        code
    }

    /// The code. Do not log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for PairingCode {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingCode(<redacted>)")
    }
}

impl fmt::Display for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl Serialize for PairingCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PairingCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut s = String::deserialize(deserializer)?;
        let code = PairingCode::parse(&s).map_err(serde::de::Error::custom);
        s.zeroize();
        code
    }
}

impl JsonSchema for PairingCode {
    fn schema_name() -> Cow<'static, str> {
        "PairingCode".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Pairing code: 8 upper-case Crockford base-32 characters. A secret; never log it.",
            "type": "string",
            "pattern": "^[0-9A-HJKMNP-TV-Z]{8}$",
            "format": "password",
            "writeOnly": true,
        })
    }
}

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

fn parse_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let b = s.as_bytes();
    if b.len() != 2 * N {
        return None;
    }
    let mut out = [0u8; N];
    for (i, pair) in b.chunks_exact(2).enumerate() {
        out[i] = hex_value(pair[0])? << 4 | hex_value(pair[1])?;
    }
    Some(out)
}

fn write_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    bytes.iter().try_for_each(|b| write!(f, "{b:02x}"))
}

/// Defines a fixed-size byte string written as lower-case hex.
macro_rules! hex_bytes {
    ($(#[$meta:meta])* $name:ident, $n:literal, $description:literal) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name([u8; $n]);

        impl $name {
            /// From the raw bytes.
            pub fn from_bytes(bytes: [u8; $n]) -> Self {
                $name(bytes)
            }

            /// The raw bytes.
            pub fn to_bytes(self) -> [u8; $n] {
                self.0
            }

            /// Parse lower-case hex.
            pub fn parse(s: &str) -> Result<Self, FormatError> {
                parse_hex::<$n>(s).map($name).ok_or(FormatError {
                    kind: stringify!($name),
                    expected: concat!(stringify!($n), " bytes as lower-case hex"),
                })
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write_hex(f, &self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({self})", stringify!($name))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let s = Cow::<str>::deserialize(deserializer)?;
                $name::parse(&s).map_err(serde::de::Error::custom)
            }
        }

        impl JsonSchema for $name {
            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({
                    "description": $description,
                    "type": "string",
                    "pattern": format!("^[0-9a-f]{{{}}}$", 2 * $n),
                })
            }
        }
    };
}

hex_bytes!(
    /// The device's Ed25519 public key.
    DevicePublicKey, 32,
    "The device's Ed25519 public key, 64 lower-case hex characters."
);
hex_bytes!(
    /// A hub challenge: 32 random bytes, single use, valid 60 s.
    Challenge, 32,
    "A hub challenge: 32 random bytes as 64 lower-case hex characters."
);
hex_bytes!(
    /// The device's Ed25519 signature over [`device_auth_message`].
    DeviceSignature, 64,
    "Ed25519 signature over the device-auth bytes, 128 lower-case hex characters."
);

fn put_str(out: &mut Vec<u8>, s: &str) {
    let len = u32::try_from(s.len()).expect("field longer than 4 GiB");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// The bytes the device signs to answer a challenge:
/// `str("refab.device_auth.v0") ‖ str(device_id) ‖ str(challenge)`, where
/// `str(s)` is the big-endian `u32` length of `s` followed by its UTF-8 bytes
/// and the challenge is its 64-character hex form.
pub fn device_auth_message(device_id: &DeviceId, challenge: &Challenge) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    put_str(&mut out, DEVICE_AUTH_TAG);
    put_str(&mut out, device_id.as_str());
    put_str(&mut out, &challenge.to_string());
    out
}

/// Why a device signature was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceAuthError {
    /// The public key is not a valid Ed25519 point, or is weak (small order).
    InvalidKey,
    /// The signature does not verify.
    BadSignature,
}

impl fmt::Display for DeviceAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DeviceAuthError::InvalidKey => "invalid device public key",
            DeviceAuthError::BadSignature => "device signature does not verify",
        })
    }
}

impl std::error::Error for DeviceAuthError {}

impl DevicePublicKey {
    /// Check that this is a usable Ed25519 key (a valid point, not weak).
    pub fn check(&self) -> Result<(), DeviceAuthError> {
        self.verifying_key().map(|_| ())
    }

    fn verifying_key(&self) -> Result<VerifyingKey, DeviceAuthError> {
        VerifyingKey::from_bytes(&self.0)
            .ok()
            .filter(|vk| !vk.is_weak())
            .ok_or(DeviceAuthError::InvalidKey)
    }

    /// The hub's check: `signature` is this key's strict Ed25519 signature
    /// over [`device_auth_message`] for `device_id` and `challenge`.
    pub fn verify_auth(
        &self,
        device_id: &DeviceId,
        challenge: &Challenge,
        signature: &DeviceSignature,
    ) -> Result<(), DeviceAuthError> {
        let key = self.verifying_key()?;
        let sig = Signature::from_bytes(&signature.0);
        key.verify_strict(&device_auth_message(device_id, challenge), &sig)
            .map_err(|_| DeviceAuthError::BadSignature)
    }
}

/// A PC name: 1 to [`MAX_DEVICE_NAME_CHARS`] characters.
fn device_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let name = String::deserialize(deserializer)?;
    if (1..=MAX_DEVICE_NAME_CHARS).contains(&name.chars().count()) {
        Ok(Some(name))
    } else {
        Err(serde::de::Error::custom("name must be 1 to 64 characters"))
    }
}

/// `POST /devices/pair` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PairRequest {
    /// The pairing code the user typed.
    pub code: PairingCode,
    /// The device's new public key.
    pub public_key: DevicePublicKey,
    /// The PC's name as shown in the app, 1 to 64 characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "device_name"
    )]
    #[schemars(length(min = 1, max = 64))]
    pub name: Option<String>,
}

/// `POST /devices/pair` answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PairResponse {
    /// The paired device.
    pub device_id: DeviceId,
    /// The approval-token key set to pin.
    pub token_keys: TokenKeySet,
}

/// `POST /devices/challenge` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChallengeRequest {
    /// The device asking.
    pub device_id: DeviceId,
}

/// `POST /devices/challenge` answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChallengeResponse {
    /// Single use, valid 60 s.
    pub challenge: Challenge,
}

/// `POST /devices/session` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionRequest {
    /// The device.
    pub device_id: DeviceId,
    /// The challenge it was given.
    pub challenge: Challenge,
    /// Its signature over [`device_auth_message`].
    pub signature: DeviceSignature,
}

/// `POST /devices/session` answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionResponse {
    /// Single use, valid 60 s, for one `/hub` upgrade. A secret.
    pub session_token: Secret,
}

/// Why a pairing or auth request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthErrorCode {
    /// The body did not parse.
    Malformed,
    /// The pairing code is unknown, expired or used (not told apart).
    InvalidCode,
    /// Too many attempts.
    RateLimited,
    /// The device is unknown or was revoked: pair again.
    Revoked,
    /// The challenge is unknown, expired, used or for another device.
    ChallengeInvalid,
    /// The signature does not verify.
    BadSignature,
}

/// The body of a `4xx` answer to a pairing or auth request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuthErrorBody {
    /// What went wrong.
    pub error: AuthErrorCode,
    /// Human-readable detail. Never holds a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    const DEV: &str = "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W";

    fn device() -> DeviceId {
        DeviceId::parse(DEV).unwrap()
    }

    /// Test-only key from a one-byte pattern. Never use it anywhere else.
    fn test_only_key(fill: u8) -> SigningKey {
        SigningKey::from_bytes(&[fill; 32])
    }

    #[test]
    fn pairing_code_form() {
        assert!(PairingCode::parse("7K3M9QXZ").is_ok());
        for bad in [
            "7K3M9QX",
            "7K3M9QXZ0",
            "7k3m9qxz",
            "7K3M9QXI",
            "7K3M9QXO",
            "7K3M-9QX",
        ] {
            assert!(PairingCode::parse(bad).is_err(), "{bad}");
        }
        let typed = PairingCode::from_user_input(" 7k3m-9qxz ").unwrap();
        assert_eq!(typed.expose(), "7K3M9QXZ");
        assert!(PairingCode::from_user_input("7k3m 9qx").is_err());
    }

    #[test]
    fn pairing_code_is_redacted() {
        let code = PairingCode::parse("7K3M9QXZ").unwrap();
        assert_eq!(format!("{code:?}"), "PairingCode(<redacted>)");
        assert_eq!(code.to_string(), "<redacted>");
        let request = PairRequest {
            code,
            public_key: DevicePublicKey::from_bytes([1; 32]),
            name: None,
        };
        assert!(!format!("{request:?}").contains("7K3M9QXZ"));
    }

    #[test]
    fn pair_request_round_trips() {
        let key = test_only_key(7).verifying_key().to_bytes();
        let value = json!({
            "code": "7K3M9QXZ",
            "public_key": DevicePublicKey::from_bytes(key).to_string(),
            "name": "Workshop PC",
        });
        let request: PairRequest = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(request.public_key.to_bytes(), key);
        assert_eq!(serde_json::to_value(&request).unwrap(), value);
        // Upper-case hex, a short key or a bad code fail to parse.
        let upper = value["public_key"].as_str().unwrap().to_uppercase();
        for bad in [
            json!({"code": "7K3M9QXZ", "public_key": upper}),
            json!({"code": "7K3M9QXZ", "public_key": "ab"}),
            json!({"code": "short", "public_key": value["public_key"]}),
        ] {
            assert!(
                serde_json::from_value::<PairRequest>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn device_auth_bytes_are_exact() {
        let challenge = Challenge::from_bytes([0xab; 32]);
        let bytes = device_auth_message(&device(), &challenge);
        let mut expected = Vec::new();
        expected.extend_from_slice(&20u32.to_be_bytes());
        expected.extend_from_slice(b"refab.device_auth.v0");
        expected.extend_from_slice(&30u32.to_be_bytes());
        expected.extend_from_slice(DEV.as_bytes());
        expected.extend_from_slice(&64u32.to_be_bytes());
        expected.extend_from_slice("ab".repeat(32).as_bytes());
        assert_eq!(bytes, expected);
    }

    #[test]
    fn device_signature_verifies_strictly() {
        let key = test_only_key(9);
        let public = DevicePublicKey::from_bytes(key.verifying_key().to_bytes());
        let challenge = Challenge::from_bytes([3; 32]);
        let sig = DeviceSignature::from_bytes(
            key.sign(&device_auth_message(&device(), &challenge))
                .to_bytes(),
        );
        assert_eq!(public.verify_auth(&device(), &challenge, &sig), Ok(()));
        // Another challenge, another device or another key fails.
        let other_challenge = Challenge::from_bytes([4; 32]);
        assert_eq!(
            public.verify_auth(&device(), &other_challenge, &sig),
            Err(DeviceAuthError::BadSignature)
        );
        let other_device = DeviceId::parse("dev_01JD7X8K3M5N6P7Q8R9S0T1V2X").unwrap();
        assert_eq!(
            public.verify_auth(&other_device, &challenge, &sig),
            Err(DeviceAuthError::BadSignature)
        );
        let other_key = DevicePublicKey::from_bytes(test_only_key(10).verifying_key().to_bytes());
        assert_eq!(
            other_key.verify_auth(&device(), &challenge, &sig),
            Err(DeviceAuthError::BadSignature)
        );
        // The identity point is weak and refused as a key.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        assert_eq!(
            DevicePublicKey::from_bytes(identity).check(),
            Err(DeviceAuthError::InvalidKey)
        );
    }

    #[test]
    fn session_token_is_redacted_and_errors_parse() {
        let answer: SessionResponse =
            serde_json::from_value(json!({"session_token": "s3cr3t-token"})).unwrap();
        assert!(!format!("{answer:?}").contains("s3cr3t"));
        assert_eq!(answer.session_token.expose(), "s3cr3t-token");
        for (wire, code) in [
            ("malformed", AuthErrorCode::Malformed),
            ("invalid_code", AuthErrorCode::InvalidCode),
            ("rate_limited", AuthErrorCode::RateLimited),
            ("revoked", AuthErrorCode::Revoked),
            ("challenge_invalid", AuthErrorCode::ChallengeInvalid),
            ("bad_signature", AuthErrorCode::BadSignature),
        ] {
            let body: AuthErrorBody = serde_json::from_value(json!({"error": wire})).unwrap();
            assert_eq!(body.error, code);
        }
        assert!(serde_json::from_value::<AuthErrorBody>(json!({"error": "nope"})).is_err());
    }
}
