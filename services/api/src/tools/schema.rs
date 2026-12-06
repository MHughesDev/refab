//! The slice tools' JSON Schemas (mcp-tools spec, "Slice tools: schemas")
//! and the small validator `call` checks every input with.
//!
//! The schemas live in `schemas.json`, word for word as the spec writes
//! them; a test compares the two. Output schemas name shared definitions
//! with `$ref`; each tool's output schema carries the `$defs` it needs, so
//! it stands alone for an adapter.
//!
//! The validator covers exactly the keywords the schemas use: `type`,
//! `enum`, `const`, `properties`, `required`, `additionalProperties: false`,
//! `items`, `minItems`/`maxItems`, `minLength`/`maxLength`, `minimum`/`maximum`,
//! `exclusiveMinimum`, `minProperties`/`maxProperties`, `$ref` to
//! `#/$defs/…`, `not`, `oneOf` and `pattern` for entity IDs (`^xxx_` and a
//! ULID). Any other keyword or pattern is a bug, caught by
//! `every_schema_keyword_is_supported`.

use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::ids;

/// The ULID part of every ID pattern the schemas use.
const ULID_PATTERN: &str = "[0-7][0-9A-HJKMNP-TV-Z]{25}$";

/// Keywords that only describe and never constrain.
#[cfg(test)]
const ANNOTATIONS: &[&str] = &["description"];

/// Keywords the validator checks.
#[cfg(test)]
pub(crate) const SUPPORTED: &[&str] = &[
    "type",
    "enum",
    "const",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "minItems",
    "maxItems",
    "minLength",
    "maxLength",
    "minimum",
    "exclusiveMinimum",
    "maximum",
    "minProperties",
    "maxProperties",
    "$ref",
    "$defs",
    "not",
    "oneOf",
    "pattern",
];

/// `schemas.json`, parsed.
pub(crate) fn document() -> &'static Value {
    static DOC: OnceLock<Value> = OnceLock::new();
    DOC.get_or_init(|| {
        serde_json::from_str(include_str!("schemas.json")).expect("schemas.json is valid JSON")
    })
}

fn defs() -> &'static Map<String, Value> {
    document()["$defs"]
        .as_object()
        .expect("schemas.json has $defs")
}

/// A tool's input schema.
pub(crate) fn input(tool: &str) -> Value {
    document()["tools"][tool]["input"].clone()
}

/// A tool's output schema, with the shared definitions it refers to.
pub(crate) fn output(tool: &str) -> Value {
    let mut schema = document()["tools"][tool]["output"].clone();
    let mut used = Map::new();
    collect_refs(&schema, &mut used);
    if !used.is_empty()
        && let Some(obj) = schema.as_object_mut()
    {
        obj.insert("$defs".into(), Value::Object(used));
    }
    schema
}

fn collect_refs(schema: &Value, used: &mut Map<String, Value>) {
    match schema {
        Value::Object(obj) => {
            if let Some(name) = obj
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix("#/$defs/"))
                && !used.contains_key(name)
                && let Some(def) = defs().get(name)
            {
                used.insert(name.into(), def.clone());
                collect_refs(def, used);
            }
            obj.values().for_each(|v| collect_refs(v, used));
        }
        Value::Array(items) => items.iter().for_each(|v| collect_refs(v, used)),
        _ => {}
    }
}

/// Check `value` against `schema`. The error names the first place that
/// does not fit, e.g. `printer_id: must match ^prn_…`. It never echoes a
/// value.
pub(crate) fn validate(schema: &Value, value: &Value) -> Result<(), String> {
    let defs = schema
        .get("$defs")
        .and_then(Value::as_object)
        .unwrap_or_else(|| defs());
    check(schema, value, defs, "input")
}

fn type_matches(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        _ => false,
    }
}

/// The entity prefix of an ID pattern (`^prn_` and a ULID gives `prn`), the
/// only kind of pattern the schemas use.
fn id_prefix(pattern: &str) -> Option<&str> {
    pattern
        .strip_prefix('^')
        .and_then(|p| p.strip_suffix(ULID_PATTERN))
        .and_then(|p| p.strip_suffix('_'))
        .filter(|p| p.len() == 3 && p.bytes().all(|b| b.is_ascii_lowercase()))
}

fn pattern_matches(pattern: &str, s: &str) -> bool {
    id_prefix(pattern).is_some_and(|prefix| ids::is_id(s, prefix))
}

/// Is `pattern` one the validator understands?
#[cfg(test)]
pub(crate) fn pattern_supported(pattern: &str) -> bool {
    id_prefix(pattern).is_some()
}

