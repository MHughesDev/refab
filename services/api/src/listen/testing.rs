//! A test world for the listeners, pairing and credentials: a fresh data
//! folder, an in-memory secret store, a fixed clock, a tray credential, and
//! both listeners' routers as a loopback and a local-network client reach
//! them. Credentials are minted per test; nothing secret is committed.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use refab_protocol::{AgentId, Secret, Timestamp};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::conns::Connections;
use super::{Side, app};
use crate::auth::Credentials;
use crate::clock::FixedClock;
use crate::db::Db;
use crate::files::FileStore;
use crate::fleet::relay::NoHub;
use crate::pairing::{Pairing, Phones};
use crate::principal::NoVerifier;
use crate::secrets::MemorySecretStore;
use crate::state::AppState;

/// A loopback client.
pub const LOOPBACK_PEER: &str = "127.0.0.1:50100";
/// A phone on the private network.
pub const LAN_PEER: &str = "192.168.1.50:50100";
/// The local-network listener's address the QR code names (not bound).
pub const LAN_ADDR: &str = "192.168.1.20:47101";
/// A made-up certificate fingerprint.
pub const FINGERPRINT: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

/// A folder removed when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("refab-{tag}-{}", crate::ids::ulid()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Build application state on a fresh data folder.
pub async fn state(
    dir: &TempDir,
    clock: Arc<FixedClock>,
    secrets: Arc<MemorySecretStore>,
) -> AppState {
    let db = Db::open(&dir.0.join("refab.db")).await.expect("db opens");
    let install = crate::install::bootstrap_with_time_zone(&db, None)
        .await
        .expect("install");
    let files = FileStore::new(&dir.0.join("files"), "http://127.0.0.1:47100").unwrap();
    AppState {
        install: Arc::new(install),
        db,
        verifier: Arc::new(NoVerifier),
        files: Arc::new(files),
        relay: Arc::new(NoHub),
        notifier: Default::default(),
        jobs: Default::default(),
        workers: Default::default(),
        designs: Default::default(),
        secrets,
        clock,
    }
}

pub struct World {
    pub app: AppState,
    pub clock: Arc<FixedClock>,
    pub secrets: Arc<MemorySecretStore>,
    pub creds: Arc<Credentials>,
    pub pairing: Arc<Pairing>,
    /// The tray's credential.
    pub tray: Secret,
    /// The loopback listener's router, as a client on this PC reaches it.
    pub loopback: Router,
    /// The local-network listener's router, as a phone reaches it.
    pub lan: Router,
    pub dir: TempDir,
}

impl World {
    pub async fn new() -> World {
        let dir = TempDir::new("m116");
        let clock = Arc::new(FixedClock::new(
            Timestamp::from_unix_seconds(1_790_000_000).unwrap(),
        ));
        let secrets = Arc::new(MemorySecretStore::default());
        let app = state(&dir, clock.clone(), secrets.clone()).await;
        let phones = Arc::new(Phones::new(
            secrets.clone(),
            clock.clone(),
            Arc::new(Connections::default()),
        ));
        let pairing = Arc::new(Pairing::new(
            clock.clone(),
            phones.clone(),
            Some(LAN_ADDR.parse().unwrap()),
            FINGERPRINT.into(),
        ));
        let (creds, tray) = Credentials::with_tray(phones, secrets.clone());
        let creds = Arc::new(creds);
        let mut world = World {
            loopback: Router::new(),
            lan: Router::new(),
            app,
            clock,
            secrets,
            creds,
            pairing,
            tray,
            dir,
        };
        world.loopback = world.at(Side::Loopback, LOOPBACK_PEER);
        world.lan = world.at(Side::Lan, LAN_PEER);
        world
    }

    /// The `side` listener's router as a client at `peer` reaches it.
    pub fn at(&self, side: Side, peer: &str) -> Router {
        app(
            side,
            &self.app,
            None,
            self.creds.clone(),
            self.pairing.clone(),
        )
        .layer(MockConnectInfo(peer.parse::<SocketAddr>().unwrap()))
    }

    pub fn tray(&self) -> &str {
        self.tray.expose()
    }

    /// A new QR payload, as the tray asks for it.
    pub async fn qr(&self) -> String {
        let (status, res) = call(
            &self.loopback,
            Method::POST,
            "/v1/pairing/qr",
            Some(self.tray()),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        res["payload"].as_str().unwrap().to_owned()
    }

    /// The code in a QR payload.
    pub fn code(payload: &str) -> String {
        crate::pairing::parse_payload(payload).unwrap().1
    }

    /// Pair a phone; returns its ID and credential.
    pub async fn pair_phone(&self, name: &str) -> (String, String) {
        let code = Self::code(&self.qr().await);
        let (status, res) = call(
            &self.lan,
            Method::POST,
            "/v1/pairing/claim",
            None,
            Some(json!({"code": code, "name": name})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        (
            res["phone_id"].as_str().unwrap().to_owned(),
            res["credential"].as_str().unwrap().to_owned(),
        )
    }

    /// Create an outside agent's grant in the tray; returns it and its token.
    pub async fn grant(&self, scopes: Value) -> (AgentId, String) {
        let (status, res) = call(
            &self.loopback,
            Method::POST,
            "/v1/grants",
            Some(self.tray()),
            Some(json!({"name": "Claude Desktop", "scopes": scopes})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        (
            AgentId::parse(res["grant"]["agent_id"].as_str().unwrap()).unwrap(),
            res["token"].as_str().unwrap().to_owned(),
        )
    }

    /// Does any file in the data folder (the database, its WAL, the files
    /// folder) hold `needle`?
    pub fn on_disk(&self, needle: &str) -> bool {
        fn walk(dir: &std::path::Path, needle: &[u8]) -> bool {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return false;
            };
            entries.flatten().any(|e| {
                let path = e.path();
                if path.is_dir() {
                    walk(&path, needle)
                } else {
                    std::fs::read(&path).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle))
                }
            })
        }
        walk(&self.dir.0, needle.as_bytes())
    }
}

/// Send a request; returns the status and the JSON body (or `null`).
pub async fn call(
    router: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&b).unwrap()))
            .unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
