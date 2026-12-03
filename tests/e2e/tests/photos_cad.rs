//! The P1 exit criteria, end to end (docs/plan/p1-12-photos-cad-end-to-end.md;
//! roadmap "P1 — Photos → CAD"; `photos-to-cad.md`, "Tests"): the real
//! server, SQLite, hub, job runtime, Assistant, worker host and design
//! service, on the real Python workers (`refab_workers`) with fake engines
//! (the fake AliceVision engine pack, the fake slicer), and the real
//! bridge core and gate driving the fake Marlin device. See `refab_e2e::p1`.
//!
//! Each test needs the workers' Python environment (`uv sync`); without it
//! it says so and passes, like the server's own real-worker tests (CI's
//! Rust job has none). The criteria the fakes cannot prove (real photos,
//! a real AliceVision on a real GPU, a real slicer and printer) are steps
//! of `docs/plan/hardware-checklist-photos-to-cad.md`, which maps every
//! criterion to a test here or a step there.

use std::collections::BTreeMap;
use std::time::Duration;

use refab_api::workers::{RunRequest, RunState};
use refab_e2e::model::{self, ScriptedModel, find_str, tool_result};
use refab_e2e::p1::{self, McpAgent, Workers, rtx};
use refab_e2e::random_hex;
use refab_e2e::world::{World, ender3, fake_ender3};
use refab_protocol::worker::{ErrorCode, Limits, Task};
use serde_json::{Value, json};

/// A scan, a build or a slice on a CI machine.
const WORK: Duration = Duration::from_secs(300);
const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_secs(15);

macro_rules! workers_or_skip {
    ($w:expr, $cfg:expr) => {
        match p1::start(&$w, $cfg).await {
            Some(host) => host,
            None => {
                eprintln!("skipped: no workers' Python (.venv); run `uv sync`");
                return;
            }
        }
    };
}

/// The design's ID in a tool result.
fn design_id(result: &Value) -> String {
    find_str(result, "design_id").expect("a design")
}

/// A person's intake answers for a bracket, for `printer` if given.
fn bracket_answers(printer: Option<&str>) -> Value {
    let mut answers = json!({
        "purpose": "Holds a 20 mm shelf to the wall with M5 screws",
        "material": "PLA",
        "key_dimensions": [
            {"name": "width", "value_mm": 60.0, "source": "person"},
            {"name": "hole_d", "value_mm": 5.5, "tolerance_mm": 0.2, "source": "person"},
        ],
    });
    if let Some(p) = printer {
        answers["printer_id"] = json!(p);
    }
    answers
}

/// Wait until the job is `state` (the phone's view) and return it.
async fn wait_job(w: &World, job: &str, state: &str) -> Value {
    w.wait_job(job, state, WORK).await
}

/// How many worker runs of `task` the host recorded.
async fn runs_of(w: &World, task: &str) -> i64 {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM worker_runs WHERE task = ?")
        .bind(task)
        .fetch_one(w.server.state.db.pool())
        .await
        .unwrap();
    n
}

/// `a` within `tol` of `b`.
fn near(a: &Value, b: f64, tol: f64) -> bool {
    a.as_f64().is_some_and(|a| (a - b).abs() <= tol)
}

// --- 1 · A bracket from a description and measurements prints from the phone ---

