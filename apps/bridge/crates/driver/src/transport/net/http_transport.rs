//! [`HttpTransport`]: plain HTTP/1.1 to one printer.
//!
//! One TCP connection per request (`Connection: close`): printer APIs are
//! light, and a fresh connection re-checks the address every time. hyper's
//! low-level client connection is used, so nothing here can follow a
//! redirect: a `3xx` is returned as it came.

use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use futures::StreamExt;
use futures::stream;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty, Full, Limited, StreamBody};
use hyper::body::Frame;
use hyper_util::rt::TokioIo;
use tokio::io::AsyncReadExt;

use super::{Endpoint, NetConfig, SecretHeaders, connect_checked};
use crate::clock::{ClockExt, SharedClock};
use crate::error::TransportError;
use crate::transport::{Body, Method, Request, RequestTransport, Response};

type HttpBody = BoxBody<Bytes, io::Error>;

const UPLOAD_CHUNK: usize = 64 * 1024;

/// A [`RequestTransport`] over plain HTTP to one printer.
#[derive(Clone)]
pub struct HttpTransport {
    endpoint: Endpoint,
    clock: SharedClock,
    config: NetConfig,
    secret_headers: SecretHeaders,
}

impl fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpTransport")
            .field("endpoint", &self.endpoint)
            .field("secret_headers", &self.secret_headers)
            .finish_non_exhaustive()
    }
}

impl HttpTransport {
    pub fn new(endpoint: Endpoint, clock: SharedClock) -> Self {
        HttpTransport {
            endpoint,
            clock,
            config: NetConfig::default(),
            secret_headers: SecretHeaders::default(),
        }
    }

    pub fn with_config(mut self, config: NetConfig) -> Self {
        self.config = config;
        self
    }

    /// A header sent on every request whose value is a secret (an API key).
    /// It never appears in `Debug` output or logs.
    pub fn with_secret_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.secret_headers.push(name.into(), value.into());
        self
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    async fn exchange(
        &self,
        request: Request,
        upload_len: Option<u64>,
    ) -> Result<Response, TransportError> {
        let stream = connect_checked(&self.endpoint, &self.clock, &self.config).await?;
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake::<_, HttpBody>(TokioIo::new(stream))
                .await
                .map_err(|e| TransportError::Unavailable(format!("HTTP handshake failed: {e}")))?;
        // The connection task ends when the exchange does (Connection: close).
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let req = self.build(request, upload_len).await?;
        let resp = sender
            .send_request(req)
            .await
            .map_err(|e| TransportError::Unavailable(format!("HTTP request failed: {e}")))?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_owned(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();
        let body = Limited::new(resp.into_body(), self.config.max_response_bytes)
            .collect()
            .await
            .map_err(|e| TransportError::Protocol(format!("reading the response failed: {e}")))?
            .to_bytes()
            .to_vec();
        Ok(Response {
            status,
            headers,
            body,
        })
    }

    async fn build(
        &self,
        request: Request,
        upload_len: Option<u64>,
    ) -> Result<hyper::Request<HttpBody>, TransportError> {
        check_path(&request.path)?;
        let method = match request.method {
            Method::Get => hyper::Method::GET,
            Method::Post => hyper::Method::POST,
            Method::Put => hyper::Method::PUT,
            Method::Delete => hyper::Method::DELETE,
        };
        let mut builder = hyper::Request::builder()
            .method(method)
            .uri(request.path.as_str())
            .header(hyper::header::HOST, self.endpoint.authority())
            .header(hyper::header::CONNECTION, "close")
            .header(hyper::header::USER_AGENT, "refab-bridge")
            .header(hyper::header::ACCEPT, "application/json");
        let mut headers = Vec::new();
        for (name, value) in self.secret_headers.iter() {
            headers.push((name, value, true));
        }
        for (name, value) in &request.headers {
            headers.push((name.as_str(), value.as_str(), true));
        }
        for (name, value, sensitive) in headers {
            let name = hyper::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| TransportError::Protocol(format!("bad header name {name:?}")))?;
            let mut value = hyper::header::HeaderValue::from_str(value).map_err(|_| {
                // The value may be a secret: never echo it.
                TransportError::Protocol(format!("bad value for header {name}"))
            })?;
            value.set_sensitive(sensitive);
            builder = builder.header(name, value);
        }

        let body: HttpBody = match request.body {
            Body::Empty => Empty::new().map_err(|never| match never {}).boxed(),
            Body::Bytes(b) => {
                builder = builder.header(hyper::header::CONTENT_LENGTH, b.len());
                Full::new(Bytes::from(b))
                    .map_err(|never| match never {})
                    .boxed()
            }
            Body::FileUpload { file_name, path } => {
                let file = tokio::fs::File::open(&path).await.map_err(|e| {
                    TransportError::Io(io::Error::new(
                        e.kind(),
                        format!("cannot open {}: {e}", path.display()),
                    ))
                })?;
                let file_len = match upload_len {
                    Some(n) => n,
                    None => file.metadata().await?.len(),
                };
                let form = Multipart::new(&file_name);
                builder = builder
                    .header(hyper::header::CONTENT_TYPE, form.content_type())
                    .header(hyper::header::CONTENT_LENGTH, form.content_length(file_len));
                form.body(file, file_len)
            }
        };
        builder
            .body(body)
            .map_err(|e| TransportError::Protocol(format!("cannot build the request: {e}")))
    }
}

