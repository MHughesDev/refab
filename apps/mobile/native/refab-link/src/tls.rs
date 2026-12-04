//! QUIC's TLS (remote-link.md, "QUIC"): TLS 1.3 only, rustls with `ring`,
//! raw Ed25519 public keys (RFC 7250) on both sides, ALPN `refab-link/1`.
//! No certificates, no names: the phone accepts only the PC link key it got
//! at pairing, the PC only the link keys of its paired phones.
//!
//! [`server_config`] is the PC's half, used here by the tests' fake PC; it
//! is written to the same rules so the server (R-01) can do the same.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls13_signature_with_raw_key,
};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer,
    UnixTime,
};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::{DigitallySignedStruct, DistinguishedName, Error, PeerMisbehaved, SignatureScheme};

use crate::keys::{LinkKey, spki};

/// The name the phone gives the PC in its ClientHello. Nothing checks it:
/// the PC is known by its key only.
pub const SERVER_NAME: &str = "refab-link";

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn certified(key: &LinkKey, provider: &CryptoProvider) -> Result<Arc<CertifiedKey>, Error> {
    let pkcs8 = key.pkcs8();
    let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.as_slice()));
    let signer = provider.key_provider.load_private_key(der.clone_key())?;
    let public = vec![CertificateDer::from(spki(&key.public()))];
    Ok(Arc::new(CertifiedKey::new(public, signer)))
}

/// Accepts one of a fixed set of raw Ed25519 public keys and nothing else.
#[derive(Debug)]
struct PinnedKeys {
    accepted: Vec<Vec<u8>>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl PinnedKeys {
    fn new(keys: &[[u8; 32]], provider: &CryptoProvider) -> Self {
        PinnedKeys {
            accepted: keys.iter().map(spki).collect(),
            algorithms: provider.signature_verification_algorithms,
        }
    }

    fn check(
        &self,
        presented: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
    ) -> Result<(), Error> {
        // Public keys, not secrets: a plain comparison.
        let known = self
            .accepted
            .iter()
            .any(|k| k.as_slice() == presented.as_ref());
        if intermediates.is_empty() && known {
            Ok(())
        } else {
            Err(Error::General("not a paired link key".into()))
        }
    }

    fn verify13(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        if dss.scheme != SignatureScheme::ED25519 {
            return Err(PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into());
        }
        verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(cert.as_ref()),
            dss,
            &self.algorithms,
        )
    }
}

impl ServerCertVerifier for PinnedKeys {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.check(end_entity, intermediates)
            .map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.2 is never used".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verify13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for PinnedKeys {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.check(end_entity, intermediates)
            .map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.2 is never used".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verify13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// The phone's TLS: TLS 1.3 only, its own link key as a raw public key,
/// and only `pc_link_key` accepted.
pub fn client_config(
    phone: &LinkKey,
    pc_link_key: &[u8; 32],
) -> Result<rustls::ClientConfig, Error> {
    let provider = provider();
    let own = certified(phone, &provider)?;
    let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedKeys::new(&[*pc_link_key], &provider)))
        .with_client_cert_resolver(Arc::new(
            rustls::client::AlwaysResolvesClientRawPublicKeys::new(own),
        ));
    config.alpn_protocols = vec![refab_remote_link::ALPN.to_vec()];
    config.enable_sni = false;
    Ok(config)
}

/// The PC's TLS: TLS 1.3 only, its link key as a raw public key, a client
/// key required and accepted only from `phones`.
pub fn server_config(pc: &LinkKey, phones: &[[u8; 32]]) -> Result<rustls::ServerConfig, Error> {
    let provider = provider();
    let own = certified(pc, &provider)?;
    let mut config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(PinnedKeys::new(phones, &provider)))
        .with_cert_resolver(Arc::new(
            rustls::server::AlwaysResolvesServerRawPublicKeys::new(own),
        ));
    config.alpn_protocols = vec![refab_remote_link::ALPN.to_vec()];
    Ok(config)
}
