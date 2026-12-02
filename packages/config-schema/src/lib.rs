//! Settings schema and resolver for Refab (ADR-0018).
//!
//! Settings fields, their owners and defaults, and the layered resolver
//! shared by the cloud and the bridge (ADR-0010).
//!
//! Skeleton only (M0-01). The v0 fields are added by M0-04.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-config");
    }
}
