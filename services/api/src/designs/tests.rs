//! The design service against a fake worker host (P1-09, "Done when"):
//! every design transition with its actor, the tools' check order and
//! scopes, approval as a person's only, and a document outside the schema
//! refused with a named error and nothing stored.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use refab_protocol::worker::{ErrorCode, RunId, Task, Tier};
use refab_protocol::{AgentId, Timestamp};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use tower::ServiceExt;

use super::machine::{State, VersionState};
use super::runner::Runner;
use super::*;
use crate::clock::FixedClock;
use crate::files::{self, FileKind};
use crate::grants::NewGrant;
use crate::listen::testing::{TempDir, state};
use crate::principal::{
    AgentKind, AuthError, CredentialVerifier, Identity, Person, PersonVia, Presented,
};
use crate::secrets::MemorySecretStore;
use crate::workers::compute::{self, Detection, WorkersView};
use crate::workers::{ComputeStatus, RunOutcome, StoredOutput};

// --- A fake worker host ------------------------------------------------------------

struct Run {
    request: RunRequest,
    end: watch::Sender<Option<RunOutcome>>,
}

/// Stands in for the worker host: records each run asked for, and ends it
/// when the test says so.
struct FakeHost {
    runs: Mutex<Vec<(RunId, Run)>>,
    events: broadcast::Sender<RunEvent>,
    engine: AtomicBool,
    cancelled: Mutex<Vec<String>>,
    /// How many times a need marked the engine wanted (W-11).
    wanted: std::sync::atomic::AtomicUsize,
}

impl FakeHost {
    fn new(engine: bool) -> Arc<FakeHost> {
        Arc::new(FakeHost {
            runs: Mutex::new(Vec::new()),
            events: broadcast::channel(64).0,
            engine: AtomicBool::new(engine),
            cancelled: Mutex::new(Vec::new()),
            wanted: Default::default(),
        })
    }

    /// The runs asked for so far: (ID, task, design).
    fn asked(&self) -> Vec<(RunId, Task, Option<String>)> {
        self.runs
            .lock()
            .unwrap()
            .iter()
            .map(|(id, r)| (id.clone(), r.request.task, r.request.design_id.clone()))
            .collect()
    }

    fn request(&self, run: &RunId) -> RunRequest {
        self.runs
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _)| id == run)
            .unwrap()
            .1
            .request
            .clone()
    }

    fn end(&self, outcome: RunOutcome) {
        let runs = self.runs.lock().unwrap();
        let (_, run) = runs.iter().find(|(id, _)| *id == outcome.run_id).unwrap();
        run.end.send_replace(Some(outcome));
    }
}

#[async_trait]
impl Runner for FakeHost {
    async fn submit(&self, request: RunRequest) -> Result<RunId, SubmitError> {
        let id = RunId::parse(&ids::new_id("wrk")).unwrap();
        let (end, _) = watch::channel(None);
        self.runs
            .lock()
            .unwrap()
            .push((id.clone(), Run { request, end }));
        let _ = self.events.send(RunEvent::State {
            run_id: id.clone(),
            design_id: None,
            state: RunState::Queued,
        });
        Ok(id)
    }

    async fn wait(&self, run_id: &RunId) -> Option<RunOutcome> {
        let mut rx = {
            let runs = self.runs.lock().unwrap();
            runs.iter().find(|(id, _)| id == run_id)?.1.end.subscribe()
        };
        rx.wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|r| r.clone())
    }

    fn cancel_design(&self, design_id: &str) -> usize {
        self.cancelled.lock().unwrap().push(design_id.to_owned());
        0
    }

    fn subscribe(&self) -> broadcast::Receiver<RunEvent> {
        self.events.subscribe()
    }

    fn compute_status(&self) -> ComputeStatus {
        let mut s = compute::status(
            false,
            &Detection::default(),
            None,
            None,
            WorkersView {
                running: 0,
                queued: 0,
            },
        );
        if self.engine.load(Ordering::SeqCst) {
            s.engine_pack.installed = true;
            s.scan_quality = "draft";
        }
        s
    }

    fn want_engine(&self) -> Option<crate::workers::engine_need::Adding> {
        self.wanted.fetch_add(1, Ordering::SeqCst);
        None
    }
}

// --- The world ---------------------------------------------------------------------------

/// Tokens: `tray` is the person, `agent` the Assistant.
struct Tokens(AgentId);

#[async_trait]
impl CredentialVerifier for Tokens {
    async fn verify(&self, c: Presented<'_>) -> Result<Identity, AuthError> {
        match c.bearer {
            "tray" => Ok(Identity::Tray),
            "agent" => Ok(Identity::Agent {
                agent_id: self.0.clone(),
            }),
            _ => Err(AuthError::Invalid("unknown")),
        }
    }
}

struct World {
    app: AppState,
    host: Arc<FakeHost>,
    person: Person,
    assistant: AgentId,
    router: Router,
    _dir: TempDir,
}

impl World {
    async fn new(engine: bool) -> World {
        let dir = TempDir::new("designs");
        let clock = Arc::new(FixedClock::new(
            Timestamp::from_unix_seconds(1_800_000_000).unwrap(),
        ));
        let mut app = state(&dir, clock, Arc::new(MemorySecretStore::default())).await;
        let mut tx = app.db.read().await.unwrap();
        let assistant = crate::grants::list(&mut tx)
            .await
            .unwrap()
            .into_iter()
            .find(|g| g.agent_kind() == AgentKind::Assistant)
            .unwrap()
            .grant
            .agent_id;
        tx.rollback().await.unwrap();
        app.verifier = Arc::new(Tokens(assistant.clone()));
        let host = FakeHost::new(engine);
        Runtime::start(&app, host.clone()).await.unwrap();
        let person = Person::new(PersonVia::Tray, app.install.person_id.clone());
        let router = crate::http::router(app.clone()).layer(MockConnectInfo(
            "127.0.0.1:50000".parse::<std::net::SocketAddr>().unwrap(),
        ));
        World {
            app,
            host,
            person,
            assistant,
            router,
            _dir: dir,
        }
    }

    fn agent(&self) -> Principal {
        // As the tool layer makes it: the grant's principal.
        let rt = tokio::runtime::Handle::current();
        let app = self.app.clone();
        let id = self.assistant.clone();
        tokio::task::block_in_place(|| {
            rt.block_on(async move {
                let mut tx = app.db.read().await.unwrap();
                let g = crate::grants::get(&mut tx, &id).await.unwrap().unwrap();
                tx.rollback().await.unwrap();
                Principal::Agent(g.principal())
            })
        })
    }

    fn me(&self) -> Principal {
        Principal::Person(self.person.clone())
    }

    async fn tool(
        &self,
        name: &str,
        input: Value,
    ) -> Result<crate::tools::ToolOutput, crate::tools::ToolError> {
        let out = crate::tools::call(&self.app, &self.assistant, name, input).await;
        if let Ok(o) = &out {
            crate::tools::check_output(name, &o.result)
                .unwrap_or_else(|e| panic!("{name}: the output does not fit its schema: {e}"));
        }
        out
    }

