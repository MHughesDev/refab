//! Unit tests of the worker host's pure parts: tiers from injected adapter
//! lists, the pin, the engine pack, the input hash, limits and outputs. The
//! process tests (a fake worker) are in `tests/workers.rs`.

use std::collections::BTreeMap;

use refab_protocol::Timestamp;
use refab_protocol::worker::{Limits, Task, Tier};
use serde_json::{Value, json};

use super::compute::{self, WorkersView};
use super::engine::{EnginePack, Pipeline};
use super::host::{MAX_DETAIL_BYTES, canonical_json, detection_from, input_hash, kept_detail};
use super::limits;
use super::tier::{
    Adapter, CudaNeeds, MajorMinor, VENDOR_AMD, VENDOR_INTEL, VENDOR_MICROSOFT, VENDOR_NVIDIA,
    classify, effective,
};

fn adapter(vendor_id: u32, name: &str, vram_mb: u64) -> Adapter {
    Adapter {
        vendor_id,
        name: name.into(),
        vram_mb: Some(vram_mb),
        software: false,
        pci_bus_id: None,
        cuda_compute_capability: None,
        driver_cuda_version: None,
    }
}

fn nvidia(name: &str, vram_mb: u64, cc: (u32, u32), driver: (u32, u32), bus: &str) -> Adapter {
    Adapter {
        pci_bus_id: Some(bus.into()),
        cuda_compute_capability: Some(MajorMinor(cc.0, cc.1)),
        driver_cuda_version: Some(MajorMinor(driver.0, driver.1)),
        ..adapter(VENDOR_NVIDIA, name, vram_mb)
    }
}

fn basic_render() -> Adapter {
    Adapter {
        software: true,
        ..adapter(VENDOR_MICROSOFT, "Microsoft Basic Render Driver", 0)
    }
}

fn at() -> Timestamp {
    Timestamp::from_unix_seconds(1_790_000_000).unwrap()
}

// ---------------------------------------------------------------- tiers

#[test]
fn tier_detected_from_cuda_list() {
    let list = vec![
        adapter(VENDOR_INTEL, "Intel(R) UHD Graphics 770", 128),
        nvidia(
            "NVIDIA GeForce RTX 3060",
            12_288,
            (8, 6),
            (12, 9),
            "00000000:01:00.0",
        ),
        basic_render(),
    ];
    let (tier, gpu) = classify(&list, &CudaNeeds::default());
    assert_eq!(tier, Tier::Cuda);
    assert_eq!(gpu.unwrap().name, "NVIDIA GeForce RTX 3060");
}

#[test]
fn tier_detected_from_amd_list() {
    let list = vec![
        adapter(VENDOR_AMD, "AMD Radeon RX 7800 XT", 16_384),
        basic_render(),
    ];
    let (tier, gpu) = classify(&list, &CudaNeeds::default());
    assert_eq!(tier, Tier::OtherGpu);
    assert_eq!(gpu.unwrap().name, "AMD Radeon RX 7800 XT");
}

#[test]
fn tier_detected_from_intel_list() {
    // An integrated GPU reports little dedicated memory; it is still a GPU.
    let list = vec![adapter(VENDOR_INTEL, "Intel(R) Iris(R) Xe Graphics", 128)];
    let (tier, _) = classify(&list, &CudaNeeds::default());
    assert_eq!(tier, Tier::OtherGpu);
}

#[test]
fn tier_detected_from_none_list() {
    assert_eq!(classify(&[], &CudaNeeds::default()).0, Tier::Cpu);
    // Only Microsoft's Basic Render Driver: no hardware GPU.
    let (tier, gpu) = classify(&[basic_render()], &CudaNeeds::default());
    assert_eq!(tier, Tier::Cpu);
    assert!(gpu.is_none());
}

#[test]
fn tier_nvidia_below_minimum_is_other_gpu() {
    let needs = CudaNeeds::default();
    // Too old an architecture, too old a driver, too little memory, and no
    // NVML facts at all (no driver): each is `other_gpu`.
    for gpu in [
        nvidia(
            "GeForce GTX 780",
            3_072,
            (3, 5),
            (12, 4),
            "00000000:01:00.0",
        ),
        nvidia(
            "GeForce RTX 3060",
            12_288,
            (8, 6),
            (11, 8),
            "00000000:01:00.0",
        ),
        nvidia(
            "GeForce GTX 1050",
            2_048,
            (6, 1),
            (12, 4),
            "00000000:01:00.0",
        ),
        adapter(VENDOR_NVIDIA, "NVIDIA GeForce RTX 4070", 12_282),
    ] {
        assert_eq!(
            classify(std::slice::from_ref(&gpu), &needs).0,
            Tier::OtherGpu,
            "{gpu:?}"
        );
    }
}