/// A request path: origin form only (no scheme, no authority), so a request
/// can never be pointed at another host.
fn check_path(path: &str) -> Result<(), TransportError> {
    let ok = path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('#')
        && path.bytes().all(|b| b.is_ascii_graphic());
    if ok {
        Ok(())
    } else {
        Err(TransportError::Protocol(format!(
            "not a request path: {path:?}"
        )))
    }
}

#[async_trait]
impl RequestTransport for HttpTransport {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        let upload_len = match &request.body {
            Body::FileUpload { path, .. } => Some(tokio::fs::metadata(path).await?.len()),
            _ => None,
        };
        let timeout = self.config.timeout_for_upload(upload_len.unwrap_or(0));
        let endpoint = self.endpoint.clone();
        self.clock
            .timeout(timeout, self.exchange(request, upload_len))
            .await
            .map_err(|_| TransportError::Unavailable(format!("request to {endpoint} timed out")))?
    }
}

// ---------------------------------------------------------------------------
// multipart/form-data with one file part
// ---------------------------------------------------------------------------

struct Multipart {
    boundary: String,
    head: Bytes,
    tail: Bytes,
}

impl Multipart {
    fn new(file_name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
        h.write_u32(std::process::id());
        let boundary = format!("----refab-{:016x}", h.finish());
        // A quote or line break in the name would break the part header.
        let safe: String = file_name
            .chars()
            .map(|c| {
                if c == '"' || c == '\\' || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        let tail = format!("\r\n--{boundary}--\r\n");
        Multipart {
            boundary,
            head: Bytes::from(head),
            tail: Bytes::from(tail),
        }
    }

    fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary)
    }

    fn content_length(&self, file_len: u64) -> u64 {
        self.head.len() as u64 + file_len + self.tail.len() as u64
    }

