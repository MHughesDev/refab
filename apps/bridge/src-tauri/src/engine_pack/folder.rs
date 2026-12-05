//! `<install>\engines\`: the installed pack (`alicevision\`), the record of
//! which release file it came from (`alicevision\refab-pack.json`), and the
//! moves. The new pack is staged beside the old one on the same disk, so
//! each move is a rename: an add is one rename; an update renames the old
//! pack aside, then the new one into place, and puts the old one back if
//! that fails. The folder is the old pack, the new one or none, never a mix.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{BuiltIn, PackError, random_hex};

/// The installed pack's folder name.
pub const PACK_DIR: &str = "alicevision";

/// The record the tray writes into a pack it added.
pub const RECORD: &str = "refab-pack.json";

/// Names of the tray's own temporary entries in `engines\`.
const TEMP_PREFIXES: &[&str] = &[".download-", ".staging-", ".old-"];

/// Which release file a pack came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The release file's name.
    pub file: String,
    /// Its size.
    pub size: u64,
    /// Its SHA-256.
    pub sha256: String,
}

/// The installed pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// `engine.json`'s version (`unknown` when it does not read).
    pub version: String,
    /// The SHA-256 of the release file it came from, when the tray added it.
    pub sha256: Option<String>,
}

/// A rename, as the moves make it (a test makes it fail).
pub type Rename<'a> = dyn FnMut(&Path, &Path) -> io::Result<()> + 'a;

/// [`fs::rename`].
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// `<install>\engines\`.
#[derive(Clone, Debug)]
pub struct EnginesDir {
    root: PathBuf,
}

/// Write the record of `built_in` into the staged pack `dir`.
pub fn write_record(dir: &Path, built_in: &BuiltIn) -> Result<(), PackError> {
    let record = Record {
        file: built_in.file.clone(),
        size: built_in.size,
        sha256: built_in.sha256.clone(),
    };
    let text = serde_json::to_vec_pretty(&record).expect("the record serialises");
    fs::write(dir.join(RECORD), text)
        .map_err(|e| PackError::io("cannot write the pack's record", &e))
}

impl EnginesDir {
    /// The engines folder of the install in `install_dir`.
    pub fn new(install_dir: &Path) -> EnginesDir {
        EnginesDir {
            root: install_dir.join("engines"),
        }
    }

    /// `<install>\engines\`.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<install>\engines\alicevision\`.
    pub fn live(&self) -> PathBuf {
        self.root.join(PACK_DIR)
    }

    /// A new, unused path in `engines\` named `<prefix><random><suffix>`.
    pub fn fresh(&self, prefix: &str, suffix: &str) -> PathBuf {
        self.root.join(format!("{prefix}{}{suffix}", random_hex()))
    }

    /// The installed pack, if `alicevision\` is a folder with `engine.json`.
    pub fn installed(&self) -> Option<Installed> {
        let live = self.live();
        let meta = fs::symlink_metadata(&live).ok()?;
        if !meta.is_dir() {
            return None;
        }
        let text = fs::read_to_string(live.join("engine.json")).ok()?;
        let version = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("version").and_then(|v| v.as_str()).map(str::to_owned))
            .filter(|v| super::check::version_ok(v))
            .unwrap_or_else(|| "unknown".into());
        let sha256 = fs::read(live.join(RECORD))
            .ok()
            .and_then(|b| serde_json::from_slice::<Record>(&b).ok())
            .map(|r| r.sha256);
        Some(Installed { version, sha256 })
    }

    /// Remove what an earlier action left: downloads, staging folders and
    /// old packs. Never the installed pack.
    pub fn clean_leftovers(&self) -> Result<(), PackError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(PackError::io("cannot read the engines folder", &e)),
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !TEMP_PREFIXES.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            let path = entry.path();
            let removed = match entry.file_type() {
                Ok(t) if t.is_dir() => fs::remove_dir_all(&path),
                _ => fs::remove_file(&path),
            };
            if let Err(e) = removed {
                tracing::warn!(error = %e, "cannot remove a leftover in the engines folder");
            }
        }
        Ok(())
    }

    /// Move the staged pack into place as `alicevision\`. Returns the old
    /// pack's folder (renamed aside) for the caller to delete once the
    /// server read the new one. On `Err` nothing changed: the old pack is
    /// in place, or there was none.
    pub fn put_in_place(
        &self,
        staging: &Path,
        rename: &mut Rename<'_>,
    ) -> Result<Option<PathBuf>, PackError> {
        let live = self.live();
        let failed = |e: io::Error| PackError::io("cannot move the scan engine into place", &e);
        if fs::symlink_metadata(&live).is_err() {
            rename(staging, &live).map_err(failed)?;
            return Ok(None);
        }
        let old = self.fresh(".old-", "");
        rename(&live, &old).map_err(failed)?;
        if let Err(e) = rename(staging, &live) {
            if let Err(back) = rename(&old, &live) {
                tracing::error!(error = %back, "cannot put the old scan engine back");
            }
            return Err(failed(e));
        }
        Ok(Some(old))
    }

    /// Take `alicevision\` out of place (renamed aside) for the caller to
    /// delete. `None` when there was none.
    pub fn take_out(&self) -> Result<Option<PathBuf>, PackError> {
        let live = self.live();
        if fs::symlink_metadata(&live).is_err() {
            return Ok(None);
        }
        let old = self.fresh(".old-", "");
        fs::rename(&live, &old).map_err(|e| PackError::io("cannot remove the scan engine", &e))?;
        Ok(Some(old))
    }
}
