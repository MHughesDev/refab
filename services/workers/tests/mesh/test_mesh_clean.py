"""Ground removal, watertight repair and ``mesh.clean_scale`` (P1-07).

The synthetic scan (``fixtures/mesh/box_scan.ply``, made by
``make_fixtures.py``) is a 50 × 30 × 20 mm box on the scale card, joined to
the card and the table, with noise, three holes and a loose speck: what the
engine pack's fake outputs give P1-12. The P1 exit target is within 1 mm on
a 50 mm feature (``photos-to-cad.md``, "Checking the scale").
"""

from __future__ import annotations

import json
import struct
from pathlib import Path

import manifold3d as mf
import numpy as np
import pytest
from conftest import run_task

from refab_workers.mesh import meshio, repair
from refab_workers.mesh.meshio import Mesh
from refab_workers.mesh.render import read_png_size
from refab_workers.protocol import models

BOX = np.array([50.0, 30.0, 20.0])
BOX_MIN = np.array([65.0, 105.0, 0.0])
TOLERANCE_MM = 1.0

CLEAN_PARAMS = {"scale_card": "v1", "target_faces": 500000, "cad_faces": 20000,
                "renders": ["iso", "front", "top", "right"], "render_px": 512}


def arrays(m: mf.Manifold) -> Mesh:
    return repair.from_manifold(m)


def scene(*parts: mf.Manifold, refine: float = 3.0) -> Mesh:
    """Parts joined to a card-and-table slab whose top is Z = 0, as a scan sees them."""
    slab = mf.Manifold.cube([200.0, 260.0, 2.0]).translate([-10.0, -10.0, -2.0])
    total = slab
    for p in parts:
        total = total + p
    mesh = arrays(total.refine_to_length(refine))
    tri = mesh.vertices[mesh.faces]
    return repair.compact(Mesh(mesh.vertices, mesh.faces[~(tri[:, :, 2] < -0.5).all(axis=1)]))


# ------------------------------------------------------------ ground and repair, step by step


def test_ground_removal_and_watertight_repair_on_fixtures(fixtures: Path) -> None:
    scan = meshio.read(fixtures / "box_scan.ply")
    assert not repair.is_watertight(repair.tidy(scan))
    mesh, turned = repair.turn_over_if_upside_down(repair.tidy(scan), 120.0)
    assert not turned
    kept, removed = repair.remove_ground(mesh)
    assert removed == 1  # the loose speck
    # Nothing of the card or the table is left: every face reaches above the ground band.
    z = kept.vertices[kept.faces][:, :, 2]
    assert (z > repair.GROUND_Z_MM).any(axis=1).all()
    lo, hi = kept.vertices.min(axis=0), kept.vertices.max(axis=0)
    assert np.all(lo[:2] > BOX_MIN[:2] - 1) and np.all(hi[:2] < BOX_MIN[:2] + BOX[:2] + 1)

    solid, repairs = repair.repair(kept, bottom=True)
    assert repairs.holes_filled == 3
    assert repairs.bottom_loops == 1
    closed = repair.from_manifold(solid)
    assert repair.is_watertight(closed)
    assert solid.genus() == 0
    lo, hi = closed.vertices.min(axis=0), closed.vertices.max(axis=0)
    assert np.abs((hi - lo) - BOX).max() < TOLERANCE_MM
    assert lo[2] == pytest.approx(0.0, abs=0.3)  # closed flat on the card's plane
    assert solid.volume() == pytest.approx(BOX.prod(), rel=0.02)


def test_open_model_is_closed_by_repair(fixtures: Path) -> None:
    cup = meshio.read(fixtures / "open_cup.stl")
    assert not repair.is_watertight(repair.tidy(cup))
    solid, repairs = repair.repair(cup, bottom=False)
    assert repairs.holes_filled >= 1
    assert repair.is_watertight(repair.from_manifold(solid))


def test_ground_only_is_mesh_empty() -> None:
    with pytest.raises(repair.RepairError) as e:
        repair.remove_ground(scene())
    assert e.value.code == "mesh_empty"


