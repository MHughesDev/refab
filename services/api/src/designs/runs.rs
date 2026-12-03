//! The worker runs a design starts, and what each run's end does to the
//! design (`photos-to-cad.md`, "The flow", "Errors and retries";
//! `job-lifecycle.md`, "Design states"): the system's transitions.
//!
//! Every run of a design is followed by a task that waits for its end
//! ([`follow`]); after a restart the designs with a run are followed again
//! ([`resume`]), and the host answers an ended run from its database. A
//! run that is not the design's current one any more (the design was
//! abandoned) changes nothing.

use std::collections::BTreeMap;
use std::time::Duration;

use refab_protocol::worker::tasks::{
    BuildParams, CleanScaleParams, Export, RenderParams, RenderPx, ScaleCard, View,
};
use refab_protocol::worker::{ErrorCode, RunId, RunPath, Task, TaskParams};
use serde_json::{Map, Value, json};

use super::machine::{Source, State, VersionState};
use super::project::{self, NewFile};
use super::store::{self, Actor, DesignRow, Reason, RunRef, VersionRow};
use super::{LOCK, Runtime};
use crate::db::ts;
use crate::error::ServiceError;
use crate::projects::manifest::{FromKind, Role};
use crate::state::AppState;
use crate::workers::{InputFile, InputFiles, RunOutcome, RunRequest, RunState, SubmitError};

/// How long a follow-up run waits between tries while the PC's workers
/// are full (`busy`), and how many tries it makes.
const BUSY_RETRY: Duration = Duration::from_secs(15);
const BUSY_TRIES: u32 = 40;

/// Errors after which a scan goes back to `capturing` for more photos.
const MORE_PHOTOS: &[&str] = &[
    "scale_card_not_found",
    "too_few_photos_registered",
    "scale_inconsistent",
    "mesh_empty",
    "ground_not_found",
];

fn code_str(code: Option<ErrorCode>) -> String {
    code.and_then(|c| serde_json::to_value(c).ok())
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "internal".into())
}

/// What the person is told for a scan or model that did not come through
/// (`photos-to-cad.md`, "Errors and retries").
fn scan_message(code: &str) -> &'static str {
    match code {
        "scale_card_not_found" | "mesh_empty" | "ground_not_found" => {
            "The card or the object was not seen well enough: take more photos with the card in view, the card flat and the object on it."
        }
        "too_few_photos_registered" => {
            "Not enough overlap: take more photos, closer together, in the two rings."
        }
        "scale_inconsistent" => {
            "The card seems to have moved or bent: flatten it, keep it still, and add photos; or start a new design."
        }
        "timed_out" | "memory_exceeded" => {
            "Too much for this PC: try about 40 photos, or design from measurements."
        }
        "disk_full" => "Free some space on the PC's disk and try again.",
        "busy" => "The PC's workers stayed busy; start a new design later.",
        "cancelled" => "The run was cancelled.",
        _ => {
            "The scan or model could not be processed on this PC: start a new design, or design from measurements."
        }
    }
}

fn path(p: &str) -> RunPath {
    RunPath::parse(p).expect("the service's run paths are valid")
}

fn input(file_id: &str, p: &str) -> InputFiles {
    InputFiles::File(InputFile {
        file_id: file_id.to_owned(),
        path: path(p),
    })
}

const VIEWS: [View; 4] = [View::Iso, View::Front, View::Top, View::Right];

fn params(p: TaskParams) -> Map<String, Value> {
    p.to_object()
}

/// `photogrammetry.reconstruct` for a design's photos (the host chooses
/// the pipeline by the tier).
pub fn reconstruct_request(
    design_id: &str,
    photos: &[String],
    scale_bar_mm: f64,
    full: bool,
) -> RunRequest {
    let files = photos
        .iter()
        .enumerate()
        .map(|(i, f)| InputFile {
            file_id: f.clone(),
            path: path(&format!("in/photos/{:04}.jpg", i + 1)),
        })
        .collect();
    let mut p = Map::new();
    p.insert("max_image_px".into(), json!(if full { 3200 } else { 2000 }));
    p.insert("scale_card".into(), json!("v1"));
    p.insert("scale_bar_mm".into(), json!(scale_bar_mm));
    RunRequest {
        task: Task::PhotogrammetryReconstruct,
        inputs: BTreeMap::from([("photos".to_owned(), InputFiles::Files(files))]),
        params: p,
        design_id: Some(design_id.to_owned()),
        limits: None,
    }
}

