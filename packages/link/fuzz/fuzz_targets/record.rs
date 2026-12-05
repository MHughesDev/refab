//! The DHT record parser on any text: no panic, and nothing that was not
//! sealed with the key opens.
#![no_main]

use libfuzzer_sys::fuzz_target;
use refab_remote_link::{LinkSecret, open_knock, open_pc};

fuzz_target!(|data: &[u8]| {
    let d = LinkSecret::new([1; 32]).derive();
    let text = String::from_utf8_lossy(data);
    let now = 1_790_000_000;
    assert!(open_pc(&d, &text, now).is_err());
    assert!(open_knock(&d, &text, now).is_err());
});
