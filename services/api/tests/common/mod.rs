//! Test harness: a fresh data folder (SQLite database, files folder), the
//! router, a test-only credential verifier, an in-memory secret store and a
//! recording bridge relay. The server is also served on a real loopback
//! socket, so loopback checks see a real peer address.
//!
//! Credentials are random strings minted per test; the verifier maps them to
//! the tray, a phone or an agent grant. Nothing secret is committed.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use refab_api::clock::{Clock, SystemClock};
use refab_api::db::Db;
use refab_api::files::FileStore;
use refab_api::fleet::relay::{CommandRelay, RelayError};
use refab_api::install::Install;
use refab_api::principal::{AuthError, CredentialVerifier, Identity, Presented};
use refab_api::secrets::MemorySecretStore;
use refab_api::state::AppState;
use refab_protocol::{AgentId, CommandBody, DeviceId, PrinterId};
use serde_json::{Value, json};
use tower::ServiceExt;

/// The loopback peer the in-process router sees.
pub const LOOPBACK_PEER: &str = "127.0.0.1:50123";
/// A phone on the private network.
pub const LAN_PEER: &str = "192.168.1.50:50123";

/// A random credential.
pub fn mint(tag: &str) -> String {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).unwrap();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{tag}-{hex}")
}

/// The test-only verifier: credentials minted by the test, each mapped to
/// an identity. Anything else is invalid.
#[derive(Default)]
pub struct TestVerifier {
    known: Mutex<HashMap<String, Identity>>,
}

impl TestVerifier {
    pub fn issue(&self, identity: Identity) -> String {
        let token = mint("cred");
        self.known.lock().unwrap().insert(token.clone(), identity);
        token
    }
}

#[async_trait]
impl CredentialVerifier for TestVerifier {
    async fn verify(&self, credential: Presented<'_>) -> Result<Identity, AuthError> {
        self.known
            .lock()
            .unwrap()
            .get(credential.bearer)
            .cloned()
            .ok_or(AuthError::Invalid("unknown credential"))
    }
}

/// One command handed to the relay.
pub type Sent = (DeviceId, Option<PrinterId>, CommandBody);

/// A bridge relay that records what it was asked to send.
#[derive(Default)]
pub struct RecordingRelay {
    pub sent: Mutex<Vec<Sent>>,
    pub offline: AtomicBool,
}

#[async_trait]
impl CommandRelay for RecordingRelay {
    async fn send(
        &self,
        device: &DeviceId,
        printer: Option<&PrinterId>,
        body: CommandBody,
    ) -> Result<(), RelayError> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(RelayError::NotConnected);
        }
        self.sent
            .lock()
            .unwrap()
            .push((device.clone(), printer.cloned(), body));
        Ok(())
    }
}

impl RecordingRelay {
    pub fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }

    pub fn set_offline(&self, offline: bool) {
        self.offline.store(offline, Ordering::SeqCst);
    }
}

/// A folder removed when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("refab-{tag}-{}", refab_api::ids::ulid()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Harness {
    pub app: AppState,
    /// The router as a loopback client reaches it.
    pub router: Router,
    pub relay: Arc<RecordingRelay>,
    pub verifier: Arc<TestVerifier>,
    pub secrets: Arc<MemorySecretStore>,
    /// The tray's credential.
    pub tray: String,
    /// A paired phone's credential.
    pub phone: String,
    /// The Refab Assistant's credential.
    pub assistant: String,
    pub assistant_id: AgentId,
    /// The real listener's address.
    pub addr: SocketAddr,
    pub data: TempDir,
}

impl Harness {
    pub async fn new() -> Harness {
        Self::with_clock(Arc::new(SystemClock)).await
    }

    pub async fn with_clock(clock: Arc<dyn Clock>) -> Harness {
        let data = TempDir::new("api");
        let db = Db::open(&data.0.join("refab.db")).await.expect("db opens");
        let install = refab_api::install::bootstrap(&db).await.expect("install");
        let listener = refab_api::listen("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let files = FileStore::new(&data.0.join("files"), &format!("http://{addr}")).unwrap();
        let relay = Arc::new(RecordingRelay::default());
        let verifier = Arc::new(TestVerifier::default());
        let secrets = Arc::new(MemorySecretStore::default());
        let app = AppState {
            install: Arc::new(install),
            db,
            verifier: verifier.clone(),
            files: Arc::new(files),
            relay: relay.clone(),
            secrets: secrets.clone(),
            clock,
            notifier: Default::default(),
            jobs: Default::default(),
            workers: Default::default(),
            designs: Default::default(),
        };
        tokio::spawn(refab_api::serve(
            listener,
            app.clone(),
            std::future::pending(),
        ));
        let assistant_id = {
            let mut tx = app.db.read().await.unwrap();
            let grants = refab_api::grants::list(&mut tx).await.unwrap();
            tx.rollback().await.unwrap();
            grants
                .iter()
                .find(|g| g.agent_kind() == refab_api::principal::AgentKind::Assistant)
                .expect("the Assistant's grant")
                .grant
                .agent_id
                .clone()
        };
        Harness {
            router: router_from(&app, LOOPBACK_PEER),
            tray: verifier.issue(Identity::Tray),
            phone: verifier.issue(Identity::Phone {
                phone_id: "pho_test".into(),
            }),
            assistant: verifier.issue(Identity::Agent {
                agent_id: assistant_id.clone(),
            }),
            assistant_id,
            app,
            relay,
            verifier,
            secrets,
            addr,
            data,
        }
    }

    pub fn install(&self) -> &Install {
        &self.app.install
    }

    /// A credential for an agent grant.
    pub fn agent_token(&self, agent: &AgentId) -> String {
        self.verifier.issue(Identity::Agent {
            agent_id: agent.clone(),
        })
    }

    /// The router as a client at `peer` reaches it.
    pub fn router_at(&self, peer: &str) -> Router {
        router_from(&self.app, peer)
    }

    /// Send a request; returns the status and the JSON body (or `null`).
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        call(&self.router, method, path, token, body).await
    }

