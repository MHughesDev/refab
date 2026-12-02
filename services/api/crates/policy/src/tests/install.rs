//! The approval token after ADR-0028. There are no accounts, but the token
//! keeps its `account_id` claim as the fixed ID of this install, so its
//! encoding and the protocol's test vectors do not change.

use refab_protocol::{Approval, ApprovalClaims, PrinterId};
use serde_json::Value;

use super::fixtures::*;
use crate::{Actor, Grounds};

/// The protocol's token vectors (packages/protocol/tests/vectors/token.json),
/// produced by an independent implementation of the spec.
const VECTORS: &str = include_str!("../../../../../../packages/protocol/tests/vectors/token.json");

/// FNV-1a 64 of the vectors file, line endings normalised, as it stood
/// before ADR-0028 (commit 1e8d370). A changed vector changes it.
const VECTORS_FNV1A64: u64 = 0xdea4_32c5_ed70_b706;
const VECTORS_LEN: usize = 6572;

fn fnv1a64(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn vectors() -> Vec<Value> {
    let doc: Value = serde_json::from_str(VECTORS).unwrap();
    doc["vectors"].as_array().unwrap().clone()
}

#[test]
fn token_vectors_unchanged() {
    // The vectors are the ones from before the single-install change.
    let bytes = || VECTORS.bytes().filter(|b| *b != b'\r');
    assert_eq!(
        (bytes().count(), fnv1a64(bytes())),
        (VECTORS_LEN, VECTORS_FNV1A64),
        "packages/protocol/tests/vectors/token.json changed"
    );

    // Every vector still carries `account_id`, now the fixed install ID,
    // and the claims still encode to the same canonical bytes.
    let all = vectors();
    assert_eq!(all.len(), 3);
    for v in &all {
        let name = v["name"].as_str().unwrap();
        let install_id = v["claims"]["account_id"].as_str().unwrap();
        assert!(install_id.starts_with("acc_"), "{name}");
        let claims: ApprovalClaims = serde_json::from_value(v["claims"].clone()).unwrap();
        assert_eq!(claims.account_id.as_str(), install_id, "{name}");
        assert_eq!(
            hex(&claims.canonical_bytes()),
            v["canonical_hex"].as_str().unwrap(),
            "{name}"
        );
    }

    // A person's approval from the policy (here the tray) fills the
    // token's `human` approval; with the install ID in `account_id` the
    // claims are byte for byte the protocol's vector.
    let v = all
        .iter()
        .find(|v| v["name"] == "human_without_bed_clear")
        .unwrap();
    let vector: ApprovalClaims = serde_json::from_value(v["claims"].clone()).unwrap();
    let Approval::Human { by_user, at } = &vector.approval else {
        panic!("a human vector")
    };
    let mut w = World::always_ask();
    w.printer_id = PrinterId::parse(v["claims"]["printer_id"].as_str().unwrap()).unwrap();
    w.now = *at;
    let d = w.decide(&Actor::tray(by_user.clone()), &start(pla_job()));
    let Some(Grounds::Person {
        by_user, at: when, ..
    }) = d.grounds().cloned()
    else {
        panic!("{d:?}")
    };
    let minted = ApprovalClaims {
        approval: Approval::Human { by_user, at: when },
        ..vector.clone()
    };
    assert_eq!(minted, vector);
    assert_eq!(
        hex(&minted.canonical_bytes()),
        v["canonical_hex"].as_str().unwrap()
    );
}
