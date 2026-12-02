//! The requests the bridge makes to the cloud (spec "Authentication and
//! pairing", "Requests"): pairing, the signed challenge for a session token,
//! and the `/hub` WebSocket upgrade. All of them are outbound.
//!
//! TLS is rustls with the `ring` provider and the OS trust store
//! (rustls-platform-verifier). Plain `http`/`ws` is refused except to a
//! loopback address (tests and local development).

use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use refab_protocol::Secret;
use refab_protocol::pairing::{
    AuthErrorBody, AuthErrorCode, CHALLENGE_PATH, ChallengeRequest, ChallengeResponse, HUB_PATH,
    MAX_DEVICE_NAME_CHARS, PAIR_PATH, PairRequest, PairResponse, PairingCode, SESSION_PATH,
    SessionRequest, SessionResponse,
};
use refab_protocol::token::{KeySetError, TokenKeySet};
use reqwest::Url;
use rustls_platform_verifier::BuilderVerifierExt;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, header::AUTHORIZATION};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use zeroize::Zeroizing;

use crate::identity::{DeviceIdentity, DeviceKey, DeviceKeyStore, RandomError, StoreError};

/// How long one HTTP request or WebSocket upgrade may take.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The socket to the hub.
pub type HubSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Why an API base URL was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiUrlError {
    /// Not a URL.
    Invalid,
    /// Not `https` (or `http` to a loopback address).
    NotTls,
    /// Carries a query, fragment or credentials.
    Extra,
}

impl fmt::Display for ApiUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ApiUrlError::Invalid => "not a URL",
            ApiUrlError::NotTls => "the API URL must be https (http only to a loopback address)",
            ApiUrlError::Extra => "the API URL must not carry a query, fragment or credentials",
        })
    }
}

impl std::error::Error for ApiUrlError {}

/// The API base URL, `https://<api>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiBase(Url);

fn is_loopback(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

impl ApiBase {
    /// Parse and check: `https`, or `http` to a loopback address; no query,
    /// fragment or credentials.
    pub fn parse(s: &str) -> Result<Self, ApiUrlError> {
        let url = Url::parse(s).map_err(|_| ApiUrlError::Invalid)?;
        match url.scheme() {
            "https" => {}
            "http" if is_loopback(&url) => {}
            _ => return Err(ApiUrlError::NotTls),
        }
        if url.host().is_none() {
            return Err(ApiUrlError::Invalid);
        }
        if url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(ApiUrlError::Extra);
        }
        Ok(ApiBase(url))
    }

    /// The URL of an API path, e.g. `/devices/pair`.
    pub fn endpoint(&self, path: &str) -> Url {
        let mut url = self.0.clone();
        let base = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{base}{path}"));
        url
    }

    /// The hub socket URL: `wss://<api>/hub` (`ws` for a loopback `http` base).
    pub fn hub_url(&self) -> Url {
        let mut url = self.endpoint(HUB_PATH);
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(scheme).expect("http(s) to ws(s) is allowed");
        url
    }
}

/// The TLS settings for every outbound connection: rustls, `ring`, the OS
/// trust store.
pub fn tls_config() -> Result<rustls::ClientConfig, rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth())
}

/// The client could not be built.
#[derive(Debug)]
pub struct ClientError(String);

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot build the cloud client: {}", self.0)
    }
}

impl std::error::Error for ClientError {}

/// Why a request failed.
#[derive(Debug)]
pub enum RequestError {
    /// The cloud refused it.
    Refused {
        /// HTTP status.
        status: u16,
        /// The `error` code, when the body had one.
        code: Option<AuthErrorCode>,
    },
    /// The answer did not parse.
    BadAnswer,
    /// Network, TLS or timeout.
    Network(String),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Refused { status, code } => match code {
                Some(code) => write!(f, "refused ({status}, {code:?})"),
                None => write!(f, "refused ({status})"),
            },
            RequestError::BadAnswer => f.write_str("the answer did not parse"),
            RequestError::Network(e) => write!(f, "network: {e}"),
        }
    }
}

impl std::error::Error for RequestError {}

impl RequestError {
    fn code(&self) -> Option<AuthErrorCode> {
        match self {
            RequestError::Refused { code, .. } => *code,
            _ => None,
        }
    }
}

/// Why pairing failed. Nothing was stored.
#[derive(Debug)]
pub enum PairError {
    /// The code is unknown, expired or used: ask the user for a new one.
    InvalidCode,
    /// The PC name is empty or longer than 64 characters.
    BadName,
    /// The cloud sent a key set the bridge will not pin.
    BadKeySet(KeySetError),
    /// The cloud sent an empty key set.
    EmptyKeySet,
    /// The cloud sent a key set that differs from the one the tray read
    /// from the server it supervises (spec "Authentication and pairing",
    /// step 2).
    KeysDiffer,
    /// The request failed.
    Request(RequestError),
    /// The OS random generator failed.
    Random(RandomError),
    /// The identity could not be stored.
    Store(StoreError),
}

