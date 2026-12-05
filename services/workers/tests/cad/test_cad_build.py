"""The spec's examples, ``cad.build`` end to end in the worker process, and ``cad.inspect`` (P1-08).

``design-document.md``, "Examples": both build with their bounding boxes
and expected volumes. ``worker-protocol.md``, ``cad.build``: the stages,
the outputs (STEP, STL, 3MF, GLB, renders) and ``data`` with the key
dimensions; a mesh-only document is built without the kernel and has no STEP.
"""

from __future__ import annotations

import json
import math
import struct
import zipfile
from pathlib import Path

import manifold3d
import pytest
from cad_helpers import TARGET, build, doc, knob, l_bracket, run_build

from refab_workers.cad import kernel
from refab_workers.mesh import meshio, repair
from refab_workers.mesh.render import read_png_size

PI = math.pi


def l_bracket_volume(width=60.0, depth=40.0, height=40.0, t=5.0, hole=5.5, r=4.0) -> float:
    legs = width * depth * t + width * t * height - width * t * t
    return legs + width * r * r * (1 - PI / 4) - 4 * PI * (hole / 2) ** 2 * t


def knob_volume() -> float:
    revolved = PI * 15**2 * 12 + PI * 3 / 3 * (15**2 + 15 * 13 + 13**2)
    chamfer = 2 * PI * (15 - 0.6 / 3) * 0.6 * 0.6 / 2
    big, small, d = 15.0, 1.5, 15.8  # a groove's circle cuts the rim: the lens between them
    lens = (small**2 * math.acos((d * d + small**2 - big**2) / (2 * d * small))
            + big**2 * math.acos((d * d + big**2 - small**2) / (2 * d * big))
            - 0.5 * math.sqrt((-d + small + big) * (d + small - big) * (d - small + big) * (d + small + big)))
    flat = 1.6
    segment = 3.1**2 * math.acos(flat / 3.1) - flat * math.sqrt(3.1**2 - flat**2)
    d_shaft = PI * 3.1**2 - segment
    return revolved - chamfer - 24 * 9 * lens - 12 * d_shaft


def size(built) -> tuple[float, float, float]:
    return tuple(round(s, 6) for s in kernel._size(built.part))  # type: ignore[return-value]


def test_the_l_bracket_builds() -> None:
    built = build(l_bracket())
    assert size(built) == (60, 40, 40)
    assert built.part.volume == pytest.approx(l_bracket_volume(), rel=1e-9)
    assert built.solids == 1


def test_the_knob_builds() -> None:
    built = build(knob())
    assert size(built) == (30, 30, 15)
    assert built.part.volume == pytest.approx(knob_volume(), rel=1e-9)


def test_a_parameter_drives_the_part() -> None:
    d = l_bracket()
    d["parameters"]["width"]["value"] = 100
    d["parameters"]["thickness"]["value"] = 8
    built = build(d)
    assert size(built) == (100, 40, 40)
    assert built.part.volume == pytest.approx(l_bracket_volume(width=100, t=8), rel=1e-9)
    d = knob()
    d["parameters"]["grooves"]["value"] = 30
    assert build(d).part.volume < knob_volume()


def read_stl_triangles(path: Path) -> int:
    data = path.read_bytes()
    count = struct.unpack("<I", data[80:84])[0]
    assert len(data) == 84 + 50 * count
    return count


def test_cad_build_in_the_worker(tmp_path: Path) -> None:
    params = {"renders": ["iso", "front", "top", "right"], "render_px": 512, "target": TARGET}
    run, progress, last = run_build(tmp_path, l_bracket(), params)
    assert last.type == "result", last
    assert [p.stage.root for p in progress][0] == "check"
    assert {p.stage.root for p in progress} <= {"check", "build", "export", "render"}
    outputs = {o.name.root: o for o in last.outputs}
    assert sorted(outputs) == ["3mf", "glb", "render_front", "render_iso", "render_right", "render_top", "step", "stl"]
    assert outputs["step"].media_type == "model/step"
    assert (run / "out/part.step").read_text(errors="replace").startswith("ISO-10303-21;")
    assert read_stl_triangles(run / "out/part.stl") > 100
    with zipfile.ZipFile(run / "out/part.3mf") as z:
        assert "3D/3dmodel.model" in z.namelist()
    assert (run / "out/part.glb").read_bytes()[:4] == b"glTF"
    assert read_png_size(run / "out/render_iso.png") == (512, 512)
    stl = repair.tidy(meshio.read(run / "out/part.stl"))
    assert repair.is_watertight(stl)
    assert abs(repair.signed_volume(stl)) == pytest.approx(l_bracket_volume(), rel=2e-3)
    data = last.data
    assert data["bounding_box_mm"] == {"x": 60, "y": 40, "z": 40}
    assert data["volume_mm3"] == pytest.approx(l_bracket_volume(), abs=1e-3)
    assert (data["solids"], data["mesh_only"], data["fits_target"], data["pieces"]) == (1, False, True, [])
    dims = [(k["name"], k["value"], k["unit"]) for k in data["key_dimensions"]]
    assert dims == [("width", 60, "mm"), ("depth", 40, "mm"), ("height", 40, "mm"), ("thickness", 5, "mm"),
                    ("hole_d", 5.5, "mm"), ("size_x", 60, "mm"), ("size_y", 40, "mm"), ("size_z", 40, "mm")]


