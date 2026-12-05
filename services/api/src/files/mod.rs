//! Files in a local folder next to the database (ADR-0028): models, G-code,
//! photos. A person or an agent (with `design`) uploads bytes to the server
//! itself; the server records each file's size and SHA-256.
//!
//! The bridge fetches a file over loopback (127.0.0.1) with a URL from
//! [`bridge_download`]: signed with HMAC-SHA256 under a key made at start,
//! with the method, file and expiry bound into the signature, and served
//! only to a loopback peer. The bridge checks the bytes against the SHA-256
//! it was given (`job.prepare`); the server checks them too before serving,
//! so a file changed on disk is never handed out. A signed URL grants access
//! on its own: it is a [`Secret`] and never logged.
//!
//! An agent on the PC uploads through a one-time upload URL instead of
//! naming a path (mcp-tools spec, `upload_file`): [`create_upload`] reserves
//! a file ID and returns a loopback URL holding a random token; one `PUT` of
//! the bytes to it, from loopback, within [`UPLOAD_LIFETIME`], stores the
//! file ([`receive_upload`]). The server never reads a path an agent names.
//! The URL is a [`Secret`] too; only the SHA-256 of its token is kept.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use bytes::Bytes;
use hmac::{Hmac, KeyInit, Mac};
use refab_config::GrantScope;
use refab_protocol::{Secret, Sha256Hex, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::ids;
use crate::principal::Principal;
use crate::state::AppState;

/// How long a bridge download URL is valid.
pub const URL_LIFETIME: Duration = Duration::from_secs(15 * 60);

/// The largest file the server accepts.
pub const MAX_BYTES: usize = 256 * 1024 * 1024;

/// How long a one-time upload URL is valid.
pub const UPLOAD_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// At most this many upload URLs wait for their bytes at once; the one
/// closest to expiry is dropped to make room.
pub const MAX_PENDING_UPLOADS: usize = 64;

/// An upload URL waiting for its bytes, keyed by the SHA-256 of its token
/// (the token itself is never kept).
struct PendingUpload {
    file_id: String,
    kind: FileKind,
    name: String,
    content_type: Option<String>,
    principal: Principal,
    expires_at: Timestamp,
}

type HmacSha256 = Hmac<Sha256>;

/// The files folder and the key that signs bridge download URLs.
pub struct FileStore {
    dir: PathBuf,
    loopback_url: String,
    key: [u8; 32],
    uploads: Mutex<HashMap<String, PendingUpload>>,
}

impl std::fmt::Debug for FileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileStore")
            .field("dir", &self.dir)
            .field("loopback_url", &self.loopback_url)
            .finish_non_exhaustive()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The SHA-256 of `bytes`, as lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn signed_message(method: &str, file_id: &str, exp: i64) -> String {
    format!("refab-bridge-file\n{method}\n{file_id}\n{exp}")
}

impl FileStore {
    /// The files folder `dir` (created if missing). `loopback_url` is the
    /// server's base URL on 127.0.0.1, which download URLs start with.
    pub fn new(dir: &Path, loopback_url: &str) -> Result<Self, String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| e.to_string())?;
        Ok(FileStore {
            dir: dir.to_owned(),
            loopback_url: loopback_url.trim_end_matches('/').to_owned(),
            key,
            uploads: Mutex::new(HashMap::new()),
        })
    }

    /// The files folder. Saved projects keep their folders in its
    /// `projects` folder (P1-13, projects spec).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, file_id: &str) -> Result<PathBuf, ServiceError> {
        if !ids::is_id(file_id, "fil") {
            return Err(ServiceError::NotFound("file"));
        }
        Ok(self.dir.join(file_id))
    }

    fn signature(&self, method: &str, file_id: &str, exp: i64) -> String {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("any key length works");
        mac.update(signed_message(method, file_id, exp).as_bytes());
        hex(&mac.finalize().into_bytes())
    }

    /// A loopback URL for GET of `file_id`, valid until the returned time.
    pub fn signed_url(
        &self,
        file_id: &str,
        now: Timestamp,
    ) -> Result<(Secret, Timestamp), ServiceError> {
        let expires = now
            .checked_add_seconds(URL_LIFETIME.as_secs() as i64)
            .ok_or_else(|| ServiceError::internal("time out of range"))?;
        let exp = expires.unix_seconds();
        let sig = self.signature("GET", file_id, exp);
        let url = format!(
            "{}/v1/bridge-files/{file_id}?exp={exp}&sig={sig}",
            self.loopback_url
        );
        Ok((Secret::new(url), expires))
    }

    /// Check a signed URL's signature (constant time) and expiry.
    pub fn verify(&self, method: &str, file_id: &str, exp: i64, sig: &str, now: Timestamp) -> bool {
        if now.unix_seconds() >= exp {
            return false;
        }
        let Some(sig) = from_hex(sig) else {
            return false;
        };
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("any key length works");
        mac.update(signed_message(method, file_id, exp).as_bytes());
        mac.verify_slice(&sig).is_ok()
    }

    /// Write a file's bytes (to a temporary name, then renamed into place).
    pub async fn write(&self, file_id: &str, bytes: &[u8]) -> Result<(), ServiceError> {
        let path = self.path(file_id)?;
        let part = path.with_extension("part");
        let unavailable =
            |e: std::io::Error| ServiceError::Unavailable(format!("files folder: {e}"));
        tokio::fs::write(&part, bytes).await.map_err(unavailable)?;
        tokio::fs::rename(&part, &path).await.map_err(unavailable)
    }

    /// Read a file's bytes.
    pub async fn read(&self, file_id: &str) -> Result<Bytes, ServiceError> {
        let path = self.path(file_id)?;
        match tokio::fs::read(&path).await {
            Ok(b) => Ok(Bytes::from(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(ServiceError::NotFound("file"))
            }
            Err(e) => Err(ServiceError::Unavailable(format!("files folder: {e}"))),
        }
    }

    /// Remove a file's bytes (best effort).
    pub async fn remove(&self, file_id: &str) {
        if let Ok(path) = self.path(file_id) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}

/// What a file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// A photo.
    Photo,
    /// A scan result.
    Scan,
    /// A mesh (STL, 3MF).
    Mesh,
    /// CAD (STEP).
    Cad,
    /// G-code.
    Gcode,
    /// A preview render.
    Render,
    /// Anything else.
    Other,
}