#[test]
fn tier_picks_highest_compute_capability_then_memory() {
    let list = vec![
        nvidia("RTX 3090", 24_576, (8, 6), (12, 9), "00000000:02:00.0"),
        nvidia("RTX 4060", 8_192, (8, 9), (12, 9), "00000000:01:00.0"),
        nvidia("RTX 4090", 24_576, (8, 9), (12, 9), "00000000:03:00.0"),
    ];
    let (_, gpu) = classify(&list, &CudaNeeds::default());
    assert_eq!(gpu.unwrap().name, "RTX 4090");
}

#[test]
fn tier_engine_pack_needs_apply() {
    let gpu = nvidia("Quadro P2000", 5_120, (6, 1), (12, 4), "00000000:01:00.0");
    assert_eq!(
        classify(std::slice::from_ref(&gpu), &CudaNeeds::default()).0,
        Tier::Cuda
    );
    let strict = CudaNeeds {
        min_compute_capability: MajorMinor(7, 5),
        min_driver_cuda: MajorMinor(13, 0),
        min_vram_mb: 4096,
    };
    assert_eq!(classify(&[gpu], &strict).0, Tier::OtherGpu);
}

#[test]
fn tier_pinned_lower_wins() {
    assert_eq!(effective(Tier::Cuda, Some(Tier::Cpu)), Tier::Cpu);
    assert_eq!(effective(Tier::Cuda, Some(Tier::OtherGpu)), Tier::OtherGpu);
    assert_eq!(effective(Tier::OtherGpu, Some(Tier::Cpu)), Tier::Cpu);
    assert_eq!(effective(Tier::Cuda, None), Tier::Cuda);
}

#[test]
fn tier_pin_never_raises() {
    // The pin is a ceiling: pinning `other_gpu` on a `cpu` PC stays `cpu`.
    assert_eq!(effective(Tier::Cpu, Some(Tier::OtherGpu)), Tier::Cpu);
    assert_eq!(effective(Tier::Cpu, None), Tier::Cpu);
}

#[test]
fn tier_detection_failure_is_cpu() {
    let d = detection_from(Err("DXGI: no".into()), &CudaNeeds::default(), at());
    assert_eq!(d.tier, Tier::Cpu);
    assert_eq!(d.error.as_deref(), Some("DXGI: no"));
}

#[test]
fn tier_status_shows_pin_and_engine() {
    let list = vec![
        nvidia("RTX 3060", 12_288, (8, 6), (12, 9), "00000000:01:00.0"),
        basic_render(),
    ];
    let d = detection_from(Ok(list), &CudaNeeds::default(), at());
    assert_eq!(d.adapters.len(), 1, "software adapters are left out");
    let workers = WorkersView {
        running: 0,
        queued: 0,
    };

    let s = compute::status(false, &d, None, None, workers);
    assert_eq!(s.detected_tier, Tier::Cuda);
    assert_eq!(s.effective_tier, Tier::Cuda);
    assert_eq!(s.scan_quality, "unavailable");
    assert!(!s.engine_pack.installed);

    let s = compute::status(false, &d, Some(Tier::Cpu), None, workers);
    assert_eq!(s.effective_tier, Tier::Cpu);
    assert!(s.gpu.is_none());
    let v = serde_json::to_value(&s).unwrap();
    assert_eq!(v["pinned_tier"], "cpu");
    assert_eq!(v["detected_tier"], "cuda");
    for key in [
        "detecting",
        "detected_tier",
        "pinned_tier",
        "effective_tier",
        "scan_quality",
        "message",
        "gpu",
        "adapters",
        "engine_pack",
        "workers",
        "detected_at",
        "detection_error",
    ] {
        assert!(v.get(key).is_some(), "ComputeStatus has {key}");
    }
}

// ---------------------------------------------------------------- engine pack

fn pack_dir(manifest: &Value, with_bin: bool) -> crate::listen::testing::TempDir {
    let dir = crate::listen::testing::TempDir::new("engine");
    std::fs::write(dir.0.join("engine.json"), manifest.to_string()).unwrap();
    if with_bin {
        std::fs::create_dir_all(dir.0.join("bin")).unwrap();
    }
    dir
}

fn manifest(build: &str) -> Value {
    json!({"name": "alicevision", "version": "3.3.0", "build": build, "build_id": "1",
           "programs_dir": "bin",
           "pipelines": {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}},
           "cuda": {"min_compute_capability": "5.0", "min_driver_cuda": "12.0"},
           "licences_dir": "licences"})
}

