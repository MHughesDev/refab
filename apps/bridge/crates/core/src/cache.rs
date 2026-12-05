//! The job cache (architecture part `config-cache`, with the local
//! settings): `job.prepare` downloads the G-code into a folder on the PC and
//! checks its size and SHA-256 before the job counts as prepared. USB prints
//! stream from here, so a print continues while the server is unreachable
//! (safety policy, "After-print and failure behavior"; architecture "Outage
//! mid-print").
//!
//! The file is written to `<name>.part` and renamed into place only once its
//! size and hash match; a mismatch deletes it. The download URL is a secret
//! (presigned): it is never logged, and errors never contain it. Before a
//! download, the oldest files not in use are removed to keep the folder
//! under `bridge.job_cache.max_size_gb`.

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use refab_protocol::{JobId, Secret, Sha256Hex};
use sha2::{Digest, Sha256};

use crate::blocking::blocking;

/// The default cache size (`bridge.job_cache.max_size_gb` = 5).
pub const DEFAULT_MAX_BYTES: u64 = 5 * GIB;
const GIB: u64 = 1024 * 1024 * 1024;

/// Why a download failed. Never holds the URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadError {
    /// The URL is not `https` (or `http` to a loopback address), or does not
    /// parse.
    BadUrl,
    /// The server answered with this HTTP status.
    Status(u16),
    /// The connection failed.
    Network(String),
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DownloadError::BadUrl => f.write_str("the download URL is not allowed"),
            DownloadError::Status(s) => write!(f, "the server answered HTTP {s}"),
            DownloadError::Network(e) => write!(f, "network error: {e}"),
        }
    }
}

/// A download, chunk by chunk.
pub type ChunkStream = BoxStream<'static, Result<Vec<u8>, DownloadError>>;

/// Fetches a job file. [`HttpDownloader`] in the bridge; tests use a fake.
pub trait Downloader: Send + Sync + 'static {
    /// Start downloading `url`.
    fn get(&self, url: &Secret) -> BoxFuture<'static, Result<ChunkStream, DownloadError>>;
}

/// `https`, or `http` to a loopback address (the local server, ADR-0027);
/// no credentials in the URL.
pub fn check_url(url: &str) -> Result<reqwest::Url, DownloadError> {
    let url = reqwest::Url::parse(url).map_err(|_| DownloadError::BadUrl)?;
    let loopback = url.host_str().is_some_and(|h| {
        let h = h.trim_start_matches('[').trim_end_matches(']');
        h.eq_ignore_ascii_case("localhost") || h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    });
    let scheme_ok = match url.scheme() {
        "https" => true,
        "http" => loopback,
        _ => false,
    };
    if !scheme_ok || url.host().is_none() || !url.username().is_empty() || url.password().is_some()
    {
        return Err(DownloadError::BadUrl);
    }
    Ok(url)
}

/// Downloads over HTTPS with the same TLS set-up as the cloud link.
#[derive(Clone, Debug)]
pub struct HttpDownloader {
    client: reqwest::Client,
}

impl HttpDownloader {
    /// A client: rustls with `ring`, the OS trust store, connect timeout
    /// 30 s, and 60 s without data ends the download.
    pub fn new() -> Result<Self, DownloadError> {
        let tls =
            refab_link::cloud::tls_config().map_err(|e| DownloadError::Network(e.to_string()))?;
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .no_proxy()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| DownloadError::Network(e.without_url().to_string()))?;
        Ok(HttpDownloader { client })
    }
}

impl Downloader for HttpDownloader {
    fn get(&self, url: &Secret) -> BoxFuture<'static, Result<ChunkStream, DownloadError>> {
        let client = self.client.clone();
        let url = check_url(url.expose());
        Box::pin(async move {
            let response = client
                .get(url?)
                .send()
                .await
                .map_err(|e| DownloadError::Network(e.without_url().to_string()))?;
            if !response.status().is_success() {
                return Err(DownloadError::Status(response.status().as_u16()));
            }
            let chunks = futures::stream::unfold(Some(response), |response| async move {
                let mut response = response?;
                match response.chunk().await {
                    Ok(Some(bytes)) => Some((Ok(bytes.to_vec()), Some(response))),
                    Ok(None) => None,
                    Err(e) => Some((
                        Err(DownloadError::Network(e.without_url().to_string())),
                        None,
                    )),
                }
            });
            Ok(chunks.boxed())
        })
    }
}

