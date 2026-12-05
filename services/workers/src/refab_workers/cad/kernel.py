"""Building a checked design document with build123d on Open CASCADE (stage 4).

``design-document.md``, "Features" and "Mapping to the CAD kernel". Each
feature ``type`` and sketch ``shape`` maps to one fixed function in the
dispatch tables at the end of this module; nothing is looked up by a name
from the document, no text from it reaches the kernel, and no path in it is
opened (references come from the run's inputs, by the server's IDs).

Imported only after the document passed stages 1 to 3 (``check``).
"""

from __future__ import annotations

import logging
import math
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import numpy as np
from build123d import (
    Align,
    Axis,
    Box,
    Circle,
    Compound,
    Cone,
    Cylinder,
    GeomType,
    Kind,
    Location,
    Part,
    Plane,
    Polygon,
    Pos,
    Rectangle,
    RectangleRounded,
    RegularPolygon,
    SlotCenterToCenter,
    Solid,
    Sphere,
    Vector,
    extrude,
    import_step,
    revolve,
)
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepTools import BRepTools
from OCP.BRepBuilderAPI import (
    BRepBuilderAPI_MakeFace,
    BRepBuilderAPI_MakePolygon,
    BRepBuilderAPI_MakeSolid,
    BRepBuilderAPI_Sewing,
)
from OCP.gp import gp_Pnt
from OCP.ShapeFix import ShapeFix_Solid
from OCP.TopAbs import TopAbs_SHELL
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS

from ..mesh import meshio, repair
from ..mesh.meshio import Mesh
from .check import Checked, evaluate
from .errors import Code, KernelError

log = logging.getLogger("refab_workers.cad")

Path_ = list[str | int]

THROUGH_MM = 3000.0
"""A `through` hole is drilled this far: beyond any coordinate the document allows."""

MAX_SELECTED = 500
MAX_REFERENCE_TRIANGLES = 20_000
EXTREME_TOLERANCE_MM = 0.01
KEY_DECIMALS = 3
MAX_SOLIDS = 16
MAX_SIZE_MM = 1000.0

LINEAR_TOLERANCE_MM = 0.01
ANGULAR_TOLERANCE_RAD = 0.2

AXES = {"X": Vector(1, 0, 0), "Y": Vector(0, 1, 0), "Z": Vector(0, 0, 1)}
DIRECTIONS = {
    "+X": Vector(1, 0, 0), "-X": Vector(-1, 0, 0),
    "+Y": Vector(0, 1, 0), "-Y": Vector(0, -1, 0),
    "+Z": Vector(0, 0, 1), "-Z": Vector(0, 0, -1),
}
# The sketch planes of "Sketches": U, normal (V = normal × U).
PLANES = {
    "XY": (Vector(1, 0, 0), Vector(0, 0, 1)),
    "XZ": (Vector(1, 0, 0), Vector(0, -1, 0)),
    "YZ": (Vector(0, 1, 0), Vector(1, 0, 0)),
}
AXIS_INDEX = {"X": 0, "Y": 1, "Z": 2}


@dataclass
class Tool:
    """One solid a feature makes, and how it changes the part."""

    shape: Any
    mode: str


@dataclass
class Built:
    """The finished part."""

    part: Part
    solids: int
    warnings: list[tuple[str, str]] = field(default_factory=list)


