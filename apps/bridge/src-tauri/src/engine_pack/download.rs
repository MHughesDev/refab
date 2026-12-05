//! The download of the engine pack's release file: the size checked before
//! the body is read, the SHA-256 computed while it streams, and the file
//! removed unless both match. Nothing is opened that does not match.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::{BuiltIn, PackError, hex};

/// A stall this long ends the download.
pub const STALL: Duration = Duration::from_secs(60);

fn mismatch() -> PackError {
    PackError::new(
        "mismatch",
        "The download did not match the scan engine this version of Refab expects, so nothing was added.",
    )
}

fn no_answer(e: &reqwest::Error) -> PackError {
    let why = if e.is_redirect() {
        "it pointed somewhere other than GitHub".to_owned()
    } else if e.is_timeout() {
        "it stopped answering".to_owned()
    } else {
        innermost(e)
    };
    PackError::new(
        "unreachable",
        format!("Refab could not reach GitHub: {why}."),
    )
}

/// The innermost cause: it says the most (a refused connection, a
/// certificate).
fn innermost(e: &reqwest::Error) -> String {
    let mut text = String::new();
    let mut source: Option<&dyn std::error::Error> = Some(e);
    while let Some(e) = source {
        text = e.to_string();
        source = e.source();
    }
    text
}

/// Download `url` into `dest` (a new file) and check it against
/// `expected`: the answer's length (when given) and every byte counted
/// against the size, the SHA-256 at the end. `done` counts the bytes as
/// they arrive. On any failure `dest` is removed.
pub async fn download(
    client: &reqwest::Client,
    url: &str,
    expected: &BuiltIn,
    dest: &Path,
    done: &AtomicU64,
) -> Result<(), PackError> {
    let result = fetch(client, url, expected, dest, done).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(dest).await;
    }
    result
}

async fn fetch(
    client: &reqwest::Client,
    url: &str,
    expected: &BuiltIn,
    dest: &Path,
    done: &AtomicU64,
) -> Result<(), PackError> {
    let mut response = client.get(url).send().await.map_err(|e| no_answer(&e))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(PackError::new(
            "unreachable",
            "This version's release on GitHub has no scan engine file.",
        ));
    }
    if !status.is_success() {
        return Err(PackError::new(
            "unreachable",
            format!(
                "GitHub answered {} for the scan engine's file.",
                status.as_u16()
            ),
        ));
    }
    // The size before the body.
    if response
        .content_length()
        .is_some_and(|len| len != expected.size)
    {
        return Err(mismatch());
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .await
        .map_err(|e| PackError::io("cannot write the download", &e))?;
    let mut hasher = Sha256::new();
    let mut count: u64 = 0;
    loop {
        let chunk = match tokio::time::timeout(STALL, response.chunk()).await {
            Err(_) => {
                return Err(PackError::new(
                    "unreachable",
                    "Refab could not reach GitHub: the download stopped.",
                ));
            }
            Ok(Err(e)) => return Err(no_answer(&e)),
            Ok(Ok(None)) => break,
            Ok(Ok(Some(chunk))) => chunk,
        };
        count += chunk.len() as u64;
        if count > expected.size {
            return Err(mismatch());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| PackError::io("cannot write the download", &e))?;
        done.store(count, Ordering::Relaxed);
    }
    file.flush()
        .await
        .map_err(|e| PackError::io("cannot write the download", &e))?;
    file.sync_all()
        .await
        .map_err(|e| PackError::io("cannot write the download", &e))?;
    drop(file);
    if count != expected.size || hex(&hasher.finalize()) != expected.sha256 {
        return Err(mismatch());
    }
    Ok(())
}
