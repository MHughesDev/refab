//! The worker host against a fake worker (`refab-fake-worker`, a test
//! binary) and, where the Python environment exists, the real one
//! (`worker-protocol.md`, "Tests", P1-04): start, `hello`, `run`, progress,
//! result, error, cancel (and a worker that ignores it), `start_timeout`,
//! `stalled`, `crashed`, the time, memory and disk limits, output checks,
//! reuse by input hash, the retry table, `interrupted` after a restart, the
//! lanes, `busy`, the environment built from nothing, the GPU fallback, the
//! compute routes, the network block, and the check of the workers'
//! firewall rules before a run (P1-22, against rules held in memory).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::{Harness, call};
use refab_api::workers::attempt::Timing;
use refab_api::workers::detect::{Detector, FixedAdapters};
use refab_api::workers::firewall::{FixedRules, MISSING_MESSAGE, NetworkFence, rule_list};
use refab_api::workers::tier::{Adapter, MajorMinor, VENDOR_NVIDIA};
use refab_api::workers::{
    HostConfig, InputFile, InputFiles, RunEvent, RunOutcome, RunRequest, RunState, SubmitError,
    WorkerCommand, WorkerHost,
};
use refab_protocol::worker::{CancelReason, ErrorCode, Limits, RunId, RunPath, Task, Tier};
use serde_json::{Value, json};

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_refab-fake-worker"))
}

fn quick_timing() -> Timing {
    Timing {
        hello: Duration::from_secs(5),
        stalled: Duration::from_secs(3),
        exit_grace: Duration::from_secs(1),
        memory_poll: Duration::from_millis(100),
        disk_poll: Duration::from_millis(200),
    }
}

fn config(h: &Harness, args: &[&str]) -> HostConfig {
    let mut cfg = HostConfig::for_install(
        &h.data.0,
        &h.data.0.join("install"),
        Arc::new(FixedAdapters(Ok(Vec::new()))),
    );
    cfg.command = WorkerCommand {
        program: fake(),
        args: args.iter().map(|s| (*s).to_owned()).collect(),
    };
    cfg.timing = quick_timing();
    cfg.retry_delays = [Duration::from_millis(100), Duration::from_millis(100)];
    // The fake worker is not an installed program, so no firewall rule can
    // name it; the fence's own tests are below ("the firewall rules").
    cfg.fence = NetworkFence::Unchecked;
    cfg
}

async fn start(h: &Harness, cfg: HostConfig) -> Arc<WorkerHost> {
    WorkerHost::start(
        h.app.db.clone(),
        h.app.files.clone(),
        h.app.clock.clone(),
        cfg,
    )
    .await
    .expect("the host starts")
}

async fn host(h: &Harness, args: &[&str]) -> Arc<WorkerHost> {
    start(h, config(h, args)).await
}

fn limits() -> Limits {
    Limits {
        time_s: 30,
        memory_mb: 512,
        output_mb: 64,
        disk_mb: 64,
    }
}

fn echo(params: Value) -> RunRequest {
    RunRequest {
        task: Task::NoopEcho,
        inputs: Default::default(),
        params: params.as_object().unwrap().clone(),
        design_id: None,
        limits: Some(limits()),
    }
}

fn echo_limited(params: Value, limits: Limits) -> RunRequest {
    RunRequest {
        limits: Some(limits),
        ..echo(params)
    }
}

async fn run(host: &Arc<WorkerHost>, request: RunRequest) -> RunOutcome {
    let id = host.submit(request).await.expect("queued");
    wait(host, &id).await
}

async fn wait(host: &Arc<WorkerHost>, id: &RunId) -> RunOutcome {
    tokio::time::timeout(Duration::from_secs(60), host.wait(id))
        .await
        .expect("the run ends in time")
        .expect("the run is known")
}

