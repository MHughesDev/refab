"""``photogrammetry.reconstruct`` on a fake engine pack (P1-06).

The real worker process runs the fake AliceVision programs
(``fixtures/photogrammetry/fake_alicevision.py``), which record every call;
the tests check the calls against ``photos-to-cad.md``, "Reconstruction",
and the outputs against ``worker-protocol.md``, "Tasks".
"""

from __future__ import annotations

import re
import time
from pathlib import Path

import numpy as np
import pytest
import trimesh
from pg_support import Worker, jpeg_bytes, make_run_folder, reconstruct, run_message
from worker_process import RUN_ID

from refab_workers.photogrammetry import card
from refab_workers.photogrammetry.engine import MISSING_MESSAGE
from refab_workers.protocol import models

FULL = [
    "aliceVision_cameraInit", "aliceVision_featureExtraction", "aliceVision_imageMatching",
    "aliceVision_featureMatching", "aliceVision_incrementalSfM", "aliceVision_sfmTransform",
    "aliceVision_prepareDenseScene", "aliceVision_depthMapEstimation", "aliceVision_depthMapFiltering",
    "aliceVision_meshing", "aliceVision_meshFiltering",
]
DRAFT = [p for p in FULL if p not in (
    "aliceVision_prepareDenseScene", "aliceVision_depthMapEstimation", "aliceVision_depthMapFiltering")]

FULL_STAGES = ["camera_init", "features", "card_check", "image_matching", "feature_matching", "sfm", "scale",
               "dense_prep", "depth_maps", "depth_filter", "meshing", "mesh_filter", "export"]
DRAFT_STAGES = [s for s in FULL_STAGES if s not in ("dense_prep", "depth_maps", "depth_filter")]


def _stages(progress) -> list[str]:
    out: list[str] = []
    for p in progress:
        if p.stage.root not in out:
            out.append(p.stage.root)
    return out


def _arg(args: list[str], name: str) -> str:
    return args[args.index(name) + 1]


# ------------------------------------------------------------ the pipeline per tier


@pytest.mark.parametrize(
    ("tier", "requested", "pipeline", "programs", "stages", "gpu_features"),
    [
        ("cuda", "full", "full", FULL, FULL_STAGES, True),
        ("cpu", "draft", "draft", DRAFT, DRAFT_STAGES, False),
        # No engine lists other_gpu for full (ADR-0034): it runs draft on the CPU, even if sent full.
        ("other_gpu", "full", "draft", DRAFT, DRAFT_STAGES, False),
        ("other_gpu", "draft", "draft", DRAFT, DRAFT_STAGES, False),
        # A cpu attempt never runs full.
        ("cpu", "full", "draft", DRAFT, DRAFT_STAGES, False),
    ],
)
def test_pipeline_per_tier_matches_the_spec(tmp_path: Path, fake_pack, tier, requested, pipeline, programs,
                                            stages, gpu_features) -> None:
    pack = fake_pack()
    out = reconstruct(tmp_path / "run", pack, tier=tier, pipeline=requested)
    assert out.last.type == "result", out.last
    assert out.programs == programs
    data = out.last.data
    assert data["pipeline"] == pipeline
    assert list(data["stage_seconds"]) == stages  # every stage, in order
    assert all(p.stage_count == len(stages) for p in out.progress)
    assert set(_stages(out.progress)) <= set(stages)  # progress is sent at most 4 a second

    for args in out.args_of("aliceVision_featureExtraction"):
        assert _arg(args, "--describerTypes") == "dspsift,cctag3"
        assert _arg(args, "--forceCpuExtraction") == ("0" if gpu_features else "1")
    # Every SfM file is JSON; the image pairs are exhaustive (no vocabulary tree ships).
    assert _arg(out.args_of("aliceVision_imageMatching")[0], "--method") == "Exhaustive"
    assert _arg(out.args_of("aliceVision_incrementalSfM")[0], "--output").endswith(".sfm")
    meshing = out.args_of("aliceVision_meshing")[0]
    if pipeline == "full":
        assert _arg(meshing, "--depthMapsFolder").endswith("depthMapsFiltered")
    else:
        assert "--depthMapsFolder" not in meshing  # draft: from the sparse points only
    # Every program ran from the pack, with ALICEVISION_ROOT naming it.
    assert {c["alicevision_root"] for c in out.calls} == {str(pack)}


