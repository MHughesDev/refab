//! Moonraker's HTTP API as the driver uses it: request paths with encoded
//! query values, and the `{"result": …}` / `{"error": …}` envelope.

use std::time::Duration;

use refab_driver::transport::{Request, RequestTransport, Response};
use refab_driver::{ClockExt, DriverError, Result, SharedClock, TransportError};
use serde_json::Value;

/// Percent-encodes a query value: everything but `A-Z a-z 0-9 - _ . ~`.
pub fn encode_query_value(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes a percent-encoded query value (`+` is a space). Invalid escapes
/// are kept as they are.
pub fn decode_query_value(v: &str) -> String {
    let bytes = v.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Splits `path?a=1&b` into the path and its decoded query pairs.
pub fn split_query(path: &str) -> (&str, Vec<(String, String)>) {
    match path.split_once('?') {
        None => (path, Vec::new()),
        Some((p, q)) => (
            p,
            q.split('&')
                .filter(|s| !s.is_empty())
                .map(|kv| match kv.split_once('=') {
                    Some((k, v)) => (decode_query_value(k), decode_query_value(v)),
                    None => (decode_query_value(kv), String::new()),
                })
                .collect(),
        ),
    }
}

/// `DriverError::Printer` code: Moonraker wants an API key and none was sent
/// (401, or 403, without a key).
pub const ERROR_KEY_REQUIRED: &str = "key_required";
/// `DriverError::Printer` code: the API key sent was refused (401 or 403).
pub const ERROR_KEY_REFUSED: &str = "key_refused";
/// `DriverError::Printer` code: Moonraker answered with a redirect, which is
/// never followed (spec: Transport › Network transports).
pub const ERROR_REDIRECT: &str = "redirect";
/// `DriverError::Printer` code: what answered is not a Moonraker.
pub const ERROR_NOT_A_PRINTER: &str = "not_a_printer";

/// The value of a Moonraker answer: its `result`, or the whole body for
/// older versions that answer without the envelope. An `error` (or a
/// non-2xx status) is `DriverError::Printer`; 401 and 403 are
/// [`ERROR_KEY_REQUIRED`] or [`ERROR_KEY_REFUSED`] by `key_sent`, and a
/// redirect is [`ERROR_REDIRECT`].
pub fn result_of(resp: &Response, key_sent: bool) -> Result<Value> {
    let body: Option<Value> = serde_json::from_slice(&resp.body).ok();
    if !resp.is_success() {
        let message = body
            .as_ref()
            .and_then(|b| b.get("error"))
            .and_then(|e| e.get("message").and_then(Value::as_str))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("HTTP status {}", resp.status));
        let code = match resp.status {
            401 | 403 if key_sent => ERROR_KEY_REFUSED.to_owned(),
            401 | 403 => ERROR_KEY_REQUIRED.to_owned(),
            300..=399 => ERROR_REDIRECT.to_owned(),
            other => format!("http_{other}"),
        };
        return Err(DriverError::Printer { code, message });
    }
    let Some(body) = body else {
        return Err(DriverError::Protocol(
            "Moonraker answered with something that is not JSON".into(),
        ));
    };
    if let Some(err) = body.get("error") {
        return Err(DriverError::Printer {
            code: "moonraker".into(),
            message: err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("error")
                .to_owned(),
        });
    }
    Ok(match body {
        Value::Object(mut m) if m.contains_key("result") => m.remove("result").unwrap_or_default(),
        other => other,
    })
}

/// Sends a request and reads Moonraker's answer, with a time limit on the
/// injected clock.
pub async fn call(
    http: &dyn RequestTransport,
    clock: &SharedClock,
    timeout: Duration,
    req: Request,
    key_sent: bool,
) -> Result<Value> {
    let resp = clock
        .timeout(timeout, http.send(req))
        .await
        .map_err(|_| DriverError::Timeout("Moonraker did not answer".into()))?
        .map_err(transport_error)?;
    result_of(&resp, key_sent)
}

/// The `DriverError::Printer` code of `e`, if it is one.
pub fn printer_code(e: &DriverError) -> Option<&str> {
    match e {
        DriverError::Printer { code, .. } => Some(code),
        _ => None,
    }
}

/// A transport failure as a driver error: an unreachable or refused host is
/// `Transport(Unavailable)`, which the caller may treat as the connection
/// being gone.
pub fn transport_error(e: TransportError) -> DriverError {
    DriverError::Transport(e)
}

/// `true` for the driver errors that mean the printer cannot be reached.
pub fn is_unreachable(e: &DriverError) -> bool {
    matches!(
        e,
        DriverError::Transport(TransportError::Unavailable(_) | TransportError::Closed)
            | DriverError::Timeout(_)
            | DriverError::Disconnected
    )
}

// ---------------------------------------------------------------------------
// Reading JSON
// ---------------------------------------------------------------------------

pub fn f32_at(v: &Value, key: &str) -> Option<f32> {
    v.get(key).and_then(Value::as_f64).map(|f| f as f32)
}

pub fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

pub fn bool_at(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_round_trip() {
        let s = "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=200\nG28 X&Y?=%";
        let e = encode_query_value(s);
        assert!(!e.contains(' ') && !e.contains('&') && !e.contains('\n'));
        assert_eq!(decode_query_value(&e), s);
        assert_eq!(decode_query_value("a+b%2"), "a b%2");
        let path = format!("/printer/gcode/script?script={e}&x");
        let (p, q) = split_query(&path);
        assert_eq!(p, "/printer/gcode/script");
        assert_eq!(
            q,
            vec![("script".into(), s.into()), ("x".into(), String::new())]
        );
    }

    #[test]
    fn result_envelope_old_and_new_and_errors() {
        let r = Response::new(200, br#"{"result":{"a":1}}"#.to_vec());
        assert_eq!(result_of(&r, false).unwrap()["a"], 1);
        let old = Response::new(201, br#"{"item":{"path":"x.gcode"}}"#.to_vec());
        assert_eq!(result_of(&old, false).unwrap()["item"]["path"], "x.gcode");
        let err = Response::new(
            400,
            br#"{"error":{"code":400,"message":"Printer is already printing"}}"#.to_vec(),
        );
        assert!(matches!(
            result_of(&err, false),
            Err(DriverError::Printer { code, message }) if code == "http_400" && message == "Printer is already printing"
        ));
        let moved = Response::new(302, Vec::new());
        assert!(matches!(
            result_of(&moved, false),
            Err(DriverError::Printer { code, .. }) if code == "redirect"
        ));
        // Followed only if the key was sent with it: required or refused.
        for status in [401, 403] {
            let r = Response::new(
                status,
                br#"{"error":{"code":401,"message":"Unauthorized"}}"#.to_vec(),
            );
            assert_eq!(
                printer_code(&result_of(&r, false).unwrap_err()),
                Some(ERROR_KEY_REQUIRED)
            );
            assert_eq!(
                printer_code(&result_of(&r, true).unwrap_err()),
                Some(ERROR_KEY_REFUSED)
            );
        }
        assert!(matches!(
            result_of(&Response::new(200, b"<html>".to_vec()), false),
            Err(DriverError::Protocol(_))
        ));
    }
}
