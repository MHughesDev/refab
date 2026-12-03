"""The photogrammetry worker's parts, in process (P1-06): JPEG headers,
CCTag descriptors, SfM JSON, OBJ to PLY, the working size, the blocks, the
pipeline choice and the engine pack check."""

from __future__ import annotations

import json
import struct
from pathlib import Path

import numpy as np
import pytest
import trimesh
from pg_support import jpeg_bytes, make_pack

from refab_workers.photogrammetry import card, formats, pipeline
from refab_workers.photogrammetry.engine import EngineMissing, locate
from refab_workers.photogrammetry.tasks import choose_pipeline
from refab_workers.protocol import models

P = models.WorkerPipeline
T = models.WorkerTier


def test_jpeg_size_reads_the_frame_header(tmp_path: Path) -> None:
    path = tmp_path / "a.jpg"
    path.write_bytes(jpeg_bytes(4032, 3024))
    assert formats.jpeg_size(path) == (4032, 3024)
    # A progressive frame (SOF2) after an Exif segment and fill bytes.
    exif = b"\xff\xe1" + struct.pack(">H", 8) + b"Exif\x00\x00"
    sof2 = b"\xff\xff\xc2" + struct.pack(">HBHHB", 11, 8, 1200, 1600, 1) + b"\x01\x11\x00"
    path.write_bytes(b"\xff\xd8" + exif + sof2 + b"\xff\xd9")
    assert formats.jpeg_size(path) == (1600, 1200)
    for bad in (b"not a jpeg", b"\xff\xd8\xff\xd9", b"\xff\xd8\xff\xe0\x00"):
        path.write_bytes(bad)
        with pytest.raises(formats.FormatError):
            formats.jpeg_size(path)


def test_cctag_ids_are_read_as_aliceVision_reads_them(tmp_path: Path) -> None:
    assert formats.cctag_id(bytes(5) + b"\xff" + bytes(122)) == 5
    assert formats.cctag_id(bytes(128)) is None  # no ID
    assert formats.cctag_id(b"\xff\xff" + bytes(126)) is None  # two
    assert formats.cctag_id(b"\x01" + bytes(4) + b"\xff" + bytes(122)) is None  # not a marker descriptor
    path = tmp_path / "1.cctag3.desc"
    formats.write_cctag_desc(path, [3, 0, 11, 20])
    assert formats.read_cctag_ids(path) == [3, 0, 11, 20]
    path.write_bytes(path.read_bytes()[:-1])
    with pytest.raises(formats.FormatError):
        formats.read_cctag_ids(path)


def test_sfm_json_with_strings_or_numbers(tmp_path: Path) -> None:
    path = tmp_path / "a.sfm"
    path.write_text(json.dumps({
        "views": [{"viewId": "7", "poseId": "7"}, {"viewId": 8, "poseId": 8}, {"viewId": "9", "poseId": "9"}],
        "poses": [{"poseId": "7", "pose": {"transform": {"center": ["1", "2", "3"]}}},
                  {"poseId": 8, "pose": {"transform": {"center": [4, 5, 6]}}}],
        "structure": [{"descType": "cctag3", "X": ["0.5", "0", "1"],
                       "observations": [{"observationId": "7", "featureId": "2"}]}],
    }))
    sfm = formats.read_sfm(path)
    assert sfm.registered() == ["7", "8"]
    assert np.allclose(sfm.view_centres()["8"], [4, 5, 6])
    assert sfm.landmarks[0].observations == (("7", 2),)
    path.write_text("{")
    with pytest.raises(formats.FormatError):
        formats.read_sfm(path)


def test_obj_to_ply(tmp_path: Path) -> None:
    obj = tmp_path / "m.obj"
    obj.write_text("# a quad and a triangle by relative indices\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\n"
                   "vt 0 0\nvn 0 0 1\nf 1/1/1 2/1/1 3/1/1 4/1/1\nv 0 0 1\nf -1 -4 -5\n")
    vertices, faces = formats.read_obj(obj)
    assert len(vertices) == 5
    assert faces.tolist() == [[0, 1, 2], [0, 2, 3], [4, 1, 0]]
    ply = tmp_path / "m.ply"
    formats.write_ply(ply, vertices, faces)
    mesh = trimesh.load(ply, force="mesh", process=False)
    assert np.allclose(mesh.vertices, vertices)
    assert mesh.faces.tolist() == faces.tolist()
    obj.write_text("v 0 0 0\nf 1 2 3\n")
    with pytest.raises(formats.FormatError):
        formats.read_obj(obj)