/// `mesh.clean_scale` on a reconstruction's outputs.
fn clean_request(design_id: &str, mesh: &str, markers: &str) -> RunRequest {
    RunRequest {
        task: Task::MeshCleanScale,
        inputs: BTreeMap::from([
            ("mesh".to_owned(), input(mesh, "in/mesh.ply")),
            ("markers".to_owned(), input(markers, "in/markers.json")),
        ]),
        params: params(TaskParams::MeshCleanScale(CleanScaleParams {
            scale_card: ScaleCard::V1,
            target_faces: 500_000,
            cad_faces: 20_000,
            renders: VIEWS.to_vec(),
            render_px: RenderPx::DEFAULT,
        })),
        design_id: Some(design_id.to_owned()),
        limits: None,
    }
}

/// `mesh.prepare` (STL, 3MF, OBJ, PLY) or `cad.inspect` (STEP) on an
/// uploaded model.
pub fn prepare_request(design_id: &str, file_id: &str, name: &str, kind: &str) -> RunRequest {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let step = kind == "cad" || matches!(ext.as_str(), "step" | "stp");
    let ext = match ext.as_str() {
        "stl" | "3mf" | "obj" | "ply" if !step => ext,
        _ if step => "step".into(),
        _ => "stl".into(),
    };
    let p = TaskParams::MeshPrepare(RenderParams {
        renders: VIEWS.to_vec(),
        render_px: RenderPx::DEFAULT,
    });
    RunRequest {
        task: if step {
            Task::CadInspect
        } else {
            Task::MeshPrepare
        },
        inputs: BTreeMap::from([(
            "model".to_owned(),
            input(file_id, &format!("in/model.{ext}")),
        )]),
        params: params(p),
        design_id: Some(design_id.to_owned()),
        limits: None,
    }
}

/// `cad.build` of a version's document with its references, for `target`.
pub fn build_request(
    design_id: &str,
    document_file_id: &str,
    references: BTreeMap<String, InputFile>,
    target: Option<refab_protocol::worker::tasks::Target>,
    mesh_only: bool,
) -> RunRequest {
    let mut exports = vec![Export::Stl, Export::ThreeMf, Export::Glb];
    if !mesh_only {
        exports.insert(0, Export::Step);
    }
    RunRequest {
        task: Task::CadBuild,
        inputs: BTreeMap::from([
            (
                "document".to_owned(),
                input(document_file_id, "in/document.json"),
            ),
            ("references".to_owned(), InputFiles::ById(references)),
        ]),
        params: params(TaskParams::CadBuild(BuildParams {
            exports,
            renders: VIEWS.to_vec(),
            render_px: RenderPx::DEFAULT,
            target,
        })),
        design_id: Some(design_id.to_owned()),
        limits: None,
    }
}

/// Follow `run_id` of `design_id` until it ends, then apply its end.
pub fn follow(app: &AppState, design_id: String, run_id: RunId, task: &str) {
    if let Some(rt) = app.designs.get() {
        rt.track(&design_id, &run_id, task);
    }
    let app = app.clone();
    tokio::spawn(async move {
        let Some(rt) = app.designs.get().cloned() else {
            return;
        };
        let outcome = rt.runner.wait(&run_id).await;
        if let Err(e) = finished(&app, &design_id, &run_id, outcome).await {
            tracing::error!(error = %e, design = %design_id, "a design's worker run could not be applied");
        }
    });
}

/// After a start: follow again every design's run in progress.
pub async fn resume(app: &AppState) -> Result<(), ServiceError> {
    let mut tx = app.db.read().await?;
    let rows = store::with_runs(&mut tx).await?;
    tx.rollback().await?;
    for row in rows {
        if let Some(r) = &row.d.run
            && let Ok(id) = RunId::parse(&r.run_id)
        {
            follow(app, row.design_id.clone(), id, &r.task);
        }
    }
    Ok(())
}

