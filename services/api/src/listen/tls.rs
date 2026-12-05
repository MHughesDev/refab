//! The server's own TLS certificate and the local-network listener's TLS
//! (safety policy, "Two listeners"; ADR-0028).
//!
//! The certificate is self-signed (ECDSA P-256), made at the server's first
//! start and kept: its private key and the certificate are held together
//! with DPAPI in the secret store (`tls-key`), so the fingerprint the phones
//! pinned survives restarts. The phone checks only the fingerprint, the
//! SHA-256 of the DER certificate, never a name or a chain. TLS is rustls
//! with the `ring` provider.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use refab_protocol::Secret;
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use super::conns::{Closable, Connections};
use crate::auth::{hex, hex_bytes, sha256};
use crate::secrets::{SecretName, SecretStore};

/// How long a TLS handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// How many TLS handshakes may run at once. A connection accepted while
/// this many are running is dropped at once, so a flood of half-open
/// connections on the private network holds at most this many tasks (each
/// for at most [`HANDSHAKE_TIMEOUT`]) and never exhausts the server. A
/// connection whose handshake is done no longer counts.
pub const MAX_HANDSHAKES: usize = 32;

/// The certificate's only name. Phones ignore it; it does not depend on the
/// PC's address, so the certificate stays the same when the address changes.
const CERT_NAME: &str = "refab-server";

#[derive(Serialize, Deserialize)]
struct Stored {
    v: u32,
    key_pkcs8: String,
    cert_der: String,
}

/// The server's certificate and key.
pub struct ServerCert {
    cert_der: Vec<u8>,
    key_pkcs8: Secret,
    fingerprint: String,
}

impl std::fmt::Debug for ServerCert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerCert")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// The SHA-256 of a DER certificate, as 64 lower-case hex characters.
pub fn fingerprint(cert_der: &[u8]) -> String {
    hex(&sha256(cert_der))
}

impl ServerCert {
    /// Make a new certificate and key.
    pub fn generate() -> Result<Self, String> {
        let key = rcgen::KeyPair::generate().map_err(|e| format!("cannot make a TLS key: {e}"))?;
        let mut params = rcgen::CertificateParams::new(vec![CERT_NAME.to_owned()])
            .map_err(|e| format!("cannot make a certificate: {e}"))?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "Refab server");
        let cert = params
            .self_signed(&key)
            .map_err(|e| format!("cannot make a certificate: {e}"))?;
        let cert_der = cert.der().to_vec();
        Ok(ServerCert {
            fingerprint: fingerprint(&cert_der),
            cert_der,
            key_pkcs8: Secret::new(hex(&key.serialize_der())),
        })
    }

    /// The certificate kept in `secrets`, or a new one made and kept there.
    pub async fn load_or_create(secrets: &dyn SecretStore) -> Result<Self, String> {
        let name = SecretName::new(SecretName::TLS_KEY).map_err(|e| e.to_string())?;
        if let Some(stored) = secrets.get(&name).await.map_err(|e| e.to_string())? {
            let parsed: Option<Stored> = serde_json::from_str(stored.expose()).ok();
            match parsed {
                Some(s) if s.v == 1 => {
                    let cert_der = hex_bytes(&s.cert_der)
                        .ok_or("the stored TLS certificate is not readable")?;
                    let cert = ServerCert {
                        fingerprint: fingerprint(&cert_der),
                        cert_der,
                        key_pkcs8: Secret::new(s.key_pkcs8),
                    };
                    cert.server_config()?;
                    return Ok(cert);
                }
                _ => return Err("the stored TLS certificate is not readable".into()),
            }
        }
        let cert = Self::generate()?;
        let stored = serde_json::to_string(&Stored {
            v: 1,
            key_pkcs8: cert.key_pkcs8.expose().to_owned(),
            cert_der: hex(&cert.cert_der),
        })
        .map_err(|e| e.to_string())?;
        secrets
            .put(&name, &Secret::new(stored))
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(fingerprint = %cert.fingerprint, "made the server's TLS certificate");
        Ok(cert)
    }

    /// The SHA-256 fingerprint of the DER certificate (the QR code's `f`).
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// The DER certificate.
    pub fn der(&self) -> &[u8] {
        &self.cert_der
    }

    /// The rustls server configuration (ring provider, HTTP/1.1).
    pub fn server_config(&self) -> Result<Arc<ServerConfig>, String> {
        let key = hex_bytes(self.key_pkcs8.expose()).ok_or("the TLS key is not readable")?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(self.cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
            )
            .map_err(|e| format!("the TLS key does not fit the certificate: {e}"))?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

/// A TLS connection on the local-network listener, closed when its phone
/// is removed.
pub type LanStream = Closable<TlsStream<TcpStream>>;

/// The phone surface's TLS, shared by the local-network listener and the
/// remote link (`remote-link.md`, "Streams"): the server's certificate and
/// one cap of [`MAX_HANDSHAKES`] handshakes at once, each within
/// [`HANDSHAKE_TIMEOUT`]. Both feed every byte stream (a TCP connection, a
/// QUIC stream) through [`PhoneTls::accept`].
#[derive(Clone)]
pub struct PhoneTls {
    acceptor: TlsAcceptor,
    handshakes: Arc<Semaphore>,
}

impl PhoneTls {
    /// TLS with `config`, at most `max_handshakes` at once.
    pub fn new(config: Arc<ServerConfig>, max_handshakes: usize) -> Self {
        PhoneTls {
            acceptor: TlsAcceptor::from(config),
            handshakes: Arc::new(Semaphore::new(max_handshakes)),
        }
    }

    /// Take a handshake place for `io` now: `None` (and `io` is dropped at
    /// once, before any task or buffer) when every place is taken; else the
    /// handshake to run, which frees its place when it ends either way.
    pub fn accept<S>(
        &self,
        io: S,
    ) -> Option<impl Future<Output = io::Result<TlsStream<S>>> + Send + 'static>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let permit = self.handshakes.clone().try_acquire_owned().ok()?;
        let acceptor = self.acceptor.clone();
        Some(async move {
            let handshake = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(io)).await;
            drop(permit);
            match handshake {
                Ok(result) => result,
                Err(_) => Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "TLS handshake timed out",
                )),
            }
        })
    }
}

