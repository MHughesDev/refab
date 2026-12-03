//! The Photos → CAD part of the harness (P1-12; `photos-to-cad.md`,
//! "Tests"): the server's worker host and design service on the real
//! Python workers (`refab_workers`, from the repository's `uv sync`
//! environment), a fake engine pack (the photogrammetry worker's own test
//! programs, `services/workers/tests/fixtures/photogrammetry/
//! fake_alicevision.py`, under AliceVision's program names), the fake
//! slicer (`refab-fake-slicer`, refab-api's test binary, copied under
//! OrcaSlicer's name), and an outside agent on `/v1/mcp`.
//!
//! The workers are started as `refab_api::start_workers` starts them in
//! the product, with three test inputs: the worker command (the
//! development Python instead of the install's embedded one), the GPU
//! adapters (a fixed list instead of DXGI) and the limits of every task
//! but `noop.echo` (a scan's default asks for 30 GiB of free disk, more
//! than a CI machine has). Everything else, the host's queueing, retries,
//! containment, output checks and the design service on top, is the
//! product's code.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use refab_api::slicing::{self, ProcessRunner, RunOutcome, RunSpec, SlicerConfig};
use refab_api::workers::attempt::Timing;
use refab_api::workers::detect::FixedAdapters;
use refab_api::workers::tier::{Adapter, MajorMinor, VENDOR_NVIDIA};
use refab_api::workers::{HostConfig, WorkerCommand, WorkerHost};
use refab_protocol::worker::Limits;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::server::{loopback_client, request};
use crate::wait_for;
use crate::world::World;

/// The repository's root.
pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The workers' development Python (`uv sync`), if it exists. Without it
/// the P1 end-to-end tests that need a real worker say so and pass, as the
/// server's own real-worker tests do. CI's Rust job runs `uv sync` first,
/// so they run there.
pub fn worker_python() -> Option<PathBuf> {
    let python = if cfg!(windows) {
        repo().join(".venv/Scripts/python.exe")
    } else {
        repo().join(".venv/bin/python")
    };
    python.is_file().then_some(python)
}

/// An NVIDIA GPU the engine pack's minimums accept: the `cuda` tier.
pub fn rtx() -> Adapter {
    Adapter {
        vendor_id: VENDOR_NVIDIA,
        name: "NVIDIA GeForce RTX 3060".into(),
        vram_mb: Some(12_288),
        software: false,
        pci_bus_id: Some("00000000:01:00.0".into()),
        cuda_compute_capability: Some(MajorMinor(8, 6)),
        driver_cuda_version: Some(MajorMinor(12, 9)),
    }
}

/// The AliceVision programs the worker runs (`photos-to-cad.md`,
/// "Reconstruction").
const PROGRAMS: [&str; 11] = [
    "aliceVision_cameraInit",
    "aliceVision_featureExtraction",
    "aliceVision_imageMatching",
    "aliceVision_featureMatching",
    "aliceVision_incrementalSfM",
    "aliceVision_sfmTransform",
    "aliceVision_prepareDenseScene",
    "aliceVision_depthMapEstimation",
    "aliceVision_depthMapFiltering",
    "aliceVision_meshing",
    "aliceVision_meshFiltering",
];