async fn wait_state(host: &Arc<WorkerHost>, id: &RunId, state: RunState) {
    let until = Instant::now() + Duration::from_secs(20);
    while host.state(id).await != Some(state) {
        assert!(Instant::now() < until, "run never reached {state:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Store a file in the files store, as an upload would.
async fn store_file(h: &Harness, bytes: &[u8]) -> String {
    let id = refab_api::ids::new_id("fil");
    h.app.files.write(&id, bytes).await.unwrap();
    let sha = refab_api::files::sha256_hex(bytes);
    sqlx::query(
        "INSERT INTO files (file_id, kind, name, content_type, size_bytes, sha256, created_by_kind, created_at)
         VALUES (?, 'mesh', 'part.stl', 'model/stl', ?, ?, 'person', unixepoch())",
    )
    .bind(&id)
    .bind(bytes.len() as i64)
    .bind(&sha)
    .execute(h.app.db.pool())
    .await
    .unwrap();
    id
}

fn assert_failed(outcome: &RunOutcome, code: ErrorCode, attempts: u32) {
    assert_eq!(outcome.state, RunState::Failed, "{outcome:?}");
    assert_eq!(outcome.code, Some(code), "{outcome:?}");
    assert_eq!(outcome.attempts, attempts, "{outcome:?}");
}

fn work_folders(h: &Harness) -> Vec<String> {
    std::fs::read_dir(h.data.0.join("work"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

// ------------------------------------------------------------ start, progress, result

#[tokio::test]
async fn fake_worker_start_progress_result() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let mut events = host.subscribe();
    let params = json!({"progress_steps": 3, "sleep_s": 0.3, "write_bytes": 1000});
    let outcome = run(&host, echo(params.clone())).await;

    assert_eq!(outcome.state, RunState::Succeeded, "{outcome:?}");
    assert_eq!(outcome.attempts, 1);
    assert_eq!(outcome.tier, Tier::Cpu);
    assert_eq!(outcome.worker_version.as_deref(), Some("0.1.0-fake"));
    assert_eq!(outcome.data.as_ref().unwrap(), params.as_object().unwrap());
    // The output is a file in the files store, with its hash.
    assert_eq!(outcome.outputs.len(), 1);
    let out = &outcome.outputs[0];
    assert_eq!((out.name.as_str(), out.bytes), ("echo", 1000));
    let bytes = h.app.files.read(&out.file_id).await.unwrap();
    assert_eq!(refab_api::files::sha256_hex(&bytes), out.sha256);

    // Events: starting, running, three progress messages, the end.
    let mut states = Vec::new();
    let mut progress = 0;
    let mut finished = false;
    while let Ok(event) = events.try_recv() {
        match event {
            RunEvent::State { state, .. } => states.push(state),
            RunEvent::Progress { progress: p, .. } => {
                progress += 1;
                assert_eq!(p.stage.as_str(), "echo");
            }
            RunEvent::Finished(o) => finished = o.run_id == outcome.run_id,
        }
    }
    assert!(
        states.starts_with(&[RunState::Starting, RunState::Running]),
        "{states:?}"
    );
    assert_eq!(progress, 3);
    assert!(finished);

    // The run folder is gone; the log stays; the run is recorded.
    assert!(work_folders(&h).is_empty(), "{:?}", work_folders(&h));
    let log = h
        .data
        .0
        .join("logs/workers")
        .join(format!("{}.1.log", outcome.run_id));
    assert!(
        std::fs::read_to_string(log)
            .unwrap()
            .contains("fake worker: run")
    );
    let activity = h.activity().await;
    assert!(activity.iter().any(|e| e["action"] == "worker.run_finished"
        && e["detail"]["outcome"] == "succeeded"
        && e["actor_kind"] == "system"));
    let (state, attempts): (String, i64) =
        sqlx::query_as("SELECT state, attempts FROM worker_runs WHERE run_id = ?")
            .bind(outcome.run_id.as_str())
            .fetch_one(h.app.db.pool())
            .await
            .unwrap();
    assert_eq!((state.as_str(), attempts), ("succeeded", 1));
}

#[tokio::test]
async fn fake_worker_environment_is_built_from_nothing() {
    let h = Harness::new().await;
    let host = host(&h, &["--dump-env"]).await;
    let outcome = run(&host, echo(json!({}))).await;
    assert_eq!(outcome.state, RunState::Succeeded);
    let log = h
        .data
        .0
        .join("logs/workers")
        .join(format!("{}.1.log", outcome.run_id));
    let log = std::fs::read_to_string(log).unwrap();
    let names: Vec<&str> = log
        .lines()
        .filter_map(|l| l.strip_prefix("env "))
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    let mut names = names;
    names.sort_unstable();
    let allowed = [
        "PATH",
        "PYTHONUTF8",
        "REFAB_WORKER_RUN",
        "SystemRoot",
        "TEMP",
        "TMP",
    ];
    assert!(names.iter().all(|n| allowed.contains(n)), "{names:?}");
    assert!(log.contains(&format!("env REFAB_WORKER_RUN={}", outcome.run_id)));
}

// ------------------------------------------------------------ errors and retries

#[tokio::test]
async fn fake_worker_error() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let outcome = run(&host, echo(json!({"fail": "design_invalid"}))).await;
    assert_failed(&outcome, ErrorCode::DesignInvalid, 1);
    assert_eq!(
        outcome.message.as_deref(),
        Some("The fake worker failed on purpose.")
    );
    // The worker's detail comes with the outcome, live and from the
    // database (worker-protocol spec, "A run's life").
    let detail = json!({"errors": [{"code": "geometry_failed", "path": "/features/0",
                                    "feature_id": "fake", "message": "On purpose."}]});
    assert_eq!(
        outcome.detail.clone().map(Value::Object),
        Some(detail.clone())
    );
    let stored = host.outcome(&outcome.run_id).await.unwrap();
    assert_eq!(stored.detail.map(Value::Object), Some(detail));
    assert_eq!(stored.data, None);
    // A failed attempt's folder is kept for diagnosis.
    assert_eq!(work_folders(&h), vec![format!("{}.1", outcome.run_id)]);
}

#[tokio::test]
async fn fake_worker_retryable_error_is_retried_twice() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let outcome = run(&host, echo(json!({"fail": "engine_failed"}))).await;
    assert_failed(&outcome, ErrorCode::EngineFailed, 3);
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM worker_attempts WHERE run_id = ? AND outcome = 'engine_failed'",
    )
    .bind(outcome.run_id.as_str())
    .fetch_one(h.app.db.pool())
    .await
    .unwrap();
    assert_eq!(n, 3);
}

#[tokio::test]
async fn fake_worker_crashed_then_retried() {
    let h = Harness::new().await;
    let host = host(&h, &["--crash-until", "2"]).await;
    let outcome = run(&host, echo(json!({}))).await;
    assert_eq!(outcome.state, RunState::Succeeded, "{outcome:?}");
    assert_eq!(outcome.attempts, 2);
    let (code,): (String,) =
        sqlx::query_as("SELECT outcome FROM worker_attempts WHERE run_id = ? AND attempt = 1")
            .bind(outcome.run_id.as_str())
            .fetch_one(h.app.db.pool())
            .await
            .unwrap();
    assert_eq!(code, "crashed");
}

#[tokio::test]
async fn fake_worker_start_timeout() {
    let h = Harness::new().await;
    let mut cfg = config(&h, &["--no-hello"]);
    cfg.timing.hello = Duration::from_millis(500);
    let host = start(&h, cfg).await;
    let outcome = run(&host, echo(json!({}))).await;
    assert_failed(&outcome, ErrorCode::StartTimeout, 3);
}

#[tokio::test]
async fn fake_worker_stalled() {
    let h = Harness::new().await;
    let mut cfg = config(&h, &["--silent"]);
    cfg.timing.stalled = Duration::from_millis(500);
    let host = start(&h, cfg).await;
    let outcome = run(&host, echo(json!({}))).await;
    assert_failed(&outcome, ErrorCode::Stalled, 3);
}

#[tokio::test]
async fn fake_worker_protocol_errors() {
    for args in [&["--garbage"][..], &["--bad-version"][..]] {
        let h = Harness::new().await;
        let host = host(&h, args).await;
        let outcome = run(&host, echo(json!({}))).await;
        assert_failed(&outcome, ErrorCode::ProtocolError, 1);
    }
}

#[tokio::test]
async fn fake_worker_unsupported_task() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let mesh = store_file(&h, b"solid part\nendsolid part\n").await;
    let mut inputs = std::collections::BTreeMap::new();
    inputs.insert(
        "mesh".to_owned(),
        InputFiles::File(InputFile {
            file_id: mesh,
            path: RunPath::parse("in/mesh.stl").unwrap(),
        }),
    );
    let request = RunRequest {
        task: Task::MeshMeasure,
        inputs,
        params: json!({"measurements": [{"kind": "volume"}]})
            .as_object()
            .unwrap()
            .clone(),
        design_id: Some("dsg_test".into()),
        limits: None,
    };
    let outcome = run(&host, request).await;
    assert_failed(&outcome, ErrorCode::UnsupportedTask, 1);
    // The input was copied into the run folder, read-only.
    let input = h
        .data
        .0
        .join("work")
        .join(format!("{}.1", outcome.run_id))
        .join("in/mesh.stl");
    assert!(std::fs::metadata(&input).unwrap().permissions().readonly());
}

#[tokio::test]
async fn fake_worker_bad_request_refused_before_queueing() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    // Params that are not the task's type, an input outside the files
    // store, and an input path outside in/.
    let bad = host.submit(echo(json!({"progress_steps": "many"}))).await;
    assert!(matches!(bad, Err(SubmitError::BadRequest(_))), "{bad:?}");
    let mut request = echo(json!({}));
    request.inputs.insert(
        "x".into(),
        InputFiles::File(InputFile {
            file_id: refab_api::ids::new_id("fil"),
            path: RunPath::parse("in/x.bin").unwrap(),
        }),
    );
    assert!(matches!(
        host.submit(request).await,
        Err(SubmitError::BadRequest(_))
    ));
    let file = store_file(&h, b"x").await;
    let mut request = echo(json!({}));
    request.inputs.insert(
        "x".into(),
        InputFiles::File(InputFile {
            file_id: file,
            path: RunPath::parse("out/x.bin").unwrap(),
        }),
    );
    assert!(matches!(
        host.submit(request).await,
        Err(SubmitError::BadRequest(_))
    ));
    // A scan without the engine pack.
    let scan = RunRequest {
        task: Task::PhotogrammetryReconstruct,
        inputs: Default::default(),
        params: json!({"max_image_px": 3000, "scale_card": "v1", "scale_bar_mm": 100.0})
            .as_object()
            .unwrap()
            .clone(),
        design_id: None,
        limits: None,
    };
    assert_eq!(host.submit(scan).await, Err(SubmitError::EngineMissing));
}

