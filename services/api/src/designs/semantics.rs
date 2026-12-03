//! The semantic checks of a design document (stage 3 of
//! `design-document.md`, "Checking and refusal"), on a document the parse
//! and schema stages accepted: `duplicate_id`, `unknown_reference`,
//! `wrong_reference_kind`, `expression_invalid`, `value_out_of_range`,
//! `limit_exceeded`, `empty_part` and `conflicting_options`.
//!
//! The document is checked twice, the same way: here, before a revision
//! is stored, and by the CAD worker before it loads the kernel
//! (`refab_workers.cad.check`). This module follows the worker's checker
//! rule for rule, in the same order, so both refuse the same documents with
//! the same codes and paths; the shared cases in
//! `services/workers/tests/fixtures/cad/semantic_cases.json` are run by
//! both test suites.
//!
//! Values are evaluated as JSON trees of the four arithmetic operations
//! (`add`, `sub`, `mul`, `div`) and parameter references, nothing else: no
//! text is parsed, nothing is called, and the only names looked up are the
//! document's own parameters, sketches, references and features.

use std::collections::{BTreeSet, HashMap};

use refab_protocol::design::{DesignError, DesignErrorCode, MAX_ERRORS, Name};
use serde_json::Value;

use DesignErrorCode::{
    ConflictingOptions, DuplicateId, EmptyPart, ExpressionInvalid, LimitExceeded, UnknownReference,
    ValueOutOfRange, WrongReferenceKind,
};

const MIN_LENGTH_MM: f64 = 0.01;
const MAX_EXPRESSION_DEPTH: usize = 8;
const MAX_EXPRESSION_NODES: usize = 1000;
const MAX_POLYGON_POINTS: usize = 5000;
const MAX_SOLID_INSTANCES: i64 = 2000;
const COUNT_MIN: f64 = 2.0;
const COUNT_MAX: f64 = 100.0;

const SOLID_TYPES: [&str; 7] = [
    "box", "cylinder", "cone", "sphere", "extrude", "revolve", "import",
];
const PATTERN_TYPES: [&str; 3] = ["linear_pattern", "circular_pattern", "mirror"];

/// What a value may be once evaluated: `(low, high, low inclusive, message)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Length,
    Length0,
    Coord,
    Turn,
    Sink,
    ShapeAngle,
    JointDiameter,
    JointLength,
    Clearance,
}

impl Kind {
    fn range(self) -> (f64, f64, bool, &'static str) {
        match self {
            Kind::Length => (
                MIN_LENGTH_MM,
                1000.0,
                true,
                "A length must be at least 0.01 mm and at most 1000 mm.",
            ),
            Kind::Length0 => (
                0.0,
                1000.0,
                true,
                "A diameter must be 0, or at least 0.01 mm, and at most 1000 mm.",
            ),
            Kind::Coord => (
                -1000.0,
                1000.0,
                true,
                "A coordinate must lie between -1000 and 1000 mm.",
            ),
            Kind::Turn => (
                0.0,
                360.0,
                false,
                "The angle must be more than 0 and at most 360 degrees.",
            ),
            Kind::Sink => (
                60.0,
                120.0,
                true,
                "A countersink's angle must be from 60 to 120 degrees.",
            ),
            Kind::ShapeAngle => (
                -360.0,
                360.0,
                true,
                "A shape's angle must lie between -360 and 360 degrees.",
            ),
            Kind::JointDiameter => (
                1.0,
                20.0,
                true,
                "A joint's diameter must be from 1 to 20 mm.",
            ),
            Kind::JointLength => (2.0, 40.0, true, "A joint's length must be from 2 to 40 mm."),
            Kind::Clearance => (
                0.0,
                1.0,
                true,
                "A joint's clearance must be from 0 to 1 mm.",
            ),
        }
    }
}

/// One step of a JSON Pointer.
#[derive(Clone, Debug)]
enum Seg {
    Key(String),
    Index(usize),
}

