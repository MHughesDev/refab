//! Checking a design document: the parse and schema stages of
//! `design-document.md`, "Checking and refusal", and the error each refusal
//! carries. The semantic checks (stage 3) and the kernel's (stage 4) are
//! the server's and the CAD worker's; their codes are listed here so every
//! reader shares one set.

use std::collections::HashSet;
use std::fmt;

use schemars::JsonSchema;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use super::prim::Name;
use super::types::DesignDocument;

/// The largest document, as UTF-8 JSON: 256 KiB.
pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024;

/// The deepest nesting of arrays and objects a document may have. A valid
/// document is far shallower (an expression 8 deep is about 30 levels); the
/// bound keeps every reader's parser inside its own limits.
pub const MAX_DEPTH: usize = 64;

/// At most this many errors are reported from the stage that failed.
pub const MAX_ERRORS: usize = 20;

/// Why a design document was refused (`design-document.md`, "Checking and
/// refusal"; `worker-protocol.md`, `design_invalid`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesignErrorCode {
    /// Parse or schema: not JSON, not an object, a duplicate key, or outside
    /// the JSON Schema.
    SchemaInvalid,
    /// A `schema_version` this reader does not know.
    UnsupportedVersion,
    /// Two sketches, references or features share an `id`.
    DuplicateId,
    /// A name that refers to nothing, or to a later feature.
    UnknownReference,
    /// A name that refers to the wrong kind of thing.
    WrongReferenceKind,
    /// An expression that divides by zero or is not finite.
    ExpressionInvalid,
    /// A value outside its bounds.
    ValueOutOfRange,
    /// A limit of "Limits" exceeded (the document's size included).
    LimitExceeded,
    /// The first feature that changes the part does not add to it.
    EmptyPart,
    /// Options that cannot be used together.
    ConflictingOptions,
    /// A JSON Patch revision that does not apply.
    PatchFailed,
    /// The kernel could not build a feature.
    GeometryFailed,
    /// A selector matched nothing.
    SelectionEmpty,
    /// A selector matched more than 500 edges or faces.
    SelectionTooLarge,
    /// A referenced model is not usable.
    ReferenceInvalid,
    /// The result is not 1 to 16 closed, valid solids.
    ResultNotSolid,
    /// The result is larger than 1000 mm on an axis.
    ResultTooLarge,
    /// A split needs more pieces than allowed.
    SplitImpossible,
    /// An `auto` split without a known build volume.
    SplitNoTarget,
}

/// One refusal: what failed and where.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DesignError {
    /// What failed.
    pub code: DesignErrorCode,
    /// A JSON Pointer into the document (`/features/3/radius`), `""` for the
    /// whole document.
    pub path: String,
    /// The feature it concerns, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<Name>,
    /// One plain sentence the Assistant can act on. Never echoes text from
    /// the document.
    pub message: String,
}

impl DesignError {
    fn whole(code: DesignErrorCode, message: &str) -> Self {
        Self {
            code,
            path: String::new(),
            feature_id: None,
            message: message.to_owned(),
        }
    }
}

/// `detail` of a worker's `design_invalid` error, and the body of a refused
/// revision: the errors of the stage that failed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DesignInvalid {
    /// 1 to 20 errors.
    pub errors: Vec<DesignError>,
}

