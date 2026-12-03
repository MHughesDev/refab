//! The `.refab` file: a ZIP archive (deflate) whose first entry is
//! `project.json` and whose other entries are exactly the manifest's files
//! at their paths (projects spec, "Export and import").
//!
//! **Import is a security boundary.** An archive comes from anywhere, so
//! [`open`] reads it as hostile: every entry's name is checked against the
//! manifest's path rules before anything is written (no `..`, no absolute
//! path, no drive, no backslash or colon, no device name); links,
//! directories, encrypted entries, codecs other than stored and deflate,
//! duplicate or overlapping entries and entries the manifest does not name
//! are refused; sizes are bounded before reading (the archive, the entry
//! count, the total, the ratio of each entry). [`Opened::extract`] then
//! writes each file only to a path the server made from those checked names,
//! inside a fresh staging folder, never over an existing file, reading at
//! most the declared size, so a ZIP bomb stops there; every file's size and
//! SHA-256 must equal the manifest's. The first problem is the answer, and
//! nothing is stored until all of it passes. What the manifest says about
//! approvals and print jobs is never trusted: the caller drops both
//! (`super::import`).
//!
//! Blocking file I/O: callers run it with `tokio::task::spawn_blocking`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::Path;

use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::folder::{self, MANIFEST};
use super::manifest::{self, MAX_MANIFEST_BYTES, Manifest};

/// An archive over this size is not exported, and not imported.
pub const MAX_ARCHIVE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// At most this many entries: the manifest and 20 000 files.
pub const MAX_ENTRIES: usize = manifest::MAX_FILES + 1;
/// At most this many bytes once uncompressed, all entries together.
pub const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// No entry may be more than this many times its compressed size.
pub const MAX_RATIO: u64 = 200;

/// The import limits (tests use smaller ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The archive's size.
    pub archive_bytes: u64,
    /// Its entries.
    pub entries: usize,
    /// Its uncompressed total.
    pub total_bytes: u64,
    /// An entry's ratio of size to compressed size.
    pub ratio: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            archive_bytes: MAX_ARCHIVE_BYTES,
            entries: MAX_ENTRIES,
            total_bytes: MAX_TOTAL_BYTES,
            ratio: MAX_RATIO,
        }
    }
}

/// Why an export failed.
#[derive(Debug)]
pub enum ExportError {
    /// The archive would be over 4 GiB.
    TooLarge,
    /// A file in the folder no longer matches the manifest.
    Changed,
    /// Reading or writing failed.
    Io(io::Error),
}

impl From<io::Error> for ExportError {
    fn from(e: io::Error) -> Self {
        ExportError::Io(e)
    }
}

impl From<ZipError> for ExportError {
    fn from(e: ZipError) -> Self {
        ExportError::Io(io::Error::other(e.to_string()))
    }
}

/// Write the export of the project in `dir`, with manifest `m` as it is to
/// be exported, to `out`: `project.json` first, then every file at its
/// path, each checked against the manifest's size and hash as it is read.
/// Refused if the archive comes out larger than `max_bytes`.
pub fn write_export(
    dir: &Path,
    m: &Manifest,
    out: fs::File,
    max_bytes: u64,
) -> Result<(), ExportError> {
    let mut zip = ZipWriter::new(io::BufWriter::new(out));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file(MANIFEST, options)?;
    zip.write_all(&m.to_bytes())?;
    for f in &m.files {
        folder::plain_file(dir, &f.path).map_err(|_| ExportError::Changed)?;
        let opts = options.large_file(f.bytes >= u64::from(u32::MAX));
        zip.start_file(f.path.as_str(), opts)?;
        let mut src = fs::File::open(folder::join(dir, &f.path))?;
        let (n, sha) = folder::hash_reader(Tee {
            from: &mut src,
            to: &mut zip,
        })?;
        if n != f.bytes || sha != f.sha256 {
            return Err(ExportError::Changed);
        }
    }
    let mut out = zip.finish()?;
    out.flush()?;
    if out.get_ref().metadata()?.len() > max_bytes {
        return Err(ExportError::TooLarge);
    }
    Ok(())
}

