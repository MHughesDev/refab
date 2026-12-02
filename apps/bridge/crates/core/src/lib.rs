//! Bridge core for Refab (ADR-0018).
//!
//! Printer manager, job runner and cache, local settings, secret store and
//! keep-awake. The only crate that names driver crates.
//!
//! Skeleton only (M0-01). The core is added by M1-05.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-bridge-core");
    }
}