impl FileKind {
    fn as_str(self) -> &'static str {
        match self {
            FileKind::Photo => "photo",
            FileKind::Scan => "scan",
            FileKind::Mesh => "mesh",
            FileKind::Cad => "cad",
            FileKind::Gcode => "gcode",
            FileKind::Render => "render",
            FileKind::Other => "other",
        }
    }
}

/// A new file's metadata (the bytes come in the request body).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewFile {
    /// What it holds.
    pub kind: FileKind,
    /// The file name.
    pub name: String,
    /// Its media type.
    #[serde(default)]
    pub content_type: Option<String>,
}

/// A file's metadata.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FileRecord {
    /// `fil_…`.
    pub file_id: String,
    /// What it holds.
    pub kind: String,
    /// Its name.
    pub name: String,
    /// Its media type.
    pub content_type: Option<String>,
    /// Its size.
    pub size_bytes: i64,
    /// SHA-256 of its bytes, lower-case hex.
    pub sha256: String,
}

fn require(principal: &Principal, scope: GrantScope) -> Result<(), ServiceError> {
    if principal.may(scope) {
        Ok(())
    } else {
        Err(ServiceError::Forbidden {
            code: "scope_missing",
            message: format!("the agent grant lacks the {scope:?} scope"),
        })
    }
}

fn check_name(name: &str) -> Result<&str, ServiceError> {
    let name = name.trim();
    if (1..=255).contains(&name.chars().count()) {
        Ok(name)
    } else {
        Err(ServiceError::BadRequest(
            "name must be 1 to 255 characters".into(),
        ))
    }
}