def test_fits_target_is_false_or_null(tmp_path: Path) -> None:
    d = l_bracket()
    d["parameters"]["width"]["value"] = 200
    small = dict(TARGET, build_volume_mm={"x": 150, "y": 150, "z": 150})
    _, _, last = run_build(tmp_path / "a", d, {"exports": ["stl"], "target": small})
    assert last.data["fits_target"] is False
    _, _, last = run_build(tmp_path / "b", d, {"exports": ["stl"], "target": None})
    assert "fits_target" not in last.data or last.data["fits_target"] is None


def test_a_kernel_failure_names_its_feature(tmp_path: Path) -> None:
    d = doc({"id": "base", "type": "box", "size": [20, 20, 20], "at": [0, 0, 0]},
            {"id": "big", "type": "fillet", "edges": {"kind": "any"}, "radius": 15})
    _, _, last = run_build(tmp_path, d)
    assert (last.type, last.code.value, last.retryable) == ("error", "geometry_failed", False)
    assert last.detail["errors"][0]["feature_id"] == "big"


def test_a_mesh_only_document_skips_the_kernel(tmp_path: Path) -> None:
    stl = tmp_path / "scan.stl"
    meshio.write_stl(repair.from_manifold(manifold3d.Manifold.sphere(10, 64)), stl)
    d = doc({"id": "scan", "type": "import", "reference": "s"},
            references=[{"id": "s", "kind": "mesh", "source": "design_scan"}])
    run, _, last = run_build(tmp_path / "run", d, references={"s": stl})
    assert last.type == "result", last
    assert sorted(o.name.root for o in last.outputs) == ["3mf", "glb", "render_iso", "stl"]  # no STEP
    assert last.data["mesh_only"] is True
    assert last.data["volume_mm3"] == pytest.approx(manifold3d.Manifold.sphere(10, 64).volume(), rel=1e-6)


def test_a_mesh_only_document_with_an_open_mesh_is_refused(tmp_path: Path) -> None:
    fixture = Path(__file__).resolve().parent.parent / "fixtures/mesh/open_cup.stl"
    d = doc({"id": "scan", "type": "import", "reference": "s"},
            references=[{"id": "s", "kind": "mesh", "source": "design_scan"}])
    _, _, last = run_build(tmp_path, d, references={"s": fixture})
    assert (last.type, last.code.value) == ("error", "reference_invalid")


def test_cad_inspect(tmp_path: Path) -> None:
    from build123d import Box, Cylinder, export_step

    step = tmp_path / "model.step"
    export_step(Box(40, 30, 20) - Cylinder(5, 20), step)
    run, _, last = run_build(tmp_path / "run", b"", {"renders": ["top"], "render_px": 512}, task="cad.inspect",
                             inputs={"model": step})
    assert last.type == "result", last
    assert sorted(o.name.root for o in last.outputs) == ["clean", "preview", "render_top"]
    data = last.data
    assert data["bounding_box_mm"] == {"x": 40, "y": 30, "z": 20}
    assert data["volume_mm3"] == pytest.approx(24000 - PI * 25 * 20, rel=1e-6)
    assert (data["solids"], data["watertight"], data["units_suspect"]) == (1, True, False)


def test_cad_inspect_refuses_a_file_that_is_not_step(tmp_path: Path) -> None:
    bad = tmp_path / "model.step"
    bad.write_text("not a step file")
    _, _, last = run_build(tmp_path / "run", b"", {"renders": [], "render_px": 512}, task="cad.inspect",
                           inputs={"model": bad})
    assert (last.type, last.code.value) == ("error", "input_invalid")


def test_the_document_is_never_echoed_into_the_outputs(tmp_path: Path) -> None:
    d = l_bracket()
    d["name"] = "zz-name-marker"
    d["description"] = "zz-description-marker"
    run, _, last = run_build(tmp_path, d, {"exports": ["step", "3mf"]})
    assert last.type == "result"
    for path in (run / "out").iterdir():
        blob = path.read_bytes()
        if path.suffix == ".3mf":
            with zipfile.ZipFile(path) as z:
                blob = b"".join(z.read(n) for n in z.namelist())
        assert b"zz-" not in blob, path.name
    assert "zz-" not in json.dumps(last.data)