def test_progress_reports_every_stage_and_never_goes_down(tmp_path: Path, fake_pack) -> None:
    out = reconstruct(tmp_path / "run", fake_pack(), photos=40)
    fractions = [p.fraction for p in out.progress]
    assert fractions == sorted(fractions)
    assert all(p.stage_count == len(FULL_STAGES) for p in out.progress)
    indexes = [p.stage_index for p in out.progress]
    assert indexes == sorted(indexes)
    # Features and depth maps run in blocks of photos and say how many are done.
    messages = [p.message for p in out.progress if p.message]
    assert any(re.fullmatch(r"Features: \d+ of 40 photos", m) for m in messages)
    assert any(re.fullmatch(r"Depth maps: \d+ of 40 photos", m) for m in messages)
    blocks = out.args_of("aliceVision_featureExtraction")
    assert [(int(_arg(a, "--rangeStart")), int(_arg(a, "--rangeSize"))) for a in blocks] == [
        (0, 4), (4, 4), (8, 4), (12, 4), (16, 4), (20, 4), (24, 4), (28, 4), (32, 4), (36, 4)]


# ------------------------------------------------------------ outputs


def test_outputs_are_the_mesh_cameras_and_markers_in_the_card_frame(tmp_path: Path, fake_pack) -> None:
    out = reconstruct(tmp_path / "run", fake_pack())
    assert out.last.type == "result", out.last
    names = {o.name.root: o for o in out.last.outputs}
    assert set(names) == {"mesh", "cameras", "markers"}
    assert names["mesh"].path.root == "out/mesh.ply" and names["mesh"].media_type == "application/x-ply"
    assert names["cameras"].media_type == "application/json"

    # The mesh: in mm in the card's frame (the fake box is 40 x 40 x 30 mm at x 70-110, y 100-140).
    mesh = trimesh.load(out.run / "out" / "mesh.ply", force="mesh", process=False)
    assert len(mesh.faces) == out.last.data["faces"] == 14  # six quads and the card, fanned
    assert len(mesh.vertices) == out.last.data["vertices"] == 12
    box = mesh.vertices[:8]
    assert np.allclose(box.min(axis=0), [70, 100, 0], atol=1e-3)
    assert np.allclose(box.max(axis=0), [110, 140, 30], atol=1e-3)

    # The markers, as mesh.clean_scale reads them.
    markers = models.WorkerMarkers.model_validate(out.json("markers.json"))
    assert markers.card == models.WorkerScaleCard.v1
    assert [m.marker_id for m in markers.markers] == list(range(12))  # no ID 20, no duplicate
    for m in markers.markers:
        assert m.card == list(card.MARKERS[m.marker_id])
        assert np.allclose(m.point, [*card.MARKERS[m.marker_id], 0.0], atol=1e-3)
        assert m.views == 24
    assert markers.mm_per_unit == pytest.approx(1 / 0.0123, rel=1e-6)
    assert out.last.data["mm_per_unit"] == markers.mm_per_unit

    # The cameras: the scaled SfM file without landmarks, photo paths inside the run folder.
    cameras = out.json("cameras.json")
    assert "structure" not in cameras and len(cameras["poses"]) == 24
    assert {v["path"] for v in cameras["views"]} == {f"in/photos/{i:04d}.jpg" for i in range(1, 25)}

    data = models.WorkerReconstructData.model_validate(out.last.data)
    assert (data.photos_total, data.photos_registered, data.photos_with_card) == (24, 24, 24)


def test_the_mesh_worker_accepts_the_markers(tmp_path: Path, fake_pack) -> None:
    """``mesh.clean_scale``'s scale check reads this worker's markers as they are."""
    from refab_workers.mesh.scale import check_scale

    out = reconstruct(tmp_path / "run", fake_pack())
    report = check_scale(models.WorkerMarkers.model_validate(out.json("markers.json")))
    assert report.markers_used == 12
    assert report.confidence == models.WorkerConfidence.high
    assert report.scale_error_pct < 1e-3


# ------------------------------------------------------------ scale