impl fmt::Display for PairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PairError::InvalidCode => f.write_str("the pairing code is wrong or has expired"),
            PairError::BadName => f.write_str("the PC name must be 1 to 64 characters"),
            PairError::BadKeySet(e) => write!(f, "the cloud sent a bad key set: {e}"),
            PairError::EmptyKeySet => f.write_str("the cloud sent an empty key set"),
            PairError::KeysDiffer => f.write_str(
                "the key set from pairing differs from the one the tray read from the server",
            ),
            PairError::Request(e) => write!(f, "pairing failed: {e}"),
            PairError::Random(e) => write!(f, "pairing failed: {e}"),
            PairError::Store(e) => write!(f, "pairing failed: {e}"),
        }
    }
}

impl std::error::Error for PairError {}

/// Why a connection could not be opened.
#[derive(Debug)]
pub enum ConnectError {
    /// The device is unknown or was revoked: stop and pair again.
    Revoked,
    /// Anything else: retry with backoff.
    Retry(String),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnectError::Revoked => f.write_str("the device was revoked; pair again"),
            ConnectError::Retry(e) => write!(f, "cannot connect: {e}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<RequestError> for ConnectError {
    fn from(e: RequestError) -> Self {
        if e.code() == Some(AuthErrorCode::Revoked) {
            ConnectError::Revoked
        } else {
            ConnectError::Retry(e.to_string())
        }
    }
}

/// The bridge's client for the cloud.
#[derive(Clone, Debug)]
pub struct Cloud {
    api: ApiBase,
    http: reqwest::Client,
    tls: Arc<rustls::ClientConfig>,
}

impl Cloud {
    /// A client for `api`.
    pub fn new(api: ApiBase) -> Result<Self, ClientError> {
        let tls = tls_config().map_err(|e| ClientError(e.to_string()))?;
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls.clone())
            // The socket goes direct; so do the requests that open it.
            .no_proxy()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| ClientError(e.to_string()))?;
        Ok(Cloud {
            api,
            http,
            tls: Arc::new(tls),
        })
    }

    /// The API base.
    pub fn api(&self) -> &ApiBase {
        &self.api
    }

    async fn post<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        path: &str,
        body: &Req,
    ) -> Result<Resp, RequestError> {
        let response = self
            .http
            .post(self.api.endpoint(path))
            .json(body)
            .send()
            .await
            .map_err(|e| RequestError::Network(e.without_url().to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|e| RequestError::Network(e.without_url().to_string()))?;
        if status.is_success() {
            serde_json::from_slice(&bytes).map_err(|_| RequestError::BadAnswer)
        } else {
            let code = serde_json::from_slice::<AuthErrorBody>(&bytes)
                .ok()
                .map(|b| b.error);
            Err(RequestError::Refused {
                status: status.as_u16(),
                code,
            })
        }
    }

    /// Pair with the code the tray got from the server: make a new device
    /// key, send its public key, check the key set the server returns, pin it
    /// only if it equals `expected_keys` (the set the tray read over the
    /// supervision channel), and store the identity (replacing any earlier
    /// one). Nothing is stored on failure.
    pub async fn pair(
        &self,
        code: PairingCode,
        name: Option<String>,
        expected_keys: &TokenKeySet,
        store: &dyn DeviceKeyStore,
    ) -> Result<DeviceIdentity, PairError> {
        if let Some(name) = &name
            && !(1..=MAX_DEVICE_NAME_CHARS).contains(&name.chars().count())
        {
            return Err(PairError::BadName);
        }
        let key = DeviceKey::generate().map_err(PairError::Random)?;
        let request = PairRequest {
            code,
            public_key: key.public_key(),
            name,
        };
        let answer: PairResponse =
            self.post(PAIR_PATH, &request)
                .await
                .map_err(|e| match e.code() {
                    Some(AuthErrorCode::InvalidCode) => PairError::InvalidCode,
                    _ => PairError::Request(e),
                })?;
        if answer.token_keys.keys.is_empty() {
            return Err(PairError::EmptyKeySet);
        }
        answer.token_keys.verifier().map_err(PairError::BadKeySet)?;
        if !same_keys(&answer.token_keys, expected_keys) {
            tracing::warn!("pairing refused: the key set differs from the one the tray read");
            return Err(PairError::KeysDiffer);
        }
        let identity = DeviceIdentity {
            device_id: answer.device_id,
            key,
            token_keys: answer.token_keys,
        };
        store.save(&identity).map_err(PairError::Store)?;
        tracing::info!(device_id = %identity.device_id, "paired");
        Ok(identity)
    }

    /// Sign a fresh challenge and exchange it for a single-use session token.
    pub async fn session_token(&self, identity: &DeviceIdentity) -> Result<Secret, ConnectError> {
        let device_id = identity.device_id.clone();
        let ChallengeResponse { challenge } = self
            .post(
                CHALLENGE_PATH,
                &ChallengeRequest {
                    device_id: device_id.clone(),
                },
            )
            .await?;
        let signature = identity.key.sign_challenge(&device_id, &challenge);
        let SessionResponse { session_token } = self
            .post(
                SESSION_PATH,
                &SessionRequest {
                    device_id,
                    challenge,
                    signature,
                },
            )
            .await?;
        Ok(session_token)
    }

    /// Authenticate and open the hub socket.
    pub async fn connect(&self, identity: &DeviceIdentity) -> Result<HubSocket, ConnectError> {
        let token = self.session_token(identity).await?;
        let mut request = self
            .api
            .hub_url()
            .as_str()
            .into_client_request()
            .map_err(|e| ConnectError::Retry(e.to_string()))?;
        let header = Zeroizing::new(format!("Bearer {}", token.expose()));
        let mut bearer = HeaderValue::from_str(&header)
            .map_err(|_| ConnectError::Retry("the session token is not a valid header".into()))?;
        bearer.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, bearer);
        let connector = Connector::Rustls(self.tls.clone());
        let upgrade =
            tokio_tungstenite::connect_async_tls_with_config(request, None, true, Some(connector));
        match tokio::time::timeout(REQUEST_TIMEOUT, upgrade).await {
            Err(_) => Err(ConnectError::Retry("the upgrade timed out".into())),
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) => {
                Err(ConnectError::Retry(format!(
                    "the hub refused the upgrade ({})",
                    response.status()
                )))
            }
            Ok(Err(e)) => Err(ConnectError::Retry(e.to_string())),
            Ok(Ok((socket, _))) => Ok(socket),
        }
    }
}