/// Roadmap P1 exit criterion 1. The person asks the Assistant in the app
/// for a shelf bracket with their measurements; the Assistant creates the
/// design, records the intake, writes the L-bracket document and the CAD
/// worker builds it (build123d on Open CASCADE) for the Ender 3; the app
/// shows the 3D preview card; the person approves the version (human
/// only); the Assistant slices it with the user's slicer (fake) and asks to
/// print; the person approves the job with bed-clear; the bridge's gate
/// accepts the human token and the fake Ender 3 runs the G-code once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_bracket_from_description_prints_from_phone() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    workers_or_skip!(w, Workers::default());
    let key = format!("sk-ant-e2e-{}", random_hex(20));
    let model = ScriptedModel::new(&key);
    w.assistant(&key, model.clone()).await;
    let printer_s = printer.to_string();

    // Turn 1: create the design, record the intake, write version 1.
    model.then(|_| {
        model::tool(
            "c1",
            "create_design",
            json!({"name": "Shelf bracket", "source": "description",
                   "description": "An L-bracket for a shelf: 60 mm wide, 40 mm legs, 5 mm thick, two M5 holes per leg."}),
        )
    });
    {
        let printer = printer_s.clone();
        model.then(move |req| {
            let (result, error) = tool_result(req, "c1").expect("create_design's result");
            assert!(!error, "create_design failed: {result}");
            let id = design_id(&result);
            model::tool(
                "i1",
                "answer_intake",
                json!({"design_id": id, "answers": bracket_answers(Some(&printer))}),
            )
        });
    }
    model.then(|req| {
        let (result, error) = tool_result(req, "i1").expect("answer_intake's result");
        assert!(!error, "answer_intake failed: {result}");
        assert_eq!(
            result["result"]["design"]["intake"]["complete"], true,
            "{result}"
        );
        let id = design_id(&result);
        model::tool(
            "u1",
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "First version",
                   "document": p1::l_bracket(60.0, 5.0)}),
        )
    });
    model.then(|req| {
        let (result, error) = tool_result(req, "u1").expect("update_design's result");
        assert!(!error, "update_design failed: {result}");
        model::text("Building version 1 for the Ender 3.")
    });

    let mut socket = w.phone.socket().await;
    socket
        .until("assistant.status", SHORT, |f| {
            f["type"] == "assistant.status"
        })
        .await;
    socket
        .send(json!({"type": "user.text", "message_id": "m1",
                     "text": "Design a shelf bracket: 60 mm wide, 40 mm legs, 5 mm thick, M5 holes. Print it on the Ender 3 in PLA."}))
        .await;
    socket
        .until("the Assistant's first reply", LONG, |f| {
            f["type"] == "assistant.text" && f["text"] == "Building version 1 for the Ender 3."
        })
        .await;
    let (_, designs) = w.phone.call("GET", "/v1/designs", None).await;
    let id = designs["designs"][0]["design_id"]
        .as_str()
        .expect("the design is listed")
        .to_owned();

    // The CAD worker builds it: the bracket's box, for the intake's printer.
    let built = p1::wait_design(&w, &id, "review", WORK).await;
    let version = &built["version"];
    assert_eq!(version["state"], "built", "{built:#}");
    let bbox = &version["bounding_box_mm"];
    for (axis, mm) in [("x", 60.0), ("y", 40.0), ("z", 40.0)] {
        assert!(near(&bbox[axis], mm, 0.01), "{axis}: {bbox}");
    }
    assert_eq!(version["target"]["chosen"], "intake", "{version}");
    assert_eq!(version["target"]["printer_id"], printer_s.as_str());
    assert_eq!(version["fits_target"], true);
    for f in ["step", "stl", "threemf", "glb"] {
        assert!(
            version["files"][f].is_string() || version["files"][f].is_object(),
            "{f}: {version}"
        );
    }
    assert!(
        version["key_dimensions"]
            .as_array()
            .is_some_and(|k| !k.is_empty()),
        "key dimensions: {version}"
    );
    let version_id = version["version_id"].as_str().unwrap().to_owned();

    // Turn 2: the 3D preview card, by ID only.
    {
        let id = id.clone();
        model.then(move |_| model::tool("r1", "render_preview", json!({"design_id": id})));
    }
    model.then(|req| {
        let (result, error) = tool_result(req, "r1").expect("render_preview's result");
        assert!(!error, "render_preview failed: {result}");
        model::text("Here is version 1. Approve it in the card if it looks right.")
    });
    socket
        .send(json!({"type": "user.text", "message_id": "m2", "text": "Show me"}))
        .await;
    let card = socket
        .until("the 3D preview card", LONG, |f| {
            f["type"] == "assistant.a2ui" && f.to_string().contains("DesignPreview")
        })
        .await;
    assert_eq!(find_str(&card, "designId").as_deref(), Some(id.as_str()));
    socket
        .until("the reply", LONG, |f| {
            f["type"] == "assistant.text"
                && f["text"] == "Here is version 1. Approve it in the card if it looks right."
        })
        .await;

    // The person approves the version (the app's ApproveDesignButton).
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/design-versions/{version_id}/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 200, "approve the version: {res}");
    assert_eq!(res["version"]["state"], "approved", "{res}");

    // Turn 3: slice it for the Ender 3 with the user's slicer.
    {
        let (id, printer) = (id.clone(), printer_s.clone());
        model.then(move |_| {
            model::tool(
                "s1",
                "slice",
                json!({"printer_id": printer, "design_id": id, "version": 1}),
            )
        });
    }
    model.then(|req| {
        let (result, error) = tool_result(req, "s1").expect("slice's result");
        assert!(!error, "slice failed: {result}");
        model::text("Slicing it now.")
    });
    socket
        .send(json!({"type": "user.text", "message_id": "m3", "text": "Looks good, print it on the Ender 3"}))
        .await;
    socket
        .until("the reply", LONG, |f| {
            f["type"] == "assistant.text" && f["text"] == "Slicing it now."
        })
        .await;
    let (_, jobs) = w.phone.call("GET", "/v1/jobs", None).await;
    let job_id = jobs["jobs"][0]["job_id"].as_str().unwrap().to_owned();
    let job = wait_job(&w, &job_id, "ready").await;
    assert_eq!(job["printer_id"], printer_s.as_str(), "{job}");

    // Turn 4: the slice summary, then request_print; the approval card.
    {
        let job_id = job_id.clone();
        model.then(move |_| {
            model::tools(&[
                ("g1", "get_slice", json!({"job_id": job_id})),
                ("p1", "request_print", json!({"job_id": job_id})),
            ])
        });
    }
    model.then(|req| {
        let (slice, error) = tool_result(req, "g1").expect("get_slice's result");
        assert!(!error, "get_slice failed: {slice}");
        let (result, error) = tool_result(req, "p1").expect("request_print's result");
        assert!(!error, "request_print failed: {result}");
        assert_eq!(
            find_str(&result, "status").as_deref(),
            Some("awaiting_approval")
        );
        model::text("An approval card is waiting in the app.")
    });
    socket
        .send(json!({"type": "user.text", "message_id": "m4", "text": "Go ahead"}))
        .await;
    let card = socket
        .until("the approval card", LONG, |f| {
            f["type"] == "assistant.a2ui" && f.to_string().contains("ApprovalCard")
        })
        .await;
    let approval = find_str(&card, "approvalRequestId").expect("the card names its request");
    socket
        .until("the reply", LONG, |f| {
            f["type"] == "assistant.text" && f["text"] == "An approval card is waiting in the app."
        })
        .await;
    assert_eq!(model.steps_left(), 0, "the model ran its whole script");
    assert!(
        w.job_commands(&job_id).is_empty(),
        "nothing sent before the person approves"
    );

    // The person approves the print on the phone, ticking bed-clear.
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/jobs/{job_id}/approve"),
            Some(json!({"approval_request_id": approval, "bed_clear_confirmed": true})),
        )
        .await;
    assert_eq!(status, 200, "approve the print: {res}");
    let done = wait_job(&w, &job_id, "completed").await;

    // One job.prepare and one job.start with a human token for this
    // G-code; the gate accepted it; the fake Ender 3 ran the slicer's moves.
    let commands = w.job_commands(&job_id);
    let kinds: Vec<&str> = commands
        .iter()
        .map(|c| c["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["job.prepare", "job.start"], "{commands:#?}");
    let claims = &commands[1]["payload"]["token"]["claims"];
    assert_eq!(claims["approval"]["kind"], "human");
    assert_eq!(claims["bed_clear"]["kind"], "confirmed");
    assert_eq!(claims["printer_id"], printer_s.as_str());
    if let Some(sha) = done["gcode_sha256"].as_str() {
        assert_eq!(claims["gcode_sha256"], sha);
    }
    let acks = w.proxy.acks_of(commands[1]["id"].as_str().unwrap());
    assert_eq!(
        acks,
        [json!({"command_id": commands[1]["id"], "status": "accepted"})]
    );
    let executed: Vec<String> = w
        .bridge
        .drivers
        .devices(&printer)
        .iter()
        .flat_map(|d| d.executed())
        .collect();
    assert_eq!(
        executed
            .iter()
            .filter(|l| l.starts_with("G1 X120 Y120"))
            .count(),
        1,
        "the sliced bracket ran once: {executed:?}"
    );
}

// --- 2 · A scan with the scale card, on the CUDA tier, within 1 mm --------------

/// Photos of the known box on the scale card (the fake engine pack's
/// scene: a 40 × 40 × 30 mm box standing on the card, reconstructed in an
/// engine frame a similarity away from the card's), from the phone:
/// the photogrammetry worker runs the `full` pipeline for the CUDA tier,
/// the mesh worker checks the scale against the card, removes the ground
/// and repairs the mesh, and the scan's box is within 1 mm of the truth
/// with `high` confidence. A card a printer shrank to 95 %, with the check
/// bar measured as 95 mm, comes out in true millimetres too (the fake
/// scales its whole scene with the card, so the truth is then 38 × 38 ×
/// 28.5 mm, and a scale taken from the card as if true to size would be
/// 2 mm off). The roadmap's 50 mm feature is the hardware checklist's.
#[cfg_attr(windows, ignore = "the fake engine pack's programs are scripts (Unix)")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_scan_with_scale_card_within_1mm_on_cuda() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    workers_or_skip!(
        w,
        Workers {
            adapters: vec![rtx()],
            engine: Some(json!({})),
            ..Workers::default()
        }
    );
    let (_, token) = w.agent(json!(["view", "design", "prepare"])).await;
    let agent = McpAgent::new(&w, &token);

    let compute = agent.ok("get_compute_status", json!({})).await;
    let c = &compute["compute"];
    assert_eq!(c["effective_tier"], "cuda", "{compute:#}");
    assert_eq!(c["scan_quality"], "full", "{compute:#}");
    assert_eq!(c["engine_pack"]["installed"], true, "{compute:#}");

    for (scale_bar_mm, print_scale) in [(100.0, 1.0), (95.0, 0.95)] {
        p1::fake_engine_pack_config(&w, json!({"print_scale": print_scale}));
        let created = agent
            .ok(
                "create_design",
                json!({"name": format!("Box at {scale_bar_mm} mm"), "source": "photos",
                       "printer_id": printer}),
            )
            .await;
        let id = design_id(&created);
        assert_eq!(created["design"]["state"], "capturing", "{created}");

        // The person photographs it in the capture card and taps Done.
        p1::take_photos(&w, &id, 24).await;
        let (status, res) = w
            .phone
            .call(
                "POST",
                &format!("/v1/designs/{id}/capture/finish"),
                Some(json!({"scale_bar_mm": scale_bar_mm})),
            )
            .await;
        assert_eq!(status, 202, "finish capture: {res}");
        assert_eq!(res["design"]["state"], "reconstructing", "{res}");

        let scanned = p1::wait_design(&w, &id, "intake", WORK).await;
        let scan = &scanned["design"]["scan"];
        assert_eq!(scan["tier"], "cuda", "{scan:#}");
        assert_eq!(scan["quality"], "full", "{scan:#}");
        assert_eq!(scan["fell_back"], false, "{scan:#}");
        assert_eq!(scan["scale"]["confidence"], "high", "{scan:#}");
        let bbox = &scan["bounding_box_mm"];
        for (axis, mm) in [("x", 40.0), ("y", 40.0), ("z", 30.0)] {
            let truth = mm * print_scale;
            assert!(
                near(&bbox[axis], truth, 1.0),
                "{axis} is not within 1 mm of {truth} (card at {print_scale}): {scan:#}"
            );
        }

        // The Assistant checks a dimension with measure_model on the scan.
        let measured = agent
            .ok(
                "measure_model",
                json!({"design_id": id, "target": "scan",
                       "measurements": [{"kind": "bounding_box"}]}),
            )
            .await;
        let text = measured.to_string();
        assert!(text.contains("bounding_box"), "{measured:#}");
        assert!(
            text.contains(&format!("{}", 40.0 * print_scale))
                || text.contains(&format!("{:.1}", 40.0 * print_scale)),
            "measure_model gives the scan's size: {measured:#}"
        );
    }
}

