//! What both adapters share on the wire (app-socket.md, "Model providers",
//! "Limits"): TLS with rustls, `ring` and the operating system's trust
//! store; 15 s to connect, 300 s for a request (120 s for Check
//! connection); no redirects, no proxy, no cookies; a body over 4 MiB is not
//! read; an error body is read up to 64 KiB and only its error type or code
//! is kept.

use std::error::Error as _;
use std::sync::Arc;
use std::time::Duration;

use rustls_platform_verifier::BuilderVerifierExt;

use super::model::Unreach;

/// Time to connect.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Time for a model request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
/// Time for Check connection's request (a local server may first load the
/// model).
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
/// The largest response body read.
pub const MAX_BODY: usize = 4 * 1024 * 1024;
/// The most of an error body read (only its type or code is kept).
pub const MAX_ERROR_BODY: usize = 64 * 1024;

/// The TLS settings: rustls, `ring`, the OS trust store. No option skips
/// the certificate check.
pub fn tls_config() -> Result<rustls::ClientConfig, rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth())
}

/// A client builder with the settings every model request uses: TLS as
/// above, the timeouts, no redirects, no proxy, no retries.
pub fn builder(tls: rustls::ClientConfig, timeout: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
}

/// What a failed send was, from the error alone (never its text).
pub fn classify(e: &reqwest::Error) -> Unreach {
    if e.is_timeout() {
        return Unreach::Timeout;
    }
    if e.is_redirect() {
        return Unreach::Redirect;
    }
    let mut source = e.source();
    while let Some(s) = source {
        if s.downcast_ref::<rustls::Error>().is_some() {
            return Unreach::Tls;
        }
        if let Some(io) = s.downcast_ref::<std::io::Error>()
            && io
                .get_ref()
                .is_some_and(|inner| inner.downcast_ref::<rustls::Error>().is_some())
        {
            return Unreach::Tls;
        }
        source = s.source();
    }
    Unreach::Connect
}

/// Read a body up to `max` bytes: `Err(BadResponse)` when it is longer (it
/// is not read further), `Err` of the failure when reading fails.
pub async fn read_body(res: &mut reqwest::Response, max: usize) -> Result<Vec<u8>, Unreach> {
    if res.content_length().is_some_and(|n| n > max as u64) {
        return Err(Unreach::BadResponse);
    }
    let mut out = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| classify(&e))? {
        if out.len() + chunk.len() > max {
            return Err(Unreach::BadResponse);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Read at most `max` bytes of an error body, dropping the rest; nothing on
/// a failure.
pub async fn read_error_body(res: &mut reqwest::Response, max: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = res.chunk().await {
        let room = max.saturating_sub(out.len());
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if out.len() >= max {
            break;
        }
    }
    out
}

/// The `User-Agent` of model requests.
pub fn user_agent() -> String {
    format!("Refab/{}", env!("CARGO_PKG_VERSION"))
}

/// A resolver that never resolves: the OpenAI-compatible client is given
/// the checked addresses of its one host, and must look up nothing else.
pub struct NoLookups;

impl reqwest::dns::Resolve for NoLookups {
    fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async {
            Err::<reqwest::dns::Addrs, _>(
                "no lookups: the address was checked and given to the client".into(),
            )
        })
    }
}
