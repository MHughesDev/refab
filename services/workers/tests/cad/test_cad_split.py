"""Splitting a part larger than the target printer, with joints (P1-08, ADR-0033).

``design-document.md``, "Split": ``auto`` chooses cuts so each piece fits
the build volume less a 5 mm margin, turned by multiples of 90°; joints sit
inside each cut face; each piece is turned to print. ``split_impossible``
and ``split_no_target`` are refused with ``detail.errors``.
"""

from __future__ import annotations

import json
import math
from pathlib import Path
from typing import Any

import manifold3d
import numpy as np
import pytest
from cad_helpers import TARGET, build, doc, l_bracket, run_build, target

from refab_workers.cad import kernel, split
from refab_workers.cad.check import check
from refab_workers.cad.errors import KernelError
from refab_workers.mesh import meshio, repair

PI = math.pi
POLYGON = (split.SEGMENTS / 2) * math.sin(2 * PI / split.SEGMENTS) / PI  # a 48-gon's area / its circle's


def long_bracket(kind: str = "pin", **joint: Any) -> dict[str, Any]:
    """The L-bracket 300 mm wide with 15 mm legs, so a joint fits inside each leg."""
    d = l_bracket()
    d["parameters"]["width"].update(value=300, max=300)
    d["parameters"]["thickness"]["value"] = 15
    d["split"] = {"mode": "auto", "joint": {"kind": kind, **joint}}
    return d


def split_of(document: dict[str, Any], tgt=None) -> split.Split:
    checked = check(json.dumps(document))
    mesh = kernel.tessellate(build(document).part)
    return split.split_part(mesh, document["split"], checked.params, tgt)


def jointed(document: dict[str, Any], tgt=None) -> tuple[list[Any], list[Any], list[tuple[int, float]], Any]:
    """The pieces with their joints, before they are turned to print (to measure them)."""
    checked = check(json.dumps(document))
    m = repair.to_manifold(kernel.tessellate(build(document).part))
    volume = (tgt.build_volume_mm.x, tgt.build_volume_mm.y, tgt.build_volume_mm.z) if tgt else None
    cuts = split.plan_auto(m, volume, lambda: None) if document["split"]["mode"] == "auto" else \
        split.plan_planes(document["split"]["planes"], checked.params)
    pieces = split.cut(m, cuts, lambda: None)
    joint = split.joint_of(document["split"], checked.params, tgt)
    with_joints, dowels, missing = split.add_joints(pieces, cuts, joint, lambda: None)
    assert missing == 0
    return pieces, with_joints, cuts, dowels


def area_at_x(m: Any, x: float) -> float:
    return split.section_area(m, 0, x)


def test_split_parts_each_fit_the_build_volume() -> None:
    tgt = target(220, 220, 250, clearance=0.2)
    result = split_of(long_bracket("pin", diameter=3, length=8, count=2), tgt)
    assert [p.kind for p in result.pieces] == ["part", "part"]
    usable = (215, 215, 245)
    for piece in result.pieces:
        assert piece.fits is True
        assert split.fits(piece.size, usable)  # with the 5 mm margin
        assert piece.mesh.vertices.min(axis=0).tolist() == [0, 0, 0]  # turned to print, at the origin
        assert repair.is_watertight(repair.tidy(piece.mesh))
    assert result.warnings == []

    # Pins on one face, holes larger by the clearance on the other.
    before, after, cuts, _ = jointed(long_bracket("pin", diameter=3, length=8, count=2), tgt)
    [(axis, c)] = cuts
    assert axis == 0 and 55 <= c <= 245
    below = next(i for i, p in enumerate(after) if p.bounding_box()[0] < c - 1)
    above = 1 - below
    lo_b, hi_b = after[below].bounding_box()[:3], after[below].bounding_box()[3:]
    assert hi_b[0] == pytest.approx(c + 8, abs=1e-6)  # the pins stand out of the cut face by their length
    x = c + 4
    pins = area_at_x(after[below], x)
    assert pins == pytest.approx(2 * PI * 1.5**2 * POLYGON, rel=1e-3)
    holes = area_at_x(before[above], x) - area_at_x(after[above], x)
    assert holes == pytest.approx(2 * PI * 1.6**2 * POLYGON, rel=1e-3)
    assert math.sqrt(holes / pins) * 3 - 3 == pytest.approx(0.2, abs=1e-3)  # diameters differ by the clearance
    # The holes are as deep as the pin plus 0.5 mm.
    assert area_at_x(before[above], c + 8.4) - area_at_x(after[above], c + 8.4) == pytest.approx(holes, rel=1e-3)
    assert area_at_x(before[above], c + 8.6) == pytest.approx(area_at_x(after[above], c + 8.6), rel=1e-6)
    # Each joint sits at least twice its diameter inside the cut face.
    section = split._to_z(before[below], 0).slice(c - split.EPS)
    for u, v in split.pin_positions(section, 3, 2):
        probe = manifold3d.CrossSection.circle(2 * 3, 64).translate((u, v))
        assert (probe - section).area() == pytest.approx(0, abs=1e-6)