impl fmt::Display for DesignInvalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("design document refused")?;
        for e in &self.errors {
            let code = serde_json::to_value(e.code).unwrap_or_default();
            write!(
                f,
                "; {} at {:?}: {}",
                code.as_str().unwrap_or("?"),
                e.path,
                e.message
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for DesignInvalid {}

impl From<DesignError> for DesignInvalid {
    fn from(error: DesignError) -> Self {
        Self {
            errors: vec![error],
        }
    }
}

/// Parses and checks a design document: the parse and schema stages.
///
/// Refuses (`schema_invalid` unless noted) anything that is not UTF-8 JSON;
/// a document over 256 KiB (`limit_exceeded`); anything but an object; a
/// duplicate key in any object; nesting deeper than [`MAX_DEPTH`]; a
/// `schema_version` other than 1 (`unsupported_version`); and anything
/// outside the JSON Schema. Each refusal names its path.
pub fn parse(bytes: &[u8]) -> Result<DesignDocument, DesignInvalid> {
    use DesignErrorCode::{LimitExceeded, SchemaInvalid, UnsupportedVersion};

    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(
            DesignError::whole(LimitExceeded, "The document is larger than 256 KiB.").into(),
        );
    }
    if std::str::from_utf8(bytes).is_err() {
        return Err(DesignError::whole(SchemaInvalid, "The document is not valid UTF-8.").into());
    }

    // Stage 1: JSON, an object, no duplicate keys, not too deep.
    let mut walk = Walk::default();
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let walked = WalkSeed(&mut walk)
        .deserialize(&mut deserializer)
        .and_then(|()| deserializer.end());
    if let Some(path) = walk.duplicate {
        return Err(at(SchemaInvalid, path, None, "This object repeats a key.").into());
    }
    if let Some(path) = walk.too_deep {
        return Err(at(
            SchemaInvalid,
            path,
            None,
            "The document is nested too deeply.",
        )
        .into());
    }
    if walked.is_err() {
        return Err(DesignError::whole(SchemaInvalid, "The document is not valid JSON.").into());
    }
    let raw: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|_| DesignError::whole(SchemaInvalid, "The document is not valid JSON."))?;
    let Some(object) = raw.as_object() else {
        return Err(
            DesignError::whole(SchemaInvalid, "The document must be a JSON object.").into(),
        );
    };

    // The version first, so a newer document is told apart from a broken one.
    if let Some(version) = object
        .get("schema_version")
        .and_then(serde_json::Value::as_f64)
        && version != 1.0
    {
        return Err(at(
            UnsupportedVersion,
            "/schema_version".into(),
            None,
            "This schema version is not supported; use schema_version 1.",
        )
        .into());
    }

    // Stage 2: the JSON Schema, through the types.
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let document: DesignDocument =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|e| schema_error(&e, &raw))?;
    Ok(document)
}

fn at(code: DesignErrorCode, path: String, feature_id: Option<Name>, message: &str) -> DesignError {
    DesignError {
        code,
        path,
        feature_id,
        message: message.to_owned(),
    }
}

