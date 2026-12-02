//! Shared protocol types for Refab (ADR-0018).
//!
//! Wire types, the message envelope, approval-token claims, canonical encoding,
//! sign and verify, and JSON Schema export. Rust is the source of truth; the
//! TypeScript and Python models are generated from this crate (ADR-0014).
//!
//! Skeleton only (M0-01). The v0 types are added by M0-03.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-protocol");
    }
}
