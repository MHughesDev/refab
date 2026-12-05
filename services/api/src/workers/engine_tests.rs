//! The engine pack's hold and reload for the tray (P1-26;
//! `worker-protocol.md`, "Adding, updating and removing it"): the tray's
//! own routes, refused while a scan is in the host's table, and no new scan
//! while held. A scan is "running" here as a worker program that never says
//! `hello` (`/bin/sleep`), so the run stays `starting` until it is
//! cancelled.

#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use refab_protocol::worker::{CancelReason, Task};
use serde_json::json;

use super::attempt::Timing;
use super::detect::FixedAdapters;
use super::firewall::NetworkFence;
use super::{HostConfig, RunRequest, SubmitError, WorkerCommand, WorkerHost};
use crate::listen::testing::{World, call};

fn add_engine_pack(install: &Path, version: &str) {
    let root = install.join("engines/alicevision");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let manifest = json!({"name": "alicevision", "version": version, "build": "refab",
        "build_id": "test", "programs_dir": "bin",
        "pipelines": {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}},
        "cuda": {"min_compute_capability": "5.0", "min_driver_cuda": "12.0"},
        "licences_dir": "licenses"});
    std::fs::write(root.join("engine.json"), manifest.to_string()).unwrap();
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

async fn host_for(w: &World) -> Arc<WorkerHost> {
    let install = w.dir.0.join("install");
    add_engine_pack(&install, "3.3.7");
    let mut cfg =
        HostConfig::for_install(&w.dir.0, &install, Arc::new(FixedAdapters(Ok(Vec::new()))));
    cfg.command = WorkerCommand {
        program: "/bin/sleep".into(),
        args: vec!["60".into()],
    };
    cfg.timing = Timing {
        hello: Duration::from_secs(60),
        stalled: Duration::from_secs(60),
        exit_grace: Duration::from_millis(200),
        memory_poll: Duration::from_millis(100),
        disk_poll: Duration::from_millis(200),
    };
    cfg.fence = NetworkFence::Unchecked;
    let host = WorkerHost::start(
        w.app.db.clone(),
        w.app.files.clone(),
        w.app.clock.clone(),
        cfg,
    )
    .await
    .expect("the host starts");
    host.detection_done().await;
    let _ = w.app.workers.set(host.clone());
    host
}