def test_object_floating_above_the_card_is_ground_not_found() -> None:
    floating = scene()
    box = arrays(mf.Manifold.cube([20.0, 20.0, 20.0]).translate([80.0, 110.0, 30.0]))
    mesh = Mesh(np.concatenate([floating.vertices, box.vertices]),
                np.concatenate([floating.faces, box.faces + len(floating.vertices)]))
    with pytest.raises(repair.RepairError) as e:
        repair.remove_ground(mesh)
    assert e.value.code == "ground_not_found"


def test_a_tube_keeps_its_hole_through_the_bottom_cap() -> None:
    tube = mf.Manifold.cylinder(26.0, 15.0, 15.0, 64) - mf.Manifold.cylinder(30.0, 9.0, 9.0, 64).translate([0, 0, -2])
    mesh = scene(tube.translate([90.0, 120.0, -1.0]))
    kept, _ = repair.remove_ground(repair.tidy(mesh))
    solid, repairs = repair.repair(kept, bottom=True)
    assert repairs.bottom_loops == 2
    assert solid.genus() == 1  # still a tube
    expected = np.pi * (15.0**2 - 9.0**2) * 25.0
    assert solid.volume() == pytest.approx(expected, rel=0.03)


def test_an_upside_down_scan_is_turned_over() -> None:
    mesh = scene(mf.Manifold.cube([40.0, 20.0, 10.0]).translate([70.0, 110.0, -1.0]))
    flipped = Mesh(mesh.vertices * [1, -1, -1] + [0, 240, 0], mesh.faces)
    turned_back, turned = repair.turn_over_if_upside_down(flipped, 120.0)
    assert turned
    assert np.allclose(turned_back.vertices, mesh.vertices)


def test_non_manifold_edges_and_wrong_winding_are_repaired() -> None:
    box = arrays(mf.Manifold.cube([10.0, 10.0, 10.0]).refine_to_length(2.0))
    faces = box.faces.copy()
    faces[::7] = faces[::7, ::-1]  # some faces wound the wrong way
    extra = np.array([[faces[0][0], faces[0][1], len(box.vertices)]])  # a fin on an edge: three faces share it
    mesh = Mesh(np.concatenate([box.vertices, [[50.0, 50.0, 50.0]]]), np.concatenate([faces, extra]))
    solid, _ = repair.repair(mesh, bottom=False)
    assert repair.is_watertight(repair.from_manifold(solid))
    assert solid.volume() == pytest.approx(1000.0, rel=1e-3)


def test_each_piece_is_turned_outward() -> None:
    a = arrays(mf.Manifold.cube([10.0, 10.0, 10.0]))
    b = arrays(mf.Manifold.cube([20.0, 20.0, 20.0]).translate([30.0, 0.0, 0.0]))
    mesh = Mesh(np.concatenate([a.vertices, b.vertices]),
                np.concatenate([a.faces[:, ::-1], b.faces + len(a.vertices)]))  # the small one inside out
    solid, _ = repair.repair(mesh, bottom=False)
    assert solid.volume() == pytest.approx(1000.0 + 8000.0)


def test_simplify_keeps_the_mesh_closed_under_its_limit() -> None:
    sphere = mf.Manifold.sphere(20.0, 256)
    assert sphere.num_tri() > 20000
    small = repair.simplify(sphere, 2000)
    assert small.num_tri() <= 2000
    assert small.status() == mf.Error.NoError
    assert small.volume() == pytest.approx(sphere.volume(), rel=0.02)