/// Why a job could not be cached. Never holds the URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheError {
    /// Larger than the whole cache.
    TooLarge {
        /// The job's size.
        size: u64,
        /// The cache's limit.
        max: u64,
    },
    /// The download failed.
    Download(DownloadError),
    /// The file is not `size_bytes` long.
    SizeMismatch {
        /// From `job.prepare`.
        expected: u64,
        /// Downloaded (at least).
        got: u64,
    },
    /// The file's SHA-256 is not the one in `job.prepare`.
    HashMismatch {
        /// From `job.prepare`.
        expected: Sha256Hex,
        /// Of the downloaded file.
        got: Sha256Hex,
    },
    /// The cache folder could not be written.
    Io(String),
}

impl CacheError {
    /// The `result` error code.
    pub fn code(&self) -> &'static str {
        match self {
            CacheError::TooLarge { .. } => "cache_too_small",
            CacheError::Download(_) => "download_failed",
            CacheError::SizeMismatch { .. } => "size_mismatch",
            CacheError::HashMismatch { .. } => "hash_mismatch",
            CacheError::Io(_) => "cache_io",
        }
    }
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CacheError::TooLarge { size, max } => {
                write!(
                    f,
                    "the job ({size} bytes) is larger than the cache ({max} bytes)"
                )
            }
            CacheError::Download(e) => write!(f, "download failed: {e}"),
            CacheError::SizeMismatch { expected, got } => {
                write!(f, "the file is {got} bytes, expected {expected}")
            }
            CacheError::HashMismatch { expected, got } => {
                write!(f, "the file's SHA-256 is {got}, expected {expected}")
            }
            CacheError::Io(e) => write!(f, "cache folder: {e}"),
        }
    }
}

fn io_err(e: io::Error) -> CacheError {
    CacheError::Io(e.to_string())
}

fn hex(digest: &[u8]) -> Sha256Hex {
    let s: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Sha256Hex::parse(&s).expect("a SHA-256 digest is 64 hex characters")
}

/// SHA-256 of a file.
pub fn hash_file(path: &Path) -> io::Result<Sha256Hex> {
    blocking(|| {
        let mut file = fs::File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex(&hasher.finalize()))
    })
}

/// The cache folder.
pub struct JobCache {
    dir: PathBuf,
    downloader: Arc<dyn Downloader>,
    max_bytes: AtomicU64,
    /// `.part` files being written now: eviction leaves them alone (another
    /// job's fetch removing one made that job fail with `cache_io`).
    downloading: std::sync::Mutex<std::collections::HashSet<PathBuf>>,
}

/// Takes a `.part` file off [`JobCache::downloading`] when its fetch ends.
struct Downloading<'a> {
    cache: &'a JobCache,
    part: PathBuf,
}

impl Drop for Downloading<'_> {
    fn drop(&mut self) {
        self.cache
            .downloading
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.part);
    }
}

impl fmt::Debug for JobCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobCache")
            .field("dir", &self.dir)
            .field("max_bytes", &self.max_bytes())
            .finish_non_exhaustive()
    }
}

impl JobCache {
    /// A cache in `dir`, filled by `downloader`, 5 GB until `config.sync`
    /// says otherwise.
    pub fn new(dir: impl Into<PathBuf>, downloader: Arc<dyn Downloader>) -> Self {
        JobCache {
            dir: dir.into(),
            downloader,
            max_bytes: AtomicU64::new(DEFAULT_MAX_BYTES),
            downloading: Default::default(),
        }
    }

