"""Ground removal, repair and simplification (``photos-to-cad.md``, "Ground, repair and outputs").

NumPy for the topology, manifold3d (Apache-2.0) to triangulate caps, to
check that the result is a closed manifold and to simplify it. Nothing here
needs SciPy or networkx.
"""

from __future__ import annotations

from collections import defaultdict
from collections.abc import Callable
from dataclasses import dataclass

import numpy as np

from .meshio import Mesh

GROUND_Z_MM = 0.6
"""Faces lying entirely at or below this height are the card, the table and their noise."""

MIN_PIECE_FRACTION = 0.01
"""Pieces under this fraction of the largest piece's area are dropped."""

STANDS_ON_CARD_MM = 5.0
"""The object's lowest point must be at most this far above the card's plane."""

FLIP_RATIO = 1.0
"""The mesh is turned over when more of its area lies below the card's plane than above it."""


class RepairError(Exception):
    """``code`` is ``mesh_empty``, ``ground_not_found`` or ``repair_failed``."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code
        self.message = message


@dataclass
class Repairs:
    holes_filled: int = 0
    components_removed: int = 0
    bottom_loops: int = 0
    turned_over: bool = False


# ------------------------------------------------------------ basic clean-up


def tidy(mesh: Mesh) -> Mesh:
    """Merges coincident vertices; drops degenerate, repeated and unused ones."""
    v, f = mesh.vertices, mesh.faces
    if len(f) == 0:
        return Mesh(np.zeros((0, 3)), np.zeros((0, 3), dtype=np.int64))
    scale = max(float(np.abs(v).max()), 1.0)
    keys = np.round(v / (scale * 1e-9)).astype(np.int64)
    _, first, inverse = np.unique(keys, axis=0, return_index=True, return_inverse=True)
    f = inverse.reshape(-1)[f]
    v = v[first]
    f = f[(f[:, 0] != f[:, 1]) & (f[:, 1] != f[:, 2]) & (f[:, 0] != f[:, 2])]
    tri = v[f]
    area2 = np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)
    f = f[area2 > (scale * 1e-9) ** 2]
    if len(f):
        _, keep = np.unique(np.sort(f, axis=1), axis=0, return_index=True)
        f = f[np.sort(keep)]
    return compact(Mesh(v, f))


def compact(mesh: Mesh) -> Mesh:
    """Drops vertices no face uses."""
    used = np.zeros(len(mesh.vertices), dtype=bool)
    used[mesh.faces.ravel()] = True
    remap = np.cumsum(used) - 1
    return Mesh(mesh.vertices[used], remap[mesh.faces])


def face_areas(mesh: Mesh) -> np.ndarray:
    tri = mesh.vertices[mesh.faces]
    return 0.5 * np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1)


def signed_volume(mesh: Mesh) -> float:
    tri = mesh.vertices[mesh.faces]
    return float(np.einsum("ij,ij->i", tri[:, 0], np.cross(tri[:, 1], tri[:, 2])).sum() / 6.0)


# ------------------------------------------------------------ topology


def _edges(faces: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Every face's three undirected edges (sorted pairs) and the face of each."""
    e = faces[:, [0, 1, 1, 2, 2, 0]].reshape(-1, 2)
    return np.sort(e, axis=1), np.repeat(np.arange(len(faces)), 3)


