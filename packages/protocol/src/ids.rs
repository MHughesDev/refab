//! Validated string types: IDs, hashes, key IDs, driver names, G-code lines.
//!
//! Each type checks its form when parsed or deserialized, so a value of the
//! type is always well-formed. None of them is secret (see `secret.rs`).

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A string that did not have the required form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatError {
    /// The type that refused the value.
    pub kind: &'static str,
    /// What the type expects.
    pub expected: &'static str,
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}: expected {}", self.kind, self.expected)
    }
}

impl std::error::Error for FormatError {}

/// Is `s` a 26-character upper-case Crockford base-32 ULID?
fn is_ulid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 26
        && (b'0'..=b'7').contains(&b[0])
        && b.iter()
            .all(|c| c.is_ascii_digit() || (c.is_ascii_uppercase() && !b"ILOU".contains(c)))
}

const ULID_PATTERN: &str = "[0-7][0-9A-HJKMNP-TV-Z]{25}";

/// Defines a string newtype with a validator, serde and JSON Schema.
macro_rules! string_type {
    (
        $(#[$meta:meta])*
        $name:ident, schema = $schema_name:expr, expected = $expected:expr,
        pattern = $pattern:expr, description = $description:expr,
        valid = $valid:expr
    ) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Parse and validate.
            pub fn parse(s: &str) -> Result<Self, FormatError> {
                let valid: fn(&str) -> bool = $valid;
                if valid(s) {
                    Ok(Self(s.to_owned()))
                } else {
                    Err(FormatError { kind: stringify!($name), expected: $expected })
                }
            }

            /// The validated string.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// The JSON Schema `pattern` for this type.
            pub fn pattern() -> String {
                $pattern
            }
        }

        impl FromStr for $name {
            type Err = FormatError;
            fn from_str(s: &str) -> Result<Self, FormatError> {
                Self::parse(s)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({:?})", stringify!($name), self.0)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let s = Cow::<str>::deserialize(deserializer)?;
                Self::parse(&s).map_err(serde::de::Error::custom)
            }
        }

        impl JsonSchema for $name {
            fn schema_name() -> Cow<'static, str> {
                $schema_name.into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({
                    "description": $description,
                    "type": "string",
                    "pattern": Self::pattern(),
                })
            }
        }
    };
}

/// Defines an entity ID with a fixed three-letter prefix.
macro_rules! entity_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal, $what:literal) => {
        string_type! {
            $(#[$meta])*
            $name, schema = stringify!($name),
            expected = concat!("\"", $prefix, "_\" followed by a ULID"),
            pattern = format!("^{}_{}$", $prefix, ULID_PATTERN),
            description = concat!("ID of ", $what, ": \"", $prefix, "_\" followed by a ULID."),
            valid = |s| s.strip_prefix(concat!($prefix, "_")).is_some_and(is_ulid)
        }

        impl $name {
            /// The fixed prefix, without the underscore.
            pub const PREFIX: &'static str = $prefix;
        }
    };
}

entity_id!(
    /// An account (`acc_…`).
    AccountId, "acc", "an account"
);
entity_id!(
    /// A user (`usr_…`).
    UserId, "usr", "a user"
);
entity_id!(
    /// A paired bridge device (`dev_…`).
    DeviceId, "dev", "a paired bridge device"
);
entity_id!(
    /// A printer (`prn_…`).
    PrinterId, "prn", "a printer"
);
entity_id!(
    /// A print job (`job_…`).
    JobId, "job", "a print job"
);
entity_id!(
    /// An approval token (`tok_…`).
    TokenId, "tok", "an approval token"
);
entity_id!(
    /// An agent grant (`agt_…`), e.g. the Refab Assistant or an MCP client.
    AgentId, "agt", "an agent grant"
);

