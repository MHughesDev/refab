"""``mesh.measure`` (``measure_model``) and ``mesh.prepare`` (P1-07): measurements
match known dimensions; an uploaded model is repaired and measured."""

from __future__ import annotations

import io
import zipfile
from pathlib import Path

import manifold3d as mf
import numpy as np
import pytest
from conftest import run_task

from refab_workers.mesh import measuring, meshio, repair
from refab_workers.mesh.meshio import Mesh
from refab_workers.protocol import models

# A 60 × 40 × 20 mm plate with a 16 mm hole through it at (20, 20) and a
# 10 × 10 mm square pocket 8 mm deep from the top at (40..50, 15..25).
HOLE_D = 16.0


def plate() -> Mesh:
    body = mf.Manifold.cube([60.0, 40.0, 20.0])
    hole = mf.Manifold.cylinder(30.0, HOLE_D / 2, HOLE_D / 2, 128).translate([20.0, 20.0, -5.0])
    pocket = mf.Manifold.cube([10.0, 10.0, 10.0]).translate([40.0, 15.0, 12.0])
    return repair.from_manifold(body - hole - pocket)


PLATE_VOLUME = 60 * 40 * 20 - np.pi * (HOLE_D / 2) ** 2 * 20 - 10 * 10 * 8


def m(item: dict) -> models.WorkerMeasurement:
    return models.WorkerMeasurement.model_validate(item)


def test_measurements_match_known_dimensions() -> None:
    mesh = plate()
    box, vol, cut, wall, pocket_floor, miss = measuring.measure(mesh, [
        m({"kind": "bounding_box"}),
        m({"kind": "volume"}),
        m({"kind": "section", "axis": "Z", "offset": 5.0}),
        m({"kind": "thickness", "point": [45.0, 20.0, 50.0], "direction": "-Z"}),
        m({"kind": "thickness", "point": [5.0, 20.0, 50.0], "direction": "-Z"}),
        m({"kind": "thickness", "point": [200.0, 200.0, 200.0], "direction": "-Z"}),
    ])
    assert box == {"kind": "bounding_box", "min": [0, 0, 0], "max": [60, 40, 20], "size": [60, 40, 20]}
    # A 128-sided hole is a little smaller than the circle.
    assert vol["volume_mm3"] == pytest.approx(PLATE_VOLUME, rel=1e-3)

    assert cut["area_mm2"] == pytest.approx(60 * 40 - np.pi * (HOLE_D / 2) ** 2, rel=1e-3)
    outline, circle = cut["loops"]
    assert outline["shape"] == "outline"
    assert outline["size"] == [60, 40, 0]
    assert outline["center"] == [30, 20, 5]
    assert outline["perimeter_mm"] == pytest.approx(200)
    assert circle["shape"] == "circle"
    assert circle["diameter"] == pytest.approx(HOLE_D, abs=0.01)
    assert circle["center"] == pytest.approx([20, 20, 5], abs=1e-3)
    assert circle["perimeter_mm"] == pytest.approx(np.pi * HOLE_D, rel=1e-3)

    assert wall["thickness_mm"] == pytest.approx(12.0)  # under the pocket
    assert pocket_floor["thickness_mm"] == pytest.approx(20.0)
    assert miss["thickness_mm"] is None


def test_section_through_the_pocket_has_a_square_loop() -> None:
    cut = measuring.section(plate(), "Z", 15.0)
    shapes = sorted(loop["shape"] for loop in cut["loops"])
    assert shapes == ["circle", "outline", "outline"]
    square = min(cut["loops"], key=lambda loop: loop["perimeter_mm"] if loop["shape"] == "outline" else 1e9)
    assert square["size"] == [10, 10, 0]
    assert cut["area_mm2"] == pytest.approx(60 * 40 - np.pi * (HOLE_D / 2) ** 2 - 100, rel=1e-3)


def test_section_across_x_and_y() -> None:
    x_cut = measuring.section(plate(), "X", 20.0)  # through the hole's axis
    assert x_cut["area_mm2"] == pytest.approx((40 - HOLE_D) * 20, rel=2e-3)
    assert len(x_cut["loops"]) == 2
    y_cut = measuring.section(plate(), "Y", 2.0)
    assert y_cut["area_mm2"] == pytest.approx(60 * 20, rel=1e-6)
    assert measuring.section(plate(), "Z", 50.0)["loops"] == []


def test_thickness_along_each_axis() -> None:
    mesh = plate()
    assert measuring.thickness(mesh, [-10.0, 5.0, 10.0], "+X")["thickness_mm"] == pytest.approx(60.0)
    assert measuring.thickness(mesh, [-10.0, 20.0, 10.0], "+X")["thickness_mm"] == pytest.approx(20.0 - HOLE_D / 2, abs=0.01)
    assert measuring.thickness(mesh, [5.0, 99.0, 10.0], "-Y")["thickness_mm"] == pytest.approx(40.0)