#[test]
fn engine_pack_reads_and_chooses_pipelines() {
    let dir = pack_dir(&manifest("refab"), true);
    let pack = EnginePack::read(&dir.0).unwrap();
    assert_eq!(pack.choose(Tier::Cuda), (Pipeline::Full, Tier::Cuda));
    // No pipeline lists other_gpu: draft on the CPU.
    assert_eq!(pack.choose(Tier::OtherGpu), (Pipeline::Draft, Tier::Cpu));
    assert_eq!(pack.choose(Tier::Cpu), (Pipeline::Draft, Tier::Cpu));
    assert_eq!(pack.cuda.unwrap().min_compute_capability, MajorMinor(5, 0));
}

#[test]
fn engine_pack_other_build_or_missing_programs_is_none() {
    let dir = pack_dir(&manifest("someone-else"), true);
    assert!(EnginePack::read(&dir.0).is_err());
    let dir = pack_dir(&manifest("refab"), false);
    assert!(EnginePack::read(&dir.0).is_err());
    let mut m = manifest("refab");
    m["programs_dir"] = json!("../bin");
    let dir = pack_dir(&m, true);
    assert!(EnginePack::read(&dir.0).is_err());
    let empty = crate::listen::testing::TempDir::new("engine");
    assert!(EnginePack::read(&empty.0).is_err());
}

// ---------------------------------------------------------------- hashes and limits

#[test]
fn canonical_json_sorts_keys() {
    let v = json!({"b": 1, "a": {"d": [3, {"z": 1, "y": 2}], "c": "x"}});
    assert_eq!(
        canonical_json(&v),
        r#"{"a":{"c":"x","d":[3,{"y":2,"z":1}]},"b":1}"#
    );
}

#[test]
fn input_hash_changes_with_each_part() {
    let params = json!({"sleep_s": 1}).as_object().unwrap().clone();
    let mut inputs = BTreeMap::new();
    inputs.insert("model".to_owned(), Value::from("a".repeat(64)));
    let base = input_hash(Task::NoopEcho, &params, Tier::Cpu, None, "0.1.0", &inputs);
    assert_eq!(base.len(), 64);
    assert_eq!(
        base,
        input_hash(Task::NoopEcho, &params, Tier::Cpu, None, "0.1.0", &inputs)
    );
    assert_ne!(
        base,
        input_hash(Task::NoopEcho, &params, Tier::Cuda, None, "0.1.0", &inputs)
    );
    assert_ne!(
        base,
        input_hash(Task::NoopEcho, &params, Tier::Cpu, None, "0.2.0", &inputs)
    );
    assert_ne!(
        base,
        input_hash(
            Task::MeshMeasure,
            &params,
            Tier::Cpu,
            None,
            "0.1.0",
            &inputs
        )
    );
    let mut other = inputs.clone();
    other.insert("model".to_owned(), Value::from("b".repeat(64)));
    assert_ne!(
        base,
        input_hash(Task::NoopEcho, &params, Tier::Cpu, None, "0.1.0", &other)
    );
}

#[test]
fn limits_lanes_and_outputs() {
    assert_eq!(
        limits::lane(Task::PhotogrammetryReconstruct),
        limits::Lane::Heavy
    );
    assert_eq!(limits::lane(Task::MeshCleanScale), limits::Lane::Heavy);
    assert_eq!(limits::lane(Task::CadBuild), limits::Lane::Light);
    let l: Limits = limits::default_limits(
        Task::PhotogrammetryReconstruct,
        Tier::Cuda,
        Some(16 * 1024),
        false,
    );
    assert_eq!(
        (l.time_s, l.memory_mb, l.output_mb, l.disk_mb),
        (3600, 12 * 1024, 2048, 30_720)
    );
    let l = limits::default_limits(Task::CadBuild, Tier::Cpu, None, true);
    assert_eq!((l.time_s, l.memory_mb), (600, 4096));
    assert!(limits::output_allowed(Task::CadBuild, "piece_12"));
    assert!(!limits::output_allowed(Task::CadBuild, "piece_0"));
    assert!(limits::output_allowed(Task::CadBuild, "render_iso"));
    assert!(!limits::output_allowed(Task::CadBuild, "render_back"));
    assert!(!limits::output_allowed(Task::MeshMeasure, "clean"));
    assert_eq!(
        limits::media_type(Task::CadBuild, "stl", "out/part.stl"),
        Some("model/stl")
    );
    assert_eq!(
        limits::media_type(Task::CadBuild, "stl", "out/part.exe"),
        None
    );
}

#[test]
fn a_failed_runs_detail_is_kept_up_to_64_kib() {
    let small = json!({"errors": [{"code": "selection_empty", "path": "/features/2"}]});
    let kept = kept_detail(small.as_object().cloned());
    assert_eq!(kept.map(Value::Object), Some(small));
    let big = json!({"blob": "x".repeat(MAX_DETAIL_BYTES)});
    assert_eq!(kept_detail(big.as_object().cloned()), None);
    assert_eq!(kept_detail(None), None);
}
