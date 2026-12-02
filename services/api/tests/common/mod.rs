//! Test harness: a migrated database, the router, test-minted tokens and a
//! recording bridge relay.
//!
//! Database tests need `DATABASE_URL` (the API's non-owner login role) and
//! `DATABASE_URL_DIRECT` (the owner, for migrations and schema checks). When
//! they are unset the tests are skipped with a message, except in CI
//! (`CI` or `REFAB_REQUIRE_DB=1`), where they fail.
//!
//! Tokens are signed in the test with an Ed25519 key generated at run time;
//! no private key is ever committed.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signer, SigningKey};
use http_body_util::BodyExt;
use jsonwebtoken::jwk::JwkSet;
use refab_api::auth::TokenVerifier;
use refab_api::auth::oidc::{OidcVerifier, StaticKeys};
use refab_api::clock::SystemClock;
use refab_api::db::Db;
use refab_api::files::FileStore;
use refab_api::fleet::relay::{CommandRelay, RelayError};
use refab_api::state::AppState;
use refab_protocol::{AccountId, CommandBody, DeviceId, PrinterId};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

pub const ISSUER: &str = "https://issuer.refab.test";
pub const AUDIENCE: &str = "refab-api";
pub const KID: &str = "test-key-1";

/// The database URLs, or `None` (skip) when unset outside CI.
pub fn db_urls() -> Option<(String, String)> {
    let app = std::env::var("DATABASE_URL").ok().filter(|s| !s.is_empty());
    let owner = std::env::var("DATABASE_URL_DIRECT")
        .ok()
        .filter(|s| !s.is_empty());
    let required = std::env::var("REFAB_REQUIRE_DB").is_ok_and(|v| v == "1")
        || std::env::var("CI").is_ok_and(|v| !v.is_empty() && v != "false");
    match (app, owner) {
        (Some(a), Some(o)) => Some((a, o)),
        _ if required => panic!(
            "DATABASE_URL and DATABASE_URL_DIRECT must be set: database tests may not be skipped in CI"
        ),
        _ => {
            eprintln!(
                "SKIPPED: set DATABASE_URL (app role) and DATABASE_URL_DIRECT (owner) to run the database tests"
            );
            None
        }
    }
}

/// Tokens signed with a key made for this test run.
pub struct TestKeys {
    key: SigningKey,
}

