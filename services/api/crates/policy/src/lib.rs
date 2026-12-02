//! Layer-1 cloud policy checks for Refab (ADR-0005, ADR-0018).
//!
//! Pure: this crate does no I/O and reads no clock. Every check is a function
//! of its inputs, and the caller passes the current time in as `now`.
//!
//! Skeleton only (M0-01). The checks are added by M1-09.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-policy");
    }
}
