//! OIDC access-token verification: discovery, JWKS and the credential rule.
//!
//! The API trusts one issuer (`OIDC_ISSUER_URL`) and one audience
//! (`OIDC_AUDIENCE`). Signing keys come from the issuer's discovery document
//! and JWKS, cached and refreshed when a token names an unknown key. Only
//! asymmetric keys are accepted (RS256, ES256, EdDSA); the token's `alg` must
//! equal its key's. Tokens are never logged.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use jsonwebtoken::jwk::{AlgorithmParameters, EllipticCurve, Jwk, JwkSet, KeyAlgorithm};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, errors::ErrorKind};
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};

use super::TokenVerifier;
use super::credential::{AuthError, Claims, Credential, classify};

/// A key to verify with and the one algorithm it is for.
#[derive(Clone)]
pub struct VerifyKey {
    key: DecodingKey,
    alg: Algorithm,
}

impl VerifyKey {
    /// From a JWK. Only RSA (RS256), P-256 (ES256) and Ed25519 (EdDSA) public
    /// keys; a JWK stating another `alg` is refused.
    pub fn from_jwk(jwk: &Jwk) -> Option<Self> {
        let alg = match (&jwk.algorithm, jwk.common.key_algorithm) {
            (AlgorithmParameters::RSA(_), None | Some(KeyAlgorithm::RS256)) => Algorithm::RS256,
            (AlgorithmParameters::EllipticCurve(p), None | Some(KeyAlgorithm::ES256))
                if p.curve == EllipticCurve::P256 =>
            {
                Algorithm::ES256
            }
            (AlgorithmParameters::OctetKeyPair(p), None | Some(KeyAlgorithm::EdDSA))
                if p.curve == EllipticCurve::Ed25519 =>
            {
                Algorithm::EdDSA
            }
            _ => return None,
        };
        let key = DecodingKey::from_jwk(jwk).ok()?;
        Some(VerifyKey { key, alg })
    }
}

/// Where verification keys come from.
#[async_trait]
pub trait KeySource: Send + Sync + 'static {
    /// The key with this `kid` (or the only key, when the token names none).
    async fn key(&self, kid: Option<&str>) -> Result<VerifyKey, AuthError>;
}

/// Keys indexed by `kid`.
#[derive(Clone, Default)]
struct KeyMap {
    by_kid: HashMap<String, VerifyKey>,
    unnamed: Vec<VerifyKey>,
}

impl KeyMap {
    fn from_set(set: &JwkSet) -> Self {
        let mut map = KeyMap::default();
        for jwk in &set.keys {
            if let Some(k) = VerifyKey::from_jwk(jwk) {
                match &jwk.common.key_id {
                    Some(kid) => {
                        map.by_kid.insert(kid.clone(), k);
                    }
                    None => map.unnamed.push(k),
                }
            }
        }
        map
    }

    fn get(&self, kid: Option<&str>) -> Option<VerifyKey> {
        match kid {
            Some(kid) => self.by_kid.get(kid).cloned(),
            None if self.by_kid.len() + self.unnamed.len() == 1 => self
                .by_kid
                .values()
                .next()
                .or(self.unnamed.first())
                .cloned(),
            None => None,
        }
    }
}

/// A fixed key set (tests, or a pinned JWKS).
pub struct StaticKeys(KeyMap);

impl StaticKeys {
    /// From a JWKS document.
    pub fn new(set: &JwkSet) -> Self {
        StaticKeys(KeyMap::from_set(set))
    }
}

#[async_trait]
impl KeySource for StaticKeys {
    async fn key(&self, kid: Option<&str>) -> Result<VerifyKey, AuthError> {
        self.0
            .get(kid)
            .ok_or(AuthError::Invalid("unknown signing key"))
    }
}

/// Keys from the issuer's discovery document and JWKS, cached for an hour
/// and refreshed (at most every 30 s) when a token names an unknown key.
pub struct OidcKeys {
    issuer: String,
    http: reqwest::Client,
    cache: RwLock<Option<(KeyMap, Instant)>>,
    last_fetch: Mutex<Option<Instant>>,
}

const CACHE_FOR: Duration = Duration::from_secs(3600);
const REFRESH_AT_MOST_EVERY: Duration = Duration::from_secs(30);

/// Is this URL acceptable for the issuer or its JWKS? HTTPS, or plain HTTP to
/// this machine only (the development issuer).
pub fn acceptable_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let name = if host.starts_with('[') {
        host.split(']').next().map(|h| &h[1..]).unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
}

impl OidcKeys {
    /// Keys of `issuer`, fetched with `http`.
    pub fn new(issuer: &str, http: reqwest::Client) -> Result<Self, String> {
        if !acceptable_url(issuer) {
            return Err(format!(
                "OIDC issuer must use https (plain http only on localhost): {issuer}"
            ));
        }
        Ok(OidcKeys {
            issuer: issuer.trim_end_matches('/').to_owned(),
            http,
            cache: RwLock::new(None),
            last_fetch: Mutex::new(None),
        })
    }