// ------------------------------------------------------------ cancel

#[tokio::test]
async fn fake_worker_cancel() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let id = host
        .submit(echo(json!({"sleep_s": 30, "progress_steps": 30})))
        .await
        .unwrap();
    wait_state(&host, &id, RunState::Running).await;
    let started = Instant::now();
    assert!(host.cancel(&id, CancelReason::Person));
    let outcome = wait(&host, &id).await;
    assert_eq!(outcome.state, RunState::Cancelled, "{outcome:?}");
    assert_eq!(outcome.code, Some(ErrorCode::Cancelled));
    assert_eq!(outcome.attempts, 1, "a cancelled run is never retried");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn fake_worker_cancel_ignored_is_ended() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let id = host
        .submit(echo(json!({"sleep_s": 30, "ignore_cancel": true})))
        .await
        .unwrap();
    wait_state(&host, &id, RunState::Running).await;
    let started = Instant::now();
    host.cancel(&id, CancelReason::Person);
    let outcome = wait(&host, &id).await;
    assert_eq!(outcome.state, RunState::Cancelled);
    // The grace (1 s here), then the host ends it.
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_secs(5),
        "{took:?}"
    );
}

#[tokio::test]
async fn fake_worker_cancel_design_cancels_queued_and_running() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let mut ids = Vec::new();
    for i in 0..4 {
        let mut r = echo(json!({"sleep_s": 30, "progress_steps": 30 + i}));
        r.design_id = Some("dsg_abandoned".into());
        ids.push(host.submit(r).await.unwrap());
    }
    wait_state(&host, &ids[0], RunState::Running).await;
    assert_eq!(host.cancel_design("dsg_abandoned", CancelReason::Person), 4);
    for id in &ids {
        assert_eq!(wait(&host, id).await.state, RunState::Cancelled);
    }
}

