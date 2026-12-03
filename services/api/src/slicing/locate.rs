//! Finding the slicer the user installed (job-lifecycle spec, "Slicing";
//! `licensing.md`): the program the person chose, else OrcaSlicer, then
//! PrusaSlicer, where their Windows installers put them, then on the
//! `PATH`. A program counts only if its own `--help` banner names it.
//! Refab never bundles, downloads or changes a slicer.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::run::Runner;

/// The slicers Refab can drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlicerKind {
    /// OrcaSlicer (AGPL-3.0; the user's own install).
    OrcaSlicer,
    /// PrusaSlicer (AGPL-3.0; the user's own install).
    PrusaSlicer,
}

impl SlicerKind {
    /// The name as the API gives it (`orcaslicer`, `prusaslicer`).
    pub fn as_str(self) -> &'static str {
        match self {
            SlicerKind::OrcaSlicer => "orcaslicer",
            SlicerKind::PrusaSlicer => "prusaslicer",
        }
    }

    /// The name for people.
    pub fn display(self) -> &'static str {
        match self {
            SlicerKind::OrcaSlicer => "OrcaSlicer",
            SlicerKind::PrusaSlicer => "PrusaSlicer",
        }
    }
}

/// A slicer that answered.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    /// Which one.
    pub kind: SlicerKind,
    /// Its version, as its banner says (`unknown` if it says none).
    pub version: String,
    /// The program.
    pub path: PathBuf,
}

/// How a slicer was found (jobs-api spec, "Slicer").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The program the person chose.
    Chosen,
    /// Where its Windows installer puts it.
    InstallFolder,
    /// On the `PATH`.
    Path,
    /// `REFAB_SLICER_PATH` (development), or a test's program.
    Override,
}

/// How long `--help` may take.
pub const IDENTIFY_TIMEOUT: Duration = Duration::from_secs(20);

/// The kind and version a `--help` banner names, if it names a slicer.
pub fn identify(banner: &str) -> Option<(SlicerKind, String)> {
    let lower = banner.to_ascii_lowercase();
    let (kind, at, len) = [
        (SlicerKind::OrcaSlicer, "orcaslicer"),
        (SlicerKind::PrusaSlicer, "prusaslicer"),
    ]
    .into_iter()
    .filter_map(|(k, name)| lower.find(name).map(|i| (k, i, name.len())))
    .min_by_key(|(_, i, _)| *i)?;
    let rest = banner[at + len..].trim_start_matches(['-', '_', ' ', 'v', 'V']);
    let version: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, ':' | ',' | ';' | '(' | ')'))
        .take(64)
        .collect();
    let version = if version.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        version
    } else {
        "unknown".to_owned()
    };
    Some((kind, version))
}

/// The program names looked for on the `PATH`, in order.
fn path_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &[
            "orca-slicer.exe",
            "prusa-slicer-console.exe",
            "prusa-slicer.exe",
        ]
    } else {
        &["orca-slicer", "OrcaSlicer", "prusa-slicer", "PrusaSlicer"]
    }
}

/// Where to look, in order, with `lookup` reading the environment, and
/// how each place counts.
pub fn candidates(lookup: &dyn Fn(&str) -> Option<String>) -> Vec<(PathBuf, How)> {
    let mut out = Vec::new();
    if cfg!(windows) {
        let mut bases = Vec::new();
        for var in ["ProgramFiles", "ProgramW6432"] {
            if let Some(v) = lookup(var) {
                bases.push(PathBuf::from(v));
            }
        }
        if let Some(v) = lookup("LOCALAPPDATA") {
            bases.push(PathBuf::from(v).join("Programs"));
        }
        for base in &bases {
            out.push((
                base.join("OrcaSlicer").join("orca-slicer.exe"),
                How::InstallFolder,
            ));
        }
        for base in &bases {
            out.push((
                base.join("Prusa3D")
                    .join("PrusaSlicer")
                    .join("prusa-slicer-console.exe"),
                How::InstallFolder,
            ));
        }
    }
    if let Some(path) = lookup("PATH") {
        for name in path_names() {
            for dir in std::env::split_paths(&path) {
                if dir.is_absolute() {
                    out.push((dir.join(name), How::Path));
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|(p, _)| seen.insert(p.clone()));
    out
}

/// Ask `program` who it is.
pub async fn probe(runner: &dyn Runner, program: &Path, scratch: &Path) -> Option<Found> {
    if !program.is_file() {
        return None;
    }
    let banner = runner.identify(program, scratch, IDENTIFY_TIMEOUT).await?;
    let (kind, version) = identify(&banner)?;
    Some(Found {
        kind,
        version,
        path: program.to_owned(),
    })
}

/// The slicer to use, and how it was found: the given program if there is
/// one (the override or the person's choice; nothing else is tried),
/// else the first of `candidates` (see [`candidates`]) that answers.
pub async fn find(
    runner: &dyn Runner,
    given: Option<(&Path, How)>,
    candidates: &[(PathBuf, How)],
    scratch: &Path,
) -> Option<(Found, How)> {
    if let Some((p, how)) = given {
        return probe(runner, p, scratch).await.map(|f| (f, how));
    }
    for (c, how) in candidates {
        if let Some(found) = probe(runner, c, scratch).await {
            return Some((found, *how));
        }
    }
    None
}