impl From<&str> for Seg {
    fn from(s: &str) -> Self {
        Seg::Key(s.to_owned())
    }
}

impl From<usize> for Seg {
    fn from(i: usize) -> Self {
        Seg::Index(i)
    }
}

type Path = Vec<Seg>;

fn pointer(path: &[Seg]) -> String {
    let mut out = String::new();
    for s in path {
        out.push('/');
        match s {
            Seg::Key(k) => out.push_str(&k.replace('~', "~0").replace('/', "~1")),
            Seg::Index(i) => out.push_str(&i.to_string()),
        }
    }
    out
}

fn with(path: &[Seg], more: impl IntoIterator<Item = Seg>) -> Path {
    let mut p = path.to_vec();
    p.extend(more);
    p
}

macro_rules! p {
    ($base:expr $(, $seg:expr)* $(,)?) => {
        with(&$base, [$(Seg::from($seg)),*])
    };
}

/// `a op b`, or none for a division by zero, an unknown operation or a
/// result that is not finite.
fn apply(op: &str, a: f64, b: f64) -> Option<f64> {
    let r = match op {
        "add" => a + b,
        "sub" => a - b,
        "mul" => a * b,
        "div" if b == 0.0 => return None,
        "div" => a / b,
        _ => return None,
    };
    r.is_finite().then_some(r)
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

const EMPTY: &[Value] = &[];

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(EMPTY, Vec::as_slice)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

#[derive(Default)]
struct Checker {
    errors: Vec<DesignError>,
    params: HashMap<String, f64>,
    units: HashMap<String, String>,
    nodes: usize,
    feature_id: Option<String>,
}

type Modes = BTreeSet<&'static str>;

fn mode(m: &str) -> &'static str {
    match m {
        "cut" => "cut",
        "intersect" => "intersect",
        "body" => "body",
        "edit" => "edit",
        _ => "add",
    }
}

impl Checker {
    fn add(&mut self, code: DesignErrorCode, path: &[Seg], message: &str) {
        let path = pointer(path);
        if self.errors.iter().any(|e| e.code == code && e.path == path) {
            return;
        }
        self.errors.push(DesignError {
            code,
            path,
            feature_id: self.feature_id.as_deref().and_then(Name::parse),
            message: message.to_owned(),
        });
    }

    // --- values

    fn depth(&mut self, v: &Value) -> usize {
        if v.get("op").is_some() {
            self.nodes += 1;
            let args = array(&v["args"]);
            let mut deepest = 0;
            for a in args {
                deepest = deepest.max(self.depth(a));
            }
            return 1 + deepest;
        }
        0
    }

    /// The value evaluated and checked against `kind`; none after an error.
    fn value(&mut self, v: &Value, path: &[Seg], kind: Option<Kind>) -> Option<f64> {
        if self.depth(v) > MAX_EXPRESSION_DEPTH {
            self.add(
                LimitExceeded,
                path,
                "An expression is nested more than 8 deep.",
            );
            return None;
        }
        let result = self.eval(v, path)?;
        let Some(kind) = kind else {
            return Some(result);
        };
        let (low, high, inclusive, message) = kind.range();
        let mut ok = (if inclusive {
            low <= result
        } else {
            low < result
        }) && result <= high;
        if kind == Kind::Length0 {
            ok = ok && (result == 0.0 || result >= MIN_LENGTH_MM);
        }
        if !ok {
            self.add(ValueOutOfRange, path, message);
            return None;
        }
        Some(result)
    }