/// Queue `request` as the design's run and follow it. Busy: tried again
/// in the background (the design stays where it is); any other refusal
/// fails the design. The caller holds no write transaction.
pub fn submit_followup(app: &AppState, design_id: String, request: RunRequest) {
    let app = app.clone();
    tokio::spawn(async move {
        let Some(rt) = app.designs.get().cloned() else {
            return;
        };
        let mut tries = 0;
        let result = loop {
            match rt.runner.submit(request.clone()).await {
                Err(SubmitError::Busy) if tries < BUSY_TRIES => {
                    tries += 1;
                    tokio::time::sleep(BUSY_RETRY).await;
                }
                other => break other,
            }
        };
        if let Err(e) = attach(&app, &rt, &design_id, request.task, result).await {
            tracing::error!(error = %e, design = %design_id, "a design's follow-up run could not start");
        }
    });
}

async fn attach(
    app: &AppState,
    rt: &Runtime,
    design_id: &str,
    task: Task,
    result: Result<RunId, SubmitError>,
) -> Result<(), ServiceError> {
    let _g = LOCK.lock().await;
    let mut tx = app.db.write().await?;
    let Some(mut row) = store::load(&mut tx, design_id).await? else {
        return Ok(());
    };
    if super::machine::is_final(row.state) || row.d.run.is_some() {
        tx.rollback().await?;
        if result.is_ok() {
            rt.runner.cancel_design(design_id);
        }
        return Ok(());
    }
    let now = ts(app.clock.now());
    match result {
        Ok(run_id) => {
            row.d.run = Some(RunRef {
                run_id: run_id.to_string(),
                task: task.as_str().to_owned(),
            });
            row.updated_at = now;
            store::save(&mut tx, &row).await?;
            tx.commit().await?;
            follow(app, design_id.to_owned(), run_id, task.as_str());
        }
        Err(e) => {
            let code = match &e {
                SubmitError::Busy => "busy",
                SubmitError::EngineMissing => "engine_missing",
                _ => "internal",
            };
            let reason = Reason::new(code, scan_message(code));
            let from = row.state;
            store::transition(
                &mut tx,
                &mut row,
                State::Failed,
                &Actor::system(),
                Some(reason),
                now,
            )
            .await?;
            store::save(&mut tx, &row).await?;
            let versions = store::versions(&mut tx, design_id).await?;
            tx.commit().await?;
            project::sync(app, &row, &versions, Vec::new(), Vec::new(), Vec::new()).await?;
            super::events::announce(app, from, &row, &versions).await;
        }
    }
    Ok(())
}

/// The project files a run's outputs become.
fn placed(outcome: &RunOutcome, design_id: &str, version: Option<u32>) -> Vec<NewFile> {
    let mut out = Vec::new();
    for o in &outcome.outputs {
        let name = o.name.as_str();
        let (role, file) = match (outcome.task, name) {
            (Task::PhotogrammetryReconstruct, "mesh") => (Role::Scan, "raw.ply".to_owned()),
            (Task::PhotogrammetryReconstruct, "cameras") => (Role::Scan, "cameras.json".to_owned()),
            (Task::PhotogrammetryReconstruct, "markers") => (Role::Scan, "markers.json".to_owned()),
            (_, "clean") => (Role::Scan, "clean.stl".to_owned()),
            (_, "cad_mesh") => (Role::Scan, "cad_mesh.stl".to_owned()),
            (_, "preview" | "glb") => (Role::Render, "preview.glb".to_owned()),
            (_, "step") => (Role::Cad, "part.step".to_owned()),
            (_, "stl") => (Role::Model, "part.stl".to_owned()),
            (_, "3mf") => (Role::Model, "part.3mf".to_owned()),
            (_, "plate") => (Role::Model, "plate.3mf".to_owned()),
            (_, n) if n.starts_with("render_") => {
                (Role::Render, format!("{}.png", &n["render_".len()..]))
            }
            (_, n) if n.starts_with("piece_") => (Role::Model, format!("{n}.stl")),
            _ => continue,
        };
        let (path, kind) = match version {
            Some(v) => (
                project::version_path(role, design_id, v, &file),
                FromKind::DesignVersion,
            ),
            None => (project::scan_path(role, design_id, &file), FromKind::Scan),
        };
        out.push(NewFile {
            file_id: o.file_id.clone(),
            path,
            role,
            sha256: o.sha256.clone(),
            bytes: o.bytes,
            media_type: o.media_type.clone(),
            kind,
            version,
            created_by: Actor::system(),
        });
    }
    out
}

