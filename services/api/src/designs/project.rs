//! A design in its project (`projects.md`): the manifest's copy of the
//! design and its versions, and every file made for it, placed in the
//! project folder by role (`photos/`, `scans/`, `cad/`, `models/`,
//! `renders/`). The files store keeps serving each file by its ID; the
//! project folder holds the same bytes (a hard link, or a copy).

use std::collections::HashSet;
use std::path::Path;

use super::store::{Actor, DesignRow, VersionRow};
use crate::activity::Entry;
use crate::error::ServiceError;
use crate::projects::manifest::{
    Approval, Design, FileEntry, FileFrom, FromKind, Manifest, Role, Version,
};
use crate::projects::{self, folder};
use crate::state::AppState;

/// A file to add to the design's project.
#[derive(Clone, Debug)]
pub struct NewFile {
    /// `fil_…`, already in the files store.
    pub file_id: String,
    /// Where it goes, e.g. `scans/<design_id>/clean.stl`; made unique if
    /// taken.
    pub path: String,
    /// Its role (the path's first folder).
    pub role: Role,
    /// SHA-256, hex.
    pub sha256: String,
    /// Its size.
    pub bytes: u64,
    /// Its media type.
    pub media_type: String,
    /// Where it came from.
    pub kind: FromKind,
    /// The version it was made for, if any.
    pub version: Option<u32>,
    /// Who made it.
    pub created_by: Actor,
}

/// `path`, or `path` with `-2`, `-3` … before its extension, whichever is
/// not taken (compared without regard to case, as Windows does).
fn free_path(path: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(&path.to_lowercase()) {
        return path.to_owned();
    }
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    for n in 2.. {
        let candidate = format!("{dir}/{stem}-{n}{ext}");
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    unreachable!("some suffix is free")
}

/// Write the design's entry (state and versions) into its project's
/// manifest, add `new` files (placed in the folder first) and drop
/// `removed` ones (and their bytes in the folder). `entries` are logged
/// with the change.
pub async fn sync(
    app: &AppState,
    row: &DesignRow,
    versions: &[VersionRow],
    new: Vec<NewFile>,
    removed: Vec<String>,
    entries: Vec<Entry>,
) -> Result<(), ServiceError> {
    let files_dir = app.files.dir().to_owned();
    let design_id = row.design_id.clone();
    let design = (row.d.name.clone(), row.d.source, row.state);
    let versions = versions.to_vec();
    let now = app.clock.now();
    projects::change_for_design(app, &row.project_id, move |m: &mut Manifest, dir: &Path| {
        for id in &removed {
            if let Some(i) = m.files.iter().position(|f| &f.file_id == id) {
                let f = m.files.remove(i);
                let _ = std::fs::remove_file(folder::join(dir, &f.path));
            }
        }
        let mut taken: HashSet<String> = m.files.iter().map(|f| f.path.to_lowercase()).collect();
        for f in new {
            if m.files.iter().any(|e| e.file_id == f.file_id) {
                continue;
            }
            let path = free_path(&f.path, &taken);
            let to = folder::join(dir, &path);
            if to.exists() {
                // Left by a change that did not finish: not in the manifest.
                let _ = std::fs::remove_file(&to);
            }
            folder::link_or_copy(&files_dir.join(&f.file_id), &to)
                .map_err(|e| ServiceError::Unavailable(format!("projects folder: {e}")))?;
            taken.insert(path.to_lowercase());
            m.files.push(FileEntry {
                file_id: f.file_id,
                role: f.role,
                path,
                sha256: f.sha256,
                bytes: f.bytes,
                media_type: f.media_type.chars().take(127).collect(),
                created_by: f.created_by.manifest(),
                created_at: now,
                from: FileFrom {
                    kind: f.kind,
                    design_id: (f.kind != FromKind::Upload).then(|| design_id.clone()),
                    version: f.version,
                    job_id: None,
                },
            });
        }
        let versions: Vec<Version> = versions
            .iter()
            .filter_map(|v| {
                let document = m
                    .files
                    .iter()
                    .find(|f| f.file_id == v.v.document_file_id)?
                    .path
                    .clone();
                Some(Version {
                    version: v.version,
                    version_id: v.version_id.clone(),
                    state: v.state,
                    change_summary: v.v.change_summary.chars().take(500).collect(),
                    document,
                    created_by: v.v.created_by.manifest(),
                    created_at: crate::db::from_epoch(v.created_at),
                    approved: v.v.approved.as_ref().map(|a| Approval {
                        by: a.by.clone(),
                        at: crate::db::from_epoch(a.at),
                    }),
                })
            })
            .collect();
        let entry = Design {
            design_id: design_id.clone(),
            name: design.0,
            source: design.1,
            state: design.2,
            versions,
        };
        match m.designs.iter_mut().find(|d| d.design_id == design_id) {
            Some(d) => *d = entry,
            None => m.designs.push(entry),
        }
        Ok(((), entries))
    })
    .await
}

/// The path of a version's file in the project.
pub fn version_path(role: Role, design_id: &str, version: u32, name: &str) -> String {
    format!("{}/{design_id}/v{version}/{name}", role.folder())
}

/// The path of a scan's file in the project.
pub fn scan_path(role: Role, design_id: &str, name: &str) -> String {
    match role {
        Role::Render => format!("renders/{design_id}/scan/{name}"),
        _ => format!("{}/{design_id}/{name}", role.folder()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_path_adds_a_suffix_without_regard_to_case() {
        let mut taken = HashSet::new();
        assert_eq!(free_path("scans/d/raw.ply", &taken), "scans/d/raw.ply");
        taken.insert("scans/d/raw.ply".to_owned());
        assert_eq!(free_path("scans/d/RAW.ply", &taken), "scans/d/RAW-2.ply");
        taken.insert("scans/d/raw-2.ply".to_owned());
        assert_eq!(free_path("scans/d/raw.ply", &taken), "scans/d/raw-3.ply");
    }
}
