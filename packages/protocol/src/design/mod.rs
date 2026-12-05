//! The design document, schema version 1 (`docs/specs/design-document.md`,
//! ADR-0031): the part the Refab Assistant designs, as data. Nothing in it
//! is ever evaluated as code: arithmetic is a JSON tree ([`Expr`]), never a
//! string expression, and every object is closed (no field the schema does
//! not name).
//!
//! The types accept exactly the documents the spec's JSON Schema accepts;
//! [`schema`] exports their JSON Schema, and a test checks it equals the
//! spec's. [`parse`] runs the parse and schema stages of "Checking and
//! refusal" and names each refusal; the semantic checks are the server's
//! and the CAD worker's.

mod check;
mod prim;
mod types;

#[cfg(test)]
mod tests;

use schemars::generate::SchemaSettings;
use serde_json::Value as Json;

pub use check::{
    DesignError, DesignErrorCode, DesignInvalid, MAX_DEPTH, MAX_DOCUMENT_BYTES, MAX_ERRORS, parse,
};
pub use prim::{
    Count, Expr, Int, List, Name, Names, Number, Op, ParamRef, Point2, Point3, Text, Value,
};
pub use types::{
    Anchor, Axis, BooleanFeature, BooleanOperation, BoxFeature, ChamferFeature, Circle,
    CircularPatternFeature, ConeFeature, Counterbore, Countersink, CylinderFeature, DesignDocument,
    Direction, EdgeKind, EdgeSelector, EmptySelector, Extreme, ExtrudeDirection, ExtrudeFeature,
    FaceKind, FaceSelector, Feature, FilletFeature, HoleDepth, HoleFeature, ImportFeature, Joint,
    JointKind, LinearPatternFeature, MirrorFeature, Mode, Parameter, Parameters, PatternAxis,
    Plane, PlaneBase, PlanesMismatch, Polygon, Rectangle, Reference, ReferenceKind,
    ReferenceSource, Region, RegularPolygon, RevolveFeature, SchemaVersion, Shape, ShapeOp,
    ShellFeature, Side, Sketch, SketchAxis, Slot, SphereFeature, Split, SplitMode, Unit, Units,
};

/// The `$id` of the design document's JSON Schema, version 1.
pub const SCHEMA_ID: &str = "https://refab.ai/schemas/design-document/v1.json";

/// The design document's JSON Schema (draft 2020-12), generated from the
/// types: `packages/protocol/schema/design-document.schema.json`.
pub fn schema() -> Json {
    let generator = SchemaSettings::draft2020_12()
        .for_deserialize()
        .into_generator();
    let mut schema = generator
        .into_root_schema_for::<DesignDocument>()
        .to_value();
    if let Some(object) = schema.as_object_mut() {
        // `$schema` first, then `$id`, as in the spec.
        let rest = std::mem::take(object);
        object.insert(
            "$schema".into(),
            "https://json-schema.org/draft/2020-12/schema".into(),
        );
        object.insert("$id".into(), SCHEMA_ID.into());
        for (key, value) in rest {
            if key != "$schema" {
                object.insert(key, value);
            }
        }
    }
    schema
}

/// The bundle's roots for the design document (`schema.rs`): the document
/// and the refusal a reader answers with.
pub fn schema_roots(generator: &mut schemars::SchemaGenerator) -> Vec<Json> {
    vec![
        generator.subschema_for::<DesignDocument>().to_value(),
        generator.subschema_for::<DesignInvalid>().to_value(),
    ]
}
