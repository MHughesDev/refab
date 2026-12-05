//! Every derivation against fixed vectors (computed independently with
//! Python's hmac/hashlib and `cryptography`), and a test for every reject
//! rule of the spec.

use std::net::{IpAddr, SocketAddr};

use proptest::prelude::*;

use super::*;

const NOW: u64 = 1_790_000_000;

fn secret() -> LinkSecret {
    let mut b = [0u8; 32];
    for (i, x) in b.iter_mut().enumerate() {
        *x = i as u8;
    }
    LinkSecret::new(b)
}

fn other() -> Derived {
    LinkSecret::new([7u8; 32]).derive()
}

fn h(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn addrs(list: &[&str]) -> Vec<SocketAddr> {
    list.iter().map(|a| a.parse().unwrap()).collect()
}

fn loopback_ok(_: IpAddr) -> bool {
    true
}

#[test]
fn derived_keys_match_vectors() {
    let d = secret().derive();
    assert_eq!(
        to_hex(&d.k_rec),
        "c5ebad4844f76bb40d879a92a7fb3c70b4f23448605b410ff3fb6bf53d5e69ae"
    );
    assert_eq!(
        to_hex(&d.k_mac),
        "7783800e152f30e2e1fe4e73e9298b21f06ac9f8cbe301a4a54fe28120531230"
    );
}

#[test]
fn slots_and_seeds_match_vectors() {
    assert_eq!(hour(NOW), 497_222);
    assert_eq!(slot(NOW), 5_966_666);
    assert_eq!(
        to_hex(&pc_record_seed(&secret(), hour(NOW))),
        "ada95aa03ed789d013f2ac4690f36fcbc6568568f6b2f54334762a2fc88a393e"
    );
    assert_eq!(
        to_hex(&knock_record_seed(&secret(), slot(NOW))),
        "43deb327cc9e7121d9a806a042fffb634dbd9e84cd09375887942643db02dc77"
    );
    assert_ne!(
        pc_record_seed(&secret(), hour(NOW)),
        pc_record_seed(&secret(), hour(NOW) + 1)
    );
}

#[test]
fn tag_matches_vector() {
    assert_eq!(
        to_hex(&tag(&secret().derive(), slot(NOW))),
        "1f30bb457a11c4be"
    );
}

#[test]
fn knock_matches_vector() {
    let k = encode_knock(
        &secret().derive(),
        Direction::PhoneToPc,
        slot(NOW),
        NOW,
        [0xaa; 16],
    );
    assert_eq!(
        k.to_vec(),
        h(
            "52464b311f30bb457a11c4be000000006ab13b80aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa498170b9be3b51fa"
        )
    );
}

#[test]
fn pc_record_matches_vector_and_opens() {
    let d = secret().derive();
    let rec = PcRecord {
        addrs: addrs(&["203.0.113.5:47102", "[2001:db8::5]:47102"]),
        at: NOW,
    };
    let mut nonce = [0u8; 12];
    for (i, x) in nonce.iter_mut().enumerate() {
        *x = i as u8;
    }
    let txt = seal_pc(&d, &rec, nonce);
    assert_eq!(
        txt,
        "AAECAwQFBgcICQoLXfCmezk5i5bFiyWY02DfufwhD3Er7CyyewqOFFLOxFCaBbk23KcCV0SRIUYnnQYWuhKQbT6wDEoZKUjgm7wYl96F3D7D_-hjGnMKzT-m19wtIgBkJwFinRAXKg"
    );
    assert_eq!(open_pc(&d, &txt, NOW + 60).unwrap(), rec);
}

#[test]
fn knock_record_round_trips() {
    let d = secret().derive();
    let rec = KnockRecord {
        addrs: addrs(&["198.51.100.7:40000"]),
        nonce: [3; 16],
        at: NOW,
    };
    let txt = seal_knock(&d, &rec, [9; 12]);
    assert_eq!(open_knock(&d, &txt, NOW + 5).unwrap(), rec);
}

#[test]
fn record_with_wrong_key_is_refused() {
    let rec = PcRecord {
        addrs: addrs(&["203.0.113.5:47102"]),
        at: NOW,
    };
    let txt = seal_pc(&secret().derive(), &rec, [1; 12]);
    assert_eq!(open_pc(&other(), &txt, NOW), Err(RecordError::Decrypt));
}

#[test]
fn record_of_the_other_kind_is_refused() {
    let d = secret().derive();
    let pc = seal_pc(
        &d,
        &PcRecord {
            addrs: addrs(&["203.0.113.5:47102"]),
            at: NOW,
        },
        [1; 12],
    );
    assert_eq!(open_knock(&d, &pc, NOW), Err(RecordError::Decrypt));
}

#[test]
fn old_pc_record_is_refused() {
    let d = secret().derive();
    let rec = PcRecord {
        addrs: addrs(&["203.0.113.5:47102"]),
        at: NOW,
    };
    let txt = seal_pc(&d, &rec, [1; 12]);
    assert!(open_pc(&d, &txt, NOW + PC_RECORD_MAX_AGE_S).is_ok());
    assert_eq!(
        open_pc(&d, &txt, NOW + PC_RECORD_MAX_AGE_S + 1),
        Err(RecordError::Stale)
    );
    assert_eq!(
        open_pc(&d, &txt, NOW - PC_RECORD_MAX_AGE_S - 1),
        Err(RecordError::Stale)
    );
}

#[test]
fn old_knock_record_is_refused() {
    let d = secret().derive();
    let rec = KnockRecord {
        addrs: addrs(&["198.51.100.7:40000"]),
        nonce: [3; 16],
        at: NOW,
    };
    let txt = seal_knock(&d, &rec, [1; 12]);
    assert!(open_knock(&d, &txt, NOW + 120).is_ok());
    assert_eq!(open_knock(&d, &txt, NOW + 121), Err(RecordError::Stale));
}

fn sealed_body(d: &Derived, kind: RecordKind, body: &str) -> String {
    use base64::Engine;
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    let cipher = chacha20poly1305::ChaCha20Poly1305::new(&chacha20poly1305::Key::from(d.k_rec));
    let aad: &[u8] = match kind {
        RecordKind::Pc => b"refab-linkP",
        RecordKind::Knock => b"refab-linkK",
    };
    let nonce = [5u8; 12];
    let ct = cipher
        .encrypt(
            &chacha20poly1305::Nonce::from(nonce),
            Payload {
                msg: body.as_bytes(),
                aad,
            },
        )
        .unwrap();
    let mut raw = nonce.to_vec();
    raw.extend(ct);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

#[test]
fn too_many_addresses_are_refused() {
    let d = secret().derive();
    let list: Vec<String> = (1..=9).map(|i| format!("\"203.0.113.{i}:1\"")).collect();
    let body = format!(r#"{{"v":1,"addrs":[{}],"at":{NOW}}}"#, list.join(","));
    let txt = sealed_body(&d, RecordKind::Pc, &body);
    assert_eq!(open_pc(&d, &txt, NOW), Err(RecordError::TooManyAddresses));
}

#[test]
fn sealing_keeps_at_most_eight_addresses() {
    let d = secret().derive();
    let many: Vec<SocketAddr> = (1..=12)
        .map(|i| {
            format!("[2001:db8:ffff:ffff:ffff:ffff:ffff:{i:x}]:65535")
                .parse()
                .unwrap()
        })
        .collect();
    let txt = seal_pc(
        &d,
        &PcRecord {
            addrs: many.clone(),
            at: NOW,
        },
        [1; 12],
    );
    assert!(txt.len() <= MAX_TXT);
    assert_eq!(open_pc(&d, &txt, NOW).unwrap().addrs, many[..8].to_vec());
}

#[test]
fn non_global_addresses_are_refused() {
    let d = secret().derive();
    for bad in [
        "10.0.0.1:1",
        "192.168.1.2:1",
        "172.16.0.1:1",
        "127.0.0.1:1",
        "169.254.1.1:1",
        "100.64.0.1:1",
        "224.0.0.1:1",
        "0.0.0.0:1",
        "255.255.255.255:1",
        "[::1]:1",
        "[::]:1",
        "[fe80::1]:1",
        "[fd00::1]:1",
        "[ff02::1]:1",
        "[::ffff:203.0.113.5]:1",
        "203.0.113.5:0",
    ] {
        let rec = PcRecord {
            addrs: addrs(&[bad]),
            at: NOW,
        };
        let txt = seal_pc(&d, &rec, [1; 12]);
        assert_eq!(
            open_pc(&d, &txt, NOW),
            Err(RecordError::BadAddress),
            "{bad}"
        );
    }
    let txt = seal_pc(
        &d,
        &PcRecord {
            addrs: addrs(&["127.0.0.1:5"]),
            at: NOW,
        },
        [1; 12],
    );
    assert!(open_pc_with(&d, &txt, NOW, loopback_ok).is_ok());
}

#[test]
fn unknown_version_is_refused() {
    let d = secret().derive();
    let txt = sealed_body(
        &d,
        RecordKind::Pc,
        &format!(r#"{{"v":2,"addrs":[],"at":{NOW}}}"#),
    );
    assert_eq!(open_pc(&d, &txt, NOW), Err(RecordError::UnknownVersion));
}

#[test]
fn malformed_bodies_are_refused() {
    let d = secret().derive();
    for body in [
        "not json".to_owned(),
        format!(r#"{{"v":1,"at":{NOW}}}"#),
        format!(r#"{{"v":1,"addrs":["x"],"at":{NOW}}}"#),
    ] {
        let txt = sealed_body(&d, RecordKind::Pc, &body);
        assert!(open_pc(&d, &txt, NOW).is_err(), "{body}");
    }
    // A knock without a nonce, or with a short one.
    for body in [
        format!(r#"{{"v":1,"addrs":[],"at":{NOW}}}"#),
        format!(r#"{{"v":1,"addrs":[],"nonce":"abcd","at":{NOW}}}"#),
    ] {
        let txt = sealed_body(&d, RecordKind::Knock, &body);
        assert_eq!(open_knock(&d, &txt, NOW), Err(RecordError::Malformed));
    }
}

#[test]
fn oversized_records_are_refused_before_decoding() {
    let d = secret().derive();
    let long = "A".repeat(MAX_TXT + 1);
    assert_eq!(open_pc(&d, &long, NOW), Err(RecordError::TooLong));
    let body = format!(
        r#"{{"v":1,"addrs":[],"at":{NOW},"pad":"{}"}}"#,
        "x".repeat(MAX_BODY)
    );
    let txt = sealed_body(&d, RecordKind::Pc, &body);
    assert_eq!(open_pc(&d, &txt, NOW), Err(RecordError::TooLong));
    let body = format!(
        r#"{{"v":1,"addrs":[],"at":{NOW},"pad":"{}"}}"#,
        "x".repeat(558)
    );
    let txt = sealed_body(&d, RecordKind::Pc, &body);
    assert_eq!(open_pc(&d, &txt, NOW), Err(RecordError::BodyTooLarge));
    assert_eq!(open_pc(&d, "!!!", NOW), Err(RecordError::Encoding));
    assert_eq!(open_pc(&d, "AAAA", NOW), Err(RecordError::Encoding));
}

fn knock_at(d: &Derived, slot_of: u64, at: u64, nonce: [u8; 16]) -> [u8; KNOCK_LEN] {
    encode_knock(d, Direction::PhoneToPc, slot(slot_of), at, nonce)
}

#[test]
fn knock_verifies_and_returns_its_nonce() {
    let d = secret().derive();
    let k = knock_at(&d, NOW, NOW, [4; 16]);
    assert_eq!(verify_knock(&d, Direction::PhoneToPc, &k, NOW), Ok([4; 16]));
    assert_eq!(
        knock_tag(&k),
        Some((Direction::PhoneToPc, tag(&d, slot(NOW))))
    );
}

#[test]
fn knock_of_the_wrong_length_or_magic_is_refused() {
    let d = secret().derive();
    let k = knock_at(&d, NOW, NOW, [4; 16]);
    assert_eq!(
        verify_knock(&d, Direction::PhoneToPc, &k[..43], NOW),
        Err(KnockError::Length)
    );
    let mut longer = k.to_vec();
    longer.push(0);
    assert_eq!(
        verify_knock(&d, Direction::PhoneToPc, &longer, NOW),
        Err(KnockError::Length)
    );
    assert_eq!(knock_tag(&longer), None);
    assert_eq!(
        verify_knock(&d, Direction::PcToPhone, &k, NOW),
        Err(KnockError::Magic)
    );
}

#[test]
fn knock_with_wrong_tag_is_refused() {
    let d = secret().derive();
    let k = knock_at(&d, NOW, NOW, [4; 16]);
    assert_eq!(
        verify_knock(&other(), Direction::PhoneToPc, &k, NOW),
        Err(KnockError::Tag)
    );
    // The previous slot's tag is accepted, the one before is not.
    let prev = encode_knock(&d, Direction::PhoneToPc, slot(NOW) - 1, NOW, [4; 16]);
    assert!(verify_knock(&d, Direction::PhoneToPc, &prev, NOW).is_ok());
    let older = encode_knock(&d, Direction::PhoneToPc, slot(NOW) - 2, NOW, [4; 16]);
    assert_eq!(
        verify_knock(&d, Direction::PhoneToPc, &older, NOW),
        Err(KnockError::Tag)
    );
}

#[test]
fn knock_outside_the_clock_window_is_refused() {
    let d = secret().derive();
    let ok = knock_at(&d, NOW, NOW - 60, [4; 16]);
    assert!(verify_knock(&d, Direction::PhoneToPc, &ok, NOW).is_ok());
    let old = knock_at(&d, NOW, NOW - 61, [4; 16]);
    assert_eq!(
        verify_knock(&d, Direction::PhoneToPc, &old, NOW),
        Err(KnockError::Clock)
    );
    let future = knock_at(&d, NOW, NOW + 61, [4; 16]);
    assert_eq!(
        verify_knock(&d, Direction::PhoneToPc, &future, NOW),
        Err(KnockError::Clock)
    );
}

#[test]
fn knock_with_bad_mac_is_refused() {
    let d = secret().derive();
    for byte in [20, 35, 36, 43] {
        let mut k = knock_at(&d, NOW, NOW, [4; 16]);
        k[byte] ^= 1;
        assert_eq!(
            verify_knock(&d, Direction::PhoneToPc, &k, NOW),
            Err(KnockError::Mac),
            "byte {byte}"
        );
    }
}

#[test]
fn replayed_knock_is_refused() {
    let mut w = ReplayWindow::default();
    assert!(w.check([1; 16], NOW));
    assert!(!w.check([1; 16], NOW + 119));
    assert!(w.check([1; 16], NOW + 240), "forgotten after 120 s");
    assert!(w.check([2; 16], NOW + 240));
}

/// A knock is accepted while `|now - at| <= 60`: from `at - 60` to `at + 60`
/// inclusive, 120 s. Its nonce must still be remembered at the last second
/// it could be accepted (R-04: it was forgotten exactly then, so a captured
/// knock replayed at `at + 60` opened the gate again).
#[test]
fn a_knock_cannot_be_replayed_at_the_edge_of_its_window() {
    let d = secret().derive();
    let at = NOW;
    let k = knock_at(&d, at - 60, at, [5; 16]);
    let mut w = ReplayWindow::default();
    let first = at - 60;
    let nonce = verify_knock(&d, Direction::PhoneToPc, &k, first).unwrap();
    assert!(w.check(nonce, first));
    for now in [at, at + 59, at + 60] {
        let nonce = verify_knock(&d, Direction::PhoneToPc, &k, now).unwrap();
        assert!(!w.check(nonce, now), "replayed at {}", now - at);
    }
    assert!(verify_knock(&d, Direction::PhoneToPc, &k, at + 61).is_err());
}

/// A window can be longer, for records valid for longer (the PC's knock
/// records: 120 s either way).
#[test]
fn a_longer_replay_window_remembers_longer() {
    let mut w = ReplayWindow::with_window(16, 240);
    assert!(w.check([1; 16], NOW));
    assert!(!w.check([1; 16], NOW + 240));
    assert!(w.check([1; 16], NOW + 241));
}

#[test]
fn full_replay_window_fails_closed() {
    let mut w = ReplayWindow::new(2);
    assert!(w.check([1; 16], NOW));
    assert!(w.check([2; 16], NOW));
    assert!(!w.check([3; 16], NOW));
    assert_eq!(w.len(), 2);
    assert!(!w.check([3; 16], NOW + 120), "still remembered at 120 s");
    assert!(w.check([3; 16], NOW + 121));
}

#[test]
fn packets_are_classified() {
    let d = secret().derive();
    let mut stun = [0u8; 20];
    stun[1] = 1;
    stun[4..8].copy_from_slice(&[0x21, 0x12, 0xa4, 0x42]);
    assert_eq!(classify(&stun), PacketKind::Stun);
    assert_eq!(classify(&stun[..19]), PacketKind::Quic);
    let mut not_stun = stun;
    not_stun[0] = 0x40;
    assert_eq!(classify(&not_stun), PacketKind::Quic);
    assert_eq!(
        classify(&encode_knock(&d, Direction::PhoneToPc, 1, 1, [0; 16])),
        PacketKind::Knock
    );
    assert_eq!(
        classify(&encode_knock(&d, Direction::PcToPhone, 1, 1, [0; 16])),
        PacketKind::Knock
    );
    assert_eq!(classify(&[0xc0, 0, 0, 1, 8]), PacketKind::Quic);
    assert_eq!(classify(&[]), PacketKind::Quic);
}

#[test]
fn is_global_follows_the_spec() {
    for ok in ["203.0.113.5", "8.8.8.8", "2001:db8::5", "2606:4700::1"] {
        assert!(is_global(ok.parse().unwrap()), "{ok}");
    }
    for bad in ["100.127.255.255", "10.1.1.1", "fc00::1", "::"] {
        assert!(!is_global(bad.parse().unwrap()), "{bad}");
    }
    assert!(is_global("100.128.0.1".parse().unwrap()));
}

#[test]
fn secrets_never_show_in_debug() {
    let s = secret();
    let shown = format!("{s:?} {:?}", s.derive());
    assert!(
        !shown.contains("c5eb") && !shown.contains("[0, 1"),
        "{shown}"
    );
    assert_eq!(LinkSecret::from_hex(&s.to_hex()), Some(s.clone()));
    assert_eq!(LinkSecret::from_hex("AB"), None);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The parsers never panic on any input (the fuzz targets' properties,
    /// run on stable in every test run).
    #[test]
    fn parsers_never_panic(data in proptest::collection::vec(any::<u8>(), 0..1200), now in any::<u64>()) {
        let d = secret().derive();
        let _ = classify(&data);
        let _ = knock_tag(&data);
        let _ = verify_knock(&d, Direction::PhoneToPc, &data, now);
        let text = String::from_utf8_lossy(&data);
        let _ = open_pc(&d, &text, now);
        let _ = open_knock(&d, &text, now);
    }

    /// Any 44 bytes with the right magic but a wrong MAC are refused.
    #[test]
    fn random_knocks_are_refused(rest in proptest::collection::vec(any::<u8>(), 40)) {
        let d = secret().derive();
        let mut k = b"RFK1".to_vec();
        k.extend(rest);
        prop_assert!(verify_knock(&d, Direction::PhoneToPc, &k, NOW).is_err());
    }
}
