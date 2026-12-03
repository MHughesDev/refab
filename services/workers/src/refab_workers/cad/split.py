"""Splitting a finished part into pieces that fit the target printer, with joints.

``design-document.md``, "Split" (ADR-0033). The part arrives as a closed
triangle mesh (the CAD path's tessellation, or the mesh path's mesh); the
cuts and the joints are booleans with manifold3d (Apache-2.0) on both paths,
so the pieces are meshes (each piece is exported as STL, and all of them on
one ``plate`` 3MF).

``auto`` chooses cuts on planes parallel to ``XY``, ``XZ`` or ``YZ`` so that
each piece fits the build volume less a 5 mm margin, turned by multiples of
90°: the fewest pieces, then the smallest cross-sections. ``planes`` cuts
where the document says. Each cut face then gets its joints (pins, dowels, a
dovetail key, or none), and each piece is turned to print.
"""

from __future__ import annotations

import itertools
import math
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any

import manifold3d
import numpy as np

from ..mesh import repair
from ..mesh.meshio import Mesh, face_normals
from ..protocol import models
from .check import evaluate
from .errors import Code, KernelError

MARGIN_MM = 5.0
MAX_PIECES = 16
MAX_CUTS = 15
SAMPLES = 101
SEGMENTS = 48
EPS = 0.01
DOVETAIL_ANGLE_DEG = 15.0
LAYOUT_GAP_MM = 5.0

DEFAULT_DIAMETER = 5.0
DEFAULT_LENGTH = 8.0
DEFAULT_COUNT = 2
DEFAULT_CLEARANCE = 0.2

# Coordinates turned so an axis becomes Z (cyclic, so a proper rotation): new = M @ old.
TO_Z = {
    0: np.array([[0.0, 1, 0], [0, 0, 1], [1, 0, 0]]),
    1: np.array([[0.0, 0, 1], [1, 0, 0], [0, 1, 0]]),
    2: np.eye(3),
}
# The base of a plane and the axis it cuts across, with its normal's sign along it.
PLANE_AXIS = {"XY": (2, 1.0), "XZ": (1, -1.0), "YZ": (0, 1.0)}
# Turning a piece so the face looking along each direction lies down (onto -Z).
DOWN = {
    (2, -1): np.eye(3),
    (2, 1): np.array([[1.0, 0, 0], [0, -1, 0], [0, 0, -1]]),
    (0, 1): np.array([[0.0, 0, 1], [0, 1, 0], [-1, 0, 0]]),
    (0, -1): np.array([[0.0, 0, -1], [0, 1, 0], [1, 0, 0]]),
    (1, 1): np.array([[1.0, 0, 0], [0, 0, 1], [0, -1, 0]]),
    (1, -1): np.array([[1.0, 0, 0], [0, 0, -1], [0, 1, 0]]),
}
QUARTER_Z = np.array([[0.0, -1, 0], [1, 0, 0], [0, 0, 1]])


@dataclass
class Piece:
    mesh: Mesh
    kind: str
    size: tuple[float, float, float]
    fits: bool | None


@dataclass
class Split:
    pieces: list[Piece]
    warnings: list[tuple[str, str]] = field(default_factory=list)


@dataclass
class Joint:
    kind: str
    diameter: float
    length: float
    count: int
    clearance: float


def fits(size: tuple[float, float, float] | np.ndarray, volume: tuple[float, float, float]) -> bool:
    """Whether a box fits a build volume in some orientation turned by multiples of 90°."""
    return all(a <= b + 1e-6 for a, b in zip(sorted(size), sorted(volume)))


def _fail(code: Code, message: str) -> KernelError:
    return KernelError(code, ["split"], message)


def _manifold(mesh: Mesh) -> Any:
    try:
        return repair.to_manifold(mesh)
    except repair.RepairError:
        raise _fail(Code.geometry_failed, "The part could not be cut: its surface is not closed.") from None


def _to_z(m: Any, axis: int) -> Any:
    return m.transform(np.hstack([TO_Z[axis], np.zeros((3, 1))]))


def _from_z(m: Any, axis: int) -> Any:
    return m.transform(np.hstack([TO_Z[axis].T, np.zeros((3, 1))]))