    /// Pair a bridge (as the Device Hub would).
    pub async fn pair_bridge(&self) -> DeviceId {
        let mut tx = self.app.db.write().await.unwrap();
        let d = refab_api::fleet::create_device(&mut tx, "Workshop PC", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        d
    }

    /// Add a USB printer through the API as the tray; returns its ID.
    pub async fn add_printer(&self, device: &DeviceId, access_code: Option<&str>) -> PrinterId {
        let mut body = json!({
            "device_id": device, "name": "Ender 3", "driver": "marlin_usb",
            "connection": {"kind": "usb", "port": "COM3", "baud": 115200},
        });
        if let Some(code) = access_code {
            body["access_code"] = json!(code);
        }
        let (status, res) = self
            .call(Method::POST, "/v1/printers", Some(&self.tray), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap()
    }

    /// Every activity entry, newest first.
    pub async fn activity(&self) -> Vec<Value> {
        let (status, log) = self
            .call(
                Method::GET,
                "/v1/activity?limit=500",
                Some(&self.tray),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{log}");
        log["activity"].as_array().unwrap().clone()
    }
}

fn router_from(app: &AppState, peer: &str) -> Router {
    refab_api::http::router(app.clone()).layer(MockConnectInfo(peer.parse::<SocketAddr>().unwrap()))
}

/// Send a request to a router.
pub async fn call(
    router: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, bytes) = call_raw(
        router,
        method,
        path,
        token,
        body.map(|b| ("application/json", serde_json::to_vec(&b).unwrap())),
    )
    .await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Send a request with a raw body; returns the status and the body bytes.
pub async fn call_raw(
    router: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<(&str, Vec<u8>)>,
) -> (StatusCode, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = match body {
        Some((content_type, b)) => req
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(b))
            .unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes)
}

/// A plain HTTP/1.1 GET over a real TCP connection: (status, headers, body).
pub async fn http_get(
    addr: SocketAddr,
    path_and_query: &str,
    token: Option<&str>,
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut req = format!("GET {path_and_query} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(t) = token {
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a full response");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut body = raw[split + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    if headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.contains("chunked"))
    {
        body = dechunk(&body);
    }
    (status, headers, body)
}

fn dechunk(mut raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let line_end = raw.windows(2).position(|w| w == b"\r\n").unwrap();
        let size = usize::from_str_radix(
            String::from_utf8_lossy(&raw[..line_end])
                .split(';')
                .next()
                .unwrap()
                .trim(),
            16,
        )
        .unwrap();
        raw = &raw[line_end + 2..];
        if size == 0 {
            return out;
        }
        out.extend_from_slice(&raw[..size]);
        raw = &raw[size + 2..];
    }
}

/// Every user table in the database.
pub async fn tables(db: &Db) -> Vec<String> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY 1",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    rows.into_iter().map(|(t,)| t).collect()
}

/// Every row of every table, as JSON arrays, one per line.
pub async fn dump_all_rows(db: &Db) -> String {
    let mut out = String::new();
    for table in tables(db).await {
        let (cols,): (String,) =
            sqlx::query_as("SELECT group_concat(quote(name), ', ') FROM pragma_table_info(?)")
                .bind(&table)
                .fetch_one(db.pool())
                .await
                .unwrap();
        let cols = cols.replace('\'', "\"");
        let sql = format!(
            "SELECT coalesce(group_concat(json_array({cols}), char(10)), '') FROM \"{table}\""
        );
        let (rows,): (String,) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .fetch_one(db.pool())
            .await
            .unwrap();
        out.push_str(&rows);
        out.push('\n');
    }
    out
}

/// True if any file under `dir` (the database, its WAL, the files folder)
/// holds `needle` byte for byte.
pub fn any_file_contains(dir: &Path, needle: &[u8]) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if any_file_contains(&path, needle) {
                return true;
            }
        } else if let Ok(bytes) = std::fs::read(&path)
            && bytes.windows(needle.len()).any(|w| w == needle)
        {
            return true;
        }
    }
    false
}

/// Log output captured in memory.
#[derive(Clone, Default)]
pub struct Capture(pub Arc<Mutex<Vec<u8>>>);

impl Capture {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;

    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

static GLOBAL_CAPTURE: std::sync::OnceLock<Capture> = std::sync::OnceLock::new();

/// Capture every log line of this test binary, at every level, without the
/// redactor: what the code itself hands to the log. Process-wide, because a
/// thread-scoped subscriber misses events while other tests run in parallel.
/// A test binary uses this or [`production_log_capture`], not both.
pub fn raw_log_capture() -> Capture {
    GLOBAL_CAPTURE
        .get_or_init(|| {
            let capture = Capture::default();
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
                .with_ansi(false)
                .with_writer(capture.clone())
                .finish();
            tracing::subscriber::set_global_default(subscriber).expect("one global subscriber");
            capture
        })
        .clone()
}

/// Capture every log line of this test binary through the API's own
/// subscriber (with the redactor), at every level.
pub fn production_log_capture() -> Capture {
    GLOBAL_CAPTURE
        .get_or_init(|| {
            let capture = Capture::default();
            let subscriber = refab_api::telemetry::subscriber(capture.clone(), "trace");
            tracing::subscriber::set_global_default(subscriber).expect("one global subscriber");
            capture
        })
        .clone()
}