// ------------------------------------------------------------ limits

#[tokio::test]
async fn fake_worker_time_limit() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let request = echo_limited(
        json!({"sleep_s": 30, "progress_steps": 60}),
        Limits {
            time_s: 1,
            ..limits()
        },
    );
    let started = Instant::now();
    let outcome = run(&host, request).await;
    assert_failed(&outcome, ErrorCode::TimedOut, 1);
    assert!(started.elapsed() < Duration::from_secs(10));
}

// Linux: the host's check of the group's memory. Windows: the job object's
// memory limit (P1-22; CI's Windows job runs it).
#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn fake_worker_memory_limit() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let request = echo_limited(
        json!({"allocate_mb": 128, "sleep_s": 30}),
        Limits {
            memory_mb: 64,
            ..limits()
        },
    );
    let outcome = run(&host, request).await;
    assert_failed(&outcome, ErrorCode::MemoryExceeded, 1);
    assert_eq!(
        outcome.message.as_deref(),
        Some("The run used more memory than its limit.")
    );
}

#[tokio::test]
async fn fake_worker_disk_limit() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let request = echo_limited(
        json!({"write_bytes": 3 * 1024 * 1024, "sleep_s": 5}),
        Limits {
            disk_mb: 1,
            ..limits()
        },
    );
    let outcome = run(&host, request).await;
    assert_failed(&outcome, ErrorCode::DiskExceeded, 1);
}

// ------------------------------------------------------------ outputs

#[tokio::test]
async fn fake_worker_output_with_wrong_hash_is_refused() {
    let h = Harness::new().await;
    let host = host(&h, &["--bad-hash"]).await;
    let outcome = run(&host, echo(json!({"write_bytes": 100}))).await;
    assert_failed(&outcome, ErrorCode::ProtocolError, 1);
    assert!(outcome.outputs.is_empty());
    let (n,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM files WHERE created_by_kind = 'system'")
            .fetch_one(h.app.db.pool())
            .await
            .unwrap();
    assert_eq!(n, 0, "nothing is stored");
}

#[cfg(unix)]
#[tokio::test]
async fn fake_worker_output_link_is_refused() {
    let h = Harness::new().await;
    let host = host(&h, &["--link-output"]).await;
    let outcome = run(&host, echo(json!({"write_bytes": 100}))).await;
    assert_failed(&outcome, ErrorCode::ProtocolError, 1);
}

// ------------------------------------------------------------ reuse, lanes, busy

#[tokio::test]
async fn fake_worker_reuse_by_input_hash() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    // Two asks at once join one run.
    let a = host
        .submit(echo(json!({"sleep_s": 0.5, "write_bytes": 10})))
        .await
        .unwrap();
    let b = host
        .submit(echo(json!({"sleep_s": 0.5, "write_bytes": 10})))
        .await
        .unwrap();
    assert_eq!(a, b);
    let first = wait(&host, &a).await;
    assert_eq!(first.state, RunState::Succeeded);
    // After it succeeded, the same ask reuses it: its hash was computed
    // again with the version its worker reported, as every later ask's is.
    let c = host
        .submit(echo(json!({"sleep_s": 0.5, "write_bytes": 10})))
        .await
        .unwrap();
    assert_eq!(c, a, "a succeeded run is reused");
    // Other params: another run.
    let f = host
        .submit(echo(json!({"sleep_s": 0.5, "write_bytes": 11})))
        .await
        .unwrap();
    assert_ne!(f, a);
    assert_eq!(wait(&host, &f).await.state, RunState::Succeeded);
    // Once its output is gone from the files store, it is run again.
    let out = &first.outputs[0].file_id;
    h.app.files.remove(out).await;
    let g = host
        .submit(echo(json!({"sleep_s": 0.5, "write_bytes": 10})))
        .await
        .unwrap();
    assert_ne!(g, a);
}

