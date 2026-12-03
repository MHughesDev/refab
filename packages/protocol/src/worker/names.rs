//! The worker protocol's validated strings: the run ID, paths inside a run
//! folder, and the names of stages, outputs and warnings.

use std::borrow::Cow;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A string that did not have the required form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameError {
    /// The type that refused it.
    pub kind: &'static str,
    /// What the type expects.
    pub expected: &'static str,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}: expected {}", self.kind, self.expected)
    }
}

impl std::error::Error for NameError {}

/// Is `s` a 26-character upper-case Crockford base-32 ULID?
fn is_ulid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 26
        && (b'0'..=b'7').contains(&b[0])
        && b.iter()
            .all(|c| c.is_ascii_digit() || (c.is_ascii_uppercase() && !b"ILOU".contains(c)))
}

/// A path segment in a run folder: letters, digits, `.`, `_`, `-`, 1 to 128
/// characters, not starting or ending with a dot.
fn is_segment(s: &str) -> bool {
    let b = s.as_bytes();
    let plain = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-';
    (1..=128).contains(&b.len())
        && b.first().is_some_and(plain)
        && b.last().is_some_and(plain)
        && b.iter().all(|c| plain(c) || *c == b'.')
}

/// A snake_case word: a lower-case letter, then lower-case letters, digits
/// and `_`, 1 to 64 characters.
fn is_snake(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

macro_rules! name_type {
    (
        $(#[$meta:meta])*
        $name:ident, schema = $schema:literal, expected = $expected:literal,
        pattern = $pattern:expr, description = $description:literal, valid = $valid:expr
    ) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// The JSON Schema pattern.
            pub const PATTERN: &'static str = $pattern;

            /// Parse and validate.
            pub fn parse(s: &str) -> Result<Self, NameError> {
                let valid: fn(&str) -> bool = $valid;
                if valid(s) {
                    Ok(Self(s.to_owned()))
                } else {
                    Err(NameError { kind: stringify!($name), expected: $expected })
                }
            }

            /// The validated string.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::str::FromStr for $name {
            type Err = NameError;
            fn from_str(s: &str) -> Result<Self, NameError> {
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
                $schema.into()
            }
            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({
                    "description": $description,
                    "type": "string",
                    "pattern": Self::PATTERN,
                })
            }
        }
    };
}

name_type! {
    /// A worker run (`wrk_…`): one task on one set of inputs.
    RunId, schema = "WorkerRunId", expected = "\"wrk_\" followed by a ULID",
    pattern = "^wrk_[0-7][0-9A-HJKMNP-TV-Z]{25}$",
    description = "ID of a worker run: \"wrk_\" followed by a ULID.",
    valid = |s| s.strip_prefix("wrk_").is_some_and(is_ulid)
}

name_type! {
    /// A path inside the run folder (`in/document.json`, `out/part.stl`):
    /// relative, `/`-separated, 1 to 16 segments of letters, digits, `.`,
    /// `_` and `-`, none starting or ending with a dot. So never absolute,
    /// never a drive, never `..` or `.`, never a backslash.
    RunPath, schema = "WorkerRunPath",
    expected = "a relative path of 1 to 16 segments of A-Z a-z 0-9 . _ -, none starting or ending with a dot",
    pattern = "^[A-Za-z0-9_-]([A-Za-z0-9._-]{0,126}[A-Za-z0-9_-])?(/[A-Za-z0-9_-]([A-Za-z0-9._-]{0,126}[A-Za-z0-9_-])?){0,15}$",
    description = "A path inside the run folder: relative, /-separated, 1 to 16 segments of A-Z a-z 0-9 . _ -, none starting or ending with a dot.",
    valid = |s| {
        let segments: Vec<&str> = s.split('/').collect();
        segments.len() <= 16 && segments.iter().all(|seg| is_segment(seg))
    }
}

impl RunPath {
    /// Whether the path lies under the folder `dir` of the run folder
    /// (`in`, `out` or `tmp`).
    pub fn is_under(&self, dir: &str) -> bool {
        self.0
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

name_type! {
    /// A task's stage (`depth_maps`).
    StageName, schema = "WorkerStageName", expected = "a snake_case name of 1 to 64 characters",
    pattern = "^[a-z][a-z0-9_]{0,63}$",
    description = "A task's stage, e.g. depth_maps.",
    valid = is_snake
}

name_type! {
    /// A warning's code (`multiple_solids`).
    WarningCode, schema = "WorkerWarningCode", expected = "a snake_case name of 1 to 64 characters",
    pattern = "^[a-z][a-z0-9_]{0,63}$",
    description = "A warning's code, e.g. multiple_solids.",
    valid = is_snake
}

name_type! {
    /// An output's name, one the task lists (`stl`, `3mf`, `render_iso`,
    /// `piece_1`).
    OutputName, schema = "WorkerOutputName", expected = "1 to 64 of a-z 0-9 _, not starting with _",
    pattern = "^[a-z0-9][a-z0-9_]{0,63}$",
    description = "An output's name, one the task lists: stl, 3mf, render_iso, piece_1.",
    valid = |s| {
        let b = s.as_bytes();
        (1..=64).contains(&b.len())
            && b[0] != b'_'
            && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ULID: &str = "01JEZ3Q6V8C0000000000000W1";

    #[test]
    fn run_ids_need_their_prefix() {
        assert!(RunId::parse(&format!("wrk_{ULID}")).is_ok());
        assert!(RunId::parse(&format!("job_{ULID}")).is_err());
        assert!(RunId::parse(&format!("wrk_{}", ULID.to_lowercase())).is_err());
    }

    #[test]
    fn run_paths_stay_inside_the_run_folder() {
        for good in [
            "in/document.json",
            "out/part.stl",
            "in/photos/0001.jpg",
            "in/refs/scan_1.stl",
            "a",
        ] {
            assert!(RunPath::parse(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../secrets",
            "in/../../x",
            "in/./x",
            "in//x",
            "in/x/",
            "C:/x",
            "C:\\x",
            "in\\x",
            "\\\\server\\share",
            ".hidden",
            "in/x.",
            "in/x y",
            "in/é",
            "in/x\0",
            "~/x",
        ] {
            assert!(RunPath::parse(bad).is_err(), "{bad:?}");
        }
        let deep = vec!["a"; 17].join("/");
        assert!(RunPath::parse(&deep).is_err());
        assert!(RunPath::parse(&vec!["a"; 16].join("/")).is_ok());
        assert!(RunPath::parse(&"a".repeat(129)).is_err());
        assert!(RunPath::parse(&"a".repeat(128)).is_ok());
    }

    #[test]
    fn run_path_folders() {
        let path = RunPath::parse("out/part.stl").unwrap();
        assert!(path.is_under("out"));
        assert!(!path.is_under("in"));
        assert!(!RunPath::parse("outside/x").unwrap().is_under("out"));
        assert!(!RunPath::parse("out").unwrap().is_under("out"));
    }

    #[test]
    fn names() {
        assert!(StageName::parse("depth_maps").is_ok());
        assert!(StageName::parse("Depth").is_err());
        assert!(OutputName::parse("3mf").is_ok());
        assert!(OutputName::parse("render_iso").is_ok());
        assert!(OutputName::parse("_x").is_err());
        assert!(WarningCode::parse("multiple_solids").is_ok());
        assert!(WarningCode::parse("").is_err());
    }
}