def _edge_groups(faces: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Undirected edges grouped: the faces sorted by edge, the group starts and sizes."""
    e, owner = _edges(faces)
    key = e[:, 0] * (int(e.max()) + 1 if len(e) else 1) + e[:, 1]
    order = np.argsort(key, kind="stable")
    key = key[order]
    starts = np.flatnonzero(np.r_[True, key[1:] != key[:-1]])
    sizes = np.diff(np.r_[starts, len(key)])
    return owner[order], starts, sizes


def drop_non_manifold_edges(mesh: Mesh) -> Mesh:
    """Removes every face on an edge shared by more than two faces (they become holes)."""
    for _ in range(8):
        if len(mesh.faces) == 0:
            return mesh
        owner, starts, sizes = _edge_groups(mesh.faces)
        bad_groups = np.flatnonzero(sizes > 2)
        if len(bad_groups) == 0:
            return mesh
        bad = np.zeros(len(mesh.faces), dtype=bool)
        for g in bad_groups:
            bad[owner[starts[g]: starts[g] + sizes[g]]] = True
        mesh = compact(Mesh(mesh.vertices, mesh.faces[~bad]))
    return mesh


def _face_pairs(faces: np.ndarray) -> np.ndarray:
    """Pairs of faces that share an edge (manifold edges only)."""
    owner, starts, sizes = _edge_groups(faces)
    two = starts[sizes == 2]
    return np.stack([owner[two], owner[two + 1]], axis=1)


def components(faces: np.ndarray) -> np.ndarray:
    """A component label per face (faces joined by an edge)."""
    n = len(faces)
    parent = list(range(n))

    def find(a: int) -> int:
        while parent[a] != a:
            parent[a] = parent[parent[a]]
            a = parent[a]
        return a

    for a, b in _face_pairs(faces).tolist():
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[max(ra, rb)] = min(ra, rb)
    roots = np.array([find(i) for i in range(n)], dtype=np.int64)
    _, labels = np.unique(roots, return_inverse=True)
    return labels.reshape(-1)


def fix_winding(mesh: Mesh) -> Mesh:
    """Makes neighbouring faces agree on their winding, per component."""
    f = mesh.faces.copy()
    n = len(f)
    if n == 0:
        return mesh
    neighbours: list[list[int]] = [[] for _ in range(n)]
    for a, b in _face_pairs(f).tolist():
        neighbours[a].append(b)
        neighbours[b].append(a)
    done = np.zeros(n, dtype=bool)

    def directed(face: np.ndarray) -> set[tuple[int, int]]:
        a, b, c = (int(x) for x in face)
        return {(a, b), (b, c), (c, a)}

    for start in range(n):
        if done[start]:
            continue
        done[start] = True
        stack = [start]
        while stack:
            i = stack.pop()
            mine = directed(f[i])
            for j in neighbours[i]:
                if done[j]:
                    continue
                if mine & directed(f[j]):  # the shared edge runs the same way: flip j
                    f[j] = f[j][::-1]
                done[j] = True
                stack.append(j)
    return Mesh(mesh.vertices, f)


def boundary_loops(faces: np.ndarray) -> list[list[int]]:
    """Each hole's vertices, in the order of the faces' own boundary half-edges."""
    he = faces[:, [0, 1, 1, 2, 2, 0]].reshape(-1, 2)
    width = int(faces.max()) + 1 if len(faces) else 1
    fwd = he[:, 0] * width + he[:, 1]
    rev = he[:, 1] * width + he[:, 0]
    boundary = he[~np.isin(fwd, rev)]
    outgoing: dict[int, list[int]] = defaultdict(list)
    for a, b in boundary.tolist():
        outgoing[a].append(b)
    loops = []
    for start in list(outgoing):
        while outgoing.get(start):
            loop = [start]
            current = outgoing[start].pop()
            while current != start:
                loop.append(current)
                nxt = outgoing.get(current)
                if not nxt:
                    loop = []  # an open chain: left for the manifold check to refuse
                    break
                current = nxt.pop()
                if len(loop) > len(boundary):
                    loop = []
                    break
            if len(loop) >= 3:
                loops.append(loop)
    return loops


# ------------------------------------------------------------ the steps


def turn_over_if_upside_down(mesh: Mesh, card_centre_y: float) -> tuple[Mesh, bool]:
    """Turns the mesh 180° about the line Z = 0, Y = ``card_centre_y`` when
    more of it lies below the card's plane than above (its normal points
    away from the cameras)."""
    areas = face_areas(mesh)
    z = mesh.vertices[mesh.faces][:, :, 2]
    above = float(areas[(z >= GROUND_Z_MM).all(axis=1)].sum())
    below = float(areas[(z <= -GROUND_Z_MM).all(axis=1)].sum())
    if below <= above * FLIP_RATIO:
        return mesh, False
    v = mesh.vertices.copy()
    v[:, 1] = 2 * card_centre_y - v[:, 1]
    v[:, 2] = -v[:, 2]
    return Mesh(v, mesh.faces), True


def remove_ground(mesh: Mesh) -> tuple[Mesh, int]:
    """Drops the faces at or below the card's plane, then every piece under
    1 % of the largest piece's area. Returns the mesh and how many pieces went."""
    if len(mesh.faces) == 0:
        raise RepairError("mesh_empty", "The reconstruction has no surface.")
    z = mesh.vertices[mesh.faces][:, :, 2]
    kept = Mesh(mesh.vertices, mesh.faces[(z > GROUND_Z_MM).any(axis=1)])
    if len(kept.faces) == 0:
        raise RepairError("mesh_empty", "Nothing is left above the scale card.")
    kept = compact(kept)
    kept, removed = keep_main_pieces(kept)
    lowest = float(kept.vertices[:, 2].min())
    if lowest > STANDS_ON_CARD_MM:
        raise RepairError("ground_not_found", "The object does not stand on the scale card's plane.")
    return kept, removed