def test_cluster_limits_a_mesh_that_is_not_closed() -> None:
    sphere = arrays(mf.Manifold.sphere(20.0, 128))
    open_mesh = Mesh(sphere.vertices, sphere.faces[: len(sphere.faces) // 2])
    out = repair.cluster(open_mesh, 500)
    assert 0 < len(out.faces) <= 500


# ------------------------------------------------------------ the task, in the real worker


def glb_positions(path: Path) -> np.ndarray:
    data = path.read_bytes()
    magic, version, length = struct.unpack("<III", data[:12])
    assert (magic, version, length) == (0x46546C67, 2, len(data))
    json_len, _ = struct.unpack("<II", data[12:20])
    doc = json.loads(data[20: 20 + json_len])
    accessor = doc["accessors"][0]
    start = 20 + json_len + 8
    return np.frombuffer(data[start: start + accessor["count"] * 12], dtype="<f4").reshape(-1, 3)


def test_synthetic_scan_of_a_known_box_with_the_scale_card_within_tolerance(tmp_path: Path, fixtures: Path) -> None:
    run, progress, last = run_task(tmp_path, "mesh.clean_scale", CLEAN_PARAMS,
                                   {"mesh": fixtures / "box_scan.ply", "markers": fixtures / "markers_high.json"})
    assert last.type == "result", last
    data = models.WorkerCleanScaleData.model_validate(last.data)
    assert data.scale.confidence == models.WorkerConfidence.high
    assert data.scale.markers_used == 12
    size = np.array([data.bounding_box_mm.x, data.bounding_box_mm.y, data.bounding_box_mm.z])
    assert np.abs(size - BOX).max() < TOLERANCE_MM, size
    assert data.volume_mm3 == pytest.approx(BOX.prod(), rel=0.02)
    assert data.watertight
    assert data.repaired.holes_filled == 3
    assert data.repaired.components_removed == 1
    assert last.warnings == []

    outputs = {o.name.root: o for o in last.outputs}
    assert set(outputs) == {"clean", "cad_mesh", "preview", "render_iso", "render_front", "render_top", "render_right"}
    assert {o.media_type for n, o in outputs.items() if n.startswith("render_")} == {"image/png"}
    assert (outputs["clean"].media_type, outputs["preview"].media_type) == ("model/stl", "model/gltf-binary")
    clean = meshio.read(run / outputs["clean"].path.root)
    assert repair.is_watertight(repair.tidy(clean))
    assert clean.face_count == data.faces
    cad = meshio.read(run / outputs["cad_mesh"].path.root)
    assert cad.face_count <= 20000
    positions = glb_positions(run / outputs["preview"].path.root)
    assert np.abs(np.ptp(positions, axis=0) - BOX).max() < TOLERANCE_MM
    for view in ("iso", "front", "top", "right"):
        assert read_png_size(run / f"out/render_{view}.png") == (512, 512)

    stages = [p.stage.root for p in progress]
    # Progress is sent at most 4 a second (worker-protocol.md), so on a fast
    # machine later stages may be folded into the result: check the order of
    # what arrived, not that every stage arrived.
    from refab_workers.mesh.tasks import CLEAN_STAGES

    assert stages and stages[0] == "read"
    order = [CLEAN_STAGES.index(s) for s in stages]
    assert order == sorted(order), stages
    assert [p.fraction for p in progress] == sorted(p.fraction for p in progress)


def test_clean_scale_low_confidence_warns(tmp_path: Path, fixtures: Path) -> None:
    _, _, last = run_task(tmp_path, "mesh.clean_scale", CLEAN_PARAMS | {"renders": []},
                          {"mesh": fixtures / "box_scan.ply", "markers": fixtures / "markers_low.json"})
    assert last.type == "result", last
    assert last.data["scale"]["confidence"] == "low"
    assert [w.code.root for w in last.warnings] == ["low_scale_confidence"]


@pytest.mark.parametrize("markers, code", [("inconsistent", "scale_inconsistent"), ("too_few", "scale_card_not_found")])
def test_clean_scale_refuses_a_bad_scale(tmp_path: Path, fixtures: Path, markers: str, code: str) -> None:
    _, _, last = run_task(tmp_path, "mesh.clean_scale", CLEAN_PARAMS,
                          {"mesh": fixtures / "box_scan.ply", "markers": fixtures / f"markers_{markers}.json"})
    assert last.type == "error"
    assert (last.code.value, last.retryable, last.retry_on_cpu) == (code, False, False)


def test_clean_scale_refuses_an_unreadable_mesh(tmp_path: Path, fixtures: Path) -> None:
    bad = tmp_path / "bad.ply"
    bad.write_bytes(b"not a ply")
    _, _, last = run_task(tmp_path, "mesh.clean_scale", CLEAN_PARAMS,
                          {"mesh": bad, "markers": fixtures / "markers_high.json"})
    assert (last.type, last.code.value) == ("error", "input_invalid")
