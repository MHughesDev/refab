//! The engine pack's zip into a staging folder. Every header is checked
//! before anything is written: plain files only (no link, no encryption,
//! Stored or Deflated), relative names of plain segments (no `..`, no
//! drive letter, no `\`), no duplicate or overlapping entries, at most
//! [`Limits::entries`]. The unpacked bytes are counted as they are written,
//! not taken from the headers, against [`Limits::bytes`].

use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::Path;

use zip::{CompressionMethod, ZipArchive};

use super::PackError;

/// What one pack may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Entries.
    pub entries: usize,
    /// Bytes once unpacked.
    pub bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            entries: 20_000,
            bytes: 16 * 1024 * 1024 * 1024,
        }
    }
}

fn bad(why: &str) -> PackError {
    PackError::new(
        "bad_pack",
        format!("The scan engine's file is not one Refab adds: {why}"),
    )
}

/// A name the pack may hold: relative, `/`-separated plain segments, none
/// a name Windows keeps for a device or ending in `.` or a space.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 512
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.chars().any(char::is_control)
        && name.split('/').all(segment_ok)
}

fn segment_ok(s: &str) -> bool {
    const DEVICES: &[&str] = &[
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let stem = s.split('.').next().unwrap_or(s).to_ascii_lowercase();
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.ends_with('.')
        && !s.ends_with(' ')
        && !s.contains(['<', '>', '"', '|', '?', '*'])
        && !DEVICES.contains(&stem.as_str())
}

fn plain_file<R: Read>(e: &zip::read::ZipFile<'_, R>) -> bool {
    const S_IFMT: u32 = 0o170_000;
    const S_IFREG: u32 = 0o100_000;
    !e.is_dir()
        && !e.is_symlink()
        && e.unix_mode()
            .is_none_or(|m| m & S_IFMT == 0 || m & S_IFMT == S_IFREG)
}

/// Unpack `archive` into `dest`, which must not exist yet. On a failure
/// `dest` may hold part of the pack: the caller removes it.
pub fn unpack(archive: &Path, dest: &Path, limits: Limits) -> Result<(), PackError> {
    let file =
        fs::File::open(archive).map_err(|e| PackError::io("cannot open the download", &e))?;
    let mut zip = ZipArchive::new(BufReader::new(file)).map_err(|_| bad("it is not a zip."))?;
    if zip.is_empty() {
        return Err(bad("it is empty."));
    }
    if zip.len() > limits.entries {
        return Err(bad("it has too many entries."));
    }
    if zip.has_duplicate_names() {
        return Err(bad("an entry appears twice."));
    }
    if zip
        .has_overlapping_files()
        .map_err(|_| bad("its entries could not be read."))?
    {
        return Err(bad("its entries overlap."));
    }
    let mut names = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let e = zip
            .by_index_raw(i)
            .map_err(|_| bad("an entry could not be read."))?;
        let name = std::str::from_utf8(e.name_raw())
            .map_err(|_| bad("an entry's name is not UTF-8."))?
            .to_owned();
        if !name_ok(&name) {
            return Err(bad("an entry's name leaves its folder."));
        }
        if !plain_file(&e) {
            return Err(bad("an entry is a folder or a link, not a plain file."));
        }
        if e.encrypted() {
            return Err(bad("an entry is encrypted."));
        }
        if !matches!(
            e.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err(bad("an entry is packed in a way Refab does not read."));
        }
        names.push(name);
    }
    fs::create_dir(dest).map_err(|e| PackError::io("cannot make the staging folder", &e))?;
    let mut left = limits.bytes;
    for (i, name) in names.iter().enumerate() {
        let mut entry = zip
            .by_index(i)
            .map_err(|_| bad("an entry could not be read."))?;
        let mut path = dest.to_owned();
        for segment in name.split('/') {
            path.push(segment);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| PackError::io("cannot make a folder in the staging folder", &e))?;
        }
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| PackError::io("cannot write the scan engine's files", &e))?;
        let written = io::copy(&mut (&mut entry).take(left + 1), &mut out).map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidData {
                bad("an entry is damaged.")
            } else {
                PackError::io("cannot write the scan engine's files", &e)
            }
        })?;
        if written > left {
            return Err(bad("it unpacks to more than Refab allows."));
        }
        left -= written;
        out.flush()
            .map_err(|e| PackError::io("cannot write the scan engine's files", &e))?;
    }
    Ok(())
}