#[tokio::test]
async fn fake_worker_lanes_and_busy() {
    let h = Harness::new().await;
    let host = host(&h, &[]).await;
    let mut ids = Vec::new();
    for i in 0..2 {
        ids.push(
            host.submit(echo(json!({"sleep_s": 30, "progress_steps": i + 1})))
                .await
                .unwrap(),
        );
    }
    wait_state(&host, &ids[0], RunState::Running).await;
    wait_state(&host, &ids[1], RunState::Running).await;
    let mut busy = 0;
    for i in 2..25 {
        match host
            .submit(echo(json!({"sleep_s": 30, "progress_steps": i + 1})))
            .await
        {
            Ok(id) => ids.push(id),
            Err(SubmitError::Busy) => busy += 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    // The light lane runs two; twenty wait; the rest are refused.
    assert_eq!(ids.len(), 22);
    assert_eq!(busy, 3);
    let status = host.compute_status();
    assert_eq!((status.workers.running, status.workers.queued), (2, 20));
    assert_eq!(host.state(&ids[2]).await, Some(RunState::Queued));
    for id in &ids {
        host.cancel(id, CancelReason::Person);
    }
    for id in &ids {
        assert_eq!(wait(&host, id).await.state, RunState::Cancelled);
    }
}

// ------------------------------------------------------------ restart

#[tokio::test]
async fn fake_worker_interrupted_after_restart() {
    let h = Harness::new().await;
    let first = host(&h, &[]).await;
    let id = first
        .submit(echo(json!({"sleep_s": 1.5, "progress_steps": 3})))
        .await
        .unwrap();
    wait_state(&first, &id, RunState::Running).await;
    first.shutdown().await;
    let (state,): (String,) = sqlx::query_as("SELECT state FROM worker_runs WHERE run_id = ?")
        .bind(id.as_str())
        .fetch_one(h.app.db.pool())
        .await
        .unwrap();
    assert_eq!(state, "running", "a stop keeps the run for the next start");

    // The next start: interrupted, then tried once more.
    let second = host(&h, &[]).await;
    let outcome = wait(&second, &id).await;
    assert_eq!(outcome.state, RunState::Succeeded, "{outcome:?}");
    assert_eq!(outcome.attempts, 2);
    let (code,): (String,) =
        sqlx::query_as("SELECT outcome FROM worker_attempts WHERE run_id = ? AND attempt = 1")
            .bind(id.as_str())
            .fetch_one(h.app.db.pool())
            .await
            .unwrap();
    assert_eq!(code, "interrupted");
}

// ------------------------------------------------------------ tiers and the GPU fallback

fn rtx() -> Adapter {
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

fn add_engine_pack(install: &Path) {
    let root = install.join("engines/alicevision");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let manifest = json!({"name": "alicevision", "version": "3.3.0", "build": "refab", "build_id": "test",
        "programs_dir": "bin", "pipelines": {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}},
        "cuda": {"min_compute_capability": "5.0", "min_driver_cuda": "12.0"}, "licences_dir": "licences"});
    std::fs::write(root.join("engine.json"), manifest.to_string()).unwrap();
}

#[tokio::test]
async fn fake_worker_gpu_failure_falls_back_to_cpu_once() {
    let h = Harness::new().await;
    add_engine_pack(&h.data.0.join("install"));
    let mut cfg = config(
        &h,
        &["--gpu-fails", "--tasks", "photogrammetry.reconstruct"],
    );
    cfg.detector = Arc::new(FixedAdapters(Ok(vec![rtx()])));
    // A scan's own limits ask for 30 GiB of free disk.
    cfg.limits = Some(limits());
    let host = start(&h, cfg).await;
    let photo = store_file(&h, b"\xff\xd8 a photo").await;
    let mut inputs = std::collections::BTreeMap::new();
    inputs.insert(
        "photos".to_owned(),
        InputFiles::Files(vec![InputFile {
            file_id: photo,
            path: RunPath::parse("in/photos/0001.jpg").unwrap(),
        }]),
    );
    let request = RunRequest {
        task: Task::PhotogrammetryReconstruct,
        inputs,
        params: json!({"max_image_px": 3000, "scale_card": "v1", "scale_bar_mm": 100.0})
            .as_object()
            .unwrap()
            .clone(),
        design_id: Some("dsg_scan".into()),
        limits: None,
    };
    let status = host.compute_status();
    let outcome = run(&host, request).await;
    assert_eq!(outcome.tier, Tier::Cuda, "{status:?}");
    assert_failed(&outcome, ErrorCode::GpuFailed, 1);
    let fallback = outcome.fallback_run_id.clone().expect("one CPU run");
    let second = wait(&host, &fallback).await;
    assert_eq!(second.tier, Tier::Cpu);
    assert_failed(&second, ErrorCode::InputInvalid, 1);
    assert!(second.fallback_run_id.is_none(), "only once");
    // The CPU run got the draft pipeline.
    let (request,): (String,) = sqlx::query_as("SELECT request FROM worker_runs WHERE run_id = ?")
        .bind(fallback.as_str())
        .fetch_one(h.app.db.pool())
        .await
        .unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["params"]["pipeline"], "draft");
}

#[tokio::test]
async fn cpu_retry_drops_the_full_image_size() {
    let h = Harness::new().await;
    add_engine_pack(&h.data.0.join("install"));
    let mut cfg = config(
        &h,
        &["--gpu-fails", "--tasks", "photogrammetry.reconstruct"],
    );
    cfg.detector = Arc::new(FixedAdapters(Ok(vec![rtx()])));
    cfg.limits = Some(limits());
    let host = start(&h, cfg).await;
    let photo = store_file(&h, b"\xff\xd8 another photo").await;
    let request = RunRequest {
        task: Task::PhotogrammetryReconstruct,
        inputs: std::collections::BTreeMap::from([(
            "photos".to_owned(),
            InputFiles::Files(vec![InputFile {
                file_id: photo,
                path: RunPath::parse("in/photos/0001.jpg").unwrap(),
            }]),
        )]),
        // What the design service asks for a full scan.
        params: json!({"max_image_px": 3200, "scale_card": "v1", "scale_bar_mm": 100.0})
            .as_object()
            .unwrap()
            .clone(),
        design_id: Some("dsg_scan_px".into()),
        limits: None,
    };
    let first = run(&host, request).await;
    assert_failed(&first, ErrorCode::GpuFailed, 1);
    let fallback = first.fallback_run_id.clone().expect("one CPU run");
    wait(&host, &fallback).await;
    let params = |id: &RunId| {
        let id = id.clone();
        let pool = h.app.db.pool().clone();
        async move {
            let (request,): (String,) =
                sqlx::query_as("SELECT request FROM worker_runs WHERE run_id = ?")
                    .bind(id.as_str())
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            serde_json::from_str::<Value>(&request).unwrap()["params"].clone()
        }
    };
    let gpu = params(&first.run_id).await;
    assert_eq!(gpu["pipeline"], "full");
    assert_eq!(gpu["max_image_px"], 3200);
    let cpu = params(&fallback).await;
    assert_eq!(cpu["pipeline"], "draft");
    assert_eq!(
        cpu["max_image_px"], 2000,
        "the full pipeline's size is dropped"
    );
    assert_eq!(cpu["scale_bar_mm"], 100.0);
}

struct SlowDetector;

impl Detector for SlowDetector {
    fn adapters(&self) -> Result<Vec<Adapter>, String> {
        std::thread::sleep(Duration::from_secs(8));
        Ok(vec![rtx()])
    }
}

#[tokio::test]
async fn detection_failure_or_timeout_gives_cpu_and_never_stops_the_start() {
    let h = Harness::new().await;
    let mut cfg = config(&h, &[]);
    cfg.detector = Arc::new(FixedAdapters(Err("DXGI is not available".into())));
    let host = start(&h, cfg).await;
    host.detection_done().await;
    let s = host.compute_status();
    assert_eq!(s.detected_tier, Tier::Cpu);
    assert_eq!(s.detection_error.as_deref(), Some("DXGI is not available"));

    let mut cfg = config(&h, &[]);
    cfg.detector = Arc::new(SlowDetector);
    let started = Instant::now();
    let host = start(&h, cfg).await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the start does not wait"
    );
    assert!(host.compute_status().detecting);
    host.detection_done().await;
    let s = host.compute_status();
    assert_eq!(s.detected_tier, Tier::Cpu);
    assert!(s.detection_error.unwrap().contains("5 s"));
    assert!(started.elapsed() < Duration::from_secs(7));
}