impl TestKeys {
    pub fn new() -> Self {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).unwrap();
        TestKeys {
            key: SigningKey::from_bytes(&seed),
        }
    }

    pub fn jwks(&self) -> JwkSet {
        serde_json::from_value(json!({"keys": [{
            "kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "use": "sig", "kid": KID,
            "x": URL_SAFE_NO_PAD.encode(self.key.verifying_key().as_bytes()),
        }]}))
        .unwrap()
    }

    pub fn verifier(&self) -> Arc<dyn TokenVerifier> {
        Arc::new(OidcVerifier::new(
            ISSUER,
            AUDIENCE,
            Arc::new(StaticKeys::new(&self.jwks())),
        ))
    }

    /// Sign arbitrary claims.
    pub fn sign(&self, claims: &Value) -> String {
        self.sign_with_header(&json!({"alg": "EdDSA", "typ": "JWT", "kid": KID}), claims)
    }

    pub fn sign_with_header(&self, header: &Value, claims: &Value) -> String {
        let h = URL_SAFE_NO_PAD.encode(serde_json::to_vec(header).unwrap());
        let c = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
        let msg = format!("{h}.{c}");
        let sig = self.key.sign(msg.as_bytes());
        format!("{msg}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
    }

    /// A person's session token.
    pub fn human(&self, subject: &str) -> String {
        self.sign(&claims(subject, json!({"sid": format!("sess_{subject}")})))
    }

    /// An agent's OAuth access token for `client_id`, on behalf of `subject`.
    pub fn agent(&self, subject: &str, client_id: &str) -> String {
        self.sign(&claims(
            subject,
            json!({"client_id": client_id, "scope": "refab"}),
        ))
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn claims(subject: &str, extra: Value) -> Value {
    let mut c = json!({
        "iss": ISSUER, "sub": subject, "aud": AUDIENCE,
        "iat": now(), "exp": now() + 600,
    });
    c.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    c
}

/// A subject no other test uses.
pub fn subject(tag: &str) -> String {
    format!("{tag}_{}", refab_api::ids::ulid())
}

/// One command handed to the relay.
pub type Sent = (AccountId, DeviceId, Option<PrinterId>, CommandBody);

/// A bridge relay that records what it was asked to send.
#[derive(Default)]
pub struct RecordingRelay {
    pub sent: Mutex<Vec<Sent>>,
    pub offline: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl CommandRelay for RecordingRelay {
    async fn send(
        &self,
        account: &AccountId,
        device: &DeviceId,
        printer: Option<&PrinterId>,
        body: CommandBody,
    ) -> Result<(), RelayError> {
        if self.offline.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(RelayError::NotConnected);
        }
        self.sent
            .lock()
            .unwrap()
            .push((account.clone(), device.clone(), printer.cloned(), body));
        Ok(())
    }
}

impl RecordingRelay {
    pub fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

pub struct Harness {
    pub app: AppState,
    pub router: Router,
    pub keys: TestKeys,
    pub relay: Arc<RecordingRelay>,
    pub owner: PgPool,
    pub app_url: String,
    pub owner_url: String,
    _objects: TempDir,
}

pub struct TempDir(pub std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `postgres://user:password@…` → (user, password).
fn credentials(url: &str) -> (String, String) {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let auth = rest.split_once('@').map(|(a, _)| a).unwrap_or("");
    let (user, pw) = auth.split_once(':').unwrap_or((auth, ""));
    (user.to_owned(), pw.to_owned())
}

/// Create the API's login role from `DATABASE_URL` if it does not exist
/// (development and CI only; production creates it once by hand).
async fn ensure_login_role(owner: &PgPool, app_url: &str) {
    let (user, password) = credentials(app_url);
    let exists: Option<(String,)> =
        sqlx::query_as("SELECT rolname::text FROM pg_roles WHERE rolname = $1")
            .bind(&user)
            .fetch_optional(owner)
            .await
            .unwrap();
    if exists.is_none() {
        let (sql,): (String,) = sqlx::query_as(
            "SELECT format('CREATE ROLE %I LOGIN PASSWORD %L NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE IN ROLE refab_app', $1::text, $2::text)",
        )
        .bind(&user)
        .bind(&password)
        .fetch_one(owner)
        .await
        .unwrap();
        if let Err(e) = sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(owner).await {
            // Another test binary created it at the same time.
            let msg = e.to_string();
            assert!(
                msg.contains("already exists") || msg.contains("duplicate key"),
                "{msg}"
            );
        }
    }
}

impl Harness {
    pub async fn new() -> Option<Harness> {
        Self::with_relay(Arc::new(RecordingRelay::default())).await
    }

    pub async fn with_relay(relay: Arc<RecordingRelay>) -> Option<Harness> {
        let (app_url, owner_url) = db_urls()?;
        refab_api::install_crypto_provider();
        refab_api::db::migrate::run(&owner_url)
            .await
            .expect("migrations apply");
        let owner = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect_with(refab_api::db::options(&owner_url).unwrap())
            .await
            .expect("owner connects");
        ensure_login_role(&owner, &app_url).await;
        let db = Db::connect(&app_url, 4)
            .await
            .expect("the app role connects and is safe");
        let keys = TestKeys::new();
        let dir = std::env::temp_dir().join(format!("refab-objects-{}", refab_api::ids::ulid()));
        let files = FileStore::local(dir.to_str().unwrap(), "http://api.refab.test").unwrap();
        let app = AppState {
            db,
            verifier: keys.verifier(),
            files: Arc::new(files),
            relay: relay.clone(),
            secrets: Arc::new(refab_api::secrets::EnvSecretStore),
            clock: Arc::new(SystemClock),
            web_url: "https://refab.ai".into(),
        };
        Some(Harness {
            router: refab_api::http::router(app.clone()),
            app,
            keys,
            relay,
            owner,
            app_url,
            owner_url,
            _objects: TempDir(dir),
        })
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

    /// Sign a new person up; returns (token, account, user).
    pub async fn sign_up(&self, tag: &str) -> (String, AccountId, String) {
        let token = self.keys.human(&subject(tag));
        let (status, me) = self.call(Method::GET, "/v1/me", Some(&token), None).await;
        assert_eq!(status, StatusCode::OK, "{me}");
        let account = AccountId::parse(me["account_id"].as_str().unwrap()).unwrap();
        (token, account, me["user_id"].as_str().unwrap().to_owned())
    }

    /// Pair a bridge for `account` (as the Device Hub would).
    pub async fn pair_bridge(&self, account: &AccountId) -> DeviceId {
        let mut tx = self.app.db.tenant(account).await.unwrap();
        let d = refab_api::fleet::create_device(&mut tx, account, "Workshop PC", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        d
    }

    /// Add a USB printer through the API; returns its ID.
    pub async fn add_printer(
        &self,
        token: &str,
        device: &DeviceId,
        access_code: Option<&str>,
    ) -> PrinterId {
        let mut body = json!({
            "device_id": device, "name": "Ender 3", "driver": "marlin_usb",
            "connection": {"kind": "usb", "port": "COM3", "baud": 115200},
        });
        if let Some(code) = access_code {
            body["access_code"] = json!(code);
        }
        let (status, res) = self
            .call(Method::POST, "/v1/printers", Some(token), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{res}");
        PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap()
    }
}

/// Send a request to a router.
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
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

/// Every table in `public` (as the owner sees them).
pub async fn public_tables(owner: &PgPool) -> Vec<String> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') ORDER BY 1",
    )
    .fetch_all(owner)
    .await
    .unwrap();
    rows.into_iter().map(|(t,)| t).collect()
}

/// Every row of every table, as JSON text (read as the owner, so RLS hides
/// nothing).
pub async fn dump_all_rows(owner: &PgPool) -> String {
    let mut out = String::new();
    for table in public_tables(owner).await {
        let sql =
            format!("SELECT coalesce(string_agg(row_to_json(t)::text, E'\\n'), '') FROM {table} t");
        let (rows,): (String,) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .fetch_one(owner)
            .await
            .unwrap();
        out.push_str(&rows);
        out.push('\n');
    }
    out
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
