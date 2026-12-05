//! The stdio launcher, `refab-api mcp` (mcp-tools spec, "The stdio
//! launcher"): what an agent on the PC starts as a stdio MCP server, with
//! its grant token in `REFAB_AGENT_TOKEN`.
//!
//! It is only a client of the running server. Each newline-delimited
//! JSON-RPC message from standard input goes, unchanged, to the Streamable
//! HTTP endpoint on 127.0.0.1 with the token as the bearer, and each answer
//! goes to standard output, one per line. It never opens the data folder,
//! the database, the secret store or a listener, and it reads no setting but
//! the token and the loopback port. Proxy settings are ignored, so the token
//! never leaves the PC. The token is never logged.
//!
//! `refab-api mcp --local-grant` (ADR-0057, W-08) is the one exception to
//! "never opens the secret store": it reads the install's local grant token
//! from its one DPAPI file instead of `REFAB_AGENT_TOKEN`, creating nothing.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_protocol::Secret;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::{PATH, TOKEN_ENV};
use crate::app_config::DEFAULT_PORT;
use crate::auth::{self, Kind};
use crate::secrets::SecretStore;

/// What `refab-api mcp --local-grant` writes to standard error, and exits
/// with [`LOCAL_GRANT_OFF_EXIT`], when there is no local grant token to read
/// (ADR-0057, W-08).
pub const LOCAL_GRANT_OFF: &str = "Refab: Claude on this PC is turned off in the Refab app";
/// The exit status that goes with [`LOCAL_GRANT_OFF`].
pub const LOCAL_GRANT_OFF_EXIT: u8 = 2;

/// The JSON-RPC error for a refusal from the server.
pub const REFUSED: i64 = -32001;
/// The JSON-RPC error when the server is not running.
pub const NOT_RUNNING: i64 = -32002;
/// What a request gets when the server is not running.
pub const NOT_RUNNING_MESSAGE: &str =
    "Refab is not running on this PC. Start the Refab app, then try again.";

/// The longest message read from standard input.
const MAX_LINE: usize = 8 << 20;
/// How long to wait for the server to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one message may take (the longest tool waits 120 s).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

/// The launcher: where to send messages and the token to send them with.
pub struct Launcher {
    url: String,
    token: Secret,
    http: reqwest::Client,
    /// The protocol version `initialize` agreed, sent on later messages.
    version: Mutex<Option<String>>,
}

impl std::fmt::Debug for Launcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Launcher").field("url", &self.url).finish()
    }
}

/// The endpoint: 127.0.0.1 at `REFAB_LISTEN_ADDR`'s port (default 47100).
fn endpoint(lookup: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let port = match lookup("REFAB_LISTEN_ADDR").filter(|v| !v.trim().is_empty()) {
        Some(v) => v
            .trim()
            .parse::<SocketAddr>()
            .map_err(|_| format!("REFAB_LISTEN_ADDR is not an address:port: {v}"))?
            .port(),
        None => DEFAULT_PORT,
    };
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    Ok(format!("http://{addr}{PATH}"))
}

fn client() -> Result<reqwest::Client, String> {
    // Plain HTTP to 127.0.0.1 only; TLS is configured (with nothing to
    // trust) only because the client needs a backend.
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| e.to_string())?
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    reqwest::Client::builder()
        .no_proxy()
        .tls_backend_preconfigured(tls)
        .https_only(false)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| e.without_url().to_string())
}

