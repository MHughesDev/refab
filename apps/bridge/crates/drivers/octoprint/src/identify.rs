//! The read-only identification (spec: printer-driver-interface ›
//! `octoprint` specifics › Identification; ADR-0045): what the bridge sends
//! to an address before an OctoPrint is added, from a scan or a probe.
//!
//! No API key is sent, and nothing on OctoPrint or the printer changes: at
//! most two `GET` requests, `/api/version`, then, when that needs a key,
//! `/login/` (OctoPrint's login page). OctoPrint always needs an API key to
//! be driven, so a found OctoPrint is always `needs_key`.

use std::sync::Arc;
use std::time::Duration;

use refab_driver::transport::Request;
use refab_driver::{ClockExt, DriverError, RequestTransport, Result, SharedClock};

use crate::api::Version;
use crate::client::{check_status, transport_error};

/// The error code when the address answers but is not an OctoPrint.
pub const ERROR_NOT_A_PRINTER: &str = "not_a_printer";

/// What the identification learned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identification {
    /// OctoPrint's version, when it shows it without a key.
    pub version: Option<String>,
    /// Always `true`: OctoPrint is only driven with an API key.
    pub needs_key: bool,
}

fn not_a_printer(why: &str) -> DriverError {
    DriverError::Printer {
        code: ERROR_NOT_A_PRINTER.into(),
        message: format!("not an OctoPrint: {why}"),
    }
}

async fn get(
    http: &dyn RequestTransport,
    clock: &SharedClock,
    timeout: Duration,
    path: &str,
) -> Result<refab_driver::transport::Response> {
    match clock.timeout(timeout, http.send(Request::get(path))).await {
        Err(_) => Err(DriverError::Timeout(format!("GET {path}"))),
        Ok(Err(e)) => Err(transport_error(e)),
        Ok(Ok(r)) => Ok(r),
    }
}

/// Identifies the OctoPrint behind `http`, without a key.
pub async fn identify(
    http: Arc<dyn RequestTransport>,
    clock: SharedClock,
    timeout: Duration,
) -> Result<Identification> {
    let resp = get(http.as_ref(), &clock, timeout, "/api/version").await?;
    match resp.status {
        200 => {
            let v: Version = serde_json::from_slice(&resp.body)
                .map_err(|_| not_a_printer("/api/version is not OctoPrint's"))?;
            if v.text
                .as_deref()
                .is_some_and(|t| t.starts_with("OctoPrint"))
            {
                Ok(Identification {
                    version: v.server,
                    needs_key: true,
                })
            } else {
                Err(not_a_printer("/api/version does not name OctoPrint"))
            }
        }
        401 | 403 => {
            let login = get(http.as_ref(), &clock, timeout, "/login/").await?;
            refuse_redirect(&login, "GET /login/")?;
            if login.status != 200 {
                return Err(not_a_printer("no OctoPrint login page"));
            }
            let page = String::from_utf8_lossy(&login.body);
            if page.contains("OctoPrint") {
                Ok(Identification {
                    version: None,
                    needs_key: true,
                })
            } else {
                Err(not_a_printer("the login page does not name OctoPrint"))
            }
        }
        _ => {
            refuse_redirect(&resp, "GET /api/version")?;
            Err(not_a_printer("unexpected answer to /api/version"))
        }
    }
}

/// A `3xx` is the `redirect` error, never followed.
fn refuse_redirect(resp: &refab_driver::transport::Response, what: &str) -> Result<()> {
    if (300..400).contains(&resp.status) {
        check_status(resp, what)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use refab_driver::TokioClock;
    use refab_driver::transport::Response;
    use refab_driver::transport::memory::MemoryRequestTransport;

    use crate::sim::fixtures;

    async fn run(
        handler: impl Fn(&str) -> Response + Send + Sync + 'static,
    ) -> (Result<Identification>, Vec<Request>) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        let handler = Arc::new(handler);
        let (http, _plug) = MemoryRequestTransport::new(move |req: Request| {
            let log = log.clone();
            let handler = handler.clone();
            async move {
                let r = handler(&req.path);
                log.lock().unwrap().push(req);
                Ok(r)
            }
        });
        let out = identify(Arc::new(http), TokioClock::shared(), Duration::from_secs(2)).await;
        let reqs = seen.lock().unwrap().clone();
        (out, reqs)
    }

    #[tokio::test]
    async fn identifies_by_version_without_a_key_and_only_reads() {
        let (out, reqs) = run(|_| Response::new(200, fixtures::VERSION.as_bytes().to_vec())).await;
        assert_eq!(
            out.unwrap(),
            Identification {
                version: Some("1.10.2".into()),
                needs_key: true
            }
        );
        assert_eq!(reqs.len(), 1);
        assert!(
            reqs.iter()
                .all(|r| r.method == refab_driver::transport::Method::Get && r.headers.is_empty())
        );
    }

    #[tokio::test]
    async fn identifies_by_the_login_page_when_the_version_needs_a_key() {
        let (out, reqs) = run(|p| match p {
            "/login/" => Response::new(200, b"<title>OctoPrint Login</title>".to_vec()),
            _ => Response::new(403, b"Forbidden".to_vec()),
        })
        .await;
        assert_eq!(out.unwrap().version, None);
        assert_eq!(reqs.len(), 2);
        assert!(reqs.iter().all(|r| r.headers.is_empty()), "no key sent");
    }

    #[tokio::test]
    async fn other_servers_are_not_a_printer_and_redirects_are_refused() {
        let (out, _) = run(|_| Response::new(403, b"<title>Router</title>".to_vec())).await;
        assert!(
            matches!(out, Err(DriverError::Printer { code, .. }) if code == ERROR_NOT_A_PRINTER)
        );
        let (out, _) = run(|_| Response::new(200, b"{\"text\":\"Moonraker\"}".to_vec())).await;
        assert!(
            matches!(out, Err(DriverError::Printer { code, .. }) if code == ERROR_NOT_A_PRINTER)
        );
        let (out, reqs) = run(|_| Response::new(302, Vec::new())).await;
        assert!(
            matches!(out, Err(DriverError::Printer { code, .. }) if code == crate::client::ERROR_REDIRECT)
        );
        assert_eq!(reqs.len(), 1);
    }
}
