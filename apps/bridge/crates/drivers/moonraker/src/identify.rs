//! The read-only identification request (spec: printer-driver-interface ›
//! `moonraker` specifics › Identification): what the bridge sends to an
//! address before the printer is added, or to a service mDNS found, to learn
//! whether a Moonraker answers there, what it is called, whether it wants an
//! API key and which host it is. Only `GET`s, never a key: nothing on the
//! printer changes.

use std::time::Duration;

use refab_driver::transport::Request;
use refab_driver::transport::RequestTransport;
use refab_driver::transport::net::{Endpoint, HttpTransport, NetConfig};
use refab_driver::{DriverError, Result, SharedClock};

use crate::api::{self, ERROR_KEY_REQUIRED, ERROR_NOT_A_PRINTER, printer_code, str_at};
use crate::caps::{PrinterInfo, identity_from_system_info};

/// Every request the identification sends, in order; all reads.
pub const IDENTIFY_REQUESTS: &[&str] = &[
    "GET /server/info",
    "GET /machine/system_info",
    "GET /printer/info",
];

/// The time allowed for each identification request.
pub const IDENTIFY_TIMEOUT: Duration = Duration::from_secs(5);

/// What the identification learned.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identification {
    /// Moonraker wants an API key (it answered 401 or 403 without one).
    /// Nothing else is known then.
    pub needs_key: bool,
    /// The host's stable identity, `cpu:<serial>` or `mac:<address>` (spec:
    /// Identity), when Moonraker gave it.
    pub identity: Option<String>,
    /// The host name Klipper reports, for the printer's suggested name.
    pub hostname: Option<String>,
    pub moonraker_version: Option<String>,
    pub klipper_version: Option<String>,
}

/// Identifies the Moonraker behind `http` (a transport without an API key).
///
/// - Moonraker answers: `Ok` with what it said.
/// - It wants a key: `Ok` with `needs_key` set.
/// - Something else answers: `DriverError::Printer` with code
///   `not_a_printer`; a redirect is code `redirect` (never followed).
/// - Nothing answers: the transport's error or `DriverError::Timeout`.
pub async fn identify(
    http: &dyn RequestTransport,
    clock: &SharedClock,
    timeout: Duration,
) -> Result<Identification> {
    let server = match api::call(http, clock, timeout, Request::get("/server/info"), false).await {
        Ok(v) => v,
        Err(e) if printer_code(&e) == Some(ERROR_KEY_REQUIRED) => {
            return Ok(Identification {
                needs_key: true,
                ..Identification::default()
            });
        }
        Err(DriverError::Protocol(_)) => return Err(not_a_printer()),
        Err(DriverError::Printer { code, .. }) if code.starts_with("http_") => {
            return Err(not_a_printer());
        }
        Err(e) => return Err(e),
    };
    // Moonraker's own fields; anything else answering on the port is not it.
    if !server.is_object()
        || server.get("klippy_state").is_none()
        || server.get("moonraker_version").is_none()
    {
        return Err(not_a_printer());
    }
    let mut found = Identification {
        moonraker_version: str_at(&server, "moonraker_version").map(str::to_owned),
        ..Identification::default()
    };
    // Both reads may fail (Klipper down, an old Moonraker): kept as unknown.
    if let Ok(info) = api::call(
        http,
        clock,
        timeout,
        Request::get("/machine/system_info"),
        false,
    )
    .await
    {
        found.identity = identity_from_system_info(&info);
    }
    if let Ok(info) = api::call(http, clock, timeout, Request::get("/printer/info"), false).await {
        let p = PrinterInfo::parse(&info);
        found.hostname = Some(p.hostname).filter(|h| !h.is_empty());
        found.klipper_version = Some(p.software_version).filter(|v| !v.is_empty());
    }
    Ok(found)
}

/// [`identify`] over the network: a fresh HTTP transport to `endpoint`
/// without any key, with `net`'s address rules (the address is checked
/// before connecting; ADR-0045).
pub async fn identify_at(
    endpoint: Endpoint,
    clock: SharedClock,
    net: NetConfig,
) -> Result<Identification> {
    let net = NetConfig {
        request_timeout: IDENTIFY_TIMEOUT,
        ..net
    };
    let http = HttpTransport::new(endpoint, clock.clone()).with_config(net);
    identify(&http, &clock, IDENTIFY_TIMEOUT).await
}

fn not_a_printer() -> DriverError {
    DriverError::Printer {
        code: ERROR_NOT_A_PRINTER.into(),
        message: "no Moonraker answers at this address".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{FakeMoonraker, FakeMoonrakerConfig};
    use refab_driver::TokioClock;
    use refab_driver::transport::Response;
    use refab_driver::transport::memory::MemoryRequestTransport;

    #[test]
    fn identify_requests_are_reads() {
        assert!(IDENTIFY_REQUESTS.iter().all(|r| r.starts_with("GET /")));
    }

    #[tokio::test(start_paused = true)]
    async fn identifies_a_moonraker_without_changing_anything() {
        let sim = FakeMoonraker::new(FakeMoonrakerConfig::default());
        let (http, _ws, _cable) = sim.wire();
        let clock = TokioClock::shared();
        let found = identify(&http, &clock, IDENTIFY_TIMEOUT).await.unwrap();
        assert!(!found.needs_key);
        assert_eq!(found.identity.as_deref(), Some("cpu:10000000a1b2c3d4"));
        assert!(found.hostname.is_some());
        assert!(found.moonraker_version.is_some());
        let sent = sim.requests();
        assert_eq!(
            sent,
            IDENTIFY_REQUESTS
                .iter()
                .map(|r| r.to_string())
                .collect::<Vec<_>>()
        );
        assert!(sim.scripts().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_moonraker_with_a_key_needs_one() {
        let sim = FakeMoonraker::new(FakeMoonrakerConfig {
            api_key: Some("k".into()),
            ..FakeMoonrakerConfig::default()
        });
        let (http, _ws, _cable) = sim.wire();
        let found = identify(&http, &TokioClock::shared(), IDENTIFY_TIMEOUT)
            .await
            .unwrap();
        assert!(found.needs_key);
        assert_eq!(found.identity, None);
    }

    #[tokio::test(start_paused = true)]
    async fn something_else_is_not_a_printer() {
        for resp in [
            Response::new(200, b"<html>router</html>".to_vec()),
            Response::new(200, br#"{"result":{"hello":"world"}}"#.to_vec()),
            Response::new(404, b"Not Found".to_vec()),
        ] {
            let (http, _plug) = MemoryRequestTransport::new(move |_req: Request| {
                let resp = resp.clone();
                async move { Ok(resp) }
            });
            let err = identify(&http, &TokioClock::shared(), IDENTIFY_TIMEOUT)
                .await
                .unwrap_err();
            assert_eq!(printer_code(&err), Some(ERROR_NOT_A_PRINTER), "{err}");
        }
    }
}
