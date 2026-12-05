"""The mesh worker (P1-07): ``mesh.clean_scale``, ``mesh.prepare`` and ``mesh.measure``.

``docs/specs/photos-to-cad.md``, "Mesh cleanup and scaling", and
``docs/specs/worker-protocol.md``, "Tasks". Permissive libraries only
(ADR-0032): NumPy, trimesh (reading PLY, STL and OBJ) and manifold3d
(triangulating caps, the manifold check, simplification). The task
functions live in ``tasks``; they are imported only when a run asks for one.
"""

from __future__ import annotations

from typing import Any


def clean_scale(ctx: Any) -> Any:
    from .tasks import clean_scale as run

    return run(ctx)


def prepare(ctx: Any) -> Any:
    from .tasks import prepare as run

    return run(ctx)


def measure(ctx: Any) -> Any:
    from .tasks import measure as run

    return run(ctx)
