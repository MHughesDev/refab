//! The phone: what the Android app does on the wire (M1-11), scripted.
//!
//! It reaches the server only on its local-network listener, over HTTPS, and
//! accepts the server only if the SHA-256 of its certificate is the
//! fingerprint from the pairing QR code (no names, no chain: safety policy,
//! "Phone pairing and agent credentials"). After pairing it sends its
//! `rfp.` credential on every request and on the app socket.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde_json::{Value, json};
use sha2::Digest;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::server::request;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The phone's check: the certificate's SHA-256 is the pinned fingerprint.
#[derive(Debug)]
struct Pinned {
    fingerprint: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if hex(&sha2::Sha256::digest(end_entity.as_ref())) == self.fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "certificate fingerprint mismatch".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// A TLS client configuration that pins `fingerprint`.
pub fn pinned_tls(fingerprint: &str) -> ClientConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            fingerprint: fingerprint.to_owned(),
            provider,
        }))
        .with_no_client_auth()
}

/// The parts of a pairing QR code payload: address, code, fingerprint.
pub fn parse_qr(payload: &str) -> (SocketAddr, String, String) {
    let query = payload
        .strip_prefix("refab://pair?")
        .expect("a pairing payload");
    let mut parts = query.split('&');
    let mut next = |key: &str| {
        let part = parts.next().expect("a parameter");
        part.strip_prefix(&format!("{key}="))
            .unwrap_or_else(|| panic!("{key} in order: {payload}"))
            .to_owned()
    };
    assert_eq!(next("v"), "1");
    let addr = next("a").parse().expect("an address");
    let code = next("c");
    let fingerprint = next("f");
    (addr, code, fingerprint)
}

/// A phone that knows the server's address and pinned fingerprint.
pub struct Phone {
    pub addr: SocketAddr,
    pub fingerprint: String,
    pub phone_id: Option<String>,
    pub credential: Option<String>,
    client: reqwest::Client,
}

impl Phone {
    /// A phone that scanned `payload` (not paired yet).
    pub fn scanned(payload: &str) -> (Phone, String) {
        let (addr, code, fingerprint) = parse_qr(payload);
        let client = reqwest::Client::builder()
            .no_proxy()
            .use_preconfigured_tls(pinned_tls(&fingerprint))
            .timeout(Duration::from_secs(20))
            .build()
            .expect("HTTP client");
        (
            Phone {
                addr,
                fingerprint,
                phone_id: None,
                credential: None,
                client,
            },
            code,
        )
    }

    /// Scan `payload` and claim its code.
    pub async fn pair(payload: &str, name: &str) -> Phone {
        let (mut phone, code) = Phone::scanned(payload);
        let (status, res) = phone
            .call_as(
                None,
                "POST",
                "/v1/pairing/claim",
                Some(json!({"code": code, "name": name})),
            )
            .await;
        assert_eq!(status, 201, "pairing: {res}");
        phone.phone_id = Some(res["phone_id"].as_str().unwrap().to_owned());
        let credential = res["credential"].as_str().unwrap().to_owned();
        assert!(credential.starts_with("rfp."), "a phone credential");
        phone.credential = Some(credential);
        phone
    }

    fn url(&self, path: &str) -> String {
        format!("https://{}{path}", self.addr)
    }

