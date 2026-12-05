"""Writing meshes: 3MF here; STL and GLB with the mesh worker's writers.

A 3MF (3D Manufacturing Format core specification) is a zip with three
parts: the content types, the relationship to the model, and the model: one
object per mesh, in millimetres, each placed on the build plate as it is.
Written with the standard library (no lib3mf).
"""

from __future__ import annotations

import zipfile
from pathlib import Path
from xml.sax.saxutils import quoteattr

import numpy as np

from ..mesh import meshio
from ..mesh.meshio import Mesh

CONTENT_TYPES = (
    '<?xml version="1.0" encoding="UTF-8"?>\n'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>'
    "</Types>"
)
RELS = (
    '<?xml version="1.0" encoding="UTF-8"?>\n'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Target="/3D/3dmodel.model" Id="rel0" '
    'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>'
    "</Relationships>"
)
CORE = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02"


def _number(x: float) -> str:
    return f"{x:.6f}".rstrip("0").rstrip(".") or "0"


def _object(index: int, name: str, mesh: Mesh) -> str:
    vertices = "".join(
        f'<vertex x="{_number(x)}" y="{_number(y)}" z="{_number(z)}"/>' for x, y, z in mesh.vertices.tolist()
    )
    triangles = "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in mesh.faces.tolist())
    return (
        f'<object id="{index}" name={quoteattr(name)} type="model"><mesh>'
        f"<vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh></object>"
    )


def write_3mf(meshes: list[tuple[str, Mesh]], path: Path) -> None:
    """A 3MF with one object per ``(name, mesh)``; names are ours, never the document's."""
    objects = "".join(_object(i, name, mesh) for i, (name, mesh) in enumerate(meshes, start=1))
    items = "".join(f'<item objectid="{i}"/>' for i in range(1, len(meshes) + 1))
    model = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        f'<model unit="millimeter" xml:lang="en-US" xmlns="{CORE}">'
        f"<resources>{objects}</resources><build>{items}</build></model>"
    )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES)
        z.writestr("_rels/.rels", RELS)
        z.writestr("3D/3dmodel.model", model)


def write_stl(mesh: Mesh, path: Path) -> None:
    meshio.write_stl(mesh, path)


def write_glb(mesh: Mesh, path: Path) -> None:
    meshio.write_glb(mesh, path)


def size(mesh: Mesh) -> tuple[float, float, float]:
    if len(mesh.vertices) == 0:
        return (0.0, 0.0, 0.0)
    lo, hi = mesh.vertices.min(axis=0), mesh.vertices.max(axis=0)
    return tuple(float(s) for s in np.round(hi - lo, 4))  # type: ignore[return-value]