def test_split_in_the_worker(tmp_path: Path) -> None:
    d = long_bracket("pin", diameter=3)
    run, progress, last = run_build(tmp_path, d, {"exports": ["stl"], "target": TARGET})
    assert last.type == "result", last
    assert "split" in [p.stage.root for p in progress] or len(progress) < 5
    names = sorted(o.name.root for o in last.outputs)
    assert names == ["piece_1", "piece_2", "plate", "render_iso", "stl"]
    pieces = last.data["pieces"]
    assert [(p["index"], p["kind"], p["fits_target"]) for p in pieces] == [(1, "part", True), (2, "part", True)]
    assert last.data["fits_target"] is False
    for p in pieces:
        mesh = meshio.read(run / f"out/piece_{p['index']}.stl")
        extent = mesh.vertices.max(axis=0) - mesh.vertices.min(axis=0)
        assert [round(float(e), 3) for e in extent] == [round(p["bounding_box_mm"][k], 3) for k in "xyz"]
    plate = meshio.read(run / "out/plate.3mf")
    assert len(plate.faces) == sum(len(meshio.read(run / f"out/piece_{i}.stl").faces) for i in (1, 2))


def test_dowels_are_one_more_piece() -> None:
    tgt = target()
    result = split_of(long_bracket("dowel", diameter=4, length=10, count=2), tgt)
    assert [p.kind for p in result.pieces] == ["part", "part", "dowels"]
    dowels = result.pieces[-1]
    assert abs(repair.signed_volume(dowels.mesh)) == pytest.approx(2 * PI * 4 * 10 * POLYGON, rel=1e-3)
    before, after, cuts, made = jointed(long_bracket("dowel", diameter=4, length=10, count=2), tgt)
    [(_, c)] = cuts
    assert len(made) == 2
    for i in range(2):
        # Holes on both faces, the dowel's diameter plus the clearance, length / 2 + 0.5 deep.
        x = c - 3 if before[i].bounding_box()[0] < c - 1 else c + 3
        assert area_at_x(before[i], x) - area_at_x(after[i], x) == pytest.approx(2 * PI * 2.1**2 * POLYGON, rel=1e-3)
        x = c - 5.6 if before[i].bounding_box()[0] < c - 1 else c + 5.6
        assert area_at_x(before[i], x) == pytest.approx(area_at_x(after[i], x), rel=1e-9)


def test_a_dovetail_key_and_its_socket() -> None:
    tgt = target()
    d = long_bracket("dovetail", diameter=3, length=6, clearance=0.3)
    before, after, cuts, _ = jointed(d, tgt)
    [(_, c)] = cuts
    below = next(i for i, p in enumerate(after) if p.bounding_box()[0] < c - 1)
    above = 1 - below
    tail = after[below].volume() - before[below].volume()
    socket = before[above].volume() - after[above].volume()
    assert tail > 0
    assert socket > tail  # the socket is larger by the clearance
    # The tail flares away from the cut face: wider further in.
    near = area_at_x(after[below], c + 0.5)
    far = area_at_x(after[below], c + 2.5)
    assert far > near > 0
    assert len(split_of(d, tgt).pieces) == 2


def test_no_joint_leaves_flat_faces() -> None:
    tgt = target()
    before, after, _, _ = jointed(long_bracket("none"), tgt)
    assert [p.volume() for p in after] == [p.volume() for p in before]
    total = sum(p.volume() for p in after)
    assert total == pytest.approx(build(long_bracket("none")).part.volume, rel=2e-3)


def test_a_joint_that_does_not_fit_is_left_out_with_a_warning() -> None:
    d = l_bracket()  # 5 mm legs: no 5 mm pin fits 10 mm inside them
    d["parameters"]["width"].update(value=300, max=300)
    d["split"] = {"mode": "auto", "joint": {"kind": "pin"}}
    result = split_of(d, target())
    assert len(result.pieces) == 2
    assert [w[0] for w in result.warnings] == ["joint_not_placed"]