def _bounds(m: Any) -> tuple[np.ndarray, np.ndarray]:
    b = m.bounding_box()
    return np.array(b[:3]), np.array(b[3:])


def section_area(m: Any, axis: int, offset: float) -> float:
    return float(_to_z(m, axis).slice(offset).area())


# ------------------------------------------------------------ choosing the cuts


def plan_auto(m: Any, volume: tuple[float, float, float], check: Callable[[], None]) -> list[tuple[int, float]]:
    """The cuts of an ``auto`` split: ``[(axis, offset)]``."""
    usable = tuple(v - MARGIN_MM for v in volume)
    if min(usable) <= 0:
        raise _fail(Code.split_impossible, "The target's build volume is too small to print any piece.")
    lo, hi = _bounds(m)
    extent = hi - lo
    options = []
    for limits in set(itertools.permutations(usable)):
        k = [max(1, math.ceil(extent[i] / limits[i] - 1e-9)) for i in range(3)]
        options.append((k[0] * k[1] * k[2], sum(k) - 3, limits, k))
    fewest = min((o[0], o[1]) for o in options)
    if fewest[0] > MAX_PIECES or fewest[1] > MAX_CUTS:
        raise _fail(Code.split_impossible, "Even 16 pieces would not fit the target printer.")
    best: tuple[float, list[tuple[int, float]]] | None = None
    for pieces, cuts, limits, k in options:
        if (pieces, cuts) != fewest:
            continue
        check()
        planned: list[tuple[int, float]] = []
        cost = 0.0
        for axis in range(3):
            if k[axis] > 1:
                positions, c = _place(m, axis, lo[axis], hi[axis], k[axis], limits[axis])
                planned += [(axis, p) for p in positions]
                cost += c
        if best is None or cost < best[0] - 1e-9:
            best = (cost, planned)
    assert best is not None
    return best[1]


def _place(m: Any, axis: int, lo: float, hi: float, k: int, limit: float) -> tuple[list[float], float]:
    """``k - 1`` cut positions along an axis, no segment longer than ``limit``,
    through the smallest cross-sections (and, among equal ones, nearest an even split)."""
    xs = np.linspace(lo, hi, SAMPLES)[1:-1]
    areas = np.array([section_area(m, axis, float(x)) for x in xs])
    even = [lo + (hi - lo) * i / k for i in range(1, k)]
    scale = max(float(areas.max()), 1.0)
    min_gap = 0.25 * (hi - lo) / k
    n = len(xs)
    inf = float("inf")
    cost = np.full((k - 1, n), inf)
    back = np.zeros((k - 1, n), dtype=np.int64)
    for j in range(n):
        if min_gap <= xs[j] - lo <= limit + 1e-9:
            cost[0, j] = areas[j] + 1e-3 * scale * abs(xs[j] - even[0]) / (hi - lo)
    for c in range(1, k - 1):
        for j in range(n):
            best, arg = inf, 0
            for i in range(j):
                gap = xs[j] - xs[i]
                if cost[c - 1, i] < best and min_gap <= gap <= limit + 1e-9:
                    best, arg = cost[c - 1, i], i
            if best < inf:
                cost[c, j] = best + areas[j] + 1e-3 * scale * abs(xs[j] - even[c]) / (hi - lo)
                back[c, j] = arg
    last = [j for j in range(n) if cost[k - 2, j] < inf and min_gap <= hi - xs[j] <= limit + 1e-9]
    if not last:
        return even, float(sum(section_area(m, axis, x) for x in even))
    j = min(last, key=lambda i: cost[k - 2, i])
    total = float(cost[k - 2, j])
    chosen = []
    for c in range(k - 2, -1, -1):
        chosen.append(float(xs[j]))
        j = int(back[c, j])
    return sorted(chosen), total


def plan_planes(planes: list[dict[str, Any]], params: dict[str, float]) -> list[tuple[int, float]]:
    cuts = []
    for plane in planes:
        axis, sign = PLANE_AXIS[plane["base"]]
        offset = evaluate(plane["offset"], params) if "offset" in plane else 0.0
        cuts.append((axis, sign * offset))
    return cuts


