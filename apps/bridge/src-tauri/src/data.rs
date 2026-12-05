//! Settings › Data and Diagnostics in the tray (`desktop-app.md`; W-04):
//! applying a restore the server staged, and the support bundle.
//!
//! - [`apply_staged_restore`] runs between the server's stop and its start
//!   (the supervisor's [`crate::supervisor::Change::ApplyRestore`]): the live
//!   `refab.db` and `files\` move aside to `before-restore-<time>\`, the
//!   staged ones move in (`jobs-api.md`, "Back-up and restore"). The bridge's
//!   folder, the logs and the secrets are never touched.
//! - [`write_support_bundle`]: a zip of the logs and versions, with every
//!   secret-shaped run removed and no model files (rule 5).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::logging;

/// The server's staged restore (`<data>\restore\`).
pub const STAGED_DIR: &str = "restore";
/// Written last by the server: without it nothing is applied.
pub const STAGED_MARKER: &str = "restore.json";
/// What a restore replaces, and nothing else.
const DB_FILES: &[&str] = &["refab.db", "refab.db-wal", "refab.db-shm"];
const FILES_DIR: &str = "files";

/// Move the staged restore into place. `Ok(None)` when there is nothing
/// (complete) to apply; otherwise the folder the old data went to.
pub fn apply_staged_restore(data_dir: &Path, stamp: &str) -> io::Result<Option<PathBuf>> {
    let staged = data_dir.join(STAGED_DIR);
    if !staged.join(STAGED_MARKER).is_file() || !staged.join("refab.db").is_file() {
        return Ok(None);
    }
    let aside = data_dir.join(format!("before-restore-{stamp}"));
    fs::create_dir(&aside)?;
    for name in DB_FILES.iter().copied().chain([FILES_DIR]) {
        let live = data_dir.join(name);
        if live.exists() {
            fs::rename(&live, aside.join(name))?;
        }
    }
    for name in DB_FILES.iter().copied().chain([FILES_DIR]) {
        let from = staged.join(name);
        if from.exists() {
            fs::rename(&from, data_dir.join(name))?;
        }
    }
    if !data_dir.join(FILES_DIR).exists() {
        fs::create_dir(data_dir.join(FILES_DIR))?;
    }
    fs::remove_dir_all(&staged)?;
    Ok(Some(aside))
}

