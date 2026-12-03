//! G-01: the slicer routes (jobs-api spec, "Slicer"), through the real
//! router, credentials, activity log and data folder, with an in-process
//! [`Runner`] that answers `--help` by the program's file name. The real
//! process (`--help` of a real program, its time limit) is the
//! [`super::ProcessRunner`]'s, tested in `services/api/tests/slicing.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::run::{RunOutcome, RunSpec, Runner};
use super::{CHOICE_FILE, SlicerConfig, register};
use crate::listen::testing::{World, call};

/// Answers `--help` like OrcaSlicer or PrusaSlicer by the file name, and
/// like some other program for anything else. Never slices.
struct ByName;

#[async_trait]
impl Runner for ByName {
    async fn identify(&self, program: &Path, _scratch: &Path, _t: Duration) -> Option<String> {
        let name = program.file_name()?.to_string_lossy().to_ascii_lowercase();
        Some(if name.contains("orca") {
            "OrcaSlicer-02.01.01:\nUsage: orca-slicer [ OPTIONS ]".into()
        } else if name.contains("prusa") {
            "PrusaSlicer-2.8.1+win64 based on Slic3r (with GUI support)".into()
        } else if name.contains("silent") {
            return None;
        } else {
            "Notepad: a text editor".into()
        })
    }

    async fn run(&self, _spec: &RunSpec, _cancel: watch::Receiver<bool>) -> RunOutcome {
        RunOutcome::Crashed("not a slicing test".into())
    }
}

/// A program file in the test's folder.
fn program(w: &World, name: &str) -> PathBuf {
    let dir = w.dir.0.join("programs");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, b"#!/bin/sh\n").unwrap();
    p
}

/// This install's slicing with [`ByName`]: no search of the PC's own
/// places, and the override as given.
fn use_by_name(w: &World, path: Option<PathBuf>) {
    register(
        &w.app.install.install_id.to_string(),
        SlicerConfig {
            path,
            search: false,
            timeout: Duration::from_secs(5),
            retry_delays: vec![],
            runner: Arc::new(ByName),
            work_dir: Some(w.dir.0.join("slicing")),
        },
    );
}

fn choice_file(w: &World) -> PathBuf {
    w.app.files.dir().parent().unwrap().join(CHOICE_FILE)
}

async fn slicer(w: &World, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    call(&w.loopback, method, path, Some(w.tray()), body).await
}

async fn actions(w: &World) -> Vec<(String, Value)> {
    let mut tx = w.app.db.read().await.unwrap();
    let acts = crate::activity::recent(&mut tx, 200).await.unwrap();
    tx.rollback().await.unwrap();
    acts.into_iter()
        .filter(|e| e.action.starts_with("slicer.") || e.action.ends_with(".refused"))
        .map(|e| (e.action, e.detail))
        .collect()
}