def keep_main_pieces(mesh: Mesh) -> tuple[Mesh, int]:
    labels = components(mesh.faces)
    area = np.bincount(labels, weights=face_areas(mesh))
    keep = area >= MIN_PIECE_FRACTION * area.max()
    return compact(Mesh(mesh.vertices, mesh.faces[keep[labels]])), int((~keep).sum())


def _triangulate(loops2d: list[np.ndarray]) -> np.ndarray:
    """Triangles over the polygons' points (indices into their concatenation),
    keeping each polygon's edge directions; mirrored first if the set winds clockwise."""
    from manifold3d import triangulate

    total = sum(_signed_area(p) for p in loops2d)
    if total < 0:
        loops2d = [p * np.array([-1.0, 1.0]) for p in loops2d]
    tris = np.asarray(triangulate([np.ascontiguousarray(p, dtype=np.float64) for p in loops2d]), dtype=np.int64)
    return tris.reshape(-1, 3)


def _signed_area(p: np.ndarray) -> float:
    x, y = p[:, 0], p[:, 1]
    return 0.5 * float(np.dot(x, np.roll(y, -1)) - np.dot(np.roll(x, -1), y))


def fill_hole(vertices: np.ndarray, loop: list[int]) -> np.ndarray:
    """Faces that close one hole flat, wound to match the faces around it."""
    rev = loop[::-1]
    if len(rev) == 3:
        return np.array([rev], dtype=np.int64)
    pts = vertices[rev]
    centred = pts - pts.mean(axis=0)
    _, _, vt = np.linalg.svd(centred, full_matrices=False)
    flat = centred @ vt[:2].T
    tris = _triangulate([flat])
    return np.asarray(rev, dtype=np.int64)[tris]


def close(mesh: Mesh, *, bottom: bool) -> tuple[Mesh, Repairs]:
    """Fills every hole flat. With ``bottom``, the holes along the card's
    plane are instead walled straight down to Z = 0 and closed there with
    one flat cap (with holes where the part has them, as a tube's)."""
    repairs = Repairs()
    v = mesh.vertices
    faces = [mesh.faces]
    loops = boundary_loops(mesh.faces)
    bottoms = []
    for loop in loops:
        if bottom and np.mean(v[loop, 2] <= GROUND_Z_MM + 1e-9) > 0.5:
            bottoms.append(loop)
        else:
            faces.append(fill_hole(v, loop))
            repairs.holes_filled += 1
    if bottoms:
        new_v = [v]
        caps2d = []
        cap_ids = []
        count = len(v)
        for loop in bottoms:
            top = np.asarray(loop, dtype=np.int64)
            down = np.arange(count, count + len(loop), dtype=np.int64)
            p = v[top].copy()
            p[:, 2] = 0.0
            new_v.append(p)
            count += len(loop)
            nxt_top, nxt_down = np.roll(top, -1), np.roll(down, -1)
            faces.append(np.stack([nxt_top, top, down], axis=1))
            faces.append(np.stack([nxt_top, down, nxt_down], axis=1))
            caps2d.append(p[::-1, :2])
            cap_ids.append(down[::-1])
        tris = _triangulate(caps2d)
        faces.append(np.concatenate(cap_ids)[tris])
        v = np.concatenate(new_v)
        repairs.bottom_loops = len(bottoms)
    return Mesh(v, np.concatenate(faces)), repairs


def orient_outward(mesh: Mesh) -> Mesh:
    """Turns each closed piece inside out if it encloses a negative volume."""
    labels = components(mesh.faces)
    tri = mesh.vertices[mesh.faces]
    per_face = np.einsum("ij,ij->i", tri[:, 0], np.cross(tri[:, 1], tri[:, 2]))
    inverted = np.bincount(labels, weights=per_face) < 0
    if not inverted.any():
        return mesh
    faces = mesh.faces.copy()
    flip = inverted[labels]
    faces[flip] = faces[flip][:, ::-1]
    return Mesh(mesh.vertices, faces)


