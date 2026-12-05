//! The unpacked pack's checks before it moves into place: `engine.json`
//! names Refab's own AliceVision build with a plain version and `bin` as its
//! programs folder, and every program in the pack is in `bin\` and is one the
//! workers' firewall rules cover ([`super::ENGINE_PROGRAMS`]).

use std::fs;
use std::path::Path;

use serde::Deserialize;

use super::{ENGINE_PROGRAMS, PackError};

/// The one programs folder the firewall rules cover
/// (`<install>\engines\alicevision\bin\`).
pub const PROGRAMS_DIR: &str = "bin";

#[derive(Deserialize)]
struct Manifest {
    name: String,
    version: String,
    build: String,
    programs_dir: String,
}

fn refused(why: impl Into<String>) -> PackError {
    PackError::new(
        "bad_pack",
        format!(
            "The scan engine's file is not one Refab adds: {}",
            why.into()
        ),
    )
}

/// A version Refab shows: 1–32 characters of `[0-9A-Za-z.+-]`.
pub fn version_ok(v: &str) -> bool {
    (1..=32).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
}

/// Read and check `<dir>\engine.json`; returns its version.
pub fn check_manifest(dir: &Path) -> Result<String, PackError> {
    let text = fs::read_to_string(dir.join("engine.json"))
        .map_err(|_| refused("it has no engine.json."))?;
    let m: Manifest =
        serde_json::from_str(&text).map_err(|_| refused("its engine.json does not read."))?;
    if m.build != "refab" {
        return Err(refused("it is not Refab's own build of the engine."));
    }
    if m.name != "alicevision" {
        return Err(refused("it is not the AliceVision engine."));
    }
    if !version_ok(&m.version) {
        return Err(refused("its engine.json has no plain version."));
    }
    if m.programs_dir != PROGRAMS_DIR {
        return Err(refused("its programs are not in bin."));
    }
    Ok(m.version)
}

/// Every `.exe` in `dir` (any depth): in `bin\` and listed. At least one.
pub fn check_programs(dir: &Path) -> Result<(), PackError> {
    let mut found = 0usize;
    let mut stack = vec![(dir.to_owned(), 0usize)];
    while let Some((folder, depth)) = stack.pop() {
        let entries = fs::read_dir(&folder)
            .map_err(|e| PackError::io("cannot read the staging folder", &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| PackError::io("cannot read the staging folder", &e))?;
            let kind = entry
                .file_type()
                .map_err(|e| PackError::io("cannot read the staging folder", &e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if kind.is_symlink() {
                return Err(refused("it holds a link."));
            }
            if kind.is_dir() {
                stack.push((entry.path(), depth + 1));
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let Some(stem) = lower.strip_suffix(".exe") else {
                continue;
            };
            let in_bin =
                depth == 1 && folder.file_name().and_then(|n| n.to_str()) == Some(PROGRAMS_DIR);
            let listed = ENGINE_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(stem));
            if !in_bin || !listed {
                return Err(refused(format!(
                    "{name} is not a program Refab's firewall rules cover."
                )));
            }
            found += 1;
        }
    }
    if found == 0 {
        return Err(refused("it holds no programs."));
    }
    Ok(())
}

/// Both checks; returns the version.
pub fn check_pack(dir: &Path) -> Result<String, PackError> {
    let version = check_manifest(dir)?;
    check_programs(dir)?;
    Ok(version)
}
