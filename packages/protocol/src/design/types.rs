//! The design document's objects: the document, parameters, references,
//! sketches and shapes, features and selectors, and split
//! (`design-document.md`). Every object refuses fields it does not name,
//! and every optional field may be absent but never `null`, as the JSON
//! Schema says.

use std::borrow::Cow;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use super::prim::whole_number;
use super::prim::{Count, Int, List, Name, Names, Number, Point2, Point3, Text, Value, present};

/// Adds the tag property (`type` or `shape`) to a variant's schema, first.
fn add_tag(schema: &mut Schema, tag: &str, value: &str) {
    let object = schema.ensure_object();
    let mut properties = serde_json::Map::new();
    properties.insert(
        tag.into(),
        serde_json::json!({ "type": "string", "const": value }),
    );
    if let Some(serde_json::Value::Object(rest)) = object.remove("properties") {
        properties.extend(rest);
    }
    object.insert("properties".into(), properties.into());
    let mut required = vec![serde_json::Value::from(tag)];
    if let Some(serde_json::Value::Array(rest)) = object.remove("required") {
        required.extend(rest);
    }
    object.insert("required".into(), required.into());
}

macro_rules! tag_fns {
    ($tag:literal: $($fn:ident = $value:literal),* $(,)?) => {$(
        fn $fn(schema: &mut Schema) {
            add_tag(schema, $tag, $value);
        }
    )*};
}

// --------------------------------------------------------------- document

/// The schema version: always `1` in this crate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SchemaVersion;

impl SchemaVersion {
    /// The only version this crate knows.
    pub const V1: i64 = 1;
}

impl Serialize for SchemaVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(Self::V1)
    }
}

impl<'de> Deserialize<'de> for SchemaVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match whole_number(deserializer)? {
            Self::V1 => Ok(SchemaVersion),
            _ => Err(de::Error::custom("must be 1")),
        }
    }
}

impl JsonSchema for SchemaVersion {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "DesignSchemaVersion".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "const": 1 })
    }
}

/// The units: always millimetres (and degrees for angles).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Units {
    /// Millimetres.
    #[default]
    #[serde(rename = "mm")]
    Mm,
}

impl JsonSchema for Units {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "DesignUnits".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "const": "mm" })
    }
}

/// A design document, schema version 1: the part the Assistant designs, as
/// data (ADR-0031). Check one with the design document parser (`parse` in
/// Rust, `parse_design_document` in Python), not with this type alone: the
/// parser also refuses duplicate keys and oversized documents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignDocument")]
#[schemars(extend("title" = "Refab design document, schema version 1"))]
pub struct DesignDocument {
    /// The schema version, `1`.
    pub schema_version: SchemaVersion,
    /// The units, `"mm"`.
    pub units: Units,
    /// The part's name, for people.
    pub name: Text<1, 64>,
    /// What it is for, for people.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Text<0, 2000>")]
    pub description: Option<Text<0, 2000>>,
    /// Named numbers the rest of the document refers to.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Parameters")]
    pub parameters: Option<Parameters>,
    /// Meshes or STEP models the document imports.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "List<Reference, 0, 4>")]
    pub references: Option<List<Reference, 0, 4>>,
    /// Named 2D profiles on a plane.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "List<Sketch, 0, 50>")]
    pub sketches: Option<List<Sketch, 0, 50>>,
    /// The feature tree, run in order.
    pub features: List<Feature, 1, 200>,
    /// Cut the finished part into pieces that fit the target printer.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Split")]
    pub split: Option<Split>,
}

// ------------------------------------------------------------- parameters

/// What a parameter measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignUnit")]
pub enum Unit {
    /// Millimetres.
    Mm,
    /// Degrees.
    Deg,
    /// A whole number of things.
    Count,
    /// A ratio.
    Ratio,
}

/// A named number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignParameter")]
pub struct Parameter {
    /// The value: a plain number, never an expression.
    pub value: Number,
    /// What it measures.
    pub unit: Unit,
    /// Lower bound for `value`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Number")]
    pub min: Option<Number>,
    /// Upper bound for `value`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Number")]
    pub max: Option<Number>,
    /// A key dimension, shown with the preview and renders.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "bool")]
    pub key: Option<bool>,
    /// For people.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Text<0, 200>")]
    pub description: Option<Text<0, 200>>,
}