/// A JSON Pointer segment (RFC 6901).
fn escape(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// Maps a serde error to a `schema_invalid` error with its path. The message
/// is chosen from fixed sentences, so it never repeats document text.
fn schema_error(
    error: &serde_path_to_error::Error<serde_json::Error>,
    raw: &serde_json::Value,
) -> DesignError {
    let mut path = String::new();
    for segment in error.path().iter() {
        match segment {
            serde_path_to_error::Segment::Seq { index } => {
                path.push('/');
                path.push_str(&index.to_string());
            }
            serde_path_to_error::Segment::Map { key } => {
                path.push('/');
                path.push_str(&escape(key));
            }
            serde_path_to_error::Segment::Enum { .. } | serde_path_to_error::Segment::Unknown => {}
        }
    }
    // serde's own text, without " at line N column M".
    let inner = error.inner().to_string();
    let text = inner
        .rsplit_once(" at line ")
        .map_or(inner.as_str(), |(t, _)| t);

    let message = if let Some(rest) = text.strip_prefix("missing field `") {
        // The field's name comes from the schema, not the document.
        let field = rest.split('`').next().unwrap_or("");
        format!("The required field `{field}` is missing.")
    } else if text.starts_with("unknown field") {
        // Point at the field itself: the first key the schema does not name.
        let allowed: Vec<&str> = text
            .split_once("expected")
            .map(|(_, list)| list.split('`').skip(1).step_by(2).collect())
            .unwrap_or_default();
        if let Some(field) = raw.pointer(&path).and_then(|v| unknown_field(v, &allowed)) {
            path.push_str(&field);
        }
        "This field is not allowed here.".to_owned()
    } else if text.starts_with("unknown variant") {
        "The value is not one of the allowed values.".to_owned()
    } else if text.starts_with("invalid type") {
        "The value has the wrong type.".to_owned()
    } else if text.starts_with("invalid length") {
        "The list has the wrong number of items.".to_owned()
    } else if text.contains("untagged enum Value") {
        "The value must be a number from -10000 to 10000, a parameter reference or an expression."
            .to_owned()
    } else if text.contains("untagged enum Count") {
        "The count must be a whole number from 2 to 100 or a parameter reference.".to_owned()
    } else if let Some(rule) = text.strip_prefix("must ") {
        // Our own validators' fixed sentences (prim.rs, types.rs).
        format!("The value must {rule}.")
    } else {
        "The value does not match the schema.".to_owned()
    };

    // The feature or sketch the error is in, by its ID if that is a name.
    let feature_id = path
        .strip_prefix("/features/")
        .and_then(|rest| rest.split('/').next())
        .and_then(|index| raw.pointer(&format!("/features/{index}/id")))
        .and_then(serde_json::Value::as_str)
        .and_then(Name::parse);

    DesignError {
        code: DesignErrorCode::SchemaInvalid,
        path,
        feature_id,
        message,
    }
}

/// Where, under `value`, the field serde refused is: serde reports the
/// innermost object it tracked (a feature, a shape) and the fields that
/// object type allows. The refused field is in the object, at or below
/// `value`, with the fewest keys outside `allowed`, preferring one that also
/// has allowed keys. Returns the pointer below `value`, or `None`.
fn unknown_field(value: &serde_json::Value, allowed: &[&str]) -> Option<String> {
    let mut best: Option<((bool, usize), String)> = None;
    let mut stack = vec![(String::new(), value)];
    while let Some((pointer, node)) = stack.pop() {
        match node {
            serde_json::Value::Object(object) => {
                let unknown: Vec<&String> = object
                    .keys()
                    .filter(|k| !allowed.contains(&k.as_str()) && *k != "type" && *k != "shape")
                    .collect();
                let known = object
                    .keys()
                    .filter(|k| allowed.contains(&k.as_str()))
                    .count();
                if let Some(first) = unknown.first() {
                    let score = (known == 0, unknown.len());
                    if best.as_ref().is_none_or(|(s, _)| score < *s) {
                        best = Some((score, format!("{pointer}/{}", escape(first))));
                    }
                }
                for (key, child) in object.iter().rev() {
                    stack.push((format!("{pointer}/{}", escape(key)), child));
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter().enumerate().rev() {
                    stack.push((format!("{pointer}/{index}"), child));
                }
            }
            _ => {}
        }
    }
    best.map(|(_, pointer)| pointer)
}

// ------------------------------------------------ duplicate keys and depth

/// What the first pass found.
#[derive(Default)]
struct Walk {
    path: Vec<String>,
    duplicate: Option<String>,
    too_deep: Option<String>,
}

impl Walk {
    fn pointer(&self) -> String {
        self.path
            .iter()
            .map(|s| format!("/{}", escape(s)))
            .collect()
    }
}

/// Walks a JSON value without keeping it, refusing duplicate keys and deep
/// nesting (serde_json keeps the last of two equal keys).
struct WalkSeed<'a>(&'a mut Walk);

impl<'de> DeserializeSeed<'de> for WalkSeed<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for WalkSeed<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        if self.0.path.len() >= MAX_DEPTH {
            self.0.too_deep = Some(self.0.pointer());
            return Err(de::Error::custom("too deep"));
        }
        let mut index = 0usize;
        loop {
            self.0.path.push(index.to_string());
            let more = seq.next_element_seed(WalkSeed(self.0))?;
            self.0.path.pop();
            if more.is_none() {
                return Ok(());
            }
            index += 1;
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        if self.0.path.len() >= MAX_DEPTH {
            self.0.too_deep = Some(self.0.pointer());
            return Err(de::Error::custom("too deep"));
        }
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key.clone()) {
                self.0.duplicate = Some(self.0.pointer());
                return Err(de::Error::custom("duplicate key"));
            }
            self.0.path.push(key);
            map.next_value_seed(WalkSeed(self.0))?;
            self.0.path.pop();
        }
        Ok(())
    }
}
