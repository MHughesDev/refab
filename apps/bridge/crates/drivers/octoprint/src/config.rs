//! The driver's settings and its secrets.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use refab_driver::BuildVolume;
use zeroize::Zeroizing;

/// Timings and defaults. Every duration is measured on the injected clock.
#[derive(Clone, Debug, PartialEq)]
pub struct OctoPrintConfig {
    /// Polling interval when the push socket is not used, or is quiet.
    pub poll_interval: Duration,
    /// After this long without a push message, the driver polls as well.
    pub push_silence: Duration,
    /// Longest a REST request may take.
    pub request_timeout: Duration,
    /// Longest an upload may take.
    pub upload_timeout: Duration,
    /// Longest the emergency stop request may take.
    pub stop_timeout: Duration,
    /// How long `detect` waits for the reply to `M115`.
    pub detect_timeout: Duration,
    /// How long a started job may take to show up as running.
    pub start_grace: Duration,
    /// Consecutive failed polls (other than an unreachable host) before
    /// the host counts as lost.
    pub max_poll_failures: u32,
    /// Maximum temperatures (OctoPrint reports none).
    pub max_nozzle_c: f32,
    pub max_bed_c: f32,
    pub max_chamber_c: f32,
    /// Build volume when the printer profile gives none.
    pub default_volume: BuildVolume,
    /// Never connected to although private (ADR-0045): the bridge core puts
    /// Refab's own server listener here (its local-network address and port).
    pub refused_addresses: Vec<SocketAddr>,
}

impl Default for OctoPrintConfig {
    fn default() -> Self {
        OctoPrintConfig {
            poll_interval: Duration::from_secs(2),
            push_silence: Duration::from_secs(15),
            request_timeout: Duration::from_secs(10),
            upload_timeout: Duration::from_secs(600),
            stop_timeout: Duration::from_millis(1500),
            detect_timeout: Duration::from_secs(5),
            start_grace: Duration::from_secs(30),
            max_poll_failures: 3,
            max_nozzle_c: 260.0,
            max_bed_c: 110.0,
            max_chamber_c: 60.0,
            default_volume: BuildVolume {
                x_mm: 220.0,
                y_mm: 220.0,
                z_mm: 250.0,
            },
            refused_addresses: Vec::new(),
        }
    }
}

/// OctoPrint's API key. `Debug` shows `<redacted>`, there is no `Display`,
/// and the memory is cleared on drop (CLAUDE.md rule 5).
#[derive(Clone)]
pub struct ApiKey(Arc<Zeroizing<String>>);

impl ApiKey {
    pub fn new(key: impl Into<String>) -> Self {
        ApiKey(Arc::new(Zeroizing::new(key.into())))
    }

    /// No key was given (the printer has no stored access code).
    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }

    /// The key, for the `X-Api-Key` header only.
    pub(crate) fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_debug_is_redacted() {
        let k = ApiKey::new("0123456789ABCDEF0123456789ABCDEF");
        assert_eq!(format!("{k:?}"), "ApiKey(<redacted>)");
        assert_eq!(k.expose(), "0123456789ABCDEF0123456789ABCDEF");
    }
}