class Builder:
    def __init__(self, checked: Checked, references: dict[str, Path],
                 check: Callable[[], None] = lambda: None) -> None:
        self.doc = checked.document
        self.params = checked.params
        self.references = references
        self.check = check
        self.part: Part | None = None
        self.bodies: dict[str, Any] = {}
        self.tools: dict[str, list[Tool]] = {}
        self.created: dict[str, tuple[set, set]] = {}
        self.sketch_docs = {s["id"]: (i, s) for i, s in enumerate(self.doc.get("sketches", []))}
        self.ref_docs = {r["id"]: r for r in self.doc.get("references", [])}
        self.feature_id: str | None = None
        self.path: Path_ = []
        self._sketches: dict[str, tuple[Any, Plane]] = {}
        self.local_profiles: dict[str, Any] = {}

    # ------------------------------------------------------------ values

    def v(self, value: Any) -> float:
        return evaluate(value, self.params)

    def p3(self, values: list[Any]) -> Vector:
        return Vector(*(self.v(x) for x in values))

    def fail(self, code: Code, message: str, path: Path_ | None = None) -> KernelError:
        return KernelError(code, self.path if path is None else path, message, self.feature_id)

    # ------------------------------------------------------------ the tree

    def build(self, progress: Callable[[int, int], None] = lambda i, n: None) -> Built:
        features = self.doc["features"]
        for i, f in enumerate(features):
            self.check()
            progress(i, len(features))
            self.feature_id, self.path = f["id"], ["features", i]
            before = _keys(self.part)
            try:
                FEATURES[f["type"]](self, f)
            except KernelError:
                raise
            except Exception as e:  # noqa: BLE001 - the kernel's own errors
                log.info("feature %d failed in the kernel: %s", i, type(e).__name__)
                raise self.fail(Code.geometry_failed, "The CAD kernel could not build this feature.") from None
            after = _keys(self.part)
            self.created[f["id"]] = (after[0] - before[0], after[1] - before[1])
        self.feature_id, self.path = None, []
        return self.finish()

    def finish(self) -> Built:
        part = self.part
        solids = part.solids() if part is not None else []
        if not solids or len(solids) > MAX_SOLIDS or not all(s.is_valid and s.volume > 0 for s in solids):
            raise KernelError(Code.result_not_solid, [], "The result is not 1 to 16 closed, valid solids.")
        size = _size(part)
        if any(s > MAX_SIZE_MM for s in size):
            raise KernelError(Code.result_too_large, [], "The result is larger than 1000 mm along an axis.")
        warnings = []
        if len(solids) > 1:
            warnings.append(("multiple_solids", "The part is made of more than one separate solid."))
        return Built(part, len(solids), warnings)

    def apply(self, tools: list[Tool], record: bool = True) -> None:
        """Combines each tool with the part by its mode; ``body`` tools are kept aside."""
        if record:
            self.tools[self.feature_id] = tools
        bodies = [t.shape for t in tools if t.mode == "body"]
        if bodies:
            self.bodies[self.feature_id] = _union(bodies)
        for mode in ("add", "cut", "intersect"):
            shapes = [t.shape for t in tools if t.mode == mode]
            if shapes:
                self.combine(mode, shapes)

    def combine(self, mode: str, shapes: list[Any]) -> None:
        if self.part is None:
            # Only an `add` can start the part (`empty_part` is refused before the kernel).
            self.part = _as_part(_union(shapes))
            return
        if mode == "add":
            self.part = _as_part(self.part + _union(shapes))
        elif mode == "cut":
            self.part = _as_part(self.part - _union(shapes))
        else:
            result = self.part
            for s in shapes:
                result = result & s
            self.part = _as_part(result)

    # ------------------------------------------------------------ solids

    def solid(self, shape: Any, f: dict[str, Any]) -> None:
        self.apply([Tool(shape, f.get("mode", "add"))])

    def box(self, f: dict[str, Any]) -> None:
        size, at = self.p3(f["size"]), self.p3(f["at"])
        anchor = f.get("anchor", "min")
        align = {
            "min": (Align.MIN, Align.MIN, Align.MIN),
            "center": (Align.CENTER, Align.CENTER, Align.CENTER),
            "bottom_center": (Align.CENTER, Align.CENTER, Align.MIN),
        }[anchor]
        self.solid(Pos(at) * Box(size.X, size.Y, size.Z, align=align), f)

    def cylinder(self, f: dict[str, Any]) -> None:
        plane = Plane(origin=self.p3(f["at"]), z_dir=AXES[f.get("axis", "Z")])
        shape = plane * Cylinder(self.v(f["diameter"]) / 2, self.v(f["height"]),
                                 align=(Align.CENTER, Align.CENTER, Align.MIN))
        self.solid(shape, f)

    def cone(self, f: dict[str, Any]) -> None:
        plane = Plane(origin=self.p3(f["at"]), z_dir=AXES[f.get("axis", "Z")])
        shape = plane * Cone(self.v(f["bottom_diameter"]) / 2, self.v(f["top_diameter"]) / 2,
                             self.v(f["height"]), align=(Align.CENTER, Align.CENTER, Align.MIN))
        self.solid(shape, f)

    def sphere(self, f: dict[str, Any]) -> None:
        self.solid(Pos(self.p3(f["at"])) * Sphere(self.v(f["diameter"]) / 2), f)

    def extrude(self, f: dict[str, Any]) -> None:
        profile, plane = self.sketch(f["sketch"])
        distance = self.v(f["distance"])
        direction = f.get("direction", "normal")
        if direction == "both":
            shape = extrude(profile, distance / 2, both=True)
        else:
            normal = plane.z_dir if direction == "normal" else -plane.z_dir
            shape = extrude(profile, distance, dir=normal)
        self.solid(shape, f)

    def revolve(self, f: dict[str, Any]) -> None:
        profile, plane = self.sketch(f["sketch"])
        local = self.local_profiles[f["sketch"]]
        box = local.bounding_box()
        lo, hi = (box.min.X, box.max.X) if f["axis"] == "v" else (box.min.Y, box.max.Y)
        if lo < -1e-6 and hi > 1e-6:
            raise self.fail(Code.geometry_failed, "The profile crosses the axis it turns about.",
                            [*self.path, "axis"])
        axis = Axis(plane.origin, plane.y_dir if f["axis"] == "v" else plane.x_dir)
        angle = self.v(f["angle"]) if "angle" in f else 360.0
        self.solid(revolve(profile, axis, angle), f)

    def import_(self, f: dict[str, Any]) -> None:
        name = f["reference"]
        ref = self.ref_docs[name]
        path = self.references.get(name)
        if path is None or not path.is_file():
            raise self.fail(Code.reference_invalid, "The referenced model was not given to the build.",
                            [*self.path, "reference"])
        if ref["kind"] == "step":
            shape = _read_step(path)
        else:
            shape = _read_mesh(path)
        if shape is None:
            raise self.fail(Code.reference_invalid, "The referenced model is not a closed, valid solid.",
                            [*self.path, "reference"])
        self.solid(shape, f)

    # ------------------------------------------------------------ sketches

    def sketch(self, name: str) -> tuple[Any, Plane]:
        if name not in self._sketches:
            index, sketch = self.sketch_docs[name]
            path: Path_ = ["sketches", index]
            profile = None
            for j, shape in enumerate(sketch["shapes"]):
                spath = [*path, "shapes", j]
                try:
                    made = SHAPES[shape["shape"]](self, shape, spath)
                except KernelError:
                    raise
                except Exception:  # noqa: BLE001
                    raise KernelError(Code.geometry_failed, spath, "The CAD kernel could not draw this shape.",
                                      self.feature_id) from None
                if shape.get("op", "add") == "subtract":
                    if profile is None:
                        raise KernelError(Code.geometry_failed, spath,
                                          "A sketch's first shape must add to the profile.", self.feature_id)
                    profile = profile - made
                else:
                    profile = made if profile is None else profile + made
            if profile is None or not profile.faces() or profile.area <= 0:
                raise KernelError(Code.geometry_failed, path, "The sketch's profile is empty.", self.feature_id)
            u, normal = PLANES[sketch["plane"]["base"]]
            offset = self.v(sketch["plane"]["offset"]) if "offset" in sketch["plane"] else 0.0
            plane = Plane(origin=normal * offset, x_dir=u, z_dir=normal)
            self.local_profiles[name] = profile
            self._sketches[name] = (plane * profile, plane)
        return self._sketches[name]

    def _placed(self, shape: dict[str, Any], made: Any) -> Any:
        cx, cy = (self.v(c) for c in shape["center"])
        return Pos(cx, cy) * made

    def rectangle(self, shape: dict[str, Any], path: Path_) -> Any:
        w, h = self.v(shape["width"]), self.v(shape["height"])
        angle = self.v(shape["angle"]) if "angle" in shape else 0.0
        if "corner_radius" in shape:
            made = RectangleRounded(w, h, self.v(shape["corner_radius"]), rotation=angle)
        else:
            made = Rectangle(w, h, rotation=angle)
        return self._placed(shape, made)

    def circle(self, shape: dict[str, Any], path: Path_) -> Any:
        return self._placed(shape, Circle(self.v(shape["diameter"]) / 2))

    def slot(self, shape: dict[str, Any], path: Path_) -> Any:
        angle = self.v(shape["angle"]) if "angle" in shape else 0.0
        return self._placed(shape, SlotCenterToCenter(self.v(shape["length"]), self.v(shape["width"]), rotation=angle))

    def regular_polygon(self, shape: dict[str, Any], path: Path_) -> Any:
        angle = self.v(shape["angle"]) if "angle" in shape else 0.0
        return self._placed(shape, RegularPolygon(self.v(shape["diameter"]) / 2, shape["sides"], rotation=angle))

    def polygon(self, shape: dict[str, Any], path: Path_) -> Any:
        points = [(self.v(p[0]), self.v(p[1])) for p in shape["points"]]
        if _self_intersects(points):
            raise KernelError(Code.geometry_failed, path, "The polygon crosses itself or repeats a point.",
                              self.feature_id)
        return Polygon(*points, align=None)

    # ------------------------------------------------------------ holes

    def hole(self, f: dict[str, Any]) -> None:
        direction = DIRECTIONS[f["axis"]]
        radius = self.v(f["diameter"]) / 2
        depth = THROUGH_MM if f["depth"] == "through" else self.v(f["depth"])
        base = (Align.CENTER, Align.CENTER, Align.MIN)
        tools = []
        for p in f["positions"]:
            plane = Plane(origin=self.p3(p), z_dir=direction)
            parts = [plane * Cylinder(radius, depth, align=base)]
            if "counterbore" in f:
                cb = f["counterbore"]
                parts.append(plane * Cylinder(self.v(cb["diameter"]) / 2, self.v(cb["depth"]), align=base))
            if "countersink" in f:
                cs = f["countersink"]
                top = self.v(cs["diameter"]) / 2
                height = (top - radius) / math.tan(math.radians(self.v(cs["angle"]) / 2))
                parts.append(plane * Cone(top, radius, height, align=base))
            tools.append(Tool(_union(parts), "cut"))
        self.apply(tools)

    # ------------------------------------------------------------ edges and faces

    def select(self, selector: dict[str, Any], key: str, faces: bool) -> list[Any]:
        path = [*self.path, key]
        candidates = (self.part.faces() if faces else self.part.edges()) if self.part is not None else []
        box = self.part.bounding_box(optimal=True) if self.part is not None else None
        chosen = []
        created = None
        if "created_by" in selector:
            created = self.created.get(selector["created_by"], (set(), set()))[1 if faces else 0]
        for item in candidates:
            if not self.matches(item, selector, faces, box, created):
                continue
            chosen.append(item)
            if len(chosen) > MAX_SELECTED:
                raise self.fail(Code.selection_too_large, "The selector matches more than 500 edges or faces.", path)
        if not chosen:
            raise self.fail(Code.selection_empty, "The selector matches nothing on the part.", path)
        return chosen

    def matches(self, item: Any, s: dict[str, Any], faces: bool, box: Any, created: set | None) -> bool:
        kind = s.get("kind", "any")
        geom = item.geom_type
        if faces:
            if kind == "plane" and geom != GeomType.PLANE:
                return False
            if kind == "cylinder" and geom != GeomType.CYLINDER:
                return False
            if "normal" in s:
                if geom != GeomType.PLANE or (item.normal_at() - DIRECTIONS[s["normal"]]).length > 1e-6:
                    return False
        else:
            if kind == "line" and geom != GeomType.LINE:
                return False
            if kind == "circle" and geom != GeomType.CIRCLE:
                return False
            if "parallel_to" in s:
                if geom != GeomType.LINE:
                    return False
                d = (item @ 1) - (item @ 0)
                if d.length == 0 or d.normalized().cross(AXES[s["parallel_to"]]).length > 1e-6:
                    return False
        ib = item.bounding_box(optimal=True)
        if "extreme" in s:
            a = AXIS_INDEX[s["extreme"]["axis"]]
            lo, hi = _xyz(ib.min)[a], _xyz(ib.max)[a]
            if s["extreme"]["side"] == "min":
                if hi > _xyz(box.min)[a] + EXTREME_TOLERANCE_MM:
                    return False
            elif lo < _xyz(box.max)[a] - EXTREME_TOLERANCE_MM:
                return False
        if "within" in s:
            low = [self.v(x) for x in s["within"]["min"]]
            high = [self.v(x) for x in s["within"]["max"]]
            if any(m < low[i] or n > high[i] for i, (m, n) in enumerate(zip(_xyz(ib.min), _xyz(ib.max)))):
                return False
        if created is not None and _key(item, faces) not in created:
            return False
        return True

    def per_solid(self, items: list[Any], faces: bool, op: Callable[[Any, list[Any]], Any]) -> None:
        chosen = set(items)
        solids = []
        for solid in self.part.solids():
            mine = [x for x in (solid.faces() if faces else solid.edges()) if x in chosen]
            result = op(solid, mine) if mine else solid
            if not result.is_valid:
                raise self.fail(Code.geometry_failed, "The CAD kernel could not build this feature.")
            solids.extend(result.solids())
        self.part = _as_part(Compound(solids))

    def fillet(self, f: dict[str, Any]) -> None:
        edges = self.select(f["edges"], "edges", faces=False)
        radius = self.v(f["radius"])
        self.per_solid(edges, False, lambda solid, mine: solid.fillet(radius, mine))

    def chamfer(self, f: dict[str, Any]) -> None:
        edges = self.select(f["edges"], "edges", faces=False)
        distance = self.v(f["distance"])
        self.per_solid(edges, False, lambda solid, mine: solid.chamfer(distance, None, mine))

    def shell(self, f: dict[str, Any]) -> None:
        faces = self.select(f["open_faces"], "open_faces", faces=True)
        thickness = self.v(f["thickness"])
        self.per_solid(faces, True, lambda solid, mine: solid.offset_3d(mine, -thickness, kind=Kind.INTERSECTION))

    # ------------------------------------------------------------ patterns and booleans

    def pattern(self, f: dict[str, Any], transforms: list[Callable[[Any], Any]]) -> None:
        originals = [t for name in f["source"] for t in self.tools.get(name, [])]
        copies = [Tool(move(t.shape), t.mode) for move in transforms for t in originals]
        self.tools[f["id"]] = originals + copies
        bodies = [t.shape for t in originals + copies if t.mode == "body"]
        if bodies:
            self.bodies[f["id"]] = _union(bodies)
        self.apply([c for c in copies if c.mode != "body"], record=False)

    def count(self, f: dict[str, Any]) -> int:
        c = f["count"]
        return c if isinstance(c, int) else int(self.params[c["param"]])

    def linear_pattern(self, f: dict[str, Any]) -> None:
        direction = self.p3(f["direction"]).normalized() * self.v(f["spacing"])
        moves = [_mover(Location(direction * i)) for i in range(1, self.count(f))]
        self.pattern(f, moves)

    def circular_pattern(self, f: dict[str, Any]) -> None:
        n = self.count(f)
        angle = self.v(f["angle"]) if "angle" in f else 360.0
        step = angle / n if angle >= 360.0 else angle / (n - 1)
        axis = Axis(self.p3(f["axis"]["origin"]), AXES[f["axis"]["direction"]])
        self.pattern(f, [_rotator(axis, step * i) for i in range(1, n)])

    def mirror(self, f: dict[str, Any]) -> None:
        u, normal = PLANES[f["plane"]["base"]]
        offset = self.v(f["plane"]["offset"]) if "offset" in f["plane"] else 0.0
        plane = Plane(origin=normal * offset, x_dir=u, z_dir=normal)
        self.pattern(f, [lambda shape: shape.mirror(plane)])

    def boolean(self, f: dict[str, Any]) -> None:
        joined = _union([self.bodies[name] for name in f["bodies"]])
        self.combine(f["operation"], [joined])