/// Up to 64 parameters by name, in document order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parameters(Vec<(Name, Parameter)>);

impl Parameters {
    /// The most parameters a document may have.
    pub const MAX: usize = 64;

    /// From entries in order; `None` with more than 64 or a repeated name.
    pub fn new(entries: Vec<(Name, Parameter)>) -> Option<Self> {
        let mut names: Vec<&Name> = entries.iter().map(|(n, _)| n).collect();
        names.sort();
        names.dedup();
        (entries.len() <= Self::MAX && names.len() == entries.len()).then_some(Self(entries))
    }

    /// The entries, in document order.
    pub fn entries(&self) -> &[(Name, Parameter)] {
        &self.0
    }

    /// A parameter by name.
    pub fn get(&self, name: &str) -> Option<&Parameter> {
        self.0
            .iter()
            .find(|(n, _)| n.as_str() == name)
            .map(|(_, p)| p)
    }
}

impl Serialize for Parameters {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, parameter) in &self.0 {
            map.serialize_entry(name, parameter)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Parameters {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ParametersVisitor;
        impl<'de> Visitor<'de> for ParametersVisitor {
            type Value = Parameters;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of parameters")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Parameters, A::Error> {
                let mut entries = Vec::new();
                while let Some(name) = map.next_key::<Name>()? {
                    if entries.iter().any(|(n, _): &(Name, Parameter)| *n == name) {
                        return Err(de::Error::custom("must not repeat a key"));
                    }
                    entries.push((name, map.next_value()?));
                    if entries.len() > Parameters::MAX {
                        return Err(de::Error::custom("must have at most 64 parameters"));
                    }
                }
                Ok(Parameters(entries))
            }
        }
        deserializer.deserialize_map(ParametersVisitor)
    }
}

impl JsonSchema for Parameters {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "DesignParameters".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "object",
            "maxProperties": Self::MAX,
            "propertyNames": generator.subschema_for::<Name>(),
            "additionalProperties": generator.subschema_for::<Parameter>(),
        })
    }
}

// ------------------------------------------------------------- references

/// What a reference imports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignReferenceKind")]
pub enum ReferenceKind {
    /// A triangle mesh (STL, 3MF, PLY).
    Mesh,
    /// A STEP solid.
    Step,
}

/// Where a reference comes from. The document never holds a path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ReferenceSource {
    /// The design's cleaned, scaled scan.
    DesignScan,
    /// The model the design started from.
    DesignModel,
    /// Another file on this install, by its ID (`fil_…`).
    File(String),
}

impl ReferenceSource {
    /// The pattern of a file ID.
    pub const FILE_PATTERN: &'static str = "^fil_[0-7][0-9A-HJKMNP-TV-Z]{25}$";

    fn parse(s: &str) -> Option<Self> {
        match s {
            "design_scan" => Some(Self::DesignScan),
            "design_model" => Some(Self::DesignModel),
            _ => is_file_id(s).then(|| Self::File(s.to_owned())),
        }
    }

    /// The wire form.
    pub fn as_str(&self) -> &str {
        match self {
            Self::DesignScan => "design_scan",
            Self::DesignModel => "design_model",
            Self::File(id) => id,
        }
    }
}

/// `fil_` and a ULID.
fn is_file_id(s: &str) -> bool {
    s.strip_prefix("fil_").is_some_and(|u| {
        let b = u.as_bytes();
        b.len() == 26
            && (b'0'..=b'7').contains(&b[0])
            && b.iter()
                .all(|c| c.is_ascii_digit() || (c.is_ascii_uppercase() && !b"ILOU".contains(c)))
    })
}

impl Serialize for ReferenceSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ReferenceSource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = Cow::<str>::deserialize(deserializer)?;
        Self::parse(&s).ok_or_else(|| {
            de::Error::custom("must be design_scan, design_model or a file ID (fil_ and a ULID)")
        })
    }
}

impl JsonSchema for ReferenceSource {
    fn schema_name() -> Cow<'static, str> {
        "DesignReferenceSource".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "The design's scan, the model it started from, or a file on this install by its ID.",
            "oneOf": [
                { "enum": ["design_scan", "design_model"] },
                { "type": "string", "pattern": Self::FILE_PATTERN },
            ]
        })
    }
}