    fn eval(&mut self, v: &Value, path: &[Seg]) -> Option<f64> {
        if let Some(n) = number(v) {
            return Some(n);
        }
        if let Some(name) = v.get("param") {
            let name = text(name);
            return match self.params.get(name) {
                Some(x) => Some(*x),
                None => {
                    self.add(
                        UnknownReference,
                        &p!(path, "param"),
                        "This parameter is not defined.",
                    );
                    None
                }
            };
        }
        let args = array(&v["args"]);
        let values: Vec<Option<f64>> = args
            .iter()
            .enumerate()
            .map(|(i, a)| self.eval(a, &p!(path, "args", i)))
            .collect();
        let (Some(Some(a)), Some(Some(b))) = (values.first(), values.get(1)) else {
            return None;
        };
        let result = apply(text(&v["op"]), *a, *b);
        if result.is_none() {
            self.add(
                ExpressionInvalid,
                path,
                "This expression divides by zero or is not a finite number.",
            );
        }
        result
    }

    fn point(&mut self, values: &Value, path: &[Seg], kind: Kind) {
        for (i, v) in array(values).iter().enumerate() {
            self.value(v, &p!(path, i), Some(kind));
        }
    }

    fn optional(&mut self, obj: &Value, key: &str, path: &[Seg], kind: Kind) -> Option<f64> {
        let v = obj.get(key)?;
        self.value(v, &p!(path, key), Some(kind))
    }

    fn plane(&mut self, plane: &Value, path: &[Seg]) {
        self.optional(plane, "offset", path, Kind::Coord);
    }

    // --- the document

    fn run(&mut self, doc: &Value) {
        if let Some(params) = doc.get("parameters").and_then(Value::as_object) {
            self.parameters(params);
        }
        let kinds = self.ids(doc);
        let mut polygon_points = 0;
        for (i, sketch) in array(&doc["sketches"]).iter().enumerate() {
            let path: Path = p!(Vec::new(), "sketches", i);
            self.plane(&sketch["plane"], &p!(path, "plane"));
            for (j, shape) in array(&sketch["shapes"]).iter().enumerate() {
                polygon_points += self.shape(shape, &p!(path, "shapes", j));
            }
        }
        if polygon_points > MAX_POLYGON_POINTS {
            self.add(
                LimitExceeded,
                &p!(Vec::new(), "sketches"),
                "The document's polygons have more than 5000 points in all.",
            );
        }
        self.features(array(&doc["features"]), &kinds);
        self.feature_id = None;
        if let Some(split) = doc.get("split") {
            self.split(split);
        }
        if self.nodes > MAX_EXPRESSION_NODES {
            self.add(
                LimitExceeded,
                &[],
                "The document has more than 1000 expression nodes.",
            );
        }
    }

    fn parameters(&mut self, params: &serde_json::Map<String, Value>) {
        for (name, p) in params {
            let path: Path = p!(Vec::new(), "parameters", name.as_str(), "value");
            let value = number(&p["value"]).unwrap_or(0.0);
            let unit = text(&p["unit"]).to_owned();
            self.params.insert(name.clone(), value);
            self.units.insert(name.clone(), unit.clone());
            let below = number(&p["min"]).is_some_and(|min| value < min);
            let above = number(&p["max"]).is_some_and(|max| value > max);
            if below || above {
                self.add(
                    ValueOutOfRange,
                    &path,
                    "The parameter's value lies outside its min and max.",
                );
            }
            if unit == "count" && value.fract() != 0.0 {
                self.add(
                    ValueOutOfRange,
                    &path,
                    "A count parameter must be a whole number.",
                );
            }
        }
    }