# ------------------------------------------------------------ cutting


def cut(m: Any, cuts: list[tuple[int, float]], check: Callable[[], None]) -> list[Any]:
    pieces = [m]
    for axis, offset in cuts:
        check()
        normal = [0.0, 0.0, 0.0]
        normal[axis] = 1.0
        nxt = []
        for p in pieces:
            lo, hi = _bounds(p)
            if not lo[axis] < offset < hi[axis]:
                nxt.append(p)
                continue
            above, below = p.split_by_plane(normal, offset)
            nxt += [x for x in (below, above) if not x.is_empty() and x.volume() > 1e-6]
        pieces = nxt
    out = []
    for p in pieces:
        out += [c for c in p.decompose() if c.volume() > 1e-6]
    return out


# ------------------------------------------------------------ joints


def _cylinder(axis: int, u: float, v: float, z0: float, z1: float, diameter: float) -> Any:
    c = manifold3d.Manifold.cylinder(z1 - z0, diameter / 2, -1.0, SEGMENTS).translate((u, v, z0))
    return _from_z(c, axis)


def _points_inside(polygons: list[np.ndarray], pts: np.ndarray) -> np.ndarray:
    inside = np.zeros(len(pts), dtype=bool)
    for poly in polygons:
        a = poly
        b = np.roll(poly, -1, axis=0)
        for (x1, y1), (x2, y2) in zip(a, b):
            crosses = (y1 > pts[:, 1]) != (y2 > pts[:, 1])
            with np.errstate(divide="ignore", invalid="ignore"):
                x_at = x1 + (pts[:, 1] - y1) * (x2 - x1) / (y2 - y1)
            inside ^= crosses & (pts[:, 0] < x_at)
    return inside


def pin_positions(region: Any, diameter: float, count: int) -> list[tuple[float, float]]:
    """Up to ``count`` points at least twice ``diameter`` inside the region's edges, spread apart."""
    inset = region.offset(-2 * diameter, manifold3d.JoinType.Round)
    if inset.is_empty() or inset.area() <= 0:
        return []
    x0, y0, x1, y1 = inset.bounds()
    step = max(diameter / 4, max(x1 - x0, y1 - y0) / 80, 0.05)
    gx, gy = np.meshgrid(np.arange(x0, x1 + step / 2, step), np.arange(y0, y1 + step / 2, step))
    pts = np.column_stack([gx.ravel(), gy.ravel()])
    pts = pts[_points_inside([np.asarray(p) for p in inset.to_polygons()], pts)]
    if len(pts) == 0:
        return []
    centre = pts.mean(axis=0)
    if count == 1:
        return [tuple(pts[np.argmin(np.linalg.norm(pts - centre, axis=1))])]
    chosen = [pts[np.argmax(np.linalg.norm(pts - centre, axis=1))]]
    while len(chosen) < count:
        dist = np.min(np.linalg.norm(pts[:, None, :] - np.array(chosen)[None, :, :], axis=2), axis=1)
        i = int(np.argmax(dist))
        if dist[i] < 2 * diameter:
            break
        chosen.append(pts[i])
    return [tuple(map(float, p)) for p in chosen]


def _dovetail(region: Any, axis: int, c: float, joint: Joint) -> tuple[Any, Any] | None:
    """The tail (added below the cut) and the socket (cut above it), or None if it does not fit."""
    w = joint.diameter
    inset = region.offset(-2 * w, manifold3d.JoinType.Round)
    if inset.is_empty() or inset.area() <= 0:
        return None
    rx0, ry0, rx1, ry1 = region.bounds()
    ix0, iy0, ix1, iy1 = inset.bounds()
    along_u = (rx1 - rx0) >= (ry1 - ry0)
    s0 = (iy0 + iy1) / 2 if along_u else (ix0 + ix1) / 2
    k0, k1 = (rx0, rx1) if along_u else (ry0, ry1)
    h = joint.length / 2
    flare = h * math.tan(math.radians(DOVETAIL_ANGLE_DEG))

    def prism(half_base: float, half_top: float, z0: float, z1: float, a: float, b: float) -> Any:
        pts = []
        for k in (a, b):
            for s, z in ((-half_base, z0), (half_base, z0), (-half_top, z1), (half_top, z1)):
                pts.append((k, s0 + s, z) if along_u else (s0 + s, k, z))
        return manifold3d.Manifold.hull_points(np.array(pts, dtype=np.float64))

    tail = prism(w / 2, w / 2 + flare * (h + 0.5) / h, c - 0.5, c + h, k0, k1)
    tail = tail ^ manifold3d.Manifold.extrude(region, h + 0.5).translate((0, 0, c - 0.5))
    cl = joint.clearance
    socket = prism(w / 2 + cl, w / 2 + flare * (h + cl + EPS) / h + cl, c - EPS, c + h + cl, k0 - 1, k1 + 1)
    return _from_z(tail, axis), _from_z(socket, axis)