/// Write a fake engine pack at `root`, as the photogrammetry worker's
/// tests make one (`pg_support.make_pack`): `engine.json` as the pack's
/// build writes it, the camera sensor database, and one script per
/// program that runs the fake AliceVision under `python`. `fake` is its
/// `fake.json` (the scene: the card's print scale, the photos that show
/// markers, those placed, …). Unix only: the scripts start by their
/// `#!` line (on Windows the worker looks for `.exe` programs).
pub fn fake_engine_pack(root: &Path, python: &Path, fake: Option<Value>) {
    let fixtures = repo().join("services/workers/tests/fixtures/photogrammetry");
    let fixtures = fixtures
        .canonicalize()
        .expect("the fake AliceVision is there");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::fs::create_dir_all(root.join("share/aliceVision")).unwrap();
    std::fs::write(
        root.join("share/aliceVision/cameraSensors.db"),
        "Fake;Phone;6.17;fake\n",
    )
    .unwrap();
    let manifest = json!({
        "name": "alicevision", "version": "3.3.7", "build": "refab", "build_id": "e2e",
        "programs_dir": "bin",
        "pipelines": {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}},
        "cuda": {"min_compute_capability": "5.0", "min_driver_cuda": "11.0"},
        "licences_dir": "licences",
    });
    std::fs::write(root.join("engine.json"), manifest.to_string()).unwrap();
    let root_s = root.to_str().expect("a UTF-8 path");
    for name in PROGRAMS {
        let script = root.join("bin").join(name);
        std::fs::write(
            &script,
            format!(
                "#!{}\nimport sys\nsys.path.insert(0, {:?})\nimport fake_alicevision\nfake_alicevision.main({:?}, {:?}, sys.argv[1:])\n",
                python.display(),
                fixtures.to_str().unwrap(),
                root_s,
                name,
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    if let Some(fake) = fake {
        std::fs::write(root.join("fake.json"), fake.to_string()).unwrap();
    }
}

/// Change the fake engine pack's scene (`fake.json`) for the next scan.
pub fn fake_engine_pack_config(world: &World, fake: Value) {
    let root = world.dir.path().join("install/engines/alicevision");
    std::fs::write(root.join("fake.json"), fake.to_string()).unwrap();
}

/// A second printer's record on the install (on the same bridge, on
/// another port), as `fleet::add_printer` stores one, without sending it
/// to the bridge: the design service only reads its profile. Its ID.
pub async fn add_printer_record(world: &World, name: &str) -> refab_protocol::PrinterId {
    let printer = refab_api::ids::printer();
    let device = world.bridge.device_id();
    let mut tx = world.server.state.db.write().await.unwrap();
    sqlx::query(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, discovery_key, created_at)
         VALUES (?, ?, ?, 'marlin_usb', '{\"kind\":\"usb\",\"port\":\"COM9\"}', NULL, unixepoch())",
    )
    .bind(printer.as_str())
    .bind(device.as_str())
    .bind(name)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('printer', ?, '{}', 0, unixepoch())",
    )
    .bind(printer.as_str())
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    printer
}

/// How the PC's workers are set up for a test.
pub struct Workers {
    /// The GPU adapters detection finds.
    pub adapters: Vec<Adapter>,
    /// The fake engine pack's `fake.json`; `None`: no engine pack.
    pub engine: Option<Value>,
    /// Install the fake slicer (else none is found: `slicer_missing`).
    pub slicer: bool,
}

impl Default for Workers {
    fn default() -> Self {
        Workers {
            adapters: Vec::new(),
            engine: None,
            slicer: true,
        }
    }
}

/// Every task's limits but `noop.echo`'s (which takes its request's).
pub fn task_limits() -> Limits {
    Limits {
        time_s: 600,
        memory_mb: 4096,
        output_mb: 512,
        disk_mb: 2048,
    }
}

/// Start the PC's workers for `world`'s server, as
/// `refab_api::start_workers` does, and register its slicer; the host.
/// `None` when there is no worker Python (the caller skips).
pub async fn start(world: &World, cfg: Workers) -> Option<Arc<WorkerHost>> {
    let python = worker_python()?;
    let install = world.dir.path().join("install");
    let engine_root = install.join("engines").join("alicevision");
    if let Some(fake) = cfg.engine {
        fake_engine_pack(&engine_root, &python, Some(fake));
    }
    let state = &world.server.state;
    let mut host_config = HostConfig::for_install(
        &world.server.config.data_dir,
        &install,
        Arc::new(FixedAdapters(Ok(cfg.adapters))),
    );
    host_config.command = WorkerCommand {
        program: python,
        args: ["-I", "-B", "-X", "utf8", "-m", "refab_workers"]
            .map(String::from)
            .to_vec(),
    };
    host_config.engine_root = engine_root;
    host_config.timing = Timing {
        hello: Duration::from_secs(30),
        ..Timing::default()
    };
    host_config.retry_delays = [Duration::from_millis(200), Duration::from_millis(200)];
    host_config.limits = Some(task_limits());
    let host = WorkerHost::start(
        state.db.clone(),
        state.files.clone(),
        state.clock.clone(),
        host_config,
    )
    .await
    .expect("the worker host starts");
    assert!(
        state.workers.set(host.clone()).is_ok(),
        "the workers start once"
    );
    refab_api::designs::Runtime::start(
        state,
        Arc::new(refab_api::designs::HostRunner(host.clone())),
    )
    .await
    .expect("the design service starts");
    // Detection runs in the background; scans wait for it.
    wait_for("GPU detection", Duration::from_secs(10), || {
        let host = host.clone();
        async move { (!host.compute_status().detecting).then_some(()) }
    })
    .await;

    if cfg.slicer {
        start_slicer(world);
    } else {
        register_slicer(world, None);
    }
    Some(host)
}