fn output<'a>(outcome: &'a RunOutcome, name: &str) -> Option<&'a str> {
    outcome
        .outputs
        .iter()
        .find(|o| o.name.as_str() == name)
        .map(|o| o.file_id.as_str())
}

fn renders(outcome: &RunOutcome) -> Vec<Value> {
    ["iso", "front", "top", "right"]
        .iter()
        .filter_map(|v| {
            output(outcome, &format!("render_{v}")).map(|f| json!({"view": v, "file_id": f}))
        })
        .collect()
}

fn warnings(outcome: &RunOutcome) -> Vec<Value> {
    outcome
        .warnings
        .iter()
        .map(|w| json!({"code": w.code.as_str(), "message": w.message}))
        .collect()
}

/// A failed scan or model: back to `capturing` for more photos, or
/// `failed`.
async fn fail_scan(
    tx: &mut crate::db::Tx,
    row: &mut DesignRow,
    outcome: &RunOutcome,
    now: i64,
) -> Result<(), ServiceError> {
    let code = if outcome.state == RunState::Cancelled {
        "cancelled".to_owned()
    } else {
        code_str(outcome.code)
    };
    if row.d.source == Source::Photos && MORE_PHOTOS.contains(&code.as_str()) {
        let reason = Reason::new(
            "more_photos_needed",
            format!("{} ({code})", scan_message(&code)),
        );
        store::transition(
            tx,
            row,
            State::Capturing,
            &Actor::system(),
            Some(reason),
            now,
        )
        .await
    } else {
        let reason = Reason::new(code.clone(), scan_message(&code));
        store::transition(tx, row, State::Failed, &Actor::system(), Some(reason), now).await
    }
}

