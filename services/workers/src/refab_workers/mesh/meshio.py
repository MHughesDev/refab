"""Reading and writing meshes: PLY, STL, OBJ and 3MF in; STL and GLB out.

A mesh here is two arrays: ``vertices`` (``(n, 3)`` float64, mm) and
``faces`` (``(m, 3)`` int64, counter-clockwise seen from outside). PLY, STL
and OBJ are read with trimesh (MIT); 3MF with the standard library (trimesh
needs networkx and lxml for it). STL and GLB are written here: the GLB is
the mesh as it is, in mm with Z up, like the CAD worker's preview, which the
app turns to its Y up (``apps/mobile/src/capture/scene.ts``).
"""

from __future__ import annotations

import io
import json
import struct
import zipfile
from dataclasses import dataclass
from pathlib import Path
from xml.etree import ElementTree

import numpy as np

MAX_3MF_PART_BYTES = 1 << 30
"""A 3MF's model part may unpack to at most this much (a zip bomb is refused)."""


class MeshReadError(ValueError):
    """The file is not a mesh of the format its name gives."""


@dataclass
class Mesh:
    vertices: np.ndarray
    faces: np.ndarray

    @property
    def face_count(self) -> int:
        return int(len(self.faces))


def read(path: Path) -> Mesh:
    """The mesh in ``path``, by its extension. Raises ``MeshReadError``."""
    ext = path.suffix.lower().lstrip(".")
    if ext not in ("ply", "stl", "obj", "3mf"):
        raise MeshReadError(f"a .{ext} file is not a mesh this worker reads")
    try:
        if ext == "3mf":
            vertices, faces = _read_3mf(path)
        else:
            vertices, faces = _read_trimesh(path, ext)
    except MeshReadError:
        raise
    except Exception as e:  # noqa: BLE001 - any parser failure is a bad input
        raise MeshReadError(f"the .{ext} file could not be read ({type(e).__name__})") from e
    vertices = np.asarray(vertices, dtype=np.float64).reshape(-1, 3)
    faces = np.asarray(faces, dtype=np.int64).reshape(-1, 3)
    if len(faces) and (faces.min() < 0 or faces.max() >= len(vertices)):
        raise MeshReadError("a face names a vertex that does not exist")
    if not np.isfinite(vertices).all():
        raise MeshReadError("a vertex is not a finite number")
    return Mesh(vertices, faces)


def _read_trimesh(path: Path, ext: str) -> tuple[np.ndarray, np.ndarray]:
    import trimesh

    with open(path, "rb") as f:
        loaded = trimesh.load(f, file_type=ext, process=False, force="mesh")
    if not isinstance(loaded, trimesh.Trimesh):
        raise MeshReadError(f"the .{ext} file holds no triangle mesh")
    return np.asarray(loaded.vertices), np.asarray(loaded.faces)


_NS = "{http://schemas.microsoft.com/3dmanufacturing/core/2015/02}"