    /// The folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The size limit, in bytes.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes.load(Ordering::Relaxed)
    }

    /// Set the limit (`bridge.job_cache.max_size_gb`).
    pub fn set_max_size_gb(&self, gb: u16) {
        self.max_bytes
            .store(u64::from(gb.max(1)) * GIB, Ordering::Relaxed);
    }

    /// Where `job` with hash `sha` is cached.
    pub fn path_for(&self, job: &JobId, sha: &Sha256Hex) -> PathBuf {
        self.dir
            .join(format!("{}-{}.gcode", job.as_str(), sha.as_str()))
    }

    /// Download `job` from `url` unless it is cached already, check its size
    /// and hash, and return its path. `in_use` files are never evicted.
    pub async fn fetch(
        &self,
        job: &JobId,
        url: &Secret,
        sha: &Sha256Hex,
        size: u64,
        in_use: &[PathBuf],
    ) -> Result<PathBuf, CacheError> {
        let max = self.max_bytes();
        if size > max {
            return Err(CacheError::TooLarge { size, max });
        }
        let path = self.path_for(job, sha);
        if path.exists() && hash_file(&path).ok().as_ref() == Some(sha) {
            tracing::debug!(job = %job, "job already cached");
            return Ok(path);
        }
        blocking(|| fs::create_dir_all(&self.dir)).map_err(io_err)?;
        let mut part = path.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let _downloading = self.start_download(&part);
        self.evict(size, in_use);

        let result = self.download(url, &part, sha, size).await;
        match result {
            Ok(()) => {
                blocking(|| fs::rename(&part, &path)).map_err(io_err)?;
                tracing::info!(job = %job, size, "job cached; hash verified");
                Ok(path)
            }
            Err(e) => {
                let _ = blocking(|| fs::remove_file(&part));
                tracing::warn!(job = %job, code = e.code(), "job not cached");
                Err(e)
            }
        }
    }

    async fn download(
        &self,
        url: &Secret,
        part: &Path,
        sha: &Sha256Hex,
        size: u64,
    ) -> Result<(), CacheError> {
        let mut chunks = self
            .downloader
            .get(url)
            .await
            .map_err(CacheError::Download)?;
        let mut file = blocking(|| fs::File::create(part)).map_err(io_err)?;
        let mut hasher = Sha256::new();
        let mut total: u64 = 0;
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(CacheError::Download)?;
            total += chunk.len() as u64;
            if total > size {
                return Err(CacheError::SizeMismatch {
                    expected: size,
                    got: total,
                });
            }
            hasher.update(&chunk);
            blocking(|| file.write_all(&chunk)).map_err(io_err)?;
        }
        blocking(|| file.sync_all()).map_err(io_err)?;
        if total != size {
            return Err(CacheError::SizeMismatch {
                expected: size,
                got: total,
            });
        }
        let got = hex(&hasher.finalize());
        if &got != sha {
            return Err(CacheError::HashMismatch {
                expected: sha.clone(),
                got,
            });
        }
        Ok(())
    }

    fn start_download(&self, part: &Path) -> Downloading<'_> {
        self.downloading
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(part.to_path_buf());
        Downloading {
            cache: self,
            part: part.to_path_buf(),
        }
    }

    /// Remove the oldest cached files (and leftover `.part` files, not those
    /// being written now) until
    /// `incoming` more bytes fit, never one in `keep`.
    fn evict(&self, incoming: u64, keep: &[PathBuf]) {
        let max = self.max_bytes();
        blocking(|| {
            let Ok(entries) = fs::read_dir(&self.dir) else {
                return;
            };
            let mut files = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = entry.metadata() else { continue };
                if !meta.is_file() {
                    continue;
                }
                match path.extension().and_then(|e| e.to_str()) {
                    Some("part") => {
                        let busy = self
                            .downloading
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains(&path);
                        if !busy {
                            let _ = fs::remove_file(&path);
                        }
                    }
                    Some("gcode") => {
                        let modified = meta.modified().ok();
                        files.push((modified, meta.len(), path));
                    }
                    _ => {}
                }
            }
            let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
            files.sort();
            for (_, len, path) in files {
                if total + incoming <= max {
                    break;
                }
                if keep.contains(&path) {
                    continue;
                }
                if fs::remove_file(&path).is_ok() {
                    total -= len;
                }
            }
        });
    }

    /// Remove one cached file (a removed printer's prepared job).
    pub fn remove(&self, path: &Path) {
        if path.starts_with(&self.dir) {
            let _ = blocking(|| fs::remove_file(path));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::*;

    /// Serves fixed bodies by URL, in small chunks.
    #[derive(Default)]
    pub(crate) struct FakeDownloader {
        pub(crate) files: Mutex<BTreeMap<String, Vec<u8>>>,
        pub(crate) requests: Mutex<Vec<String>>,
    }

    impl FakeDownloader {
        pub(crate) fn serve(&self, url: &str, body: &[u8]) {
            self.files
                .lock()
                .unwrap()
                .insert(url.to_owned(), body.to_vec());
        }

        pub(crate) fn requests(&self) -> usize {
            self.requests.lock().unwrap().len()
        }
    }

    impl Downloader for FakeDownloader {
        fn get(&self, url: &Secret) -> BoxFuture<'static, Result<ChunkStream, DownloadError>> {
            self.requests.lock().unwrap().push(url.expose().to_owned());
            let body = self.files.lock().unwrap().get(url.expose()).cloned();
            Box::pin(async move {
                let body = body.ok_or(DownloadError::Status(404))?;
                let chunks: Vec<Result<Vec<u8>, DownloadError>> =
                    body.chunks(7).map(|c| Ok(c.to_vec())).collect();
                Ok(futures::stream::iter(chunks).boxed())
            })
        }
    }

    pub(crate) fn sha(bytes: &[u8]) -> Sha256Hex {
        hex(&Sha256::digest(bytes))
    }

    fn job() -> JobId {
        JobId::parse("job_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    #[tokio::test]
    async fn fetch_checks_size_and_hash() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeDownloader::default());
        let body = b"G28\nG1 X10\n";
        fake.serve("https://files.test/a", body);
        let cache = JobCache::new(dir.path(), fake.clone());
        let url = Secret::new("https://files.test/a");

        let path = cache
            .fetch(&job(), &url, &sha(body), body.len() as u64, &[])
            .await
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), body);
        // Cached already: no second download.
        cache
            .fetch(&job(), &url, &sha(body), body.len() as u64, &[])
            .await
            .unwrap();
        assert_eq!(fake.requests(), 1);

        let other = JobId::parse("job_01JD7X8K3M5N6P7Q8R9S0T1V2X").unwrap();
        let wrong = sha(b"something else");
        let err = cache
            .fetch(&other, &url, &wrong, body.len() as u64, &[])
            .await
            .unwrap_err();
        assert_eq!(err.code(), "hash_mismatch");
        assert!(!cache.path_for(&other, &wrong).exists());

        let err = cache
            .fetch(&other, &url, &sha(body), 3, &[])
            .await
            .unwrap_err();
        assert_eq!(err.code(), "size_mismatch");
        let err = cache
            .fetch(&other, &url, &sha(body), 100, &[])
            .await
            .unwrap_err();
        assert_eq!(err.code(), "size_mismatch");
        let err = cache
            .fetch(
                &other,
                &Secret::new("https://files.test/missing"),
                &sha(body),
                11,
                &[],
            )
            .await
            .unwrap_err();
        assert_eq!(err, CacheError::Download(DownloadError::Status(404)));
        // Nothing half-written is left.
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(names.len(), 1);
    }

    #[tokio::test]
    async fn eviction_keeps_files_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeDownloader::default());
        let cache = JobCache::new(dir.path(), fake.clone());
        cache.max_bytes.store(25, Ordering::Relaxed);
        let mut paths = Vec::new();
        for (i, body) in [b"0123456789", b"abcdefghij", b"ABCDEFGHIJ"]
            .iter()
            .enumerate()
        {
            let url = format!("https://files.test/{i}");
            fake.serve(&url, *body);
            let job = JobId::parse(&format!("job_01JD7X8K3M5N6P7Q8R9S0T1V2{i}")).unwrap();
            let keep = paths.first().cloned().into_iter().collect::<Vec<_>>();
            paths.push(
                cache
                    .fetch(&job, &Secret::new(url), &sha(*body), 10, &keep)
                    .await
                    .unwrap(),
            );
        }
        assert!(paths[0].exists(), "in use: kept");
        assert!(!paths[1].exists(), "oldest not in use: evicted");
        assert!(paths[2].exists());
        assert!(
            cache
                .fetch(&job(), &Secret::new("x"), &sha(b""), 26, &[])
                .await
                .is_err()
        );
    }

    /// Another job's fetch removes leftover `.part` files, never one being
    /// written now.
    #[test]
    fn eviction_keeps_a_part_file_being_written() {
        let dir = tempfile::tempdir().unwrap();
        let cache = JobCache::new(dir.path(), Arc::new(FakeDownloader::default()));
        let busy = dir.path().join("a.gcode.part");
        let stale = dir.path().join("b.gcode.part");
        fs::write(&busy, b"half").unwrap();
        fs::write(&stale, b"left").unwrap();
        let writing = cache.start_download(&busy);
        cache.evict(0, &[]);
        assert!(busy.exists(), "being written: kept");
        assert!(!stale.exists(), "left over: removed");
        drop(writing);
        cache.evict(0, &[]);
        assert!(!busy.exists(), "once its fetch ended: removed");
    }

    #[test]
    fn urls_must_be_https_or_loopback_http() {
        assert!(check_url("https://r2.example/a?sig=1").is_ok());
        assert!(check_url("http://127.0.0.1:8080/files/a").is_ok());
        assert!(check_url("http://localhost/files/a").is_ok());
        assert!(check_url("http://[::1]/files/a").is_ok());
        assert_eq!(
            check_url("http://files.example/a").unwrap_err(),
            DownloadError::BadUrl
        );
        assert!(check_url("https://user:pw@files.example/a").is_err());
        assert!(check_url("file:///etc/passwd").is_err());
        assert!(check_url("not a url").is_err());
    }

    #[test]
    fn errors_never_show_the_url() {
        let e = CacheError::Download(DownloadError::BadUrl);
        assert!(!e.to_string().contains("http"));
    }
}