/// Apply the end of `run_id` to design `design_id`.
pub async fn finished(
    app: &AppState,
    design_id: &str,
    run_id: &RunId,
    outcome: Option<RunOutcome>,
) -> Result<(), ServiceError> {
    let _g = LOCK.lock().await;
    let rt = app.designs.get().cloned();
    let mut tx = app.db.write().await?;
    let Some(mut row) = store::load(&mut tx, design_id).await? else {
        return Ok(());
    };
    if row.d.run.as_ref().map(|r| r.run_id.as_str()) != Some(run_id.as_str()) {
        tx.rollback().await?;
        return Ok(());
    }
    let from = row.state;
    let task = row.d.run.take().map(|r| r.task);
    if let Some(rt) = &rt {
        rt.forget(design_id);
    }
    let now = ts(app.clock.now());
    let mut versions = store::versions(&mut tx, design_id).await?;
    let outcome = outcome.unwrap_or_else(|| RunOutcome {
        run_id: run_id.clone(),
        task: task
            .and_then(|t| serde_json::from_value(Value::from(t)).ok())
            .unwrap_or(Task::NoopEcho),
        tier: refab_protocol::worker::Tier::Cpu,
        state: RunState::Failed,
        code: Some(ErrorCode::Internal),
        message: Some("The worker run was lost.".into()),
        outputs: Vec::new(),
        data: None,
        warnings: Vec::new(),
        detail: None,
        attempts: 0,
        worker_version: None,
        fallback_run_id: None,
    });

    // A GPU run that failed is done again once on the CPU: follow that.
    if outcome.state == RunState::Failed
        && let Some(fallback) = outcome.fallback_run_id.clone()
    {
        row.d.run = Some(RunRef {
            run_id: fallback.to_string(),
            task: outcome.task.as_str().to_owned(),
        });
        row.d.fell_back = true;
        row.updated_at = now;
        store::save(&mut tx, &row).await?;
        tx.commit().await?;
        follow(app, design_id.to_owned(), fallback, outcome.task.as_str());
        return Ok(());
    }

    let ok = outcome.state == RunState::Succeeded;
    let data = outcome.data.clone().unwrap_or_default();
    let mut new_files = Vec::new();
    let mut followup = None;
    match outcome.task {
        Task::PhotogrammetryReconstruct if row.state == State::Reconstructing => {
            match (ok, output(&outcome, "mesh"), output(&outcome, "markers")) {
                (true, Some(mesh), Some(markers)) => {
                    new_files = placed(&outcome, design_id, None);
                    row.d.scan_tier = Some(crate::workers::tier::tier_str(outcome.tier).into());
                    row.d.scan_pipeline = data
                        .get("pipeline")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    followup = Some(clean_request(design_id, mesh, markers));
                    store::transition(
                        &mut tx,
                        &mut row,
                        State::Cleaning,
                        &Actor::system(),
                        None,
                        now,
                    )
                    .await?;
                }
                _ => fail_scan(&mut tx, &mut row, &outcome, now).await?,
            }
        }
        Task::MeshCleanScale | Task::MeshPrepare | Task::CadInspect
            if row.state == State::Cleaning =>
        {
            match (ok, output(&outcome, "clean"), output(&outcome, "preview")) {
                (true, Some(clean), Some(preview)) => {
                    new_files = placed(&outcome, design_id, None);
                    let quality = match (row.d.source, row.d.scan_pipeline.as_deref()) {
                        (Source::Photos, Some("full")) => "full",
                        (Source::Photos, _) => "draft",
                        _ => "model",
                    };
                    row.d.scan_cad_mesh = output(&outcome, "cad_mesh").map(str::to_owned);
                    row.d.scan = Some(json!({
                        "mesh_file_id": clean,
                        "preview_file_id": preview,
                        "renders": renders(&outcome),
                        "bounding_box_mm": data.get("bounding_box_mm").cloned().unwrap_or(json!({"x": 0, "y": 0, "z": 0})),
                        "volume_mm3": data.get("volume_mm3").and_then(Value::as_f64),
                        "quality": quality,
                        "tier": row.d.scan_tier,
                        "fell_back": row.d.fell_back,
                        "scale": data.get("scale").cloned().unwrap_or(Value::Null),
                        "units_suspect": data.get("units_suspect").and_then(Value::as_bool).unwrap_or(false),
                    }));
                    store::transition(
                        &mut tx,
                        &mut row,
                        State::Intake,
                        &Actor::system(),
                        None,
                        now,
                    )
                    .await?;
                }
                _ => fail_scan(&mut tx, &mut row, &outcome, now).await?,
            }
        }
        Task::CadBuild if row.state == State::Modeling => {
            let Some(v) = versions
                .iter_mut()
                .find(|v| v.v.run_id.as_deref() == Some(run_id.as_str()))
            else {
                return Err(ServiceError::Internal(
                    "a build ended for no version".into(),
                ));
            };
            if ok && output(&outcome, "stl").is_some() {
                built(v, &outcome, &data);
                new_files = placed(&outcome, design_id, Some(v.version));
                store::save_version(&mut tx, v).await?;
                store::transition(
                    &mut tx,
                    &mut row,
                    State::Review,
                    &Actor::system(),
                    None,
                    now,
                )
                .await?;
            } else {
                let code = code_str(outcome.code);
                v.state = VersionState::BuildFailed;
                v.v.errors = build_errors(&outcome, &code);
                v.v.warnings = warnings(&outcome);
                store::save_version(&mut tx, v).await?;
                let back = row.d.prior_state.unwrap_or(State::Intake);
                let reason = Reason::new(
                    "build_failed",
                    format!("Version {} could not be built ({code}).", v.version),
                );
                store::transition(&mut tx, &mut row, back, &Actor::system(), Some(reason), now)
                    .await?;
            }
            row.d.prior_state = None;
        }
        _ => {}
    }
    row.updated_at = now;
    store::save(&mut tx, &row).await?;
    tx.commit().await?;
    project::sync(app, &row, &versions, new_files, Vec::new(), Vec::new()).await?;
    super::events::announce(app, from, &row, &versions).await;
    if let Some(request) = followup {
        submit_followup(app, design_id.to_owned(), request);
    }
    Ok(())
}

