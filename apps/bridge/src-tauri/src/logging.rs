//! The tray's log: `<data folder>\logs\tray.log`, with the server's standard
//! error forwarded into it (CLAUDE.md rule 5: secrets are never logged).
//!
//! Refab's own code never logs a secret: secrets are [`Secret`] and print
//! `<redacted>`, and no line of the supervision channel is ever logged. The
//! filter keeps network libraries at INFO or below
//! ([`refab_bridge_core::logging::filter_directives`]). As a last guard the
//! file writer redacts anything shaped like a Refab credential, a pairing QR
//! payload or a model API key before it reaches the disk ([`redact`]).
//!
//! [`Secret`]: refab_bridge_core::protocol::Secret

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The log file's name.
pub const LOG_FILE: &str = "tray.log";
/// Rotated at this size; one older file is kept.
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Secret-shaped prefixes: the tray's credential, agent grant tokens, phone
/// credentials, the pairing QR payload, Anthropic API keys.
const SECRET_PREFIXES: &[&str] = &["rft.", "rfa.", "rfp.", "refab://pair", "sk-ant-"];

fn ends_secret(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ')' | ']' | '}' | '>')
}

/// Replace every secret-shaped run in `line` with `<redacted>`.
pub fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let next = SECRET_PREFIXES
            .iter()
            .filter_map(|p| rest.find(p).map(|i| (i, p.len())))
            .min_by_key(|(i, _)| *i);
        let Some((start, prefix_len)) = next else {
            out.push_str(rest);
            return out;
        };
        // A prefix inside a longer word (e.g. "xrft.") is not a token start.
        let inside_word = rest[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let tail = &rest[start + prefix_len..];
        let len = tail.find(ends_secret).unwrap_or(tail.len());
        if inside_word || len == 0 {
            out.push_str(&rest[..start + prefix_len]);
            rest = tail;
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str("<redacted>");
        rest = &tail[len..];
    }
}

struct Inner {
    path: PathBuf,
    file: Option<File>,
    written: u64,
    /// The part of a line not yet written: lines are redacted whole.
    partial: Vec<u8>,
}

impl Inner {
    fn emit(&mut self, text: &str) -> io::Result<()> {
        if self.written + text.len() as u64 > MAX_BYTES {
            self.file = None;
            let old = self.path.with_extension("1.log");
            let _ = fs::rename(&self.path, old);
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
            self.written = 0;
        }
        if let Some(file) = self.file.as_mut() {
            file.write_all(text.as_bytes())?;
        }
        self.written += text.len() as u64;
        Ok(())
    }
}

/// The log file writer: appends, redacts, rotates at [`MAX_BYTES`].
#[derive(Clone)]
pub struct LogWriter {
    inner: Arc<Mutex<Inner>>,
}

impl LogWriter {
    /// A writer for `<dir>/tray.log`.
    pub fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join(LOG_FILE);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata().map_or(0, |m| m.len());
        Ok(LogWriter {
            inner: Arc::new(Mutex::new(Inner {
                path,
                file: Some(file),
                written,
                partial: Vec::new(),
            })),
        })
    }
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.partial.extend_from_slice(buf);
        while let Some(end) = inner.partial.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = inner.partial.drain(..=end).collect();
            let text = redact(&String::from_utf8_lossy(&line));
            inner.emit(&text)?;
        }
        // A runaway line without a newline is written in pieces.
        if inner.partial.len() > 64 * 1024 {
            let rest = std::mem::take(&mut inner.partial);
            let text = redact(&String::from_utf8_lossy(&rest));
            inner.emit(&text)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.partial.is_empty() {
            let rest = std::mem::take(&mut inner.partial);
            let text = redact(&String::from_utf8_lossy(&rest));
            inner.emit(&text)?;
        }
        match inner.file.as_mut() {
            Some(file) => file.flush(),
            None => Ok(()),
        }
    }
}

/// Send the tray's logs (and the server's, forwarded) to `<dir>/tray.log`
/// at INFO, network libraries capped. Call once, at start.
pub fn init(dir: &Path) -> io::Result<()> {
    let writer = LogWriter::open(dir)?;
    let filter = tracing_subscriber::EnvFilter::new(refab_bridge_core::logging::filter_directives(
        tracing::Level::INFO,
    ));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .try_init()
        .map_err(|e| io::Error::other(e.to_string()))
}

/// The last `lines` lines of the log, for the tray's log view.
pub fn tail(dir: &Path, lines: usize) -> Vec<String> {
    const WINDOW: u64 = 256 * 1024;
    let Ok(mut file) = File::open(dir.join(LOG_FILE)) else {
        return Vec::new();
    };
    let len = file.metadata().map_or(0, |m| m.len());
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(WINDOW)));
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|l| redact(l))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_shapes_are_redacted() {
        let cred = format!("rft.{}", "a1".repeat(32));
        let line = format!("auth {cred} and token=rfa.agt_01J.{} done", "b2".repeat(32));
        let out = redact(&line);
        assert_eq!(out, "auth <redacted> and token=<redacted> done");
        assert_eq!(
            redact("qr \"refab://pair?v=1&a=192.168.1.2:47101&c=abc&f=def\" shown"),
            "qr \"<redacted>\" shown"
        );
        assert_eq!(redact("key sk-ant-api03-XYZ_1, ok"), "key <redacted>, ok");
        // Ordinary text is left alone.
        assert_eq!(redact("the server is ready"), "the server is ready");
        assert_eq!(redact("rft. alone"), "rft. alone");
        assert_eq!(redact("xrft.abc"), "xrft.abc");
    }

    #[test]
    fn the_file_is_redacted_and_tailed() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = LogWriter::open(dir.path()).unwrap();
        writeln!(w, "one").unwrap();
        writeln!(w, "two rfp.phn_1.{}", "c3".repeat(32)).unwrap();
        writeln!(w, "three").unwrap();
        w.flush().unwrap();
        let text = fs::read_to_string(dir.path().join(LOG_FILE)).unwrap();
        assert!(!text.contains("c3c3"), "{text}");
        assert_eq!(tail(dir.path(), 2), ["two <redacted>", "three"]);
        assert!(tail(&dir.path().join("none"), 5).is_empty());
    }
}