/// A mesh or STEP model the document imports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignReference")]
pub struct Reference {
    /// How `import` features refer to it.
    pub id: Name,
    /// A mesh or a STEP solid.
    pub kind: ReferenceKind,
    /// Where it comes from.
    pub source: ReferenceSource,
}

// ------------------------------------------------------------ sketches

/// A base plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "DesignPlaneBase")]
pub enum PlaneBase {
    /// U = +X, V = +Y, normal +Z.
    XY,
    /// U = +X, V = +Z, normal −Y.
    XZ,
    /// U = +Y, V = +Z, normal +X.
    YZ,
}

/// A plane: a base plane moved along its normal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignPlane")]
pub struct Plane {
    /// The base plane.
    pub base: PlaneBase,
    /// Distance along the normal (default 0).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub offset: Option<Value>,
}

/// Whether a shape is added to the profile or cut from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignShapeOp")]
pub enum ShapeOp {
    /// Added (the default).
    Add,
    /// Cut from the profile.
    Subtract,
}

tag_fns!("shape":
    tag_rectangle = "rectangle", tag_circle = "circle", tag_slot = "slot",
    tag_regular_polygon = "regular_polygon", tag_polygon = "polygon",
);

/// `rectangle`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignRectangle", transform = tag_rectangle)]
pub struct Rectangle {
    /// Added or subtracted.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ShapeOp")]
    pub op: Option<ShapeOp>,
    /// Its centre.
    pub center: Point2,
    /// Along U.
    pub width: Value,
    /// Along V.
    pub height: Value,
    /// Turned counter-clockwise about its centre, degrees.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub angle: Option<Value>,
    /// Rounded corners.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub corner_radius: Option<Value>,
}

/// `circle`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignCircle", transform = tag_circle)]
pub struct Circle {
    /// Added or subtracted.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ShapeOp")]
    pub op: Option<ShapeOp>,
    /// Its centre.
    pub center: Point2,
    /// Its diameter.
    pub diameter: Value,
}

/// `slot`: a stadium.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignSlot", transform = tag_slot)]
pub struct Slot {
    /// Added or subtracted.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ShapeOp")]
    pub op: Option<ShapeOp>,
    /// Its centre.
    pub center: Point2,
    /// Between the end centres.
    pub length: Value,
    /// Across.
    pub width: Value,
    /// Turned counter-clockwise about its centre, degrees.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub angle: Option<Value>,
}

/// `regular_polygon`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignRegularPolygon", transform = tag_regular_polygon)]
pub struct RegularPolygon {
    /// Added or subtracted.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ShapeOp")]
    pub op: Option<ShapeOp>,
    /// Its centre.
    pub center: Point2,
    /// 3 to 64 sides.
    pub sides: Int<3, 64>,
    /// Across corners.
    pub diameter: Value,
    /// Turned counter-clockwise about its centre, degrees.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub angle: Option<Value>,
}

/// `polygon`: closed, straight edges, not self-intersecting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignPolygon", transform = tag_polygon)]
pub struct Polygon {
    /// Added or subtracted.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ShapeOp")]
    pub op: Option<ShapeOp>,
    /// 3 to 500 corners, in order.
    pub points: List<Point2, 3, 500>,
}

/// A shape in a sketch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Shape {
    /// A rectangle.
    Rectangle(Rectangle),
    /// A circle.
    Circle(Circle),
    /// A stadium.
    Slot(Slot),
    /// A regular polygon.
    RegularPolygon(RegularPolygon),
    /// A polygon.
    Polygon(Polygon),
}

impl JsonSchema for Shape {
    fn schema_name() -> Cow<'static, str> {
        "DesignShape".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A shape in a sketch, by its `shape`.",
            "oneOf": [
                generator.subschema_for::<Rectangle>(),
                generator.subschema_for::<Circle>(),
                generator.subschema_for::<Slot>(),
                generator.subschema_for::<RegularPolygon>(),
                generator.subschema_for::<Polygon>(),
            ]
        })
    }
}

