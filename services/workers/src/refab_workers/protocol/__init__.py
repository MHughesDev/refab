"""Refab protocol models (pydantic).

``models.py`` is generated from the Rust crate refab-protocol
(packages/protocol) by ``just schema``, through
packages/protocol/schema/protocol.schema.json; do not edit it. It holds the
bridge <-> hub protocol v0 (docs/specs/bridge-hub-protocol.md), the worker
protocol (docs/specs/worker-protocol.md) and the design document
(docs/specs/design-document.md).

``worker.py`` frames worker messages on the pipes; ``design.py`` checks a
design document (``parse_design_document``), adding what the models alone
do not hold.
"""

from .models import *  # noqa: F403
