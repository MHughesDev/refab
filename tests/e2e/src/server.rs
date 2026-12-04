//! The server process, as the tray runs it: `refab-api serve --supervised`
//! with its data folder, its loopback port and its local-network listener,
//! talking to a scripted tray over its supervision channel (here, in-memory
//! pipes instead of the child's standard input and output).
//!
//! Its state is built as `refab_api::build_server` builds it, with one
//! difference: the secret store is handed in, so that a restart of the
//! server on the same data folder finds its keys, certificate and phone
//! credentials again, as DPAPI files do on Windows (the server's own
//! non-Windows store is memory only and would lose them).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_api::app_config::AppConfig;
use refab_api::hub::Hub;
use refab_api::listen::{self, ServerOptions};
use refab_api::remote::RemoteOptions;
use refab_api::secrets::MemorySecretStore;
use refab_api::state::AppState;
use refab_api::supervise::HubWithNotifications;
use refab_protocol::TokenKeySet;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One run of the server.
pub struct Server {
    pub config: AppConfig,
    /// The server's state (its database, for checks a person could make in
    /// the app).
    pub state: AppState,
    pub hub: Arc<Hub>,
    /// The `ready` message the tray read.
    pub ready: Value,
    /// `notification` messages the server sent the tray.
    pub notifications: Arc<Mutex<Vec<Value>>>,
    tray_in: tokio::sync::Mutex<DuplexStream>,
    replies: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Result<(), String>>>,
    http: reqwest::Client,
    next_id: std::sync::atomic::AtomicU64,
}

/// A plain-HTTP client for loopback (no proxy: the agent proxy of the CI
/// machine must never see these requests).
pub fn loopback_client() -> reqwest::Client {
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("TLS versions")
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    reqwest::Client::builder()
        .no_proxy()
        .use_preconfigured_tls(tls)
        .timeout(Duration::from_secs(20))
        .build()
        .expect("HTTP client")
}