/// A closed 2D profile on a plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignSketch")]
pub struct Sketch {
    /// Its ID.
    pub id: Name,
    /// The plane it lies on.
    pub plane: Plane,
    /// 1 to 100 shapes, combined in order.
    pub shapes: List<Shape, 1, 100>,
}

// -------------------------------------------------------------- features

/// How a solid feature combines with the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignMode")]
pub enum Mode {
    /// Union with the part (the default).
    Add,
    /// Subtract from the part.
    Cut,
    /// Keep only the common volume.
    Intersect,
    /// Keep aside as a named body.
    Body,
}

/// An axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "DesignAxis")]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
}

/// A direction along an axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "DesignDirection")]
pub enum Direction {
    /// +X.
    #[serde(rename = "+X")]
    PlusX,
    /// −X.
    #[serde(rename = "-X")]
    MinusX,
    /// +Y.
    #[serde(rename = "+Y")]
    PlusY,
    /// −Y.
    #[serde(rename = "-Y")]
    MinusY,
    /// +Z.
    #[serde(rename = "+Z")]
    PlusZ,
    /// −Z.
    #[serde(rename = "-Z")]
    MinusZ,
}

/// Where a box's `at` point is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignAnchor")]
pub enum Anchor {
    /// The lowest corner (the default).
    Min,
    /// The centre.
    Center,
    /// The centre of the lowest face.
    BottomCenter,
}

/// Which way an extrusion goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignExtrudeDirection")]
pub enum ExtrudeDirection {
    /// Along the sketch plane's normal (the default).
    Normal,
    /// Against it.
    Reverse,
    /// Half the distance each side.
    Both,
}

/// A sketch's own axis, through its origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignSketchAxis")]
pub enum SketchAxis {
    /// The U axis.
    U,
    /// The V axis.
    V,
}

tag_fns!("type":
    tag_box = "box", tag_cylinder = "cylinder", tag_cone = "cone", tag_sphere = "sphere",
    tag_extrude = "extrude", tag_revolve = "revolve", tag_import = "import", tag_hole = "hole",
    tag_fillet = "fillet", tag_chamfer = "chamfer", tag_shell = "shell",
    tag_linear_pattern = "linear_pattern", tag_circular_pattern = "circular_pattern",
    tag_mirror = "mirror", tag_boolean = "boolean",
);

/// `box`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignBoxFeature", transform = tag_box)]
pub struct BoxFeature {
    /// Its ID.
    pub id: Name,
    /// How it combines with the part.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Mode")]
    pub mode: Option<Mode>,
    /// Its size along X, Y and Z.
    pub size: Point3,
    /// Where it is, by `anchor`.
    pub at: Point3,
    /// Which point `at` is.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Anchor")]
    pub anchor: Option<Anchor>,
}

/// `cylinder`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignCylinderFeature", transform = tag_cylinder)]
pub struct CylinderFeature {
    /// Its ID.
    pub id: Name,
    /// How it combines with the part.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Mode")]
    pub mode: Option<Mode>,
    /// Its diameter.
    pub diameter: Value,
    /// Its height.
    pub height: Value,
    /// The centre of its base.
    pub at: Point3,
    /// The axis it grows along, positive (default Z).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Axis")]
    pub axis: Option<Axis>,
}

/// `cone`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignConeFeature", transform = tag_cone)]
pub struct ConeFeature {
    /// Its ID.
    pub id: Name,
    /// How it combines with the part.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Mode")]
    pub mode: Option<Mode>,
    /// The diameter at its base.
    pub bottom_diameter: Value,
    /// The diameter at its top.
    pub top_diameter: Value,
    /// Its height.
    pub height: Value,
    /// The centre of its base.
    pub at: Point3,
    /// The axis it grows along, positive (default Z).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Axis")]
    pub axis: Option<Axis>,
}

/// `sphere`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignSphereFeature", transform = tag_sphere)]
pub struct SphereFeature {
    /// Its ID.
    pub id: Name,
    /// How it combines with the part.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Mode")]
    pub mode: Option<Mode>,
    /// Its diameter.
    pub diameter: Value,
    /// Its centre.
    pub at: Point3,
}

