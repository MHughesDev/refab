//! JSON Schema export for the app (draft-07). `just schema` writes
//! `packages/config-schema/schema/settings.schema.json`: one definition per
//! resolved view and the agent grant, plus the field table (key, view,
//! layers, owner, class, agent bounds, inheritance) under `x-refab-fields`, so the
//! app knows which fields are human-only. It also writes
//! `printer-profile.schema.json`, the effective printer profile.

use schemars::generate::{SchemaGenerator, SchemaSettings};
use serde_json::{Value, json};

use crate::fields::FIELDS;
use crate::grant::{AgentAccess, AgentGrant, GRANT_FIELD_OWNER, GRANT_FIELDS};
use crate::profile::EffectiveProfile;
use crate::views::{
    LocalPrinterSettings, ResolvedBridge, ResolvedInstall, ResolvedJob, ResolvedLocation,
    ResolvedPrinter,
};

/// The schema file name.
pub const SCHEMA_FILE: &str = "settings.schema.json";
/// The printer profile's schema file name.
pub const PROFILE_SCHEMA_FILE: &str = "printer-profile.schema.json";

fn field_table() -> Value {
    let mut rows: Vec<Value> = FIELDS
        .iter()
        .map(|f| {
            let mut row = json!({
                "key": f.key,
                "view": f.view,
                "scopes": f.scopes,
                "default": f.default_value(),
                "class": f.class,
            });
            let owner = serde_json::to_value(f.owner).expect("an owner serializes");
            row.as_object_mut()
                .expect("an object")
                .extend(owner.as_object().expect("an object").clone());
            if let Some(i) = f.inherits {
                row["inherits"] = json!(i);
            }
            row
        })
        .collect();
    rows.extend(GRANT_FIELDS.iter().map(|k| {
        json!({
            "key": k,
            "view": "grant",
            "scopes": [],
            "owner": GRANT_FIELD_OWNER.name(),
            "class": "safety",
        })
    }));
    Value::Array(rows)
}

/// The settings schema: every view as a definition, any of them at the root.
pub fn settings_schema() -> Value {
    let mut generator: SchemaGenerator =
        SchemaSettings::draft07().for_deserialize().into_generator();
    let roots = [
        generator.subschema_for::<ResolvedInstall>().to_value(),
        generator.subschema_for::<ResolvedLocation>().to_value(),
        generator.subschema_for::<ResolvedBridge>().to_value(),
        generator.subschema_for::<ResolvedPrinter>().to_value(),
        generator.subschema_for::<ResolvedJob>().to_value(),
        generator.subschema_for::<LocalPrinterSettings>().to_value(),
        generator.subschema_for::<AgentGrant>().to_value(),
        generator.subschema_for::<AgentAccess>().to_value(),
    ];
    let definitions = generator.take_definitions(true);
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "RefabSettings",
        "description": "Refab resolved settings v0 (configuration spec). Generated from packages/config-schema (Rust); do not edit.",
        "anyOf": roots,
        "definitions": definitions,
        "x-refab-fields": field_table(),
    })
}

/// The effective printer profile as `GET /v1/printers/{id}/profile` serves
/// it (`printers-api.md`, "Printer profile"), without its `printer_id`.
pub fn profile_schema() -> Value {
    let mut generator: SchemaGenerator = SchemaSettings::draft07().for_serialize().into_generator();
    let mut root = generator.root_schema_for::<EffectiveProfile>().to_value();
    root["description"] = json!(
        "A printer's effective profile (printers-api spec, \"Printer profile\"). Generated from packages/config-schema (Rust); do not edit."
    );
    root
}

/// Every schema file: `(file name, schema)`.
pub fn schema_files() -> Vec<(&'static str, Value)> {
    vec![
        (SCHEMA_FILE, settings_schema()),
        (PROFILE_SCHEMA_FILE, profile_schema()),
    ]
}

/// A schema file's exact bytes: pretty JSON with a trailing newline.
pub fn render(schema: &Value) -> String {
    let mut text = serde_json::to_string_pretty(schema).expect("a JSON value serializes");
    text.push('\n');
    text
}