    /// A request with the phone's own credential.
    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let cred = self.credential.clone();
        self.call_as(cred.as_deref(), method, path, body).await
    }

    /// A request with `token` instead (or none).
    pub async fn call_as(
        &self,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        request(&self.client, method, &self.url(path), token, body).await
    }

    /// Upload a G-code file (`POST /v1/files`); the file record.
    pub async fn upload_gcode(&self, name: &str, bytes: Vec<u8>) -> Value {
        let res = self
            .client
            .post(self.url(&format!("/v1/files?kind=gcode&name={name}")))
            .header(
                "authorization",
                format!("Bearer {}", self.credential.as_deref().unwrap()),
            )
            .header("content-type", "text/x.gcode")
            .body(bytes)
            .send()
            .await
            .expect("the upload is answered");
        let status = res.status().as_u16();
        let body: Value = serde_json::from_slice(&res.bytes().await.unwrap()).unwrap();
        assert_eq!(status, 201, "upload: {body}");
        body["file"].clone()
    }

    /// A request with a raw body of `content_type` (a capture photo,
    /// `image/jpeg`); the status and the JSON answer.
    pub async fn post_bytes(&self, path: &str, content_type: &str, bytes: Vec<u8>) -> (u16, Value) {
        let res = self
            .client
            .post(self.url(path))
            .header(
                "authorization",
                format!("Bearer {}", self.credential.as_deref().unwrap()),
            )
            .header("content-type", content_type)
            .body(bytes)
            .send()
            .await
            .expect("the request is answered");
        let status = res.status().as_u16();
        let bytes = res.bytes().await.unwrap_or_default();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Open the app socket with the phone's credential.
    pub async fn socket(&self) -> AppSocket {
        let cred = self.credential.clone();
        self.socket_as(cred.as_deref())
            .await
            .unwrap_or_else(|status| panic!("the app socket was refused: {status}"))
    }

    /// Open the app socket with `token` (or none); `Err(status)` when the
    /// upgrade is refused.
    pub async fn socket_as(&self, token: Option<&str>) -> Result<AppSocket, u16> {
        let tcp = TcpStream::connect(self.addr).await.expect("TCP connects");
        let tls = TlsConnector::from(Arc::new(pinned_tls(&self.fingerprint)))
            .connect(ServerName::try_from("refab-server").unwrap(), tcp)
            .await
            .expect("the pinned TLS handshake");
        let mut req = format!("ws://{}/v1/app/socket", self.addr)
            .into_client_request()
            .unwrap();
        if let Some(t) = token {
            req.headers_mut()
                .insert("authorization", format!("Bearer {t}").parse().unwrap());
        }
        match tokio_tungstenite::client_async(req, tls).await {
            Ok((ws, _)) => Ok(AppSocket {
                ws,
                seen: Vec::new(),
            }),
            Err(tokio_tungstenite::tungstenite::Error::Http(res)) => Err(res.status().as_u16()),
            Err(e) => panic!("the app socket upgrade failed: {e}"),
        }
    }
}

/// The app's socket: what it sent and every frame it got.
pub struct AppSocket {
    ws: WebSocketStream<TlsStream<TcpStream>>,
    /// Every frame received so far, in order.
    pub seen: Vec<Value>,
}

impl AppSocket {
    /// Send one frame.
    pub async fn send(&mut self, frame: Value) {
        self.ws
            .send(Message::text(frame.to_string()))
            .await
            .expect("the socket is open");
    }

    /// Send raw text.
    pub async fn send_text(&mut self, text: &str) {
        self.ws
            .send(Message::text(text.to_owned()))
            .await
            .expect("the socket is open");
    }

    /// The next frame within `limit`, if any.
    pub async fn next(&mut self, limit: Duration) -> Option<Value> {
        loop {
            let msg = tokio::time::timeout(limit, self.ws.next()).await.ok()??;
            match msg.ok()? {
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(t.as_str()).expect("frames are JSON");
                    self.seen.push(v.clone());
                    return Some(v);
                }
                Message::Close(_) => return None,
                _ => continue,
            }
        }
    }

    /// Read frames until one satisfies `pred` (it is returned); panics after
    /// `limit`.
    pub async fn until(
        &mut self,
        what: &str,
        limit: Duration,
        mut pred: impl FnMut(&Value) -> bool,
    ) -> Value {
        if let Some(v) = self.seen.iter().find(|v| pred(v)) {
            return v.clone();
        }
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            match self.next(left).await {
                Some(v) if pred(&v) => return v,
                Some(_) => continue,
                None => panic!("no {what} on the app socket; saw {:#?}", self.seen),
            }
        }
    }

    /// Read every frame that arrives within `quiet` of the last one.
    pub async fn drain(&mut self, quiet: Duration) {
        while self.next(quiet).await.is_some() {}
    }
}
