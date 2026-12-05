//! Approval token tests: sign and verify, tampering with every bound claim,
//! wrong keys, lifetime bounds. All keys here are test-only.

use super::test_keys::{test_only_signer, verifier_for};
use super::*;
use serde_json::{Value, json};

const U: &str = "01JD7X8K3M5N6P7Q8R9S0T1V2W";
const V: &str = "01JD7X8K3M5N6P7Q8R9S0T1V2X";

fn id(prefix: &str) -> String {
    format!("{prefix}_{U}")
}

fn other(prefix: &str) -> Value {
    json!(format!("{prefix}_{V}"))
}

fn human_claims() -> Value {
    json!({
        "token_id": id("tok"), "account_id": id("acc"), "device_id": id("dev"),
        "printer_id": id("prn"), "job_id": id("job"), "gcode_sha256": "ab".repeat(32),
        "approval": {"kind": "human", "by_user": id("usr"), "at": "2026-12-02T15:30:00Z"},
        "bed_clear": {"kind": "confirmed", "by_user": id("usr"), "at": "2026-12-02T15:30:30Z"},
        "issued_at": "2026-12-02T15:31:00Z", "expires_at": "2026-12-02T15:41:00Z"
    })
}

fn standing_claims() -> Value {
    let mut c = human_claims();
    c["approval"] = json!({
        "kind": "standing", "ack_by_user": id("usr"), "ack_at": "2026-11-30T20:00:00Z",
        "limits": {"agent_id": id("agt"), "materials": ["PLA", "PETG"],
                   "max_nozzle_c": 240, "max_bed_c": 70, "max_duration_s": 28800}
    });
    c["bed_clear"] =
        json!({"kind": "standing_ack", "by_user": id("usr"), "at": "2026-11-30T20:00:00Z"});
    // A standing token lives at most 120 s (ADR-0047).
    c["expires_at"] = json!("2026-12-02T15:33:00Z");
    c
}

#[test]
fn standing_token_lifetime_over_120s_refused_at_mint() {
    let mut c = standing_claims();
    c["expires_at"] = json!("2026-12-02T15:33:01Z");
    assert_eq!(
        ApprovalToken::mint(claims(c), &signer_a()),
        Err(TokenError::StandingLifetimeTooLong)
    );
    // A human token may live up to 600 s.
    assert!(ApprovalToken::mint(claims(human_claims()), &signer_a()).is_ok());
}

fn without_bed_clear() -> Value {
    let mut c = human_claims();
    c.as_object_mut().unwrap().remove("bed_clear");
    c
}

fn claims(value: Value) -> ApprovalClaims {
    serde_json::from_value(value).unwrap()
}

fn signer_a() -> TokenSigner {
    test_only_signer("test-only-a", 7)
}

fn mint(value: Value) -> ApprovalToken {
    ApprovalToken::mint(claims(value), &signer_a()).unwrap()
}

#[test]
fn token_sign_verify_ok() {
    let signer = signer_a();
    let keys = verifier_for(&[&signer]);
    for value in [human_claims(), standing_claims(), without_bed_clear()] {
        let token = ApprovalToken::mint(claims(value.clone()), &signer).unwrap();
        assert_eq!(token.verify(&keys).unwrap(), &claims(value));
        // Survives the wire.
        let back: ApprovalToken =
            serde_json::from_str(&serde_json::to_string(&token).unwrap()).unwrap();
        assert_eq!(back.verify(&keys).unwrap(), token.unverified_claims());
    }
}

/// Change claims on the wire; verification must fail with a bad signature.
fn assert_tamper_fails(base: Value, tamper: impl Fn(&mut Value)) {
    let signer = signer_a();
    let keys = verifier_for(&[&signer]);
    let token = ApprovalToken::mint(claims(base), &signer).unwrap();
    let mut wire = serde_json::to_value(&token).unwrap();
    let before = wire.clone();
    tamper(&mut wire["claims"]);
    assert_ne!(wire, before, "the tamper changed nothing");
    let tampered: ApprovalToken = serde_json::from_value(wire).unwrap();
    assert_eq!(tampered.verify(&keys), Err(TokenError::BadSignature));
}

macro_rules! tamper_tests {
    ($($name:ident: $base:expr, |$c:ident| $body:expr;)*) => {$(
        #[test]
        fn $name() {
            assert_tamper_fails($base, |$c: &mut Value| { $body; });
        }
    )*};
}