// --- 2b · The CPU tier makes a draft and says so ---------------------------------

/// No GPU Refab can use: the tier is `cpu`, `get_compute_status` says a
/// scan is a coarse draft (what the Assistant passes on), and a scan runs
/// the `draft` pipeline and records it. Then without an engine pack scans
/// are refused (`engine_missing`), and the measurements path still works.
#[cfg_attr(windows, ignore = "the fake engine pack's programs are scripts (Unix)")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_scan_on_cpu_tier_is_a_draft_and_says_so() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    workers_or_skip!(
        w,
        Workers {
            adapters: Vec::new(),
            engine: Some(json!({})),
            ..Workers::default()
        }
    );
    let (_, token) = w.agent(json!(["view", "design"])).await;
    let agent = McpAgent::new(&w, &token);

    let compute = agent.ok("get_compute_status", json!({})).await;
    let c = &compute["compute"];
    assert_eq!(c["effective_tier"], "cpu", "{compute:#}");
    assert_eq!(c["scan_quality"], "draft", "{compute:#}");
    let message = c["message"].as_str().unwrap_or_default().to_lowercase();
    assert!(
        message.contains("draft") && message.contains("processor"),
        "the Assistant's words say it is a draft on the processor: {message}"
    );

    let created = agent
        .ok(
            "create_design",
            json!({"name": "Box on the CPU", "source": "photos", "printer_id": printer}),
        )
        .await;
    let id = design_id(&created);
    p1::take_photos(&w, &id, 24).await;
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/designs/{id}/capture/finish"),
            Some(json!({"scale_bar_mm": 100.0})),
        )
        .await;
    assert_eq!(status, 202, "finish capture: {res}");
    let scanned = p1::wait_design(&w, &id, "intake", WORK).await;
    let scan = &scanned["design"]["scan"];
    assert_eq!(scan["tier"], "cpu", "{scan:#}");
    assert_eq!(scan["quality"], "draft", "{scan:#}");
    // The person reads the same from the app (GET /v1/compute).
    let (status, res) = w.phone.call("GET", "/v1/compute", None).await;
    assert_eq!(status, 200, "{res}");
    assert_eq!(res["compute"]["scan_quality"], "draft", "{res}");
}

