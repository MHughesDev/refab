//! The back-up archive (jobs-api spec, "Back-up and restore"): a ZIP
//! (deflate) holding `backup.json`, `refab.db` and `files/<path>`.
//!
//! **Restore is a security boundary.** A back-up file comes from wherever
//! the person kept it, so [`unpack`] reads it as hostile, as a project
//! import does (`crate::projects::archive`): every header is checked before
//! any byte is written (names, kinds, codecs, sizes, ratios, duplicates,
//! overlaps), each file is written only to a path made from a checked name,
//! inside a fresh folder, never over an existing file, reading at most its
//! declared size. The first problem is the answer.
//!
//! Blocking file I/O: callers run it with `tokio::task::spawn_blocking`.

use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::{DB_ENTRY, FILES_PREFIX, FORMAT, MANIFEST, Manifest};

/// The largest `backup.json` read.
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// What [`unpack`] accepts (tests use smaller limits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The archive's size.
    pub archive_bytes: u64,
    /// Its entries.
    pub entries: usize,
    /// Its uncompressed total.
    pub total_bytes: u64,
    /// An entry's size over its compressed size.
    pub ratio: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            archive_bytes: super::MAX_RESTORE_BYTES,
            entries: 1_000_000,
            total_bytes: 64 * 1024 * 1024 * 1024,
            ratio: 200,
        }
    }
}

/// One file of the files folder to back up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Its path under the files folder, `/` between folders.
    pub rel: String,
    /// Where it is.
    pub path: PathBuf,
    /// Its size.
    pub bytes: u64,
}

/// Windows device names, which no segment may be (with any extension).
const DEVICES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A path under `files/` as a back-up may hold it: segments of letters,
/// digits, `.`, `_`, `-` and spaces, each 1–255 characters, not `.` or
/// `..`, not starting or ending with a space, not a device name; at most
/// 1000 characters; `/` between them.
pub fn path_ok(rel: &str) -> bool {
    if rel.is_empty() || rel.len() > 1000 {
        return false;
    }
    rel.split('/').all(|s| {
        let stem = s.split('.').next().unwrap_or("").to_ascii_lowercase();
        (1..=255).contains(&s.len())
            && s != "."
            && s != ".."
            && !s.starts_with(' ')
            && !s.ends_with(' ')
            && !s.ends_with('.')
            && !DEVICES.contains(&stem.as_str())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b' '))
    })
}

