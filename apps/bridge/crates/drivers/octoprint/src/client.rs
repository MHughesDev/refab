//! OctoPrint's REST API over a [`RequestTransport`]: the API key in
//! `X-Api-Key`, the driver's own timeouts on the injected clock, and status
//! codes mapped to driver errors. Never retries and never follows a
//! redirect. Error messages never carry a response body (the login answer
//! can contain keys).

use std::sync::Arc;
use std::time::Duration;

use refab_driver::transport::{Body, Method, Request, Response};
use refab_driver::{ClockExt, DriverError, RequestTransport, Result, SharedClock};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::config::ApiKey;

/// The header OctoPrint reads the API key from.
pub const API_KEY_HEADER: &str = "X-Api-Key";

/// The error code when OctoPrint refuses the API key (`401`/`403`).
pub const ERROR_KEY_REFUSED: &str = "key_refused";
/// The error code when the printer has no API key and OctoPrint needs one.
pub const ERROR_KEY_REQUIRED: &str = "key_required";
/// The error code of a `3xx` answer, which is never followed.
pub const ERROR_REDIRECT: &str = "redirect";
/// The error code when OctoPrint refuses a command in its current state.
pub const ERROR_CONFLICT: &str = "conflict";

#[derive(Clone)]
pub struct Client {
    http: Arc<dyn RequestTransport>,
    key: ApiKey,
    clock: SharedClock,
    timeout: Duration,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("key", &self.key)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub fn new(
        http: Arc<dyn RequestTransport>,
        key: ApiKey,
        clock: SharedClock,
        timeout: Duration,
    ) -> Self {
        Client {
            http,
            key,
            clock,
            timeout,
        }
    }

    /// Whether a key was given.
    pub fn has_key(&self) -> bool {
        !self.key.is_empty()
    }

    /// The transport (for the key-less identification).
    pub fn http(&self) -> Arc<dyn RequestTransport> {
        self.http.clone()
    }

    /// The usual request timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Sends one request with the API key, within `timeout`.
    pub async fn send_within(&self, request: Request, timeout: Duration) -> Result<Response> {
        let what = format!("{:?} {}", request.method, request.path);
        let request = request.header(API_KEY_HEADER, self.key.expose());
        match self.clock.timeout(timeout, self.http.send(request)).await {
            Err(_) => Err(DriverError::Timeout(what)),
            Ok(Err(e)) => Err(transport_error(e)),
            Ok(Ok(resp)) => Ok(resp),
        }
    }

    /// Sends one request and checks its status (2xx).
    pub async fn call(&self, request: Request, timeout: Duration) -> Result<Response> {
        let what = format!("{} {}", method_name(request.method), request.path);
        let resp = self.send_within(request, timeout).await?;
        check_status(&resp, &what)?;
        Ok(resp)
    }

    pub async fn get(&self, path: &str) -> Result<Response> {
        self.call(Request::get(path), self.timeout).await
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self.get(path).await?;
        parse(&resp, path)
    }

    /// `POST` a JSON body.
    pub async fn post_json(&self, path: &str, body: &Value) -> Result<Response> {
        self.post_json_within(path, body, self.timeout).await
    }

    pub async fn post_json_within(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<Response> {
        let req = Request::post(path)
            .header("Content-Type", "application/json")
            .body(Body::Bytes(body.to_string().into_bytes()));
        self.call(req, timeout).await
    }
}

/// Parses a JSON answer; the error names the path, never the body.
pub fn parse<T: DeserializeOwned>(resp: &Response, path: &str) -> Result<T> {
    serde_json::from_slice(&resp.body)
        .map_err(|e| DriverError::Protocol(format!("unexpected answer to {path}: {e}")))
}

/// A transport error, with a refused address and a redirect as their
/// codes (`address_not_allowed`, `redirect`).
pub fn transport_error(e: refab_driver::TransportError) -> DriverError {
    let text = e.to_string();
    if text.contains(crate::address::ERROR_ADDRESS_NOT_ALLOWED) {
        return DriverError::Printer {
            code: crate::address::ERROR_ADDRESS_NOT_ALLOWED.into(),
            message: text,
        };
    }
    if let refab_driver::TransportError::Protocol(m) = &e
        && m.starts_with(ERROR_REDIRECT)
    {
        return DriverError::Printer {
            code: ERROR_REDIRECT.into(),
            message: text,
        };
    }
    DriverError::Transport(e)
}

fn method_name(m: Method) -> &'static str {
    match m {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    }
}

/// Maps a status that is not 2xx to an error.
pub fn check_status(resp: &Response, what: &str) -> Result<()> {
    match resp.status {
        200..=299 => Ok(()),
        300..=399 => Err(DriverError::Printer {
            code: ERROR_REDIRECT.into(),
            message: format!(
                "OctoPrint answered {what} with a redirect ({}), which is never followed",
                resp.status
            ),
        }),
        401 | 403 => Err(DriverError::Printer {
            code: ERROR_KEY_REFUSED.into(),
            message: format!("OctoPrint refused the API key ({} to {what})", resp.status),
        }),
        409 => Err(DriverError::Printer {
            code: ERROR_CONFLICT.into(),
            message: format!("OctoPrint refused {what} in its current state (409)"),
        }),
        s => Err(DriverError::Printer {
            code: format!("http_{s}"),
            message: format!("OctoPrint answered {what} with {s}"),
        }),
    }
}

/// Encodes a file path for the URL: every byte outside `A-Z a-z 0-9 - . _ ~`
/// and `/` is percent-encoded.
pub fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mapping() {
        let r = |s| Response::new(s, Vec::new());
        assert!(check_status(&r(204), "x").is_ok());
        assert!(matches!(
            check_status(&r(302), "x"),
            Err(DriverError::Printer { code, .. }) if code == ERROR_REDIRECT
        ));
        assert!(matches!(
            check_status(&r(403), "x"),
            Err(DriverError::Printer { code, .. }) if code == ERROR_KEY_REFUSED
        ));
        assert!(matches!(
            check_status(&r(401), "x"),
            Err(DriverError::Printer { code, .. }) if code == ERROR_KEY_REFUSED
        ));
        assert!(matches!(
            check_status(&r(409), "x"),
            Err(DriverError::Printer { code, .. }) if code == ERROR_CONFLICT
        ));
        assert!(matches!(
            check_status(&r(500), "x"),
            Err(DriverError::Printer { code, .. }) if code == "http_500"
        ));
    }

    #[test]
    fn paths_are_encoded() {
        assert_eq!(encode_path("refab-a_1.gcode"), "refab-a_1.gcode");
        assert_eq!(
            encode_path("dir/my file#1.gcode"),
            "dir/my%20file%231.gcode"
        );
        assert_eq!(encode_path("ü"), "%C3%BC");
    }
}