/// Store a new file.
pub async fn store(
    app: &AppState,
    principal: &Principal,
    req: &NewFile,
    bytes: Bytes,
) -> Result<FileRecord, ServiceError> {
    require(principal, GrantScope::Design)?;
    store_as(app, principal, ids::new_id("fil"), req, bytes).await
}

/// Write the bytes and the row of file `file_id`.
async fn store_as(
    app: &AppState,
    principal: &Principal,
    file_id: String,
    req: &NewFile,
    bytes: Bytes,
) -> Result<FileRecord, ServiceError> {
    let name = check_name(&req.name)?;
    let sha256 = sha256_hex(&bytes);
    let size = bytes.len() as i64;
    app.files.write(&file_id, &bytes).await?;
    let actor = ActorRef::from(principal);
    let stored = async {
        let mut tx = app.db.write().await?;
        sqlx::query(
            "INSERT INTO files (file_id, kind, name, content_type, size_bytes, sha256,
                                created_by_kind, created_by_id, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, unixepoch())",
        )
        .bind(&file_id)
        .bind(req.kind.as_str())
        .bind(name)
        .bind(req.content_type.as_deref())
        .bind(size)
        .bind(&sha256)
        .bind(actor.kind)
        .bind(actor.id.as_deref())
        .execute(&mut *tx)
        .await?;
        activity::record(
            &mut tx,
            Entry::new(actor, "file.stored", Outcome::Ok)
                .subject(&file_id)
                .detail(json!({"kind": req.kind, "size_bytes": size, "sha256": sha256})),
        )
        .await?;
        tx.commit().await?;
        Ok::<(), ServiceError>(())
    }
    .await;
    if let Err(e) = stored {
        app.files.remove(&file_id).await;
        return Err(e);
    }
    Ok(FileRecord {
        file_id,
        kind: req.kind.as_str().into(),
        name: name.into(),
        content_type: req.content_type.clone(),
        size_bytes: size,
        sha256,
    })
}

/// A one-time upload URL (`upload_file`). `Debug` never shows the URL.
#[derive(Clone, Debug, PartialEq)]
pub struct UploadUrl {
    /// The file the bytes become (`fil_…`); it exists once they arrive.
    pub file_id: String,
    /// `PUT` the bytes here, once, from this PC. A credential on its own.
    pub url: Secret,
    /// When the URL stops working.
    pub expires_at: Timestamp,
}