impl Launcher {
    /// The launcher from settings read through `lookup`: the token from
    /// `REFAB_AGENT_TOKEN`, which must be shaped like a grant token, and the
    /// port from `REFAB_LISTEN_ADDR`. Nothing else is read.
    pub fn from_lookup(lookup: &dyn Fn(&str) -> Option<String>) -> Result<Launcher, String> {
        let token = lookup(TOKEN_ENV)
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                format!(
                    "{TOKEN_ENV} is not set: copy the agent's set-up from Phones & agents in the Refab app on this PC"
                )
            })?;
        if !auth::parse(&token).is_some_and(|p| p.kind == Kind::Agent) {
            return Err(format!(
                "{TOKEN_ENV} does not hold an agent grant token (rfa.…): make a new token in Phones & agents in the Refab app on this PC"
            ));
        }
        Ok(Launcher {
            url: endpoint(lookup)?,
            token: Secret::new(token),
            http: client()?,
            version: Mutex::new(None),
        })
    }

    /// The launcher for `--local-grant` (ADR-0057, W-08): the token is the
    /// install's local grant token, read from `store` (on Windows, the
    /// server's DPAPI store, as this Windows user), and the port from
    /// `REFAB_LISTEN_ADDR`. `REFAB_AGENT_TOKEN` is not read. Without a token
    /// shaped like a grant token, the error is [`LOCAL_GRANT_OFF`]; no error
    /// ever holds the token.
    pub async fn from_local_grant(
        store: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Launcher, String> {
        let token = store
            .get(&auth::local::token_name())
            .await
            .ok()
            .flatten()
            .filter(|t| auth::parse(t.expose()).is_some_and(|p| p.kind == Kind::Agent))
            .ok_or_else(|| LOCAL_GRANT_OFF.to_owned())?;
        Ok(Launcher {
            url: endpoint(lookup)?,
            token,
            http: client()?,
            version: Mutex::new(None),
        })
    }

    /// The endpoint it forwards to.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Forward every message from `input` until it ends, writing each
    /// answer to `output`. Messages are forwarded at once, each on its own,
    /// so a long tool call does not hold up a ping.
    pub async fn run<R, W>(self, input: R, output: W) -> Result<(), String>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let this = Arc::new(self);
        let (tx, mut rx) = mpsc::channel::<String>(64);
        let writer = tokio::spawn(async move {
            let mut output = output;
            while let Some(line) = rx.recv().await {
                if output.write_all(line.as_bytes()).await.is_err()
                    || output.write_all(b"\n").await.is_err()
                    || output.flush().await.is_err()
                {
                    return Err("standard output closed".to_owned());
                }
            }
            Ok(())
        });

        let mut tasks = JoinSet::new();
        let mut input = input;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = (&mut input)
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut buf)
                .await
                .map_err(|e| format!("cannot read standard input: {e}"))?;
            if n == 0 {
                break;
            }
            if buf.len() > MAX_LINE && !buf.ends_with(b"\n") {
                let _ = tx
                    .send(error_line(&Value::Null, -32600, "message too large", None))
                    .await;
                // Skip the rest of the line.
                loop {
                    buf.clear();
                    let n = (&mut input)
                        .take(MAX_LINE as u64)
                        .read_until(b'\n', &mut buf)
                        .await
                        .map_err(|e| format!("cannot read standard input: {e}"))?;
                    if n == 0 || buf.ends_with(b"\n") {
                        break;
                    }
                }
                continue;
            }
            let line = String::from_utf8_lossy(&buf).trim().to_owned();
            if line.is_empty() {
                continue;
            }
            let (this, tx) = (this.clone(), tx.clone());
            tasks.spawn(async move {
                for out in this.forward(&line).await {
                    let _ = tx.send(out).await;
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        drop(tx);
        writer
            .await
            .map_err(|e| format!("the writer stopped: {e}"))?
    }

    /// Forward one message; the lines to write back.
    async fn forward(&self, line: &str) -> Vec<String> {
        let message: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return vec![error_line(&Value::Null, -32700, "Parse error", None)],
        };
        // Only a request (a method and an id) is answered when forwarding
        // fails; a notification is dropped.
        let request_id = message
            .get("method")
            .and(message.get("id"))
            .filter(|id| !id.is_null())
            .cloned();
        let initialize = message.get("method").and_then(Value::as_str) == Some("initialize");

        let mut req = self
            .http
            .post(&self.url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .body(line.to_owned());
        let mut bearer = match HeaderValue::from_str(&format!("Bearer {}", self.token.expose())) {
            Ok(v) => v,
            Err(_) => return vec![],
        };
        bearer.set_sensitive(true);
        req = req.header(AUTHORIZATION, bearer);
        let version = self.version.lock().map(|v| v.clone()).unwrap_or_default();
        if let (false, Some(v)) = (initialize, version) {
            req = req.header("mcp-protocol-version", v);
        }

        let mut res = match req.send().await {
            Ok(res) => res,
            Err(e) => {
                tracing::warn!(error = %e.without_url(), "cannot reach the Refab server");
                return request_id
                    .map(|id| error_line(&id, NOT_RUNNING, NOT_RUNNING_MESSAGE, None))
                    .into_iter()
                    .collect();
            }
        };
        let status = res.status();
        let sse = res
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));

        if !status.is_success() {
            let body = res.bytes().await.unwrap_or_default();
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let code = body["error"]["code"]
                .as_str()
                .unwrap_or("refused")
                .to_owned();
            let message = body["error"]["message"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("the Refab server answered {}", status.as_u16()));
            tracing::warn!(status = status.as_u16(), %code, "the Refab server refused a message");
            return request_id
                .map(|id| {
                    error_line(
                        &id,
                        REFUSED,
                        &message,
                        Some(json!({"code": code, "status": status.as_u16()})),
                    )
                })
                .into_iter()
                .collect();
        }

        let mut answers = Vec::new();
        if sse {
            let mut events = SseLines::default();
            loop {
                match res.chunk().await {
                    Ok(Some(chunk)) => answers.extend(events.push(&chunk)),
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!(error = %e.without_url(), "the answer stream broke");
                        break;
                    }
                }
            }
            answers.extend(events.finish());
        } else {
            let body = res.bytes().await.unwrap_or_default();
            if let Ok(v) = serde_json::from_slice::<Value>(&body) {
                answers.push(v);
            }
        }
        if initialize
            && let Some(v) = answers
                .iter()
                .find_map(|a| a["result"]["protocolVersion"].as_str())
            && let Ok(mut agreed) = self.version.lock()
        {
            *agreed = Some(v.to_owned());
        }
        answers.iter().map(Value::to_string).collect()
    }
}