/// `extrude`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignExtrudeFeature", transform = tag_extrude)]
pub struct ExtrudeFeature {
    /// Its ID.
    pub id: Name,
    /// How it combines with the part.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Mode")]
    pub mode: Option<Mode>,
    /// The sketch to extrude.
    pub sketch: Name,
    /// How far.
    pub distance: Value,
    /// Which way (default along the normal).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ExtrudeDirection")]
    pub direction: Option<ExtrudeDirection>,
}

/// `revolve`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignRevolveFeature", transform = tag_revolve)]
pub struct RevolveFeature {
    /// Its ID.
    pub id: Name,
    /// How it combines with the part.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Mode")]
    pub mode: Option<Mode>,
    /// The sketch to turn.
    pub sketch: Name,
    /// The sketch axis to turn about.
    pub axis: SketchAxis,
    /// Degrees, 0 < angle ≤ 360 (default 360).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub angle: Option<Value>,
}

/// `import`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignImportFeature", transform = tag_import)]
pub struct ImportFeature {
    /// Its ID.
    pub id: Name,
    /// How it combines with the part.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Mode")]
    pub mode: Option<Mode>,
    /// The reference to import.
    pub reference: Name,
}

/// A hole's depth: a value, or through everything beyond its start.
#[derive(Clone, Debug, PartialEq)]
pub enum HoleDepth {
    /// A blind depth.
    Blind(Value),
    /// `"through"`.
    Through,
}

impl Serialize for HoleDepth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            HoleDepth::Blind(value) => value.serialize(serializer),
            HoleDepth::Through => serializer.serialize_str("through"),
        }
    }
}

impl<'de> Deserialize<'de> for HoleDepth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Blind(Value),
            Text(String),
        }
        match Raw::deserialize(deserializer) {
            Ok(Raw::Blind(value)) => Ok(HoleDepth::Blind(value)),
            Ok(Raw::Text(s)) if s == "through" => Ok(HoleDepth::Through),
            _ => Err(de::Error::custom("must be a value or \"through\"")),
        }
    }
}

impl JsonSchema for HoleDepth {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        "DesignHoleDepth".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "oneOf": [generator.subschema_for::<Value>(), { "const": "through" }]
        })
    }
}

/// A counterbore at a hole's start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignCounterbore")]
pub struct Counterbore {
    /// Its diameter.
    pub diameter: Value,
    /// Its depth.
    pub depth: Value,
}

/// A countersink at a hole's start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignCountersink")]
pub struct Countersink {
    /// Its diameter at the surface.
    pub diameter: Value,
    /// Its included angle, 60 to 120 degrees.
    pub angle: Value,
}

/// `hole`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignHoleFeature", transform = tag_hole)]
pub struct HoleFeature {
    /// Its ID.
    pub id: Name,
    /// Where each hole starts, on or above the surface (1 to 100).
    pub positions: List<Point3, 1, 100>,
    /// The drilling direction.
    pub axis: Direction,
    /// Its diameter.
    pub diameter: Value,
    /// Its depth.
    pub depth: HoleDepth,
    /// A counterbore.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Counterbore")]
    pub counterbore: Option<Counterbore>,
    /// A countersink.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Countersink")]
    pub countersink: Option<Countersink>,
}

/// The kind of edge a selector picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignEdgeKind")]
pub enum EdgeKind {
    /// A straight edge.
    Line,
    /// A circle or an arc.
    Circle,
    /// Any edge.
    Any,
}

/// The kind of face a selector picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignFaceKind")]
pub enum FaceKind {
    /// A planar face.
    Plane,
    /// A cylindrical face.
    Cylinder,
    /// Any face.
    Any,
}

/// The lowest or highest side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignSide")]
pub enum Side {
    /// The part's lowest extent.
    Min,
    /// The part's highest extent.
    Max,
}

/// Lying entirely at the part's lowest or highest extent along an axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignExtreme")]
pub struct Extreme {
    /// The axis.
    pub axis: Axis,
    /// Which side.
    pub side: Side,
}

/// An axis-aligned box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignBox")]
pub struct Region {
    /// Its lowest corner.
    pub min: Point3,
    /// Its highest corner.
    pub max: Point3,
}

fn min_properties_1(schema: &mut Schema) {
    schema.insert("minProperties".into(), 1.into());
}