// --- 3 · The CAD worker refuses any document outside the schema ------------------

/// Documents outside the schema are refused by the server
/// (`design_invalid`, nothing stored, no build run), whatever the agent
/// sends: an unknown feature carrying code, a field the schema does not
/// name, a newer schema version, a parameter that is text. The CAD
/// worker refuses the same on its own when a document reaches it past the
/// server, and refuses a division by zero, which today only it checks
/// (see `e2e_p1_server_refuses_a_division_by_zero_before_storing`). Text that looks like code is only ever data: a document
/// whose name and descriptions hold Python builds, and the Python never
/// runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_design_outside_schema_refused_and_no_code_runs() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    let host = workers_or_skip!(w, Workers::default());
    let (_, token) = w.agent(json!(["view", "design"])).await;
    let agent = McpAgent::new(&w, &token);
    let created = agent
        .ok(
            "create_design",
            json!({"name": "Bracket", "source": "description", "printer_id": printer}),
        )
        .await;
    let id = design_id(&created);
    agent
        .ok(
            "answer_intake",
            json!({"design_id": id, "answers": bracket_answers(None)}),
        )
        .await;

    let marker = w.dir.path().join("pwned");
    let python = format!("__import__('os').system('touch {}')", marker.display());
    let mut code_feature = p1::l_bracket(60.0, 5.0);
    code_feature["features"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "evil", "type": "python", "code": python}));
    let mut extra_field = p1::l_bracket(60.0, 5.0);
    extra_field["script"] = json!(python);
    let mut newer = p1::l_bracket(60.0, 5.0);
    newer["schema_version"] = json!(2);
    let mut exec_param = p1::l_bracket(60.0, 5.0);
    exec_param["parameters"]["width"]["value"] = json!(python);

    for (what, doc, code) in [
        ("a feature with code", code_feature, "schema_invalid"),
        (
            "a field the schema does not name",
            extra_field,
            "schema_invalid",
        ),
        ("a newer schema version", newer, "unsupported_version"),
        ("a parameter that is a string", exec_param, "schema_invalid"),
    ] {
        let (res, error) = agent
            .call(
                "update_design",
                json!({"design_id": id, "base_version": 0, "change_summary": "Try", "document": doc}),
            )
            .await;
        assert!(error, "{what} was accepted: {res}");
        assert_eq!(res["code"], "design_invalid", "{what}: {res}");
        let errors = res["detail"]["errors"].as_array().expect("the errors");
        assert!(
            errors.iter().any(|e| e["code"] == code),
            "{what}: expected {code}: {res}"
        );
        assert!(
            !res.to_string().contains("__import__"),
            "a refusal never echoes the document's text: {res}"
        );
    }
    let d = p1::design(&w, &id).await;
    assert_eq!(d["design"]["latest_version"], Value::Null, "nothing stored");
    assert_eq!(d["design"]["state"], "intake");
    assert_eq!(runs_of(&w, "cad.build").await, 0, "no build was started");

    // Past the server: the CAD worker checks the document itself and
    // refuses it before its modelling code runs.
    let mut bad = p1::l_bracket(60.0, 5.0);
    bad["features"][0]["type"] = json!("python");
    bad["features"][0]["code"] = json!(python);
    let bytes = serde_json::to_vec(&bad).unwrap();
    let file_id = refab_api::ids::new_id("fil");
    w.server.state.files.write(&file_id, &bytes).await.unwrap();
    sqlx::query(
        "INSERT INTO files (file_id, kind, name, content_type, size_bytes, sha256, created_by_kind, created_at)
         VALUES (?, 'other', 'document.json', 'application/json', ?, ?, 'agent', unixepoch())",
    )
    .bind(&file_id)
    .bind(bytes.len() as i64)
    .bind(refab_api::files::sha256_hex(&bytes))
    .execute(w.server.state.db.pool())
    .await
    .unwrap();
    let request: RunRequest = refab_api::designs::runs::build_request(
        "dsn_e2e_past_the_server",
        &file_id,
        BTreeMap::new(),
        None,
        false,
    );
    let run = host.submit(request).await.expect("queued");
    let outcome = tokio::time::timeout(WORK, host.wait(&run))
        .await
        .expect("the run ends")
        .expect("known");
    assert_eq!(outcome.state, RunState::Failed, "{outcome:?}");
    assert_eq!(outcome.code, Some(ErrorCode::DesignInvalid), "{outcome:?}");
    assert!(outcome.outputs.is_empty());

    // A division by zero: refused, by the server or else by the worker
    // (the version `build_failed`, with the worker's errors).
    let (res, error) = agent
        .call(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "Try",
                   "document": div_zero()}),
        )
        .await;
    let base = if error {
        assert_eq!(res["code"], "design_invalid", "{res}");
        0
    } else {
        let failed = p1::wait_built(&w, &id, WORK).await;
        let version = &failed["version"];
        assert_eq!(version["state"], "build_failed", "{failed:#}");
        // The worker's own errors name expression_invalid; the version
        // keeps only its code today (see
        // `e2e_p1_build_failure_keeps_the_workers_errors`).
        assert!(
            version["errors"]
                .as_array()
                .is_some_and(|e| e.iter().any(|e| matches!(
                    e["code"].as_str(),
                    Some("expression_invalid" | "design_invalid")
                ))),
            "{failed:#}"
        );
        assert_eq!(failed["design"]["state"], "intake", "back where it was");
        1
    };

    // Code in a document's text is data: it builds, and nothing runs it.
    let mut text = p1::l_bracket(60.0, 5.0);
    text["description"] = json!(python);
    text["parameters"]["width"]["description"] = json!(python);
    let res = agent
        .ok(
            "update_design",
            json!({"design_id": id, "base_version": base, "change_summary": python, "document": text}),
        )
        .await;
    assert_eq!(res["version"]["version"], base + 1, "{res}");
    let built = p1::wait_built(&w, &id, WORK).await;
    assert_eq!(built["version"]["state"], "built", "{built:#}");
    assert!(!marker.exists(), "the document's text ran as code");
}