/// Reserve a file ID and make a one-time loopback upload URL for it
/// (`design`). The bytes arrive later through [`receive_upload`] and are
/// stored with `principal` as their creator. Nothing is read from a path.
pub async fn create_upload(
    app: &AppState,
    principal: &Principal,
    req: &NewFile,
) -> Result<UploadUrl, ServiceError> {
    require(principal, GrantScope::Design)?;
    let name = check_name(&req.name)?.to_owned();
    if req.content_type.as_ref().is_some_and(|c| c.len() > 127) {
        return Err(ServiceError::BadRequest(
            "content_type must be at most 127 characters".into(),
        ));
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(ServiceError::internal)?;
    let token = hex(&raw);
    let file_id = ids::new_id("fil");
    let now = app.clock.now();
    let expires_at = now
        .checked_add_seconds(UPLOAD_LIFETIME.as_secs() as i64)
        .ok_or_else(|| ServiceError::internal("time out of range"))?;
    let url = Secret::new(format!("{}/v1/uploads/{token}", app.files.loopback_url));
    {
        let mut pending = app.files.uploads.lock().map_err(ServiceError::internal)?;
        pending.retain(|_, p| p.expires_at > now);
        while pending.len() >= MAX_PENDING_UPLOADS {
            let Some(oldest) = pending
                .iter()
                .min_by_key(|(_, p)| p.expires_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            pending.remove(&oldest);
        }
        pending.insert(
            sha256_hex(token.as_bytes()),
            PendingUpload {
                file_id: file_id.clone(),
                kind: req.kind,
                name,
                content_type: req.content_type.clone(),
                principal: principal.clone(),
                expires_at,
            },
        );
    }
    activity::record_alone(
        &app.db,
        Entry::new(
            ActorRef::from(principal),
            "file.upload_url_issued",
            Outcome::Ok,
        )
        .subject(&file_id)
        .detail(json!({"kind": req.kind, "expires_at": expires_at})),
    )
    .await?;
    Ok(UploadUrl {
        file_id,
        url,
        expires_at,
    })
}

/// The `PUT` to a one-time upload URL: only from a loopback peer, only once
/// (the first loopback attempt spends the token, whatever its outcome), and
/// only before it expires. An agent's grant is loaded again, so a grant revoked
/// or suspended since the URL was made stores nothing.
pub async fn receive_upload(
    app: &AppState,
    peer: Option<SocketAddr>,
    token: &str,
    content_type: Option<String>,
    bytes: Bytes,
) -> Result<FileRecord, ServiceError> {
    let forbidden = || ServiceError::Forbidden {
        code: "invalid_upload",
        message:
            "the upload URL is invalid, was already used, has expired, or was not used from this PC"
                .into(),
    };
    if !peer.is_some_and(|p| p.ip().is_loopback())
        || token.len() != 64
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(forbidden());
    }
    let pending = app
        .files
        .uploads
        .lock()
        .map_err(ServiceError::internal)?
        .remove(&sha256_hex(token.as_bytes()))
        .ok_or_else(forbidden)?;
    if app.clock.now() >= pending.expires_at {
        return Err(forbidden());
    }
    let principal = match &pending.principal {
        Principal::Person(_) => pending.principal.clone(),
        Principal::Agent(a) => {
            let mut tx = app.db.read().await?;
            let record = crate::grants::get(&mut tx, a.agent_id()).await?;
            tx.rollback().await?;
            Principal::Agent(record.ok_or_else(forbidden)?.principal())
        }
    };
    require(&principal, GrantScope::Design)?;
    let req = NewFile {
        kind: pending.kind,
        name: pending.name,
        content_type: pending.content_type.or(content_type),
    };
    store_as(app, &principal, pending.file_id, &req, bytes).await
}

type FileRow = (String, String, String, Option<String>, i64, String);

async fn load(tx: &mut Tx, file_id: &str) -> Result<FileRecord, ServiceError> {
    let row: Option<FileRow> = sqlx::query_as(
        "SELECT file_id, kind, name, content_type, size_bytes, sha256 FROM files WHERE file_id = ?",
    )
    .bind(file_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (file_id, kind, name, content_type, size_bytes, sha256) =
        row.ok_or(ServiceError::NotFound("file"))?;
    Ok(FileRecord {
        file_id,
        kind,
        name,
        content_type,
        size_bytes,
        sha256,
    })
}

async fn load_alone(app: &AppState, file_id: &str) -> Result<FileRecord, ServiceError> {
    let mut tx = app.db.read().await?;
    let record = load(&mut tx, file_id).await?;
    tx.rollback().await?;
    Ok(record)
}

/// Read the bytes and check them against the recorded hash.
async fn checked_bytes(app: &AppState, record: &FileRecord) -> Result<Bytes, ServiceError> {
    let bytes = app.files.read(&record.file_id).await?;
    if sha256_hex(&bytes) != record.sha256 {
        tracing::error!(file = %record.file_id, "file changed on disk; refusing to serve it");
        return Err(ServiceError::Conflict {
            code: "file_corrupt",
            message: "the file on disk no longer matches its recorded hash".into(),
        });
    }
    Ok(bytes)
}

/// A file's metadata.
pub async fn get_file(
    app: &AppState,
    principal: &Principal,
    file_id: &str,
) -> Result<FileRecord, ServiceError> {
    require(principal, GrantScope::View)?;
    load_alone(app, file_id).await
}

/// A file's bytes, for a person or an agent with `view`.
pub async fn content(
    app: &AppState,
    principal: &Principal,
    file_id: &str,
) -> Result<(FileRecord, Bytes), ServiceError> {
    require(principal, GrantScope::View)?;
    let record = load_alone(app, file_id).await?;
    let bytes = checked_bytes(app, &record).await?;
    Ok((record, bytes))
}

/// What the bridge needs to fetch a file (`job.prepare`'s `gcode_url`,
/// `gcode_sha256` and `size_bytes`). `Debug` never shows the URL.
#[derive(Clone, Debug, PartialEq)]
pub struct BridgeDownload {
    /// The file.
    pub file_id: String,
    /// Signed loopback URL.
    pub url: Secret,
    /// Expected SHA-256.
    pub sha256: Sha256Hex,
    /// Expected size.
    pub size_bytes: u64,
    /// When the URL stops working.
    pub expires_at: Timestamp,
}

/// A signed loopback URL for the bridge to fetch `file_id` (used by the job
/// flow when it prepares a print).
pub async fn bridge_download(
    app: &AppState,
    file_id: &str,
) -> Result<BridgeDownload, ServiceError> {
    let record = load_alone(app, file_id).await?;
    let (url, expires_at) = app.files.signed_url(file_id, app.clock.now())?;
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::system(), "file.bridge_url_issued", Outcome::Ok).subject(file_id),
    )
    .await?;
    Ok(BridgeDownload {
        file_id: record.file_id,
        url,
        sha256: Sha256Hex::parse(&record.sha256).map_err(ServiceError::internal)?,
        size_bytes: record.size_bytes.max(0) as u64,
        expires_at,
    })
}

