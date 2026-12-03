//! Revisions (`design-document.md`, "Revisions", "Checking and refusal"):
//! a whole document, new parameter values, or a JSON Patch (RFC 6902) on
//! the base version's document; then the whole result checked as a new
//! document. Nothing here runs anything a document says: it is data.

use std::collections::HashSet;

use refab_protocol::design::{DesignError, DesignErrorCode, DesignInvalid, MAX_ERRORS};
use serde_json::{Map, Value};

/// One revision, against the base version's document.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A whole document.
    Document(Value),
    /// New values for existing parameters.
    Parameters(Map<String, Value>),
    /// A JSON Patch.
    Patch(Vec<Value>),
}

impl Change {
    /// `document`, `parameters` or `patch`.
    pub fn kind(&self) -> &'static str {
        match self {
            Change::Document(_) => "document",
            Change::Parameters(_) => "parameters",
            Change::Patch(_) => "patch",
        }
    }
}

fn error(code: DesignErrorCode, path: impl Into<String>, message: &str) -> DesignInvalid {
    DesignError {
        code,
        path: path.into(),
        feature_id: None,
        message: message.to_owned(),
    }
    .into()
}

/// Escape one JSON Pointer segment.
fn segment(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

/// Apply `change` to `base` (none before the first version). A parameter
/// that does not exist is `unknown_reference`; a patch that does not apply
/// is `patch_failed`.
pub fn apply(base: Option<&Value>, change: &Change) -> Result<Value, DesignInvalid> {
    match change {
        Change::Document(doc) => Ok(doc.clone()),
        Change::Parameters(values) => {
            let mut doc = base.cloned().unwrap_or(Value::Null);
            for (name, value) in values {
                let path = format!("/parameters/{}", segment(name));
                let Some(param) = doc.pointer_mut(&path).and_then(Value::as_object_mut) else {
                    return Err(error(
                        DesignErrorCode::UnknownReference,
                        path,
                        "There is no parameter with this name in the latest version.",
                    ));
                };
                if !value.is_number() {
                    return Err(error(
                        DesignErrorCode::SchemaInvalid,
                        format!("{path}/value"),
                        "A parameter's new value must be a number.",
                    ));
                }
                param.insert("value".into(), value.clone());
            }
            Ok(doc)
        }
        Change::Patch(ops) => {
            let mut doc = base.cloned().unwrap_or(Value::Null);
            for (i, op) in ops.iter().enumerate() {
                apply_op(&mut doc, op).map_err(|message| {
                    error(DesignErrorCode::PatchFailed, format!("/patch/{i}"), message)
                })?;
            }
            Ok(doc)
        }
    }
}

/// Parse a JSON Pointer into its segments.
fn parse_pointer(p: &str) -> Result<Vec<String>, &'static str> {
    if p.is_empty() {
        return Ok(Vec::new());
    }
    let Some(rest) = p.strip_prefix('/') else {
        return Err("A patch path must be empty or start with /.");
    };
    Ok(rest
        .split('/')
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect())
}

fn get<'a>(doc: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(doc, |v, s| match v {
        Value::Object(m) => m.get(s),
        Value::Array(a) => s.parse::<usize>().ok().and_then(|i| a.get(i)),
        _ => None,
    })
}

fn get_mut<'a>(doc: &'a mut Value, path: &[String]) -> Option<&'a mut Value> {
    path.iter().try_fold(doc, |v, s| match v {
        Value::Object(m) => m.get_mut(s),
        Value::Array(a) => s.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
        _ => None,
    })
}

fn index(s: &str, len: usize, append: bool) -> Option<usize> {
    if append && s == "-" {
        return Some(len);
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    let i = s.parse::<usize>().ok()?;
    let max = if append { len } else { len.saturating_sub(1) };
    (i <= max && (append || len > 0)).then_some(i)
}

fn add(doc: &mut Value, path: &[String], value: Value) -> Result<(), &'static str> {
    let Some((last, parent)) = path.split_last() else {
        *doc = value;
        return Ok(());
    };
    match get_mut(doc, parent) {
        Some(Value::Object(m)) => {
            m.insert(last.clone(), value);
            Ok(())
        }
        Some(Value::Array(a)) => {
            let i = index(last, a.len(), true).ok_or("The array index does not exist.")?;
            a.insert(i, value);
            Ok(())
        }
        _ => Err("The path's parent does not exist."),
    }
}

