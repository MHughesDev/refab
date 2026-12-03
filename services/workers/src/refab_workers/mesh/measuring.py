"""``mesh.measure``: the measurements behind ``measure_model`` (``worker-protocol.md``, "Tasks").

Bounding box, volume and area, a section (each closed loop, a circle where
one fits within 2 %), and the thickness along a line. NumPy only; the
mesh need not be watertight, though volume and section area are only
meaningful when it is.
"""

from __future__ import annotations

from collections import defaultdict

import numpy as np

from ..protocol import models
from .meshio import Mesh

MAX_LOOPS = 50
CIRCLE_TOLERANCE = 0.02

_AXES = {"X": 0, "Y": 1, "Z": 2}
_DIRECTIONS = {
    "+X": (1.0, 0.0, 0.0), "-X": (-1.0, 0.0, 0.0),
    "+Y": (0.0, 1.0, 0.0), "-Y": (0.0, -1.0, 0.0),
    "+Z": (0.0, 0.0, 1.0), "-Z": (0.0, 0.0, -1.0),
}


def _r(x: float) -> float:
    return round(float(x), 4)


def _p(p) -> list[float]:
    return [_r(x) for x in p]


def bounding_box(mesh: Mesh) -> dict:
    used = mesh.vertices[np.unique(mesh.faces)] if len(mesh.faces) else mesh.vertices
    lo, hi = used.min(axis=0), used.max(axis=0)
    return {"kind": "bounding_box", "min": _p(lo), "max": _p(hi), "size": _p(hi - lo)}


def volume(mesh: Mesh) -> dict:
    tri = mesh.vertices[mesh.faces]
    cross = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    area = 0.5 * np.linalg.norm(cross, axis=1).sum()
    vol = np.einsum("ij,ij->i", tri[:, 0], np.cross(tri[:, 1], tri[:, 2])).sum() / 6.0
    return {"kind": "volume", "volume_mm3": _r(abs(vol)), "area_mm2": _r(area)}


def section_loops(mesh: Mesh, axis: int, offset: float) -> list[np.ndarray]:
    """The closed loops where the plane ``axis = offset`` cuts the mesh, as 3D points."""
    v, f = mesh.vertices, mesh.faces
    d = v[:, axis] - offset
    d = np.where(d == 0, 1e-9, d)  # a vertex on the plane counts as just above it
    side = d[f] > 0
    crossing = np.flatnonzero(side.any(axis=1) & ~side.all(axis=1))
    if len(crossing) == 0:
        return []
    neighbours: dict[tuple[int, int], list[tuple[int, int]]] = defaultdict(list)
    points: dict[tuple[int, int], np.ndarray] = {}
    for i in crossing.tolist():
        a, b, c = (int(x) for x in f[i])
        cut = []
        for p, q in ((a, b), (b, c), (c, a)):
            if (d[p] > 0) != (d[q] > 0):
                key = (min(p, q), max(p, q))
                if key not in points:
                    t = d[p] / (d[p] - d[q])
                    points[key] = v[p] + t * (v[q] - v[p])
                cut.append(key)
        if len(cut) == 2:
            neighbours[cut[0]].append(cut[1])
            neighbours[cut[1]].append(cut[0])
    loops = []
    used: set[tuple[int, int]] = set()
    for start in neighbours:
        if start in used or len(neighbours[start]) != 2:
            continue
        loop = [start]
        used.add(start)
        prev, current = start, neighbours[start][0]
        closed = False
        while True:
            if current == start:
                closed = True
                break
            if current in used or len(neighbours[current]) != 2:
                break
            used.add(current)
            loop.append(current)
            a, b = neighbours[current]
            prev, current = current, (b if a == prev else a)
        if closed and len(loop) >= 3:
            loops.append(np.array([points[k] for k in loop]))
    return loops


def _area2d(p: np.ndarray) -> float:
    x, y = p[:, 0], p[:, 1]
    return 0.5 * float(np.dot(x, np.roll(y, -1)) - np.dot(np.roll(x, -1), y))


def _inside(point: np.ndarray, poly: np.ndarray) -> bool:
    x, y = point
    xs, ys = poly[:, 0], poly[:, 1]
    xn, yn = np.roll(xs, -1), np.roll(ys, -1)
    crosses = (ys > y) != (yn > y)
    with np.errstate(divide="ignore", invalid="ignore"):
        at = xs + (y - ys) * (xn - xs) / (yn - ys)
    return bool(np.count_nonzero(crosses & (x < at)) % 2)