    /// Every id and what it names (`sketch`, `reference`, `feature`);
    /// refuses duplicates.
    fn ids(&mut self, doc: &Value) -> HashMap<String, &'static str> {
        let mut kinds = HashMap::new();
        for (section, kind) in [
            ("sketches", "sketch"),
            ("references", "reference"),
            ("features", "feature"),
        ] {
            for (i, item) in array(&doc[section]).iter().enumerate() {
                let id = text(&item["id"]);
                if kinds.contains_key(id) {
                    self.feature_id = (kind == "feature").then(|| id.to_owned());
                    self.add(
                        DuplicateId,
                        &p!(Vec::new(), section, i, "id"),
                        "This id is already used in the document.",
                    );
                    self.feature_id = None;
                } else {
                    kinds.insert(id.to_owned(), kind);
                }
            }
        }
        kinds
    }

    fn shape(&mut self, shape: &Value, path: &[Seg]) -> usize {
        let kind = text(&shape["shape"]);
        if kind == "polygon" {
            let points = array(&shape["points"]);
            for (j, pt) in points.iter().enumerate() {
                self.point(pt, &p!(path, "points", j), Kind::Coord);
            }
            return points.len();
        }
        self.point(&shape["center"], &p!(path, "center"), Kind::Coord);
        self.optional(shape, "angle", path, Kind::ShapeAngle);
        let lengths: &[&str] = match kind {
            "rectangle" => &["width", "height"],
            "circle" | "regular_polygon" => &["diameter"],
            "slot" => &["length", "width"],
            _ => &[],
        };
        for key in lengths {
            self.value(&shape[*key], &p!(path, *key), Some(Kind::Length));
        }
        if kind == "rectangle" {
            self.optional(shape, "corner_radius", path, Kind::Length);
        }
        0
    }

    fn count(&mut self, count: &Value, path: &[Seg]) -> Option<i64> {
        if let Some(n) = number(count) {
            return Some(n as i64);
        }
        let name = text(&count["param"]);
        let Some(&value) = self.params.get(name) else {
            self.add(
                UnknownReference,
                &p!(path, "param"),
                "This parameter is not defined.",
            );
            return None;
        };
        if self.units.get(name).map(String::as_str) != Some("count") {
            self.add(
                WrongReferenceKind,
                &p!(path, "param"),
                "A count must refer to a count parameter.",
            );
            return None;
        }
        if value.fract() != 0.0 || !(COUNT_MIN..=COUNT_MAX).contains(&value) {
            self.add(
                ValueOutOfRange,
                path,
                "A count must be a whole number from 2 to 100.",
            );
            return None;
        }
        Some(value as i64)
    }

    /// Check that `name` refers to a `want` (a sketch, a reference, or a
    /// feature before this one); true for an earlier feature it names.
    fn refer(
        &mut self,
        name: &Value,
        path: &[Seg],
        kinds: &HashMap<String, &'static str>,
        earlier: &HashMap<String, ()>,
        want: &str,
    ) -> bool {
        let name = text(name);
        let kind = kinds.get(name).copied();
        if want == "sketch" || want == "reference" {
            match kind {
                None => self.add(
                    UnknownReference,
                    path,
                    if want == "sketch" {
                        "This name refers to no sketch in the document."
                    } else {
                        "This name refers to no reference in the document."
                    },
                ),
                Some(k) if k != want => self.add(
                    WrongReferenceKind,
                    path,
                    if want == "sketch" {
                        "This name must refer to a sketch."
                    } else {
                        "This name must refer to a reference."
                    },
                ),
                Some(_) => {}
            }
            return false;
        }
        if kind.is_none() || (kind == Some("feature") && !earlier.contains_key(name)) {
            self.add(
                UnknownReference,
                path,
                "This name refers to no earlier feature.",
            );
            return false;
        }
        if kind != Some("feature") {
            self.add(
                WrongReferenceKind,
                path,
                "This name must refer to a feature.",
            );
            return false;
        }
        true
    }

    fn selector(
        &mut self,
        selector: &Value,
        path: &[Seg],
        kinds: &HashMap<String, &'static str>,
        earlier: &HashMap<String, ()>,
    ) {
        if let Some(by) = selector.get("created_by") {
            self.refer(by, &p!(path, "created_by"), kinds, earlier, "feature");
        }
        if let Some(within) = selector.get("within") {
            for corner in ["min", "max"] {
                self.point(&within[corner], &p!(path, "within", corner), Kind::Coord);
            }
        }
    }

    fn features(&mut self, features: &[Value], kinds: &HashMap<String, &'static str>) {
        let mut earlier: HashMap<String, ()> = HashMap::new();
        let mut modes: HashMap<String, Modes> = HashMap::new();
        let mut instances: HashMap<String, i64> = HashMap::new();
        let mut total: i64 = 0;
        let mut started = false;
        let mut empty_reported = false;
        for (i, f) in features.iter().enumerate() {
            let path: Path = p!(Vec::new(), "features", i);
            let t = text(&f["type"]);
            let id = text(&f["id"]).to_owned();
            self.feature_id = Some(id.clone());
            let mut changes = Modes::new();
            let mut new = 0;
            if SOLID_TYPES.contains(&t) {
                self.solid(f, &path, kinds);
                changes.insert(mode(f.get("mode").and_then(Value::as_str).unwrap_or("add")));
                modes.insert(id.clone(), changes.clone());
                instances.insert(id.clone(), 1);
                new = 1;
            } else if t == "hole" {
                self.hole(f, &path);
                changes.insert("cut");
                let n = array(&f["positions"]).len() as i64;
                modes.insert(id.clone(), changes.clone());
                instances.insert(id.clone(), n);
                new = n;
            } else if matches!(t, "fillet" | "chamfer" | "shell") {
                let key = match t {
                    "fillet" => "radius",
                    "chamfer" => "distance",
                    _ => "thickness",
                };
                self.value(&f[key], &p!(path, key), Some(Kind::Length));
                let sel = if t == "shell" { "open_faces" } else { "edges" };
                self.selector(&f[sel], &p!(path, sel), kinds, &earlier);
                changes.insert("edit");
            } else if PATTERN_TYPES.contains(&t) {
                let copies = self.pattern(f, &path);
                let mut source_modes = Modes::new();
                let mut source_instances = 0;
                for (j, name) in array(&f["source"]).iter().enumerate() {
                    let at = p!(path, "source", j);
                    if !self.refer(name, &at, kinds, &earlier, "feature") {
                        continue;
                    }
                    let Some(m) = modes.get(text(name)) else {
                        self.add(
                            WrongReferenceKind,
                            &at,
                            "A pattern's source must be a solid feature, a hole or a pattern of them.",
                        );
                        continue;
                    };
                    source_modes.extend(m.iter().copied());
                    source_instances += instances.get(text(name)).copied().unwrap_or(0);
                }
                changes = source_modes;
                modes.insert(id.clone(), changes.clone());
                if let Some(copies) = copies {
                    instances.insert(id.clone(), source_instances * copies);
                    new = source_instances * (copies - 1);
                }
            } else if t == "boolean" {
                for (j, name) in array(&f["bodies"]).iter().enumerate() {
                    let at = p!(path, "bodies", j);
                    let body = Modes::from(["body"]);
                    if self.refer(name, &at, kinds, &earlier, "feature")
                        && modes.get(text(name)) != Some(&body)
                    {
                        self.add(
                            WrongReferenceKind,
                            &at,
                            "A boolean's bodies must be body features or patterns of them.",
                        );
                    }
                }
                changes.insert(mode(text(&f["operation"])));
            }
            if changes.iter().any(|m| *m != "body") && !started {
                if !changes.contains("add") && !empty_reported {
                    self.add(
                        EmptyPart,
                        &path,
                        "The first feature that changes the part must add to it.",
                    );
                    empty_reported = true;
                }
                started = true;
            }
            total += new;
            if total > MAX_SOLID_INSTANCES {
                self.add(
                    LimitExceeded,
                    &path,
                    "The document makes more than 2000 solids once its patterns are expanded.",
                );
                total = -1_000_000_000; // report once
            }
            earlier.insert(id, ());
        }
    }

    fn solid(&mut self, f: &Value, path: &[Seg], kinds: &HashMap<String, &'static str>) {
        let t = text(&f["type"]);
        if let Some(at) = f.get("at") {
            self.point(at, &p!(path, "at"), Kind::Coord);
        }
        let none = HashMap::new();
        match t {
            "box" => self.point(&f["size"], &p!(path, "size"), Kind::Length),
            "cylinder" => {
                self.value(&f["diameter"], &p!(path, "diameter"), Some(Kind::Length));
                self.value(&f["height"], &p!(path, "height"), Some(Kind::Length));
            }
            "cone" => {
                let bottom = self.value(
                    &f["bottom_diameter"],
                    &p!(path, "bottom_diameter"),
                    Some(Kind::Length0),
                );
                let top = self.value(
                    &f["top_diameter"],
                    &p!(path, "top_diameter"),
                    Some(Kind::Length0),
                );
                self.value(&f["height"], &p!(path, "height"), Some(Kind::Length));
                if bottom == Some(0.0) && top == Some(0.0) {
                    self.add(
                        ValueOutOfRange,
                        &p!(path, "top_diameter"),
                        "Only one of a cone's diameters may be 0.",
                    );
                }
            }
            "sphere" => {
                self.value(&f["diameter"], &p!(path, "diameter"), Some(Kind::Length));
            }
            "extrude" => {
                self.refer(&f["sketch"], &p!(path, "sketch"), kinds, &none, "sketch");
                self.value(&f["distance"], &p!(path, "distance"), Some(Kind::Length));
            }
            "revolve" => {
                self.refer(&f["sketch"], &p!(path, "sketch"), kinds, &none, "sketch");
                self.optional(f, "angle", path, Kind::Turn);
            }
            "import" => {
                self.refer(
                    &f["reference"],
                    &p!(path, "reference"),
                    kinds,
                    &none,
                    "reference",
                );
            }
            _ => {}
        }
    }

    fn hole(&mut self, f: &Value, path: &[Seg]) {
        for (j, pt) in array(&f["positions"]).iter().enumerate() {
            self.point(pt, &p!(path, "positions", j), Kind::Coord);
        }
        self.value(&f["diameter"], &p!(path, "diameter"), Some(Kind::Length));
        if f["depth"] != "through" {
            self.value(&f["depth"], &p!(path, "depth"), Some(Kind::Length));
        }
        if f.get("counterbore").is_some() && f.get("countersink").is_some() {
            self.add(
                ConflictingOptions,
                &p!(path, "countersink"),
                "A hole may have a counterbore or a countersink, not both.",
            );
        }
        if let Some(o) = f.get("counterbore") {
            let at = p!(path, "counterbore");
            self.value(&o["diameter"], &p!(at, "diameter"), Some(Kind::Length));
            self.value(&o["depth"], &p!(at, "depth"), Some(Kind::Length));
        }
        if let Some(o) = f.get("countersink") {
            let at = p!(path, "countersink");
            self.value(&o["diameter"], &p!(at, "diameter"), Some(Kind::Length));
            self.value(&o["angle"], &p!(at, "angle"), Some(Kind::Sink));
        }
    }

    /// How many of each source the pattern holds (the original included).
    fn pattern(&mut self, f: &Value, path: &[Seg]) -> Option<i64> {
        match text(&f["type"]) {
            "mirror" => {
                self.plane(&f["plane"], &p!(path, "plane"));
                return Some(2);
            }
            "linear_pattern" => {
                self.point(&f["direction"], &p!(path, "direction"), Kind::Coord);
                self.value(&f["spacing"], &p!(path, "spacing"), Some(Kind::Length));
            }
            _ => {
                self.point(
                    &f["axis"]["origin"],
                    &p!(path, "axis", "origin"),
                    Kind::Coord,
                );
                self.optional(f, "angle", path, Kind::Turn);
            }
        }
        self.count(&f["count"], &p!(path, "count"))
    }

    fn split(&mut self, split: &Value) {
        let path: Path = p!(Vec::new(), "split");
        for (i, plane) in array(&split["planes"]).iter().enumerate() {
            self.plane(plane, &p!(path, "planes", i));
        }
        let joint = &split["joint"];
        let jpath = p!(path, "joint");
        self.optional(joint, "diameter", &jpath, Kind::JointDiameter);
        self.optional(joint, "length", &jpath, Kind::JointLength);
        self.optional(joint, "clearance", &jpath, Kind::Clearance);
    }
}