/// A UTC time for folder names: `20261203T101500Z`.
pub fn stamp_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to a date (H. Hinnant's public-domain algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Secret-shaped runs the bundle removes beyond [`logging::redact`]: other
/// providers' API keys and any bearer value.
fn scrub(line: &str) -> String {
    let mut out = logging::redact(line);
    for marker in ["Bearer ", "bearer ", "sk-", "x-api-key: ", "api_key="] {
        let mut result = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(i) = rest.find(marker) {
            let inside_word = marker == "sk-"
                && rest[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric());
            let tail = &rest[i + marker.len()..];
            let len = tail
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']'))
                .unwrap_or(tail.len());
            result.push_str(&rest[..i + marker.len()]);
            if inside_word || len == 0 || tail[..len].starts_with("<redacted>") {
                rest = tail;
                continue;
            }
            result.push_str("<redacted>");
            rest = &tail[len..];
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// The versions and states written as `versions.json`.
pub struct BundleFacts {
    /// The app's version.
    pub app_version: String,
    /// The server's state in words, and the bridge's.
    pub server: String,
    pub bridge: String,
}

/// The most of each log file put in the bundle (its newest part).
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

/// Write the support bundle to `dest`: `versions.json` and each `*.log*`
/// file in `logs_dir`, line by line through [`scrub`]. Written to a
/// `.partial` file first and renamed, so a failure leaves nothing.
pub fn write_support_bundle(logs_dir: &Path, facts: &BundleFacts, dest: &Path) -> io::Result<()> {
    let partial = dest.with_extension("zip.partial");
    let result = (|| {
        let file = fs::File::create(&partial)?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let versions = json!({
            "app_version": facts.app_version,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "server": facts.server,
            "bridge": facts.bridge,
            "made_at": stamp_now(),
        });
        zip.start_file("versions.json", options)
            .map_err(io::Error::other)?;
        zip.write_all(serde_json::to_string_pretty(&versions)?.as_bytes())?;
        let mut logs: Vec<PathBuf> = match fs::read_dir(logs_dir) {
            Ok(dir) => dir
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.contains(".log"))
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        logs.sort();
        for path in logs {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("log");
            let bytes = read_tail(&path, MAX_LOG_BYTES)?;
            let text = String::from_utf8_lossy(&bytes);
            zip.start_file(format!("logs/{name}"), options)
                .map_err(io::Error::other)?;
            for line in text.lines() {
                zip.write_all(scrub(line).as_bytes())?;
                zip.write_all(b"\n")?;
            }
        }
        zip.finish().map_err(io::Error::other)?.sync_all()
    })();
    match result {
        Ok(()) => fs::rename(&partial, dest),
        Err(e) => {
            let _ = fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn read_tail(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(max)))?;
    let mut out = Vec::new();
    file.read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "refab-data-{tag}-{}-{}",
            std::process::id(),
            stamp_now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn support_bundle_has_no_secrets() {
        let dir = temp("bundle");
        let logs = dir.join("logs");
        fs::create_dir_all(&logs).unwrap();
        let secrets = [
            format!("rft.{}", "a1".repeat(32)),
            format!("rfa.agt_01J.{}", "b2".repeat(32)),
            format!("rfp.{}", "c3".repeat(32)),
            "sk-ant-api03-SECRETSECRETSECRET".to_owned(),
            "sk-proj-OTHERPROVIDERKEY1234".to_owned(),
            "refab://pair?c=SECRETPAIRCODE".to_owned(),
            "opaquebearervalue123456".to_owned(),
        ];
        fs::write(
            logs.join("tray.log"),
            format!(
                "start\ncred {}\ngrant {}\nphone \"{}\"\nkey={}\nother {}\nqr {}\nAuthorization: Bearer {}\nend\n",
                secrets[0], secrets[1], secrets[2], secrets[3], secrets[4], secrets[5], secrets[6]
            ),
        )
        .unwrap();
        fs::write(logs.join("tray.log.1"), format!("old {}\n", secrets[0])).unwrap();
        // A model file next to the logs is never included.
        fs::write(logs.join("model.gguf"), b"weights").unwrap();
        let dest = dir.join("bundle.zip");
        let facts = BundleFacts {
            app_version: "0.1.0".into(),
            server: "running".into(),
            bridge: "paired".into(),
        };
        write_support_bundle(&logs, &facts, &dest).unwrap();
        assert!(!dir.join("bundle.zip.partial").exists());

        let mut zip = zip::ZipArchive::new(fs::File::open(&dest).unwrap()).unwrap();
        let mut names = Vec::new();
        let mut all = String::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).unwrap();
            names.push(f.name().unwrap().to_string());
            f.read_to_string(&mut all).unwrap();
        }
        assert_eq!(names, ["versions.json", "logs/tray.log", "logs/tray.log.1"]);
        for s in &secrets {
            assert!(!all.contains(s.as_str()), "{s} is in the bundle");
        }
        assert!(all.contains("start") && all.contains("end"));
        assert!(all.contains("<redacted>"));
        assert!(all.contains("\"app_version\": \"0.1.0\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_staged_restore_moves_in_and_the_old_data_aside() {
        let dir = temp("restore");
        fs::write(dir.join("refab.db"), b"old db").unwrap();
        fs::write(dir.join("refab.db-wal"), b"old wal").unwrap();
        fs::create_dir_all(dir.join("files")).unwrap();
        fs::write(dir.join("files/a"), b"old").unwrap();
        fs::create_dir_all(dir.join("secrets")).unwrap();
        fs::write(dir.join("secrets/key"), b"dpapi").unwrap();
        fs::create_dir_all(dir.join("bridge")).unwrap();

        // Nothing staged, or staged without its marker: nothing happens.
        assert_eq!(apply_staged_restore(&dir, "T1").unwrap(), None);
        fs::create_dir_all(dir.join("restore/files")).unwrap();
        fs::write(dir.join("restore/refab.db"), b"new db").unwrap();
        fs::write(dir.join("restore/files/b"), b"new").unwrap();
        assert_eq!(apply_staged_restore(&dir, "T1").unwrap(), None);
        assert_eq!(fs::read(dir.join("refab.db")).unwrap(), b"old db");

        fs::write(dir.join("restore/restore.json"), b"{}").unwrap();
        let aside = apply_staged_restore(&dir, "T2").unwrap().unwrap();
        assert_eq!(aside, dir.join("before-restore-T2"));
        assert_eq!(fs::read(dir.join("refab.db")).unwrap(), b"new db");
        assert!(!dir.join("refab.db-wal").exists());
        assert_eq!(fs::read(dir.join("files/b")).unwrap(), b"new");
        assert!(!dir.join("files/a").exists());
        assert_eq!(fs::read(aside.join("refab.db")).unwrap(), b"old db");
        assert_eq!(fs::read(aside.join("refab.db-wal")).unwrap(), b"old wal");
        assert_eq!(fs::read(aside.join("files/a")).unwrap(), b"old");
        // Secrets and the bridge stay; the staged folder is gone.
        assert_eq!(fs::read(dir.join("secrets/key")).unwrap(), b"dpapi");
        assert!(dir.join("bridge").is_dir());
        assert!(!dir.join("restore").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_790), (2026, 12, 3));
        assert_eq!(stamp_now().len(), 16);
    }
}