def test_a_planes_split_cuts_where_it_is_told() -> None:
    d = l_bracket()
    d["split"] = {"mode": "planes", "planes": [{"base": "YZ", "offset": 30}, {"base": "XZ", "offset": -20}],
                  "joint": {"kind": "none"}}
    result = split_of(d, None)
    # x = 30 halves it; y = 20 (XZ's normal is -Y) cuts the base leg only: 4 pieces.
    assert len(result.pieces) == 4
    assert all(p.fits is None for p in result.pieces)
    assert result.warnings == []
    sizes = sorted(sorted(round(s, 3) for s in p.size) for p in result.pieces)
    assert sizes == [[5, 20, 30], [5, 20, 30], [20, 30, 40], [20, 30, 40]]


def test_a_planes_split_warns_of_a_piece_too_large() -> None:
    d = l_bracket()
    d["split"] = {"mode": "planes", "planes": [{"base": "YZ", "offset": 10}], "joint": {"kind": "none"}}
    result = split_of(d, target(45, 45, 45))
    assert [p.fits for p in result.pieces] == [True, False] or [p.fits for p in result.pieces] == [False, True]
    assert [w[0] for w in result.warnings] == ["piece_too_large"]


def test_auto_prefers_the_smaller_cross_section() -> None:
    # A dumbbell: two 60 mm blocks joined by a thin bar; the cut goes through the bar.
    d = doc({"id": "a", "type": "box", "size": [60, 60, 60], "at": [0, 0, 0]},
            {"id": "bar", "type": "box", "size": [80, 10, 10], "at": [60, 25, 25]},
            {"id": "b", "type": "box", "size": [60, 60, 60], "at": [140, 0, 0]},
            split={"mode": "auto", "joint": {"kind": "none"}})
    m = repair.to_manifold(kernel.tessellate(build(d).part))
    [(axis, c)] = split.plan_auto(m, (150, 150, 150), lambda: None)
    assert axis == 0 and 60 < c < 140


def test_split_impossible(tmp_path: Path) -> None:
    d = doc({"id": "a", "type": "box", "size": [900, 20, 20], "at": [0, 0, 0]},
            split={"mode": "auto", "joint": {"kind": "none"}})
    with pytest.raises(KernelError) as e:
        split_of(d, target(50, 50, 50))
    assert (e.value.error.code.value, e.value.error.path) == ("split_impossible", "/split")
    small = dict(TARGET, build_volume_mm={"x": 50, "y": 50, "z": 50})
    _, _, last = run_build(tmp_path, d, {"exports": ["stl"], "target": small})
    assert (last.type, last.code.value) == ("error", "geometry_failed")
    assert last.detail["errors"][0]["code"] == "split_impossible"


def test_split_no_target(tmp_path: Path) -> None:
    d = long_bracket("pin", diameter=3)
    with pytest.raises(KernelError) as e:
        split_of(d, None)
    assert e.value.error.code.value == "split_no_target"
    _, _, last = run_build(tmp_path, d, {"exports": ["stl"], "target": None})
    assert last.type == "error"
    assert last.detail["errors"][0]["code"] == "split_no_target"


def test_a_split_on_the_mesh_path(tmp_path: Path) -> None:
    stl = tmp_path / "scan.stl"
    meshio.write_stl(repair.from_manifold(manifold3d.Manifold.cube((300, 40, 40))), stl)
    d = doc({"id": "scan", "type": "import", "reference": "s"},
            references=[{"id": "s", "kind": "mesh", "source": "design_scan"}],
            split={"mode": "auto", "joint": {"kind": "pin"}})
    _, _, last = run_build(tmp_path / "run", d, {"exports": ["stl"], "target": TARGET}, references={"s": stl})
    assert last.type == "result", last
    assert last.data["mesh_only"] is True
    assert [p["fits_target"] for p in last.data["pieces"]] == [True, True]
    assert last.warnings == []


def test_pieces_lie_on_a_cut_face_without_pins() -> None:
    result = split_of(long_bracket("pin", diameter=3), target())
    areas = sorted(split._flat_area(p.mesh, 2, -1) for p in result.pieces)
    section = 40 * 15 + 15 * 40 - 15 * 15 + 16 * (1 - PI / 4)  # the L and its inner fillet
    holes = 2 * PI * 1.6**2 * POLYGON
    # The piece with the holes lies on its cut face; the one with the pins on its largest flat face.
    assert areas[0] == pytest.approx(section - holes, rel=1e-3)
    assert areas[1] > 5 * section  # a long leg's outer face
