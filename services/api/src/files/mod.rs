//! Files: presigned upload and download URLs over `object_store`
//! (ADR-0025). File bytes never pass through the API in production: clients
//! PUT to and GET from object storage (Cloudflare R2 through the S3 API).
//!
//! In development the store is the local filesystem, which cannot presign,
//! so the API stands in for it: it issues URLs to its own
//! `/v1/local-objects/…` route signed with HMAC-SHA256 under a key made at
//! start, with the method, object key and expiry bound into the signature.
//!
//! A presigned URL grants access on its own: it is a [`Secret`], returned to
//! the caller once and never logged.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use hmac::{Hmac, KeyInit, Mac};
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::local::LocalFileSystem;
use object_store::path::Path;
use object_store::signer::Signer;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};
use refab_config::GrantScope;
use refab_protocol::{Secret, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::Principal;
use crate::error::ServiceError;
use crate::ids;
use crate::state::AppState;

/// How long an upload or download URL is valid.
pub const URL_LIFETIME: Duration = Duration::from_secs(15 * 60);

/// The largest object the local store accepts.
pub const LOCAL_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Upload or download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// PUT the bytes.
    Upload,
    /// GET the bytes.
    Download,
}

impl Access {
    fn method(self) -> &'static str {
        match self {
            Access::Upload => "PUT",
            Access::Download => "GET",
        }
    }
}

/// Object storage.
pub enum FileStore {
    /// The local filesystem, with the API's own signed URLs.
    Local {
        /// The store.
        store: LocalFileSystem,
        /// The API's public base URL.
        public_url: String,
        /// HMAC key for local URLs (random per process).
        key: [u8; 32],
    },
    /// S3 (R2), which presigns its own URLs.
    S3 {
        /// The store.
        store: AmazonS3,
    },
}

type HmacSha256 = Hmac<Sha256>;

impl FileStore {
    /// A local store rooted at `dir` (created if missing).
    pub fn local(dir: &str, public_url: &str) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {dir}: {e}"))?;
        let store = LocalFileSystem::new_with_prefix(dir).map_err(|e| e.to_string())?;
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| e.to_string())?;
        Ok(FileStore::Local {
            store,
            public_url: public_url.trim_end_matches('/').to_owned(),
            key,
        })
    }

    /// An S3 store from the `AWS_*` environment (`AmazonS3Builder::from_env`).
    pub fn s3_from_env() -> Result<Self, String> {
        Self::s3(AmazonS3Builder::from_env())
    }

    /// An S3 store from explicit settings. Its HTTPS client uses rustls with
    /// the ring provider, installed here if nothing has installed one yet.
    pub fn s3(builder: AmazonS3Builder) -> Result<Self, String> {
        crate::install_crypto_provider();
        Ok(FileStore::S3 {
            store: builder.build().map_err(|e| e.to_string())?,
        })
    }

    fn store(&self) -> &dyn ObjectStore {
        match self {
            FileStore::Local { store, .. } => store,
            FileStore::S3 { store } => store,
        }
    }

    /// Is this the local store?
    pub fn is_local(&self) -> bool {
        matches!(self, FileStore::Local { .. })
    }

    /// A URL that lets its holder upload or download `key` until `expires`.
    pub async fn presign(
        &self,
        access: Access,
        key: &str,
        now: Timestamp,
    ) -> Result<(Secret, Timestamp), ServiceError> {
        let expires = now
            .checked_add_seconds(URL_LIFETIME.as_secs() as i64)
            .ok_or_else(|| ServiceError::internal("time out of range"))?;
        let url = match self {
            FileStore::Local {
                public_url,
                key: hkey,
                ..
            } => {
                let sig = local_signature(hkey, access.method(), key, expires.unix_seconds());
                format!(
                    "{public_url}/v1/local-objects/{key}?exp={}&sig={sig}",
                    expires.unix_seconds()
                )
            }
            FileStore::S3 { store } => {
                let method = match access {
                    Access::Upload => axum::http::Method::PUT,
                    Access::Download => axum::http::Method::GET,
                };
                store
                    .signed_url(method, &Path::from(key), URL_LIFETIME)
                    .await
                    .map_err(|e| ServiceError::Unavailable(format!("object storage: {e}")))?
                    .to_string()
            }
        };
        Ok((Secret::new(url), expires))
    }

    /// Check a local URL's signature and expiry.
    pub fn verify_local(
        &self,
        method: &str,
        key: &str,
        exp: i64,
        sig: &str,
        now: Timestamp,
    ) -> bool {
        let FileStore::Local { key: hkey, .. } = self else {
            return false;
        };
        if now.unix_seconds() >= exp {
            return false;
        }
        let Some(sig) = from_hex(sig) else {
            return false;
        };
        let mut mac = HmacSha256::new_from_slice(hkey).expect("any key length works");
        mac.update(signed_message(method, key, exp).as_bytes());
        mac.verify_slice(&sig).is_ok()
    }

    /// Store bytes (local store only).
    pub async fn put(&self, key: &str, bytes: Bytes) -> Result<(), ServiceError> {
        self.store()
            .put(&Path::from(key), PutPayload::from(bytes))
            .await
            .map(|_| ())
            .map_err(|e| ServiceError::Unavailable(format!("object storage: {e}")))
    }

    /// Read bytes (local store only).
    pub async fn get(&self, key: &str) -> Result<Bytes, ServiceError> {
        let got = self
            .store()
            .get(&Path::from(key))
            .await
            .map_err(map_store_error)?;
        got.bytes().await.map_err(map_store_error)
    }

    /// The size of a stored object.
    pub async fn size(&self, key: &str) -> Result<u64, ServiceError> {
        self.store()
            .head(&Path::from(key))
            .await
            .map(|m| m.size)
            .map_err(map_store_error)
    }
}

