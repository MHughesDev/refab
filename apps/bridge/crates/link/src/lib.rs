//! Bridge cloud link for Refab (ADR-0002, ADR-0018).
//!
//! Bridge identity, the outbound socket to the Device Hub, reconnect backoff,
//! clock offset and the outbound buffer. The bridge only makes outbound
//! connections; this crate never listens.
//!
//! Skeleton only (M0-01). The link is added by M1-04.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-link");
    }
}