/// Whether two key sets hold the same keys (in any order).
fn same_keys(a: &TokenKeySet, b: &TokenKeySet) -> bool {
    let sorted = |set: &TokenKeySet| {
        let mut keys = set.keys.clone();
        keys.sort_by(|x, y| x.kid.as_str().cmp(y.kid.as_str()));
        keys
    };
    sorted(a) == sorted(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_base_needs_tls_except_on_loopback() {
        let api = ApiBase::parse("https://api.refab.ai").unwrap();
        assert_eq!(
            api.endpoint(PAIR_PATH).as_str(),
            "https://api.refab.ai/devices/pair"
        );
        assert_eq!(api.hub_url().as_str(), "wss://api.refab.ai/hub");
        let prefixed = ApiBase::parse("https://example.test/v0/").unwrap();
        assert_eq!(prefixed.hub_url().as_str(), "wss://example.test/v0/hub");
        let local = ApiBase::parse("http://127.0.0.1:8080").unwrap();
        assert_eq!(local.hub_url().as_str(), "ws://127.0.0.1:8080/hub");
        assert!(ApiBase::parse("http://localhost:1").is_ok());
        assert!(ApiBase::parse("http://[::1]:1").is_ok());
        assert_eq!(
            ApiBase::parse("http://api.refab.ai"),
            Err(ApiUrlError::NotTls)
        );
        assert_eq!(
            ApiBase::parse("http://192.168.1.5"),
            Err(ApiUrlError::NotTls)
        );
        assert_eq!(ApiBase::parse("ws://127.0.0.1"), Err(ApiUrlError::NotTls));
        assert_eq!(ApiBase::parse("ftp://x"), Err(ApiUrlError::NotTls));
        assert_eq!(ApiBase::parse("nonsense"), Err(ApiUrlError::Invalid));
        assert_eq!(
            ApiBase::parse("https://a.test/?x=1"),
            Err(ApiUrlError::Extra)
        );
        assert_eq!(
            ApiBase::parse("https://u:p@a.test/"),
            Err(ApiUrlError::Extra)
        );
    }

    #[test]
    fn tls_uses_ring() {
        let config = tls_config().unwrap();
        assert!(!config.crypto_provider().cipher_suites.is_empty());
        let ring = rustls::crypto::ring::default_provider();
        assert_eq!(
            config.crypto_provider().cipher_suites.len(),
            ring.cipher_suites.len()
        );
    }
}