fn check(schema: &Value, value: &Value, defs: &Map<String, Value>, at: &str) -> Result<(), String> {
    let Some(s) = schema.as_object() else {
        return Ok(());
    };
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        let def = r
            .strip_prefix("#/$defs/")
            .and_then(|name| defs.get(name))
            .ok_or_else(|| format!("{at}: unknown schema reference {r}"))?;
        check(def, value, defs, at)?;
    }
    if let Some(not) = s.get("not")
        && check(not, value, defs, at).is_ok()
    {
        return Err(format!("{at}: not allowed"));
    }
    if let Some(options) = s.get("oneOf").and_then(Value::as_array) {
        let matching = options
            .iter()
            .filter(|o| check(o, value, defs, at).is_ok())
            .count();
        if matching != 1 {
            let names: Vec<&str> = options
                .iter()
                .flat_map(|o| o["required"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect();
            return Err(if names.is_empty() {
                format!("{at}: must match exactly one of its alternatives")
            } else {
                format!("{at}: give exactly one of {}", names.join(", "))
            });
        }
    }
    if let Some(t) = s.get("type") {
        let ok = match t {
            Value::String(name) => type_matches(name, value),
            Value::Array(names) => names
                .iter()
                .filter_map(Value::as_str)
                .any(|n| type_matches(n, value)),
            _ => false,
        };
        if !ok {
            return Err(format!("{at}: must be of type {t}"));
        }
    }
    if let Some(options) = s.get("enum").and_then(Value::as_array)
        && !options.contains(value)
    {
        return Err(format!(
            "{at}: must be one of {}",
            Value::Array(options.clone())
        ));
    }
    if let Some(c) = s.get("const")
        && c != value
    {
        return Err(format!("{at}: must be {c}"));
    }
    if let Value::String(text) = value {
        let len = text.chars().count() as u64;
        if s.get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|m| len < m)
        {
            return Err(format!("{at}: too short"));
        }
        if s.get("maxLength")
            .and_then(Value::as_u64)
            .is_some_and(|m| len > m)
        {
            return Err(format!("{at}: too long"));
        }
        if let Some(p) = s.get("pattern").and_then(Value::as_str)
            && !pattern_matches(p, text)
        {
            return Err(format!("{at}: must match {p}"));
        }
    }
    if let Some(n) = value.as_f64() {
        if s.get("minimum")
            .and_then(Value::as_f64)
            .is_some_and(|m| n < m)
        {
            return Err(format!("{at}: must be at least {}", s["minimum"]));
        }
        if s.get("exclusiveMinimum")
            .and_then(Value::as_f64)
            .is_some_and(|m| n <= m)
        {
            return Err(format!("{at}: must be above {}", s["exclusiveMinimum"]));
        }
        if s.get("maximum")
            .and_then(Value::as_f64)
            .is_some_and(|m| n > m)
        {
            return Err(format!("{at}: must be at most {}", s["maximum"]));
        }
    }
    if let Value::Array(items) = value {
        let n = items.len() as u64;
        if s.get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|m| n < m)
        {
            return Err(format!("{at}: needs at least {} items", s["minItems"]));
        }
        if s.get("maxItems")
            .and_then(Value::as_u64)
            .is_some_and(|m| n > m)
        {
            return Err(format!("{at}: allows at most {} items", s["maxItems"]));
        }
    }
    if let Value::Array(items) = value
        && let Some(item_schema) = s.get("items")
    {
        for (i, item) in items.iter().enumerate() {
            check(item_schema, item, defs, &format!("{at}[{i}]"))?;
        }
    }
    if let Value::Object(obj) = value {
        let n = obj.len() as u64;
        if s.get("minProperties")
            .and_then(Value::as_u64)
            .is_some_and(|m| n < m)
        {
            return Err(format!(
                "{at}: needs at least {} entries",
                s["minProperties"]
            ));
        }
        if s.get("maxProperties")
            .and_then(Value::as_u64)
            .is_some_and(|m| n > m)
        {
            return Err(format!(
                "{at}: allows at most {} entries",
                s["maxProperties"]
            ));
        }
        let props = s.get("properties").and_then(Value::as_object);
        for key in s
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(k) = key.as_str()
                && !obj.contains_key(k)
            {
                return Err(format!("{at}: {k} is required"));
            }
        }
        for (k, v) in obj {
            match props.and_then(|p| p.get(k)) {
                Some(prop) => check(prop, v, defs, k)?,
                None if s.get("additionalProperties") == Some(&Value::Bool(false)) => {
                    return Err(format!("{at}: unknown field {}", printable(k)));
                }
                None => {}
            }
        }
    }
    Ok(())
}

/// A field name as it may appear in a message: short, plain characters.
fn printable(k: &str) -> String {
    let clean: String = k
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
        .take(64)
        .collect();
    if clean.is_empty() {
        "(unnamed)".into()
    } else {
        clean
    }
}

/// Every keyword used anywhere in `schema` (property names excluded).
#[cfg(test)]
pub(crate) fn keywords(schema: &Value, out: &mut Vec<String>) {
    if let Value::Object(obj) = schema {
        for (k, v) in obj {
            if !ANNOTATIONS.contains(&k.as_str()) {
                out.push(k.clone());
            }
            match k.as_str() {
                "properties" | "$defs" => {
                    if let Value::Object(props) = v {
                        props.values().for_each(|p| keywords(p, out));
                    }
                }
                "items" | "not" => keywords(v, out),
                "oneOf" => {
                    if let Value::Array(options) = v {
                        options.iter().for_each(|o| keywords(o, out));
                    }
                }
                _ => {}
            }
        }
    }
}
