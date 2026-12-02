//! Layer-2 bridge local safety gate for Refab (ADR-0005, ADR-0016, ADR-0018,
//! ADR-0023).
//!
//! Pure: the rules do no I/O and read no clock; the caller passes `now` and,
//! for a start, a reader over the cached job file. The one exception is the
//! dedupe store ([`DedupeStore`]), whose file-backed implementation
//! ([`FileStore`]) is the only code here that touches the file system. It
//! fails closed.

pub mod dedupe;
pub mod scan;

pub use dedupe::{DedupeKey, DedupeStore, FileStore, MemoryStore, StoreError, StoreStart};
pub use scan::{ScanError, ScanPolicy, TempLimits, Violation, check_line, scan_file};