/// A JSON-RPC error answer, one line.
fn error_line(id: &Value, code: i64, message: &str, data: Option<Value>) -> String {
    let mut error = json!({"code": code, "message": message});
    if let Some(d) = data {
        error["data"] = d;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error}).to_string()
}

/// Server-sent events cut into JSON-RPC messages: each event's `data`
/// lines, joined. Priming and keep-alive events (no JSON data) are skipped.
#[derive(Default)]
struct SseLines {
    pending: Vec<u8>,
    data: String,
}

impl SseLines {
    fn push(&mut self, chunk: &[u8]) -> Vec<Value> {
        self.pending.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(i) = self.pending.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.pending.drain(..=i).collect();
            let line = String::from_utf8_lossy(&raw);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                out.extend(self.dispatch());
            } else if let Some(data) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
            }
        }
        out
    }

    fn dispatch(&mut self) -> Option<Value> {
        let data = std::mem::take(&mut self.data);
        serde_json::from_str::<Value>(&data)
            .ok()
            .filter(Value::is_object)
    }

    /// The last event, when the stream ends without a blank line.
    fn finish(&mut self) -> Vec<Value> {
        let mut out = self.push(b"\n");
        out.extend(self.push(b"\n"));
        out
    }
}

/// `refab-api mcp`: the launcher from the environment, on standard input
/// and output.
pub async fn main() -> Result<(), String> {
    let launcher = Launcher::from_lookup(&|name| std::env::var(name).ok())?;
    serve(launcher).await
}

/// Why `refab-api mcp --local-grant` stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum LocalGrantExit {
    /// No local grant token: [`LOCAL_GRANT_OFF`], exit status 2.
    TurnedOff,
    /// Anything else (exit status 1); never holds the token.
    Failed(String),
}

/// `refab-api mcp --local-grant`: the launcher with the install's local
/// grant token, read from one file in the data folder's secret store
/// (`<data>\secrets\local-grant-token.dpapi`) with DPAPI as this Windows
/// user. Nothing else in the data folder is opened, and nothing is created.
pub async fn main_local_grant() -> Result<(), LocalGrantExit> {
    let lookup = |name: &str| std::env::var(name).ok();
    let config =
        crate::app_config::AppConfig::from_lookup(&lookup).map_err(LocalGrantExit::Failed)?;
    #[cfg(windows)]
    let store = crate::secrets::DpapiSecretStore::open_existing(&config.secrets_dir());
    #[cfg(not(windows))]
    let store = {
        // No DPAPI off Windows: nothing to read, so it is off.
        let _ = &config;
        crate::secrets::MemorySecretStore::default()
    };
    let launcher = match Launcher::from_local_grant(&store, &lookup).await {
        Ok(l) => l,
        Err(e) if e == LOCAL_GRANT_OFF => return Err(LocalGrantExit::TurnedOff),
        Err(e) => return Err(LocalGrantExit::Failed(e)),
    };
    serve(launcher).await.map_err(LocalGrantExit::Failed)
}

async fn serve(launcher: Launcher) -> Result<(), String> {
    tracing::info!(url = %launcher.url(), "refab-api mcp forwarding to the Refab server");
    launcher
        .run(
            tokio::io::BufReader::new(tokio::io::stdin()),
            tokio::io::stdout(),
        )
        .await
}
