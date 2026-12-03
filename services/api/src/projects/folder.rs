//! A project's folder on disk: `files/projects/<project_id>/` (projects
//! spec, "The project folder"). Every path here is made by the server from
//! a checked manifest path ([`super::manifest::check_path`]); nothing a
//! person or an agent typed is ever joined to a path unchecked.
//!
//! The files store serves a file by its ID from `files/<file_id>`
//! (`crate::files`). A file in a project is kept at its project path and
//! hard-linked there too (the same bytes, no copy), so
//! `GET /v1/files/{file_id}/content` and the bridge's download serve it as
//! before. Where the file system cannot link, it is copied.
//!
//! Everything here is blocking file I/O: callers run it with
//! `tokio::task::spawn_blocking`.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::manifest::{MAX_MANIFEST_BYTES, Manifest};
use crate::ids;

/// The manifest's file name.
pub const MANIFEST: &str = "project.json";
/// The manifest while it is being written.
const MANIFEST_TMP: &str = "project.json.tmp";
/// Where imports are checked and deleted projects wait to be removed. Its
/// name is not a project ID, so the index never reads it.
pub const STAGING: &str = ".staging";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 of `bytes`, lower-case hex.
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The projects folder, given the files folder.
pub fn root(files_dir: &Path) -> PathBuf {
    files_dir.join("projects")
}

/// A new, empty folder under the staging folder.
pub fn staging_dir(root: &Path) -> io::Result<PathBuf> {
    let dir = root.join(STAGING).join(ids::ulid());
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// `dir` joined with a checked, `/`-separated project path.
pub fn join(dir: &Path, path: &str) -> PathBuf {
    path.split('/').fold(dir.to_owned(), |p, part| p.join(part))
}

/// Write the manifest: to `project.json.tmp`, flushed to disk, then renamed
/// over `project.json`, so a reader sees the old manifest or the new one,
/// never half of one. Returns its SHA-256 and size.
pub fn write_manifest(dir: &Path, manifest: &Manifest) -> io::Result<(String, u64)> {
    let bytes = manifest.to_bytes();
    let tmp = dir.join(MANIFEST_TMP);
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, dir.join(MANIFEST))?;
    Ok((sha256(&bytes), bytes.len() as u64))
}

/// Read `project.json`, refusing a link or one over the size limit.
pub fn read_manifest(dir: &Path) -> io::Result<Vec<u8>> {
    let path = dir.join(MANIFEST);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.file_type().is_file() {
        return Err(io::Error::other("project.json is not a plain file"));
    }
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(io::Error::other("project.json is larger than 32 MiB"));
    }
    fs::read(path)
}

/// Is every part of `path` under `dir` a plain folder, and the last a plain
/// file (no symbolic link or junction anywhere)? A link in a project folder
/// could make the server read, hash and serve a file from elsewhere on the
/// PC, so a folder holding one is never read.
pub fn plain_file(dir: &Path, path: &str) -> io::Result<fs::Metadata> {
    let parts: Vec<&str> = path.split('/').collect();
    let mut at = dir.to_owned();
    for (i, part) in parts.iter().enumerate() {
        at.push(part);
        let meta = fs::symlink_metadata(&at)?;
        let last = i + 1 == parts.len();
        let ok = if last {
            meta.file_type().is_file()
        } else {
            meta.file_type().is_dir()
        };
        if !ok {
            return Err(io::Error::other("not a plain file in a plain folder"));
        }
        if last {
            return Ok(meta);
        }
    }
    Err(io::Error::other("empty path"))
}

/// The size and SHA-256 of what `reader` yields.
pub fn hash_reader(mut reader: impl Read) -> io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hex(&hasher.finalize())))
}

/// The size and SHA-256 of a file.
pub fn hash_file(path: &Path) -> io::Result<(u64, String)> {
    hash_reader(fs::File::open(path)?)
}

/// Make `to` hold the same bytes as `from`: a hard link, or a copy where
/// the file system has none. `to` must not exist.
pub fn link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::hard_link(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => fs::copy(from, to).map(|_| ()),
    }
}

/// Make the files store's `files/<file_id>` serve the project file at
/// `project_path`: left alone if it already holds these bytes, else
/// replaced by a link to the project file.
pub fn link_into_store(
    files_dir: &Path,
    file_id: &str,
    project_path: &Path,
    sha256: &str,
) -> io::Result<()> {
    if !ids::is_id(file_id, "fil") {
        return Err(io::Error::other("not a file ID"));
    }
    let store = files_dir.join(file_id);
    match fs::symlink_metadata(&store) {
        Ok(meta) if meta.file_type().is_file() => {
            if hash_file(&store)?.1 == sha256 {
                return Ok(());
            }
            fs::remove_file(&store)?;
        }
        Ok(_) => return Err(io::Error::other("the files store holds something odd")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    link_or_copy(project_path, &store)
}

/// Remove a file's bytes from the files store (best effort).
pub fn remove_from_store(files_dir: &Path, file_id: &str) {
    if ids::is_id(file_id, "fil") {
        let _ = fs::remove_file(files_dir.join(file_id));
    }
}