/// Picks edges of the part by geometry: at least one filter, and an edge is
/// picked only if it passes every filter given.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignEdgeSelector", transform = min_properties_1)]
pub struct EdgeSelector {
    /// Only edges the named earlier feature added.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Name")]
    pub created_by: Option<Name>,
    /// The kind of edge.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "EdgeKind")]
    pub kind: Option<EdgeKind>,
    /// A straight edge parallel to this axis.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Axis")]
    pub parallel_to: Option<Axis>,
    /// At the part's lowest or highest extent.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Extreme")]
    pub extreme: Option<Extreme>,
    /// Inside this box.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Region")]
    pub within: Option<Region>,
}

/// The fields of an [`EdgeSelector`], before the "at least one" check.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct EdgeSelectorFields {
    #[serde(default, deserialize_with = "present")]
    created_by: Option<Name>,
    #[serde(default, deserialize_with = "present")]
    kind: Option<EdgeKind>,
    #[serde(default, deserialize_with = "present")]
    parallel_to: Option<Axis>,
    #[serde(default, deserialize_with = "present")]
    extreme: Option<Extreme>,
    #[serde(default, deserialize_with = "present")]
    within: Option<Region>,
}

/// A selector with no filter.
#[derive(Debug)]
pub struct EmptySelector;

impl fmt::Display for EmptySelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("must have at least one filter")
    }
}

impl<'de> Deserialize<'de> for EdgeSelector {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields = EdgeSelectorFields::deserialize(deserializer)?;
        Self::try_from(fields).map_err(de::Error::custom)
    }
}

impl TryFrom<EdgeSelectorFields> for EdgeSelector {
    type Error = EmptySelector;
    fn try_from(f: EdgeSelectorFields) -> Result<Self, EmptySelector> {
        let selector = EdgeSelector {
            created_by: f.created_by,
            kind: f.kind,
            parallel_to: f.parallel_to,
            extreme: f.extreme,
            within: f.within,
        };
        let any = selector.created_by.is_some()
            || selector.kind.is_some()
            || selector.parallel_to.is_some()
            || selector.extreme.is_some()
            || selector.within.is_some();
        if any {
            Ok(selector)
        } else {
            Err(EmptySelector)
        }
    }
}

/// Picks faces of the part by geometry: at least one filter, and a face is
/// picked only if it passes every filter given.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignFaceSelector", transform = min_properties_1)]
pub struct FaceSelector {
    /// Only faces the named earlier feature added.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Name")]
    pub created_by: Option<Name>,
    /// The kind of face.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "FaceKind")]
    pub kind: Option<FaceKind>,
    /// A planar face with this outward normal.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Direction")]
    pub normal: Option<Direction>,
    /// At the part's lowest or highest extent.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Extreme")]
    pub extreme: Option<Extreme>,
    /// Inside this box.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Region")]
    pub within: Option<Region>,
}

/// The fields of a [`FaceSelector`], before the "at least one" check.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct FaceSelectorFields {
    #[serde(default, deserialize_with = "present")]
    created_by: Option<Name>,
    #[serde(default, deserialize_with = "present")]
    kind: Option<FaceKind>,
    #[serde(default, deserialize_with = "present")]
    normal: Option<Direction>,
    #[serde(default, deserialize_with = "present")]
    extreme: Option<Extreme>,
    #[serde(default, deserialize_with = "present")]
    within: Option<Region>,
}

impl<'de> Deserialize<'de> for FaceSelector {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields = FaceSelectorFields::deserialize(deserializer)?;
        Self::try_from(fields).map_err(de::Error::custom)
    }
}

impl TryFrom<FaceSelectorFields> for FaceSelector {
    type Error = EmptySelector;
    fn try_from(f: FaceSelectorFields) -> Result<Self, EmptySelector> {
        let selector = FaceSelector {
            created_by: f.created_by,
            kind: f.kind,
            normal: f.normal,
            extreme: f.extreme,
            within: f.within,
        };
        let any = selector.created_by.is_some()
            || selector.kind.is_some()
            || selector.normal.is_some()
            || selector.extreme.is_some()
            || selector.within.is_some();
        if any {
            Ok(selector)
        } else {
            Err(EmptySelector)
        }
    }
}

