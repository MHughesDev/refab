//! The datagram knock parser and the packet classifier on any bytes: no
//! panic, and nothing but a correctly MAC'd knock is accepted.
#![no_main]

use libfuzzer_sys::fuzz_target;
use refab_remote_link::{Direction, LinkSecret, classify, knock_tag, verify_knock};

fuzz_target!(|data: &[u8]| {
    let d = LinkSecret::new([1; 32]).derive();
    let _ = classify(data);
    let _ = knock_tag(data);
    let now = 1_790_000_000;
    for dir in [Direction::PhoneToPc, Direction::PcToPhone] {
        // A random input forging a valid MAC would be a finding.
        assert!(verify_knock(&d, dir, data, now).is_err());
    }
});
