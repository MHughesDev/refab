"""The scale card, version 1 (``photos-to-cad.md``, "The scale card").

All sizes in mm, in the card's own coordinates: origin at the frame's outer
bottom-left corner, X to the right along the bottom row, Y up the page. 12
markers from CCTag's three-ring bank (``cctag3``), IDs 0-11, each 30 mm
across, in a 180 x 240 mm frame with a 120 x 180 mm free area in the middle.
Each marker gives one point, its centre, at Z = 0.
"""

from __future__ import annotations

from itertools import combinations
from math import dist

CARD = "v1"

FRAME_MM = (180.0, 240.0)
"""The frame's width and height."""

FREE_AREA_MM = ((30.0, 30.0), (150.0, 210.0))
"""The free area's bottom-left and top-right corners."""

MARKER_DIAMETER_MM = 30.0
"""Each marker's outer ring."""

CHECK_BAR_MM = 100.0
"""The check bar's length when the card is printed at 100 %."""

MARKERS: dict[int, tuple[float, float]] = {
    # Bottom row.
    0: (15.0, 15.0), 1: (65.0, 15.0), 2: (115.0, 15.0), 3: (165.0, 15.0),
    # Top row.
    4: (15.0, 225.0), 5: (65.0, 225.0), 6: (115.0, 225.0), 7: (165.0, 225.0),
    # Left column.
    8: (15.0, 85.0), 9: (15.0, 155.0),
    # Right column.
    10: (165.0, 85.0), 11: (165.0, 155.0),
}
"""Each marker's centre, by its CCTag ID (the layout table)."""

MIN_MARKERS = 4
MIN_SPAN_MM = 100.0
"""``scale``: fewer markers placed, or spanning less on the card, is ``scale_card_not_found``."""


def positions(scale_bar_mm: float) -> dict[int, tuple[float, float]]:
    """The markers' card positions for a card whose check bar measured
    ``scale_bar_mm``: every position times ``scale_bar_mm / 100``."""
    factor = scale_bar_mm / CHECK_BAR_MM
    return {i: (x * factor, y * factor) for i, (x, y) in MARKERS.items()}


def span_mm(ids: list[int] | set[int], scale_bar_mm: float = CHECK_BAR_MM) -> float:
    """The largest distance on the card between two of these markers."""
    at = positions(scale_bar_mm)
    return max((dist(at[a], at[b]) for a, b in combinations(sorted(ids), 2)), default=0.0)