/// `fillet`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignFilletFeature", transform = tag_fillet)]
pub struct FilletFeature {
    /// Its ID.
    pub id: Name,
    /// The edges to round.
    pub edges: EdgeSelector,
    /// The radius.
    pub radius: Value,
}

/// `chamfer`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignChamferFeature", transform = tag_chamfer)]
pub struct ChamferFeature {
    /// Its ID.
    pub id: Name,
    /// The edges to bevel.
    pub edges: EdgeSelector,
    /// The distance on both faces.
    pub distance: Value,
}

/// `shell`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignShellFeature", transform = tag_shell)]
pub struct ShellFeature {
    /// Its ID.
    pub id: Name,
    /// The faces to remove.
    pub open_faces: FaceSelector,
    /// The wall thickness.
    pub thickness: Value,
}

/// `linear_pattern`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignLinearPatternFeature", transform = tag_linear_pattern)]
pub struct LinearPatternFeature {
    /// Its ID.
    pub id: Name,
    /// The features to repeat.
    pub source: Names,
    /// The direction, a point used as a vector.
    pub direction: Point3,
    /// The distance between copies.
    pub spacing: Value,
    /// How many, the original included.
    pub count: Count,
}

/// The axis of a circular pattern.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignPatternAxis")]
pub struct PatternAxis {
    /// A point on the axis.
    pub origin: Point3,
    /// Its direction.
    pub direction: Axis,
}

/// `circular_pattern`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignCircularPatternFeature", transform = tag_circular_pattern)]
pub struct CircularPatternFeature {
    /// Its ID.
    pub id: Name,
    /// The features to repeat.
    pub source: Names,
    /// The axis to turn about.
    pub axis: PatternAxis,
    /// How many, the original included.
    pub count: Count,
    /// The angle they spread over (default 360).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub angle: Option<Value>,
}

/// `mirror`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignMirrorFeature", transform = tag_mirror)]
pub struct MirrorFeature {
    /// Its ID.
    pub id: Name,
    /// The features to mirror.
    pub source: Names,
    /// The mirror plane.
    pub plane: Plane,
}

/// How a boolean applies its bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignBooleanOperation")]
pub enum BooleanOperation {
    /// Union with the part.
    Add,
    /// Subtract from the part.
    Cut,
    /// Keep only the common volume.
    Intersect,
}

/// `boolean`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignBooleanFeature", transform = tag_boolean)]
pub struct BooleanFeature {
    /// Its ID.
    pub id: Name,
    /// How the bodies combine with the part.
    pub operation: BooleanOperation,
    /// The bodies, joined first.
    pub bodies: Names,
}

/// A feature: one step of the feature tree, by its `type`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Feature {
    /// A box.
    Box(BoxFeature),
    /// A cylinder.
    Cylinder(CylinderFeature),
    /// A cone.
    Cone(ConeFeature),
    /// A sphere.
    Sphere(SphereFeature),
    /// A sketch extruded.
    Extrude(ExtrudeFeature),
    /// A sketch revolved.
    Revolve(RevolveFeature),
    /// A referenced model.
    Import(ImportFeature),
    /// Holes.
    Hole(HoleFeature),
    /// Rounded edges.
    Fillet(FilletFeature),
    /// Bevelled edges.
    Chamfer(ChamferFeature),
    /// A hollowed part.
    Shell(ShellFeature),
    /// A linear pattern.
    LinearPattern(LinearPatternFeature),
    /// A circular pattern.
    CircularPattern(CircularPatternFeature),
    /// A mirror image.
    Mirror(MirrorFeature),
    /// Bodies applied to the part.
    Boolean(BooleanFeature),
}

impl Feature {
    /// The feature's ID.
    pub fn id(&self) -> &Name {
        match self {
            Feature::Box(f) => &f.id,
            Feature::Cylinder(f) => &f.id,
            Feature::Cone(f) => &f.id,
            Feature::Sphere(f) => &f.id,
            Feature::Extrude(f) => &f.id,
            Feature::Revolve(f) => &f.id,
            Feature::Import(f) => &f.id,
            Feature::Hole(f) => &f.id,
            Feature::Fillet(f) => &f.id,
            Feature::Chamfer(f) => &f.id,
            Feature::Shell(f) => &f.id,
            Feature::LinearPattern(f) => &f.id,
            Feature::CircularPattern(f) => &f.id,
            Feature::Mirror(f) => &f.id,
            Feature::Boolean(f) => &f.id,
        }
    }
}