/// Install the fake slicer for `world`'s server and register it, without
/// the workers: what a test that only slices needs (M2-05).
pub fn start_slicer(world: &World) {
    let install = world.dir.path().join("install");
    let slicer = install_fake_slicer(&install.join("slicer"));
    register_slicer(world, Some(slicer));
}

fn register_slicer(world: &World, slicer: Option<FakeSlicer>) {
    let state = &world.server.state;
    let runner: Arc<dyn slicing::Runner> = match &slicer {
        Some(FakeSlicer::Program(_)) | None => Arc::new(ProcessRunner),
        Some(FakeSlicer::InProcess(_)) => Arc::new(InProcessSlicer),
    };
    slicing::register(
        &state.install.install_id.to_string(),
        SlicerConfig {
            path: slicer.map(|s| match s {
                FakeSlicer::Program(p) => p,
                FakeSlicer::InProcess(p) => p,
            }),
            search: false,
            timeout: Duration::from_secs(60),
            retry_delays: vec![Duration::from_millis(50), Duration::from_millis(50)],
            runner,
            work_dir: Some(world.dir.path().join("slicing")),
        },
    );
}

enum FakeSlicer {
    /// refab-api's `refab-fake-slicer`, copied as `orca-slicer`.
    Program(PathBuf),
    /// The same answers in this process, when the binary is not built
    /// (`cargo test -p refab-e2e` alone does not build refab-api's
    /// binaries; `cargo test --workspace` does).
    /// The path is a placeholder file under OrcaSlicer's name: the server
    /// asks only for a program that is a file, and the runner answers.
    InProcess(PathBuf),
}