#[tokio::test]
async fn slicer_find_and_choose() {
    let w = World::new().await;
    use_by_name(&w, None);
    let orca = program(&w, "orca-slicer.exe");
    let prusa = program(&w, "prusa-slicer-console.exe");

    // Nothing chosen, nothing found.
    let (status, res) = slicer(&w, Method::GET, "/v1/slicer", None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(
        res["slicer"],
        json!({"found": null, "how": null, "chosen": null, "override": false})
    );

    // `Choose…`: the program answers as OrcaSlicer, so it is kept.
    let (status, res) = slicer(&w, Method::PUT, "/v1/slicer", Some(json!({"path": orca}))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(
        res["slicer"],
        json!({
            "found": {"kind": "orcaslicer", "name": "OrcaSlicer", "version": "02.01.01", "path": orca},
            "how": "chosen",
            "chosen": orca,
            "override": false,
        })
    );
    let kept: Value = serde_json::from_slice(&std::fs::read(choice_file(&w)).unwrap()).unwrap();
    assert_eq!(kept, json!({"path": orca}), "kept in the data folder");
    let (_, again) = slicer(&w, Method::GET, "/v1/slicer", None).await;
    assert_eq!(again, res, "GET answers the same");

    // Choosing another replaces it.
    let (status, res) = slicer(&w, Method::PUT, "/v1/slicer", Some(json!({"path": prusa}))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["slicer"]["found"]["name"], "PrusaSlicer");
    assert_eq!(res["slicer"]["found"]["version"], "2.8.1+win64");
    assert_eq!(res["slicer"]["chosen"], json!(prusa));

    // A chosen program that no longer answers leaves `found` empty; nothing
    // else is tried while it is chosen.
    std::fs::remove_file(&prusa).unwrap();
    let (_, res) = slicer(&w, Method::POST, "/v1/slicer/find", None).await;
    // `Find again` forgets the choice and searches (here: nowhere).
    assert_eq!(
        res["slicer"],
        json!({"found": null, "how": null, "chosen": null, "override": false})
    );
    assert!(!choice_file(&w).exists(), "the choice is forgotten");

    // The override wins over the choice; the choice is still stored.
    use_by_name(&w, Some(orca.clone()));
    let prusa = program(&w, "prusa-slicer-console.exe");
    let (status, res) = slicer(&w, Method::PUT, "/v1/slicer", Some(json!({"path": prusa}))).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["slicer"]["how"], "override");
    assert_eq!(res["slicer"]["override"], true);
    assert_eq!(res["slicer"]["found"]["name"], "OrcaSlicer");
    assert_eq!(res["slicer"]["chosen"], json!(prusa));
    let (_, res) = slicer(&w, Method::POST, "/v1/slicer/find", Some(json!({}))).await;
    assert_eq!(res["slicer"]["how"], "override");
    assert_eq!(res["slicer"]["chosen"], Value::Null);

    // Every step is in the activity log.
    let log: Vec<(String, Value)> = actions(&w).await.into_iter().rev().collect();
    assert_eq!(
        log,
        [
            (
                "slicer.chosen".to_owned(),
                json!({"kind": "orcaslicer", "version": "02.01.01"})
            ),
            (
                "slicer.chosen".to_owned(),
                json!({"kind": "prusaslicer", "version": "2.8.1+win64"})
            ),
            ("slicer.found".to_owned(), json!({"found": false})),
            (
                "slicer.chosen".to_owned(),
                json!({"kind": "prusaslicer", "version": "2.8.1+win64"})
            ),
            (
                "slicer.found".to_owned(),
                json!({"kind": "orcaslicer", "version": "02.01.01", "how": "override"})
            ),
        ]
    );
}

#[tokio::test]
async fn slicer_choose_refuses_a_program_that_is_not_a_slicer() {
    let w = World::new().await;
    use_by_name(&w, None);
    let orca = program(&w, "orca-slicer.exe");
    let (status, _) = slicer(&w, Method::PUT, "/v1/slicer", Some(json!({"path": orca}))).await;
    assert_eq!(status, StatusCode::OK);
    let before = slicer(&w, Method::GET, "/v1/slicer", None).await.1;

    // Another program, a program that does not answer, no such file.
    for path in [
        program(&w, "notepad.exe"),
        program(&w, "silent.exe"),
        w.dir.0.join("programs").join("missing.exe"),
    ] {
        let (status, res) =
            slicer(&w, Method::PUT, "/v1/slicer", Some(json!({"path": path}))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{res}");
        assert_eq!(res["error"]["code"], "not_a_slicer", "{res}");
        assert_eq!(
            res["error"]["message"],
            "That program is not OrcaSlicer or PrusaSlicer."
        );
    }
    // Not a full path, or a body with another field.
    for body in [
        json!({"path": "orca-slicer.exe"}),
        json!({"path": orca, "args": ["--anything"]}),
        json!({}),
    ] {
        let (status, res) = slicer(&w, Method::PUT, "/v1/slicer", Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
        assert_eq!(res["error"]["code"], "bad_request", "{res}");
    }

    // Nothing changed.
    assert_eq!(slicer(&w, Method::GET, "/v1/slicer", None).await.1, before);
    let kept: Value = serde_json::from_slice(&std::fs::read(choice_file(&w)).unwrap()).unwrap();
    assert_eq!(kept, json!({"path": orca}));
    let refused = actions(&w)
        .await
        .into_iter()
        .filter(|(a, _)| a == "slicer.choose_refused")
        .count();
    assert_eq!(refused, 3, "each refusal is logged");
}

#[tokio::test]
async fn slicer_routes_are_person_only() {
    let w = World::new().await;
    use_by_name(&w, None);
    let orca = program(&w, "orca-slicer.exe");
    let routes = [
        (Method::GET, "/v1/slicer", None),
        (Method::POST, "/v1/slicer/find", Some(json!({}))),
        (Method::PUT, "/v1/slicer", Some(json!({"path": orca}))),
    ];

    // An agent with every scope: refused on all three, and logged.
    let (agent, token) = w
        .grant(json!([
            "view",
            "design",
            "prepare",
            "print",
            "control",
            "raw_gcode"
        ]))
        .await;
    for (method, path, body) in routes.clone() {
        let (status, res) = call(&w.loopback, method, path, Some(&token), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {res}");
        assert_eq!(res["error"]["code"], "human_only", "{path}: {res}");
    }
    let mut tx = w.app.db.read().await.unwrap();
    let acts = crate::activity::recent(&mut tx, 100).await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(
        acts.iter()
            .filter(|e| e.action == "human_only.refused"
                && e.actor_id.as_deref() == Some(agent.as_str()))
            .count(),
        3
    );

    // A paired phone reads; searching and choosing are the PC's.
    let (_, phone) = w.pair_phone("Pixel").await;
    let (status, res) = call(&w.lan, Method::GET, "/v1/slicer", Some(&phone), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["slicer"]["found"], Value::Null);
    for (method, path, body) in routes[1..].iter().cloned() {
        let (status, res) = call(&w.lan, method, path, Some(&phone), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {res}");
        assert_eq!(res["error"]["code"], "tray_only", "{path}: {res}");
    }
    assert_eq!(
        actions(&w)
            .await
            .iter()
            .filter(|(a, _)| a == "tray_only.refused")
            .count(),
        2
    );

    // Nobody unpaired gets anything.
    for (method, path, body) in routes.clone() {
        let (status, _) = call(&w.lan, method, path, None, body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
    }

    // Nothing was chosen or searched.
    assert!(!choice_file(&w).exists());
    assert!(
        !actions(&w)
            .await
            .iter()
            .any(|(a, _)| a.starts_with("slicer."))
    );
}