/// The L-bracket with its base's width divided by zero.
fn div_zero() -> Value {
    let mut doc = p1::l_bracket(60.0, 5.0);
    doc["features"][0]["size"][0] = json!({"op": "div", "args": [{"param": "width"}, 0]});
    doc
}

/// `design-document.md`, "Checking and refusal": a document is checked
/// twice, the same way, and the server's `update_design` answers
/// `design_invalid` for a stage-3 error such as a division by zero
/// (`expression_invalid`), naming where it is; nothing is stored and no
/// build runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_server_refuses_a_division_by_zero_before_storing() {
    let w = World::start(fake_ender3(2)).await;
    workers_or_skip!(w, Workers::default());
    let (_, token) = w.agent(json!(["view", "design"])).await;
    let agent = McpAgent::new(&w, &token);
    let created = agent
        .ok(
            "create_design",
            json!({"name": "Bracket", "source": "description"}),
        )
        .await;
    let id = design_id(&created);
    agent
        .ok(
            "answer_intake",
            json!({"design_id": id, "answers": bracket_answers(None)}),
        )
        .await;
    let (res, error) = agent
        .call(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "Try",
                   "document": div_zero()}),
        )
        .await;
    assert!(error, "a division by zero was stored: {res}");
    assert_eq!(res["code"], "design_invalid", "{res}");
    let errors = res["detail"]["errors"].as_array().expect("errors");
    assert!(
        errors.iter().any(|e| e["code"] == "expression_invalid"
            && e["path"] == "/features/0/size/0"
            && e["feature_id"] == "base"),
        "{res}"
    );
    assert_eq!(
        p1::design(&w, &id).await["design"]["latest_version"],
        Value::Null
    );
    assert_eq!(runs_of(&w, "cad.build").await, 0, "nothing built");
}

