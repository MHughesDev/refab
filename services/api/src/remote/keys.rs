//! The link keys and QUIC's TLS: TLS 1.3 only, raw public keys (RFC 7250)
//! on both sides, Ed25519, ALPN `refab-link/1` (`remote-link.md`, "QUIC").
//!
//! rustls (0.23) does RFC 7250 itself: the PC presents its raw key
//! (`AlwaysResolvesServerRawPublicKeys`), asks for the phone's, and its
//! verifier accepts a client key only if it is the link key of a phone
//! with remote access now; the phone's verifier accepts only `pc_link_key`.
//! There are no certificates and no names.
//!
//! The PC's link key is made at the server's first start and kept with
//! DPAPI in the secret store (`remote-link-key`), like the TLS key.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use refab_protocol::Secret;
use refab_remote_link::ALPN;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer,
    UnixTime,
};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use zeroize::Zeroizing;

use crate::auth::{from_hex, hex};
use crate::secrets::{SecretName, SecretStore};

/// The secret holding the PC's link key.
pub const SECRET: &str = "remote-link-key";

/// How long a QUIC connection may be idle.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Bidirectional streams per connection.
pub const MAX_STREAMS: u32 = 16;

const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
const PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/// An Ed25519 link key pair. The seed is zeroized on drop and never shown.
pub struct LinkKey {
    seed: Zeroizing<[u8; 32]>,
    public: [u8; 32],
}

impl std::fmt::Debug for LinkKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkKey").finish_non_exhaustive()
    }
}

/// The SubjectPublicKeyInfo DER of an Ed25519 public key.
pub fn spki(public: &[u8; 32]) -> Vec<u8> {
    let mut out = SPKI_PREFIX.to_vec();
    out.extend_from_slice(public);
    out
}

/// The Ed25519 public key in a SubjectPublicKeyInfo DER, if it is exactly
/// one.
pub fn key_from_spki(der: &[u8]) -> Option<[u8; 32]> {
    der.strip_prefix(&SPKI_PREFIX[..])?.try_into().ok()
}

impl LinkKey {
    /// From a 32-byte seed.
    pub fn from_seed(seed: [u8; 32]) -> Self {
        let public = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
        LinkKey {
            seed: Zeroizing::new(seed),
            public,
        }
    }

    /// A new random key.
    pub fn generate() -> Self {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *seed).expect("the operating system's random source works");
        Self::from_seed(*seed)
    }

    /// The public key.
    pub fn public(&self) -> [u8; 32] {
        self.public
    }

    /// The key kept in `secrets`, or a new one made and kept there.
    pub async fn load_or_create(secrets: &dyn SecretStore) -> Result<Self, String> {
        let name = SecretName::new(SECRET).map_err(|e| e.to_string())?;
        if let Some(stored) = secrets.get(&name).await.map_err(|e| e.to_string())? {
            let seed = from_hex::<32>(stored.expose().trim())
                .ok_or("the stored remote link key is not readable")?;
            return Ok(Self::from_seed(seed));
        }
        let key = Self::generate();
        secrets
            .put(&name, &Secret::new(hex(&*key.seed)))
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!("made the PC's remote link key");
        Ok(key)
    }

    fn certified(&self, provider: &CryptoProvider) -> Result<Arc<CertifiedKey>, String> {
        let mut pkcs8 = Zeroizing::new(PKCS8_PREFIX.to_vec());
        pkcs8.extend_from_slice(&*self.seed);
        let key = provider
            .key_provider
            .load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                pkcs8.to_vec(),
            )))
            .map_err(|e| format!("the link key is not usable: {e}"))?;
        Ok(Arc::new(CertifiedKey::new(
            vec![CertificateDer::from(spki(&self.public))],
            key,
        )))
    }
}

/// The link keys of the phones with remote access now, by key.
#[derive(Clone, Default)]
pub struct PhoneKeys(Arc<RwLock<HashMap<[u8; 32], String>>>);

impl PhoneKeys {
    /// Replace them all.
    pub fn set(&self, keys: HashMap<[u8; 32], String>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = keys;
    }