// ------------------------------------------------------------ the compute routes

#[tokio::test]
async fn compute_routes_read_for_view_and_pin_for_people_only() {
    let h = Harness::new().await;
    let mut cfg = config(&h, &[]);
    cfg.detector = Arc::new(FixedAdapters(Ok(vec![rtx()])));
    let host = start(&h, cfg).await;
    host.detection_done().await;
    let _ = h.app.workers.set(host.clone());
    let router =
        refab_api::http::router(h.app.clone()).layer(axum::extract::connect_info::MockConnectInfo(
            common::LOOPBACK_PEER
                .parse::<std::net::SocketAddr>()
                .unwrap(),
        ));

    let (status, body) = call(&router, Method::GET, "/v1/compute", Some(&h.tray), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["compute"]["detected_tier"], "cuda");
    assert_eq!(body["compute"]["scan_quality"], "unavailable");
    let (status, _) = call(
        &router,
        Method::GET,
        "/v1/compute",
        Some(&h.assistant),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "agents read the tier");
    let (status, _) = call(&router, Method::GET, "/v1/compute", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The pin and detection: a person's own.
    let (status, body) = call(
        &router,
        Method::PUT,
        "/v1/compute/pin",
        Some(&h.assistant),
        Some(json!({"tier": "cpu"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "human_only");
    let (status, _) = call(
        &router,
        Method::POST,
        "/v1/compute/detect",
        Some(&h.assistant),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = call(
        &router,
        Method::PUT,
        "/v1/compute/pin",
        Some(&h.phone),
        Some(json!({"tier": "cpu"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["compute"]["pinned_tier"], "cpu");
    assert_eq!(body["compute"]["effective_tier"], "cpu");
    let (status, _) = call(
        &router,
        Method::PUT,
        "/v1/compute/pin",
        Some(&h.tray),
        Some(json!({"tier": "cuda"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the pin is a ceiling below cuda"
    );
    let (status, body) = call(
        &router,
        Method::PUT,
        "/v1/compute/pin",
        Some(&h.tray),
        Some(json!({"tier": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["compute"]["effective_tier"], "cuda");
    let (status, body) = call(
        &router,
        Method::POST,
        "/v1/compute/detect",
        Some(&h.tray),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");

    let activity = h.activity().await;
    let pins: Vec<&Value> = activity
        .iter()
        .filter(|e| e["action"] == "compute.pin_changed")
        .collect();
    assert_eq!(pins.len(), 2);
    assert_eq!(pins[1]["detail"], json!({"old": null, "new": "cpu"}));
    assert_eq!(pins[1]["actor_id"], "phone:pho_test");
    assert!(activity.iter().any(|e| e["action"] == "human_only.refused"));

    // The pin is kept across a restart.
    let (status, _) = call(
        &router,
        Method::PUT,
        "/v1/compute/pin",
        Some(&h.tray),
        Some(json!({"tier": "other_gpu"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let again = start(&h, config(&h, &[])).await;
    assert_eq!(again.compute_status().pinned_tier, Some(Tier::OtherGpu));
}

// ------------------------------------------------------------ the firewall rules

/// A host whose worker is the fake worker copied to where the install's
/// Python is, with `rules` as the PC's firewall.
async fn fenced_host(h: &Harness, rules: FixedRules) -> Arc<WorkerHost> {
    let install = h.data.0.join("install");
    let python = install.join("workers/python/python.exe");
    std::fs::create_dir_all(python.parent().unwrap()).unwrap();
    std::fs::copy(fake(), &python).unwrap();
    let mut cfg = config(h, &["--tasks", "noop.echo,photogrammetry.reconstruct"]);
    cfg.command.program = python;
    cfg.fence = NetworkFence::Firewall {
        install_dir: install,
        rules: Arc::new(rules),
    };
    cfg.limits = Some(limits());
    start(h, cfg).await
}

fn scan_request() -> RunRequest {
    RunRequest {
        task: Task::PhotogrammetryReconstruct,
        inputs: Default::default(),
        params: json!({"max_image_px": 3000, "scale_card": "v1", "scale_bar_mm": 100.0})
            .as_object()
            .unwrap()
            .clone(),
        design_id: Some("dsg_scan".into()),
        limits: None,
    }
}

async fn run_count(h: &Harness) -> i64 {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM worker_runs")
        .fetch_one(h.app.db.pool())
        .await
        .unwrap();
    n
}

#[tokio::test]
async fn fence_runs_with_every_rule_in_place() {
    let h = Harness::new().await;
    let install = h.data.0.join("install");
    add_engine_pack(&install);
    let bin = install.join("engines/alicevision/bin");
    std::fs::write(bin.join("aliceVision_cameraInit.exe"), b"").unwrap();
    let host = fenced_host(&h, FixedRules::all(&rule_list(&install))).await;
    let outcome = run(&host, echo(json!({"progress_steps": 1}))).await;
    assert_eq!(outcome.state, RunState::Succeeded, "{outcome:?}");
    // A scan passes the check too (whatever the fake worker then makes of
    // it).
    let id = host.submit(scan_request()).await.expect("queued");
    let outcome = wait(&host, &id).await;
    assert_ne!(outcome.code, Some(ErrorCode::Internal), "{outcome:?}");
}

#[tokio::test]
async fn fence_refuses_every_run_without_the_workers_rule() {
    let h = Harness::new().await;
    let install = h.data.0.join("install");
    let mut rules = FixedRules::all(&rule_list(&install));
    rules
        .0
        .retain(|(name, _)| !name.ends_with(r"workers\python\python.exe"));
    let host = fenced_host(&h, rules).await;
    match host.submit(echo(json!({}))).await {
        Err(SubmitError::Unavailable(m)) => assert_eq!(m, MISSING_MESSAGE),
        other => panic!("expected the rules' refusal, got {other:?}"),
    }
    // Nothing queued or recorded.
    assert_eq!(run_count(&h).await, 0);
    assert!(work_folders(&h).is_empty());

    // A rule that allows instead of blocking is no rule.
    let mut rules = FixedRules::all(&rule_list(&install));
    rules.0[0].1.block = false;
    let host = fenced_host(&h, rules).await;
    assert!(matches!(
        host.submit(echo(json!({}))).await,
        Err(SubmitError::Unavailable(_))
    ));
}

#[tokio::test]
async fn fence_refuses_a_scan_when_an_engine_program_has_no_rule() {
    let h = Harness::new().await;
    let install = h.data.0.join("install");
    add_engine_pack(&install);
    let bin = install.join("engines/alicevision/bin");
    std::fs::write(bin.join("aliceVision_cameraInit.exe"), b"").unwrap();
    // A program the list does not hold: never covered.
    std::fs::write(bin.join("aliceVision_somethingNew.exe"), b"").unwrap();
    let host = fenced_host(&h, FixedRules::all(&rule_list(&install))).await;
    match host.submit(scan_request()).await {
        Err(SubmitError::Unavailable(m)) => assert_eq!(m, MISSING_MESSAGE),
        other => panic!("expected the rules' refusal, got {other:?}"),
    }
    assert_eq!(run_count(&h).await, 0);
    // Other runs still go: their worker's rule is in place.
    let outcome = run(&host, echo(json!({}))).await;
    assert_eq!(outcome.state, RunState::Succeeded, "{outcome:?}");
}

// ------------------------------------------------------------ the real worker

/// The repository's Python environment (`uv sync`), if it exists.
fn real_python() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = if cfg!(windows) {
        root.join(".venv/Scripts/python.exe")
    } else {
        root.join(".venv/bin/python")
    };
    python.is_file().then_some(python)
}

#[tokio::test]
async fn real_worker_runs_noop_echo_and_cannot_reach_the_network() {
    let Some(python) = real_python() else {
        eprintln!("skipped: no .venv (run `uv sync`)");
        return;
    };
    let h = Harness::new().await;
    let mut cfg = config(&h, &[]);
    cfg.command = WorkerCommand {
        program: python,
        args: ["-I", "-B", "-X", "utf8", "-m", "refab_workers"]
            .map(String::from)
            .to_vec(),
    };
    cfg.timing.hello = Duration::from_secs(20);
    let host = start(&h, cfg).await;

    let outcome = run(
        &host,
        echo(json!({"progress_steps": 2, "sleep_s": 0.2, "write_bytes": 64})),
    )
    .await;
    assert_eq!(outcome.state, RunState::Succeeded, "{outcome:?}");
    assert_eq!(outcome.outputs.len(), 1);

    // A listener on this PC, and a public address: both refused.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let local = listener.local_addr().unwrap().to_string();
    for target in [local.as_str(), "1.1.1.1:443"] {
        let outcome = run(&host, echo(json!({"connect": target}))).await;
        assert_failed(&outcome, ErrorCode::Internal, 1);
        assert_eq!(
            outcome.message.as_deref(),
            Some("The network is blocked for workers.")
        );
    }
}

/// The job object's memory limit with the real worker (P1-22): Python's
/// allocation fails inside the job, and the run is `memory_exceeded`. CI's
/// Windows job makes the Python environment so this runs.
#[cfg(windows)]
#[tokio::test]
async fn real_worker_memory_limit_on_windows() {
    let Some(python) = real_python() else {
        eprintln!("skipped: no .venv (run `uv sync`)");
        return;
    };
    let h = Harness::new().await;
    let mut cfg = config(&h, &[]);
    cfg.command = WorkerCommand {
        program: python,
        args: ["-I", "-B", "-X", "utf8", "-m", "refab_workers"]
            .map(String::from)
            .to_vec(),
    };
    cfg.timing.hello = Duration::from_secs(20);
    let host = start(&h, cfg).await;
    // Enough for the worker to start, not for what it is asked to hold.
    let request = echo_limited(
        json!({"allocate_mb": 1024, "sleep_s": 30}),
        Limits {
            memory_mb: 256,
            ..limits()
        },
    );
    let outcome = run(&host, request).await;
    assert_failed(&outcome, ErrorCode::MemoryExceeded, 1);
    assert!(
        outcome.worker_version.is_some(),
        "the worker started: {outcome:?}"
    );
}