/// `photos-to-cad.md`, "Modeling" and "Errors and retries": a build that
/// fails makes the version `build_failed` "with the errors", which the
/// Assistant reads with `get_design` to correct the document; the errors
/// are `design-document.md`'s `{code, path, feature_id?, message}`, and the
/// CAD worker sends them in `detail.errors`, which the worker host keeps
/// with the run's outcome: here a selector that matches nothing comes back
/// naming `inner_round` and its path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_build_failure_keeps_the_workers_errors() {
    let w = World::start(fake_ender3(2)).await;
    workers_or_skip!(w, Workers::default());
    let (_, token) = w.agent(json!(["view", "design"])).await;
    let agent = McpAgent::new(&w, &token);
    let created = agent
        .ok(
            "create_design",
            json!({"name": "Bracket", "source": "description"}),
        )
        .await;
    let id = design_id(&created);
    agent
        .ok(
            "answer_intake",
            json!({"design_id": id, "answers": bracket_answers(None)}),
        )
        .await;
    let mut doc = p1::l_bracket(60.0, 5.0);
    doc["features"][2]["edges"]["within"] = json!({"min": [500, 500, 500], "max": [600, 600, 600]});
    agent
        .ok(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "Try", "document": doc}),
        )
        .await;
    let failed = p1::wait_built(&w, &id, WORK).await;
    let version = &failed["version"];
    assert_eq!(version["state"], "build_failed", "{failed:#}");
    let errors = version["errors"].as_array().expect("errors");
    assert!(
        errors.iter().any(|e| e["code"] == "selection_empty"
            && e["feature_id"] == "inner_round"
            && e["path"] == "/features/2/edges"),
        "{failed:#}"
    );
}

// --- 4 · Workers have no network and are stopped by their limits ----------------

/// The real Python worker, run by the install's worker host: a connection
/// to this PC or the internet is refused; a run past its time limit is
/// stopped (`timed_out`), one past its memory limit too
/// (`memory_exceeded`, Linux in CI; Windows' job object on the owner's PC).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_workers_have_no_network_and_are_stopped_by_limits() {
    let w = World::start(fake_ender3(2)).await;
    let host = workers_or_skip!(w, Workers::default());
    let limits = Limits {
        time_s: 60,
        memory_mb: 1024,
        output_mb: 16,
        disk_mb: 64,
    };
    let echo = |params: Value, limits: Limits| RunRequest {
        task: Task::NoopEcho,
        inputs: Default::default(),
        params: params.as_object().unwrap().clone(),
        design_id: None,
        limits: Some(limits),
    };
    let run = |request: RunRequest| {
        let host = host.clone();
        async move {
            let id = host.submit(request).await.expect("queued");
            tokio::time::timeout(LONG, host.wait(&id))
                .await
                .expect("the run ends in time")
                .expect("known")
        }
    };

    // The server's own API, and a public address: both refused.
    let api = w.server.loopback().to_string();
    for target in [api.as_str(), "1.1.1.1:443"] {
        let outcome = run(echo(json!({"connect": target}), limits)).await;
        assert_eq!(outcome.state, RunState::Failed, "{target}: {outcome:?}");
        assert_eq!(
            outcome.message.as_deref(),
            Some("The network is blocked for workers."),
            "{target}: {outcome:?}"
        );
    }

    let started = std::time::Instant::now();
    let outcome = run(echo(
        json!({"sleep_s": 60, "progress_steps": 60}),
        Limits {
            time_s: 2,
            ..limits
        },
    ))
    .await;
    assert_eq!(outcome.code, Some(ErrorCode::TimedOut), "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(30));

    if cfg!(target_os = "linux") {
        let outcome = run(echo(
            json!({"allocate_mb": 512, "sleep_s": 30}),
            Limits {
                memory_mb: 256,
                ..limits
            },
        ))
        .await;
        assert_eq!(outcome.code, Some(ErrorCode::MemoryExceeded), "{outcome:?}");
    }

    // A run within its limits succeeds on the same host.
    let outcome = run(echo(
        json!({"progress_steps": 2, "write_bytes": 64}),
        limits,
    ))
    .await;
    assert_eq!(outcome.state, RunState::Succeeded, "{outcome:?}");
}

// --- 5 · Larger than the printer: split, approved, sliced per piece -------------

/// A design whose version 2 is the 300 mm L-bracket (15 mm thick) split
/// `auto` with 3 mm pins for the Ender 3, built; the design's ID, the
/// version's ID, its pieces and its plate's file ID.
async fn split_bracket(
    w: &World,
    agent: &McpAgent,
    printer: &str,
) -> (String, String, Vec<Value>, String) {
    let created = agent
        .ok(
            "create_design",
            json!({"name": "Long bracket", "source": "description", "printer_id": printer}),
        )
        .await;
    let id = design_id(&created);
    agent
        .ok(
            "answer_intake",
            json!({"design_id": id, "answers": bracket_answers(None)}),
        )
        .await;

    // Version 1, whole: larger than the target.
    agent
        .ok(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "300 mm wide",
                   "document": p1::l_bracket(300.0, 15.0)}),
        )
        .await;
    let v1 = p1::wait_built(w, &id, WORK).await;
    assert_eq!(v1["version"]["state"], "built", "{v1:#}");
    assert_eq!(v1["version"]["fits_target"], false, "{v1:#}");

    // Version 2: split automatically with 3 mm pins.
    let mut split = p1::l_bracket(300.0, 15.0);
    split["split"] =
        json!({"mode": "auto", "joint": {"kind": "pin", "diameter": 3, "length": 8, "count": 2}});
    agent
        .ok(
            "update_design",
            json!({"design_id": id, "base_version": 1, "change_summary": "Split in two with pins",
                   "document": split}),
        )
        .await;
    let v2 = p1::wait_built(w, &id, WORK).await;
    let version = &v2["version"];
    assert_eq!(version["state"], "built", "{v2:#}");
    assert_eq!(version["version"], 2);
    let pieces = version["pieces"].as_array().expect("pieces").clone();
    let plate = version["files"]["plate"]
        .as_str()
        .unwrap_or_else(|| panic!("a split version has a plate: {v2:#}"))
        .to_owned();
    (
        id,
        version["version_id"].as_str().unwrap().to_owned(),
        pieces,
        plate,
    )
}