def test_a_box_section_is_not_taken_for_a_circle() -> None:
    cube = repair.from_manifold(mf.Manifold.cube([10.0, 10.0, 10.0]))
    [loop] = measuring.section(cube, "Z", 5.0)["loops"]
    assert loop["shape"] == "outline"


def test_measure_task_in_the_worker(tmp_path: Path) -> None:
    stl = tmp_path / "plate.stl"
    meshio.write_stl(plate(), stl)
    params = {"measurements": [
        {"kind": "bounding_box"}, {"kind": "volume"},
        {"kind": "section", "axis": "Z", "offset": 5.0},
        {"kind": "thickness", "point": [45.0, 20.0, 50.0], "direction": "-Z"},
    ]}
    _, _, last = run_task(tmp_path, "mesh.measure", params, {"mesh": stl})
    assert last.type == "result", last
    data = models.WorkerMeasureData.model_validate(last.data)
    box, vol, cut, wall = (r.root for r in data.results)
    assert box.size == pytest.approx([60, 40, 20], abs=1e-3)
    assert vol.volume_mm3 == pytest.approx(PLATE_VOLUME, rel=1e-3)
    assert [loop.shape.value for loop in cut.loops] == ["outline", "circle"]
    assert cut.loops[1].diameter == pytest.approx(HOLE_D, abs=0.01)
    assert wall.thickness_mm == pytest.approx(12.0, abs=1e-3)
    assert last.outputs == []


# ------------------------------------------------------------ mesh.prepare


PREPARE_PARAMS = {"renders": ["iso"], "render_px": 512}


def test_prepare_repairs_and_measures_an_uploaded_model(tmp_path: Path, fixtures: Path) -> None:
    run, _, last = run_task(tmp_path, "mesh.prepare", PREPARE_PARAMS, {"model": fixtures / "open_cup.stl"})
    assert last.type == "result", last
    data = models.WorkerInspectData.model_validate(last.data)
    assert data.watertight
    assert (data.bounding_box_mm.x, data.bounding_box_mm.y, data.bounding_box_mm.z) == pytest.approx((40, 40, 30), abs=0.01)
    assert not data.units_suspect
    assert {o.name.root for o in last.outputs} == {"clean", "cad_mesh", "preview", "render_iso"}
    assert repair.is_watertight(repair.tidy(meshio.read(run / "out/clean.stl")))


def test_prepare_flags_a_model_in_inches(tmp_path: Path) -> None:
    tiny = tmp_path / "inches.obj"
    box = repair.from_manifold(mf.Manifold.cube([1.5, 1.0, 0.5]))
    tiny.write_text("".join(f"v {x} {y} {z}\n" for x, y, z in box.vertices)
                    + "".join(f"f {a + 1} {b + 1} {c + 1}\n" for a, b, c in box.faces))
    _, _, last = run_task(tmp_path, "mesh.prepare", PREPARE_PARAMS | {"renders": []}, {"model": tiny})
    assert last.type == "result", last
    assert last.data["units_suspect"] is True
    assert last.data["volume_mm3"] == pytest.approx(0.75)


def three_mf(mesh: Mesh, transform: str = "1 0 0 0 1 0 0 0 1 10 20 0") -> bytes:
    ns = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
    verts = "".join(f'<vertex x="{x}" y="{y}" z="{z}"/>' for x, y, z in mesh.vertices)
    tris = "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in mesh.faces)
    model = (f'<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="{ns}"><resources>'
             f'<object id="1" type="model"><mesh><vertices>{verts}</vertices><triangles>{tris}</triangles></mesh></object>'
             f'<object id="2" type="model"><components><component objectid="1"/></components></object>'
             f'</resources><build><item objectid="2" transform="{transform}"/></build></model>')
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("3D/3dmodel.model", model)
    return buf.getvalue()


def test_3mf_with_components_and_a_transform_is_read(tmp_path: Path) -> None:
    path = tmp_path / "part.3mf"
    path.write_bytes(three_mf(repair.from_manifold(mf.Manifold.cube([30.0, 20.0, 10.0]))))
    mesh = meshio.read(path)
    assert mesh.face_count == 12
    assert mesh.vertices.min(axis=0) == pytest.approx([10, 20, 0])
    assert mesh.vertices.max(axis=0) == pytest.approx([40, 40, 10])


@pytest.mark.parametrize("content, suffix", [(b"solid nothing\n", ".stl"), (b"PK\x03\x04broken", ".3mf"),
                                             (b"\x00" * 10, ".ply")])
def test_unreadable_models_are_refused(tmp_path: Path, content: bytes, suffix: str) -> None:
    path = tmp_path / f"bad{suffix}"
    path.write_bytes(content)
    with pytest.raises(meshio.MeshReadError):
        mesh = meshio.read(path)
        if mesh.face_count == 0:
            raise meshio.MeshReadError("empty")


def test_stl_round_trip(tmp_path: Path) -> None:
    mesh = plate()
    meshio.write_stl(mesh, tmp_path / "p.stl")
    back = repair.tidy(meshio.read(tmp_path / "p.stl"))
    assert back.face_count == mesh.face_count
    assert repair.is_watertight(back)