def _fit_circle(p: np.ndarray) -> tuple[np.ndarray, float, float]:
    """Centre, radius and the largest relative deviation (vertices and edge midpoints)."""
    a = np.column_stack([2 * p[:, 0], 2 * p[:, 1], np.ones(len(p))])
    b = (p**2).sum(axis=1)
    (cx, cy, k), *_ = np.linalg.lstsq(a, b, rcond=None)
    r2 = k + cx**2 + cy**2
    if r2 <= 0:
        return np.array([cx, cy]), 0.0, np.inf
    r = float(np.sqrt(r2))
    probe = np.concatenate([p, (p + np.roll(p, -1, axis=0)) / 2])
    dev = float(np.abs(np.linalg.norm(probe - [cx, cy], axis=1) - r).max() / r)
    return np.array([cx, cy]), r, dev


def section(mesh: Mesh, axis_name: str, offset: float) -> dict:
    axis = _AXES[axis_name]
    others = [i for i in range(3) if i != axis]
    loops3d = section_loops(mesh, axis, offset)
    loops2d = [lp[:, others] for lp in loops3d]
    area = 0.0
    for i, poly in enumerate(loops2d):
        depth = sum(1 for j, other in enumerate(loops2d) if j != i and _inside(poly[0], other))
        area += abs(_area2d(poly)) * (1 if depth % 2 == 0 else -1)
    described = []
    for lp3, lp2 in zip(loops3d, loops2d, strict=True):
        perimeter = float(np.linalg.norm(np.roll(lp3, -1, axis=0) - lp3, axis=1).sum())
        lo, hi = lp3.min(axis=0), lp3.max(axis=0)
        centre2d, radius, dev = _fit_circle(lp2) if len(lp2) >= 3 else (None, 0.0, np.inf)
        if dev <= CIRCLE_TOLERANCE:
            centre = np.empty(3)
            centre[axis] = offset
            centre[others] = centre2d
            loop = {"shape": "circle", "center": _p(centre), "diameter": _r(2 * radius)}
        else:
            loop = {"shape": "outline", "center": _p((lo + hi) / 2)}
        loop.update({"size": _p(hi - lo), "perimeter_mm": _r(perimeter)})
        described.append(loop)
    described.sort(key=lambda lp: -lp["perimeter_mm"])
    return {"kind": "section", "axis": axis_name, "offset": offset, "area_mm2": _r(max(area, 0.0)),
            "loops": described[:MAX_LOOPS]}


def ray_hits(mesh: Mesh, origin: np.ndarray, direction: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Distances along the ray to every face it crosses, and the sign of each face's
    normal along the ray (negative: entering), sorted by distance."""
    tri = mesh.vertices[mesh.faces]
    e1, e2 = tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]
    pvec = np.cross(direction, e2)
    det = np.einsum("ij,ij->i", e1, pvec)
    ok = np.abs(det) > 1e-12
    inv = np.zeros_like(det)
    inv[ok] = 1.0 / det[ok]
    tvec = origin - tri[:, 0]
    u = np.einsum("ij,ij->i", tvec, pvec) * inv
    qvec = np.cross(tvec, e1)
    w = (qvec @ direction) * inv
    t = np.einsum("ij,ij->i", e2, qvec) * inv
    eps = 1e-9
    hit = ok & (u >= -eps) & (w >= -eps) & (u + w <= 1 + eps) & (t > 1e-9)
    normal_sign = np.sign(np.cross(e1, e2)[hit] @ direction)
    order = np.argsort(t[hit])
    return t[hit][order], normal_sign[order]


def thickness(mesh: Mesh, point: list[float], direction_name: str) -> dict:
    origin = np.array(point, dtype=np.float64)
    direction = np.array(_DIRECTIONS[direction_name])
    t, sign = ray_hits(mesh, origin, direction)
    value = None
    entering = np.flatnonzero(sign < 0)
    if len(entering):
        first = entering[0]
        later = np.flatnonzero((sign > 0) & (t > t[first] + 1e-7))
        if len(later):
            value = _r(t[later[0]] - t[first])
    return {"kind": "thickness", "point": [float(x) for x in point], "direction": direction_name,
            "thickness_mm": value}


def measure(mesh: Mesh, measurements: list[models.WorkerMeasurement]) -> list[dict]:
    """Each measurement in order. Coincident vertices are merged first, so a
    section's loops join up on an STL, whose faces share no vertices."""
    from .repair import tidy

    mesh = tidy(mesh)
    results = []
    for item in measurements:
        m = item.root
        if m.kind == "bounding_box":
            results.append(bounding_box(mesh))
        elif m.kind == "volume":
            results.append(volume(mesh))
        elif m.kind == "section":
            results.append(section(mesh, m.axis.value, float(m.offset)))
        else:
            results.append(thickness(mesh, m.point, m.direction.value))
    return results
