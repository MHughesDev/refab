"""Renders: PNG views of a mesh, drawn off-screen with NumPy (``worker-protocol.md``, "Renders").

An orthographic view with a z-buffer and flat shading, a light background,
and a scale bar in mm in the bottom-left corner. No display, no OpenGL, no
image library: the PNG is written with ``zlib``.
"""

from __future__ import annotations

import struct
import zlib
from collections.abc import Callable
from pathlib import Path

import numpy as np

from ..protocol.models import WorkerView
from .meshio import Mesh, face_normals

# Where each view looks from, and which way is up in the picture.
VIEWS: dict[WorkerView, tuple[tuple[float, float, float], tuple[float, float, float]]] = {
    WorkerView.iso: ((1.0, -1.0, 1.0), (0.0, 0.0, 1.0)),
    WorkerView.front: ((0.0, -1.0, 0.0), (0.0, 0.0, 1.0)),
    WorkerView.top: ((0.0, 0.0, 1.0), (0.0, 1.0, 0.0)),
    WorkerView.right: ((1.0, 0.0, 0.0), (0.0, 0.0, 1.0)),
}

BACKGROUND = np.array([245, 246, 248], dtype=np.float64)
PART = np.array([96, 148, 214], dtype=np.float64)
INK = np.array([40, 44, 52], dtype=np.uint8)
MARGIN = 0.08
BAR_ZONE = 0.12

_FONT = {  # 5 × 7, one string per row, for the scale bar's label
    "0": ["01110", "10001", "10011", "10101", "11001", "10001", "01110"],
    "1": ["00100", "01100", "00100", "00100", "00100", "00100", "01110"],
    "2": ["01110", "10001", "00001", "00010", "00100", "01000", "11111"],
    "3": ["11110", "00001", "00001", "01110", "00001", "00001", "11110"],
    "4": ["00010", "00110", "01010", "10010", "11111", "00010", "00010"],
    "5": ["11111", "10000", "11110", "00001", "00001", "10001", "01110"],
    "6": ["00110", "01000", "10000", "11110", "10001", "10001", "01110"],
    "7": ["11111", "00001", "00010", "00100", "01000", "01000", "01000"],
    "8": ["01110", "10001", "10001", "01110", "10001", "10001", "01110"],
    "9": ["01110", "10001", "10001", "01111", "00001", "00010", "01100"],
    ".": ["00000", "00000", "00000", "00000", "00000", "01100", "01100"],
    "m": ["00000", "00000", "11010", "10101", "10101", "10101", "10101"],
    " ": ["00000"] * 7,
}


def _basis(view: WorkerView) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    eye, up = (np.array(x, dtype=np.float64) for x in VIEWS[view])
    toward = eye / np.linalg.norm(eye)  # from the part to the viewer
    right = np.cross(up, toward)
    right /= np.linalg.norm(right)
    return right, np.cross(toward, right), toward


def nice_length(limit_mm: float) -> float:
    """The longest 1, 2 or 5 × 10ⁿ mm no longer than ``limit_mm``."""
    if limit_mm <= 0:
        return 1.0
    power = 10.0 ** np.floor(np.log10(limit_mm))
    for step in (5.0, 2.0, 1.0):
        if step * power <= limit_mm:
            return float(step * power)
    return float(power)