    async fn http(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<(&str, Vec<u8>)>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        let req = match body {
            Some((ct, b)) => req
                .header(header::CONTENT_TYPE, ct)
                .body(Body::from(b))
                .unwrap(),
            None => {
                req = req.header(header::CONTENT_LENGTH, "0");
                req.body(Body::empty()).unwrap()
            }
        };
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn json(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        self.http(
            method,
            path,
            token,
            Some(("application/json", serde_json::to_vec(&body).unwrap())),
        )
        .await
    }

    async fn row(&self, design_id: &str) -> DesignRow {
        let mut tx = self.app.db.read().await.unwrap();
        let r = store::load(&mut tx, design_id).await.unwrap().unwrap();
        tx.rollback().await.unwrap();
        r
    }

    async fn versions(&self, design_id: &str) -> Vec<VersionRow> {
        let mut tx = self.app.db.read().await.unwrap();
        let v = store::versions(&mut tx, design_id).await.unwrap();
        tx.rollback().await.unwrap();
        v
    }

    /// Wait until the design is in `want` (a worker run's end is applied
    /// by a task).
    async fn until(&self, design_id: &str, want: State) -> DesignRow {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let row = self.row(design_id).await;
            if row.state == want {
                return row;
            }
            assert!(
                Instant::now() < deadline,
                "design stayed {:?}, wanted {want:?}",
                row.state
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Wait until `n` runs have been asked for.
    async fn until_runs(&self, n: usize) -> Vec<(RunId, Task, Option<String>)> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let asked = self.host.asked();
            if asked.len() >= n {
                return asked;
            }
            assert!(
                Instant::now() < deadline,
                "{} runs, wanted {n}",
                asked.len()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// A file in the files store, as a worker output.
    async fn output(&self, name: &str, file: &str, media: &str, kind: FileKind) -> StoredOutput {
        let bytes = format!("{name} {}", ids::new_id("x")).into_bytes();
        let r = files::store(
            &self.app,
            &self.me(),
            &files::NewFile {
                kind,
                name: file.into(),
                content_type: Some(media.into()),
            },
            Bytes::from(bytes),
        )
        .await
        .unwrap();
        StoredOutput {
            name: name.into(),
            file_id: r.file_id,
            media_type: media.into(),
            sha256: r.sha256,
            bytes: r.size_bytes as u64,
        }
    }

    async fn transitions(&self, design_id: &str) -> Vec<(Option<String>, String, String)> {
        let mut tx = self.app.db.read().await.unwrap();
        let t = store::transitions(&mut tx, design_id).await.unwrap();
        tx.rollback().await.unwrap();
        t.into_iter()
            .map(|t| (t.from, t.to, t.actor_kind))
            .collect()
    }

    async fn manifest(&self, project_id: &str) -> crate::projects::manifest::Manifest {
        crate::projects::get(&self.app, &self.me(), project_id)
            .await
            .unwrap()
            .manifest
    }
}

fn outcome(
    run_id: &RunId,
    task: Task,
    ok: bool,
    outputs: Vec<StoredOutput>,
    data: Value,
) -> RunOutcome {
    RunOutcome {
        run_id: run_id.clone(),
        task,
        tier: Tier::Cpu,
        state: if ok {
            RunState::Succeeded
        } else {
            RunState::Failed
        },
        code: None,
        message: None,
        outputs,
        data: data.as_object().cloned(),
        warnings: Vec::new(),
        detail: None,
        attempts: 1,
        worker_version: Some("0.1.0".into()),
        fallback_run_id: None,
    }
}

fn t(from: Option<&str>, to: &str, actor: &str) -> (Option<String>, String, String) {
    (from.map(str::to_owned), to.to_owned(), actor.to_owned())
}

fn l_bracket() -> Value {
    guide::schema_answer()["examples"][0].clone()
}

fn description_answers() -> Value {
    json!({
        "purpose": "hold a shelf",
        "material": "PLA",
        "key_dimensions": [{"name": "width", "value_mm": 60, "source": "person"}],
    })
}

/// A finished `cad.build`: STEP, STL, 3MF, GLB and an iso render.
async fn build_ok(w: &World, run: &RunId) {
    let outputs = vec![
        w.output("step", "part.step", "model/step", FileKind::Cad)
            .await,
        w.output("stl", "part.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output("3mf", "part.3mf", "model/3mf", FileKind::Mesh)
            .await,
        w.output("glb", "part.glb", "model/gltf-binary", FileKind::Mesh)
            .await,
        w.output("render_iso", "iso.png", "image/png", FileKind::Render)
            .await,
    ];
    let data = json!({
        "bounding_box_mm": {"x": 60.0, "y": 40.0, "z": 40.0},
        "volume_mm3": 21000.0,
        "solids": 1,
        "mesh_only": false,
        "fits_target": null,
        "key_dimensions": [{"name": "width", "value": 60.0, "unit": "mm"}],
        "pieces": [],
    });
    w.host
        .end(outcome(run, Task::CadBuild, true, outputs, data));
}

/// A design from a description, in intake with its answers, made with
/// the tools.
async fn intake_design(w: &World) -> String {
    let out = w
        .tool(
            "create_design",
            json!({"name": "Shelf bracket", "source": "description"}),
        )
        .await
        .unwrap();
    let id = out.result["design"]["design_id"]
        .as_str()
        .unwrap()
        .to_owned();
    w.tool(
        "answer_intake",
        json!({"design_id": id, "answers": description_answers()}),
    )
    .await
    .unwrap();
    id
}

// --- Transitions, with their actors --------------------------------------------------------

/// Description → intake → modeling → review → approved: the agent creates
/// and revises, the system moves it on as runs end, a person approves.
#[tokio::test(flavor = "multi_thread")]
async fn description_design_to_approval() {
    let w = World::new(false).await;
    let out = w
        .tool(
            "create_design",
            json!({"name": "Shelf bracket", "source": "description"}),
        )
        .await
        .unwrap();
    assert_eq!(out.result["design"]["state"], "intake");
    let id = out.result["design"]["design_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Before the required answers: intake_incomplete, nothing stored.
    let err = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "intake_incomplete");
    let out = w
        .tool(
            "answer_intake",
            json!({"design_id": id, "answers": description_answers()}),
        )
        .await
        .unwrap();
    assert_eq!(out.result["design"]["intake"]["complete"], true);

    let out = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
        )
        .await
        .unwrap();
    assert_eq!(out.result["design"]["state"], "modeling");
    assert_eq!(out.result["version"]["state"], "building");
    let runs = w.until_runs(1).await;
    assert_eq!(runs[0].1, Task::CadBuild);
    // While it builds: design_busy.
    let err = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 1, "change_summary": "Again", "parameters": {"width": 70}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_busy");

    build_ok(&w, &runs[0].0).await;
    w.until(&id, State::Review).await;
    let v = w.versions(&id).await.pop().unwrap();
    assert_eq!(v.state, VersionState::Built);
    let out = w
        .tool("render_preview", json!({"design_id": id}))
        .await
        .unwrap();
    assert_eq!(out.result["version_state"], "built");

    // An agent cannot approve: there is no tool, and the route is human-only.
    assert!(
        w.tool(
            "approve_design_version",
            json!({"version_id": v.version_id})
        )
        .await
        .unwrap_err()
        .code
            == "unknown_tool"
    );
    let path = format!("/v1/design-versions/{}/approve", v.version_id);
    let (status, body) = w.http(Method::POST, &path, "agent", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "human_only");
    assert_eq!(w.versions(&id).await[0].state, VersionState::Built);
    assert_eq!(w.row(&id).await.state, State::Review);
    let mut tx = w.app.db.read().await.unwrap();
    let log = crate::activity::recent(&mut tx, 200).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(log.iter().any(|e| e.action == "human_only.refused"));

    // The person approves.
    let (status, body) = w.http(Method::POST, &path, "tray", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["design"]["state"], "approved");
    assert_eq!(body["version"]["state"], "approved");
    assert_eq!(body["version"]["approved"]["by"], "tray");
    let v = w.versions(&id).await.pop().unwrap();
    // Every design output's hash (P1-24): the STEP, STL and 3MF; not the
    // preview or the renders, which no slicer takes.
    let hashes = &v.v.approved.as_ref().unwrap().hashes;
    let mut names: Vec<&str> = hashes.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, ["step", "stl", "threemf"]);
    // The version JSON shows them (P1-25), on the route and the tools.
    assert_eq!(body["version"]["approved"]["hashes"], json!(hashes));
    let out = w
        .tool("get_design", json!({"design_id": id}))
        .await
        .unwrap();
    assert_eq!(out.result["version"]["approved"]["hashes"], json!(hashes));
    let (status, got) = w
        .http(
            Method::GET,
            &format!("/v1/design-versions/{}", v.version_id),
            "tray",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["version"]["approved"]["hashes"], json!(hashes));
    // Approving again: the design is no longer in review.
    let (status, body) = w.http(Method::POST, &path, "tray", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "version_not_built");
    assert_eq!(
        approved_version(&w.app, &id, 1).await.unwrap().version_id,
        v.version_id
    );

    assert_eq!(
        w.transitions(&id).await,
        vec![
            t(None, "created", "agent"),
            t(Some("created"), "intake", "system"),
            t(Some("intake"), "modeling", "agent"),
            t(Some("modeling"), "review", "system"),
            t(Some("review"), "approved", "person"),
        ]
    );

    // Its project holds it, with its files by role.
    let row = w.row(&id).await;
    let m = w.manifest(&row.project_id).await;
    assert_eq!(m.designs.len(), 1);
    assert_eq!(m.designs[0].versions.len(), 1);
    assert_eq!(m.designs[0].state, State::Approved);
    let paths: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
    for want in [
        format!("cad/{id}/v1/design.json"),
        format!("cad/{id}/v1/part.step"),
        format!("models/{id}/v1/part.stl"),
        format!("models/{id}/v1/part.3mf"),
        format!("renders/{id}/v1/preview.glb"),
        format!("renders/{id}/v1/iso.png"),
    ] {
        assert!(paths.contains(&want.as_str()), "{want} in {paths:?}");
    }
}

/// Photos: capturing → (a person finishes) reconstructing → cleaning →
/// intake, the follow-up run asked for by the system.
#[tokio::test(flavor = "multi_thread")]
async fn photos_design_capture_to_intake() {
    let w = World::new(true).await;
    let shown = create(
        &w.app,
        &w.agent(),
        NewDesign {
            name: "Knob".into(),
            source: Source::Photos,
            description: None,
            file_id: None,
            printer_id: None,
            project_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(shown.design["state"], "capturing");
    let id = shown.design["design_id"].as_str().unwrap().to_owned();
    let photos_path = format!("/v1/designs/{id}/photos");

    // Agents never send photos or finish a capture.
    let photo = photos::tests::jpeg(4000, 3000, 0);
    let (status, body) = w
        .http(
            Method::POST,
            &photos_path,
            "agent",
            Some(("image/jpeg", photo.clone())),
        )
        .await;
    assert_eq!(
        (status, body["error"]["code"].clone()),
        (StatusCode::FORBIDDEN, json!("human_only"))
    );
    let finish = format!("/v1/designs/{id}/capture/finish");
    let (status, _) = w
        .json(Method::POST, &finish, "agent", json!({"scale_bar_mm": 100}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Too few photos.
    let (status, body) = w
        .json(Method::POST, &finish, "tray", json!({"scale_bar_mm": 100}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "not_enough_photos");
    for seed in 0..20u8 {
        let (status, body) = w
            .http(
                Method::POST,
                &photos_path,
                "tray",
                Some(("image/jpeg", photos::tests::jpeg(4000, 3000, seed))),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // The same bytes again are stored once.
    let (status, body) = w
        .http(
            Method::POST,
            &photos_path,
            "tray",
            Some(("image/jpeg", photo)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["photos"], 20);
    let (status, body) = w
        .http(
            Method::POST,
            &photos_path,
            "tray",
            Some(("image/jpeg", b"not a jpeg".to_vec())),
        )
        .await;
    assert_eq!(
        (status, body["error"]["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("bad_photo"))
    );
    let (status, body) = w
        .json(Method::POST, &finish, "tray", json!({"scale_bar_mm": 120}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = w
        .json(
            Method::POST,
            &finish,
            "tray",
            json!({"scale_bar_mm": 100.4}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["design"]["state"], "reconstructing");
    assert_eq!(body["design"]["progress"]["queued"], true);
    let runs = w.until_runs(1).await;
    assert_eq!(runs[0].1, Task::PhotogrammetryReconstruct);
    let req = w.host.request(&runs[0].0);
    assert_eq!(req.params["scale_bar_mm"], json!(100.4));
    assert_eq!(req.params["max_image_px"], json!(2000));

    let outputs = vec![
        w.output("mesh", "mesh.ply", "application/x-ply", FileKind::Scan)
            .await,
        w.output(
            "cameras",
            "cameras.json",
            "application/json",
            FileKind::Scan,
        )
        .await,
        w.output(
            "markers",
            "markers.json",
            "application/json",
            FileKind::Scan,
        )
        .await,
    ];
    w.host.end(outcome(
        &runs[0].0,
        Task::PhotogrammetryReconstruct,
        true,
        outputs,
        json!({"pipeline": "draft"}),
    ));
    w.until(&id, State::Cleaning).await;
    let runs = w.until_runs(2).await;
    assert_eq!(runs[1].1, Task::MeshCleanScale);

    let outputs = vec![
        w.output("clean", "clean.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output("cad_mesh", "cad_mesh.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output(
            "preview",
            "preview.glb",
            "model/gltf-binary",
            FileKind::Mesh,
        )
        .await,
        w.output("render_iso", "iso.png", "image/png", FileKind::Render)
            .await,
    ];
    let data = json!({
        "scale": {"mm_per_unit": 1.0, "markers_used": 8, "pair_spread_pct": 0.4, "plane_rms_mm": 0.2, "confidence": "high"},
        "bounding_box_mm": {"x": 30.0, "y": 30.0, "z": 18.0},
        "volume_mm3": 9000.0, "faces": 1000, "watertight": true,
        "repaired": {"holes_filled": 0, "components_removed": 1},
    });
    w.host.end(outcome(
        &runs[1].0,
        Task::MeshCleanScale,
        true,
        outputs,
        data,
    ));
    let row = w.until(&id, State::Intake).await;
    assert_eq!(row.d.scan.as_ref().unwrap()["quality"], "draft");
    let out = w
        .tool("get_design", json!({"design_id": id}))
        .await
        .unwrap();
    assert_eq!(out.result["design"]["scan"]["scale"]["confidence"], "high");
    assert_eq!(out.result["design"]["capture"]["photos"], 20);
    let out = w
        .tool("render_preview", json!({"design_id": id}))
        .await
        .unwrap();
    assert_eq!(out.result["version"], Value::Null);

    assert_eq!(
        w.transitions(&id).await,
        vec![
            t(None, "created", "agent"),
            t(Some("created"), "capturing", "system"),
            t(Some("capturing"), "reconstructing", "person"),
            t(Some("reconstructing"), "cleaning", "system"),
            t(Some("cleaning"), "intake", "system"),
        ]
    );
    let m = w.manifest(&row.project_id).await;
    let paths: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
    for want in [
        format!("photos/{id}/0001.jpg"),
        format!("photos/{id}/0020.jpg"),
        format!("scans/{id}/raw.ply"),
        format!("scans/{id}/clean.stl"),
        format!("renders/{id}/scan/preview.glb"),
    ] {
        assert!(paths.contains(&want.as_str()), "{want} in {paths:?}");
    }
}

/// A reconstruction that did not see the card goes back to capturing for
/// more photos; a failed cleanup fails the design.
#[tokio::test(flavor = "multi_thread")]
async fn failed_scan_asks_for_more_photos_or_fails() {
    let w = World::new(true).await;
    let mut ids = Vec::new();
    for _ in 0..2 {
        let shown = create(
            &w.app,
            &w.agent(),
            NewDesign {
                name: "Knob".into(),
                source: Source::Photos,
                description: None,
                file_id: None,
                printer_id: None,
                project_id: None,
            },
        )
        .await
        .unwrap();
        let id = shown.design["design_id"].as_str().unwrap().to_owned();
        for seed in 0..20u8 {
            add_photo(
                &w.app,
                &w.person,
                &id,
                Bytes::from(photos::tests::jpeg(2000, 1500, seed)),
            )
            .await
            .unwrap();
        }
        finish_capture(&w.app, &w.person, &id, 100.0).await.unwrap();
        ids.push(id);
    }
    let runs = w.until_runs(2).await;
    let mut o = outcome(
        &runs[0].0,
        Task::PhotogrammetryReconstruct,
        false,
        Vec::new(),
        json!({}),
    );
    o.code = Some(ErrorCode::ScaleCardNotFound);
    w.host.end(o);
    let row = w.until(&ids[0], State::Capturing).await;
    assert_eq!(row.d.state_reason.unwrap().code, "more_photos_needed");

    let mut o = outcome(
        &runs[1].0,
        Task::PhotogrammetryReconstruct,
        false,
        Vec::new(),
        json!({}),
    );
    o.code = Some(ErrorCode::Internal);
    w.host.end(o);
    w.until(&ids[1], State::Failed).await;
    assert_eq!(
        w.transitions(&ids[1]).await.last().unwrap(),
        &t(Some("reconstructing"), "failed", "system")
    );
    // A failed design is final.
    let err = w
        .tool(
            "answer_intake",
            json!({"design_id": ids[1], "answers": {"purpose": "x"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_final");
}

/// Photos need the scan engine: without it, nothing is stored.
#[tokio::test(flavor = "multi_thread")]
async fn photos_without_engine_refused() {
    let w = World::new(false).await;
    let err = w
        .tool("create_design", json!({"name": "Knob", "source": "photos"}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "engine_missing");
    // W-11: the words say the engine is being added (no button to press).
    assert!(
        err.message
            .starts_with("Refab is adding the scan engine now (a one-time download)."),
        "{}",
        err.message
    );
    let mut tx = w.app.db.read().await.unwrap();
    assert_eq!(store::active_count(&mut tx).await.unwrap(), 0);
    tx.rollback().await.unwrap();
}

/// W-11 (ADR-0060 item 3): the engine is wanted when a design from photos
/// needs it, and only then: not when the compute status is read, not for
/// the other sources, and not when it is installed.
#[tokio::test(flavor = "multi_thread")]
async fn engine_wanted_on_first_need_only() {
    let w = World::new(false).await;
    let wanted = || w.host.wanted.load(Ordering::SeqCst);
    w.tool("get_compute_status", json!({})).await.unwrap();
    w.tool(
        "create_design",
        json!({"name": "Shelf", "source": "description"}),
    )
    .await
    .unwrap();
    assert_eq!(
        wanted(),
        0,
        "reading the status or another source wants nothing"
    );
    let err = w
        .tool("create_design", json!({"name": "Knob", "source": "photos"}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "engine_missing");
    assert_eq!(wanted(), 1);

    let w = World::new(true).await;
    w.tool("create_design", json!({"name": "Knob", "source": "photos"}))
        .await
        .unwrap();
    assert_eq!(
        w.host.wanted.load(Ordering::SeqCst),
        0,
        "installed: not wanted"
    );
}

/// An uploaded model: cleaning (mesh.prepare) → intake; the file moves
/// into the design's project.
#[tokio::test(flavor = "multi_thread")]
async fn model_design_cleaned_then_intake() {
    let w = World::new(false).await;
    let model = w
        .output("model", "bracket.stl", "model/stl", FileKind::Mesh)
        .await;
    let out = w
        .tool(
            "create_design",
            json!({"name": "Bracket", "source": "model", "file_id": model.file_id}),
        )
        .await
        .unwrap();
    assert_eq!(out.result["design"]["state"], "cleaning");
    let id = out.result["design"]["design_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let err = w
        .tool(
            "create_design",
            json!({"name": "Bracket", "source": "description", "file_id": model.file_id}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "bad_input");
    let runs = w.until_runs(1).await;
    assert_eq!(runs[0].1, Task::MeshPrepare);
    let outputs = vec![
        w.output("clean", "clean.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output("cad_mesh", "cad_mesh.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output(
            "preview",
            "preview.glb",
            "model/gltf-binary",
            FileKind::Mesh,
        )
        .await,
    ];
    w.host.end(outcome(
        &runs[0].0,
        Task::MeshPrepare,
        true,
        outputs,
        json!({"bounding_box_mm": {"x": 1.0, "y": 2.0, "z": 3.0}, "volume_mm3": 6.0}),
    ));
    let row = w.until(&id, State::Intake).await;
    assert_eq!(row.d.scan.as_ref().unwrap()["quality"], "model");
    assert_eq!(
        w.transitions(&id).await,
        vec![
            t(None, "created", "agent"),
            t(Some("created"), "cleaning", "system"),
            t(Some("cleaning"), "intake", "system"),
        ]
    );
    let m = w.manifest(&row.project_id).await;
    assert!(m.files.iter().any(|f| f.file_id == model.file_id));
}

/// A failed build goes back to where the revision started; a build of an
/// approved design's revision returns to approved; abandon is final.
#[tokio::test(flavor = "multi_thread")]
async fn failed_build_returns_and_abandon_is_final() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(1).await;
    let mut o = outcome(&runs[0].0, Task::CadBuild, false, Vec::new(), json!({}));
    o.code = Some(ErrorCode::GeometryFailed);
    o.detail = json!({"errors": [{"code": "geometry_failed", "path": "/features/2/radius",
                                  "feature_id": "inner_round",
                                  "message": "The fillet is too large for its edge."}]})
    .as_object()
    .cloned();
    w.host.end(o);
    let row = w.until(&id, State::Intake).await;
    assert_eq!(row.d.state_reason.unwrap().code, "build_failed");
    let v1 = &w.versions(&id).await[0];
    assert_eq!(v1.state, VersionState::BuildFailed);
    // The worker's errors, naming the feature to fix (photos-to-cad spec,
    // "Modeling").
    assert_eq!(
        v1.v.errors,
        vec![
            json!({"code": "geometry_failed", "path": "/features/2/radius", "feature_id": "inner_round",
                   "message": "The fillet is too large for its edge."})
        ]
    );

    // Revise v1 again, build it, approve, then revise the approved design.
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 1, "change_summary": "Wider", "parameters": {"width": 80}}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(2).await;
    build_ok(&w, &runs[1].0).await;
    w.until(&id, State::Review).await;
    let v2 = w.versions(&id).await.pop().unwrap();
    assert_eq!(v2.v.document["parameters"]["width"]["value"], json!(80));
    approve(&w.app, &w.person, &v2.version_id).await.unwrap();
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 2, "change_summary": "Thicker",
               "patch": [{"op": "replace", "path": "/parameters/thickness/value", "value": 6}]}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(3).await;
    let mut o = outcome(&runs[2].0, Task::CadBuild, false, Vec::new(), json!({}));
    o.code = Some(ErrorCode::Internal);
    w.host.end(o);
    w.until(&id, State::Approved).await;

    let out = w
        .tool("abandon_design", json!({"design_id": id}))
        .await
        .unwrap();
    assert_eq!(out.result["design"]["state"], "abandoned");
    assert!(w.host.cancelled.lock().unwrap().contains(&id));
    let err = w
        .tool("abandon_design", json!({"design_id": id}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_final");
    let err = w
        .tool("update_design", json!({"design_id": id, "base_version": 3, "change_summary": "x", "parameters": {"width": 70}}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_final");
    // Its approved version can still be sliced.
    approved_version(&w.app, &id, 2).await.unwrap();
    let trail = w.transitions(&id).await;
    assert_eq!(
        trail[2..],
        [
            t(Some("intake"), "modeling", "agent"),
            t(Some("modeling"), "intake", "system"),
            t(Some("intake"), "modeling", "agent"),
            t(Some("modeling"), "review", "system"),
            t(Some("review"), "approved", "person"),
            t(Some("approved"), "modeling", "agent"),
            t(Some("modeling"), "approved", "system"),
            t(Some("approved"), "abandoned", "agent"),
        ]
    );
}

// --- Revisions refused: nothing stored ------------------------------------------------------

async fn file_count(w: &World) -> i64 {
    let mut tx = w.app.db.read().await.unwrap();
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM files")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    n
}

/// A document outside the schema: `design_invalid` with every error, from
/// the tool, and nothing stored or built.
#[tokio::test(flavor = "multi_thread")]
async fn out_of_schema_document_refused_by_tool() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    let files_before = file_count(&w).await;
    let mut doc = l_bracket();
    doc["features"][0]["type"] = json!("python_script");
    doc["run"] = json!("import os");
    let err = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": doc}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_invalid");
    let errors = err.detail.as_ref().unwrap()["errors"].as_array().unwrap();
    assert!(!errors.is_empty());
    for e in errors {
        assert!(
            e["code"].is_string() && e["path"].is_string() && e["message"].is_string(),
            "{e}"
        );
    }
    assert!(w.versions(&id).await.is_empty());
    assert_eq!(w.row(&id).await.state, State::Intake);
    assert_eq!(
        file_count(&w).await,
        files_before,
        "no document file stored"
    );
    assert!(w.host.asked().is_empty(), "nothing built");

    // A semantic error too: a parameter outside its bounds.
    let mut doc = l_bracket();
    doc["parameters"]["width"]["value"] = json!(500);
    let err = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": doc}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_invalid");
    assert_eq!(
        err.detail.unwrap()["errors"][0]["code"],
        "value_out_of_range"
    );
    assert!(w.versions(&id).await.is_empty());

    // An expression the server evaluates: a division by zero, refused
    // before anything is stored or built (checked twice, the same way).
    let mut doc = l_bracket();
    doc["features"][0]["size"][0] = json!({"op": "div", "args": [{"param": "width"}, 0]});
    let err = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": doc}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_invalid");
    let detail = err.detail.unwrap();
    assert_eq!(
        detail["errors"][0]["code"], "expression_invalid",
        "{detail}"
    );
    assert_eq!(
        detail["errors"][0]["path"], "/features/0/size/0",
        "{detail}"
    );
    assert_eq!(detail["errors"][0]["feature_id"], "base", "{detail}");
    assert!(w.versions(&id).await.is_empty());
    assert_eq!(file_count(&w).await, files_before);
    assert!(w.host.asked().is_empty(), "nothing built");
}

/// A parameter revision that makes a stored expression invalid (a hole's
/// inset that puts its position past 1000 mm, a divisor of zero) is
/// refused like a whole document, and the latest version stays the latest.
#[tokio::test(flavor = "multi_thread")]
async fn parameter_revision_checked_as_a_whole_document() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    let mut doc = l_bracket();
    doc["parameters"]["gap"] = json!({"value": 2, "unit": "mm"});
    doc["features"][0]["size"][2] = json!({"op": "div", "args": [{"param": "thickness"}, {"op": "sub", "args": [{"param": "gap"}, 1]}]});
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": doc}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(1).await;
    build_ok(&w, &runs[0].0).await;
    w.until(&id, State::Review).await;
    let err = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 1, "change_summary": "x", "parameters": {"gap": 1}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "design_invalid");
    let detail = err.detail.unwrap();
    assert_eq!(
        detail["errors"][0]["code"], "expression_invalid",
        "{detail}"
    );
    assert_eq!(
        detail["errors"][0]["path"], "/features/0/size/2",
        "{detail}"
    );
    assert_eq!(w.versions(&id).await.len(), 1);
    assert_eq!(w.host.asked().len(), 1, "nothing else built");
}

/// The three revision forms against the latest version; a stale base,
/// a patch that does not apply, an unknown parameter and two forms at
/// once are refused and store nothing.
#[tokio::test(flavor = "multi_thread")]
async fn revision_forms_and_conflicts() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    let err = w
        .tool("update_design", json!({"design_id": id, "base_version": 0, "change_summary": "x", "parameters": {"width": 70}}))
        .await
        .unwrap_err();
    assert_eq!(
        err.code, "design_invalid",
        "parameters with no document to change"
    );
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(1).await;
    build_ok(&w, &runs[0].0).await;
    w.until(&id, State::Review).await;

    let refused = [
        (
            json!({"base_version": 0, "parameters": {"width": 70}}),
            "version_conflict",
        ),
        (
            json!({"base_version": 1, "parameters": {"no_such": 70}}),
            "design_invalid",
        ),
        (
            json!({"base_version": 1, "patch": [{"op": "remove", "path": "/no/such"}]}),
            "design_invalid",
        ),
        (
            json!({"base_version": 1, "parameters": {"width": 70}, "patch": [{"op": "remove", "path": "/name"}]}),
            "bad_input",
        ),
        (json!({"base_version": 1}), "bad_input"),
    ];
    for (body, code) in refused {
        let mut input = json!({"design_id": id, "change_summary": "x"});
        input
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        let err = w.tool("update_design", input.clone()).await.unwrap_err();
        assert_eq!(err.code, code, "{input}");
        assert_eq!(w.versions(&id).await.len(), 1, "{input}: nothing stored");
        assert_eq!(w.row(&id).await.state, State::Review);
    }

    let out = w
        .tool("update_design", json!({"design_id": id, "base_version": 1, "change_summary": "Wider", "parameters": {"width": 70}}))
        .await
        .unwrap();
    assert_eq!(out.result["version"]["version"], 2);
    assert_eq!(out.result["version"]["parent_version"], 1);
    assert_eq!(out.result["version"]["change"]["kind"], "parameters");
    let runs = w.until_runs(2).await;
    build_ok(&w, &runs[1].0).await;
    w.until(&id, State::Review).await;
    let out = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 2, "change_summary": "Rename",
                   "patch": [{"op": "replace", "path": "/name", "value": "Wide L-bracket"}]}),
        )
        .await
        .unwrap();
    assert_eq!(out.result["version"]["document"]["name"], "Wide L-bracket");
    assert_eq!(
        out.result["version"]["document"]["parameters"]["width"]["value"],
        json!(70)
    );
    assert_eq!(out.result["version"]["change"]["kind"], "patch");

    // Every agent sees it; get_design gives a chosen version.
    let out = w
        .tool("get_design", json!({"design_id": id, "version": 1}))
        .await
        .unwrap();
    assert_eq!(out.result["version"]["version"], 1);
    let err = w
        .tool("get_design", json!({"design_id": id, "version": 9}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_found");
    let out = w
        .tool("list_designs", json!({"active_only": true}))
        .await
        .unwrap();
    assert_eq!(out.result["designs"].as_array().unwrap().len(), 1);
    let (status, body) = w.http(Method::GET, "/v1/designs", "agent", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["designs"].as_array().unwrap().len(), 1);
}

// --- The tool layer's checks ---------------------------------------------------------------

/// Scopes: a grant left with `view` only (the kill switch) reads designs
/// but cannot create, revise or abandon one. Both access levels hold
/// `design`, and every agent reaches every printer, one named in the intake
/// answers too (ADR-0059).
#[tokio::test(flavor = "multi_thread")]
async fn tools_follow_scopes_and_allow_list() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    let viewer = crate::grants::create(&w.app.db, &w.person, NewGrant::named("Reader"))
        .await
        .unwrap()
        .grant
        .agent_id;
    let mut suspend = serde_json::Map::new();
    suspend.insert("suspended".into(), json!(true));
    crate::grants::change(&w.app.db, &w.person, &viewer, &suspend)
        .await
        .unwrap();
    let call = |name: &'static str, input: Value| {
        let app = w.app.clone();
        let agent = viewer.clone();
        async move { crate::tools::call(&app, &agent, name, input).await }
    };
    for (name, input) in [
        (
            "create_design",
            json!({"name": "x", "source": "description"}),
        ),
        (
            "answer_intake",
            json!({"design_id": id, "answers": {"purpose": "x"}}),
        ),
        (
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "x", "document": l_bracket()}),
        ),
        ("abandon_design", json!({"design_id": id})),
        ("render_preview", json!({"design_id": id})),
        (
            "measure_model",
            json!({"design_id": id, "target": "scan", "measurements": [{"kind": "volume"}]}),
        ),
    ] {
        assert_eq!(
            call(name, input).await.unwrap_err().code,
            "suspended_by_kill_switch",
            "{name}"
        );
    }
    for (name, input) in [
        ("get_design", json!({"design_id": id})),
        ("list_designs", json!({})),
        ("get_design_schema", json!({})),
        ("get_compute_status", json!({})),
    ] {
        call(name, input)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }

    // An agent under Limited may design, and no printer is refused to it
    // (an unknown one is the service's answer, never `printer_not_allowed`).
    crate::grants::set_access(&w.app.db, &w.person, refab_config::AgentAccess::Limited)
        .await
        .unwrap();
    let designer = crate::grants::create(&w.app.db, &w.person, NewGrant::named("Designer"))
        .await
        .unwrap()
        .grant
        .agent_id;
    let printer = refab_protocol::PrinterId::parse(&ids::new_id("prn")).unwrap();
    for (name, input) in [
        (
            "answer_intake",
            json!({"design_id": id, "answers": {"printer_id": printer}}),
        ),
        (
            "create_design",
            json!({"name": "x", "source": "description", "printer_id": printer}),
        ),
    ] {
        if let Err(err) = crate::tools::call(&w.app, &designer, name, input).await {
            assert_ne!(err.code, "printer_not_allowed", "{name}");
            assert_ne!(err.code, "scope_missing", "{name}");
        }
    }
    // Bad input never reaches the service.
    let err = w
        .tool(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "x", "code": "print(1)"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "bad_input");
}

/// Abandon and the photo routes are a person's; a person abandons too.
#[tokio::test(flavor = "multi_thread")]
async fn person_abandons_through_the_route() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    let path = format!("/v1/designs/{id}/abandon");
    let (status, _) = w.http(Method::POST, &path, "agent", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = w.json(Method::POST, &path, "tray", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["design"]["state"], "abandoned");
    assert_eq!(
        w.transitions(&id).await.last().unwrap(),
        &t(Some("intake"), "abandoned", "person")
    );
    let (status, body) = w.json(Method::POST, &path, "tray", json!({})).await;
    assert_eq!(
        (status, body["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("design_final"))
    );
}

// --- Progress, paced -----------------------------------------------------------------------

#[test]
fn progress_is_paced_per_design() {
    let mut p = Pacer::default();
    let t0 = Instant::now();
    assert!(p.pass("dsn_a", "depth_maps", t0));
    assert!(!p.pass("dsn_a", "depth_maps", t0 + Duration::from_millis(500)));
    assert!(
        p.pass("dsn_b", "depth_maps", t0 + Duration::from_millis(500)),
        "per design"
    );
    assert!(
        p.pass("dsn_a", "meshing", t0 + Duration::from_millis(600)),
        "a new stage"
    );
    assert!(!p.pass("dsn_a", "meshing", t0 + Duration::from_millis(2500)));
    assert!(p.pass("dsn_a", "meshing", t0 + Duration::from_millis(2700)));
}

/// The runtime passes a run's progress on to people, paced, and keeps the
/// latest for `get_design`.
#[tokio::test(flavor = "multi_thread")]
async fn progress_reaches_people_paced() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(1).await;
    // Let the run's own queued event pass first.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let rt = w.app.designs.get().unwrap().clone();
    let mut rx = rt.subscribe();
    let now = Instant::now();
    let progress = |fraction: f64| RunEvent::Progress {
        run_id: runs[0].0.clone(),
        design_id: Some(id.clone()),
        progress: serde_json::from_value(json!({
            "run_id": runs[0].0, "stage": "build", "stage_index": 1, "stage_count": 3,
            "fraction": fraction, "message": "Building the part",
        }))
        .unwrap(),
    };
    rt.on_event(progress(0.1), now);
    rt.on_event(progress(0.2), now + Duration::from_millis(100));
    rt.on_event(progress(0.3), now + Duration::from_millis(2100));
    let a = rx.try_recv().unwrap();
    let b = rx.try_recv().unwrap();
    assert!(rx.try_recv().is_err(), "the 0.2 message is held back");
    assert_eq!((a.progress.fraction, b.progress.fraction), (0.1, 0.3));
    assert_eq!(a.design_id, id);
    let out = w
        .tool("get_design", json!({"design_id": id}))
        .await
        .unwrap();
    assert_eq!(out.result["design"]["progress"]["task"], "cad.build");
    assert_eq!(out.result["design"]["progress"]["fraction"], json!(0.3));
    assert_eq!(out.result["design"]["progress"]["queued"], false);
}

// --- Deleting a project ----------------------------------------------------------------------

/// A project deleted by a person takes its designs with it: their rows,
/// versions, transitions and photos, and their worker runs are cancelled.
#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_project_removes_its_designs() {
    let w = World::new(false).await;
    let id = intake_design(&w).await;
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
    )
    .await
    .unwrap();
    w.until_runs(1).await;
    let other = intake_design(&w).await;
    let project = w.row(&id).await.project_id;
    assert_ne!(w.row(&other).await.project_id, project);
    let count = |table: &'static str, design: String| {
        let app = w.app.clone();
        async move {
            let mut tx = app.db.read().await.unwrap();
            let (n,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT count(*) FROM {table} WHERE design_id = ?"
            )))
            .bind(&design)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            tx.rollback().await.unwrap();
            n
        }
    };
    assert_eq!(count("design_versions", id.clone()).await, 1);
    assert!(count("design_transitions", id.clone()).await > 0);

    crate::projects::delete(&w.app, &w.person, &project)
        .await
        .unwrap();
    for table in [
        "designs",
        "design_versions",
        "design_transitions",
        "design_photos",
    ] {
        assert_eq!(count(table, id.clone()).await, 0, "{table}");
    }
    assert_eq!(
        w.tool("get_design", json!({"design_id": id}))
            .await
            .unwrap_err()
            .code,
        "not_found"
    );
    assert_eq!(*w.host.cancelled.lock().unwrap(), vec![id.clone()]);
    // Another project's design stays.
    assert_eq!(w.row(&other).await.state, State::Intake);
}

// --- What people are told: design events and progress on the app socket ----------------------

/// The next event of `kind` the app socket gets (it forwards every
/// published `AppEvent` as an `event` frame).
async fn next_event(
    rx: &mut broadcast::Receiver<crate::notifications::AppEvent>,
    kind: &str,
) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let e = tokio::time::timeout(left, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("no {kind} event"))
            .unwrap();
        let v = serde_json::to_value(&e).unwrap();
        if v["kind"] == kind {
            return v;
        }
    }
}

/// A photos design with 20 photos, reconstructing.
async fn reconstructing_design(w: &World, name: &str) -> String {
    let shown = create(
        &w.app,
        &w.agent(),
        NewDesign {
            name: name.into(),
            source: Source::Photos,
            description: None,
            file_id: None,
            printer_id: None,
            project_id: None,
        },
    )
    .await
    .unwrap();
    let id = shown.design["design_id"].as_str().unwrap().to_owned();
    for seed in 0..20u8 {
        add_photo(
            &w.app,
            &w.person,
            &id,
            Bytes::from(photos::tests::jpeg(2000, 1500, seed)),
        )
        .await
        .unwrap();
    }
    finish_capture(&w.app, &w.person, &id, 100.0).await.unwrap();
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn design_events_reach_the_app_socket_paced() {
    let w = World::new(true).await;
    let mut events = w.app.notifier.subscribe();
    let mut frames = w.app.notifier.subscribe_design_progress();

    // A build in progress: its progress reaches the socket paced, as
    // `design.progress` frames.
    let id = intake_design(&w).await;
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    while frames.try_recv().is_ok() {} // the run's own queued state
    let rt = w.app.designs.get().unwrap().clone();
    let now = Instant::now();
    let progress = |fraction: f64, stage: &str| RunEvent::Progress {
        run_id: runs[0].0.clone(),
        design_id: Some(id.clone()),
        progress: serde_json::from_value(json!({
            "run_id": runs[0].0, "stage": stage, "stage_index": 1, "stage_count": 3,
            "fraction": fraction, "message": "Building the part",
        }))
        .unwrap(),
    };
    rt.on_event(progress(0.1, "build"), now);
    rt.on_event(progress(0.2, "build"), now + Duration::from_millis(500));
    rt.on_event(progress(0.5, "export"), now + Duration::from_millis(600));
    let mut got = Vec::new();
    while got.len() < 2 {
        let f = tokio::time::timeout(Duration::from_secs(5), frames.recv())
            .await
            .expect("a design.progress frame")
            .unwrap();
        got.push(serde_json::to_value(&f).unwrap());
    }
    assert_eq!(
        got[0],
        json!({"type": "design.progress", "design_id": id, "task": "cad.build", "stage": "build",
               "fraction": 0.1, "message": "Building the part", "queued": false})
    );
    assert_eq!(
        (got[1]["stage"].clone(), got[1]["fraction"].clone()),
        (json!("export"), json!(0.5))
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(frames.try_recv().is_err(), "the 0.2 message is held back");

    // Built: design.version_built; approved by the person: design.approved.
    build_ok(&w, &runs[0].0).await;
    let e = next_event(&mut events, "design.version_built").await;
    assert_eq!(e["title"], "Shelf bracket: version 1 is ready for review");
    let v = w.versions(&id).await.pop().unwrap();
    let path = format!("/v1/design-versions/{}/approve", v.version_id);
    let (status, _) = w.http(Method::POST, &path, "tray", None).await;
    assert_eq!(status, StatusCode::OK);
    let e = next_event(&mut events, "design.approved").await;
    assert_eq!(e["title"], "Shelf bracket: version 1 approved for printing");

    // A scan that missed the card: design.needs_photos, with why; one that
    // failed: design.failed, with the reason. Both kept for the app's list.
    let a = reconstructing_design(&w, "Knob").await;
    let b = reconstructing_design(&w, "Lid").await;
    let runs = w.until_runs(3).await;
    let run_of = |d: &str| {
        runs.iter()
            .find(|(_, _, design)| design.as_deref() == Some(d))
            .unwrap()
            .0
            .clone()
    };
    let mut o = outcome(
        &run_of(&a),
        Task::PhotogrammetryReconstruct,
        false,
        Vec::new(),
        json!({}),
    );
    o.code = Some(ErrorCode::ScaleCardNotFound);
    w.host.end(o);
    let e = next_event(&mut events, "design.needs_photos").await;
    assert_eq!(e["title"], "Knob: more photos needed");
    assert!(
        e["detail"]
            .as_str()
            .unwrap()
            .contains("scale_card_not_found"),
        "{e}"
    );
    let mut o = outcome(
        &run_of(&b),
        Task::PhotogrammetryReconstruct,
        false,
        Vec::new(),
        json!({}),
    );
    o.code = Some(ErrorCode::Internal);
    w.host.end(o);
    let e = next_event(&mut events, "design.failed").await;
    assert_eq!(e["title"], "Lid failed");
    assert!(
        e["design_id"]
            .as_str()
            .is_some_and(|d| d.starts_with("dsn_"))
    );
    assert!(
        e["project_id"]
            .as_str()
            .is_some_and(|p| p.starts_with("prj_"))
    );
    assert!(e["detail"].as_str().is_some_and(|d| !d.is_empty()));
    let kept: Vec<String> = crate::notifications::recent(&w.app, None)
        .await
        .unwrap()
        .into_iter()
        .inspect(|e| {
            if e.kind.name().starts_with("design.") {
                assert!(e.design_id.is_some() && e.project_id.is_some(), "{e:?}");
            }
        })
        .map(|e| e.kind.name().to_owned())
        .collect();
    for kind in [
        "design.version_built",
        "design.approved",
        "design.needs_photos",
        "design.failed",
    ] {
        assert!(kept.iter().any(|k| k == kind), "{kind} in {kept:?}");
    }
}

#[test]
fn ready_for_intake_and_quiet_changes() {
    let row = |state: State, source: Source| DesignRow {
        design_id: "dsn_x".into(),
        project_id: "prj_x".into(),
        state,
        d: store::DesignData {
            name: "Knob".into(),
            source,
            description: None,
            model_file_id: None,
            state_reason: None,
            prior_state: None,
            answers: Map::new(),
            scale_bar_mm: None,
            scan: None,
            scan_cad_mesh: None,
            scan_tier: None,
            scan_pipeline: None,
            fell_back: false,
            run: None,
            created_by: store::Actor::system(),
        },
        created_at: 0,
        updated_at: 0,
    };
    let e = events::event_for(State::Cleaning, &row(State::Intake, Source::Photos), &[]).unwrap();
    assert_eq!(
        e.kind,
        crate::notifications::EventKind::DesignReadyForIntake
    );
    assert_eq!(e.title, "Knob: the scan is ready");
    assert_eq!(e.design_id.as_deref(), Some("dsn_x"));
    assert_eq!(e.project_id.as_deref(), Some("prj_x"));
    let e = events::event_for(State::Cleaning, &row(State::Intake, Source::Model), &[]).unwrap();
    assert_eq!(e.title, "Knob: the model is ready");
    // Created straight into intake, a build that returned, an abandon: no event.
    assert!(
        events::event_for(
            State::Created,
            &row(State::Intake, Source::Description),
            &[]
        )
        .is_none()
    );
    assert!(
        events::event_for(
            State::Modeling,
            &row(State::Intake, Source::Description),
            &[]
        )
        .is_none()
    );
    assert!(
        events::event_for(
            State::Review,
            &row(State::Abandoned, Source::Description),
            &[]
        )
        .is_none()
    );
}

// --- A project folder re-read withdraws a changed output's approval (P1-25) -----------------

/// A finished split `cad.build`: STEP, STL, 3MF, GLB, two pieces and the
/// plate.
async fn build_split(w: &World, run: &RunId) {
    let outputs = vec![
        w.output("step", "part.step", "model/step", FileKind::Cad)
            .await,
        w.output("stl", "part.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output("3mf", "part.3mf", "model/3mf", FileKind::Mesh)
            .await,
        w.output("glb", "part.glb", "model/gltf-binary", FileKind::Mesh)
            .await,
        w.output("piece_1", "piece_1.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output("piece_2", "piece_2.stl", "model/stl", FileKind::Mesh)
            .await,
        w.output("plate", "plate.3mf", "model/3mf", FileKind::Mesh)
            .await,
    ];
    let piece = |index: u32| {
        json!({"index": index, "kind": "part",
               "bounding_box_mm": {"x": 100.0, "y": 40.0, "z": 15.0}, "fits_target": true})
    };
    let data = json!({
        "bounding_box_mm": {"x": 200.0, "y": 40.0, "z": 15.0},
        "volume_mm3": 21000.0,
        "solids": 1,
        "mesh_only": false,
        "fits_target": false,
        "key_dimensions": [{"name": "width", "value": 200.0, "unit": "mm"}],
        "pieces": [piece(1), piece(2)],
    });
    w.host
        .end(outcome(run, Task::CadBuild, true, outputs, data));
}

/// A split design, built and approved by the person: its ID, its project
/// and its version.
async fn approved_split(w: &World) -> (String, String, VersionRow) {
    let before = w.host.asked().len();
    let id = intake_design(w).await;
    w.tool(
        "update_design",
        json!({"design_id": id, "base_version": 0, "change_summary": "First", "document": l_bracket()}),
    )
    .await
    .unwrap();
    let runs = w.until_runs(before + 1).await;
    build_split(w, &runs[before].0).await;
    w.until(&id, State::Review).await;
    let v = w.versions(&id).await.pop().unwrap();
    let path = format!("/v1/design-versions/{}/approve", v.version_id);
    let (status, body) = w.http(Method::POST, &path, "tray", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = w.row(&id).await;
    assert_eq!(row.state, State::Approved);
    let v = w.versions(&id).await.pop().unwrap();
    (id, row.project_id, v)
}

/// Write `m` as the project's manifest, as a program on the PC would.
fn write_manifest(w: &World, m: &crate::projects::manifest::Manifest) {
    let dir = crate::projects::project_dir(&w.app, &m.project_id);
    std::fs::write(dir.join("project.json"), m.to_bytes()).unwrap();
}

async fn project_version_state(w: &World, version_id: &str) -> String {
    let (state,): (String,) =
        sqlx::query_as("SELECT state FROM project_versions WHERE version_id = ?")
            .bind(version_id)
            .fetch_one(w.app.db.pool())
            .await
            .unwrap();
    state
}

async fn recorded_hashes(w: &World, version_id: &str) -> Vec<Option<String>> {
    sqlx::query_as::<_, (Option<String>,)>(
        "SELECT approved_sha256 FROM design_outputs WHERE version_id = ? ORDER BY file_id",
    )
    .bind(version_id)
    .fetch_all(w.app.db.pool())
    .await
    .unwrap()
    .into_iter()
    .map(|(h,)| h)
    .collect()
}

/// The plate, a piece or the STEP of an approved version, edited in the
/// project folder (its bytes and the manifest's hash): the re-read drops
/// the approval everywhere (the manifest, the index, the design service's
/// version and the recorded hashes), puts the design back in `review`
/// with `reapproval_needed`, logs it, and slicing that output stays
/// refused. A re-read that changes no output keeps the approval (P1-25;
/// projects spec, "The manifest"; photos-to-cad spec, "Approval of a
/// design version").
#[tokio::test(flavor = "multi_thread")]
async fn reread_with_a_changed_output_withdraws_the_approval_everywhere() {
    let w = World::new(false).await;
    for output in ["plate.3mf", "piece_2.stl", "part.step"] {
        let (id, project, v) = approved_split(&w).await;
        let recorded = v.v.approved.as_ref().unwrap().hashes.clone();
        let mut names: Vec<&str> = recorded.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["piece_1", "piece_2", "plate", "step", "stl", "threemf"],
            "{output}"
        );

        // A re-read that changes no design output keeps the approval.
        let mut m = w.manifest(&project).await;
        m.name = format!("{} renamed", m.name);
        write_manifest(&w, &m);
        let r = crate::projects::rebuild(&w.app).await.unwrap();
        assert_eq!((r.reread, r.needs_attention.len()), (1, 0), "{output}");
        assert_eq!(w.row(&id).await.state, State::Approved, "{output}");
        assert_eq!(
            w.versions(&id).await[0].state,
            VersionState::Approved,
            "{output}"
        );
        assert!(
            recorded_hashes(&w, &v.version_id)
                .await
                .iter()
                .all(Option::is_some),
            "{output}"
        );
        let mut m = w.manifest(&project).await;
        assert_eq!(m.designs[0].versions[0].state, VersionState::Approved);

        // The output changed on the PC: new bytes, and the manifest's hash
        // and size with them.
        let suffix = format!("{id}/v1/{output}");
        let entry = m
            .files
            .iter_mut()
            .find(|f| f.path.ends_with(&suffix))
            .unwrap_or_else(|| panic!("{output} in the manifest"));
        let file_id = entry.file_id.clone();
        let bytes = format!("edited on the PC {output}").into_bytes();
        let dir = crate::projects::project_dir(&w.app, &project);
        let on_disk = crate::projects::folder::join(&dir, &entry.path);
        std::fs::write(&on_disk, &bytes).unwrap();
        entry.sha256 = crate::projects::folder::sha256(&bytes);
        entry.bytes = bytes.len() as u64;
        write_manifest(&w, &m);
        let r = crate::projects::rebuild(&w.app).await.unwrap();
        assert_eq!((r.reread, r.needs_attention.len()), (1, 0), "{output}");

        // The design service: the version built with no approval, its
        // outputs' recorded hashes gone, the design back in review.
        let versions = w.versions(&id).await;
        assert_eq!(versions[0].state, VersionState::Built, "{output}");
        assert_eq!(versions[0].v.approved, None, "{output}");
        assert!(
            recorded_hashes(&w, &v.version_id)
                .await
                .iter()
                .all(Option::is_none),
            "{output}"
        );
        let row = w.row(&id).await;
        assert_eq!(row.state, State::Review, "{output}");
        assert_eq!(
            row.d.state_reason.as_ref().map(|r| r.code.as_str()),
            Some(REAPPROVAL_NEEDED),
            "{output}"
        );
        assert_eq!(
            w.transitions(&id).await.last().unwrap(),
            &t(Some("approved"), "review", "system"),
            "{output}"
        );
        // The project: the manifest and the index agree.
        let m = w.manifest(&project).await;
        assert_eq!(m.designs[0].state, State::Review, "{output}");
        assert_eq!(m.designs[0].versions[0].state, VersionState::Built);
        assert_eq!(m.designs[0].versions[0].approved, None);
        assert_eq!(project_version_state(&w, &v.version_id).await, "built");
        // The activity log.
        let mut tx = w.app.db.read().await.unwrap();
        let log = crate::activity::recent(&mut tx, 500).await.unwrap();
        tx.rollback().await.unwrap();
        let reset = log
            .iter()
            .find(|e| e.action == "design.approval_reset" && e.subject.as_deref() == Some(&id))
            .unwrap_or_else(|| panic!("{output}: design.approval_reset"));
        assert_eq!(reset.actor_kind, "system");
        assert_eq!(reset.detail["version_id"], json!(v.version_id));
        assert_eq!(reset.detail["reason"], json!(REAPPROVAL_NEEDED));
        assert!(log.iter().any(|e| e.action == "design.state_changed"
            && e.subject.as_deref() == Some(&id)
            && e.detail["to"] == json!("review")
            && e.detail["reason"] == json!(REAPPROVAL_NEEDED)));
        let reread = log
            .iter()
            .find(|e| e.action == "project.reread" && e.subject.as_deref() == Some(&project))
            .unwrap();
        assert_eq!(reread.detail["approvals_dropped"], json!(1), "{output}");
        assert_eq!(reread.detail["versions_reset"], json!(1), "{output}");
        // The version JSON: no approval.
        let (status, got) = w
            .http(
                Method::GET,
                &format!("/v1/design-versions/{}", v.version_id),
                "tray",
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(got["version"]["approved"], Value::Null, "{output}");
        assert_eq!(got["version"]["state"], "built");

        // Slicing stays refused: by design, and the changed file by its ID.
        let e = approved_version(&w.app, &id, 1).await.unwrap_err();
        assert_eq!(e.code(), "design_not_approved", "{output}");
        let file = files::get_file(&w.app, &w.me(), &file_id).await.unwrap();
        assert!(
            crate::slicing::unapproved_design_output(&w.app, &file)
                .await
                .unwrap(),
            "{output} by file_id"
        );

        // The person approves again with the human-only button (an agent
        // cannot): the changed output is not recorded (not the bytes the
        // build made), so it still cannot be sliced.
        let path = format!("/v1/design-versions/{}/approve", v.version_id);
        let (status, body) = w.http(Method::POST, &path, "agent", None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = w.http(Method::POST, &path, "tray", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let hashes = body["version"]["approved"]["hashes"].as_object().unwrap();
        assert_eq!(
            hashes.len(),
            5,
            "{output}: every output but the changed one"
        );
        let file = files::get_file(&w.app, &w.me(), &file_id).await.unwrap();
        assert!(
            crate::slicing::unapproved_design_output(&w.app, &file)
                .await
                .unwrap(),
            "{output} after approving again"
        );
    }
}