/// The local-network listener: TCP accept, then the TLS handshake in its own
/// task (so a slow client never holds up others), then the connection is
/// handed to the HTTP server. At most [`MAX_HANDSHAKES`] handshakes run at
/// once; a connection over that is closed without a handshake.
pub struct LanListener {
    rx: mpsc::Receiver<(LanStream, SocketAddr)>,
    local: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for LanListener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl LanListener {
    /// Serve TLS with `config` on `tcp`, registering connections in `conns`.
    pub fn new(
        tcp: TcpListener,
        config: Arc<ServerConfig>,
        conns: Arc<Connections>,
    ) -> io::Result<Self> {
        Self::with_cap(tcp, config, conns, MAX_HANDSHAKES)
    }

    /// As [`LanListener::new`], with at most `max_handshakes` handshakes
    /// at once (tests use a small cap).
    pub fn with_cap(
        tcp: TcpListener,
        config: Arc<ServerConfig>,
        conns: Arc<Connections>,
        max_handshakes: usize,
    ) -> io::Result<Self> {
        Self::with_tls(tcp, PhoneTls::new(config, max_handshakes), conns)
    }

    /// Serve `tls` (shared with the remote link) on `tcp`.
    pub fn with_tls(tcp: TcpListener, tls: PhoneTls, conns: Arc<Connections>) -> io::Result<Self> {
        let local = tcp.local_addr()?;
        let (tx, rx) = mpsc::channel(16);
        let task = tokio::spawn(async move {
            loop {
                let (stream, peer) = match tcp.accept().await {
                    Ok(x) => x,
                    Err(e) => {
                        tracing::debug!(error = %e, "accept failed on the local-network listener");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                // Over the cap: closed at once, before any task or buffer.
                let Some(handshake) = tls.accept(stream) else {
                    tracing::debug!(%peer, "too many TLS handshakes at once; connection dropped");
                    continue;
                };
                let tx = tx.clone();
                let conns = conns.clone();
                tokio::spawn(async move {
                    match handshake.await {
                        Ok(tls) => {
                            let registration = conns.open(peer);
                            let _ = tx.send((Closable::new(tls, registration), peer)).await;
                        }
                        Err(e) => tracing::debug!(%peer, error = %e, "TLS handshake failed"),
                    }
                });
            }
        });
        Ok(LanListener { rx, local, task })
    }
}

impl axum::serve::Listener for LanListener {
    type Io = LanStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(conn) => conn,
            // The accept task ended (it never does on its own): accept nothing more.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.local)
    }
}