    /// Forget one phone's key.
    pub fn remove_phone(&self, phone_id: &str) {
        self.0
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, p| p != phone_id);
    }

    /// The phone whose link key this is.
    pub fn phone(&self, key: &[u8; 32]) -> Option<String> {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn verify13(
    message: &[u8],
    cert: &CertificateDer<'_>,
    dss: &DigitallySignedStruct,
    algs: &WebPkiSupportedAlgorithms,
) -> Result<HandshakeSignatureValid, rustls::Error> {
    if dss.scheme != SignatureScheme::ED25519 {
        return Err(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into());
    }
    rustls::crypto::verify_tls13_signature_with_raw_key(
        message,
        &SubjectPublicKeyInfoDer::from(cert.as_ref()),
        dss,
        algs,
    )
}

fn no_tls12() -> rustls::Error {
    rustls::Error::General("the remote link uses TLS 1.3 only".into())
}

/// The PC's check of the phone: only a key of a phone with remote access.
#[derive(Debug)]
struct PhoneVerifier {
    keys: PhoneKeys,
    algs: WebPkiSupportedAlgorithms,
}

impl std::fmt::Debug for PhoneKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PhoneKeys(..)")
    }
}

impl ClientCertVerifier for PhoneVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        match key_from_spki(end_entity) {
            Some(k) if intermediates.is_empty() && self.keys.phone(&k).is_some() => {
                Ok(ClientCertVerified::assertion())
            }
            _ => Err(rustls::Error::General("not a key this PC knows".into())),
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify13(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// The phone's check of the PC: only `pc_link_key`.
#[derive(Debug)]
struct PcVerifier {
    pc_key: [u8; 32],
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PcVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if intermediates.is_empty() && key_from_spki(end_entity) == Some(self.pc_key) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("not the paired PC's key".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify13(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

fn transport(keep_alive: Option<Duration>) -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.max_idle_timeout(Some(
        IDLE_TIMEOUT
            .try_into()
            .expect("60 s is a valid idle timeout"),
    ));
    t.max_concurrent_bidi_streams(MAX_STREAMS.into());
    t.max_concurrent_uni_streams(0u32.into());
    t.keep_alive_interval(keep_alive);
    Arc::new(t)
}

/// The PC's rustls configuration (TLS 1.3 only, raw keys, ALPN).
pub fn server_tls(pc: &LinkKey, phones: PhoneKeys) -> Result<rustls::ServerConfig, String> {
    let provider = provider();
    let algs = provider.signature_verification_algorithms;
    let certified = pc.certified(&provider)?;
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_client_cert_verifier(Arc::new(PhoneVerifier { keys: phones, algs }))
        .with_cert_resolver(Arc::new(
            rustls::server::AlwaysResolvesServerRawPublicKeys::new(certified),
        ));
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(config)
}

/// The PC's QUIC server configuration: idle 60 s, 16 bidirectional
/// streams, no unidirectional ones, migration on.
pub fn server_config(pc: &LinkKey, phones: PhoneKeys) -> Result<quinn::ServerConfig, String> {
    let tls = server_tls(pc, phones)?;
    let quic = QuicServerConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(quic));
    config.transport_config(transport(None));
    config.migration(true);
    Ok(config)
}

/// A phone's QUIC client configuration (what R-02's library builds; used
/// by the tests here): its own key, accepting only `pc_key`, keep-alive
/// every 20 s.
pub fn client_config(phone: &LinkKey, pc_key: [u8; 32]) -> Result<quinn::ClientConfig, String> {
    let provider = provider();
    let algs = provider.signature_verification_algorithms;
    let certified = phone.certified(&provider)?;
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PcVerifier { pc_key, algs }))
        .with_client_cert_resolver(Arc::new(
            rustls::client::AlwaysResolvesClientRawPublicKeys::new(certified),
        ));
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let quic = QuicClientConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut config = quinn::ClientConfig::new(Arc::new(quic));
    config.transport_config(transport(Some(Duration::from_secs(20))));
    Ok(config)
}
