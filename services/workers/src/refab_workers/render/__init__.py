"""Renders of ``cad.build`` and ``cad.inspect`` (``worker-protocol.md``, "Renders").

PNG, ``render_px`` square, views ``iso``, ``front``, ``top`` and ``right``,
drawn off-screen without a display, with a scale bar in mm. The library is
the mesh worker's NumPy rasteriser (``refab_workers.mesh.render``: an
orthographic view, a z-buffer and flat shading, written with ``zlib``), so
the CAD worker needs no image or OpenGL library: the part is tessellated
coarsely and drawn from at most ``MAX_FACES`` triangles.
"""

from __future__ import annotations

from collections.abc import Callable, Iterable
from pathlib import Path

from ..mesh import render as raster
from ..mesh import repair
from ..mesh.meshio import Mesh
from ..protocol.models import WorkerView

MAX_FACES = 60_000
"""Renders are drawn from a mesh of at most this many triangles."""


def renders(mesh: Mesh, views: Iterable[WorkerView], px: int, out_dir: Path,
            check: Callable[[], None] = lambda: None) -> list[tuple[str, str]]:
    """Writes ``out/render_<view>.png`` for each view once; returns ``(name, path)`` pairs."""
    drawn = repair.cluster(mesh, MAX_FACES, check) if len(mesh.faces) > MAX_FACES else mesh
    written = []
    for view in dict.fromkeys(views):
        image, _ = raster.render(drawn, view, px, check)
        name = f"render_{view.value}"
        raster.write_png(image, out_dir / f"{name}.png")
        written.append((name, f"out/{name}.png"))
    return written
