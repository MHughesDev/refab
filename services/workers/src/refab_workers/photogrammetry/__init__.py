"""The photogrammetry worker (P1-06): ``photogrammetry.reconstruct``.

``docs/specs/photos-to-cad.md``, "Reconstruction", and
``docs/specs/worker-protocol.md``, "Tasks". Runs AliceVision's command-line
programs from the engine pack (ADR-0032, ADR-0034), one stage at a time, for
the pipeline of the attempt's compute tier; ships no engine and no marker
detector of its own. Modules:

- ``engine``: finding and checking the engine pack;
- ``pipeline``: each pipeline's stages, programs and command lines;
- ``formats``: JPEG headers, CCTag descriptors, SfM JSON, OBJ in and PLY out;
- ``card``: the scale card's layout (version 1);
- ``tasks``: the run itself (imported only when a run asks for it);
- ``scale_card``: the scale card's PDF and the script that draws it.
"""

from __future__ import annotations

from typing import Any


def reconstruct(ctx: Any) -> Any:
    from .tasks import reconstruct as run

    return run(ctx)
