//! Printer driver interface for the Refab bridge (ADR-0011, ADR-0018).
//!
//! The `PrinterDriver` trait, normalized printer types, the `Transport` trait
//! and the conformance test kit every driver crate runs. Depends on no other
//! Refab crate.
//!
//! Skeleton only (M0-01). The interface is added by M1-02.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-driver");
    }
}
