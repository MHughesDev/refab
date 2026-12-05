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
