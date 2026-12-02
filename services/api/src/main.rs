//! The Refab cloud binary (ADR-0001, ADR-0018).
//!
//! One deployable holding the modules `http`, `mcp` (later), `hub`, `accounts`,
//! `fleet`, `jobs`, `approvals`, `files`, `notifications`, `activity` and
//! `config`.
//!
//! Skeleton only (M0-01): it prints its name and exits. It opens no socket.
//! The modules are added by M1-07 onwards.

fn main() {
    println!(
        "{} {} (skeleton)",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-api");
    }
}
