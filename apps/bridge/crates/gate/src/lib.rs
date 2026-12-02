//! Layer-2 bridge local safety gate for Refab (ADR-0005, ADR-0018).
//!
//! The gate rules and the G-code scanner. Pure: the rules do no I/O and read
//! no clock; the caller passes the current time in as `now`. The dedupe store
//! is a trait; per ADR-0018 its file-backed implementation is the only code in
//! this crate allowed to touch the file system.
//!
//! Skeleton only (M0-01). The rules are added by M1-01.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-gate");
    }
}