fn remove(doc: &mut Value, path: &[String]) -> Result<Value, &'static str> {
    let Some((last, parent)) = path.split_last() else {
        return Err("The whole document cannot be removed.");
    };
    match get_mut(doc, parent) {
        Some(Value::Object(m)) => m.remove(last).ok_or("The path does not exist."),
        Some(Value::Array(a)) => {
            let i = index(last, a.len(), false).ok_or("The array index does not exist.")?;
            Ok(a.remove(i))
        }
        _ => Err("The path does not exist."),
    }
}

/// Apply one RFC 6902 operation.
fn apply_op(doc: &mut Value, op: &Value) -> Result<(), &'static str> {
    let name = op["op"].as_str().ok_or("An operation needs op.")?;
    let path = parse_pointer(op["path"].as_str().ok_or("An operation needs path.")?)?;
    let from = || -> Result<Vec<String>, &'static str> {
        parse_pointer(op["from"].as_str().ok_or("This operation needs from.")?)
    };
    let value = || {
        op.get("value")
            .cloned()
            .ok_or("This operation needs value.")
    };
    match name {
        "add" => add(doc, &path, value()?),
        "remove" => remove(doc, &path).map(|_| ()),
        "replace" => {
            let v = value()?;
            let target = get_mut(doc, &path).ok_or("The path does not exist.")?;
            *target = v;
            Ok(())
        }
        "move" => {
            let from = from()?;
            if path.len() > from.len() && path[..from.len()] == from[..] {
                return Err("A value cannot be moved into itself.");
            }
            let v = remove(doc, &from)?;
            add(doc, &path, v)
        }
        "copy" => {
            let v = get(doc, &from()?)
                .cloned()
                .ok_or("The from path does not exist.")?;
            add(doc, &path, v)
        }
        "test" => {
            let want = value()?;
            match get(doc, &path) {
                Some(v) if *v == want => Ok(()),
                _ => Err("The test failed."),
            }
        }
        _ => Err("Unknown operation."),
    }
}

/// What the design has, for checking a document's references.
#[derive(Clone, Copy, Debug, Default)]
pub struct Has {
    /// A cleaned scan.
    pub scan: bool,
    /// An uploaded model it started from.
    pub model: bool,
}

/// Check a whole document: the parse and schema stages
/// (`refab_protocol::design::parse`), then the server's semantic checks.
/// `file_ok` says whether a `fil_…` reference is a model file on this
/// install.
pub fn check(
    doc: &Value,
    has: Has,
    file_ok: &dyn Fn(&str) -> bool,
) -> Result<Vec<u8>, DesignInvalid> {
    let bytes = serde_json::to_vec(doc).map_err(|_| {
        error(
            DesignErrorCode::SchemaInvalid,
            "",
            "The document is not valid JSON.",
        )
    })?;
    refab_protocol::design::parse(&bytes)?;
    let errors = semantics(doc, has, file_ok);
    if errors.is_empty() {
        Ok(bytes)
    } else {
        Err(DesignInvalid { errors })
    }
}

fn at(code: DesignErrorCode, path: String, feature_id: Option<&str>, message: &str) -> DesignError {
    DesignError {
        code,
        path,
        feature_id: feature_id.and_then(refab_protocol::design::Name::parse),
        message: message.to_owned(),
    }
}