def _mover(location: Location) -> Callable[[Any], Any]:
    return lambda shape: shape.moved(location)


def _rotator(axis: Axis, angle: float) -> Callable[[Any], Any]:
    return lambda shape: shape.rotate(axis, angle)


def _xyz(v: Vector) -> tuple[float, float, float]:
    return (v.X, v.Y, v.Z)


def _union(shapes: list[Any]) -> Any:
    if len(shapes) == 1:
        return shapes[0]
    return shapes[0].fuse(*shapes[1:]).clean()


def _as_part(shape: Any) -> Part:
    if isinstance(shape, Part):
        return shape
    return Part(Compound(shape.solids()).wrapped)


def _size(part: Any) -> tuple[float, float, float]:
    b = part.bounding_box(optimal=True)
    return (b.max.X - b.min.X, b.max.Y - b.min.Y, b.max.Z - b.min.Z)


def _key(item: Any, faces: bool) -> tuple:
    """An edge or face compared by geometry, never by an internal index."""
    b = item.bounding_box(optimal=True)
    measure = item.area if faces else item.length
    return (str(item.geom_type), *(round(x, KEY_DECIMALS) + 0.0 for x in (*_xyz(b.min), *_xyz(b.max), measure)))


def _keys(part: Any) -> tuple[set, set]:
    if part is None:
        return set(), set()
    return {_key(e, False) for e in part.edges()}, {_key(f, True) for f in part.faces()}


