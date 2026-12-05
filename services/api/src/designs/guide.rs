//! What `get_design_schema` gives an agent to write a design document: the
//! JSON Schema (the protocol crate's, which a test there holds equal to the
//! spec's), a short guide, and the spec's two examples, read from
//! `design-document.md` at build time so they are its words exactly.

use std::sync::OnceLock;

use serde_json::{Value, json};

/// The short guide: coordinates, modes, selectors, revisions, and the FDM
/// guidance of `photos-to-cad.md`, "Modeling".
pub const GUIDE: &str = "\
Write a design document as JSON data, schema version 1, units mm; it is never code. \
Coordinates: right-handed, Z up; the XY plane is the bed's plane; points are [x, y, z], sketch points [u, v]. \
Put every dimension that matters in parameters (key: true for the ones that must be exact) and refer to them with {\"param\": name}; \
arithmetic is a tree of {\"op\": add|sub|mul|div, \"args\": [...]}, never a string. \
Modes: replicate is one import of design_scan (or design_model) in add mode, printed as it is; \
remodel draws a new parametric part from the intake's key dimensions and measure_model's sections (holes, outlines), the scan only a reference; \
modify imports the scan or model and adds features (a hole, a boss, a cut); an imported scan is a 20 000-triangle copy, so fine detail is lost. \
Selectors pick edges and faces by geometry (kind, direction, extreme, region, created_by a feature); a selector that matches nothing fails the build. \
Revisions: update_design with base_version the latest version, and exactly one of document (whole), parameters ({name: number}) or patch (JSON Patch on the latest document). \
For FDM: holes larger than the pin or screw by the target's hole clearance (0.2-0.4 mm without one); \
walls at least 1.2 mm or three times the target's nozzle diameter; overhangs within 45 degrees or chamfered; a flat face on the bed. \
A part larger than the target printer is split into pieces with joints only after you explain it and the person agrees (split: auto or planes; pins, dowels or a dovetail).";

/// The spec's examples, in order.
fn examples() -> Vec<Value> {
    let spec = include_str!("../../../../docs/specs/design-document.md").replace("\r\n", "\n");
    let Some(section) = spec.split("\n## Examples\n").nth(1) else {
        return Vec::new();
    };
    let section = section.split("\n## ").next().unwrap_or_default();
    let mut out = Vec::new();
    let mut lines = section.lines();
    while let Some(line) = lines.next() {
        if line.trim() == "```json" {
            let body: Vec<&str> = lines.by_ref().take_while(|l| l.trim() != "```").collect();
            if let Ok(v) = serde_json::from_str::<Value>(&body.join("\n")) {
                out.push(v);
            }
        }
    }
    out
}

/// `get_design_schema`'s answer.
pub fn schema_answer() -> &'static Value {
    static ANSWER: OnceLock<Value> = OnceLock::new();
    ANSWER.get_or_init(|| {
        json!({
            "schema_version": 1,
            "schema": refab_protocol::design::schema(),
            "guide": GUIDE,
            "examples": examples(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two examples come out of the spec, and each is a valid document.
    #[test]
    fn schema_answer_has_the_specs_examples() {
        let a = schema_answer();
        let examples = a["examples"].as_array().unwrap();
        assert_eq!(examples.len(), 2);
        assert_eq!(examples[0]["name"], "L-bracket");
        for e in examples {
            refab_protocol::design::parse(&serde_json::to_vec(e).unwrap()).unwrap();
        }
        assert_eq!(a["schema"]["$id"], refab_protocol::design::SCHEMA_ID);
    }
}
