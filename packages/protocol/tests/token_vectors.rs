//! `token_canonical_encoding_vectors`: the fixed vectors in
//! `tests/vectors/token.json` were produced by an independent implementation
//! of the spec. This crate must reproduce their canonical bytes and
//! signatures exactly, and verify them. The keys are test-only.

use refab_protocol::{ApprovalClaims, ApprovalToken, KeyId, TokenKeySet, TokenSigner};
use serde_json::{Value, json};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex32(s: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

fn vectors() -> Vec<Value> {
    let text = include_str!("vectors/token.json");
    let doc: Value = serde_json::from_str(text).unwrap();
    doc["vectors"].as_array().unwrap().clone()
}

#[test]
fn token_canonical_encoding_vectors() {
    let all = vectors();
    assert!(all.len() >= 3);
    for v in all {
        let name = v["name"].as_str().unwrap();
        let claims: ApprovalClaims = serde_json::from_value(v["claims"].clone()).unwrap();

        // Canonical bytes.
        assert_eq!(
            hex(&claims.canonical_bytes()),
            v["canonical_hex"].as_str().unwrap(),
            "{name}"
        );

        // Signature (Ed25519 is deterministic) and public key.
        let kid = KeyId::parse(v["kid"].as_str().unwrap()).unwrap();
        let secret = unhex32(v["test_only_secret_key_hex"].as_str().unwrap());
        let signer = TokenSigner::from_secret_bytes(kid.clone(), &secret);
        let public = signer.public_key();
        assert_eq!(
            serde_json::to_value(&public).unwrap()["public_key"],
            v["public_key_hex"],
            "{name}"
        );
        let token = ApprovalToken::mint(claims.clone(), &signer).unwrap();
        assert_eq!(
            hex(&token.signature_bytes()),
            v["signature_hex"].as_str().unwrap(),
            "{name}"
        );

        // The vector's wire token verifies against its public key alone.
        let wire = json!({"claims": v["claims"], "kid": v["kid"], "sig": v["signature_hex"]});
        let parsed: ApprovalToken = serde_json::from_value(wire).unwrap();
        let keys: TokenKeySet = serde_json::from_value(json!({
            "keys": [{"kid": v["kid"], "alg": "Ed25519", "public_key": v["public_key_hex"]}]
        }))
        .unwrap();
        assert_eq!(
            parsed.verify(&keys.verifier().unwrap()).unwrap(),
            &claims,
            "{name}"
        );
    }
}