tamper_tests! {
    token_tampered_token_id_fails: human_claims(), |c| c["token_id"] = other("tok");
    token_tampered_account_id_fails: human_claims(), |c| c["account_id"] = other("acc");
    token_tampered_device_id_fails: human_claims(), |c| c["device_id"] = other("dev");
    token_tampered_printer_id_fails: human_claims(), |c| c["printer_id"] = other("prn");
    token_tampered_job_id_fails: human_claims(), |c| c["job_id"] = other("job");
    token_tampered_gcode_sha256_fails: human_claims(), |c| c["gcode_sha256"] = json!("cd".repeat(32));
    token_tampered_approval_kind_fails: human_claims(), |c| c["approval"] = standing_claims()["approval"].clone();
    token_tampered_approval_by_user_fails: human_claims(), |c| c["approval"]["by_user"] = other("usr");
    token_tampered_approval_at_fails: human_claims(), |c| c["approval"]["at"] = json!("2026-12-02T15:30:01Z");
    token_tampered_approval_ack_by_user_fails: standing_claims(), |c| c["approval"]["ack_by_user"] = other("usr");
    token_tampered_approval_ack_at_fails: standing_claims(), |c| c["approval"]["ack_at"] = json!("2026-11-30T20:00:01Z");
    token_tampered_limits_agent_id_fails: standing_claims(), |c| c["approval"]["limits"]["agent_id"] = other("agt");
    token_tampered_limits_materials_fails: standing_claims(), |c| c["approval"]["limits"]["materials"] = json!(["PLA", "PETG", "ABS"]);
    token_tampered_limits_materials_order_fails: standing_claims(), |c| c["approval"]["limits"]["materials"] = json!(["PETG", "PLA"]);
    token_tampered_limits_max_nozzle_c_fails: standing_claims(), |c| c["approval"]["limits"]["max_nozzle_c"] = json!(260);
    token_tampered_limits_max_bed_c_fails: standing_claims(), |c| c["approval"]["limits"]["max_bed_c"] = json!(90);
    token_tampered_limits_max_duration_s_fails: standing_claims(), |c| c["approval"]["limits"]["max_duration_s"] = json!(28801);
    token_tampered_bed_clear_removed_fails: human_claims(), |c| c.as_object_mut().unwrap().remove("bed_clear");
    token_tampered_bed_clear_added_fails: without_bed_clear(), |c| c["bed_clear"] = human_claims()["bed_clear"].clone();
    token_tampered_bed_clear_kind_fails: standing_claims(), |c| c["bed_clear"]["kind"] = json!("confirmed");
    token_tampered_bed_clear_by_user_fails: human_claims(), |c| c["bed_clear"]["by_user"] = other("usr");
    token_tampered_bed_clear_at_fails: human_claims(), |c| c["bed_clear"]["at"] = json!("2026-12-02T15:30:31Z");
    token_tampered_issued_at_fails: human_claims(), |c| c["issued_at"] = json!("2026-12-02T15:32:00Z");
    token_tampered_expires_at_fails: human_claims(), |c| c["expires_at"] = json!("2026-12-02T15:40:00Z");
}

#[test]
fn token_tampered_signature_or_kid_fails() {
    let a = signer_a();
    let b = test_only_signer("test-only-b", 8);
    let keys = verifier_for(&[&a, &b]);
    let mut wire = serde_json::to_value(mint(human_claims())).unwrap();
    // Flip bits in the first signature byte.
    let sig = wire["sig"].as_str().unwrap().to_owned();
    let first = if sig.starts_with('0') { "1" } else { "0" };
    wire["sig"] = json!(format!("{first}{}", &sig[1..]));
    let t: ApprovalToken = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(t.verify(&keys), Err(TokenError::BadSignature));
    // Point kid at another pinned key.
    wire["sig"] = json!(sig);
    wire["kid"] = json!("test-only-b");
    let t: ApprovalToken = serde_json::from_value(wire).unwrap();
    assert_eq!(t.verify(&keys), Err(TokenError::BadSignature));
}

#[test]
fn token_wrong_key_fails() {
    let token = mint(human_claims());
    // Same kid, a different key pinned.
    let impostor = test_only_signer("test-only-a", 9);
    assert_eq!(
        token.verify(&verifier_for(&[&impostor])),
        Err(TokenError::BadSignature)
    );
    // The kid is not pinned at all.
    let other_kid = test_only_signer("test-only-b", 7);
    assert_eq!(
        token.verify(&verifier_for(&[&other_kid])),
        Err(TokenError::UnknownKey)
    );
}