def add_joints(pieces: list[Any], cuts: list[tuple[int, float]], joint: Joint,
               check: Callable[[], None]) -> tuple[list[Any], list[Any], int]:
    """Pieces with their joints, the dowels made, and how many joints did not fit."""
    if joint.kind == "none":
        return pieces, [], 0
    pieces = list(pieces)
    dowels: list[Any] = []
    missing = 0
    for axis, c in cuts:
        for ia, ib in itertools.product(range(len(pieces)), repeat=2):
            if ia == ib:
                continue
            check()
            alo, ahi = _bounds(pieces[ia])
            blo, bhi = _bounds(pieces[ib])
            if abs(ahi[axis] - c) > 1e-3 or abs(blo[axis] - c) > 1e-3:
                continue
            region = _to_z(pieces[ia], axis).slice(c - EPS) ^ _to_z(pieces[ib], axis).slice(c + EPS)
            if region.is_empty() or region.area() < 1e-3:
                continue
            a, b = pieces[ia], pieces[ib]
            if joint.kind == "dovetail":
                made = _dovetail(region, axis, c, joint)
                if made is None:
                    missing += 1
                    continue
                a, b = a + made[0], b - made[1]
            else:
                spots = pin_positions(region, joint.diameter, joint.count)
                missing += joint.count - len(spots)
                hole = joint.diameter + joint.clearance
                for u, v in spots:
                    if joint.kind == "pin":
                        a = a + _cylinder(axis, u, v, c - 0.5, c + joint.length, joint.diameter)
                        b = b - _cylinder(axis, u, v, c - EPS, c + joint.length + 0.5, hole)
                    else:
                        depth = joint.length / 2 + 0.5
                        a = a - _cylinder(axis, u, v, c - depth, c + EPS, hole)
                        b = b - _cylinder(axis, u, v, c - EPS, c + depth, hole)
                        dowels.append(manifold3d.Manifold.cylinder(joint.length, joint.diameter / 2, -1.0, SEGMENTS))
            pieces[ia], pieces[ib] = a, b
    return pieces, dowels, missing