/// Stage 3 on a document the parse and schema stages accepted: every error
/// found, in the worker's order, at most [`MAX_ERRORS`].
pub fn check(doc: &Value) -> Vec<DesignError> {
    let mut c = Checker::default();
    c.run(doc);
    c.errors.truncate(MAX_ERRORS);
    c.errors
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// The cases both checks run (`design-document.md`, "Checking and
    /// refusal": the same checks on the server and in the worker).
    const CASES: &str = include_str!("../../../workers/tests/fixtures/cad/semantic_cases.json");

    const SPEC: &str = include_str!("../../../../docs/specs/design-document.md");

    /// The spec's example under `heading`.
    fn example(heading: &str) -> Value {
        let rest = &SPEC[SPEC.find(heading).expect("the example")..];
        let start = rest.find("```json\n").unwrap() + "```json\n".len();
        let end = start + rest[start..].find("\n```").unwrap();
        serde_json::from_str(&rest[start..end]).unwrap()
    }

    fn document(case: &Value) -> Value {
        let mut doc = match case["base"].as_str() {
            Some("l_bracket") => example("### L-bracket"),
            Some("knob") => example("### Knob"),
            other => panic!("no base {other:?}"),
        };
        let ops = case["ops"].as_array().cloned().unwrap_or_default();
        if !ops.is_empty() {
            doc = crate::designs::revise::apply(
                Some(&doc),
                &crate::designs::revise::Change::Patch(ops),
            )
            .expect("the case's patch applies");
        }
        doc
    }

    #[test]
    fn shared_cases_match_the_workers_checks() {
        let cases: Value = serde_json::from_str(CASES).unwrap();
        let list = cases["cases"].as_array().unwrap();
        assert!(list.len() >= 20, "{}", list.len());
        for case in list {
            let name = case["name"].as_str().unwrap();
            let doc = document(case);
            let bytes = serde_json::to_vec(&doc).unwrap();
            refab_protocol::design::parse(&bytes)
                .unwrap_or_else(|e| panic!("{name}: the case must pass the schema: {e}"));
            let got: Vec<Value> = check(&doc)
                .into_iter()
                .map(|e| {
                    json!({
                        "code": serde_json::to_value(e.code).unwrap(),
                        "path": e.path,
                        "feature_id": e.feature_id.as_ref().map(|n| n.as_str().to_owned()),
                    })
                })
                .collect();
            let want: Vec<Value> = case["errors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    json!({
                        "code": e["code"],
                        "path": e["path"],
                        "feature_id": e.get("feature_id").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect();
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn arithmetic_is_four_operations_and_finite() {
        assert_eq!(apply("add", 1.0, 2.0), Some(3.0));
        assert_eq!(apply("sub", 1.0, 2.0), Some(-1.0));
        assert_eq!(apply("mul", 3.0, 2.0), Some(6.0));
        assert_eq!(apply("div", 3.0, 2.0), Some(1.5));
        assert_eq!(apply("div", 3.0, 0.0), None);
        assert_eq!(apply("div", 3.0, -0.0), None);
        assert_eq!(apply("mul", 1e308, 1e308), None);
        assert_eq!(apply("pow", 2.0, 2.0), None);
    }

    #[test]
    fn pointers_escape_their_segments() {
        assert_eq!(
            pointer(&[Seg::from("a/b"), Seg::from("c~d"), Seg::from(3usize)]),
            "/a~1b/c~0d/3"
        );
        assert_eq!(pointer(&[]), "");
    }
}
