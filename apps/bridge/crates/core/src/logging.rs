//! The bridge's log filter (CLAUDE.md rule 5: secrets are never logged).
//!
//! Refab's own crates never log a secret at any level: secrets are
//! [`refab_protocol::Secret`] or redacted types, and the captured-TRACE tests
//! (`secrets_never_logged`, here and in the cloud link) check it. Libraries
//! are another matter: at TRACE, WebSocket, HTTP and TLS libraries may log
//! frames, headers or URLs, which carry session tokens and presigned
//! download URLs. Whatever level the user picks for diagnostics, those
//! crates stay at DEBUG or below. The bridge builds its subscriber's filter
//! from [`filter_directives`] (an `EnvFilter` directive string).

use tracing::Level;

/// Library targets capped at DEBUG, whatever the bridge's level.
pub const CAPPED_TARGETS: &[&str] = &[
    "tungstenite",
    "tokio_tungstenite",
    "hyper",
    "hyper_util",
    "h2",
    "reqwest",
    "rustls",
];

fn name(level: Level) -> &'static str {
    match level {
        Level::ERROR => "error",
        Level::WARN => "warn",
        Level::INFO => "info",
        Level::DEBUG => "debug",
        _ => "trace",
    }
}

/// The filter for `level`: everything at `level`, except [`CAPPED_TARGETS`]
/// at the less verbose of `level` and DEBUG.
pub fn filter_directives(level: Level) -> String {
    let capped = if level == Level::TRACE {
        Level::DEBUG
    } else {
        level
    };
    let mut directives = String::from(name(level));
    for target in CAPPED_TARGETS {
        directives.push_str(&format!(",{target}={}", name(capped)));
    }
    directives
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_never_log_at_trace() {
        let trace = filter_directives(Level::TRACE);
        assert!(trace.starts_with("trace,"));
        for target in ["tungstenite", "hyper", "reqwest", "rustls"] {
            assert!(trace.contains(&format!(",{target}=debug")), "{trace}");
            assert!(!trace.contains(&format!(",{target}=trace")), "{trace}");
        }
        // A quieter level stays quieter for them too.
        let info = filter_directives(Level::INFO);
        assert!(info.starts_with("info,"));
        assert!(info.contains(",reqwest=info"), "{info}");
        assert!(!info.contains("debug") && !info.contains("trace"), "{info}");
    }
}