#[test]
fn token_life_over_10_min_refused_at_mint() {
    let signer = signer_a();
    let mut value = human_claims();
    value["expires_at"] = json!("2026-12-02T15:41:00Z");
    assert!(ApprovalToken::mint(claims(value.clone()), &signer).is_ok());
    value["expires_at"] = json!("2026-12-02T15:41:01Z");
    assert_eq!(
        ApprovalToken::mint(claims(value.clone()), &signer),
        Err(TokenError::LifetimeTooLong)
    );
    value["expires_at"] = json!("2026-12-02T15:31:00Z");
    assert_eq!(
        ApprovalToken::mint(claims(value), &signer),
        Err(TokenError::LifetimeNotPositive)
    );
}

#[test]
fn token_life_over_10_min_refused_at_verify() {
    // Signed outside `mint` (as a buggy signer would) with an 11-minute life.
    let signer = signer_a();
    let mut value = human_claims();
    value["expires_at"] = json!("2026-12-02T15:42:00Z");
    let c = claims(value);
    let sig = signer.key.sign(&c.canonical_bytes());
    let token = ApprovalToken {
        claims: c,
        kid: signer.kid.clone(),
        sig: SignatureHex(Hex(sig.to_bytes())),
    };
    assert_eq!(
        token.verify(&verifier_for(&[&signer])),
        Err(TokenError::LifetimeTooLong)
    );
}

#[test]
fn standing_ack_needs_matching_standing_approval() {
    let signer = signer_a();
    let mut value = human_claims();
    value["bed_clear"] = standing_claims()["bed_clear"].clone();
    assert_eq!(
        ApprovalToken::mint(claims(value), &signer),
        Err(TokenError::StandingAckMismatch)
    );
    let mut value = standing_claims();
    value["bed_clear"]["by_user"] = other("usr");
    assert_eq!(
        ApprovalToken::mint(claims(value), &signer),
        Err(TokenError::StandingAckMismatch)
    );
    let mut value = standing_claims();
    value["bed_clear"]["at"] = json!("2026-11-30T20:00:01Z");
    assert_eq!(
        ApprovalToken::mint(claims(value), &signer),
        Err(TokenError::StandingAckMismatch)
    );
}

#[test]
fn token_expiry() {
    let c = claims(human_claims());
    assert!(!c.is_expired_at("2026-12-02T15:40:59Z".parse().unwrap()));
    assert!(c.is_expired_at("2026-12-02T15:41:00Z".parse().unwrap()));
    assert_eq!(c.lifetime_secs(), 600);
    assert!(c.approval.is_human());
}

#[test]
fn signing_key_and_signature_redacted_in_debug() {
    let signer = signer_a();
    assert!(format!("{signer:?}").contains("<redacted>"));
    let token = mint(human_claims());
    let sig_hex = serde_json::to_value(&token).unwrap()["sig"]
        .as_str()
        .unwrap()
        .to_owned();
    let debug = format!("{token:?} {token:#?}");
    assert!(!debug.contains(&sig_hex), "{debug}");
}

#[test]
fn key_set_rejects_duplicates_and_weak_keys() {
    let a = signer_a();
    let set = TokenKeySet {
        keys: vec![a.public_key(), a.public_key()],
    };
    assert!(matches!(set.verifier(), Err(KeySetError::DuplicateKid(_))));
    // The identity point (y = 1) is a small-order key.
    let mut bytes = [0u8; 32];
    bytes[0] = 1;
    let weak = TokenKey {
        public_key: PublicKeyHex(Hex(bytes)),
        ..a.public_key()
    };
    assert!(matches!(
        TokenKeySet { keys: vec![weak] }.verifier(),
        Err(KeySetError::InvalidKey(_))
    ));
    let json = serde_json::to_value(TokenKeySet {
        keys: vec![a.public_key()],
    })
    .unwrap();
    assert_eq!(json["keys"][0]["alg"], "Ed25519");
    assert_eq!(json["keys"][0]["public_key"].as_str().unwrap().len(), 64);
}

#[test]
fn signature_hex_must_be_lower_case_and_exact_length() {
    let mut wire = serde_json::to_value(mint(human_claims())).unwrap();
    let sig = wire["sig"].as_str().unwrap().to_owned();
    wire["sig"] = json!("AB".repeat(64));
    assert!(serde_json::from_value::<ApprovalToken>(wire.clone()).is_err());
    wire["sig"] = json!(&sig[2..]);
    assert!(serde_json::from_value::<ApprovalToken>(wire).is_err());
}
