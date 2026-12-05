//! The tray's client for the server it supervises: plain HTTP to the
//! loopback listener only, with the tray's per-start credential as
//! `Authorization: Bearer` (`supervision-channel.md`). The credential lives
//! in memory only (from `ready`), is marked sensitive in every request and is
//! never logged. Neither are the bodies: they hold the QR payload, grant
//! tokens and the model API key.

use std::fmt;
use std::time::Duration;

use refab_bridge_core::protocol::{Secret, Timestamp};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::channel::Ready;

/// How long one request may take.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a project's export or import (up to 4 GiB) may take.
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(4 * 3600);

/// A request the server refused or that failed. Never holds a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApiError {
    /// The HTTP status, when there was an answer.
    pub status: Option<u16>,
    /// The server's error code (`lan_off`, `not_implemented`, …), or
    /// `unreachable` / `bad_answer`.
    pub code: String,
    /// What to tell the person.
    pub message: String,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    fn network(e: reqwest::Error) -> Self {
        ApiError {
            status: None,
            code: "unreachable".into(),
            message: format!("the server did not answer: {}", e.without_url()),
        }
    }

    fn bad_answer() -> Self {
        ApiError {
            status: None,
            code: "bad_answer".into(),
            message: "the server's answer did not parse".into(),
        }
    }
}

/// The app socket to the server (`GET /v1/app/socket`), plain WebSocket on
/// 127.0.0.1.
pub type AppSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The QR code for pairing a phone.
pub struct PairingQr {
    /// `refab://pair?v=1&a=…&c=…&f=…`: holds a one-time code, a secret.
    pub payload: Secret,
    /// When the code expires.
    pub expires_at: Timestamp,
}

/// A paired phone, as `GET /v1/phones` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// `phn_…`.
    pub phone_id: String,
    /// Its name.
    pub name: String,
    /// When it was paired.
    pub paired_at: Timestamp,
    /// When it last made a request.
    pub last_seen: Option<Timestamp>,
    /// Paired with a link key, so it can be given remote access at all
    /// (`remote-link.md`, "The Windows app"). Absent from a server before
    /// the remote link: `false`.
    #[serde(default)]
    pub link_key: bool,
    /// A person turned its **Remote access** on (`PATCH /v1/phones/{id}`
    /// `{remote}`; "Security requirements": off for every new phone).
    #[serde(default)]
    pub remote: bool,
    /// Its remote access was turned off because it was not seen for 30 days.
    #[serde(default)]
    pub remote_lapsed: bool,
    /// Connected over the remote link now.
    #[serde(default)]
    pub connected_remotely: bool,
}

/// An agent grant, as the server returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// `agt_…`.
    pub agent_id: String,
    /// The name shown.
    pub name: String,
    /// Its scopes (`view`, `design`, `prepare`, `print`, `control`,
    /// `raw_gcode`).
    pub scopes: Vec<String>,
    /// Printer allow-list; `None` = every printer.
    pub printers: Option<Vec<String>>,
    /// Revoked.
    pub revoked: bool,
    /// Suspended by the kill switch (`view` only).
    pub suspended: bool,
    /// `assistant` or `mcp`.
    pub kind: String,
}

/// A printer as the server knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerPrinter {
    /// `prn_…`.
    pub printer_id: String,
    /// Display name.
    pub name: String,
    /// Driver module.
    pub driver: String,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorFields,
}

#[derive(Deserialize)]
struct ErrorFields {
    code: String,
    #[serde(default)]
    message: String,
}

/// The tray's client for one run of the server.
#[derive(Clone)]
pub struct TrayClient {
    http: reqwest::Client,
    base: String,
    credential: Secret,
}