#[tokio::test]
async fn engine_pack_never_changes_while_a_scan_runs() {
    let w = World::new().await;
    let host = host_for(&w).await;
    let hold = "/v1/compute/engine/hold";
    let reload = "/v1/compute/engine/reload";

    // A scan in the table: no hold, no reload.
    let run = host
        .submit(scan_request())
        .await
        .expect("the scan is queued");
    for path in [hold, reload] {
        let (status, body) = call(&w.loopback, Method::POST, path, Some(w.tray()), None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {body}");
        assert_eq!(body["error"]["code"], "scan_running");
    }

    // Once it ended, the tray holds the engine; a new scan waits (`busy`).
    assert!(host.cancel(&run, CancelReason::Person));
    host.wait(&run).await.expect("the run ends");
    let (status, body) = call(&w.loopback, Method::POST, hold, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["compute"]["engine_pack"]["version"], "3.3.7");
    assert_eq!(
        host.submit(scan_request()).await.unwrap_err(),
        SubmitError::Busy
    );

    // The tray swaps the folder, then the server reads it again: the hold
    // ends and scans go again, with the new pack.
    add_engine_pack(&w.dir.0.join("install"), "3.3.8");
    let (status, body) = call(&w.loopback, Method::POST, reload, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["compute"]["engine_pack"]["version"], "3.3.8");
    let again = host.submit(scan_request()).await.expect("scans go again");
    assert!(host.cancel(&again, CancelReason::Person));
    host.wait(&again).await.expect("the run ends");

    // A removed pack: the reload says so.
    let (status, _) = call(&w.loopback, Method::POST, hold, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK);
    std::fs::remove_dir_all(w.dir.0.join("install/engines/alicevision")).unwrap();
    let (status, body) = call(&w.loopback, Method::POST, reload, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["compute"]["engine_pack"]["installed"], false);
    assert_eq!(
        host.submit(scan_request()).await.unwrap_err(),
        SubmitError::EngineMissing
    );
}

#[tokio::test]
async fn engine_hold_and_reload_are_the_trays_own() {
    let w = World::new().await;
    let host = host_for(&w).await;
    let (_, phone) = w.pair_phone("Pixel 8").await;
    let (_, agent) = w
        .grant(json!(["view", "prepare", "print", "control"]))
        .await;
    for path in ["/v1/compute/engine/hold", "/v1/compute/engine/reload"] {
        let (status, body) = call(&w.lan, Method::POST, path, Some(&phone), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "phone, {path}: {body}");
        assert_eq!(body["error"]["code"], "tray_only");
        let (status, body) = call(&w.loopback, Method::POST, path, Some(&agent), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "agent, {path}: {body}");
        assert_eq!(body["error"]["code"], "human_only");
        let (status, _) = call(&w.loopback, Method::POST, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
    }
    // Nothing was held: a scan is queued at once.
    let run = host.submit(scan_request()).await.expect("not held");
    assert!(host.cancel(&run, CancelReason::Person));
    host.wait(&run).await.expect("the run ends");
}

/// A host without an engine pack.
async fn host_without_engine(w: &World) -> Arc<WorkerHost> {
    let install = w.dir.0.join("install");
    std::fs::create_dir_all(&install).unwrap();
    let mut cfg =
        HostConfig::for_install(&w.dir.0, &install, Arc::new(FixedAdapters(Ok(Vec::new()))));
    cfg.fence = NetworkFence::Unchecked;
    let host = WorkerHost::start(
        w.app.db.clone(),
        w.app.files.clone(),
        w.app.clock.clone(),
        cfg,
    )
    .await
    .expect("the host starts");
    host.detection_done().await;
    let _ = w.app.workers.set(host.clone());
    host
}

/// W-11: the engine is wanted on a need only (never by reading the
/// status), the tray's progress is shown to whoever asked (the phone's
/// compute status and the refusal's words), and the end clears it.
#[tokio::test]
async fn engine_progress_reported_to_whoever_asked() {
    let w = World::new().await;
    let host = host_without_engine(&w).await;
    let (_, phone) = w.pair_phone("Pixel 8").await;
    let (s, body) = call(&w.lan, Method::GET, "/v1/compute", Some(&phone), None).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["engine"], json!({"wanted": false, "adding": null}));

    // A need: wanted, and the tray sees it.
    assert_eq!(host.want_engine(), None);
    let (_, body) = call(
        &w.loopback,
        Method::GET,
        "/v1/compute",
        Some(w.tray()),
        None,
    )
    .await;
    assert_eq!(body["engine"]["wanted"], true);
    assert_eq!(body["compute"]["engine_pack"]["installed"], false);

    // The tray's progress reaches the phone and the refusal's words.
    let (s, body) = call(
        &w.loopback,
        Method::PUT,
        "/v1/compute/engine/progress",
        Some(w.tray()),
        Some(json!({"step": "downloading", "done": 312_000_000u64, "total": 1_400_000_000u64})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let (_, body) = call(&w.lan, Method::GET, "/v1/compute", Some(&phone), None).await;
    assert_eq!(
        body["engine"]["adding"],
        json!({"step": "downloading", "done": 312_000_000u64, "total": 1_400_000_000u64})
    );
    let adding = host.want_engine();
    assert!(
        super::engine_need::missing_words(adding.as_ref())
            .ends_with("downloading: 312 MB of 1.4 GB."),
    );

    // The end clears it: a failed download waits for the next need.
    let (s, _) = call(
        &w.loopback,
        Method::PUT,
        "/v1/compute/engine/progress",
        Some(w.tray()),
        Some(json!({"step": "failed", "message": "the download was cut off"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        host.engine_need(),
        super::engine_need::EngineNeed::default()
    );
    let (s, _) = call(
        &w.loopback,
        Method::PUT,
        "/v1/compute/engine/progress",
        Some(w.tray()),
        Some(json!({"step": "unpacking"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

/// W-11: only the tray reports the download.
#[tokio::test]
async fn engine_progress_route_is_tray_only() {
    let w = World::new().await;
    let host = host_without_engine(&w).await;
    host.want_engine();
    let (_, phone) = w.pair_phone("Pixel 8").await;
    let (_, agent) = w
        .grant(json!(["view", "prepare", "print", "control"]))
        .await;
    let body = Some(json!({"step": "done"}));
    let path = "/v1/compute/engine/progress";
    let (status, res) = call(&w.lan, Method::PUT, path, Some(&phone), body.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "tray_only");
    let (status, res) = call(&w.loopback, Method::PUT, path, Some(&agent), body.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "human_only");
    let (status, _) = call(&w.loopback, Method::PUT, path, None, body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(host.engine_need().wanted, "still wanted");
}