def _self_intersects(points: list[tuple[float, float]]) -> bool:
    """Whether a closed polygon repeats a point or two of its edges cross."""
    n = len(points)
    if len({(round(x, 9), round(y, 9)) for x, y in points}) != n:
        return True
    p = np.array(points, dtype=np.float64)
    a, b = p, np.roll(p, -1, axis=0)

    def orient(o, q, r):
        return np.sign((q[..., 0] - o[..., 0]) * (r[..., 1] - o[..., 1]) - (q[..., 1] - o[..., 1]) * (r[..., 0] - o[..., 0]))

    for i in range(n):
        j = np.arange(n)
        others = (j != i) & (j != (i + 1) % n) & (j != (i - 1) % n)
        if not others.any():
            continue
        c, d = a[others], b[others]
        o1 = orient(a[i], b[i], c)
        o2 = orient(a[i], b[i], d)
        o3 = orient(c, d, a[i][None, :].repeat(len(c), 0))
        o4 = orient(c, d, b[i][None, :].repeat(len(c), 0))
        if np.any((o1 * o2 <= 0) & (o3 * o4 <= 0) & ~((o1 == 0) & (o2 == 0))):
            return True
    if abs(float(np.sum(a[:, 0] * b[:, 1] - b[:, 0] * a[:, 1]))) < 1e-12:
        return True
    return False


