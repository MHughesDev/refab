//! The record parser past decryption: any bytes, sealed with the key as a
//! record body, then opened. No panic, and whatever opens obeys the
//! format's rules (at most 8 addresses, each global unicast with a port,
//! `at` within its window). The `record` target cannot reach this code:
//! random text never decrypts.
#![no_main]

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use libfuzzer_sys::fuzz_target;
use refab_remote_link::{LinkSecret, MAX_ADDRS, is_global, open_knock, open_pc};

fn sealed(k_rec: [u8; 32], kind: u8, body: &[u8]) -> String {
    let mut aad = *b"refab-link?";
    aad[10] = kind;
    let ct = ChaCha20Poly1305::new(&Key::from(k_rec))
        .encrypt(
            &Nonce::from([7u8; 12]),
            Payload {
                msg: body,
                aad: &aad,
            },
        )
        .expect("encrypts");
    let mut raw = vec![7u8; 12];
    raw.extend_from_slice(&ct);
    URL_SAFE_NO_PAD.encode(raw)
}

fuzz_target!(|data: &[u8]| {
    let d = LinkSecret::new([1; 32]).derive();
    let now = 1_790_000_000;
    if let Ok(r) = open_pc(&d, &sealed(d.k_rec, b'P', data), now) {
        assert!(r.addrs.len() <= MAX_ADDRS);
        assert!(r.addrs.iter().all(|a| a.port() != 0 && is_global(a.ip())));
        assert!(r.at.abs_diff(now) <= 2 * 3600);
    }
    if let Ok(r) = open_knock(&d, &sealed(d.k_rec, b'K', data), now) {
        assert!(r.addrs.len() <= MAX_ADDRS);
        assert!(r.addrs.iter().all(|a| a.port() != 0 && is_global(a.ip())));
        assert!(r.at.abs_diff(now) <= 120);
    }
});