/// Fill a version from its build's outputs and data.
fn built(v: &mut VersionRow, outcome: &RunOutcome, data: &Map<String, Value>) {
    v.state = VersionState::Built;
    v.v.files = store::VersionFiles {
        step: output(outcome, "step").map(str::to_owned),
        stl: output(outcome, "stl").map(str::to_owned),
        threemf: output(outcome, "3mf").map(str::to_owned),
        glb: output(outcome, "glb").map(str::to_owned),
        plate: output(outcome, "plate").map(str::to_owned),
    };
    v.v.renders = renders(outcome);
    v.v.key_dimensions = data
        .get("key_dimensions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    v.v.bounding_box_mm = data.get("bounding_box_mm").cloned();
    v.v.volume_mm3 = data.get("volume_mm3").and_then(Value::as_f64);
    v.v.fits_target = data.get("fits_target").and_then(Value::as_bool);
    v.v.pieces = data
        .get("pieces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|p| {
            let index = p["index"].as_u64().unwrap_or(0);
            json!({
                "index": index,
                "kind": p["kind"],
                "file_id": output(outcome, &format!("piece_{index}")),
                "bounding_box_mm": p["bounding_box_mm"],
                "fits_target": p["fits_target"],
            })
        })
        .collect();
    v.v.warnings = warnings(outcome);
    v.v.errors = Vec::new();
}

// --- A failed build's errors ------------------------------------------------------------------

/// The most characters of a worker error's message kept on a version.
const MAX_MESSAGE_CHARS: usize = 300;
/// The most characters of a worker error's path kept on a version.
const MAX_PATH_CHARS: usize = 256;

/// A failed build's errors for its version (`photos-to-cad.md`,
/// "Modeling"): the CAD worker's `detail.errors`, each field checked as
/// untrusted text, at most 20; else one error with the run's code and
/// message.
fn build_errors(outcome: &RunOutcome, run_code: &str) -> Vec<Value> {
    let from_worker: Vec<Value> = outcome
        .detail
        .as_ref()
        .and_then(|d| d.get("errors"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| worker_error(e, run_code))
        .take(refab_protocol::design::MAX_ERRORS)
        .collect();
    if !from_worker.is_empty() {
        return from_worker;
    }
    let message = outcome
        .message
        .as_deref()
        .map(plain_message)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "The build failed.".into());
    vec![json!({"code": run_code, "path": "", "feature_id": null, "message": message})]
}

/// One of the worker's errors, as a version keeps it: a code outside the
/// design error codes becomes the run's, a path that is not a plain JSON
/// Pointer into a document becomes `""`, a feature that is not a valid
/// name none, and the message one plain line.
fn worker_error(e: &Value, run_code: &str) -> Option<Value> {
    let e = e.as_object()?;
    let code = e
        .get("code")
        .cloned()
        .and_then(|c| serde_json::from_value::<refab_protocol::design::DesignErrorCode>(c).ok())
        .and_then(|c| serde_json::to_value(c).ok())
        .unwrap_or_else(|| Value::from(run_code));
    let path = e
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| document_pointer(p))
        .unwrap_or("");
    let feature_id = e
        .get("feature_id")
        .and_then(Value::as_str)
        .and_then(refab_protocol::design::Name::parse)
        .map(|n| n.as_str().to_owned());
    let message = e
        .get("message")
        .and_then(Value::as_str)
        .map(plain_message)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "The CAD kernel could not build this.".into());
    Some(json!({"code": code, "path": path, "feature_id": feature_id, "message": message}))
}

/// `""`, or a JSON Pointer of at most 256 characters made of what a design
/// document's keys, names and indices are made of.
fn document_pointer(p: &str) -> bool {
    p.is_empty()
        || (p.starts_with('/')
            && p.len() <= MAX_PATH_CHARS
            && p.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '/' | '_' | '~')
            }))
}