impl fmt::Debug for TrayClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrayClient")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl TrayClient {
    /// The shared HTTP client: no proxy (loopback goes direct), timeouts,
    /// the link's TLS set-up (unused: every request is plain HTTP to
    /// 127.0.0.1).
    pub fn http() -> reqwest::Client {
        let builder = reqwest::Client::builder()
            .no_proxy()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(REQUEST_TIMEOUT);
        let builder = match refab_bridge_core::link::cloud::tls_config() {
            Ok(tls) => builder.tls_backend_preconfigured(tls),
            Err(e) => {
                tracing::warn!(error = %e, "no TLS set-up; the tray uses plain loopback HTTP only");
                builder
            }
        };
        builder.build().expect("the tray's HTTP client builds")
    }

    /// A client for the server that sent `ready` (its loopback listener is
    /// a loopback address: the channel checked it).
    pub fn with_http(http: reqwest::Client, ready: &Ready) -> Self {
        TrayClient {
            http,
            base: format!("http://{}", ready.loopback),
            credential: ready.tray_credential.clone(),
        }
    }

    /// A client for `ready` with its own HTTP client.
    pub fn new(ready: &Ready) -> Self {
        Self::with_http(Self::http(), ready)
    }

    fn bearer(&self) -> HeaderValue {
        let text = Zeroizing::new(format!("Bearer {}", self.credential.expose()));
        let mut value = HeaderValue::from_str(&text)
            .unwrap_or_else(|_| HeaderValue::from_static("Bearer invalid"));
        value.set_sensitive(true);
        value
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Vec<u8>, ApiError> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header(AUTHORIZATION, self.bearer());
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(ApiError::network)?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(ApiError::network)?;
        if status.is_success() {
            return Ok(bytes.to_vec());
        }
        let fields = serde_json::from_slice::<ErrorBody>(&bytes)
            .ok()
            .map(|b| b.error);
        Err(ApiError {
            status: Some(status.as_u16()),
            code: fields
                .as_ref()
                .map_or_else(|| default_code(status).to_owned(), |f| f.code.clone()),
            message: fields
                .map(|f| f.message)
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| format!("the server answered {status}")),
        })
    }

    async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, ApiError> {
        let bytes = self.send(method, path, body).await?;
        serde_json::from_slice(&bytes).map_err(|_| ApiError::bad_answer())
    }

    /// One request on the window's behalf (`crate::window::gateway`, which
    /// checked the route first): the status and the body, whatever the
    /// status. Only a request that got no HTTP answer is an error. The
    /// credential is added here and nowhere else; the body is never logged.
    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>), ApiError> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header(AUTHORIZATION, self.bearer())
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let response = request.send().await.map_err(ApiError::network)?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(ApiError::network)?;
        Ok((status, bytes.to_vec()))
    }

    /// Open the app socket at `path` (`app-socket.md`, "Endpoint") on the
    /// loopback listener, plain `ws://`, with the tray credential in
    /// `Authorization` (marked sensitive; never logged). The window's
    /// Assistant uses it through [`crate::window::assistant`]; the socket
    /// never leaves Rust.
    pub async fn open_socket(&self, path: &str) -> Result<AppSocket, ApiError> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        use tokio_tungstenite::tungstenite::http::HeaderValue as WsHeaderValue;
        let address = self.base.strip_prefix("http://").unwrap_or(&self.base);
        let mut request = format!("ws://{address}{path}")
            .into_client_request()
            .map_err(|_| ApiError::bad_answer())?;
        let text = Zeroizing::new(format!("Bearer {}", self.credential.expose()));
        let mut value = WsHeaderValue::from_str(&text)
            .unwrap_or_else(|_| WsHeaderValue::from_static("Bearer invalid"));
        value.set_sensitive(true);
        request.headers_mut().insert("authorization", value);
        let connect = tokio_tungstenite::connect_async(request);
        match tokio::time::timeout(REQUEST_TIMEOUT, connect).await {
            Ok(Ok((socket, _))) => Ok(socket),
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) => {
                let status = response.status().as_u16();
                Err(ApiError {
                    status: Some(status),
                    code: default_code(response.status()).to_owned(),
                    message: format!("the server refused the app socket ({status})"),
                })
            }
            Ok(Err(_)) | Err(_) => Err(ApiError {
                status: None,
                code: "unreachable".into(),
                message: "the server did not open the app socket".into(),
            }),
        }
    }

    /// A request with the credential and a long timeout, for a project's
    /// files, its export and its import (`crate::window::projects`), which
    /// can take far longer than [`REQUEST_TIMEOUT`]. The caller checked the
    /// path; the body and the answer are never logged.
    pub(crate) fn transfer(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header(AUTHORIZATION, self.bearer())
            .timeout(TRANSFER_TIMEOUT)
    }

    /// Whether `bytes` hold this client's credential (the window's
    /// gateway refuses to hand such an answer to the web view).
    pub fn holds_credential(&self, bytes: &[u8]) -> bool {
        let whole = self.credential.expose();
        // The credential, and its random part alone (`rft.<hex>`).
        let random = whole.rsplit('.').next().unwrap_or(whole);
        [whole, random].iter().any(|s| {
            let s = s.as_bytes();
            s.len() >= 16 && bytes.windows(s.len()).any(|w| w == s)
        })
    }

    /// `GET /healthz`.
    pub async fn health(&self) -> Result<(), ApiError> {
        self.send(Method::GET, "/healthz", None).await.map(drop)
    }

    /// `POST /v1/pairing/qr` `{remote}`: a new QR code (any unused one is
    /// cancelled). `remote` is the welcome screen's tick (W-09): a phone
    /// that pairs with this code and sends its link key gets remote access,
    /// and the remote link is turned on. `409 lan_off` while the phones'
    /// listener is off.
    pub async fn pairing_qr(&self, remote: bool) -> Result<PairingQr, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            payload: Secret,
            expires_at: Timestamp,
        }
        let a: Answer = self
            .json(
                Method::POST,
                "/v1/pairing/qr",
                Some(serde_json::json!({ "remote": remote })),
            )
            .await?;
        Ok(PairingQr {
            payload: a.payload,
            expires_at: a.expires_at,
        })
    }

    /// `GET /v1/phones`.
    pub async fn phones(&self) -> Result<Vec<Phone>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            phones: Vec<Phone>,
        }
        let a: Answer = self.json(Method::GET, "/v1/phones", None).await?;
        Ok(a.phones)
    }

    /// `DELETE /v1/phones/{phone_id}`: its credential stops working at once.
    pub async fn remove_phone(&self, phone_id: &str) -> Result<(), ApiError> {
        let path = format!("/v1/phones/{}", path_segment(phone_id)?);
        self.send(Method::DELETE, &path, None).await.map(drop)
    }

    /// `PATCH /v1/phones/{phone_id}` `{name}`.
    pub async fn rename_phone(&self, phone_id: &str, name: &str) -> Result<(), ApiError> {
        let path = format!("/v1/phones/{}", path_segment(phone_id)?);
        self.send(Method::PATCH, &path, Some(json!({ "name": name })))
            .await
            .map(drop)
    }

    /// `PATCH /v1/phones/{phone_id}` `{remote}`: a person turns the phone's
    /// remote access on or off (`remote-link.md`, "Security requirements").
    /// Off cuts it off at once.
    pub async fn set_phone_remote(&self, phone_id: &str, on: bool) -> Result<(), ApiError> {
        let path = format!("/v1/phones/{}", path_segment(phone_id)?);
        self.send(Method::PATCH, &path, Some(json!({ "remote": on })))
            .await
            .map(drop)
    }

    /// `POST /v1/phones/{phone_id}/disconnect-remote`: the phone's remote
    /// connections close now (its remote access stays as it is).
    pub async fn disconnect_remote(&self, phone_id: &str) -> Result<(), ApiError> {
        let path = format!("/v1/phones/{}/disconnect-remote", path_segment(phone_id)?);
        self.send(Method::POST, &path, None).await.map(drop)
    }

    /// `GET /v1/grants`.
    pub async fn grants(&self) -> Result<Vec<Grant>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            grants: Vec<Grant>,
        }
        let a: Answer = self.json(Method::GET, "/v1/grants", None).await?;
        Ok(a.grants)
    }

    /// `POST /v1/grants`: the grant and its token, the only time the token
    /// is shown.
    pub async fn create_grant(
        &self,
        name: &str,
        scopes: &[String],
        printers: Option<&[String]>,
    ) -> Result<(Grant, Secret), ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            grant: Grant,
            token: Secret,
        }
        let a: Answer = self
            .json(
                Method::POST,
                "/v1/grants",
                Some(json!({ "name": name, "scopes": scopes, "printers": printers })),
            )
            .await?;
        Ok((a.grant, a.token))
    }

    /// `POST /v1/grants/{agent_id}/token`: a new token; the old one is
    /// refused at once.
    pub async fn rotate_grant_token(&self, agent_id: &str) -> Result<Secret, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            token: Secret,
        }
        let path = format!("/v1/grants/{}/token", path_segment(agent_id)?);
        let a: Answer = self.json(Method::POST, &path, None).await?;
        Ok(a.token)
    }

    /// `PATCH /v1/grants/{agent_id}` `{"revoked": true}`.
    pub async fn revoke_grant(&self, agent_id: &str) -> Result<Grant, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            grant: Grant,
        }
        let path = format!("/v1/grants/{}", path_segment(agent_id)?);
        let a: Answer = self
            .json(Method::PATCH, &path, Some(json!({ "revoked": true })))
            .await?;
        Ok(a.grant)
    }

    /// `GET /v1/grants/local`: the install's local grant, "Claude on this
    /// PC" (ADR-0057, W-08), or `None`.
    pub async fn local_grant(&self) -> Result<Option<Grant>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            grant: Option<Grant>,
        }
        let a: Answer = self.json(Method::GET, "/v1/grants/local", None).await?;
        Ok(a.grant)
    }

    /// `POST /v1/grants/local`: make the local grant, or the one there is.
    /// The answer never holds its token; the tray never sees it.
    pub async fn create_local_grant(&self) -> Result<Grant, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            grant: Grant,
        }
        let a: Answer = self.json(Method::POST, "/v1/grants/local", None).await?;
        Ok(a.grant)
    }

    /// `DELETE /v1/grants/local`: revoke the local grant and delete its
    /// stored token. True if there was one.
    pub async fn delete_local_grant(&self) -> Result<bool, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            revoked: bool,
        }
        let a: Answer = self.json(Method::DELETE, "/v1/grants/local", None).await?;
        Ok(a.revoked)
    }

    /// `GET /v1/printers`.
    pub async fn printers(&self) -> Result<Vec<ServerPrinter>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            printers: Vec<ServerPrinter>,
        }
        let a: Answer = self.json(Method::GET, "/v1/printers", None).await?;
        Ok(a.printers)
    }

    /// `PUT /v1/secrets/{name}` `{value}`: the value goes to the server's
    /// DPAPI store and is never shown again.
    pub async fn put_secret(&self, name: &str, value: &Secret) -> Result<(), ApiError> {
        let path = format!("/v1/secrets/{}", path_segment(name)?);
        self.send(Method::PUT, &path, Some(json!({ "value": value.expose() })))
            .await
            .map(drop)
    }

    /// `POST /v1/kill-switch`. `501 not_implemented` until M1-10.
    pub async fn kill_switch(&self) -> Result<(), ApiError> {
        self.send(Method::POST, "/v1/kill-switch", None)
            .await
            .map(drop)
    }

    /// Hold the engine pack while the tray changes its folder
    /// (`worker-protocol.md`, "Adding, updating and removing it"):
    /// `scan_running` while a scan runs. The tray's own route.
    pub async fn engine_hold(&self) -> Result<(), ApiError> {
        self.send(Method::POST, "/v1/compute/engine/hold", None)
            .await
            .map(drop)
    }

    /// The engine pack's folder changed: the server reads its manifest
    /// again, and the hold ends.
    pub async fn engine_reload(&self) -> Result<(), ApiError> {
        self.send(Method::POST, "/v1/compute/engine/reload", None)
            .await
            .map(drop)
    }

    /// Whether a scan or a design from photos wants the scan engine
    /// (W-11: `GET /v1/compute`'s `engine.wanted`).
    pub async fn engine_wanted(&self) -> Result<bool, ApiError> {
        let body = self.send(Method::GET, "/v1/compute", None).await?;
        Ok(serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| v["engine"]["wanted"].as_bool())
            .unwrap_or(false))
    }

    /// The scan engine's download, for whoever asked (W-11:
    /// `PUT /v1/compute/engine/progress`).
    pub async fn engine_progress(&self, report: Value) -> Result<(), ApiError> {
        self.send(Method::PUT, "/v1/compute/engine/progress", Some(report))
            .await
            .map(drop)
    }
}

fn default_code(status: StatusCode) -> &'static str {
    match status {
        StatusCode::UNAUTHORIZED => "unauthenticated",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::NOT_IMPLEMENTED => "not_implemented",
        _ => "error",
    }
}

/// An ID or name used in a path: letters, digits, `_`, `-`, `.` only.
fn path_segment(s: &str) -> Result<&str, ApiError> {
    let ok = (1..=80).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if ok {
        Ok(s)
    } else {
        Err(ApiError {
            status: None,
            code: "bad_request".into(),
            message: "not a valid ID".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segments_are_plain() {
        assert!(path_segment("phn_01JD7X8K3M5N6P7Q8R9S0T1V2W").is_ok());
        assert!(path_segment("model-api-key").is_ok());
        for bad in ["", "../x", "a/b", "a?b", "a b", "a%2F"] {
            assert!(path_segment(bad).is_err(), "{bad}");
        }
    }
}