def test_scale_is_given_the_card_positions_times_the_scale_bar(tmp_path: Path, fake_pack) -> None:
    # The printer shrank the card to 98 %: the check bar measured 98 mm.
    out = reconstruct(tmp_path / "run", fake_pack(fake={"print_scale": 0.98}), scale_bar_mm=98.0)
    assert out.last.type == "result", out.last
    [args] = out.args_of("aliceVision_sfmTransform")
    assert _arg(args, "--method") == "from_markers"
    i = args.index("--markers") + 1
    given = {}
    while i < len(args) and not args[i].startswith("--"):
        marker, xyz = args[i].split(":")
        given[int(marker)] = [float(c) for c in xyz.split(",")]
        i += 1
    assert given == {m: pytest.approx([x * 0.98, y * 0.98, 0.0], abs=1e-4) for m, (x, y) in card.MARKERS.items()}
    markers = models.WorkerMarkers.model_validate(out.json("markers.json"))
    assert markers.scale_bar_mm == 98.0
    assert markers.markers[1].card == pytest.approx([65 * 0.98, 15 * 0.98])
    # The mesh is in true mm: the 40 mm box printed beside a 98 % card is 39.2 mm.
    mesh = trimesh.load(out.run / "out" / "mesh.ply", force="mesh", process=False)
    assert np.ptp(mesh.vertices[:8, 0]) == pytest.approx(40 * 0.98, abs=1e-3)


def test_too_few_markers_placed_is_scale_card_not_found_before_sfm_transform(tmp_path: Path, fake_pack) -> None:
    out = reconstruct(tmp_path / "run", fake_pack(fake={"placed_markers": [0, 1, 8]}))
    assert out.last.type == "error"
    assert out.last.code == models.WorkerErrorCode.scale_card_not_found
    assert out.last.detail == {"stage": "scale", "markers_used": 3, "span_mm": pytest.approx(86.023)}
    assert "aliceVision_sfmTransform" not in out.programs


# ------------------------------------------------------------ card check and registration


def test_card_check_refuses_too_few_markers_before_image_matching(tmp_path: Path, fake_pack) -> None:
    # 7 of 24 photos show the card: fewer than 8.
    out = reconstruct(tmp_path / "run", fake_pack(fake={"photos_with_markers": 7}))
    assert out.last.type == "error"
    assert out.last.code == models.WorkerErrorCode.scale_card_not_found
    assert out.last.retryable is False and out.last.retry_on_cpu is False
    assert out.last.detail == {"stage": "card_check", "photos_with_card": 7, "photos_total": 24}
    assert out.programs == ["aliceVision_cameraInit", "aliceVision_featureExtraction"]


def test_card_check_needs_30_percent_of_the_photos(tmp_path: Path, fake_pack) -> None:
    # 11 of 40 (27.5 %) show the card: at least 8, but under 30 %.
    out = reconstruct(tmp_path / "run", fake_pack(fake={"photos_with_markers": 11}), photos=40)
    assert out.last.code == models.WorkerErrorCode.scale_card_not_found
    # One marker per photo is not the card either.
    out = reconstruct(tmp_path / "run2", fake_pack(fake={"markers_per_photo": [3]}))
    assert out.last.code == models.WorkerErrorCode.scale_card_not_found
    assert out.last.detail["photos_with_card"] == 0


def test_too_few_photos_placed_is_too_few_photos_registered(tmp_path: Path, fake_pack) -> None:
    out = reconstruct(tmp_path / "run", fake_pack(fake={"registered": 14}), photos=20)
    assert out.last.code == models.WorkerErrorCode.too_few_photos_registered
    assert out.last.detail == {"photos_registered": 14, "photos_total": 20}
    assert out.programs[-1] == "aliceVision_incrementalSfM"
    # 15 placed, but under 60 % of 30.
    out = reconstruct(tmp_path / "run2", fake_pack(fake={"registered": 17}), photos=30)
    assert out.last.code == models.WorkerErrorCode.too_few_photos_registered


# ------------------------------------------------------------ the engine pack