/// Serve a signed bridge download: only to a loopback peer, only with a
/// valid, unexpired signature, and only bytes that still match the hash.
pub async fn serve_bridge(
    app: &AppState,
    peer: Option<SocketAddr>,
    file_id: &str,
    exp: i64,
    sig: &str,
) -> Result<(FileRecord, Bytes), ServiceError> {
    let forbidden = || ServiceError::Forbidden {
        code: "invalid_signature",
        message: "the URL is invalid, has expired, or was not used over loopback".into(),
    };
    if !peer.is_some_and(|p| p.ip().is_loopback()) {
        return Err(forbidden());
    }
    if !ids::is_id(file_id, "fil") || !app.files.verify("GET", file_id, exp, sig, app.clock.now()) {
        return Err(forbidden());
    }
    let record = load_alone(app, file_id).await?;
    let bytes = checked_bytes(app, &record).await?;
    Ok((record, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> Timestamp {
        Timestamp::from_unix_seconds(1_800_000_000).unwrap()
    }

    #[test]
    fn signature_binds_method_file_and_expiry() {
        let dir = std::env::temp_dir().join(format!("refab-files-test-{}", ids::ulid()));
        let store = FileStore::new(&dir, "http://127.0.0.1:1/").unwrap();
        let f = ids::new_id("fil");
        let (url, expires) = store.signed_url(&f, now()).unwrap();
        let url = url.expose().to_owned();
        assert!(url.starts_with(&format!("http://127.0.0.1:1/v1/bridge-files/{f}?exp=")));
        let exp = expires.unix_seconds();
        let sig = url.rsplit("sig=").next().unwrap();
        assert!(store.verify("GET", &f, exp, sig, now()));
        assert!(!store.verify("PUT", &f, exp, sig, now()), "method is bound");
        assert!(
            !store.verify("GET", &f, exp + 1, sig, now()),
            "expiry is bound"
        );
        assert!(
            !store.verify("GET", &ids::new_id("fil"), exp, sig, now()),
            "file is bound"
        );
        let late = Timestamp::from_unix_seconds(exp).unwrap();
        assert!(!store.verify("GET", &f, exp, sig, late), "expired");
        assert!(!store.verify("GET", &f, exp, "zz", now()));
        let _ = std::fs::remove_dir_all(dir);
    }

    mod uploads {
        use std::sync::Arc;

        use serde_json::Map;

        use super::super::*;
        use crate::clock::FixedClock;
        use crate::listen::testing::{TempDir, state};
        use crate::principal::{AgentKind, Person, PersonVia};
        use crate::secrets::MemorySecretStore;

        const LOOPBACK: &str = "127.0.0.1:50999";

        struct World {
            app: AppState,
            clock: Arc<FixedClock>,
            _dir: TempDir,
        }

        async fn world() -> World {
            let dir = TempDir::new("uploads");
            let clock = Arc::new(FixedClock::new(
                Timestamp::from_unix_seconds(1_800_000_000).unwrap(),
            ));
            let app = state(&dir, clock.clone(), Arc::new(MemorySecretStore::default())).await;
            World {
                app,
                clock,
                _dir: dir,
            }
        }

        async fn assistant(app: &AppState) -> Principal {
            let mut tx = app.db.read().await.unwrap();
            let grants = crate::grants::list(&mut tx).await.unwrap();
            tx.rollback().await.unwrap();
            let g = grants
                .into_iter()
                .find(|g| g.agent_kind() == AgentKind::Assistant)
                .unwrap();
            Principal::Agent(g.principal())
        }

        fn mesh(name: &str) -> NewFile {
            NewFile {
                kind: FileKind::Mesh,
                name: name.into(),
                content_type: Some("model/stl".into()),
            }
        }

        fn token(url: &Secret) -> String {
            url.expose().rsplit('/').next().unwrap().to_owned()
        }

        fn peer(addr: &str) -> Option<SocketAddr> {
            Some(addr.parse().unwrap())
        }

        #[tokio::test]
        async fn upload_url_is_single_use_and_stores_as_the_agent() {
            let w = world().await;
            let agent = assistant(&w.app).await;
            let up = create_upload(&w.app, &agent, &mesh("bracket.stl"))
                .await
                .unwrap();
            assert!(
                up.url
                    .expose()
                    .starts_with("http://127.0.0.1:47100/v1/uploads/")
            );
            assert!(
                !format!("{up:?}").contains(&token(&up.url)),
                "Debug hides it"
            );
            let t = token(&up.url);
            // Not there before the bytes arrive.
            assert!(matches!(
                get_file(&w.app, &agent, &up.file_id).await,
                Err(ServiceError::NotFound(_))
            ));
            let rec = receive_upload(&w.app, peer(LOOPBACK), &t, None, Bytes::from("solid x"))
                .await
                .unwrap();
            assert_eq!(rec.file_id, up.file_id);
            assert_eq!(rec.kind, "mesh");
            assert_eq!(rec.content_type.as_deref(), Some("model/stl"));
            assert_eq!(rec.sha256, sha256_hex(b"solid x"));
            // Once only.
            let again = receive_upload(&w.app, peer(LOOPBACK), &t, None, Bytes::from("x")).await;
            assert_eq!(again.unwrap_err().code(), "invalid_upload");
            // Stored with the agent as creator; the token is in no entry.
            let mut tx = w.app.db.read().await.unwrap();
            let (kind, id): (String, Option<String>) = sqlx::query_as(
                "SELECT created_by_kind, created_by_id FROM files WHERE file_id = ?",
            )
            .bind(&up.file_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            let log = activity::recent(&mut tx, 50).await.unwrap();
            tx.rollback().await.unwrap();
            assert_eq!(kind, "agent");
            let Principal::Agent(a) = &agent else {
                unreachable!()
            };
            assert_eq!(id.as_deref(), Some(a.agent_id().as_str()));
            assert!(log.iter().any(|e| e.action == "file.upload_url_issued"));
            assert!(
                !serde_json::to_string(&log).unwrap().contains(&t),
                "the token is never logged"
            );
        }

        #[tokio::test]
        async fn upload_url_refused_off_loopback_expired_or_unknown() {
            let w = world().await;
            let agent = assistant(&w.app).await;
            let up = create_upload(&w.app, &agent, &mesh("a.stl")).await.unwrap();
            let t = token(&up.url);
            let lan = receive_upload(&w.app, peer("192.168.1.50:1"), &t, None, Bytes::new()).await;
            assert_eq!(lan.unwrap_err().code(), "invalid_upload");
            // A refused peer never reaches the token, so it stays usable
            // from this PC; once used, it is spent.
            receive_upload(&w.app, peer(LOOPBACK), &t, None, Bytes::new())
                .await
                .unwrap();
            let after = receive_upload(&w.app, peer(LOOPBACK), &t, None, Bytes::new()).await;
            assert_eq!(after.unwrap_err().code(), "invalid_upload");

            let up = create_upload(&w.app, &agent, &mesh("b.stl")).await.unwrap();
            w.clock.advance(UPLOAD_LIFETIME.as_secs() as i64);
            let late =
                receive_upload(&w.app, peer(LOOPBACK), &token(&up.url), None, Bytes::new()).await;
            assert_eq!(late.unwrap_err().code(), "invalid_upload");

            for bad in ["", "zz", &"0".repeat(64), "../../etc/passwd"] {
                let r = receive_upload(&w.app, peer(LOOPBACK), bad, None, Bytes::new()).await;
                assert_eq!(r.unwrap_err().code(), "invalid_upload", "{bad}");
            }
            let none = receive_upload(&w.app, None, &t, None, Bytes::new()).await;
            assert_eq!(none.unwrap_err().code(), "invalid_upload");
        }

        #[tokio::test]
        async fn upload_needs_design_now_and_later() {
            let w = world().await;
            let person = Person::new(PersonVia::Tray, w.app.install.person_id.clone());
            // A grant left with `view` only (the kill switch; ADR-0059).
            let view_only =
                crate::grants::create(&w.app.db, &person, crate::grants::NewGrant::named("viewer"))
                    .await
                    .unwrap();
            let viewer = Principal::Agent(crate::principal::AgentPrincipal::new(
                view_only.grant.agent_id.clone(),
                crate::principal::AgentKind::Mcp,
                vec![GrantScope::View],
            ));
            let r = create_upload(&w.app, &viewer, &mesh("a.stl")).await;
            assert_eq!(r.unwrap_err().code(), "scope_missing");

            // Revoked between the URL and the bytes: nothing is stored.
            let agent = assistant(&w.app).await;
            let up = create_upload(&w.app, &agent, &mesh("a.stl")).await.unwrap();
            let Principal::Agent(a) = &agent else {
                unreachable!()
            };
            let mut revoke = Map::new();
            revoke.insert("revoked".into(), serde_json::Value::Bool(true));
            crate::grants::change(&w.app.db, &person, a.agent_id(), &revoke)
                .await
                .unwrap();
            let r = receive_upload(
                &w.app,
                peer(LOOPBACK),
                &token(&up.url),
                None,
                Bytes::from("x"),
            )
            .await;
            assert_eq!(r.unwrap_err().code(), "scope_missing");
            let mut tx = w.app.db.read().await.unwrap();
            let n: (i64,) = sqlx::query_as("SELECT count(*) FROM files")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            assert_eq!(n.0, 0);
        }

        #[tokio::test]
        async fn pending_uploads_are_bounded() {
            let w = world().await;
            let agent = assistant(&w.app).await;
            let first = create_upload(&w.app, &agent, &mesh("0.stl")).await.unwrap();
            for i in 0..MAX_PENDING_UPLOADS {
                w.clock.advance(1);
                create_upload(&w.app, &agent, &mesh(&format!("{i}.stl")))
                    .await
                    .unwrap();
            }
            assert!(w.app.files.uploads.lock().unwrap().len() <= MAX_PENDING_UPLOADS);
            let r = receive_upload(
                &w.app,
                peer(LOOPBACK),
                &token(&first.url),
                None,
                Bytes::new(),
            )
            .await;
            assert_eq!(r.unwrap_err().code(), "invalid_upload", "oldest dropped");
        }
    }

    #[test]
    fn paths_are_file_ids_only() {
        let dir = std::env::temp_dir().join("refab-files-paths");
        let store = FileStore::new(&dir, "http://127.0.0.1:1").unwrap();
        assert!(store.path(&ids::new_id("fil")).is_ok());
        assert!(store.path("../etc/passwd").is_err());
        assert!(store.path("fil_..").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