fn map_store_error(e: object_store::Error) -> ServiceError {
    match e {
        object_store::Error::NotFound { .. } => ServiceError::NotFound("object"),
        other => ServiceError::Unavailable(format!("object storage: {other}")),
    }
}

fn signed_message(method: &str, key: &str, exp: i64) -> String {
    format!("refab-local-object\n{method}\n{key}\n{exp}")
}

fn local_signature(hkey: &[u8; 32], method: &str, key: &str, exp: i64) -> String {
    let mut mac = HmacSha256::new_from_slice(hkey).expect("any key length works");
    mac.update(signed_message(method, key, exp).as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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

/// Is `key` an object key this API made (`acc_…/fil_…`)?
pub fn valid_key(key: &str) -> bool {
    key.split_once('/')
        .is_some_and(|(a, f)| ids::is_id(a, "acc") && ids::is_id(f, "fil"))
}

/// What a file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// A photo for a scan.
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

/// A request for an upload URL.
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

/// An upload or download URL. Serialized once to the caller; never logged.
#[derive(Clone, Debug, Serialize)]
pub struct FileUrl {
    /// `fil_…`.
    pub file_id: String,
    /// The presigned URL.
    pub url: Secret,
    /// The HTTP method to use with it.
    pub method: &'static str,
    /// When it stops working, Unix seconds.
    pub expires_at: i64,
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
    /// `pending` until the upload is confirmed, then `uploaded`.
    pub status: String,
    /// Its size, once uploaded.
    pub size_bytes: Option<i64>,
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

/// Create a file and an upload URL for it.
pub async fn create_upload(
    app: &AppState,
    principal: &Principal,
    req: &NewFile,
) -> Result<FileUrl, ServiceError> {
    require(principal, GrantScope::Design)?;
    let name = req.name.trim();
    if !(1..=255).contains(&name.chars().count()) {
        return Err(ServiceError::BadRequest(
            "name must be 1 to 255 characters".into(),
        ));
    }
    let account = principal.account_id();
    let file_id = ids::new_id("fil");
    let key = format!("{account}/{file_id}");
    let actor = ActorRef::from(principal);
    let mut tx = app.db.tenant(account).await?;
    sqlx::query(
        "INSERT INTO files (account_id, file_id, kind, name, content_type, object_key, status, created_by_kind, created_by_id)
         VALUES ($1, $2, $3, $4, $5, $6, 'pending', $7, $8)",
    )
    .bind(account.as_str())
    .bind(&file_id)
    .bind(req.kind.as_str())
    .bind(name)
    .bind(req.content_type.as_deref())
    .bind(&key)
    .bind(actor.kind)
    .bind(actor.id.as_deref())
    .execute(&mut *tx)
    .await?;
    let (url, expires) = app
        .files
        .presign(Access::Upload, &key, app.clock.now())
        .await?;
    activity::record(
        &mut tx,
        account,
        Entry::new(actor, "file.upload_url_issued", Outcome::Ok)
            .subject(&file_id)
            .detail(json!({"kind": req.kind})),
    )
    .await?;
    tx.commit().await?;
    Ok(FileUrl {
        file_id,
        url,
        method: "PUT",
        expires_at: expires.unix_seconds(),
    })
}

type FileRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    Option<i64>,
    String,
);

async fn load(tx: &mut crate::db::Tx, file_id: &str) -> Result<(FileRecord, String), ServiceError> {
    let row: Option<FileRow> = sqlx::query_as(
        "SELECT file_id, kind, name, content_type, status, size_bytes, object_key
         FROM files WHERE file_id = $1 AND status <> 'deleted'",
    )
    .bind(file_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (file_id, kind, name, content_type, status, size_bytes, key) =
        row.ok_or(ServiceError::NotFound("file"))?;
    Ok((
        FileRecord {
            file_id,
            kind,
            name,
            content_type,
            status,
            size_bytes,
        },
        key,
    ))
}

/// Confirm an upload: the object must exist; its size is recorded.
pub async fn complete_upload(
    app: &AppState,
    principal: &Principal,
    file_id: &str,
) -> Result<FileRecord, ServiceError> {
    require(principal, GrantScope::Design)?;
    let account = principal.account_id();
    let mut tx = app.db.tenant(account).await?;
    let (mut record, key) = load(&mut tx, file_id).await?;
    let size = app.files.size(&key).await.map_err(|e| match e {
        ServiceError::NotFound(_) => ServiceError::Conflict {
            code: "not_uploaded",
            message: "nothing has been uploaded to this file yet".into(),
        },
        other => other,
    })?;
    sqlx::query("UPDATE files SET status = 'uploaded', size_bytes = $2, uploaded_at = now() WHERE file_id = $1")
        .bind(file_id)
        .bind(size as i64)
        .execute(&mut *tx)
        .await?;
    activity::record(
        &mut tx,
        account,
        Entry::new(ActorRef::from(principal), "file.uploaded", Outcome::Ok)
            .subject(file_id)
            .detail(json!({"size_bytes": size})),
    )
    .await?;
    tx.commit().await?;
    record.status = "uploaded".into();
    record.size_bytes = Some(size as i64);
    Ok(record)
}

/// A file's metadata.
pub async fn get_file(
    app: &AppState,
    principal: &Principal,
    file_id: &str,
) -> Result<FileRecord, ServiceError> {
    require(principal, GrantScope::View)?;
    let mut tx = app.db.tenant(principal.account_id()).await?;
    let (record, _) = load(&mut tx, file_id).await?;
    tx.commit().await?;
    Ok(record)
}

/// A download URL for an uploaded file.
pub async fn download_url(
    app: &AppState,
    principal: &Principal,
    file_id: &str,
) -> Result<FileUrl, ServiceError> {
    require(principal, GrantScope::View)?;
    let account = principal.account_id();
    let mut tx = app.db.tenant(account).await?;
    let (record, key) = load(&mut tx, file_id).await?;
    if record.status != "uploaded" {
        return Err(ServiceError::Conflict {
            code: "not_uploaded",
            message: "the file has not been uploaded".into(),
        });
    }
    let (url, expires) = app
        .files
        .presign(Access::Download, &key, app.clock.now())
        .await?;
    activity::record(
        &mut tx,
        account,
        Entry::new(
            ActorRef::from(principal),
            "file.download_url_issued",
            Outcome::Ok,
        )
        .subject(file_id),
    )
    .await?;
    tx.commit().await?;
    Ok(FileUrl {
        file_id: record.file_id,
        url,
        method: "GET",
        expires_at: expires.unix_seconds(),
    })
}

/// Shared handle.
pub type Files = Arc<FileStore>;

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> Timestamp {
        Timestamp::from_unix_seconds(1_800_000_000).unwrap()
    }

    #[test]
    fn local_signature_binds_method_key_and_expiry() {
        let dir = std::env::temp_dir().join(format!("refab-files-test-{}", ids::ulid()));
        let store = FileStore::local(dir.to_str().unwrap(), "http://127.0.0.1:1").unwrap();
        let FileStore::Local { key: hkey, .. } = &store else {
            unreachable!()
        };
        let k = format!("{}/{}", ids::new_id("acc"), ids::new_id("fil"));
        let exp = now().unix_seconds() + 60;
        let sig = local_signature(hkey, "PUT", &k, exp);
        assert!(store.verify_local("PUT", &k, exp, &sig, now()));
        assert!(
            !store.verify_local("GET", &k, exp, &sig, now()),
            "method is bound"
        );
        assert!(
            !store.verify_local("PUT", &k, exp + 1, &sig, now()),
            "expiry is bound"
        );
        let other = format!("{}/{}", ids::new_id("acc"), ids::new_id("fil"));
        assert!(
            !store.verify_local("PUT", &other, exp, &sig, now()),
            "key is bound"
        );
        let late = now().checked_add_seconds(61).unwrap();
        assert!(!store.verify_local("PUT", &k, exp, &sig, late), "expired");
        assert!(!store.verify_local("PUT", &k, exp, "zz", now()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn s3_presigns_without_network() {
        let store = FileStore::s3(
            AmazonS3Builder::new()
                .with_endpoint("https://0123456789abcdef.r2.cloudflarestorage.com")
                .with_region("auto")
                .with_bucket_name("refab-test")
                .with_access_key_id("AKIDTEST")
                .with_secret_access_key("test-secret-key"),
        )
        .unwrap();
        let key = format!("{}/{}", ids::new_id("acc"), ids::new_id("fil"));
        let (url, _) = store.presign(Access::Upload, &key, now()).await.unwrap();
        let url = url.expose();
        assert!(
            url.starts_with("https://0123456789abcdef.r2.cloudflarestorage.com/refab-test/"),
            "{url}"
        );
        assert!(url.contains("X-Amz-Signature="));
        assert!(url.contains("X-Amz-Expires=900"));
        assert!(!url.contains("test-secret-key"));
    }

    #[test]
    fn keys_are_account_and_file() {
        assert!(valid_key(&format!(
            "{}/{}",
            ids::new_id("acc"),
            ids::new_id("fil")
        )));
        assert!(!valid_key("../etc/passwd"));
        assert!(!valid_key(&format!("{}/../x", ids::new_id("acc"))));
    }
}
