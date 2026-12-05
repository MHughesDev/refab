//! Test support: a minimal HTTP/1.1 and WebSocket server on 127.0.0.1 that
//! puts the in-memory fake OctoPrint (or any handler) behind real sockets,
//! so the production transports can be tested end to end.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::future::BoxFuture;
use futures::{SinkExt, StreamExt};
use refab_driver::transport::memory::{MemoryMessageTransport, MemoryRequestTransport};
use refab_driver::transport::{Body, Method, Request, Response};
use refab_driver::{Message, MessageTransport, RequestTransport};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message as WsMessage;

pub type Handler = Arc<dyn Fn(Request) -> BoxFuture<'static, Response> + Send + Sync>;

/// A server on 127.0.0.1 and how many connections it accepted.
pub struct RealServer {
    pub addr: SocketAddr,
    pub accepted: Arc<AtomicUsize>,
}

impl RealServer {
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

/// Serves `handler` for HTTP and, if given, the push socket (each upgrade
/// opens a connection to the fake's message transport).
pub async fn serve(handler: Handler, push: Option<MemoryMessageTransport>) -> RealServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = accepted.clone();
    let push = Arc::new(Mutex::new(push));
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            count.fetch_add(1, Ordering::SeqCst);
            let handler = handler.clone();
            let push = push.clone();
            tokio::spawn(async move {
                let _ = serve_conn(stream, handler, push).await;
            });
        }
    });
    RealServer { addr, accepted }
}

/// The fake OctoPrint's REST transport as a handler.
pub fn fake_handler(http: MemoryRequestTransport) -> Handler {
    Arc::new(move |req| {
        let http = http.clone();
        Box::pin(async move {
            match http.send(req).await {
                Ok(r) => r,
                Err(_) => Response::new(503, b"unavailable".to_vec()),
            }
        })
    })
}

async fn peek_head(stream: &TcpStream) -> std::io::Result<String> {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = stream.peek(&mut buf).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if let Some(end) = find(&buf[..n], b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&buf[..end + 4]).into_owned());
        }
        tokio::task::yield_now().await;
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

async fn serve_conn(
    mut stream: TcpStream,
    handler: Handler,
    push: Arc<Mutex<Option<MemoryMessageTransport>>>,
) -> std::io::Result<()> {
    let head = peek_head(&stream).await?;
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split(' ');
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };

    if header("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
        && path.ends_with("/sockjs/websocket")
    {
        let mut guard = push.lock().await;
        let Some(transport) = guard.as_mut() else {
            return Ok(());
        };
        let Ok(mut conn) = transport.open().await else {
            return Ok(());
        };
        drop(guard);
        let ws = tokio_tungstenite::accept_async(stream)
            .await
            .map_err(std::io::Error::other)?;
        let (mut sink, mut source) = ws.split();
        loop {
            tokio::select! {
                m = conn.incoming.recv() => match m {
                    Some(Message::Text(t)) => { if sink.send(WsMessage::text(t)).await.is_err() { break; } }
                    Some(Message::Binary(b)) => { if sink.send(WsMessage::binary(b)).await.is_err() { break; } }
                    None => break,
                },
                m = source.next() => match m {
                    Some(Ok(WsMessage::Text(t))) => {
                        if conn.outgoing.send(Message::Text(t.as_str().to_owned())).await.is_err() { break; }
                    }
                    Some(Ok(WsMessage::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
            }
        }
        return Ok(());
    }

    // Plain HTTP: consume the head, read the body, answer, close.
    let mut skip = vec![0u8; head.len()];
    stream.read_exact(&mut skip).await?;
    let len: usize = header("Content-Length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await?;

    let method = match method {
        "GET" => Method::Get,
        "POST" => Method::Post,
        "PUT" => Method::Put,
        "DELETE" => Method::Delete,
        _ => Method::Get,
    };
    let body = match header("Content-Type") {
        Some(ct) if ct.starts_with("multipart/form-data") => multipart_to_file(&ct, &body)?,
        _ if body.is_empty() => Body::Empty,
        _ => Body::Bytes(body),
    };
    let request = Request {
        method,
        path,
        headers,
        body,
    };
    let resp = handler(request).await;
    let mut out = format!("HTTP/1.1 {} X\r\n", resp.status);
    for (k, v) in &resp.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        resp.body.len()
    ));
    stream.write_all(out.as_bytes()).await?;
    stream.write_all(&resp.body).await?;
    stream.shutdown().await?;
    Ok(())
}

/// The one file part of a multipart body, written to a temp file.
fn multipart_to_file(content_type: &str, body: &[u8]) -> std::io::Result<Body> {
    let boundary = content_type
        .split("boundary=")
        .nth(1)
        .unwrap_or("")
        .trim_matches('"');
    let text = body;
    let head_end = find(text, b"\r\n\r\n").ok_or(std::io::ErrorKind::InvalidData)? + 4;
    let head = String::from_utf8_lossy(&text[..head_end]);
    let file_name = head
        .split("filename=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap_or("upload.gcode")
        .to_owned();
    let closing = format!("\r\n--{boundary}--");
    let end = find(&text[head_end..], closing.as_bytes()).ok_or(std::io::ErrorKind::InvalidData)?;
    static N: AtomicUsize = AtomicUsize::new(0);
    let path: PathBuf = std::env::temp_dir().join(format!(
        "refab-octoprint-test-{}-{}.gcode",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::write(&path, &text[head_end..head_end + end])?;
    Ok(Body::FileUpload { file_name, path })
}

/// A G-code file in the temp directory.
pub fn gcode_file(name: &str, moves: usize) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "refab-octoprint-{}-{name}.gcode",
        std::process::id()
    ));
    let mut text = String::from("; test job\nG90\nG92 E0\n");
    for i in 0..moves {
        text.push_str(&format!("G1 X{} Y10 F3000\n", 10 + i % 100));
    }
    std::fs::write(&path, text).unwrap();
    path
}
