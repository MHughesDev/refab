//! The Photos → CAD wiring (P1-18): the scale card's PDF route and the
//! engine pack's `engine.json` as the pack writes it and the server and
//! the worker read it.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use axum::http::{Method, StatusCode};
use common::{Harness, TempDir, call_raw};
use refab_api::workers::engine::{EnginePack, Pipeline};
use refab_api::workers::tier::MajorMinor;
use refab_protocol::worker::Tier;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The workers' development Python (`uv sync`), if there is one.
fn worker_python() -> Option<PathBuf> {
    let python = if cfg!(windows) {
        repo().join(".venv/Scripts/python.exe")
    } else {
        repo().join(".venv/bin/python")
    };
    python.is_file().then_some(python)
}

/// The worker's own reader (`refab_workers.photogrammetry.engine.locate`),
/// run on `pack`: the tiers it takes for `full`, or why there is no pack.
const WORKER_READS: &str = r#"
import json, sys
sys.path.insert(0, sys.argv[2])
from pathlib import Path
from refab_workers.photogrammetry import engine
from refab_workers.protocol import models
root = Path(sys.argv[1])
m = json.loads((root / "engine.json").read_text(encoding="utf-8"))
e = models.WorkerEngine(name=m["name"], version=m["version"], root=str(root), programs_dir=m["programs_dir"])
try:
    pack = engine.locate(e, root / m["programs_dir"])
except engine.EngineMissing as x:
    print(json.dumps({"missing": x.reason}))
else:
    print(json.dumps({"name": pack.name, "version": pack.version,
                      "full": sorted(t.value for t in pack.full_tiers)}))
"#;

#[test]
fn engine_json_written_and_read_the_same() {
    let dir = TempDir::new("engine-json");
    let pack = dir.0.join("alicevision");
    // The pack's own writer, with the real pack.toml and CI's --meta values.
    let out = Command::new("python3")
        .arg(repo().join("tools/engine-pack/assemble.py"))
        .args(["engine-json", "--pack-spec"])
        .arg(repo().join("tools/engine-pack/pack.toml"))
        .arg("--out")
        .arg(&pack)
        .args([
            "--meta",
            "alicevision=v3.3.7",
            "--meta",
            "cuda=12.9.1",
            "--meta",
            "built_by=https://ci.example/runs/1",
        ])
        .output()
        .expect("python3 runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::create_dir_all(pack.join("bin")).unwrap();

    // The server reads it.
    let read = EnginePack::read(&pack).expect("the server takes the pack's engine.json");
    assert_eq!(read.name, "alicevision");
    assert_eq!(read.version, "3.3.7");
    assert_eq!(read.programs_dir, "bin");
    assert_eq!(read.full_tiers, vec![Tier::Cuda]);
    let cuda = read.cuda.expect("CUDA minimums");
    assert_eq!(cuda.min_compute_capability, MajorMinor(5, 0));
    assert_eq!(cuda.min_driver_cuda, MajorMinor(12, 9));
    assert_eq!(read.choose(Tier::Cuda), (Pipeline::Full, Tier::Cuda));
    assert_eq!(read.choose(Tier::OtherGpu), (Pipeline::Draft, Tier::Cpu));
    assert_eq!(read.choose(Tier::Cpu), (Pipeline::Draft, Tier::Cpu));

    // The worker reads it the same way.
    let Some(python) = worker_python() else {
        eprintln!("the worker's reader skipped: no .venv (run `uv sync`)");
        return;
    };
    let out = Command::new(python)
        .args(["-I", "-c", WORKER_READS])
        .arg(&pack)
        .arg(repo().join("services/workers/src"))
        .output()
        .expect("the worker's Python runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let worker: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        worker,
        serde_json::json!({"name": "alicevision", "version": "3.3.7", "full": ["cuda"]}),
        "the worker takes the pack the server takes"
    );
}

#[tokio::test]
async fn scale_card_pdf_served_for_a4_and_letter() {
    let h = Harness::new().await;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../workers/src/refab_workers/photogrammetry/scale_card");
    for (query, file) in [
        ("?paper=a4", "scale-card-v1-a4.pdf"),
        ("?paper=letter", "scale-card-v1-letter.pdf"),
        ("", "scale-card-v1-a4.pdf"),
    ] {
        let committed = std::fs::read(dir.join(file)).unwrap();
        for token in [&h.phone, &h.tray, &h.assistant] {
            let (status, body) = call_raw(
                &h.router,
                Method::GET,
                &format!("/v1/scale-card.pdf{query}"),
                Some(token),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert!(body.starts_with(b"%PDF-"), "{query}");
            assert_eq!(body, committed, "{query} serves {file}");
        }
    }
    let (status, _) = call_raw(
        &h.router,
        Method::GET,
        "/v1/scale-card.pdf?paper=a3",
        Some(&h.phone),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call_raw(&h.router, Method::GET, "/v1/scale-card.pdf", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
