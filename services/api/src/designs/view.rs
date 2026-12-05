//! A design and a version as callers see them: exactly `Design` and
//! `DesignVersion` of `mcp-tools.md`, "Design tools: schemas", for the
//! tools and the HTTP routes alike. File IDs and numbers only, never a
//! file's bytes.

use serde_json::{Value, json};

use super::intake;
use super::machine::{Source, State, VersionState, source_str, state_str};
use super::store::{DesignRow, VersionRow};
use super::{MAX_PHOTOS, MIN_PHOTOS, RECOMMENDED_PHOTOS};
use crate::db::from_epoch;

/// The worker run in progress, as `Design.progress` shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// The task (`cad.build`).
    pub task: String,
    /// Its stage.
    pub stage: String,
    /// Done so far.
    pub fraction: f64,
    /// For people.
    pub message: Option<String>,
    /// Waiting for the PC's workers.
    pub queued: bool,
}

impl Progress {
    /// A run that is waiting.
    pub fn queued(task: &str) -> Self {
        Progress {
            task: task.to_owned(),
            stage: "queued".into(),
            fraction: 0.0,
            message: None,
            queued: true,
        }
    }

    /// As JSON.
    pub fn json(&self) -> Value {
        json!({
            "task": self.task,
            "stage": self.stage,
            "fraction": self.fraction.clamp(0.0, 1.0),
            "message": self.message,
            "queued": self.queued,
        })
    }
}

fn actor_json(a: &super::store::Actor) -> Value {
    json!({"kind": a.kind.as_str(), "id": a.id})
}

/// Is this version usable for printing and preview: built or approved?
pub fn is_built(v: &VersionRow) -> bool {
    matches!(v.state, VersionState::Built | VersionState::Approved)
}

/// `Design`.
pub fn design(
    row: &DesignRow,
    versions: &[VersionRow],
    photos: usize,
    progress: Option<Progress>,
) -> Value {
    let capture = (row.d.source == Source::Photos).then(|| {
        json!({
            "photos": photos,
            "min_photos": MIN_PHOTOS,
            "recommended_photos": RECOMMENDED_PHOTOS,
            "max_photos": MAX_PHOTOS,
            "scale_bar_mm": row.d.scale_bar_mm,
        })
    });
    let progress = row.d.run.as_ref().map(|r| {
        progress
            .filter(|p| p.task == r.task)
            .unwrap_or_else(|| Progress::queued(&r.task))
            .json()
    });
    let approved: Vec<u32> = versions
        .iter()
        .filter(|v| v.state == VersionState::Approved)
        .map(|v| v.version)
        .collect();
    json!({
        "design_id": row.design_id,
        "project_id": row.project_id,
        "name": row.d.name,
        "source": source_str(row.d.source),
        "state": state_str(row.state),
        "state_reason": row.d.state_reason.as_ref().map(|r| json!({"code": r.code, "message": r.message})),
        "description": row.d.description,
        "model_file_id": row.d.model_file_id,
        "capture": capture,
        "progress": progress,
        "scan": row.d.scan,
        "intake": intake::view(row.d.source, &row.d.answers),
        "latest_version": versions.last().map(|v| v.version),
        "approved_versions": approved,
        "created_by": actor_json(&row.d.created_by),
        "created_at": from_epoch(row.created_at),
        "updated_at": from_epoch(row.updated_at),
    })
}

/// `DesignVersion`.
pub fn version(v: &VersionRow) -> Value {
    let f = &v.v.files;
    json!({
        "version_id": v.version_id,
        "design_id": v.design_id,
        "version": v.version,
        "parent_version": v.v.parent_version,
        "state": v.state.as_str(),
        "change": {"kind": v.v.change_kind, "summary": v.v.change_summary},
        "document": v.v.document,
        "document_sha256": v.v.document_sha256,
        "files": {"step": f.step, "stl": f.stl, "threemf": f.threemf, "glb": f.glb, "plate": f.plate},
        "renders": v.v.renders,
        "key_dimensions": v.v.key_dimensions,
        "bounding_box_mm": v.v.bounding_box_mm,
        "volume_mm3": v.v.volume_mm3,
        "target": v.v.target,
        "fits_target": v.v.fits_target,
        "pieces": v.v.pieces,
        "warnings": v.v.warnings,
        "errors": v.v.errors,
        // The hashes the approval recorded, by output name: what the
        // person approved, and the only bytes that can be sliced.
        "approved": v.v.approved.as_ref().map(|a| json!({"by": a.by, "at": from_epoch(a.at), "hashes": a.hashes})),
        "created_by": actor_json(&v.v.created_by),
        "created_at": from_epoch(v.created_at),
    })
}

/// One line about a design, for a tool's summary.
pub fn summary(row: &DesignRow) -> String {
    let mut s = format!(
        "Design {} ({}) is {}",
        row.d.name,
        row.design_id,
        state_str(row.state)
    );
    if let Some(r) = &row.d.state_reason {
        s.push_str(&format!(": {}", r.message.trim_end_matches('.')));
    }
    s.push('.');
    match row.state {
        State::Capturing => s.push_str(
            " The person takes the photos in the capture card; poll get_design for the scan.",
        ),
        State::Reconstructing | State::Cleaning | State::Modeling => {
            s.push_str(" A worker run is under way; poll get_design.")
        }
        State::Intake => {
            if intake::complete(row.d.source, &row.d.answers) {
                s.push_str(" Intake is complete: submit the first version with update_design.");
            } else {
                s.push_str(" Ask the intake questions and record the answers with answer_intake.");
            }
        }
        State::Review => s.push_str(
            " Show it with render_preview; only the person approves it for printing, in the app.",
        ),
        _ => {}
    }
    s
}
