//! The production [`RequestTransport`]: plain HTTP/1.1 to OctoPrint on a
//! loopback or private-network address (spec: printer-driver-interface ›
//! `octoprint` specifics › Address, No redirects).
//!
//! - Every name is resolved by [`CheckedResolver`], which refuses it whole
//!   if any address is outside the allowed ranges, so the connection goes
//!   to an address that was checked.
//! - No redirects: a `3xx` is an error, never followed, so the API key in
//!   `X-Api-Key` only ever goes to the checked address.
//! - No proxy (environment proxies are ignored), no cookies, no retries.
//! - A file upload is sent as `multipart/form-data` with one part, `file`.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use refab_driver::transport::{Body, Method, Request, Response};
use refab_driver::{RequestTransport, TransportError, async_trait};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::address::{BaseUrl, resolve_checked};

/// How long a TCP connection may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolves names for reqwest, refusing any that is not entirely local or
/// that is one of Refab's own listeners (`refused`, on the base URL's port).
#[derive(Clone, Debug, Default)]
pub struct CheckedResolver {
    port: u16,
    refused: Arc<Vec<SocketAddr>>,
}

impl Resolve for CheckedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let port = self.port;
        let refused = self.refused.clone();
        Box::pin(async move {
            let addrs = resolve_checked(&host, port, &refused)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// HTTP to one OctoPrint.
#[derive(Clone)]
pub struct HttpTransport {
    base: BaseUrl,
    client: reqwest::Client,
}

impl fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpTransport")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl HttpTransport {
    pub fn new(base: BaseUrl) -> Result<Self, TransportError> {
        Self::with_refused(base, Vec::new())
    }

    /// [`Self::new`], refusing Refab's own listeners in `refused` (the
    /// bridge core passes the server's local-network listener; ADR-0045).
    pub fn with_refused(base: BaseUrl, refused: Vec<SocketAddr>) -> Result<Self, TransportError> {
        base.check_not_refused(&refused)
            .map_err(|e| TransportError::Unavailable(e.to_string()))?;
        let resolver = CheckedResolver {
            port: base.port(),
            refused: Arc::new(refused),
        };
        // TLS is never used (only `http` is accepted), but reqwest needs a
        // crypto provider once any crate turns its rustls on: `ring`, and an
        // empty trust store, so no certificate would ever be accepted.
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| TransportError::Protocol(format!("TLS set-up: {e}")))?
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .referer(false)
            .http1_only()
            .connect_timeout(CONNECT_TIMEOUT)
            .dns_resolver(Arc::new(resolver))
            .build()
            .map_err(|e| TransportError::Protocol(format!("HTTP client: {e}")))?;
        Ok(HttpTransport { base, client })
    }

    pub fn base(&self) -> &BaseUrl {
        &self.base
    }
}

/// A multipart body with one file part named `file`, and its content type.
pub fn multipart(file_name: &str, content: &[u8]) -> (String, Vec<u8>) {
    let mut n = 0u32;
    let boundary = loop {
        let b = format!("refab-octoprint-boundary-{n:08x}");
        if !contains(content, b.as_bytes()) {
            break b;
        }
        n += 1;
    };
    let safe_name: String = file_name
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' => '_',
            c => c,
        })
        .collect();
    let mut body = Vec::with_capacity(content.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{safe_name}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn map_error(e: reqwest::Error) -> TransportError {
    if e.is_connect() || e.is_timeout() {
        TransportError::Unavailable(error_chain(&e))
    } else {
        TransportError::Protocol(error_chain(&e))
    }
}

/// The error and its sources, one line (reqwest's own message hides the
/// resolver's reason).
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s
}

#[async_trait]
impl RequestTransport for HttpTransport {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        let url = self.base.join(&request.path);
        let method = match request.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Delete => reqwest::Method::DELETE,
        };
        let mut builder = self.client.request(method, &url);
        for (k, v) in &request.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        builder = match &request.body {
            Body::Empty => builder,
            Body::Bytes(b) => builder.body(b.clone()),
            Body::FileUpload { file_name, path } => {
                let content = tokio::fs::read(path).await?;
                let (content_type, body) = multipart(file_name, &content);
                builder.header("Content-Type", content_type).body(body)
            }
        };
        let resp = builder.send().await.map_err(map_error)?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(TransportError::Protocol(format!(
                "redirect: OctoPrint answered with a redirect ({status}), which is never followed"
            )));
        }
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect();
        let body = resp.bytes().await.map_err(map_error)?.to_vec();
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_body_has_one_file_part() {
        let (ct, body) = multipart("refab-a.gcode", b"G28\nG1 X1\n");
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let text = String::from_utf8(body).unwrap();
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains("name=\"file\"; filename=\"refab-a.gcode\""));
        assert!(text.contains("\r\n\r\nG28\nG1 X1\n\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
        assert!(!text.contains("name=\"select\"") && !text.contains("name=\"print\""));
    }

    #[test]
    fn multipart_boundary_avoids_the_content() {
        let content = b"refab-octoprint-boundary-00000000";
        let (ct, _) = multipart("x\".gcode", content);
        assert!(ct.ends_with("00000001"));
    }
}