/// A bracket 300 mm wide is larger than the Ender 3's 220 × 220 × 250 mm:
/// the version says it does not fit; with the person's agreement the
/// Assistant (here an agent on the PC) revises it with an `auto` split and
/// 3 mm pins, and the CAD worker cuts it into pieces that each fit within
/// the 5 mm margin. No agent can approve it, and nothing slices before the
/// person has; then the person approves the version with its pieces.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_large_part_split_into_pieces_that_fit_and_approved_by_person() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    workers_or_skip!(w, Workers::default());
    let (_, token) = w.agent(json!(["view", "design", "prepare"])).await;
    let agent = McpAgent::new(&w, &token);
    let (id, version_id, pieces, plate) = split_bracket(&w, &agent, printer.as_str()).await;

    assert!(pieces.len() >= 2, "{pieces:#?}");
    for p in &pieces {
        assert_eq!(p["kind"], "part", "{p}");
        assert_eq!(p["fits_target"], true, "a piece that does not fit: {p}");
        let size = &p["bounding_box_mm"];
        let mut dims: Vec<f64> = ["x", "y", "z"]
            .iter()
            .filter_map(|a| size[*a].as_f64())
            .collect();
        dims.sort_by(f64::total_cmp);
        assert_eq!(dims.len(), 3, "{p}");
        // Within the build volume less the 5 mm margin on each side.
        assert!(
            dims[0] <= 210.0 && dims[1] <= 210.0 && dims[2] <= 240.0,
            "{p}"
        );
    }
    let total: f64 = pieces
        .iter()
        .filter_map(|p| p["bounding_box_mm"]["x"].as_f64())
        .fold(0.0, f64::max);
    assert!(total < 220.0, "{pieces:#?}");

    // Not approved yet: nothing slices. No agent approves, by any path.
    let (res, error) = agent
        .call(
            "slice",
            json!({"printer_id": printer, "design_id": id, "version": 2}),
        )
        .await;
    assert!(error, "{res}");
    assert_eq!(res["code"], "design_not_approved", "{res}");
    // Nor does any of its files straight by `file_id`: each piece's STL
    // and the plate are design outputs (P1-24).
    let outputs: Vec<String> = pieces
        .iter()
        .map(|p| p["file_id"].as_str().expect("a piece's file").to_owned())
        .chain([plate.clone()])
        .collect();
    for file in &outputs {
        let (res, error) = agent
            .call("slice", json!({"printer_id": printer, "file_id": file}))
            .await;
        assert!(error, "{file}: {res}");
        assert_eq!(res["code"], "design_not_approved", "{file}: {res}");
    }
    let (status, res) = p1::agent_route(
        &w,
        &token,
        "POST",
        &format!("/v1/design-versions/{version_id}/approve"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 403, "{res}");
    assert_eq!(res["error"]["code"], "human_only", "{res}");
    let (res, error) = agent
        .call("approve_design", json!({"version_id": version_id}))
        .await;
    assert!(error, "no tool approves a design: {res}");

    // The person approves the version with its pieces.
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/design-versions/{version_id}/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 200, "approve: {res}");
    assert_eq!(res["version"]["state"], "approved", "{res}");
    // Approved with every output's hash: a piece now slices by `file_id`
    // too, and the plate is no longer refused for want of the approval.
    agent
        .ok(
            "slice",
            json!({"printer_id": printer, "file_id": outputs[0]}),
        )
        .await;
    let (res, error) = agent
        .call("slice", json!({"printer_id": printer, "file_id": plate}))
        .await;
    assert!(
        !error || res["code"] != "design_not_approved",
        "the approved plate: {res}"
    );
    // Version 1, whole and unapproved, is still refused.
    let (res, error) = agent
        .call(
            "slice",
            json!({"printer_id": printer, "design_id": id, "version": 1}),
        )
        .await;
    assert!(error, "{res}");
    assert_eq!(res["code"], "design_not_approved", "{res}");
}

/// `photos-to-cad.md`, "Slicing and printing" and "Tests": an approved
/// split version slices one job per piece (`slice` with `piece`), each for
/// the printer's effective profile; a piece that is not there is
/// `no_such_piece`. Each piece's job slices that piece's own STL, records
/// the piece, and is printed like any other job: `request_print` asks the
/// person for its own approval. Without a piece the plate is sliced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_split_pieces_slice_as_their_own_jobs() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    workers_or_skip!(w, Workers::default());
    let (_, token) = w.agent(json!(["view", "design", "prepare", "print"])).await;
    let agent = McpAgent::new(&w, &token);
    let (id, version_id, pieces, _) = split_bracket(&w, &agent, printer.as_str()).await;
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/design-versions/{version_id}/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 200, "approve: {res}");

    let mut jobs = Vec::new();
    for piece in 1..=pieces.len() {
        let res = agent
            .ok(
                "slice",
                json!({"printer_id": printer, "design_id": id, "version": 2, "piece": piece}),
            )
            .await;
        jobs.push(find_str(&res, "job_id").expect("a job"));
    }
    for (n, job) in jobs.iter().enumerate() {
        let j = wait_job(&w, job, "ready").await;
        assert_eq!(j["printer_id"], printer.as_str(), "{j}");
        let (s, error) = agent.call("get_slice", json!({"job_id": job})).await;
        assert!(!error, "{s}");
        let source = &s["slice"]["source"];
        assert_eq!(source["kind"], "design_version", "{s}");
        assert_eq!(source["piece"], n + 1, "{s}");
        assert_eq!(
            source["file_id"], pieces[n]["file_id"],
            "the piece's own STL: {s}"
        );
    }
    let (res, error) = agent
        .call(
            "slice",
            json!({"printer_id": printer, "design_id": id, "version": 2, "piece": pieces.len() + 1}),
        )
        .await;
    assert!(error, "{res}");
    assert_eq!(res["code"], "no_such_piece", "{res}");

    // Each piece prints as its own job, under the printer's approval mode.
    let (asked, error) = agent
        .call("request_print", json!({"job_id": jobs[0]}))
        .await;
    assert!(!error, "{asked}");
    assert_eq!(asked["status"], "awaiting_approval", "{asked}");
    let (other, _) = agent.call("get_job", json!({"job_id": jobs[1]})).await;
    assert_eq!(other["job"]["state"], "ready", "{other}");
}