def _read_step(path: Path) -> Any | None:
    try:
        shape = import_step(path)
    except Exception:  # noqa: BLE001 - a STEP file the kernel cannot read
        return None
    solids = shape.solids()
    if not solids or not all(s.is_valid and s.volume > 0 for s in solids):
        return None
    return _as_part(Compound(solids))


def mesh_to_solid(mesh: Mesh) -> Any | None:
    """A closed triangle mesh as a B-rep solid of planar faces (sewn)."""
    sew = BRepBuilderAPI_Sewing(1e-6)
    points = [gp_Pnt(*(float(c) for c in p)) for p in mesh.vertices]
    for a, b, c in mesh.faces:
        polygon = BRepBuilderAPI_MakePolygon(points[a], points[b], points[c], True)
        sew.Add(BRepBuilderAPI_MakeFace(polygon.Wire(), True).Face())
    sew.Perform()
    explorer = TopExp_Explorer(sew.SewedShape(), TopAbs_SHELL)
    if not explorer.More():
        return None
    fix = ShapeFix_Solid(BRepBuilderAPI_MakeSolid(TopoDS.Shell(explorer.Current())).Solid())
    fix.Perform()
    solid = Solid(fix.Solid())
    if not solid.is_valid or solid.volume <= 0:
        return None
    return solid