impl JsonSchema for Feature {
    fn schema_name() -> Cow<'static, str> {
        "DesignFeature".into()
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A feature of the feature tree, by its `type`.",
            "oneOf": [
                generator.subschema_for::<BoxFeature>(),
                generator.subschema_for::<CylinderFeature>(),
                generator.subschema_for::<ConeFeature>(),
                generator.subschema_for::<SphereFeature>(),
                generator.subschema_for::<ExtrudeFeature>(),
                generator.subschema_for::<RevolveFeature>(),
                generator.subschema_for::<ImportFeature>(),
                generator.subschema_for::<HoleFeature>(),
                generator.subschema_for::<FilletFeature>(),
                generator.subschema_for::<ChamferFeature>(),
                generator.subschema_for::<ShellFeature>(),
                generator.subschema_for::<LinearPatternFeature>(),
                generator.subschema_for::<CircularPatternFeature>(),
                generator.subschema_for::<MirrorFeature>(),
                generator.subschema_for::<BooleanFeature>(),
            ]
        })
    }
}

// ------------------------------------------------------------------ split

/// How the worker chooses the cuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignSplitMode")]
pub enum SplitMode {
    /// The worker chooses the cuts.
    Auto,
    /// Cut at the planes given.
    Planes,
}

/// How pieces join across a cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "DesignJointKind")]
pub enum JointKind {
    /// Pins on one face, holes on the other.
    Pin,
    /// Holes on both faces and separate dowels.
    Dowel,
    /// A dovetail key across each cut.
    Dovetail,
    /// Flat faces, to glue.
    None,
}

/// The joint across each cut.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignJoint")]
pub struct Joint {
    /// The kind of joint.
    pub kind: JointKind,
    /// Pin or dowel diameter (default 5).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub diameter: Option<Value>,
    /// Pin or dowel length (default 8).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub length: Option<Value>,
    /// Pins or dowels per cut, 1 to 8 (default 2).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Int<1, 8>")]
    pub count: Option<Int<1, 8>>,
    /// The gap between the joining parts, 0 to 1 mm.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Value")]
    pub clearance: Option<Value>,
}

fn split_planes_rule(schema: &mut Schema) {
    let object = schema.ensure_object();
    object.insert(
        "if".into(),
        serde_json::json!({ "properties": { "mode": { "const": "planes" } } }),
    );
    object.insert("then".into(), serde_json::json!({ "required": ["planes"] }));
    object.insert(
        "else".into(),
        serde_json::json!({ "not": { "required": ["planes"] } }),
    );
}

/// Cut the finished part into pieces that fit the target printer. `planes`
/// is given exactly when `mode` is `planes`.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "DesignSplit", transform = split_planes_rule)]
pub struct Split {
    /// How the cuts are chosen.
    pub mode: SplitMode,
    /// The cut planes (1 to 8), for `planes` only.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "List<Plane, 1, 8>")]
    pub planes: Option<List<Plane, 1, 8>>,
    /// The joint across each cut.
    pub joint: Joint,
}

/// The fields of a [`Split`], before the `planes` rule.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct SplitFields {
    mode: SplitMode,
    #[serde(default, deserialize_with = "present")]
    planes: Option<List<Plane, 1, 8>>,
    joint: Joint,
}

/// A split whose `planes` does not match its `mode`.
#[derive(Debug)]
pub struct PlanesMismatch;

impl fmt::Display for PlanesMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("must give planes exactly when mode is planes")
    }
}

impl<'de> Deserialize<'de> for Split {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields = SplitFields::deserialize(deserializer)?;
        Self::try_from(fields).map_err(de::Error::custom)
    }
}

impl TryFrom<SplitFields> for Split {
    type Error = PlanesMismatch;
    fn try_from(f: SplitFields) -> Result<Self, PlanesMismatch> {
        if (f.mode == SplitMode::Planes) != f.planes.is_some() {
            return Err(PlanesMismatch);
        }
        Ok(Split {
            mode: f.mode,
            planes: f.planes,
            joint: f.joint,
        })
    }
}