// --- 6 · No printer chosen: designed for the largest ------------------------------

/// With no printer in the intake, the version is built for the printer with
/// the largest build volume on the install, and says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_no_printer_chosen_designs_for_the_largest() {
    let w = World::start(fake_ender3(2)).await;
    let ender = w.add_printer(ender3(true)).await;
    // A second, larger printer on the install (a person set its profile).
    let big = p1::add_printer_record(&w, "Big printer").await;
    let (status, res) = w
        .phone
        .call(
            "PATCH",
            &format!("/v1/settings/printer/{big}"),
            Some(json!({"set": {
                "machine.build_volume_mm": {"x": 300.0, "y": 300.0, "z": 400.0},
                "machine.nozzle_diameter_mm": 0.6,
            }})),
        )
        .await;
    assert_eq!(status, 200, "{res}");
    workers_or_skip!(w, Workers::default());
    let (_, token) = w.agent(json!(["view", "design"])).await;
    let agent = McpAgent::new(&w, &token);
    let created = agent
        .ok(
            "create_design",
            json!({"name": "Bracket", "source": "description"}),
        )
        .await;
    let id = design_id(&created);
    agent
        .ok(
            "answer_intake",
            json!({"design_id": id, "answers": bracket_answers(None)}),
        )
        .await;
    let res = agent
        .ok(
            "update_design",
            json!({"design_id": id, "base_version": 0, "change_summary": "First version",
                   "document": p1::l_bracket(60.0, 5.0)}),
        )
        .await;
    let target = &res["version"]["target"];
    assert_eq!(target["chosen"], "largest", "{res:#}");
    assert_eq!(target["printer_id"], big.as_str(), "{res:#}");
    assert_ne!(target["printer_id"], ender.as_str());
    assert!(
        near(&target["build_volume_mm"]["z"], 400.0, 0.001),
        "{target}"
    );
    let built = p1::wait_built(&w, &id, WORK).await;
    assert_eq!(built["version"]["state"], "built", "{built:#}");
    assert_eq!(built["version"]["target"]["chosen"], "largest");
    assert_eq!(built["version"]["fits_target"], true);
}

// --- 7 · Without the engine pack, scans are off ---------------------------------

/// No engine pack: `get_compute_status` says scans are unavailable, and a
/// scan is refused at once (`engine_missing`) while a description design
/// starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_p1_no_engine_pack_refuses_scans_only() {
    let w = World::start(fake_ender3(2)).await;
    workers_or_skip!(
        w,
        Workers {
            adapters: vec![rtx()],
            engine: None,
            ..Workers::default()
        }
    );
    let (_, token) = w.agent(json!(["view", "design"])).await;
    let agent = McpAgent::new(&w, &token);
    let compute = agent.ok("get_compute_status", json!({})).await;
    assert_eq!(
        compute["compute"]["scan_quality"], "unavailable",
        "{compute:#}"
    );
    let (res, error) = agent
        .call("create_design", json!({"name": "Scan", "source": "photos"}))
        .await;
    assert!(error, "{res}");
    assert_eq!(res["code"], "engine_missing", "{res}");
    agent
        .ok(
            "create_design",
            json!({"name": "Bracket", "source": "description"}),
        )
        .await;
}

// --- 8 · The one LGPL exception is Open CASCADE ----------------------------------

/// Roadmap P1 exit criterion 5 is `just licenses` (CI's licence job and the
/// checklist). This keeps its one exception honest from here: the workers'
/// LGPL list may name only Open CASCADE's packages, as the checker's own
/// `OCCT_PACKAGES` says.
#[test]
fn e2e_p1_lgpl_exception_is_open_cascade_only() {
    let root = p1::repo();
    let list =
        std::fs::read_to_string(root.join(".github/license-allowlists/workers-copyleft.txt"))
            .expect("the workers' LGPL list");
    let checker =
        std::fs::read_to_string(root.join(".github/license-allowlists/check_licenses.py"))
            .expect("the licence checker");
    assert!(
        checker.contains(r#"OCCT_PACKAGES = ("cadquery-ocp", "cadquery-ocp-novtk")"#),
        "the checker names Open CASCADE's packages"
    );
    for line in list.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = line.split_whitespace().next().unwrap().to_lowercase();
        assert!(
            matches!(name.as_str(), "cadquery-ocp" | "cadquery-ocp-novtk"),
            "an LGPL package other than Open CASCADE: {line}"
        );
        assert!(line.contains("LGPL"), "{line}");
    }
}