/// A worker's message as one plain line: control characters as spaces,
/// secrets masked, anything that looks like a file path `[path]`, at most
/// 300 characters.
fn plain_message(m: &str) -> String {
    let one_line: String = m
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let masked = crate::telemetry::redact(&one_line);
    let words: Vec<&str> = masked
        .split_whitespace()
        .map(|w| {
            if w.contains('/') || w.contains('\\') {
                "[path]"
            } else {
                w
            }
        })
        .collect();
    let line = words.join(" ");
    if line.chars().count() <= MAX_MESSAGE_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_MESSAGE_CHARS - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use refab_protocol::worker::{ErrorCode, RunId, Task, Tier};
    use serde_json::{Value, json};

    use super::*;

    fn failed(detail: Option<Value>, message: &str) -> RunOutcome {
        RunOutcome {
            run_id: RunId::parse(&crate::ids::new_id("wrk")).unwrap(),
            task: Task::CadBuild,
            tier: Tier::Cpu,
            state: RunState::Failed,
            code: Some(ErrorCode::GeometryFailed),
            message: Some(message.into()),
            outputs: Vec::new(),
            data: None,
            warnings: Vec::new(),
            detail: detail.and_then(|d| d.as_object().cloned()),
            attempts: 1,
            worker_version: None,
            fallback_run_id: None,
        }
    }

    #[test]
    fn the_workers_errors_are_kept() {
        let o = failed(
            Some(json!({"errors": [
                {"code": "selection_empty", "path": "/features/2", "feature_id": "inner_round",
                 "message": "The selector matches nothing on the part."},
                {"code": "split_impossible", "path": "/split", "message": "Too many pieces."},
            ]})),
            "The CAD kernel could not build the design.",
        );
        assert_eq!(
            build_errors(&o, "geometry_failed"),
            vec![
                json!({"code": "selection_empty", "path": "/features/2", "feature_id": "inner_round",
                       "message": "The selector matches nothing on the part."}),
                json!({"code": "split_impossible", "path": "/split", "feature_id": null,
                       "message": "Too many pieces."}),
            ]
        );
    }

    #[test]
    fn without_detail_the_runs_code_and_message() {
        let o = failed(None, "The run took longer than its limit.");
        assert_eq!(
            build_errors(&o, "timed_out"),
            vec![json!({"code": "timed_out", "path": "", "feature_id": null,
                        "message": "The run took longer than its limit."})]
        );
        let o = failed(Some(json!({"errors": "not a list"})), "Failed.");
        assert_eq!(
            build_errors(&o, "geometry_failed")[0]["code"],
            "geometry_failed"
        );
        let o = failed(Some(json!({"errors": [7, null]})), "Failed.");
        assert_eq!(build_errors(&o, "geometry_failed").len(), 1);
    }

    #[test]
    fn the_workers_words_are_untrusted() {
        let o = failed(
            Some(json!({"errors": [{
                "code": "rm_rf",
                "path": "/features/0/../../etc/passwd",
                "feature_id": "Not A Name",
                "message": "Failed at C:\\Users\\me\\AppData\\Local\\Refab\\work\\run.1\\in\\x.step\nwith token=abcdef123456 and /home/me/.ssh/id_rsa",
            }]})),
            "x",
        );
        let errors = build_errors(&o, "geometry_failed");
        let e = &errors[0];
        assert_eq!(e["code"], "geometry_failed");
        assert_eq!(e["path"], "");
        assert_eq!(e["feature_id"], Value::Null);
        let m = e["message"].as_str().unwrap();
        assert!(
            !m.contains("Users") && !m.contains(".ssh") && !m.contains("abcdef123456"),
            "{m}"
        );
        assert!(!m.contains('\n'), "{m}");
        assert!(m.contains("[path]"), "{m}");
    }

    #[test]
    fn the_errors_are_bounded() {
        let many: Vec<Value> = (0..50)
            .map(|i| {
                json!({"code": "geometry_failed", "path": format!("/features/{i}"),
                       "message": "x".repeat(5000)})
            })
            .collect();
        let o = failed(Some(json!({ "errors": many })), "x");
        let errors = build_errors(&o, "geometry_failed");
        assert_eq!(errors.len(), 20);
        for e in &errors {
            assert!(e["message"].as_str().unwrap().chars().count() <= MAX_MESSAGE_CHARS);
        }
        let long = format!("/{}", "a".repeat(300));
        assert!(!document_pointer(&long));
        assert!(document_pointer("/parameters/hole_d/value"));
        assert!(document_pointer("/features/3/edges/within/min/0"));
        assert!(document_pointer(""));
        assert!(!document_pointer("features/0"));
    }
}
