//! The dedupe store behind gate rule 2 (ADR-0016).
//!
//! It remembers command IDs and approval-token IDs for 24 h. The gate talks
//! to it through [`DedupeStore`]; [`MemoryStore`] keeps them in memory and
//! [`FileStore`] also on disk, so they survive a restart. `FileStore` is the
//! only code in this crate that touches the file system (ADR-0018).
//!
//! The store fails closed: if it cannot be read at start-up the caller tells
//! the gate it was [`StoreStart::Lost`], and if it cannot answer or record,
//! the gate refuses the command (`duplicate`). Stop-direction commands are
//! the exception: a store failure never blocks stopping (the gate keeps
//! their IDs in memory instead).

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use refab_protocol::{MessageId, Timestamp, TokenId};

/// How long an ID is kept, in seconds (24 h, ADR-0016).
pub const RETENTION_SECS: i64 = 24 * 3600;

/// An ID the gate must never accept twice.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DedupeKey {
    /// A command's message ID.
    Command(MessageId),
    /// An approval token's `token_id`.
    Token(TokenId),
}

impl DedupeKey {
    fn tag(&self) -> &'static str {
        match self {
            DedupeKey::Command(_) => "c",
            DedupeKey::Token(_) => "t",
        }
    }

    fn id(&self) -> &str {
        match self {
            DedupeKey::Command(id) => id.as_str(),
            DedupeKey::Token(id) => id.as_str(),
        }
    }

    fn parse(tag: &str, id: &str) -> Option<Self> {
        match tag {
            "c" => MessageId::parse(id).ok().map(DedupeKey::Command),
            "t" => TokenId::parse(id).ok().map(DedupeKey::Token),
            _ => None,
        }
    }
}

/// The store could not answer or record. Holds no secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "dedupe store: {}", self.0)
    }
}

impl std::error::Error for StoreError {}

/// Whether the store's earlier content was available at start-up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreStart {
    /// Loaded: it knows every ID seen in the last 24 h.
    Loaded,
    /// Missing, corrupt or unreadable: IDs seen before this start are
    /// unknown, so the gate refuses every command whose `ts` is before the
    /// start and every token issued before it.
    Lost,
}

/// Where the gate remembers IDs.
pub trait DedupeStore {
    /// Has `key` been recorded (and not yet dropped after 24 h)?
    fn contains(&self, key: &DedupeKey) -> Result<bool, StoreError>;

    /// Record `key`, seen at `seen_at` (bridge clock), and drop entries older
    /// than 24 h. A durable store has persisted it when this returns `Ok`.
    fn record(&mut self, key: DedupeKey, seen_at: Timestamp) -> Result<(), StoreError>;
}

fn prune(entries: &mut BTreeMap<DedupeKey, Timestamp>, now: Timestamp) {
    entries.retain(|_, seen| seen.seconds_until(now) < RETENTION_SECS);
}

/// In memory only: lost on restart. For tests and for a bridge that tells
/// the gate the store is [`StoreStart::Lost`].
#[derive(Clone, Debug, Default)]
pub struct MemoryStore {
    entries: BTreeMap<DedupeKey, Timestamp>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many IDs it holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` when it holds none.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl DedupeStore for MemoryStore {
    fn contains(&self, key: &DedupeKey) -> Result<bool, StoreError> {
        Ok(self.entries.contains_key(key))
    }

    fn record(&mut self, key: DedupeKey, seen_at: Timestamp) -> Result<(), StoreError> {
        prune(&mut self.entries, seen_at);
        self.entries.entry(key).or_insert(seen_at);
        Ok(())
    }
}

const HEADER: &str = "refab-gate-dedupe v1";

/// On disk, so IDs survive a restart. Every change rewrites the whole file
/// atomically: write `<path>.tmp`, flush it to disk, rename it over `<path>`.
///
/// File format (text, one entry per line):
/// ```text
/// refab-gate-dedupe v1
/// <unix seconds> c <command id>
/// <unix seconds> t <token id>
/// end <number of entries>
/// ```
/// Anything else, including a missing `end` line, is corrupt.
#[derive(Debug)]
pub struct FileStore {
    path: PathBuf,
    entries: BTreeMap<DedupeKey, Timestamp>,
}

impl FileStore {
    /// Open the store at `path`. Returns [`StoreStart::Lost`] when the file
    /// is missing, unreadable or corrupt; the store then starts empty and
    /// replaces the file on its first write.
    pub fn open(path: impl Into<PathBuf>, now: Timestamp) -> (FileStore, StoreStart) {
        let path = path.into();
        let (mut entries, start) = match fs::read_to_string(&path) {
            Ok(text) => match parse(&text) {
                Some(entries) => (entries, StoreStart::Loaded),
                None => (BTreeMap::new(), StoreStart::Lost),
            },
            Err(_) => (BTreeMap::new(), StoreStart::Lost),
        };
        prune(&mut entries, now);
        (FileStore { path, entries }, start)
    }

    /// The file it writes.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn persist(&self) -> io::Result<()> {
        let mut text = String::with_capacity(64 * (self.entries.len() + 2));
        text.push_str(HEADER);
        text.push('\n');
        for (key, seen) in &self.entries {
            text.push_str(&format!(
                "{} {} {}\n",
                seen.unix_seconds(),
                key.tag(),
                key.id()
            ));
        }
        text.push_str(&format!("end {}\n", self.entries.len()));

        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &self.path)
    }
}