def _read_mesh(path: Path) -> Any | None:
    try:
        mesh = repair.tidy(meshio.read(path))
    except meshio.MeshReadError:
        return None
    if not 4 <= len(mesh.faces) <= MAX_REFERENCE_TRIANGLES or not repair.is_watertight(mesh):
        return None
    try:
        return mesh_to_solid(repair.orient_outward(mesh))
    except Exception:  # noqa: BLE001
        return None


def tessellate(shape: Any, linear: float = LINEAR_TOLERANCE_MM, angular: float = ANGULAR_TOLERANCE_RAD) -> Mesh:
    """The shape as one closed triangle mesh (coincident vertices merged), with
    ``linear`` mm and ``angular`` radians of deflection (absolute, not relative
    to each edge, and never an earlier, coarser triangulation)."""
    vertices: list[np.ndarray] = []
    faces: list[np.ndarray] = []
    offset = 0
    for solid in shape.solids():
        BRepTools.Clean_s(solid.wrapped)
        BRepMesh_IncrementalMesh(solid.wrapped, linear, False, angular, True)
        pts, tris = solid.tessellate(linear, angular)
        v = np.array([(p.X, p.Y, p.Z) for p in pts], dtype=np.float64).reshape(-1, 3)
        t = np.array(tris, dtype=np.int64).reshape(-1, 3)
        vertices.append(v)
        faces.append(t + offset)
        offset += len(v)
    if not faces:
        return Mesh(np.zeros((0, 3)), np.zeros((0, 3), dtype=np.int64))
    return repair.tidy(Mesh(np.concatenate(vertices), np.concatenate(faces)))


FEATURES: dict[str, Callable[[Builder, dict[str, Any]], None]] = {
    "box": Builder.box,
    "cylinder": Builder.cylinder,
    "cone": Builder.cone,
    "sphere": Builder.sphere,
    "extrude": Builder.extrude,
    "revolve": Builder.revolve,
    "import": Builder.import_,
    "hole": Builder.hole,
    "fillet": Builder.fillet,
    "chamfer": Builder.chamfer,
    "shell": Builder.shell,
    "linear_pattern": Builder.linear_pattern,
    "circular_pattern": Builder.circular_pattern,
    "mirror": Builder.mirror,
    "boolean": Builder.boolean,
}
"""Each feature ``type`` and the one function that builds it."""

SHAPES: dict[str, Callable[[Builder, dict[str, Any], Path_], Any]] = {
    "rectangle": Builder.rectangle,
    "circle": Builder.circle,
    "slot": Builder.slot,
    "regular_polygon": Builder.regular_polygon,
    "polygon": Builder.polygon,
}
"""Each sketch ``shape`` and the one function that draws it."""