def test_missing_engine_pack_is_a_clear_error(tmp_path: Path, fake_pack) -> None:
    """No engine, or one the worker cannot use: ``engine_missing`` with a
    message the Assistant can relay as it is, and nothing run."""
    cases = {
        "no engine": (None, {}),
        "no manifest": (fake_pack(), {"drop": "engine.json"}),
        "not refab": (fake_pack(build="alicevision-official"), {}),
        "a program missing": (fake_pack(programs=[p for p in FULL if p != "aliceVision_meshing"]), {}),
        "no sensor database": (fake_pack(), {"drop": "share/aliceVision/cameraSensors.db"}),
    }
    for i, (case, (pack, change)) in enumerate(cases.items()):
        if pack is not None and "drop" in change:
            (pack / change["drop"]).unlink()
        out = reconstruct(tmp_path / f"run{i}", pack, engine=None if pack else None)
        assert out.last.type == "error", case
        assert out.last.code == models.WorkerErrorCode.engine_missing, case
        assert out.last.message == MISSING_MESSAGE, case
        assert out.last.retryable is False and out.last.retry_on_cpu is False, case
        assert "reason" in out.last.detail, case
        assert str(tmp_path) not in out.last.message and str(tmp_path) not in str(out.last.detail), case
        assert out.calls == [], case
    assert "Add the scan engine" in MISSING_MESSAGE


def test_a_draft_run_needs_no_depth_map_programs(tmp_path: Path, fake_pack) -> None:
    pack = fake_pack(programs=DRAFT, full_tiers=())
    out = reconstruct(tmp_path / "run", pack, tier="cpu", pipeline="draft")
    assert out.last.type == "result", out.last
    # The same pack on a cuda attempt runs draft: the pack lists no tier for full.
    out = reconstruct(tmp_path / "run2", pack, tier="cuda", pipeline="full")
    assert out.last.data["pipeline"] == "draft"


# ------------------------------------------------------------ failures


def _host_attempts(tmp_path: Path, pack: Path) -> list:
    """The worker host's retry table for ``gpu_failed`` (``worker-protocol.md``,
    "Retries and idempotency"): one new run, ``draft`` on ``cpu``, once."""
    attempts = [reconstruct(tmp_path / "gpu", pack, tier="cuda", pipeline="full")]
    if attempts[-1].last.type == "error" and attempts[-1].last.retry_on_cpu:
        attempts.append(reconstruct(tmp_path / "cpu", pack, tier="cpu", pipeline="draft"))
    return attempts


@pytest.mark.parametrize("program", ["aliceVision_depthMapEstimation", "aliceVision_featureExtraction",
                                     "aliceVision_depthMapFiltering"])
def test_gpu_failure_retries_once_on_the_cpu_tier(tmp_path: Path, fake_pack, program) -> None:
    pack = fake_pack(fake={"fail": {program: 3}})
    if program == "aliceVision_featureExtraction":
        # Fail only the GPU extraction: the CPU run uses the same program, so let it pass then.
        pack_cpu = fake_pack()
        first = reconstruct(tmp_path / "gpu", pack, tier="cuda", pipeline="full")
        assert first.last.code == models.WorkerErrorCode.gpu_failed
        assert first.last.detail == {"stage": "features", "exit_code": 3}
        second = reconstruct(tmp_path / "cpu", pack_cpu, tier="cpu", pipeline="draft")
        assert second.last.type == "result" and second.last.data["pipeline"] == "draft"
        return
    first, second = _host_attempts(tmp_path, pack)
    assert first.last.type == "error"
    assert first.last.code == models.WorkerErrorCode.gpu_failed
    assert first.last.retry_on_cpu is True and first.last.retryable is False
    assert first.last.detail["exit_code"] == 3
    # The worker did not retry by itself: the failing program ran once per block, and nothing after it.
    assert first.programs[-1] == program
    assert second.last.type == "result", second.last
    assert second.last.data["pipeline"] == "draft"
    assert "aliceVision_depthMapEstimation" not in second.programs


def test_a_failure_on_the_cpu_tier_is_never_retried_on_the_cpu(tmp_path: Path, fake_pack) -> None:
    pack = fake_pack(fake={"fail": {"aliceVision_meshing": 5}})
    attempts = _host_attempts(tmp_path, pack)
    assert len(attempts) == 1  # meshing is not a GPU stage, even on cuda
    assert attempts[0].last.code == models.WorkerErrorCode.engine_failed
    assert attempts[0].last.retryable is True and attempts[0].last.retry_on_cpu is False
    assert attempts[0].last.detail == {"stage": "meshing", "exit_code": 5}
    # On the CPU, a failing feature extraction is engine_failed, never gpu_failed.
    out = reconstruct(tmp_path / "cpu", fake_pack(fake={"fail": {"aliceVision_featureExtraction": 1}}),
                      tier="cpu", pipeline="draft")
    assert out.last.code == models.WorkerErrorCode.engine_failed
    assert out.last.retry_on_cpu is False