    fn body(self, file: tokio::fs::File, file_len: u64) -> HttpBody {
        let chunks = stream::unfold(Some((file, file_len)), |st| async move {
            let (mut file, left) = st?;
            if left == 0 {
                return None;
            }
            let want = UPLOAD_CHUNK.min(usize::try_from(left).unwrap_or(UPLOAD_CHUNK));
            let mut buf = vec![0u8; want];
            match file.read(&mut buf).await {
                Ok(0) => Some((
                    Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the file got shorter during the upload",
                    )),
                    None,
                )),
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok(Bytes::from(buf)), Some((file, left - n as u64))))
                }
                Err(e) => Some((Err(e), None)),
            }
        });
        let all = stream::once(async move { Ok(self.head) })
            .chain(chunks)
            .chain(stream::once(async move { Ok(self.tail) }))
            .map(|r: io::Result<Bytes>| r.map(Frame::data));
        BodyExt::boxed(StreamBody::new(all))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TokioClock;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    /// What a raw test server received: the head (request line + headers)
    /// and the body.
    #[derive(Debug)]
    struct Received {
        head: String,
        body: Vec<u8>,
    }

    /// A one-shot-per-connection raw HTTP server that answers every request
    /// with `reply` and reports what it received.
    async fn raw_server(reply: &'static str) -> (u16, mpsc::UnboundedReceiver<Received>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else {
                    return;
                };
                let tx = tx.clone();
                tokio::spawn(async move {
                    let (r, mut w) = sock.into_split();
                    let mut r = BufReader::new(r);
                    let mut head = String::new();
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        head.push_str(&line);
                        if line == "\r\n" {
                            break;
                        }
                    }
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    let mut body = vec![0; len];
                    r.read_exact(&mut body).await.unwrap();
                    let _ = tx.send(Received { head, body });
                    w.write_all(reply.as_bytes()).await.unwrap();
                    let _ = w.shutdown().await;
                });
            }
        });
        (port, rx)
    }

    fn transport(port: u16) -> HttpTransport {
        HttpTransport::new(
            Endpoint::new("127.0.0.1", port).unwrap(),
            TokioClock::shared(),
        )
        .with_config(NetConfig::loopback_for_tests())
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}";

    #[tokio::test]
    async fn sends_secret_and_request_headers_and_reads_the_response() {
        let (port, mut rx) = raw_server(OK).await;
        let t = transport(port).with_secret_header("X-Api-Key", "k3y-v4lue");
        let resp = t
            .send(
                Request::post("/printer/print/start?filename=a.gcode")
                    .body(Body::Bytes(b"{}".to_vec())),
            )
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"{\"result\":\"ok\"}");
        let got = rx.recv().await.unwrap();
        assert!(
            got.head
                .starts_with("POST /printer/print/start?filename=a.gcode HTTP/1.1\r\n")
        );
        assert!(
            got.head
                .to_ascii_lowercase()
                .contains("x-api-key: k3y-v4lue")
        );
        assert!(
            got.head
                .to_ascii_lowercase()
                .contains(&format!("host: 127.0.0.1:{port}"))
        );
        assert_eq!(got.body, b"{}");
        assert!(!format!("{t:?}").contains("k3y-v4lue"));
    }

    #[tokio::test]
    async fn never_follows_a_redirect() {
        // The redirect target records any request it gets.
        let (target_port, mut target_rx) = raw_server(OK).await;
        let redirect: &'static str = Box::leak(
            format!(
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .into_boxed_str(),
        );
        let (port, mut rx) = raw_server(redirect).await;
        let t = transport(port).with_secret_header("X-Api-Key", "k3y");
        let resp = t.send(Request::get("/server/info")).await.unwrap();
        assert_eq!(resp.status, 302);
        assert!(!resp.is_success());
        rx.recv().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(target_rx.try_recv().is_err(), "the redirect was followed");
    }

    #[tokio::test]
    async fn uploads_a_file_as_multipart() {
        let (port, mut rx) = raw_server(OK).await;
        let dir = std::env::temp_dir().join(format!("refab-http-upload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cube.gcode");
        let content: Vec<u8> = (0..200_000).map(|i| b"G1 X1\n"[i % 6]).collect();
        std::fs::write(&path, &content).unwrap();
        let resp = transport(port)
            .send(
                Request::post("/server/files/upload").body(Body::FileUpload {
                    file_name: "cube \"1\".gcode".into(),
                    path: path.clone(),
                }),
            )
            .await
            .unwrap();
        assert!(resp.is_success());
        let got = rx.recv().await.unwrap();
        let ct = got
            .head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("content-type:"))
            .unwrap();
        let boundary = ct.split("boundary=").nth(1).unwrap().trim();
        let body = got.body;
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cube _1_.gcode\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        let tail = format!("\r\n--{boundary}--\r\n");
        assert!(body.starts_with(head.as_bytes()));
        assert!(body.ends_with(tail.as_bytes()));
        assert_eq!(&body[head.len()..body.len() - tail.len()], &content[..]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn refuses_a_public_address_and_odd_paths() {
        let t = HttpTransport::new(Endpoint::new("8.8.8.8", 80).unwrap(), TokioClock::shared());
        assert!(matches!(
            t.send(Request::get("/server/info")).await,
            Err(TransportError::Unavailable(m)) if m.contains("public")
        ));
        let (port, _rx) = raw_server(OK).await;
        for bad in ["http://evil/x", "//evil/x", "x", "/a b", "/a#b"] {
            assert!(matches!(
                transport(port).send(Request::get(bad)).await,
                Err(TransportError::Protocol(_))
            ));
        }
    }

    #[tokio::test]
    async fn bad_header_value_error_does_not_echo_it() {
        let (port, _rx) = raw_server(OK).await;
        let err = transport(port)
            .with_secret_header("X-Api-Key", "line\nbreak-secret")
            .send(Request::get("/server/info"))
            .await
            .unwrap_err();
        assert!(!err.to_string().contains("break-secret"));
    }

    #[tokio::test]
    async fn times_out_on_the_clock() {
        // Accepts and never answers.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = listener.accept().await {
                held.push(s);
            }
        });
        let err = transport(port)
            .with_config(NetConfig {
                request_timeout: Duration::from_millis(200),
                ..NetConfig::loopback_for_tests()
            })
            .send(Request::get("/server/info"))
            .await
            .unwrap_err();
        assert!(matches!(err, TransportError::Unavailable(m) if m.contains("timed out")));
    }

    #[tokio::test]
    async fn refuses_a_response_over_the_limit() {
        let big: &'static str = Box::leak(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: 2048\r\nConnection: close\r\n\r\n{}",
                "x".repeat(2048)
            )
            .into_boxed_str(),
        );
        let (port, _rx) = raw_server(big).await;
        let t = transport(port).with_config(NetConfig {
            max_response_bytes: 1024,
            ..NetConfig::loopback_for_tests()
        });
        assert!(matches!(
            t.send(Request::get("/server/info")).await,
            Err(TransportError::Protocol(_))
        ));
    }
}