    async fn fetch(&self) -> Result<KeyMap, AuthError> {
        let url = format!("{}/.well-known/openid-configuration", self.issuer);
        let discovery: Discovery = self
            .http
            .get(&url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| AuthError::Unavailable)?
            .json()
            .await
            .map_err(|_| AuthError::Unavailable)?;
        if discovery.issuer.trim_end_matches('/') != self.issuer
            || !acceptable_url(&discovery.jwks_uri)
        {
            tracing::error!("OIDC discovery document does not match the configured issuer");
            return Err(AuthError::Unavailable);
        }
        let set: JwkSet = self
            .http
            .get(&discovery.jwks_uri)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| AuthError::Unavailable)?
            .json()
            .await
            .map_err(|_| AuthError::Unavailable)?;
        Ok(KeyMap::from_set(&set))
    }

    async fn refresh(&self, force: bool) -> Result<(), AuthError> {
        let mut last = self.last_fetch.lock().await;
        if let Some(at) = *last
            && (at.elapsed() < REFRESH_AT_MOST_EVERY || (!force && at.elapsed() < CACHE_FOR))
        {
            return Ok(());
        }
        *last = Some(Instant::now());
        match self.fetch().await {
            Ok(map) => {
                *self.cache.write().await = Some((map, Instant::now()));
                Ok(())
            }
            Err(e) => {
                tracing::warn!("could not fetch the identity provider's signing keys");
                Err(e)
            }
        }
    }
}

#[async_trait]
impl KeySource for OidcKeys {
    async fn key(&self, kid: Option<&str>) -> Result<VerifyKey, AuthError> {
        {
            let cache = self.cache.read().await;
            if let Some((map, at)) = cache.as_ref()
                && at.elapsed() < CACHE_FOR
                && let Some(k) = map.get(kid)
            {
                return Ok(k);
            }
        }
        let fetched = self.refresh(true).await;
        let cache = self.cache.read().await;
        match cache.as_ref().and_then(|(map, _)| map.get(kid)) {
            Some(k) => Ok(k),
            None if fetched.is_err() && cache.is_none() => Err(AuthError::Unavailable),
            None => Err(AuthError::Invalid("unknown signing key")),
        }
    }
}

/// The OIDC implementation of [`TokenVerifier`]: tokens from one issuer
/// (`OIDC_ISSUER_URL`) for one audience (`OIDC_AUDIENCE`), checked against
/// keys from a [`KeySource`] (the issuer's JWKS, or a fixed set).
#[derive(Clone)]
pub struct OidcVerifier {
    issuer: String,
    audience: String,
    keys: Arc<dyn KeySource>,
}

impl OidcVerifier {
    /// A verifier for tokens from `issuer` meant for `audience`.
    pub fn new(issuer: &str, audience: &str, keys: Arc<dyn KeySource>) -> Self {
        OidcVerifier {
            issuer: issuer.trim_end_matches('/').to_owned(),
            audience: audience.to_owned(),
            keys,
        }
    }

    /// The issuer.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    async fn check(&self, token: &str) -> Result<Credential, AuthError> {
        let header = decode_header(token).map_err(|_| AuthError::Invalid("malformed"))?;
        let key = self.keys.key(header.kid.as_deref()).await?;
        if header.alg != key.alg {
            return Err(AuthError::Invalid("algorithm does not match the key"));
        }
        let mut v = Validation::new(key.alg);
        v.leeway = 30;
        v.validate_nbf = true;
        v.set_audience(&[&self.audience]);
        // Accept the issuer with or without a trailing slash.
        v.set_issuer(&[self.issuer.clone(), format!("{}/", self.issuer)]);
        v.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        let data = decode::<Claims>(token, &key.key, &v).map_err(|e| match e.kind() {
            ErrorKind::ExpiredSignature => AuthError::Expired,
            ErrorKind::InvalidIssuer => AuthError::Invalid("wrong issuer"),
            ErrorKind::InvalidAudience => AuthError::Invalid("wrong audience"),
            ErrorKind::ImmatureSignature => AuthError::Invalid("not valid yet"),
            ErrorKind::InvalidSignature => AuthError::Invalid("bad signature"),
            _ => AuthError::Invalid("malformed"),
        })?;
        let mut claims = data.claims;
        claims.iss = claims.iss.trim_end_matches('/').to_owned();
        if claims.sub.is_empty() {
            return Err(AuthError::Invalid("empty subject"));
        }
        classify(claims)
    }
}

#[async_trait]
impl TokenVerifier for OidcVerifier {
    async fn verify(&self, token: &str) -> Result<Credential, AuthError> {
        self.check(token).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issuer_urls() {
        assert!(acceptable_url("https://id.example.com"));
        assert!(acceptable_url("http://localhost:8090/refab-dev"));
        assert!(acceptable_url("http://127.0.0.1:1/x"));
        assert!(acceptable_url("http://[::1]:8090/x"));
        assert!(!acceptable_url("http://example.com/x"));
        assert!(!acceptable_url("http://localhost.example.com/x"));
        assert!(!acceptable_url("http://localhost@evil.example/x"));
        assert!(!acceptable_url("ftp://localhost/x"));
    }
}
