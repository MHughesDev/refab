//! JSON Schema export (draft-07). `just schema` writes these files to
//! `packages/protocol/schema/`; the TypeScript and Python models are
//! generated from `protocol.schema.json`.

use schemars::JsonSchema;
use schemars::generate::{SchemaGenerator, SchemaSettings};
use serde_json::{Value, json};

use crate::envelope::{BridgeMessage, HubMessage};
use crate::pairing::{
    AuthErrorBody, ChallengeRequest, ChallengeResponse, PairRequest, PairResponse, SessionRequest,
    SessionResponse,
};
use crate::token::{ApprovalToken, TokenKeySet};

/// The draft-07 generator every export uses.
fn generator() -> SchemaGenerator {
    SchemaSettings::draft07().for_deserialize().into_generator()
}

fn root<T: JsonSchema>() -> Value {
    generator().into_root_schema_for::<T>().to_value()
}

/// Every schema file: `(file name, schema)`, in a fixed order.
pub fn schema_files() -> Vec<(&'static str, Value)> {
    vec![
        ("bridge-message.schema.json", root::<BridgeMessage>()),
        ("hub-message.schema.json", root::<HubMessage>()),
        ("approval-token.schema.json", root::<ApprovalToken>()),
        ("token-key-set.schema.json", root::<TokenKeySet>()),
        ("protocol.schema.json", bundle()),
    ]
}

/// One schema holding every definition; its root is any of the top-level
/// types: the four socket and token types, then the pairing and
/// device-auth request and answer bodies (HTTP). The code generators read
/// this file.
pub fn bundle() -> Value {
    let mut generator = generator();
    let roots = [
        generator.subschema_for::<BridgeMessage>().to_value(),
        generator.subschema_for::<HubMessage>().to_value(),
        generator.subschema_for::<ApprovalToken>().to_value(),
        generator.subschema_for::<TokenKeySet>().to_value(),
        generator.subschema_for::<PairRequest>().to_value(),
        generator.subschema_for::<PairResponse>().to_value(),
        generator.subschema_for::<ChallengeRequest>().to_value(),
        generator.subschema_for::<ChallengeResponse>().to_value(),
        generator.subschema_for::<SessionRequest>().to_value(),
        generator.subschema_for::<SessionResponse>().to_value(),
        generator.subschema_for::<AuthErrorBody>().to_value(),
    ];
    let definitions = generator.take_definitions(true);
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "RefabProtocol",
        "description": "Refab bridge <-> hub protocol v0. Generated from packages/protocol (Rust); do not edit.",
        "anyOf": roots,
        "definitions": definitions,
    })
}

/// A schema file's exact bytes: pretty JSON with a trailing newline.
pub fn render(schema: &Value) -> String {
    let mut text = serde_json::to_string_pretty(schema).expect("a JSON value serializes");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The committed files equal what the code generates (`just schema`).
    #[test]
    fn schema_files_match_generated() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema");
        for (name, schema) in schema_files() {
            let committed = std::fs::read_to_string(dir.join(name))
                .unwrap_or_else(|e| panic!("{name}: {e}; run `just schema`"));
            assert!(
                committed == render(&schema),
                "{name} is stale; run `just schema`"
            );
        }
    }

    #[test]
    fn command_schema_requires_expires_at() {
        let bundle = bundle();
        let required = &bundle["definitions"]["Command"]["required"];
        assert!(
            required.as_array().unwrap().contains(&json!("expires_at")),
            "{required}"
        );
    }
}