def test_working_size() -> None:
    assert pipeline.working_factor(4000, 3200, P.full) == 2
    assert pipeline.working_factor(3200, 3200, P.full) == 1
    assert pipeline.working_factor(4000, 0, P.draft) == 2  # 0: the pipeline's own limit
    assert pipeline.working_factor(4000, 3200, P.draft) == 2  # draft never above 2000
    assert pipeline.working_factor(8192, 2000, P.draft) == 8
    assert pipeline.working_factor(1600, 3200, P.full) == 1
    assert [pipeline.describer_quality(f) for f in (1, 2, 4, 8)] == ["normal", "medium", "low", "low"]


def test_blocks_cover_every_photo_once() -> None:
    for count in (1, 4, 20, 23, 40, 200):
        blocks = pipeline.blocks(count)
        covered = [i for start, size in blocks for i in range(start, start + size)]
        assert covered == list(range(count))
        assert len(blocks) <= 10
    assert pipeline.blocks(40)[1] == (4, 4)


def test_stages_and_programs_per_pipeline() -> None:
    assert pipeline.STAGES[P.full] == ("camera_init", "features", "card_check", "image_matching",
                                       "feature_matching", "sfm", "scale", "dense_prep", "depth_maps",
                                       "depth_filter", "meshing", "mesh_filter", "export")
    assert "depth_maps" not in pipeline.STAGES[P.draft]
    for p in (P.full, P.draft):
        assert set(pipeline.WEIGHTS[p]) == set(pipeline.STAGES[p])
    assert "aliceVision_depthMapEstimation" not in pipeline.programs(P.draft)
    # Every program a pipeline runs is in the engine pack P1-15 builds.
    pack_toml = Path(__file__).resolve().parents[4] / "tools" / "engine-pack" / "pack.toml"
    text = pack_toml.read_text()
    for name in pipeline.programs(P.full):
        assert f'"{name}"' in text, name


def test_card_positions_and_span() -> None:
    assert len(card.MARKERS) == 12
    assert card.positions(98.0)[3] == pytest.approx((165 * 0.98, 15 * 0.98))
    assert card.span_mm({0, 1, 2}) == pytest.approx(100.0)
    assert card.span_mm({0, 7}) == pytest.approx(float(np.hypot(150, 210)))
    assert card.span_mm({5}) == 0.0
    r = card.MARKER_DIAMETER_MM / 2
    (fx0, fy0), (fx1, fy1) = card.FREE_AREA_MM
    for x, y in card.MARKERS.values():
        assert r <= x <= card.FRAME_MM[0] - r and r <= y <= card.FRAME_MM[1] - r  # inside the frame
        assert not (fx0 - r < x < fx1 + r and fy0 - r < y < fy1 + r)  # clear of the free area


def _engine(root: Path) -> models.WorkerEngine:
    return models.WorkerEngine(name="alicevision", version="3.3.7", root=str(root), programs_dir="bin")


def test_choose_pipeline(tmp_path: Path) -> None:
    pack = locate(_engine(make_pack(tmp_path / "p")), tmp_path / "p" / "bin")
    assert choose_pipeline(P.full, T.cuda, pack) == P.full
    assert choose_pipeline(P.full, T.other_gpu, pack) == P.draft
    assert choose_pipeline(P.full, T.cpu, pack) == P.draft
    assert choose_pipeline(P.draft, T.cuda, pack) == P.draft
    other = locate(_engine(make_pack(tmp_path / "q", full_tiers=("cuda", "other_gpu"))), tmp_path / "q" / "bin")
    assert choose_pipeline(P.full, T.other_gpu, other) == P.full  # a later engine can raise other_gpu
    cpu_listed = locate(_engine(make_pack(tmp_path / "r", full_tiers=("cpu",))), tmp_path / "r" / "bin")
    assert choose_pipeline(P.full, T.cpu, cpu_listed) == P.draft


def test_engine_pack_check(tmp_path: Path) -> None:
    root = make_pack(tmp_path / "p")
    pack = locate(_engine(root), root / "bin")
    pack.check_programs(pipeline.programs(P.full))
    with pytest.raises(EngineMissing, match="no engine pack"):
        locate(None, None)
    (root / "engine.json").write_text(json.dumps({"build": "refab", "programs_dir": "other"}))
    with pytest.raises(EngineMissing, match="another programs folder"):
        locate(_engine(root), root / "bin")
    (root / "engine.json").write_text("not json")
    with pytest.raises(EngineMissing, match="unreadable"):
        locate(_engine(root), root / "bin")
    (root / "engine.json").write_text(json.dumps({"build": "official", "programs_dir": "bin"}))
    with pytest.raises(EngineMissing, match="not Refab's own build"):
        locate(_engine(root), root / "bin")
    (root / "engine.json").write_text(json.dumps({"build": "refab", "programs_dir": "bin"}))
    (root / "bin" / "aliceVision_meshing").unlink()
    with pytest.raises(EngineMissing, match="aliceVision_meshing"):
        locate(_engine(root), root / "bin").check_programs(pipeline.programs(P.draft))