def _read_3mf(path: Path) -> tuple[np.ndarray, np.ndarray]:
    """The build items of a 3MF's model part, with their transforms."""
    with zipfile.ZipFile(path) as z:
        names = [n for n in z.namelist() if n.lower().endswith(".model")]
        if not names:
            raise MeshReadError("the 3MF holds no model part")
        name = "3D/3dmodel.model" if "3D/3dmodel.model" in names else names[0]
        if z.getinfo(name).file_size > MAX_3MF_PART_BYTES:
            raise MeshReadError("the 3MF's model part is too large")
        root = ElementTree.fromstring(z.read(name))
    objects: dict[str, ElementTree.Element] = {}
    for obj in root.iter(f"{_NS}object"):
        objects[obj.get("id", "")] = obj

    parts_v: list[np.ndarray] = []
    parts_f: list[np.ndarray] = []
    count = 0

    def add(obj_id: str, transform: np.ndarray, depth: int) -> None:
        nonlocal count
        obj = objects.get(obj_id)
        if obj is None or depth > 16:
            raise MeshReadError("the 3MF names an object it does not hold")
        mesh = obj.find(f"{_NS}mesh")
        if mesh is not None:
            vs = mesh.find(f"{_NS}vertices")
            ts = mesh.find(f"{_NS}triangles")
            if vs is None or ts is None:
                raise MeshReadError("a 3MF mesh has no vertices or triangles")
            v = np.array([[float(e.get("x")), float(e.get("y")), float(e.get("z"))] for e in vs], dtype=np.float64)
            t = np.array([[int(e.get("v1")), int(e.get("v2")), int(e.get("v3"))] for e in ts], dtype=np.int64)
            v = v.reshape(-1, 3) @ transform[:3, :3].T + transform[:3, 3]
            parts_v.append(v)
            parts_f.append(t.reshape(-1, 3) + count)
            count += len(v)
        comps = obj.find(f"{_NS}components")
        if comps is not None:
            for c in comps.findall(f"{_NS}component"):
                add(c.get("objectid", ""), transform @ _matrix(c.get("transform")), depth + 1)

    build = root.find(f"{_NS}build")
    items = build.findall(f"{_NS}item") if build is not None else []
    if not items:
        raise MeshReadError("the 3MF has no build items")
    for item in items:
        add(item.get("objectid", ""), _matrix(item.get("transform")), 0)
    if not parts_v:
        raise MeshReadError("the 3MF holds no mesh")
    return np.concatenate(parts_v), np.concatenate(parts_f)


def _matrix(text: str | None) -> np.ndarray:
    m = np.eye(4)
    if text:
        values = [float(x) for x in text.split()]
        if len(values) != 12:
            raise MeshReadError("a 3MF transform is not 12 numbers")
        m[:3, :3] = np.array(values[:9]).reshape(3, 3).T
        m[:3, 3] = values[9:12]
    return m


# ------------------------------------------------------------ writing


def face_normals(vertices: np.ndarray, faces: np.ndarray) -> np.ndarray:
    tri = vertices[faces]
    n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    length = np.linalg.norm(n, axis=1, keepdims=True)
    return np.divide(n, length, out=np.zeros_like(n), where=length > 0)


def write_stl(mesh: Mesh, path: Path) -> None:
    """Binary STL, mm."""
    n = len(mesh.faces)
    record = np.zeros(n, dtype=[("normal", "<f4", 3), ("v", "<f4", (3, 3)), ("attr", "<u2")])
    record["normal"] = face_normals(mesh.vertices, mesh.faces)
    record["v"] = mesh.vertices[mesh.faces]
    with open(path, "wb") as f:
        f.write(b"Refab mesh worker, binary STL, millimetres".ljust(80, b" "))
        f.write(struct.pack("<I", n))
        f.write(record.tobytes())


def write_glb(mesh: Mesh, path: Path) -> None:
    """A binary glTF 2.0 with one mesh (positions and indices), mm, Z up."""
    positions = mesh.vertices.astype("<f4")
    indices = mesh.faces.astype("<u4").ravel()
    pos_bytes = positions.tobytes()
    idx_bytes = indices.tobytes()
    binary = pos_bytes + idx_bytes
    binary += b"\0" * (-len(binary) % 4)
    lo = positions.min(axis=0) if len(positions) else np.zeros(3)
    hi = positions.max(axis=0) if len(positions) else np.zeros(3)
    doc = {
        "asset": {"version": "2.0", "generator": "Refab mesh worker"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": len(positions), "type": "VEC3",
             "min": [float(x) for x in lo], "max": [float(x) for x in hi]},
            {"bufferView": 1, "componentType": 5125, "count": len(indices), "type": "SCALAR"},
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": len(pos_bytes), "target": 34962},
            {"buffer": 0, "byteOffset": len(pos_bytes), "byteLength": len(idx_bytes), "target": 34963},
        ],
        "buffers": [{"byteLength": len(binary)}],
    }
    text = json.dumps(doc, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    out = io.BytesIO()
    out.write(struct.pack("<III", 0x46546C67, 2, 12 + 8 + len(text) + 8 + len(binary)))
    out.write(struct.pack("<II", len(text), 0x4E4F534A))
    out.write(text)
    out.write(struct.pack("<II", len(binary), 0x004E4942))
    out.write(binary)
    path.write_bytes(out.getvalue())
