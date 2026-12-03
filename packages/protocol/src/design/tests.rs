//! The design document against its spec: the exported JSON Schema equals
//! the spec's (normalised), the spec's examples parse and round-trip, and
//! every case of `testdata/cases.json` is accepted or refused with its code.
//! The Python tests (`services/workers/tests/test_protocol_design.py`) run
//! the same cases against the pydantic models and the spec's JSON Schema.

use serde_json::{Map, Value as Json, json};

use super::*;

const SPEC: &str = include_str!("../../../../docs/specs/design-document.md");
const CASES: &str = include_str!("testdata/cases.json");

/// The text of the first ```json fence after `heading` in the spec.
pub(super) fn spec_fence_text(heading: &str) -> &'static str {
    let start = SPEC
        .find(heading)
        .unwrap_or_else(|| panic!("{heading} not in the spec"));
    let rest = &SPEC[start..];
    let open = rest.find("```json\n").expect("a json fence") + "```json\n".len();
    let close = rest[open..].find("\n```").expect("a closed fence");
    &rest[open..open + close]
}

/// The first ```json fence after `heading` in the spec, parsed.
fn spec_fence(heading: &str) -> Json {
    serde_json::from_str(spec_fence_text(heading)).expect("the fence is JSON")
}

pub(super) fn spec_schema() -> Json {
    spec_fence("## JSON Schema")
}

pub(super) fn l_bracket() -> Json {
    spec_fence("### L-bracket")
}

pub(super) fn knob() -> Json {
    spec_fence("### Knob")
}

// ------------------------------------------------------------ normalising

/// The schema in a canonical form, so two schemas that accept the same
/// documents by the same rules compare equal: every `$ref` inlined except
/// to `Value` (recursive), definition names without the `Design` prefix the
/// bundle needs, annotations dropped, `oneOf` of constants as one `enum`,
/// `type` dropped beside `const` and `enum`, sets sorted, numbers as floats.
pub(super) fn normalize(node: &Json, defs: &Map<String, Json>) -> Json {
    match node {
        Json::Object(object) => {
            if let Some(Json::String(reference)) = object.get("$ref") {
                let name = reference.rsplit('/').next().unwrap_or_default();
                let canonical = name.strip_prefix("Design").unwrap_or(name);
                if canonical == "Value" {
                    return json!({ "$ref": "Value" });
                }
                let target = defs
                    .get(name)
                    .unwrap_or_else(|| panic!("no definition {name}"));
                return normalize(target, defs);
            }
            if let Some(Json::Array(all)) = object.get("allOf")
                && all.len() == 1
                && object.keys().all(|k| k == "allOf" || is_annotation(k))
            {
                return normalize(&all[0], defs);
            }
            let mut out = Map::new();
            for (key, value) in object {
                if is_annotation(key) || key == "$defs" || key == "definitions" {
                    continue;
                }
                let value = match key.as_str() {
                    "properties" => Json::Object(
                        value
                            .as_object()
                            .expect("properties is an object")
                            .iter()
                            .map(|(k, v)| (k.clone(), normalize(v, defs)))
                            .collect(),
                    ),
                    "items"
                    | "additionalProperties"
                    | "propertyNames"
                    | "if"
                    | "then"
                    | "else"
                    | "not" => normalize(value, defs),
                    "oneOf" | "anyOf" | "allOf" => Json::Array(
                        value
                            .as_array()
                            .expect("an array")
                            .iter()
                            .map(|v| normalize(v, defs))
                            .collect(),
                    ),
                    "required" | "enum" => {
                        let mut items = value.as_array().expect("an array").clone();
                        items.sort_by_key(|v| v.to_string());
                        Json::Array(items)
                    }
                    _ => numbers_as_floats(value),
                };
                out.insert(key.clone(), value);
            }
            // `oneOf` of constants is an enum.
            if let Some(Json::Array(branches)) = out.get("oneOf")
                && branches.iter().all(|b| {
                    b.as_object()
                        .is_some_and(|o| o.len() == 1 && o.contains_key("const"))
                })
            {
                let mut values: Vec<Json> = branches.iter().map(|b| b["const"].clone()).collect();
                values.sort_by_key(|v| v.to_string());
                out.remove("oneOf");
                out.insert("enum".into(), Json::Array(values));
            }
            if out.contains_key("const") || out.contains_key("enum") {
                out.remove("type");
            }
            Json::Object(out)
        }
        other => numbers_as_floats(other),
    }
}

fn is_annotation(key: &str) -> bool {
    matches!(
        key,
        "$schema" | "$id" | "title" | "description" | "default" | "examples" | "format"
    )
}