/// The fake slicer copied to `dir` as OrcaSlicer, when it is built.
fn install_fake_slicer(dir: &Path) -> FakeSlicer {
    let exe = std::env::current_exe().expect("own path");
    let name = format!("refab-fake-slicer{}", std::env::consts::EXE_SUFFIX);
    let built = exe
        .ancestors()
        .skip(1)
        .take(3)
        .map(|d| d.join(&name))
        .find(|p| p.is_file());
    let Some(built) = built else {
        eprintln!("refab-fake-slicer is not built: slicing with the in-process fake");
        std::fs::create_dir_all(dir).unwrap();
        let placeholder = dir.join(format!("orca-slicer{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&placeholder, b"placeholder: answered in process").unwrap();
        return FakeSlicer::InProcess(placeholder);
    };
    std::fs::create_dir_all(dir).unwrap();
    let to = dir.join(format!("orca-slicer{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(built, &to).unwrap();
    FakeSlicer::Program(to)
}

/// The fake slicer's answers in this process: OrcaSlicer's banner, and
/// G-code with the temperatures of the config Refab wrote.
struct InProcessSlicer;

fn orca_setting(files: &[&str], key: &str) -> String {
    files
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .find_map(|v| match &v[key] {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => a.first().and_then(Value::as_str).map(str::to_owned),
            _ => None,
        })
        .unwrap_or_default()
}

#[async_trait]
impl slicing::Runner for InProcessSlicer {
    async fn identify(&self, _: &Path, _: &Path, _: Duration) -> Option<String> {
        Some("OrcaSlicer-02.01.01-fake:\nUsage: orca-slicer [ OPTIONS ]".into())
    }

    async fn run(&self, spec: &RunSpec, _cancel: watch::Receiver<bool>) -> RunOutcome {
        let arg = |flag: &str| {
            spec.args
                .iter()
                .position(|a| a == flag)
                .and_then(|i| spec.args.get(i + 1))
                .cloned()
                .unwrap_or_default()
        };
        let settings = arg("--load-settings");
        let filaments = arg("--load-filaments");
        let mut files: Vec<&str> = settings.split(';').collect();
        files.push(&filaments);
        let nozzle = orca_setting(&files, "nozzle_temperature");
        let bed = orca_setting(&files, "hot_plate_temp");
        // The same trailer as `refab-fake-slicer`: the policy reads the
        // material and nozzle the job was sliced for from it.
        let layer = orca_setting(&files, "layer_height");
        let material = orca_setting(&files, "filament_type");
        let nozzle_d = orca_setting(&files, "nozzle_diameter");
        let g = format!(
            "; generated by the Refab e2e fake slicer\nM140 S{bed}\nM104 S{nozzle}\nG28\nM190 S{bed}\nM109 S{nozzle}\n\
             G90\nM82\nG92 E0\nG1 Z0.3 F3000\nG1 X100 Y100 F3000\nG1 X120 Y100 E1.0\nG1 X120 Y120 E2.0\n\
             M104 S0\nM140 S0\nM84\n; filament used [mm] = 1234.56\n; filament used [g] = 3.71\n\
             ; estimated printing time (normal mode) = 12m 3s\n\
             ; filament_type = {material}\n; layer_height = {layer}\n; nozzle_diameter = {nozzle_d}\n"
        );
        let out = PathBuf::from(arg("--outputdir")).join("plate_1.gcode");
        match std::fs::write(out, g) {
            Ok(()) => RunOutcome::Exited {
                code: 0,
                tail: String::new(),
            },
            Err(e) => RunOutcome::Exited {
                code: 3,
                tail: e.to_string(),
            },
        }
    }
}

// --- An outside agent on /v1/mcp ------------------------------------------------

/// An agent on this PC calling tools on `/v1/mcp` (stateless Streamable
/// HTTP, JSON answers) with its grant token.
pub struct McpAgent {
    url: String,
    token: String,
    client: reqwest::Client,
}

impl McpAgent {
    pub fn new(world: &World, token: &str) -> McpAgent {
        McpAgent {
            url: format!("http://{}/v1/mcp", world.server.loopback()),
            token: token.to_owned(),
            client: loopback_client(),
        }
    }

    /// A tool call: its structured result (or `{code, message, detail?}`)
    /// and whether it is an error.
    pub async fn call(&self, tool: &str, arguments: Value) -> (Value, bool) {
        let res = self
            .client
            .post(&self.url)
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .body(
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": tool, "arguments": arguments}})
                .to_string(),
            )
            .send()
            .await
            .expect("the MCP endpoint answers");
        let status = res.status().as_u16();
        let body = res.bytes().await.unwrap_or_default();
        let answer: Value = serde_json::from_slice(&body).unwrap_or_else(|_| {
            panic!(
                "{tool}: {status} {}",
                String::from_utf8_lossy(&body)
                    .chars()
                    .take(500)
                    .collect::<String>()
            )
        });
        let result = &answer["result"];
        assert!(result.is_object(), "{tool}: {answer}");
        let structured = if result["structuredContent"].is_null() {
            result["content"][0]["text"]
                .as_str()
                .and_then(|t| serde_json::from_str(t).ok())
                .unwrap_or(Value::Null)
        } else {
            result["structuredContent"].clone()
        };
        (structured, result["isError"].as_bool().unwrap_or(false))
    }

    /// A call that must succeed; its result.
    pub async fn ok(&self, tool: &str, arguments: Value) -> Value {
        let (result, error) = self.call(tool, arguments).await;
        assert!(!error, "{tool} failed: {result}");
        result
    }
}

// --- Designs as the phone sees them ----------------------------------------------

/// The design and its latest version as the phone sees them
/// (`GET /v1/designs/{id}`): `{design, version}`.
pub async fn design(world: &World, design_id: &str) -> Value {
    let (status, res) = world
        .phone
        .call("GET", &format!("/v1/designs/{design_id}"), None)
        .await;
    assert_eq!(status, 200, "get design: {res}");
    res
}

/// Wait until the design is in `state`; `{design, version}`. Panics, with
/// the design, if it fails on the way or `limit` passes.
pub async fn wait_design(world: &World, design_id: &str, state: &str, limit: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let d = design(world, design_id).await;
        if d["design"]["state"] == state {
            return d;
        }
        assert!(
            d["design"]["state"] != "failed" && tokio::time::Instant::now() < deadline,
            "design {design_id} did not reach {state}: {d:#}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Wait until the design's latest version is no longer building;
/// `{design, version}`.
pub async fn wait_built(world: &World, design_id: &str, limit: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let d = design(world, design_id).await;
        let state = d["version"]["state"].as_str().unwrap_or_default();
        if matches!(state, "built" | "build_failed") && d["design"]["state"] != "modeling" {
            return d;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "design {design_id}'s version was not built: {d:#}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A minimal JPEG header (SOI, APP0, a baseline frame of `width` ×
/// `height`, an empty scan): what the server and the worker read of a
/// photo. `seed` makes each photo's bytes differ.
pub fn jpeg(width: u16, height: u16, seed: u8) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    let app0 = [
        b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, seed, 0,
    ];
    out.extend_from_slice(&[0xFF, 0xE0]);
    out.extend_from_slice(&((app0.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&app0);
    let mut sof = vec![8];
    sof.extend_from_slice(&height.to_be_bytes());
    sof.extend_from_slice(&width.to_be_bytes());
    sof.extend_from_slice(&[1, 1, 0x11, 0]);
    out.extend_from_slice(&[0xFF, 0xC0]);
    out.extend_from_slice(&((sof.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&sof);
    out.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 0x3F, 0]);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

/// The phone takes `count` photos for the design's capture card and sends
/// them (`POST /v1/designs/{id}/photos`, the person's route).
pub async fn take_photos(world: &World, design_id: &str, count: usize) {
    for i in 0..count {
        let (status, res) = world
            .phone
            .post_bytes(
                &format!("/v1/designs/{design_id}/photos"),
                "image/jpeg",
                jpeg(4000, 3000, i as u8),
            )
            .await;
        assert_eq!(status, 201, "photo {i}: {res}");
    }
}

/// A request on loopback with an agent's token (a route an agent tries).
pub async fn agent_route(
    world: &World,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let url = format!("http://{}{path}", world.server.loopback());
    request(&loopback_client(), method, &url, Some(token), body).await
}

/// The L-bracket of `design-document.md`, "Examples": 60 × 40 × 40 mm,
/// 5 mm thick, two M5 clearance holes in each leg, with `width` and
/// `thickness` as given.
pub fn l_bracket(width: f64, thickness: f64) -> Value {
    json!({
      "schema_version": 1,
      "units": "mm",
      "name": "L-bracket",
      "description": "A 90-degree bracket with two holes in each leg.",
      "parameters": {
        "width": { "value": width, "unit": "mm", "min": 20, "max": 400, "key": true, "description": "Along X." },
        "depth": { "value": 40, "unit": "mm", "min": 15, "max": 150, "key": true, "description": "The base leg, along Y." },
        "height": { "value": 40, "unit": "mm", "min": 15, "max": 150, "key": true, "description": "The wall leg, along Z." },
        "thickness": { "value": thickness, "unit": "mm", "min": 2, "max": 15, "key": true },
        "hole_d": { "value": 5.5, "unit": "mm", "min": 2, "max": 12, "key": true, "description": "M5 clearance." },
        "hole_inset": { "value": 12, "unit": "mm", "min": 5, "max": 50, "description": "From each end, along X." },
        "inner_fillet": { "value": 4, "unit": "mm", "min": 0.5, "max": 10 }
      },
      "features": [
        { "id": "base", "type": "box",
          "size": [{ "param": "width" }, { "param": "depth" }, { "param": "thickness" }], "at": [0, 0, 0] },
        { "id": "wall", "type": "box",
          "size": [{ "param": "width" }, { "param": "thickness" }, { "param": "height" }], "at": [0, 0, 0] },
        { "id": "inner_round", "type": "fillet", "radius": { "param": "inner_fillet" },
          "edges": { "kind": "line", "parallel_to": "X", "within": {
            "min": [-1, { "op": "sub", "args": [{ "param": "thickness" }, 0.01] }, { "op": "sub", "args": [{ "param": "thickness" }, 0.01] }],
            "max": [{ "op": "add", "args": [{ "param": "width" }, 1] },
                    { "op": "add", "args": [{ "param": "thickness" }, 0.01] },
                    { "op": "add", "args": [{ "param": "thickness" }, 0.01] }] } } },
        { "id": "base_holes", "type": "hole", "axis": "-Z", "diameter": { "param": "hole_d" }, "depth": "through",
          "positions": [
            [{ "param": "hole_inset" },
             { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "depth" }] }, 2] },
             { "param": "thickness" }],
            [{ "op": "sub", "args": [{ "param": "width" }, { "param": "hole_inset" }] },
             { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "depth" }] }, 2] },
             { "param": "thickness" }] ] },
        { "id": "wall_holes", "type": "hole", "axis": "+Y", "diameter": { "param": "hole_d" }, "depth": "through",
          "positions": [
            [{ "param": "hole_inset" }, 0,
             { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "height" }] }, 2] }],
            [{ "op": "sub", "args": [{ "param": "width" }, { "param": "hole_inset" }] }, 0,
             { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "height" }] }, 2] }] ] }
      ]
    })
}
