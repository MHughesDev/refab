"""Every feature ``type``, sketch ``shape`` and selector filter builds as specified (P1-08).

``design-document.md``, "Sketches", "Features" and "Checking and refusal"
(the kernel stage). Volumes are checked against their closed forms; Open
CASCADE computes them from the exact B-rep, so the tolerance is tight.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import manifold3d
import numpy as np
import pytest
from cad_helpers import box, build, doc, kernel_refusal, l_bracket

from refab_workers.cad import kernel
from refab_workers.mesh import meshio, repair

REL = 1e-6
PI = math.pi
FIXTURES = Path(__file__).resolve().parent.parent / "fixtures" / "mesh"


def volume(document: dict[str, Any], references: dict[str, Path] | None = None) -> float:
    return build(document, references).part.volume


def bbox(document: dict[str, Any], references: dict[str, Path] | None = None) -> tuple[list[float], list[float]]:
    b = build(document, references).part.bounding_box(optimal=True)
    return [round(b.min.X, 4), round(b.min.Y, 4), round(b.min.Z, 4)], [round(b.max.X, 4), round(b.max.Y, 4), round(b.max.Z, 4)]


def sketch(sid: str, base: str, *shapes: dict[str, Any], offset: float | None = None) -> dict[str, Any]:
    plane: dict[str, Any] = {"base": base}
    if offset is not None:
        plane["offset"] = offset
    return {"id": sid, "plane": plane, "shapes": list(shapes)}


def rect(cx: float, cy: float, w: float, h: float, **extra: Any) -> dict[str, Any]:
    return {"shape": "rectangle", "center": [cx, cy], "width": w, "height": h, **extra}


def extrude(sid: str, distance: float, fid: str = "e", **extra: Any) -> dict[str, Any]:
    return {"id": fid, "type": "extrude", "sketch": sid, "distance": distance, **extra}


# ------------------------------------------------------------ solids


@pytest.mark.parametrize(
    ("anchor", "low"),
    [(None, [1, 2, 3]), ("min", [1, 2, 3]), ("center", [-4, -3, -2]), ("bottom_center", [-4, -3, 3])],
)
def test_box_anchors(anchor: str | None, low: list[float]) -> None:
    extra = {"anchor": anchor} if anchor else {}
    lo, hi = bbox(doc(box(size=(10, 10, 10), at=(1, 2, 3), **extra)))
    assert lo == low
    assert hi == [x + 10 for x in low]


@pytest.mark.parametrize(("axis", "high"), [("X", [12, 3, 3]), ("Y", [3, 12, 3]), ("Z", [3, 3, 12]), (None, [3, 3, 12])])
def test_cylinder_grows_along_its_axis(axis: str | None, high: list[float]) -> None:
    f = {"id": "c", "type": "cylinder", "diameter": 6, "height": 12, "at": [0, 0, 0]}
    if axis:
        f["axis"] = axis
    d = doc(f)
    lo, hi = bbox(d)
    assert hi == high
    assert lo == [0 if h == 12 else -3 for h in high]
    assert volume(d) == pytest.approx(PI * 9 * 12, rel=REL)


def test_cone_with_a_point() -> None:
    d = doc({"id": "c", "type": "cone", "bottom_diameter": 10, "top_diameter": 0, "height": 9, "at": [0, 0, 1],
             "axis": "Z"})
    assert volume(d) == pytest.approx(PI * 25 * 9 / 3, rel=REL)
    assert bbox(d) == ([-5, -5, 1], [5, 5, 10])
    frustum = doc({"id": "c", "type": "cone", "bottom_diameter": 10, "top_diameter": 4, "height": 6, "at": [0, 0, 0]})
    assert volume(frustum) == pytest.approx(PI * 6 / 3 * (25 + 10 + 4), rel=REL)


def test_sphere() -> None:
    d = doc({"id": "s", "type": "sphere", "diameter": 10, "at": [1, 2, 3]})
    assert volume(d) == pytest.approx(4 / 3 * PI * 125, rel=1e-5)
    assert bbox(d) == ([-4, -3, -2], [6, 7, 8])


# ------------------------------------------------------------ sketch planes and extrude


def test_the_sketch_planes_match_the_spec_table() -> None:
    from build123d import Plane

    for base, (u, normal) in kernel.PLANES.items():
        ours = Plane(origin=(0, 0, 0), x_dir=u, z_dir=normal)
        theirs = {"XY": Plane.XY, "XZ": Plane.XZ, "YZ": Plane.YZ}[base]
        assert (ours.x_dir - theirs.x_dir).length < 1e-12
        assert (ours.y_dir - theirs.y_dir).length < 1e-12
        assert (ours.z_dir - theirs.z_dir).length < 1e-12
    # The spec's table: XY (U +X, V +Y, N +Z), XZ (U +X, V +Z, N -Y), YZ (U +Y, V +Z, N +X).
    assert [tuple(Plane.XZ.y_dir), tuple(Plane.YZ.y_dir)] == [(0, 0, 1), (0, 0, 1)]


@pytest.mark.parametrize(
    ("base", "direction", "low", "high"),
    [
        ("XY", "normal", [8, -1, 5], [12, 1, 8]),
        ("XY", "reverse", [8, -1, 2], [12, 1, 5]),
        ("XY", "both", [8, -1, 3.5], [12, 1, 6.5]),
        ("XZ", "normal", [8, -8, -1], [12, -5, 1]),
        ("XZ", "reverse", [8, -5, -1], [12, -2, 1]),
        ("YZ", "normal", [5, 8, -1], [8, 12, 1]),
        ("YZ", "both", [3.5, 8, -1], [6.5, 12, 1]),
    ],
)
def test_extrude_on_each_plane(base: str, direction: str, low: list[float], high: list[float]) -> None:
    s = sketch("s", base, rect(10, 0, 4, 2), offset=5)
    d = doc(extrude("s", 3, direction=direction), sketches=[s])
    assert bbox(d) == (low, high)
    assert volume(d) == pytest.approx(4 * 2 * 3, rel=REL)


def test_revolve_about_v_and_u() -> None:
    ring = sketch("s", "XZ", rect(12, 2, 4, 4))
    full = doc({"id": "r", "type": "revolve", "sketch": "s", "axis": "v"}, sketches=[ring])
    assert volume(full) == pytest.approx(PI * (14**2 - 10**2) * 4, rel=REL)
    quarter = doc({"id": "r", "type": "revolve", "sketch": "s", "axis": "v", "angle": 90}, sketches=[ring])
    assert volume(quarter) == pytest.approx(PI * (14**2 - 10**2) * 4 / 4, rel=REL)
    about_u = doc({"id": "r", "type": "revolve", "sketch": "s", "axis": "u"},
                  sketches=[sketch("s", "XY", rect(0, 5, 2, 2))])
    # About the X axis: a ring of radii 4 to 6, 2 wide.
    assert volume(about_u) == pytest.approx(PI * (36 - 16) * 2, rel=REL)


def test_a_profile_that_crosses_its_axis_fails() -> None:
    d = doc({"id": "r", "type": "revolve", "sketch": "s", "axis": "v"}, sketches=[sketch("s", "XZ", rect(0, 2, 4, 4))])
    e = kernel_refusal(d)
    assert (e.code.value, e.path, e.feature_id.root) == ("geometry_failed", "/features/0/axis", "r")


# ------------------------------------------------------------ shapes


@pytest.mark.parametrize(
    ("shape", "area"),
    [
        (rect(0, 0, 10, 6), 60.0),
        (rect(0, 0, 10, 6, angle=30, corner_radius=2), 60.0 - (4 - PI) * 4),
        ({"shape": "circle", "center": [3, 3], "diameter": 8}, PI * 16),
        ({"shape": "slot", "center": [0, 0], "length": 10, "width": 4, "angle": 45}, 40 + PI * 4),
        ({"shape": "regular_polygon", "center": [0, 0], "sides": 6, "diameter": 10}, 6 / 2 * 25 * math.sin(2 * PI / 6)),
        ({"shape": "polygon", "points": [[0, 0], [10, 0], [10, 4], [4, 4], [4, 10], [0, 10]]}, 64.0),
    ],
    ids=["rectangle", "rounded_rectangle", "circle", "slot", "regular_polygon", "polygon"],
)
def test_each_shape(shape: dict[str, Any], area: float) -> None:
    d = doc(extrude("s", 10), sketches=[sketch("s", "XY", shape)])
    assert volume(d) == pytest.approx(area * 10, rel=1e-6)


def test_a_shape_turns_about_its_centre() -> None:
    d = doc(extrude("s", 1), sketches=[sketch("s", "XY", rect(5, 5, 10, 2, angle=90))])
    assert bbox(d) == ([4, 0, 0], [6, 10, 1])


def test_shapes_subtract_in_order() -> None:
    washer = sketch("s", "XY", {"shape": "circle", "center": [0, 0], "diameter": 10},
                    {"shape": "circle", "center": [0, 0], "diameter": 4, "op": "subtract"})
    assert volume(doc(extrude("s", 2), sketches=[washer])) == pytest.approx(PI * (25 - 4) * 2, rel=REL)


def test_a_self_intersecting_polygon_fails() -> None:
    bow = {"shape": "polygon", "points": [[0, 0], [10, 10], [10, 0], [0, 10]]}
    e = kernel_refusal(doc(extrude("s", 2), sketches=[sketch("s", "XY", bow)]))
    assert (e.code.value, e.path) == ("geometry_failed", "/sketches/0/shapes/0")


def test_a_sketch_that_starts_with_a_subtraction_fails() -> None:
    s = sketch("s", "XY", {"shape": "circle", "center": [0, 0], "diameter": 4, "op": "subtract"})
    assert kernel_refusal(doc(extrude("s", 2), sketches=[s])).code.value == "geometry_failed"


# ------------------------------------------------------------ import


def _cube_stl(path: Path, size: float = 10.0) -> Path:
    m = manifold3d.Manifold.cube((size, size, size))
    meshio.write_stl(repair.from_manifold(m), path)
    return path


def test_import_a_step_reference(tmp_path: Path) -> None:
    from build123d import Box, export_step

    step = tmp_path / "ref.step"
    export_step(Box(10, 20, 30), step)
    d = doc({"id": "i", "type": "import", "reference": "r"},
            box("cut", size=(5, 5, 50), at=(-5, -10, -25), mode="cut"),
            references=[{"id": "r", "kind": "step", "source": "design_model"}])
    assert volume(d, {"r": step}) == pytest.approx(6000 - 25 * 30, rel=REL)


def test_import_a_mesh_reference_into_the_kernel(tmp_path: Path) -> None:
    stl = _cube_stl(tmp_path / "ref.stl")
    d = doc({"id": "i", "type": "import", "reference": "r"},
            {"id": "h", "type": "hole", "positions": [[5, 5, 10]], "axis": "-Z", "diameter": 4, "depth": "through"},
            references=[{"id": "r", "kind": "mesh", "source": "design_scan"}])
    assert volume(d, {"r": stl}) == pytest.approx(1000 - PI * 4 * 10, rel=1e-3)


def test_an_open_mesh_reference_is_invalid() -> None:
    d = doc({"id": "i", "type": "import", "reference": "r"}, box("b", at=(0, 0, 0)),
            references=[{"id": "r", "kind": "mesh", "source": "design_scan"}])
    e = kernel_refusal(d, {"r": FIXTURES / "open_cup.stl"})
    assert (e.code.value, e.path) == ("reference_invalid", "/features/0/reference")


def test_a_missing_reference_file_is_invalid() -> None:
    d = doc({"id": "i", "type": "import", "reference": "r"}, box(),
            references=[{"id": "r", "kind": "step", "source": "design_model"}])
    assert kernel_refusal(d).code.value == "reference_invalid"


# ------------------------------------------------------------ holes


def hole(**extra: Any) -> dict[str, Any]:
    return {"id": "h", "type": "hole", "positions": [[10, 10, 20]], "axis": "-Z", "diameter": 3, **extra}


@pytest.mark.parametrize(
    ("extra", "removed"),
    [
        ({"depth": 5}, PI * 2.25 * 5),
        ({"depth": "through"}, PI * 2.25 * 20),
        ({"depth": "through", "counterbore": {"diameter": 6, "depth": 3}}, PI * 9 * 3 + PI * 2.25 * 17),
        ({"depth": "through", "countersink": {"diameter": 6, "angle": 90}},
         PI * 1.5 / 3 * (9 + 4.5 + 2.25) + PI * 2.25 * 18.5),
    ],
    ids=["blind", "through", "counterbore", "countersink"],
)
def test_holes(extra: dict[str, Any], removed: float) -> None:
    assert volume(doc(box(), hole(**extra))) == pytest.approx(8000 - removed, rel=1e-6)


def test_a_hole_drills_along_its_axis_from_each_position() -> None:
    h = {"id": "h", "type": "hole", "positions": [[0, 5, 5], [0, 15, 15]], "axis": "+X", "diameter": 2, "depth": 4}
    assert volume(doc(box(), h)) == pytest.approx(8000 - 2 * PI * 4, rel=1e-6)


# ------------------------------------------------------------ edges and faces


def test_fillet_vertical_edges() -> None:
    f = {"id": "f", "type": "fillet", "edges": {"kind": "line", "parallel_to": "Z"}, "radius": 2}
    assert volume(doc(box(), f)) == pytest.approx(8000 - 4 * 4 * (1 - PI / 4) * 20, rel=1e-6)


def test_chamfer_top_edges() -> None:
    c = {"id": "c", "type": "chamfer", "edges": {"extreme": {"axis": "Z", "side": "max"}}, "distance": 1}
    assert volume(doc(box(), c)) == pytest.approx(8000 - (400 - (400 + 324 + 360) / 3), rel=1e-6)


def test_shell_opens_the_selected_face() -> None:
    s = {"id": "s", "type": "shell", "open_faces": {"normal": "+Z"}, "thickness": 2}
    d = doc(box(), s)
    assert volume(d) == pytest.approx(8000 - 16 * 16 * 18, rel=1e-6)
    assert bbox(d) == ([0, 0, 0], [20, 20, 20])


def test_the_l_bracket_fillet_selects_the_inner_edge_only() -> None:
    d = l_bracket()
    d["features"] = d["features"][:3]
    assert volume(d) == pytest.approx(22500 + 60 * 16 * (1 - PI / 4), rel=1e-6)


def test_created_by_selects_what_a_feature_added() -> None:
    boss = {"id": "boss", "type": "cylinder", "diameter": 6, "height": 5, "at": [10, 10, 20]}
    f = {"id": "f", "type": "fillet", "edges": {"created_by": "boss", "kind": "circle",
                                                "extreme": {"axis": "Z", "side": "max"}}, "radius": 1}
    plain = volume(doc(box(), boss))
    rounded = volume(doc(box(), boss, f))
    # Only the boss's top rim is rounded: the corner's spandrel (area r²(1 - π/4), its
    # centroid (10 - 3π) / (12 - 3π) r in from the corner) turned round the axis.
    removed = 2 * PI * (3 - (10 - 3 * PI) / (12 - 3 * PI)) * (1 - PI / 4)
    assert plain - rounded == pytest.approx(removed, rel=1e-3)


def test_a_selector_that_matches_nothing_is_refused() -> None:
    f = {"id": "f", "type": "fillet", "edges": {"within": {"min": [100, 100, 100], "max": [101, 101, 101]}},
         "radius": 1}
    e = kernel_refusal(doc(box(), f))
    assert (e.code.value, e.path, e.feature_id.root) == ("selection_empty", "/features/1/edges", "f")


def test_a_selector_that_matches_too_much_is_refused() -> None:
    holes = {"id": "h", "type": "hole", "positions": [[1 + 2 * (i % 25), 1 + 2 * (i // 25), 5] for i in range(100)],
             "axis": "-Z", "diameter": 0.8, "depth": "through"}
    pattern = {"id": "p", "type": "linear_pattern", "source": ["h"], "direction": [0, 1, 0], "spacing": 8, "count": 3}
    f = {"id": "f", "type": "chamfer", "edges": {"kind": "circle"}, "distance": 0.1}
    e = kernel_refusal(doc(box(size=(52, 26, 5)), holes, pattern, f))
    assert (e.code.value, e.path) == ("selection_too_large", "/features/3/edges")


def test_a_fillet_too_large_fails_with_its_feature() -> None:
    f = {"id": "big", "type": "fillet", "edges": {"kind": "any"}, "radius": 15}
    e = kernel_refusal(doc(box(), f))
    assert (e.code.value, e.path, e.feature_id.root) == ("geometry_failed", "/features/1", "big")


# ------------------------------------------------------------ patterns, mirrors, booleans


def groove(**extra: Any) -> dict[str, Any]:
    return {"id": "g", "type": "cylinder", "mode": "cut", "diameter": 2, "height": 20, "at": [3, 3, 0], **extra}


def test_linear_pattern_with_a_count_parameter() -> None:
    p = {"id": "p", "type": "linear_pattern", "source": ["g"], "direction": [1, 1, 0], "spacing": 5,
         "count": {"param": "n"}}
    d = doc(box(), groove(), p, parameters={"n": {"value": 3, "unit": "count"}})
    assert volume(d) == pytest.approx(8000 - 3 * PI * 20, rel=1e-6)


def test_circular_pattern_full_and_partial() -> None:
    tab = box("tab", size=(4, 2, 2), at=(8, -1, 0))
    centre = box("c", size=(20, 20, 2), at=(-10, -10, 0), anchor="min")
    full = doc(centre, tab, {"id": "p", "type": "circular_pattern", "source": ["tab"],
                             "axis": {"origin": [0, 0, 0], "direction": "Z"}, "count": 4})
    assert bbox(full) == ([-12, -12, 0], [12, 12, 2])
    part = doc(box("c", size=(4, 4, 2), at=(-2, -2, 0)), tab,
               {"id": "p", "type": "circular_pattern", "source": ["tab"],
                "axis": {"origin": [0, 0, 0], "direction": "Z"}, "count": 3, "angle": 90})
    lo, hi = bbox(part)
    assert (hi[0], hi[1], lo[0]) == (12, 12, -2)  # copies at 0, 45 and 90 degrees
    assert volume(part) == pytest.approx(32 + 3 * 16, rel=REL)


def test_mirror_about_an_offset_plane() -> None:
    d = doc(box("a", size=(4, 4, 4), at=(0, 0, 0)), box("t", size=(2, 2, 2), at=(4, 0, 0)),
            {"id": "m", "type": "mirror", "source": ["t"], "plane": {"base": "YZ", "offset": 2}})
    # The tab at x 4..6 mirrored about x = 2 lands at -2..0, touching the block.
    assert bbox(d) == ([-2, 0, 0], [6, 4, 4])
    assert volume(d) == pytest.approx(64 + 16, rel=REL)


def test_a_pattern_of_a_hole_repeats_the_cut() -> None:
    p = {"id": "p", "type": "mirror", "source": ["h"], "plane": {"base": "XZ", "offset": -10}}
    d = doc(box(), hole(positions=[[5, 5, 20]], depth=4), p)
    assert volume(d) == pytest.approx(8000 - 2 * PI * 2.25 * 4, rel=1e-6)


def test_boolean_of_bodies_and_a_pattern_of_bodies() -> None:
    peg = {"id": "peg", "type": "cylinder", "mode": "body", "diameter": 2, "height": 30, "at": [5, 5, -5]}
    row = {"id": "row", "type": "linear_pattern", "source": ["peg"], "direction": [1, 0, 0], "spacing": 10, "count": 2}
    cut = {"id": "c", "type": "boolean", "operation": "cut", "bodies": ["row"]}
    d = doc(box(), peg, row, cut)
    assert volume(d) == pytest.approx(8000 - 2 * PI * 20, rel=1e-6)
    body_only = doc(box(), peg)
    assert volume(body_only) == pytest.approx(8000, rel=REL)  # a body is never part of the part by itself
    add = doc(box(), peg, {"id": "a", "type": "boolean", "operation": "add", "bodies": ["peg"]})
    assert volume(add) == pytest.approx(8000 + PI * 10, rel=1e-6)
    inter = doc(box(), {"id": "s", "type": "sphere", "mode": "body", "diameter": 10, "at": [0, 0, 0]},
                {"id": "i", "type": "boolean", "operation": "intersect", "bodies": ["s"]})
    assert volume(inter) == pytest.approx(4 / 3 * PI * 125 / 8, rel=1e-5)


def test_intersect_mode() -> None:
    d = doc(box(), {"id": "s", "type": "sphere", "mode": "intersect", "diameter": 10, "at": [0, 0, 0]})
    assert volume(d) == pytest.approx(4 / 3 * PI * 125 / 8, rel=1e-5)


# ------------------------------------------------------------ the result


def test_separate_solids_are_a_warning() -> None:
    built = build(doc(box("a"), box("b", at=(30, 0, 0))))
    assert built.solids == 2
    assert [w[0] for w in built.warnings] == ["multiple_solids"]


def test_a_part_cut_away_is_not_solid() -> None:
    e = kernel_refusal(doc(box("a"), box("b", size=(30, 30, 30), at=(-5, -5, -5), mode="cut")))
    assert (e.code.value, e.path) == ("result_not_solid", "")


def test_a_part_over_1000_mm_is_too_large() -> None:
    e = kernel_refusal(doc(box("a", size=(600, 10, 10), at=(-600, 0, 0)), box("b", size=(600, 10, 10), at=(0, 0, 0))))
    assert e.code.value == "result_too_large"


def test_tessellation_is_closed_and_fine() -> None:
    built = build(doc({"id": "c", "type": "cylinder", "diameter": 30, "height": 5, "at": [0, 0, 0]}))
    mesh = kernel.tessellate(built.part)
    assert repair.is_watertight(mesh)
    # 0.01 mm deflection: a 15 mm radius circle gets at least π / √(2 · 0.01 / 15) ≈ 86 segments,
    # so its area is short by at most (2π / 86)² / 6 ≈ 0.09 %.
    assert abs(repair.signed_volume(mesh)) == pytest.approx(PI * 225 * 5, rel=1e-3)
    rim = mesh.vertices[np.isclose(mesh.vertices[:, 2], 5)]
    assert len(rim) >= 80


def test_geometry_the_checks_cannot_see_fails_in_the_kernel() -> None:
    # These pass the checks the server and the worker share; the kernel refuses them.
    rounded = sketch("s", "XY", rect(0, 0, 10, 6, corner_radius=3))
    e = kernel_refusal(doc(extrude("s", 2), sketches=[rounded]))
    assert (e.code.value, e.path) == ("geometry_failed", "/sketches/0/shapes/0")
    still = {"id": "p", "type": "linear_pattern", "source": ["g"], "direction": [0, 0, 0], "spacing": 5, "count": 2}
    e = kernel_refusal(doc(box(), groove(), still))
    assert (e.code.value, e.path, e.feature_id.root) == ("geometry_failed", "/features/2", "p")