/// The semantic checks the server makes before storing a document (stage
/// 3, the ones that need no geometry): IDs unique, every parameter a
/// value names exists, a parameter's value within its bounds, and each
/// reference's source something this design has. The CAD worker checks
/// the document again, with the rest (`design-document.md`).
fn semantics(doc: &Value, has: Has, file_ok: &dyn Fn(&str) -> bool) -> Vec<DesignError> {
    use DesignErrorCode::{DuplicateId, UnknownReference, ValueOutOfRange};
    let mut errors = Vec::new();
    let params = doc["parameters"].as_object().cloned().unwrap_or_default();

    for (name, p) in &params {
        let v = p["value"].as_f64();
        let below = p["min"].as_f64().zip(v).is_some_and(|(min, v)| v < min);
        let above = p["max"].as_f64().zip(v).is_some_and(|(max, v)| v > max);
        if below || above {
            errors.push(at(
                ValueOutOfRange,
                format!("/parameters/{}/value", segment(name)),
                None,
                "The parameter's value is outside its min and max.",
            ));
        }
    }

    let mut seen = HashSet::new();
    for list in ["references", "sketches", "features"] {
        for (i, item) in doc[list].as_array().into_iter().flatten().enumerate() {
            if let Some(id) = item["id"].as_str()
                && !seen.insert(id.to_owned())
            {
                errors.push(at(
                    DuplicateId,
                    format!("/{list}/{i}/id"),
                    (list == "features").then_some(id),
                    "Another sketch, reference or feature has this id.",
                ));
            }
        }
    }

    for (i, r) in doc["references"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let ok = match r["source"].as_str() {
            Some("design_scan") => has.scan,
            Some("design_model") => has.model,
            Some(id) => file_ok(id),
            None => true,
        };
        if !ok {
            errors.push(at(
                UnknownReference,
                format!("/references/{i}/source"),
                None,
                "This design has no such scan, model or file.",
            ));
        }
    }

    // Every {"param": name} anywhere names a parameter.
    fn walk(
        v: &Value,
        path: &mut String,
        params: &Map<String, Value>,
        feature: Option<&str>,
        errors: &mut Vec<DesignError>,
    ) {
        match v {
            Value::Object(m) => {
                if m.len() == 1
                    && let Some(Value::String(name)) = m.get("param")
                    && !params.contains_key(name)
                {
                    errors.push(at(
                        UnknownReference,
                        path.clone(),
                        feature,
                        "This refers to a parameter that does not exist.",
                    ));
                }
                for (k, child) in m {
                    let len = path.len();
                    path.push('/');
                    path.push_str(&segment(k));
                    walk(child, path, params, feature, errors);
                    path.truncate(len);
                }
            }
            Value::Array(a) => {
                for (i, child) in a.iter().enumerate() {
                    let len = path.len();
                    path.push_str(&format!("/{i}"));
                    walk(child, path, params, feature, errors);
                    path.truncate(len);
                }
            }
            _ => {}
        }
    }
    for list in ["sketches", "features"] {
        for (i, item) in doc[list].as_array().into_iter().flatten().enumerate() {
            let mut path = format!("/{list}/{i}");
            let feature = (list == "features").then(|| item["id"].as_str()).flatten();
            walk(item, &mut path, &params, feature, &mut errors);
        }
    }
    if let Some(split) = doc.get("split") {
        walk(split, &mut "/split".to_owned(), &params, None, &mut errors);
    }

    errors.truncate(MAX_ERRORS);
    errors
}

/// Is this a mesh-only document: one `import` of a mesh in `add` mode (a
/// scan or model printed as it is)?
pub fn mesh_only(doc: &Value) -> bool {
    let features = doc["features"].as_array().map_or(&[][..], Vec::as_slice);
    matches!(features, [f] if f["type"] == "import")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn json_patch_operations() {
        let base = json!({"a": {"b": 1}, "list": [1, 2, 3]});
        let ops = vec![
            json!({"op": "test", "path": "/a/b", "value": 1}),
            json!({"op": "replace", "path": "/a/b", "value": 2}),
            json!({"op": "add", "path": "/list/-", "value": 4}),
            json!({"op": "add", "path": "/list/0", "value": 0}),
            json!({"op": "remove", "path": "/list/1"}),
            json!({"op": "copy", "from": "/a", "path": "/c"}),
            json!({"op": "move", "from": "/c/b", "path": "/d"}),
        ];
        let out = apply(Some(&base), &Change::Patch(ops)).unwrap();
        assert_eq!(
            out,
            json!({"a": {"b": 2}, "list": [0, 2, 3, 4], "c": {}, "d": 2})
        );
    }

    #[test]
    fn failed_patch_is_patch_failed() {
        let base = json!({"a": 1});
        for op in [
            json!({"op": "test", "path": "/a", "value": 2}),
            json!({"op": "replace", "path": "/missing", "value": 2}),
            json!({"op": "remove", "path": "/x/y"}),
            json!({"op": "add", "path": "/list/5", "value": 1}),
        ] {
            let e = apply(Some(&base), &Change::Patch(vec![op])).unwrap_err();
            assert_eq!(e.errors[0].code, DesignErrorCode::PatchFailed);
        }
    }

    #[test]
    fn unknown_parameter_is_unknown_reference() {
        let base = json!({"parameters": {"w": {"value": 10, "unit": "mm"}}});
        let mut p = Map::new();
        p.insert("w".into(), json!(12));
        let out = apply(Some(&base), &Change::Parameters(p.clone())).unwrap();
        assert_eq!(out["parameters"]["w"]["value"], 12);
        p.insert("nope".into(), json!(1));
        let e = apply(Some(&base), &Change::Parameters(p)).unwrap_err();
        assert_eq!(e.errors[0].code, DesignErrorCode::UnknownReference);
    }
}
