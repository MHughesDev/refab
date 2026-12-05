"""The CAD worker (P1-08): ``cad.build`` and ``cad.inspect``.

``docs/specs/design-document.md`` and ``docs/specs/worker-protocol.md``,
"Tasks" (ADR-0031, ADR-0032). The model never writes code that runs: a
design document is data, checked against its schema and limits (``check``)
before the CAD kernel is imported, then interpreted by a fixed dispatch
table of build123d operations on Open CASCADE (``kernel``). A part larger
than the target printer is cut into pieces with joints (``split``, ADR-0033).

Nothing here evaluates text as code, looks up a name taken from the
document, opens a path from it or starts a process for it; a test checks
this package's source for those calls. The task functions live in ``tasks``
and are imported only when a run asks for one.
"""

from __future__ import annotations

from typing import Any


def build(ctx: Any) -> Any:
    from .tasks import build as run

    return run(ctx)


def inspect(ctx: Any) -> Any:
    from .tasks import inspect as run

    return run(ctx)