def test_a_photo_that_is_not_a_jpeg_is_input_invalid(tmp_path: Path, fake_pack) -> None:
    pack = fake_pack()
    run_base = tmp_path / "run"
    # Build a normal run, then break one photo before the worker reads it: easiest by a tiny photo set.
    run_base.mkdir()
    run = make_run_folder(run_base)
    (run / "in" / "photos").mkdir()
    (run / "in" / "photos" / "0001.jpg").write_bytes(b"not a jpeg")
    worker = Worker(run)
    try:
        worker.read(30)
        worker.send(run_message(
            "photogrammetry.reconstruct",
            {"pipeline": "draft", "max_image_px": 2000, "scale_card": "v1", "scale_bar_mm": 100.0},
            inputs={"photos": ["in/photos/0001.jpg"]},
            engine={"name": "alicevision", "version": "3.3.7", "root": str(pack), "programs_dir": "bin"},
        ))
        _, last = worker.read_until_last(30)
    finally:
        worker.kill()
    assert last.code == models.WorkerErrorCode.input_invalid
    assert not (pack / "calls.jsonl").exists()


def test_photos_are_worked_on_at_the_pipelines_size(tmp_path: Path, fake_pack) -> None:
    # 4000 px photos: full (3200) halves them; draft (2000) halves them; 8000 px on draft is a quarter.
    out = reconstruct(tmp_path / "a", fake_pack(), tier="cuda", pipeline="full")
    assert {_arg(a, "--describerQuality") for a in out.args_of("aliceVision_featureExtraction")} == {"medium"}
    assert {_arg(a, "--downscale") for a in out.args_of("aliceVision_depthMapEstimation")} == {"2"}
    out = reconstruct(tmp_path / "b", fake_pack(), tier="cuda", pipeline="full", photo_size=(3000, 2000))
    assert {_arg(a, "--describerQuality") for a in out.args_of("aliceVision_featureExtraction")} == {"normal"}
    out = reconstruct(tmp_path / "c", fake_pack(), tier="cpu", pipeline="draft", photo_size=(8000, 6000),
                      max_image_px=3200)
    assert {_arg(a, "--describerQuality") for a in out.args_of("aliceVision_featureExtraction")} == {"low"}


def test_a_cancel_stops_the_running_program(tmp_path: Path, fake_pack) -> None:
    pack = fake_pack(fake={"sleep": {"aliceVision_incrementalSfM": 60}})
    run = make_run_folder(tmp_path)
    (run / "in" / "photos").mkdir()
    names = []
    for i in range(1, 21):
        (run / "in" / "photos" / f"{i:04d}.jpg").write_bytes(jpeg_bytes())
        names.append(f"in/photos/{i:04d}.jpg")
    worker = Worker(run)
    try:
        worker.read(30)
        worker.send(run_message(
            "photogrammetry.reconstruct",
            {"pipeline": "draft", "max_image_px": 2000, "scale_card": "v1", "scale_bar_mm": 100.0},
            inputs={"photos": names},
            engine={"name": "alicevision", "version": "3.3.7", "root": str(pack), "programs_dir": "bin"},
        ))
        deadline = time.monotonic() + 30
        while not any(c.startswith('{"program": "aliceVision_incrementalSfM"')
                      for c in ((pack / "calls.jsonl").read_text().splitlines()
                                if (pack / "calls.jsonl").exists() else [])):
            assert time.monotonic() < deadline
            time.sleep(0.05)
        started = time.monotonic()
        worker.send({"type": "cancel", "run_id": RUN_ID, "reason": "person"})
        _, last = worker.read_until_last(30)
        assert worker.wait(30) == 0
    finally:
        worker.kill()
    assert last.type == "error" and last.code == models.WorkerErrorCode.cancelled
    assert time.monotonic() - started < 8
    assert not (run / "tmp" / "av" / "sfm.sfm").exists()  # the program was stopped, not left to finish