def lay_out_dowels(dowels: list[Any], diameter: float) -> Any:
    side = math.ceil(math.sqrt(len(dowels)))
    pitch = diameter + LAYOUT_GAP_MM
    placed = [d.translate((pitch * (i % side), pitch * (i // side), 0)) for i, d in enumerate(dowels)]
    return manifold3d.Manifold.batch_boolean(placed, manifold3d.OpType.Add)


# ------------------------------------------------------------ turning to print


def _flat_area(mesh: Mesh, axis: int, sign: int) -> float:
    """The area of the faces lying flat at the piece's extreme along ``sign`` × axis."""
    normals = face_normals(mesh.vertices, mesh.faces)
    tri = mesh.vertices[mesh.faces]
    coord = tri[:, :, axis]
    extreme = mesh.vertices[:, axis].max() if sign > 0 else mesh.vertices[:, axis].min()
    flat = (normals[:, axis] * sign > 0.9999) & np.all(np.abs(coord - extreme) < EPS, axis=1)
    areas = 0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)
    return float(areas[flat].sum())


def turn_to_print(mesh: Mesh, cuts: list[tuple[int, float]], volume: tuple[float, float, float] | None) -> Mesh:
    """Turns a piece so a flat face lies down: one that fits first, then a cut
    face without pins, then the largest flat face; at the origin."""
    best = None
    for (axis, sign), rot in DOWN.items():
        extreme = mesh.vertices[:, axis].max() if sign > 0 else mesh.vertices[:, axis].min()
        area = _flat_area(mesh, axis, sign)
        on_cut = any(a == axis and abs(extreme - c) < 1e-3 for a, c in cuts) and area > 0
        turned = mesh.vertices @ rot.T
        size = turned.max(axis=0) - turned.min(axis=0)
        if volume is not None and not (size[0] <= volume[0] and size[1] <= volume[1]):
            turned = turned @ QUARTER_Z.T
            size = turned.max(axis=0) - turned.min(axis=0)
        ok = volume is None or all(s <= v + 1e-6 for s, v in zip(size, volume))
        score = (ok, on_cut, round(area, 6))
        if best is None or score > best[0]:
            best = (score, turned)
    turned = best[1]
    return Mesh(turned - turned.min(axis=0), mesh.faces)


# ------------------------------------------------------------ the whole split


def joint_of(split: dict[str, Any], params: dict[str, float], target: models.WorkerTarget | None) -> Joint:
    j = split["joint"]
    clearance = target.hole_clearance_mm if target is not None else DEFAULT_CLEARANCE
    return Joint(
        kind=j["kind"],
        diameter=evaluate(j["diameter"], params) if "diameter" in j else DEFAULT_DIAMETER,
        length=evaluate(j["length"], params) if "length" in j else DEFAULT_LENGTH,
        count=j.get("count", DEFAULT_COUNT),
        clearance=evaluate(j["clearance"], params) if "clearance" in j else clearance,
    )


def split_part(mesh: Mesh, split: dict[str, Any], params: dict[str, float], target: models.WorkerTarget | None,
               check: Callable[[], None] = lambda: None) -> Split:
    volume = None
    if target is not None:
        bv = target.build_volume_mm
        volume = (bv.x, bv.y, bv.z)
    m = _manifold(mesh)
    if split["mode"] == "auto":
        if volume is None:
            raise _fail(Code.split_no_target, "An automatic split needs a target printer with a known build volume.")
        cuts = plan_auto(m, volume, check)
    else:
        cuts = plan_planes(split["planes"], params)
    pieces = cut(m, cuts, check)
    if len(pieces) > MAX_PIECES:
        raise _fail(Code.split_impossible, "The cuts make more than 16 pieces.")
    joint = joint_of(split, params, target)
    pieces, dowels, missing = add_joints(pieces, cuts, joint, check)
    warnings: list[tuple[str, str]] = []
    if missing:
        warnings.append(("joint_not_placed", "Some joints did not fit inside a cut face and were left out."))
    result: list[Piece] = []
    for p in pieces:
        check()
        turned = turn_to_print(repair.from_manifold(p), cuts, volume)
        result.append(_piece(turned, "part", volume))
    if dowels:
        result.append(_piece(repair.from_manifold(lay_out_dowels(dowels, joint.diameter)), "dowels", volume))
    for i, piece in enumerate(result, start=1):
        if piece.fits is False:
            warnings.append(("piece_too_large", f"Piece {i} does not fit the target printer."))
    return Split(result, warnings)


def _piece(mesh: Mesh, kind: str, volume: tuple[float, float, float] | None) -> Piece:
    size = tuple(float(s) for s in mesh.vertices.max(axis=0) - mesh.vertices.min(axis=0))
    return Piece(mesh, kind, size, None if volume is None else fits(size, volume))


def plate(pieces: list[Piece], width: float | None) -> list[Mesh]:
    """Every piece as turned to print, laid out in rows (``width`` wide when known)."""
    out = []
    x = y = row = 0.0
    for piece in pieces:
        sx, sy, _ = piece.size
        if width is not None and x > 0 and x + sx > width:
            x, y, row = 0.0, y + row + LAYOUT_GAP_MM, 0.0
        out.append(Mesh(piece.mesh.vertices + np.array([x, y, 0.0]), piece.mesh.faces))
        x += sx + LAYOUT_GAP_MM
        row = max(row, sy)
    return out
