"""The files the photogrammetry worker reads and writes.

- JPEG headers: a photo's size, from its start-of-frame segment (the file is
  never decoded);
- CCTag descriptors: ``<view>.cctag3.desc`` as AliceVision writes them (an
  unsigned 64-bit count, then 128 bytes per marker), the marker's ID being
  the one byte that is 255 (AliceVision's ``getCCTagId``);
- SfM data as AliceVision's JSON (``.sfm``): views, poses and landmarks, with
  numbers written as strings or as numbers;
- the mesh: AliceVision's OBJ read, a binary little-endian PLY of triangles
  written.

Standard library and NumPy only.
"""

from __future__ import annotations

import json
import struct
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import numpy as np

CCTAG_DESC_BYTES = 128


class FormatError(Exception):
    """A file is not in the format expected."""


# ------------------------------------------------------------ JPEG


_SOF = {0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF}


def jpeg_size(path: Path) -> tuple[int, int]:
    """``(width, height)`` from a JPEG's start-of-frame segment."""
    with open(path, "rb") as f:
        if f.read(2) != b"\xff\xd8":
            raise FormatError("not a JPEG")
        while True:
            byte = f.read(1)
            while byte == b"\xff":  # fill bytes
                byte = f.read(1)
            if not byte:
                raise FormatError("no frame header")
            marker = byte[0]
            if marker in (0x01,) or 0xD0 <= marker <= 0xD9:
                if marker == 0xD9:
                    raise FormatError("no frame header")
                continue  # no length
            raw = f.read(2)
            if len(raw) != 2:
                raise FormatError("truncated")
            (length,) = struct.unpack(">H", raw)
            if length < 2:
                raise FormatError("bad segment")
            if marker in _SOF:
                body = f.read(5)
                if len(body) != 5:
                    raise FormatError("truncated")
                height, width = struct.unpack(">HH", body[1:5])
                if not width or not height:
                    raise FormatError("no size")
                return width, height
            f.seek(length - 2, 1)


# ------------------------------------------------------------ CCTag


def cctag_id(desc: bytes) -> int | None:
    """A CCTag descriptor's marker ID: the index of its one 255 byte, all
    others 0; ``None`` for anything else."""
    found = None
    for i, value in enumerate(desc):
        if value == 255:
            if found is not None:
                return None
            found = i
        elif value != 0:
            return None
    return found


def read_cctag_ids(path: Path) -> list[int | None]:
    """The marker ID of each feature in a ``.cctag3.desc`` file, in order."""
    data = path.read_bytes()
    if len(data) < 8:
        raise FormatError("truncated descriptor file")
    (count,) = struct.unpack("<Q", data[:8])
    if len(data) != 8 + count * CCTAG_DESC_BYTES:
        raise FormatError("descriptor file size does not match its count")
    return [cctag_id(data[8 + i * CCTAG_DESC_BYTES : 8 + (i + 1) * CCTAG_DESC_BYTES]) for i in range(count)]


def write_cctag_desc(path: Path, ids: list[int]) -> None:
    """A ``.cctag3.desc`` file of these marker IDs (for tests and the fake engine)."""
    out = bytearray(struct.pack("<Q", len(ids)))
    for marker in ids:
        desc = bytearray(CCTAG_DESC_BYTES)
        desc[marker] = 255
        out += desc
    path.write_bytes(bytes(out))


# ------------------------------------------------------------ SfM JSON


def _num(value: Any) -> float:
    return float(value)


def _id(value: Any) -> str:
    return str(int(value)) if not isinstance(value, str) else value


@dataclass(frozen=True)
class Landmark:
    desc_type: str
    point: tuple[float, float, float]
    observations: tuple[tuple[str, int], ...]
    """(view ID, feature index) of each observation."""


@dataclass
class SfM:
    views: dict[str, dict[str, Any]]
    """By view ID."""
    centres: dict[str, np.ndarray]
    """Each pose's camera centre, by pose ID."""
    landmarks: list[Landmark]

    def registered(self) -> list[str]:
        """The view IDs the reconstruction placed (their pose is known)."""
        return [v for v, view in self.views.items() if _id(view.get("poseId", v)) in self.centres]

    def view_centres(self) -> dict[str, np.ndarray]:
        return {v: self.centres[_id(self.views[v].get("poseId", v))] for v in self.registered()}


def read_sfm(path: Path) -> SfM:
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        views = {_id(v["viewId"]): v for v in raw.get("views", [])}
        centres = {
            _id(p["poseId"]): np.array([_num(c) for c in p["pose"]["transform"]["center"]], dtype=np.float64)
            for p in raw.get("poses", [])
        }
        landmarks = [
            Landmark(
                desc_type=str(lm.get("descType", "")),
                point=tuple(_num(c) for c in lm["X"]),  # type: ignore[arg-type]
                observations=tuple(
                    (_id(o["observationId"]), int(o["featureId"])) for o in lm.get("observations", [])
                ),
            )
            for lm in raw.get("structure", [])
        ]
    except (OSError, ValueError, KeyError, TypeError) as e:
        raise FormatError(f"unreadable SfM file {path.name}: {e}") from None
    return SfM(views=views, centres=centres, landmarks=landmarks)


# ------------------------------------------------------------ meshes


def read_obj(path: Path) -> tuple[np.ndarray, np.ndarray]:
    """Vertices (n x 3) and triangles (m x 3) of an OBJ; polygons are fanned."""
    vertices: list[tuple[float, float, float]] = []
    faces: list[tuple[int, int, int]] = []
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            for line in f:
                if line.startswith("v "):
                    parts = line.split()
                    vertices.append((float(parts[1]), float(parts[2]), float(parts[3])))
                elif line.startswith("f "):
                    idx = []
                    for token in line.split()[1:]:
                        i = int(token.split("/", 1)[0])
                        idx.append(i - 1 if i > 0 else len(vertices) + i)
                    for k in range(1, len(idx) - 1):
                        faces.append((idx[0], idx[k], idx[k + 1]))
    except (OSError, ValueError, IndexError) as e:
        raise FormatError(f"unreadable mesh: {e}") from None
    v = np.array(vertices, dtype=np.float64).reshape(-1, 3)
    t = np.array(faces, dtype=np.int64).reshape(-1, 3)
    if len(t) and (t.min() < 0 or t.max() >= len(v)):
        raise FormatError("a face names a vertex that is not there")
    return v, t


def write_ply(path: Path, vertices: np.ndarray, faces: np.ndarray) -> None:
    """A binary little-endian PLY: float vertices, triangles as uchar count + int indices."""
    header = (
        "ply\nformat binary_little_endian 1.0\ncomment Refab photogrammetry.reconstruct, mm, scale card frame\n"
        f"element vertex {len(vertices)}\nproperty float x\nproperty float y\nproperty float z\n"
        f"element face {len(faces)}\nproperty list uchar int vertex_indices\nend_header\n"
    ).encode("ascii")
    tri = np.zeros(len(faces), dtype=[("n", "u1"), ("i", "<i4", (3,))])
    tri["n"] = 3
    tri["i"] = faces
    with open(path, "wb") as f:
        f.write(header)
        f.write(np.ascontiguousarray(vertices, dtype="<f4").tobytes())
        f.write(tri.tobytes())