/// Reads `from` and writes what it read to `to`.
struct Tee<'a, R, W> {
    from: &'a mut R,
    to: &'a mut W,
}

impl<R: Read, W: Write> Read for Tee<'_, R, W> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(buf)?;
        self.to.write_all(&buf[..n])?;
        Ok(n)
    }
}

/// Why an import was refused: one plain sentence that never quotes a name
/// or a value from the archive.
pub type Refusal = String;

fn bad(why: impl Into<String>) -> Refusal {
    why.into()
}

/// Is a ZIP entry a plain file? Its Unix mode, when it has one, must say
/// so; a directory or a symbolic link is refused.
fn plain_entry<R: Read>(e: &zip::read::ZipFile<'_, R>) -> bool {
    const S_IFMT: u32 = 0o170_000;
    const S_IFREG: u32 = 0o100_000;
    !e.is_dir()
        && !e.is_symlink()
        && e.unix_mode()
            .is_none_or(|m| m & S_IFMT == 0 || m & S_IFMT == S_IFREG)
}

/// An archive whose headers and manifest passed every check, not yet
/// unpacked.
pub struct Opened {
    zip: ZipArchive<BufReader<fs::File>>,
    /// Each entry's checked name and declared size, in order.
    entries: Vec<(String, u64)>,
    /// The archive's manifest: untrusted data that matches the schema.
    pub manifest: Manifest,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened")
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// Open the archive at `path` and check everything but the files' bytes:
/// its size, its entries (count, names, kinds, codecs, sizes, ratios), its
/// manifest against the schema, and that the entries are exactly the
/// manifest's files, each once, at its size.
pub fn open(path: &Path, limits: Limits) -> Result<Opened, Refusal> {
    let size = fs::metadata(path)
        .map_err(|_| bad("the archive could not be read"))?
        .len();
    if size > limits.archive_bytes {
        return Err(bad("the archive is larger than 4 GiB"));
    }
    let file = fs::File::open(path).map_err(|_| bad("the archive could not be read"))?;
    let mut zip =
        ZipArchive::new(BufReader::new(file)).map_err(|_| bad("the file is not a ZIP archive"))?;
    if zip.has_duplicate_names() {
        return Err(bad("an entry appears twice in the archive"));
    }
    if zip.len() > limits.entries {
        return Err(bad("the archive has too many entries"));
    }
    if zip.is_empty() {
        return Err(bad("the archive is empty"));
    }
    if zip
        .has_overlapping_files()
        .map_err(|_| bad("the archive's entries could not be read"))?
    {
        return Err(bad("the archive's entries overlap"));
    }

    // Every entry's header, before any bytes are read.
    let mut total: u64 = 0;
    let mut entries: Vec<(String, u64)> = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let e = zip
            .by_index_raw(i)
            .map_err(|_| bad("an entry could not be read"))?;
        let name = std::str::from_utf8(e.name_raw())
            .map_err(|_| bad("an entry's name is not UTF-8"))?
            .to_owned();
        if i == 0 {
            if name != MANIFEST {
                return Err(bad("the first entry is not project.json"));
            }
        } else {
            manifest::check_path(&name).map_err(|why| format!("an entry is refused: {why}"))?;
        }
        if !plain_entry(&e) {
            return Err(bad("an entry is a folder or a link, not a plain file"));
        }
        if e.encrypted() {
            return Err(bad("an entry is encrypted"));
        }
        if !matches!(
            e.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err(bad("an entry uses a compression other than deflate"));
        }
        if e.size() > limits.ratio.saturating_mul(e.compressed_size()) {
            return Err(bad(format!(
                "an entry is more than {} times its compressed size",
                limits.ratio
            )));
        }
        total = total.saturating_add(e.size());
        if total > limits.total_bytes {
            return Err(bad("the archive is larger than 8 GiB uncompressed"));
        }
        entries.push((name, e.size()));
    }