/// Every regular file under `files_dir` whose path [`path_ok`] takes, in a
/// stable order. Links and anything else are left out; so is a path a
/// restore would refuse (logged, never named).
pub fn list_files(files_dir: &Path) -> io::Result<Vec<FileEntry>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<FileEntry>) -> io::Result<()> {
        let mut entries: Vec<_> = match fs::read_dir(dir) {
            Ok(e) => e.collect::<Result<_, _>>()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                tracing::warn!("a file name in the files folder is not UTF-8: not backed up");
                continue;
            };
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let meta = fs::symlink_metadata(e.path())?;
            if meta.is_dir() {
                walk(&e.path(), &rel, out)?;
            } else if meta.is_file() {
                if path_ok(&rel) {
                    out.push(FileEntry {
                        rel,
                        path: e.path(),
                        bytes: meta.len(),
                    });
                } else {
                    tracing::warn!(
                        "a file in the files folder has a name a restore refuses: not backed up"
                    );
                }
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(files_dir, "", &mut out)?;
    Ok(out)
}

/// Write the back-up to `out`: `backup.json`, the database copy `db`, then
/// every file of `files`. Returns the archive's size.
pub fn write(
    out: fs::File,
    manifest: &Manifest,
    db: &Path,
    files: &[FileEntry],
) -> io::Result<u64> {
    let mut zip = ZipWriter::new(BufWriter::new(out));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let other = |e: zip::result::ZipError| io::Error::other(e.to_string());
    zip.start_file(MANIFEST, options).map_err(other)?;
    zip.write_all(&serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?)?;
    let db_len = fs::metadata(db)?.len();
    zip.start_file(DB_ENTRY, options.large_file(db_len >= u64::from(u32::MAX)))
        .map_err(other)?;
    io::copy(&mut fs::File::open(db)?, &mut zip)?;
    for f in files {
        zip.start_file(
            format!("{FILES_PREFIX}{}", f.rel),
            options.large_file(f.bytes >= u64::from(u32::MAX)),
        )
        .map_err(other)?;
        // A file removed since it was listed is a short entry, not a failure:
        // its record in the database copy says what it was.
        match fs::File::open(&f.path) {
            Ok(mut src) => {
                io::copy(&mut src, &mut zip)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let mut out = zip.finish().map_err(other)?;
    out.flush()?;
    let len = out.get_ref().metadata()?.len();
    out.get_ref().sync_all()?;
    Ok(len)
}

/// Why a back-up file was refused, or could not be unpacked.
#[derive(Debug)]
pub enum UnpackError {
    /// The file is not a back-up Refab takes: one plain sentence.
    Bad(String),
    /// Larger than the limit.
    TooLarge,
    /// Writing the staged files failed.
    Io(io::Error),
}

fn bad(why: &str) -> UnpackError {
    UnpackError::Bad(why.to_owned())
}

/// Is a ZIP entry a plain file?
fn plain_entry<R: Read>(e: &zip::read::ZipFile<'_, R>) -> bool {
    const S_IFMT: u32 = 0o170_000;
    const S_IFREG: u32 = 0o100_000;
    !e.is_dir()
        && !e.is_symlink()
        && e.unix_mode()
            .is_none_or(|m| m & S_IFMT == 0 || m & S_IFMT == S_IFREG)
}

/// Check the back-up at `archive` and unpack it into the empty (or new)
/// folder `dest`: `refab.db` and `files/…`. Returns its manifest.
pub fn unpack(archive: &Path, dest: &Path, limits: Limits) -> Result<Manifest, UnpackError> {
    let size = fs::metadata(archive)
        .map_err(|_| bad("The back-up could not be read."))?
        .len();
    if size > limits.archive_bytes {
        return Err(UnpackError::TooLarge);
    }
    let file = fs::File::open(archive).map_err(|_| bad("The back-up could not be read."))?;
    let mut zip =
        ZipArchive::new(BufReader::new(file)).map_err(|_| bad("The file is not a ZIP archive."))?;
    if zip.is_empty() {
        return Err(bad("The archive is empty."));
    }
    if zip.len() > limits.entries {
        return Err(bad("The archive has too many entries."));
    }
    if zip.has_duplicate_names() {
        return Err(bad("An entry appears twice in the archive."));
    }
    if zip
        .has_overlapping_files()
        .map_err(|_| bad("The archive's entries could not be read."))?
    {
        return Err(bad("The archive's entries overlap."));
    }

    // Every header first.
    let mut names: Vec<(String, u64)> = Vec::with_capacity(zip.len());
    let mut total: u64 = 0;
    let mut dbs = 0;
    for i in 0..zip.len() {
        let e = zip
            .by_index_raw(i)
            .map_err(|_| bad("An entry could not be read."))?;
        let name = std::str::from_utf8(e.name_raw())
            .map_err(|_| bad("An entry's name is not UTF-8."))?
            .to_owned();
        if i == 0 {
            if name != MANIFEST {
                return Err(bad(
                    "The first entry is not backup.json: this is not a Refab back-up.",
                ));
            }
        } else if name == DB_ENTRY {
            dbs += 1;
        } else {
            let ok = name.strip_prefix(FILES_PREFIX).is_some_and(path_ok);
            if !ok {
                return Err(bad("An entry's name is not one a Refab back-up holds."));
            }
        }
        if !plain_entry(&e) {
            return Err(bad("An entry is a folder or a link, not a plain file."));
        }
        if e.encrypted() {
            return Err(bad("An entry is encrypted."));
        }
        if !matches!(
            e.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err(bad("An entry uses a compression other than deflate."));
        }
        if e.size() > limits.ratio.saturating_mul(e.compressed_size().max(1)) {
            return Err(bad("An entry is far larger than its compressed size."));
        }
        total = total.saturating_add(e.size());
        if total > limits.total_bytes {
            return Err(bad("The back-up is too large once unpacked."));
        }
        names.push((name, e.size()));
    }
    if dbs != 1 {
        return Err(bad("The back-up does not hold exactly one database."));
    }

    // The manifest.
    if names[0].1 > MAX_MANIFEST_BYTES {
        return Err(bad("backup.json is too large."));
    }
    let bytes = {
        let e = zip
            .by_index(0)
            .map_err(|_| bad("backup.json could not be read."))?;
        let mut bytes = Vec::new();
        e.take(names[0].1.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| bad("backup.json could not be read."))?;
        bytes
    };
    let manifest: Manifest =
        serde_json::from_slice(&bytes).map_err(|_| bad("backup.json is not a Refab back-up's."))?;
    if manifest.format != FORMAT {
        return Err(bad("The back-up's format is not one this Refab reads."));
    }

    // Then the bytes, each at a path made from its checked name.
    fs::create_dir_all(dest).map_err(UnpackError::Io)?;
    for (i, (name, size)) in names.iter().enumerate().skip(1) {
        let to = match name.strip_prefix(FILES_PREFIX) {
            Some(rel) => {
                let mut p = dest.join("files");
                for s in rel.split('/') {
                    p.push(s);
                }
                p
            }
            None => dest.join(DB_ENTRY),
        };
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(UnpackError::Io)?;
        }
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&to)
            .map_err(|_| bad("An entry would be written twice."))?;
        let e = zip
            .by_index(i)
            .map_err(|_| bad("An entry could not be read."))?;
        let n = io::copy(&mut e.take(size.saturating_add(1)), &mut out)
            .map_err(|_| bad("An entry could not be read."))?;
        if n != *size {
            return Err(bad("An entry's size differs from its header."));
        }
        out.sync_all().map_err(UnpackError::Io)?;
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_paths_follow_the_rule() {
        for ok in [
            "fil_01JD7X8K3M5N6P7Q8R9S0T1V2W",
            "projects/prj_1/models/dsn_1/v1/part.stl",
            "projects/prj_1/files/My part 2.3mf",
        ] {
            assert!(path_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "/a",
            "a/",
            "a//b",
            "../a",
            "a/../b",
            "a/./b",
            "a\\b",
            "C:/a",
            "a:b",
            "con",
            "projects/NUL.txt",
            " a",
            "a ",
            "a.",
            "a\u{0}b",
            "é",
        ] {
            assert!(!path_ok(bad), "{bad:?}");
        }
        assert!(!path_ok(&"a".repeat(256)));
    }
}