fn parse(text: &str) -> Option<BTreeMap<DedupeKey, Timestamp>> {
    let mut lines = text.split('\n');
    if lines.next()? != HEADER {
        return None;
    }
    let mut entries = BTreeMap::new();
    loop {
        let line = lines.next()?;
        let mut parts = line.split(' ');
        let first = parts.next()?;
        if first == "end" {
            let count: usize = parts.next()?.parse().ok()?;
            if parts.next().is_some() || count != entries.len() {
                return None;
            }
            // Only the final newline may follow.
            return match (lines.next(), lines.next()) {
                (Some(""), None) => Some(entries),
                _ => None,
            };
        }
        let seconds: i64 = first.parse().ok()?;
        let seen = Timestamp::from_unix_seconds(seconds)?;
        let key = DedupeKey::parse(parts.next()?, parts.next()?)?;
        if parts.next().is_some() || entries.insert(key, seen).is_some() {
            return None;
        }
    }
}

impl DedupeStore for FileStore {
    fn contains(&self, key: &DedupeKey) -> Result<bool, StoreError> {
        Ok(self.entries.contains_key(key))
    }

    fn record(&mut self, key: DedupeKey, seen_at: Timestamp) -> Result<(), StoreError> {
        prune(&mut self.entries, seen_at);
        // Kept in memory even if the write fails, so this process still
        // refuses it; the gate refuses the command because of the error.
        self.entries.entry(key).or_insert(seen_at);
        self.persist()
            .map_err(|e| StoreError(format!("cannot write {}: {e}", self.path.display())))
    }
}

#[cfg(test)]
pub(crate) mod test_dirs {
    //! Scratch directories for file-store tests (std only).
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    /// A fresh, empty directory under the system temp dir.
    pub fn fresh(name: &str) -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("refab-gate-test-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: i64) -> Timestamp {
        Timestamp::from_unix_seconds(1_796_212_800 + s).unwrap()
    }

    fn cmd(n: u8) -> DedupeKey {
        DedupeKey::Command(
            MessageId::parse(&format!("cmd_01JD7X8K3M5N6P7Q8R9S0T1V{n:02}")).unwrap(),
        )
    }

    fn tok(n: u8) -> DedupeKey {
        DedupeKey::Token(TokenId::parse(&format!("tok_01JD7X8K3M5N6P7Q8R9S0T1V{n:02}")).unwrap())
    }

    #[test]
    fn memory_store_records_and_prunes_after_24h() {
        let mut store = MemoryStore::new();
        store.record(cmd(1), t(0)).unwrap();
        assert!(store.contains(&cmd(1)).unwrap());
        assert!(
            !store.contains(&tok(1)).unwrap(),
            "token and command IDs are separate"
        );
        store.record(cmd(2), t(RETENTION_SECS - 1)).unwrap();
        assert!(store.contains(&cmd(1)).unwrap());
        store.record(cmd(3), t(RETENTION_SECS)).unwrap();
        assert!(!store.contains(&cmd(1)).unwrap(), "dropped after 24 h");
        assert!(store.contains(&cmd(2)).unwrap());
    }

    #[test]
    fn file_store_round_trip() {
        let dir = test_dirs::fresh("roundtrip");
        let path = dir.join("dedupe.txt");
        let (mut store, start) = FileStore::open(&path, t(0));
        assert_eq!(start, StoreStart::Lost, "a missing file is lost");
        store.record(cmd(1), t(0)).unwrap();
        store.record(tok(2), t(5)).unwrap();
        assert!(!dir.join("dedupe.txt.tmp").exists(), "temp file renamed");

        let (store, start) = FileStore::open(&path, t(10));
        assert_eq!(start, StoreStart::Loaded);
        assert!(store.contains(&cmd(1)).unwrap());
        assert!(store.contains(&tok(2)).unwrap());
        assert!(!store.contains(&cmd(2)).unwrap());

        // Reopened a day later, the old entries are gone.
        let (store, start) = FileStore::open(&path, t(RETENTION_SECS + 5));
        assert_eq!(start, StoreStart::Loaded);
        assert!(!store.contains(&cmd(1)).unwrap());
        assert!(!store.contains(&tok(2)).unwrap());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_file_is_lost() {
        let dir = test_dirs::fresh("corrupt");
        let path = dir.join("dedupe.txt");
        let (mut store, _) = FileStore::open(&path, t(0));
        store.record(cmd(1), t(0)).unwrap();
        let good = fs::read_to_string(&path).unwrap();
        assert!(parse(&good).is_some());

        let bad_cases = [
            String::new(),
            "garbage".to_owned(),
            good.replace("end 1", "end 2"),
            good.replace("end 1\n", ""),
            good.replace(" c ", " x "),
            good.replace("cmd_", "cmd-"),
            good.replace(HEADER, "refab-gate-dedupe v2"),
            format!("{good}extra\n"),
            good.trim_end().to_owned(),
        ];
        for bad in bad_cases {
            assert!(parse(&bad).is_none(), "{bad:?}");
            fs::write(&path, &bad).unwrap();
            let (store, start) = FileStore::open(&path, t(1));
            assert_eq!(start, StoreStart::Lost, "{bad:?}");
            assert!(!store.contains(&cmd(1)).unwrap());
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unwritable_store_reports_an_error() {
        let dir = test_dirs::fresh("unwritable");
        // The parent directory does not exist, so every write fails.
        let path = dir.join("missing-dir").join("dedupe.txt");
        let (mut store, start) = FileStore::open(&path, t(0));
        assert_eq!(start, StoreStart::Lost);
        assert!(store.record(cmd(1), t(0)).is_err());
        assert!(
            store.contains(&cmd(1)).unwrap(),
            "still refused in this process"
        );
        let _ = fs::remove_dir_all(dir);
    }
}