/// Send a request; the status and the JSON body (`null` if none).
pub async fn request(
    client: &reqwest::Client,
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let method = reqwest::Method::from_bytes(method.as_bytes()).expect("method");
    let mut req = client.request(method, url);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    if let Some(b) = body {
        req = req
            .header("content-type", "application/json")
            .body(b.to_string());
    }
    let res = req.send().await.expect("the request is answered");
    let status = res.status().as_u16();
    let bytes = res.bytes().await.unwrap_or_default();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

impl Server {
    /// Start the server on `data_dir`, its loopback listener on
    /// 127.0.0.1:`port` and, with `lan_port`, its local-network listener on
    /// 127.0.0.1:`lan_port` (see the crate docs), and read `ready`.
    pub async fn start(
        data_dir: &Path,
        port: u16,
        lan_port: Option<u16>,
        secrets: Arc<MemorySecretStore>,
    ) -> Server {
        Self::start_with_remote(data_dir, port, lan_port, secrets, RemoteOptions::default()).await
    }

    /// [`Server::start`] with the remote link's options (loopback, an
    /// in-memory DHT).
    pub async fn start_with_remote(
        data_dir: &Path,
        port: u16,
        lan_port: Option<u16>,
        secrets: Arc<MemorySecretStore>,
        remote: RemoteOptions,
    ) -> Server {
        let config = AppConfig {
            data_dir: data_dir.to_owned(),
            listen_addr: SocketAddr::from(([127, 0, 0, 1], port)),
        };
        // As refab_api::build_server, with the secret store handed in.
        let mut state = refab_api::build_state(&config).await.expect("state builds");
        state.secrets = secrets;
        let hub = Hub::start(&state).await.expect("hub starts");
        state.relay = hub.clone();
        let jobs = refab_api::jobs::Runtime::start(&state, hub.clone())
            .await
            .expect("job runtime starts");
        let _ = state.jobs.set(jobs);

        let opts = ServerOptions {
            lan_addr: lan_port.map(|p| SocketAddr::from(([127, 0, 0, 1], p))),
            supervised: true,
            token_keys: hub.clone(),
            bridge_codes: Arc::new(HubWithNotifications {
                hub: hub.clone(),
                notifier: state.notifier.clone(),
            }),
        };
        let (tray_in, server_in) = tokio::io::duplex(1 << 16);
        let (server_out, tray_out) = tokio::io::duplex(1 << 16);
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let task = {
            let config = config.clone();
            let state = state.clone();
            let hub = hub.clone();
            tokio::spawn(async move {
                listen::run_with_unchecked_lan_and_remote(
                    &config,
                    state,
                    hub,
                    opts,
                    remote,
                    BufReader::new(server_in),
                    server_out,
                    async {
                        let _ = stop_rx.await;
                    },
                )
                .await
            })
        };

        // The tray's side of standard output: `ready` once, answers, and
        // notifications whenever they come (always drained, so the server
        // never blocks writing one).
        let (ready_tx, ready_rx) = oneshot::channel::<Value>();
        let (reply_tx, reply_rx) = mpsc::unbounded_channel::<Value>();
        let notifications = Arc::new(Mutex::new(Vec::new()));
        {
            let notifications = notifications.clone();
            tokio::spawn(async move {
                let mut ready_tx = Some(ready_tx);
                let mut lines = BufReader::new(tray_out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        panic!("the server wrote a line that is not JSON to the channel");
                    };
                    match v["type"].as_str() {
                        Some("ready") => {
                            if let Some(tx) = ready_tx.take() {
                                let _ = tx.send(v);
                            }
                        }
                        Some("notification") => lock(&notifications).push(v),
                        _ => {
                            let _ = reply_tx.send(v);
                        }
                    }
                }
            });
        }
        let ready = match tokio::time::timeout(Duration::from_secs(20), ready_rx)
            .await
            .expect("the server is ready in time")
        {
            Ok(ready) => ready,
            // The server stopped before `ready`: show why.
            Err(_) => match task.await {
                Ok(Err(e)) => panic!("the server did not start: {e}"),
                other => panic!("the server stopped before ready: {other:?}"),
            },
        };
        Server {
            config,
            state,
            hub,
            ready,
            notifications,
            tray_in: tokio::sync::Mutex::new(tray_in),
            replies: tokio::sync::Mutex::new(reply_rx),
            stop: Some(stop_tx),
            task: Some(task),
            http: loopback_client(),
            next_id: std::sync::atomic::AtomicU64::new(1),
        }
    }

    /// The loopback listener's address from `ready`.
    pub fn loopback(&self) -> SocketAddr {
        self.ready["loopback"]["addr"]
            .as_str()
            .expect("ready names the loopback listener")
            .parse()
            .expect("an address")
    }

    /// The local-network listener's address from `ready`.
    pub fn lan(&self) -> Option<SocketAddr> {
        self.ready["lan"]["addr"]
            .as_str()
            .map(|a| a.parse().unwrap())
    }

    /// The tray's credential for this run.
    pub fn tray_credential(&self) -> String {
        self.ready["tray_credential"].as_str().unwrap().to_owned()
    }

    /// The approval-token key set the tray read.
    pub fn token_keys(&self) -> TokenKeySet {
        serde_json::from_value(self.ready["token_keys"].clone()).expect("a key set")
    }

    /// A request on loopback as the tray.
    pub async fn tray(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("http://{}{path}", self.loopback());
        request(
            &self.http,
            method,
            &url,
            Some(&self.tray_credential()),
            body,
        )
        .await
    }

    /// A request on loopback with `token` (an agent's grant token, or none).
    pub async fn loopback_as(
        &self,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let url = format!("http://{}{path}", self.loopback());
        request(&self.http, method, &url, token, body).await
    }

    /// Ask for a bridge pairing code over the supervision channel.
    pub async fn bridge_pairing_code(&self) -> String {
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .to_string();
        let line = format!("{}\n", json!({"type": "bridge_pairing_code", "id": id}));
        self.tray_in
            .lock()
            .await
            .write_all(line.as_bytes())
            .await
            .expect("the channel is open");
        let reply = tokio::time::timeout(Duration::from_secs(10), self.replies.lock().await.recv())
            .await
            .expect("an answer in time")
            .expect("an answer");
        assert_eq!(reply["type"], "bridge_pairing_code", "{reply}");
        assert_eq!(reply["id"], json!(id));
        reply["code"].as_str().unwrap().to_owned()
    }

    /// Stop the server (as when the tray stops it, or the process ends) and
    /// wait until it has.
    pub async fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            let done = tokio::time::timeout(Duration::from_secs(20), task)
                .await
                .expect("the server stops in time");
            assert!(matches!(done, Ok(Ok(()))), "{done:?}");
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}