def to_manifold(mesh: Mesh):
    """The mesh as a manifold3d ``Manifold``, outward-facing; ``RepairError`` if it is not closed."""
    import manifold3d

    if len(mesh.faces) < 4:
        raise RepairError("repair_failed", "The mesh could not be made watertight.")
    mesh = orient_outward(mesh)
    m = manifold3d.Manifold(
        manifold3d.Mesh(
            vert_properties=np.ascontiguousarray(mesh.vertices, dtype=np.float32),
            tri_verts=np.ascontiguousarray(mesh.faces, dtype=np.uint32),
        )
    )
    if m.status() != manifold3d.Error.NoError or m.is_empty() or m.volume() <= 0:
        raise RepairError("repair_failed", "The mesh could not be made watertight.")
    return m


def from_manifold(m) -> Mesh:
    out = m.to_mesh()
    return Mesh(np.asarray(out.vert_properties, dtype=np.float64)[:, :3], np.asarray(out.tri_verts, dtype=np.int64))


def is_watertight(mesh: Mesh) -> bool:
    """Every edge has exactly two faces, running opposite ways."""
    if len(mesh.faces) == 0:
        return False
    he = mesh.faces[:, [0, 1, 1, 2, 2, 0]].reshape(-1, 2)
    width = int(mesh.faces.max()) + 1
    fwd = he[:, 0] * width + he[:, 1]
    rev = he[:, 1] * width + he[:, 0]
    return len(np.unique(fwd)) == len(fwd) and bool(np.isin(fwd, rev).all())


def repair(mesh: Mesh, *, bottom: bool) -> tuple[object, Repairs]:
    """Watertight and manifold: tidy, winding, holes (and the bottom cap). ``RepairError`` if not."""
    mesh = drop_non_manifold_edges(tidy(mesh))
    if len(mesh.faces) == 0:
        raise RepairError("mesh_empty", "The mesh has no surface.")
    mesh = fix_winding(mesh)
    closed, repairs = close(mesh, bottom=bottom)
    return to_manifold(closed), repairs


def cluster(mesh: Mesh, max_faces: int, check: Callable[[], None] = lambda: None) -> Mesh:
    """At most ``max_faces`` triangles by merging the vertices in each cell of a
    grid, for a mesh that is not a closed manifold (``simplify`` needs one)."""
    if len(mesh.faces) <= max_faces:
        return mesh
    lo, hi = mesh.vertices.min(axis=0), mesh.vertices.max(axis=0)
    cell = float(np.linalg.norm(hi - lo)) / 4096
    while True:
        check()
        keys = np.floor((mesh.vertices - lo) / cell).astype(np.int64)
        _, inverse = np.unique(keys, axis=0, return_inverse=True)
        inverse = inverse.reshape(-1)
        sums = np.zeros((inverse.max() + 1, 3))
        np.add.at(sums, inverse, mesh.vertices)
        counts = np.bincount(inverse)
        out = tidy(Mesh(sums / counts[:, None], inverse[mesh.faces]))
        if len(out.faces) <= max_faces:
            return out
        cell *= 1.5


def simplify(m, max_faces: int, check: Callable[[], None] = lambda: None):
    """``m`` with at most ``max_faces`` triangles, every surface moved as little as needed."""
    if m.num_tri() <= max_faces:
        return m
    lo, hi = 0.0, 1e-3
    lo_box, hi_box = m.bounding_box()[:3], m.bounding_box()[3:]
    diag = float(np.linalg.norm(np.subtract(hi_box, lo_box)))
    best = None
    while hi < diag:
        check()
        s = m.simplify(hi)
        if s.num_tri() <= max_faces:
            best = s
            break
        lo, hi = hi, hi * 2
    if best is None:
        raise RepairError("repair_failed", "The mesh could not be simplified.")
    for _ in range(10):
        check()
        mid = (lo + hi) / 2
        s = m.simplify(mid)
        if s.num_tri() <= max_faces:
            best, hi = s, mid
        else:
            lo = mid
    return best