string_type! {
    /// A message ID: three lower-case letters, `_`, a ULID. Commands use
    /// `cmd`, `pong` uses `hub`, bridge messages use `evt`.
    MessageId, schema = "MessageId", expected = "a three-letter prefix, \"_\" and a ULID",
    pattern = format!("^[a-z]{{3}}_{ULID_PATTERN}$"),
    description = "Message ID: three lower-case letters, \"_\", a ULID (cmd_ for commands, evt_ for bridge messages, hub_ for pong).",
    valid = |s| {
        let b = s.as_bytes();
        b.len() == 30 && b[..3].iter().all(u8::is_ascii_lowercase) && b[3] == b'_' && is_ulid(&s[4..])
    }
}

string_type! {
    /// A SHA-256 digest as 64 lower-case hex characters.
    Sha256Hex, schema = "Sha256Hex", expected = "64 lower-case hex characters",
    pattern = "^[0-9a-f]{64}$".to_owned(),
    description = "SHA-256 digest, 64 lower-case hex characters.",
    valid = |s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

string_type! {
    /// The ID of an approval-token signing key.
    KeyId, schema = "KeyId", expected = "1 to 64 of A-Z a-z 0-9 . _ -",
    pattern = "^[A-Za-z0-9._-]{1,64}$".to_owned(),
    description = "ID of an approval-token signing key.",
    valid = |s| (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

string_type! {
    /// A printer driver module name, e.g. `marlin_usb` or `moonraker`.
    DriverName, schema = "DriverName", expected = "1 to 32 of a-z 0-9 _",
    pattern = "^[a-z0-9_]{1,32}$".to_owned(),
    description = "Printer driver module name, e.g. marlin_usb.",
    valid = |s| (1..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

string_type! {
    /// One line of raw G-code: no CR or LF, so a line cannot smuggle a
    /// second command past the bridge's scan.
    GcodeLine, schema = "GcodeLine", expected = "one line without CR or LF",
    pattern = "^[^\\r\\n]*$".to_owned(),
    description = "One line of raw G-code, without CR or LF.",
    valid = |s| !s.contains(['\r', '\n'])
}

#[cfg(test)]
mod tests {
    use super::*;

    const ULID: &str = "01JD7X8K3M5N6P7Q8R9S0T1V2W";

    #[test]
    fn entity_ids_need_their_prefix() {
        assert!(PrinterId::parse(&format!("prn_{ULID}")).is_ok());
        assert!(PrinterId::parse(&format!("job_{ULID}")).is_err());
        assert!(JobId::parse(&format!("job_{ULID}")).is_ok());
        assert!(PrinterId::parse("prn_").is_err());
        assert!(PrinterId::parse(&format!("prn_{}", ULID.to_lowercase())).is_err());
        assert!(PrinterId::parse(&format!("prn_8{}", &ULID[1..])).is_err());
        assert!(PrinterId::parse(&format!("prn_{}I", &ULID[..25])).is_err());
    }

    #[test]
    fn message_ids() {
        assert!(MessageId::parse(&format!("cmd_{ULID}")).is_ok());
        assert!(MessageId::parse(&format!("evt_{ULID}")).is_ok());
        assert!(MessageId::parse(&format!("CMD_{ULID}")).is_err());
        assert!(MessageId::parse(&format!("cm_{ULID}")).is_err());
    }

    #[test]
    fn hashes_and_names() {
        assert!(Sha256Hex::parse(&"ab".repeat(32)).is_ok());
        assert!(Sha256Hex::parse(&"AB".repeat(32)).is_err());
        assert!(Sha256Hex::parse(&"ab".repeat(31)).is_err());
        assert!(DriverName::parse("marlin_usb").is_ok());
        assert!(DriverName::parse("Marlin").is_err());
        assert!(KeyId::parse("cloud-2026.1").is_ok());
        assert!(KeyId::parse("").is_err());
    }

    #[test]
    fn gcode_line_refuses_line_breaks() {
        assert!(GcodeLine::parse("G28 X Y").is_ok());
        assert!(GcodeLine::parse("G28\nM500").is_err());
        assert!(GcodeLine::parse("G28\rM500").is_err());
        let json = serde_json::json!("M104 S200\nM500");
        assert!(serde_json::from_value::<GcodeLine>(json).is_err());
    }
}