def render(mesh: Mesh, view: WorkerView, px: int, check: Callable[[], None] = lambda: None) -> tuple[np.ndarray, float]:
    """The view as an ``(px, px, 3)`` uint8 image, and the scale bar's length in mm."""
    right, up, toward = _basis(view)
    v = mesh.vertices
    sx, sy, depth = v @ right, v @ up, v @ toward
    image = np.empty((px, px, 3), dtype=np.float64)
    image[:] = BACKGROUND
    zbuf = np.full((px, px), -np.inf)
    span = max(float(np.ptp(sx)) if len(v) else 1.0, float(np.ptp(sy)) if len(v) else 1.0, 1e-6)
    usable = px * (1 - 2 * MARGIN - BAR_ZONE)
    scale = usable / span
    cx = (sx.max() + sx.min()) / 2 if len(v) else 0.0
    cy = (sy.max() + sy.min()) / 2 if len(v) else 0.0
    x = (sx - cx) * scale + px / 2
    y = px * MARGIN + usable / 2 - (sy - cy) * scale  # image rows grow downwards

    normals = face_normals(v, mesh.faces)
    light = toward + 0.6 * up + 0.3 * right
    light /= np.linalg.norm(light)
    shade = 0.28 + 0.72 * np.abs(normals @ light)
    colours = PART[None, :] * shade[:, None]

    tx, ty, tz = x[mesh.faces], y[mesh.faces], depth[mesh.faces]
    order = np.argsort(-tz.max(axis=1))  # near first: fewer pixels drawn twice
    for k, i in enumerate(order):
        if k % 4096 == 0:
            check()
        x0, x1 = tx[i].min(), tx[i].max()
        y0, y1 = ty[i].min(), ty[i].max()
        c0, c1 = max(int(np.ceil(x0 - 0.5)), 0), min(int(np.floor(x1 - 0.5)), px - 1)
        r0, r1 = max(int(np.ceil(y0 - 0.5)), 0), min(int(np.floor(y1 - 0.5)), px - 1)
        if c0 > c1 or r0 > r1:
            continue
        ax, ay, bx, by, qx, qy = tx[i][0], ty[i][0], tx[i][1], ty[i][1], tx[i][2], ty[i][2]
        det = (by - qy) * (ax - qx) + (qx - bx) * (ay - qy)
        if abs(det) < 1e-12:
            continue
        gx, gy = np.meshgrid(np.arange(c0, c1 + 1) + 0.5, np.arange(r0, r1 + 1) + 0.5)
        w0 = ((by - qy) * (gx - qx) + (qx - bx) * (gy - qy)) / det
        w1 = ((qy - ay) * (gx - qx) + (ax - qx) * (gy - qy)) / det
        w2 = 1 - w0 - w1
        inside = (w0 >= -1e-9) & (w1 >= -1e-9) & (w2 >= -1e-9)
        if not inside.any():
            continue
        z = w0 * tz[i][0] + w1 * tz[i][1] + w2 * tz[i][2]
        patch = zbuf[r0: r1 + 1, c0: c1 + 1]
        nearer = inside & (z > patch)
        patch[nearer] = z[nearer]
        image[r0: r1 + 1, c0: c1 + 1][nearer] = colours[i]

    out = np.clip(image, 0, 255).astype(np.uint8)
    bar_mm = nice_length(0.3 * px / scale)
    _scale_bar(out, bar_mm, bar_mm * scale)
    return out, bar_mm


def _scale_bar(image: np.ndarray, length_mm: float, length_px: float) -> None:
    px = image.shape[0]
    thick = max(2, px // 256)
    x0 = int(px * MARGIN)
    x1 = x0 + max(int(round(length_px)), 1)
    y = int(px * (1 - MARGIN * 0.6))
    image[y - thick: y, x0:x1] = INK
    tick = thick * 4
    image[y - tick: y, x0: x0 + thick] = INK
    image[y - tick: y, x1 - thick: x1] = INK
    label = f"{length_mm:g} mm"
    cell = max(1, px // 256)
    top = y - tick - 9 * cell
    left = x0
    for ch in label:
        glyph = _FONT.get(ch, _FONT[" "])
        for r, row in enumerate(glyph):
            for c, bit in enumerate(row):
                if bit == "1":
                    yy, xx = top + r * cell, left + c * cell
                    image[yy: yy + cell, xx: xx + cell] = INK
        left += 6 * cell


def write_png(image: np.ndarray, path: Path) -> None:
    """An 8-bit RGB PNG."""
    h, w, _ = image.shape
    raw = np.concatenate([np.zeros((h, 1), dtype=np.uint8), image.reshape(h, w * 3)], axis=1).tobytes()

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 6))
    png += chunk(b"IEND", b"")
    path.write_bytes(png)


def read_png_size(path: Path) -> tuple[int, int]:
    """Width and height from a PNG's header (for tests and checks)."""
    data = path.read_bytes()[:24]
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG")
    return struct.unpack(">II", data[16:24])