fn numbers_as_floats(value: &Json) -> Json {
    match value {
        Json::Number(n) => json!(n.as_f64().expect("a finite number")),
        Json::Array(items) => Json::Array(items.iter().map(numbers_as_floats).collect()),
        Json::Object(o) => Json::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), numbers_as_floats(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The root and the `Value` definition, normalised.
fn canonical(schema: &Json) -> (Json, Json) {
    let defs = schema
        .get("$defs")
        .or_else(|| schema.get("definitions"))
        .and_then(Json::as_object)
        .cloned()
        .unwrap_or_default();
    let value = defs
        .get("Value")
        .or_else(|| defs.get("DesignValue"))
        .expect("a Value definition");
    (normalize(schema, &defs), normalize(value, &defs))
}

#[test]
fn exported_schema_equals_the_spec() {
    let (spec_root, spec_value) = canonical(&spec_schema());
    let (our_root, our_value) = canonical(&schema());
    assert_eq!(
        our_value,
        spec_value,
        "Value differs:\nours {}\nspec {}",
        serde_json::to_string_pretty(&our_value).unwrap(),
        serde_json::to_string_pretty(&spec_value).unwrap()
    );
    if our_root != spec_root {
        let ours = serde_json::to_string_pretty(&our_root).unwrap();
        let spec = serde_json::to_string_pretty(&spec_root).unwrap();
        std::fs::write(std::env::temp_dir().join("design-ours.json"), &ours).unwrap();
        std::fs::write(std::env::temp_dir().join("design-spec.json"), &spec).unwrap();
        panic!(
            "the exported schema differs from the spec's; see design-ours.json and design-spec.json in the temp folder"
        );
    }
}

/// The comparison is not vacuous: a one-keyword change to the spec's schema
/// at any depth is seen.
#[test]
fn normalising_keeps_every_rule() {
    let (spec_root, spec_value) = canonical(&spec_schema());
    let mutations: [(&str, Json); 6] = [
        ("/properties/features/maxItems", json!(201)),
        ("/$defs/Name/pattern", json!("^[a-z]+$")),
        ("/$defs/Split/else", json!(true)),
        ("/$defs/EdgeSelector/minProperties", json!(0)),
        ("/$defs/Number/maximum", json!(10001)),
        (
            "/$defs/Reference/properties/source/oneOf/0/enum/1",
            json!("design_mesh"),
        ),
    ];
    for (pointer, replacement) in mutations {
        let mut changed = spec_schema();
        *changed
            .pointer_mut(pointer)
            .unwrap_or_else(|| panic!("{pointer}")) = replacement;
        assert_ne!(
            canonical(&changed),
            (spec_root.clone(), spec_value.clone()),
            "{pointer}"
        );
    }
}

// ----------------------------------------------------------------- cases

/// `{"$text": [s, n]}`, `{"$list": [x, n]}` and `{"$object": [prefix, n, x]}`,
/// expanded.
fn expand(value: &Json) -> Json {
    match value {
        Json::Object(o) if o.len() == 1 && o.contains_key("$text") => {
            let args = o["$text"].as_array().expect("[s, n]");
            let n = args[1].as_u64().expect("n") as usize;
            Json::String(args[0].as_str().expect("s").repeat(n))
        }
        Json::Object(o) if o.len() == 1 && o.contains_key("$list") => {
            let args = o["$list"].as_array().expect("[x, n]");
            let n = args[1].as_u64().expect("n") as usize;
            Json::Array(vec![expand(&args[0]); n])
        }
        Json::Object(o) if o.len() == 1 && o.contains_key("$object") => {
            let args = o["$object"].as_array().expect("[prefix, n, x]");
            let prefix = args[0].as_str().expect("prefix");
            let n = args[1].as_u64().expect("n");
            Json::Object(
                (0..n)
                    .map(|i| (format!("{prefix}{i}"), expand(&args[2])))
                    .collect(),
            )
        }
        Json::Object(o) => Json::Object(o.iter().map(|(k, v)| (k.clone(), expand(v))).collect()),
        Json::Array(items) => Json::Array(items.iter().map(expand).collect()),
        other => other.clone(),
    }
}

/// The JSON Patch operations the cases use: `add`, `replace`, `remove`.
fn apply(document: &mut Json, op: &Json) {
    let path = op["path"].as_str().expect("path");
    let (parent, last) = path.rsplit_once('/').expect("a pointer below the root");
    let last = last.replace("~1", "/").replace("~0", "~");
    let parent = document
        .pointer_mut(parent)
        .unwrap_or_else(|| panic!("no {parent}"));
    match (op["op"].as_str().expect("op"), parent) {
        ("add" | "replace", Json::Object(o)) => {
            o.insert(last, expand(&op["value"]));
        }
        ("remove", Json::Object(o)) => {
            o.remove(&last).unwrap_or_else(|| panic!("no {path}"));
        }
        ("add", Json::Array(a)) if last == "-" => a.push(expand(&op["value"])),
        ("add", Json::Array(a)) => a.insert(last.parse().expect("index"), expand(&op["value"])),
        ("replace", Json::Array(a)) => {
            a[last.parse::<usize>().expect("index")] = expand(&op["value"])
        }
        ("remove", Json::Array(a)) => {
            a.remove(last.parse().expect("index"));
        }
        (op, _) => panic!("unsupported op {op} at {path}"),
    }
}

struct Case {
    name: String,
    bytes: Vec<u8>,
    expect: Option<(String, String)>,
}

fn cases() -> Vec<Case> {
    let file: Json = serde_json::from_str(CASES).expect("cases.json is JSON");
    let bases = &file["bases"];
    file["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|case| {
            let name = case["name"].as_str().expect("name").to_owned();
            let bytes = if let Some(text) = case.get("text") {
                text.as_str().expect("text").as_bytes().to_vec()
            } else {
                let base = case["base"].as_str().expect("base");
                let mut document = match base {
                    "l_bracket" => l_bracket(),
                    "knob" => knob(),
                    other => bases[other].clone(),
                };
                for op in case["ops"].as_array().expect("ops") {
                    apply(&mut document, op);
                }
                serde_json::to_vec(&document).unwrap()
            };
            let expect = case["expect"].as_object().map(|e| {
                (
                    e["code"].as_str().unwrap().to_owned(),
                    e["path"].as_str().unwrap().to_owned(),
                )
            });
            Case {
                name,
                bytes,
                expect,
            }
        })
        .collect()
}

fn code_name(code: DesignErrorCode) -> String {
    serde_json::to_value(code)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

/// Every case of `testdata/cases.json`: accepted, or refused with its code
/// at (or under) its path, with a message that repeats no document text.
#[test]
fn cases_are_accepted_or_refused_with_their_code() {
    let mut failures = Vec::new();
    for case in cases() {
        match (parse(&case.bytes), &case.expect) {
            (Ok(_), None) => {}
            (Ok(_), Some((code, _))) => {
                failures.push(format!("{}: accepted, expected {code}", case.name))
            }
            (Err(e), None) => failures.push(format!("{}: refused: {e}", case.name)),
            (Err(e), Some((code, path))) => {
                assert_eq!(e.errors.len(), 1, "{}", case.name);
                let error = &e.errors[0];
                if code_name(error.code) != *code || !error.path.starts_with(path.as_str()) {
                    failures.push(format!(
                        "{}: got {e}, expected {code} at {path:?}",
                        case.name
                    ));
                }
                for word in [
                    "colour",
                    "loft",
                    "eval",
                    "import os",
                    "glue",
                    "ellipse",
                    "C:",
                    "https",
                    "formula",
                    "script",
                    "Width",
                ] {
                    assert!(
                        !error.message.contains(word),
                        "{}: {}",
                        case.name,
                        error.message
                    );
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Every accepted case round-trips: the document serializes back to the
/// same JSON (numbers compared as numbers), and parses again to itself.
#[test]
fn accepted_cases_round_trip() {
    for case in cases().into_iter().filter(|c| c.expect.is_none()) {
        let document = parse(&case.bytes).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let text = serde_json::to_vec(&document).unwrap();
        let again = parse(&text).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        assert_eq!(again, document, "{}", case.name);
        let input: Json = serde_json::from_slice(&case.bytes).unwrap();
        let output: Json = serde_json::from_slice(&text).unwrap();
        assert_eq!(
            numbers_as_floats(&output),
            numbers_as_floats(&input),
            "{}",
            case.name
        );
    }
}

#[test]
fn the_spec_examples_parse() {
    for heading in ["### L-bracket", "### Knob"] {
        let text = spec_fence_text(heading);
        let document = parse(text.as_bytes()).expect("the example parses");
        assert_eq!(
            serde_json::to_value(&document).unwrap(),
            spec_fence(heading)
        );
    }
    let bracket = parse(spec_fence_text("### L-bracket").as_bytes()).unwrap();
    assert_eq!(bracket.name.as_str(), "L-bracket");
    assert_eq!(bracket.features.len(), 5);
    let parameters = bracket.parameters.as_ref().unwrap();
    // Document order is kept: key dimensions are listed in it.
    let names: Vec<&str> = parameters
        .entries()
        .iter()
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "width",
            "depth",
            "height",
            "thickness",
            "hole_d",
            "hole_inset",
            "inner_fillet"
        ]
    );
    assert!(matches!(&bracket.features[3], Feature::Hole(h) if h.depth == HoleDepth::Through));
}

#[test]
fn every_feature_type_and_shape_is_in_the_cases() {
    let file: Json = serde_json::from_str(CASES).unwrap();
    let all: DesignDocument = serde_json::from_value(file["bases"]["all"].clone()).unwrap();
    let types: Vec<String> = all
        .features
        .iter()
        .map(|f| {
            serde_json::to_value(f).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    let spec = spec_schema();
    let spec_types: Vec<&str> = spec["$defs"]["Feature"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["properties"]["type"]["const"].as_str().unwrap())
        .collect();
    for t in &spec_types {
        assert!(types.iter().any(|x| x == t), "no {t} feature in the cases");
    }
    let shapes: Vec<String> = all.sketches.as_ref().unwrap()[0]
        .shapes
        .iter()
        .map(|s| {
            serde_json::to_value(s).unwrap()["shape"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        shapes,
        ["rectangle", "circle", "slot", "regular_polygon", "polygon"]
    );
}

#[test]
fn oversized_and_non_utf8_documents_are_refused() {
    let mut document = l_bracket();
    document.as_object_mut().unwrap().remove("description");
    let mut big = serde_json::to_vec(&document).unwrap();
    big.pop(); // the closing brace
    big.extend_from_slice(b", \"description\": \"");
    big.resize(MAX_DOCUMENT_BYTES, b' ');
    big.extend_from_slice(b"\"}");
    let error = parse(&big).unwrap_err();
    assert_eq!(error.errors[0].code, DesignErrorCode::LimitExceeded);
    assert_eq!(error.errors[0].path, "");

    let mut bytes = serde_json::to_vec(&l_bracket()).unwrap();
    let at = bytes.windows(9).position(|w| w == b"L-bracket").unwrap();
    bytes[at] = 0xff;
    let error = parse(&bytes).unwrap_err();
    assert_eq!(error.errors[0].code, DesignErrorCode::SchemaInvalid);
}

#[test]
fn a_document_of_256_kib_is_accepted() {
    let mut document = l_bracket();
    document.as_object_mut().unwrap().remove("description");
    let mut bytes = serde_json::to_vec(&document).unwrap();
    bytes.pop();
    bytes.extend_from_slice(b",\"description\":\"");
    let fill = MAX_DOCUMENT_BYTES - bytes.len() - 2;
    // Spaces between tokens, so the description stays within 2000 characters.
    bytes.extend_from_slice(b"d\"");
    bytes.extend(std::iter::repeat_n(b' ', fill - 1));
    bytes.push(b'}');
    assert_eq!(bytes.len(), MAX_DOCUMENT_BYTES);
    parse(&bytes).expect("a document of exactly 256 KiB is accepted");
}

#[test]
fn schema_errors_name_the_field_and_feature() {
    let mut document = l_bracket();
    document["features"][2]["colour"] = json!("red");
    let error = &parse(&serde_json::to_vec(&document).unwrap())
        .unwrap_err()
        .errors[0];
    assert_eq!(error.path, "/features/2/colour");
    assert_eq!(
        error.feature_id.as_ref().map(Name::as_str),
        Some("inner_round")
    );
    assert_eq!(error.message, "This field is not allowed here.");

    let mut document = l_bracket();
    document["features"][0]
        .as_object_mut()
        .unwrap()
        .remove("size");
    let error = &parse(&serde_json::to_vec(&document).unwrap())
        .unwrap_err()
        .errors[0];
    assert_eq!(error.path, "/features/0");
    assert_eq!(error.feature_id.as_ref().map(Name::as_str), Some("base"));
    assert_eq!(error.message, "The required field `size` is missing.");

    let mut document = l_bracket();
    document["parameters"]["width"]["unit"] = json!("cm");
    let error = &parse(&serde_json::to_vec(&document).unwrap())
        .unwrap_err()
        .errors[0];
    assert_eq!(error.path, "/parameters/width/unit");
    assert_eq!(error.feature_id, None);
}

#[test]
fn design_errors_serialize_as_the_spec_says() {
    let invalid = DesignInvalid {
        errors: vec![DesignError {
            code: DesignErrorCode::GeometryFailed,
            path: "/features/2/radius".into(),
            feature_id: Name::parse("inner_round"),
            message: "The fillet is too large for its edge.".into(),
        }],
    };
    let value = serde_json::to_value(&invalid).unwrap();
    assert_eq!(
        value,
        json!({"errors": [{"code": "geometry_failed", "path": "/features/2/radius", "feature_id": "inner_round", "message": "The fillet is too large for its edge."}]})
    );
    assert_eq!(
        serde_json::from_value::<DesignInvalid>(value).unwrap(),
        invalid
    );
}

#[test]
fn exported_schema_names_the_spec_id_and_draft() {
    let ours = schema();
    let spec = spec_schema();
    assert_eq!(ours["$schema"], spec["$schema"]);
    assert_eq!(ours["$id"], spec["$id"]);
    assert_eq!(ours["title"], spec["title"]);
}