    // The manifest.
    if entries[0].1 > MAX_MANIFEST_BYTES {
        return Err(bad("project.json is larger than 32 MiB"));
    }
    let bytes = read_entry(&mut zip, 0, entries[0].1)?;
    let m = manifest::parse(&bytes)?;

    // Exactly the manifest's files, each once, at its size.
    let wanted: HashMap<&str, u64> = m.files.iter().map(|f| (f.path.as_str(), f.bytes)).collect();
    if entries.len() - 1 != m.files.len() {
        return Err(bad(
            "the archive's entries are not exactly the manifest's files",
        ));
    }
    let mut seen = HashSet::new();
    for (name, size) in &entries[1..] {
        let bytes = wanted
            .get(name.as_str())
            .ok_or_else(|| bad("the archive holds an entry the manifest does not name"))?;
        if !seen.insert(name.as_str()) {
            return Err(bad("an entry appears twice in the archive"));
        }
        if size != bytes {
            return Err(bad("an entry's size differs from the manifest's"));
        }
    }
    Ok(Opened {
        zip,
        entries,
        manifest: m,
    })
}

impl Opened {
    /// Write every file into the empty folder `staging`, each at the path
    /// `new_paths` gives for its path in the archive, checking its size and
    /// SHA-256 as it is written; then check every version's design
    /// document.
    pub fn extract(
        mut self,
        staging: &Path,
        new_paths: &HashMap<String, String>,
    ) -> Result<Manifest, Refusal> {
        let wanted: HashMap<&str, (u64, &str)> = self
            .manifest
            .files
            .iter()
            .map(|f| (f.path.as_str(), (f.bytes, f.sha256.as_str())))
            .collect();
        for (i, (name, size)) in self.entries.iter().enumerate().skip(1) {
            let (bytes, sha256) = wanted[name.as_str()];
            let to = new_paths
                .get(name)
                .ok_or_else(|| bad("an entry has no place in the project"))?;
            manifest::check_path(to).map_err(|_| bad("an entry has no place in the project"))?;
            let dest = folder::join(staging, to);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|_| bad("the archive could not be unpacked"))?;
            }
            let mut out = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)
                .map_err(|_| bad("the archive could not be unpacked"))?;
            let mut e = self
                .zip
                .by_index(i)
                .map_err(|_| bad("an entry could not be read"))?;
            let (n, sha) = folder::hash_reader(Tee {
                from: &mut (&mut e).take(size.saturating_add(1)),
                to: &mut out,
            })
            .map_err(|_| bad("an entry could not be read"))?;
            if n != bytes || sha != sha256 {
                return Err(bad("a file's size or SHA-256 differs from the manifest's"));
            }
            out.sync_all()
                .map_err(|_| bad("the archive could not be unpacked"))?;
        }
        for d in &self.manifest.designs {
            for v in &d.versions {
                let to = new_paths
                    .get(&v.document)
                    .ok_or_else(|| bad("a design document is missing"))?;
                let bytes = fs::read(folder::join(staging, to))
                    .map_err(|_| bad("a design document could not be read"))?;
                manifest::check_design_document(&bytes)?;
            }
        }
        Ok(self.manifest)
    }
}

/// Read entry `i`, at most `size` bytes (its declared size): a longer one
/// is refused, so a lying header cannot make it larger.
fn read_entry<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    i: usize,
    size: u64,
) -> Result<Vec<u8>, Refusal> {
    let e = zip
        .by_index(i)
        .map_err(|_| bad("an entry could not be read"))?;
    let mut bytes = Vec::new();
    e.take(size.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| bad("an entry could not be read"))?;
    if bytes.len() as u64 != size {
        return Err(bad("an entry's size differs from its header"));
    }
    Ok(bytes)
}
