"""The scale check of ``mesh.clean_scale`` (``photos-to-cad.md``, "Checking the scale").

The engine pack scaled the reconstruction to the scale card's markers; this
checks that scale, it does not make it. From the placed markers (each one's
card position and reconstructed centre, both mm):

- ``markers_used``: the markers placed; fewer than 4, or spanning less than
  100 mm on the card, is ``scale_card_not_found``;
- ``pair_spread_pct``: for every pair at least 40 mm apart on the card, the
  ratio of their card distance to their reconstructed distance; the median
  absolute deviation of the ratios as a percentage of their median;
- ``scale_error_pct``: how far the median ratio is from 1, percent (the
  scale itself; with the engine pack's own fit it is near 0);
- ``plane_rms_mm``: the reconstructed centres' RMS distance from their
  best-fit plane.

The confidence band is the best one whose every limit holds; the spread
limit applies to both the spread and the scale error. Past the ``low``
limits the run is refused (``scale_inconsistent``).
"""

from __future__ import annotations

from dataclasses import dataclass
from itertools import combinations

import numpy as np

from ..protocol import models

MIN_MARKERS = 4
MIN_SPAN_MM = 100.0
MIN_PAIR_MM = 40.0


@dataclass(frozen=True)
class Band:
    confidence: models.WorkerConfidence
    min_markers: int
    max_spread_pct: float
    max_plane_rms_mm: float


BANDS = (
    Band(models.WorkerConfidence.high, 8, 0.5, 0.3),
    Band(models.WorkerConfidence.medium, 4, 1.5, 1.0),
    Band(models.WorkerConfidence.low, 4, 3.0, 2.0),
)
"""``photos-to-cad.md``, "Checking the scale" (to confirm on test scans)."""


class ScaleError(Exception):
    """The scale check refused the markers: ``code`` is the error code."""

    def __init__(self, code: models.WorkerErrorCode, message: str, detail: dict | None = None) -> None:
        super().__init__(message)
        self.code = code
        self.message = message
        self.detail = detail


@dataclass(frozen=True)
class ScaleReport:
    mm_per_unit: float
    markers_used: int
    pair_spread_pct: float
    scale_error_pct: float
    plane_rms_mm: float
    confidence: models.WorkerConfidence

    def check(self) -> models.WorkerScaleCheck:
        return models.WorkerScaleCheck(
            mm_per_unit=self.mm_per_unit,
            markers_used=self.markers_used,
            pair_spread_pct=round(self.pair_spread_pct, 4),
            plane_rms_mm=round(self.plane_rms_mm, 4),
            confidence=self.confidence,
        )


def check_scale(markers: models.WorkerMarkers) -> ScaleReport:
    """The scale report, or ``ScaleError``."""
    seen: set[int] = set()
    placed = []
    for m in markers.markers:
        if m.marker_id in seen:
            raise ScaleError(models.WorkerErrorCode.input_invalid, "The markers file names a marker twice.")
        seen.add(m.marker_id)
        if np.isfinite(m.card).all() and np.isfinite(m.point).all():
            placed.append(m)
    card = np.array([m.card for m in placed], dtype=np.float64).reshape(-1, 2)
    point = np.array([m.point for m in placed], dtype=np.float64).reshape(-1, 3)
    n = len(placed)
    span = max((float(np.linalg.norm(card[i] - card[j])) for i, j in combinations(range(n), 2)), default=0.0)
    if n < MIN_MARKERS or span < MIN_SPAN_MM:
        raise ScaleError(
            models.WorkerErrorCode.scale_card_not_found,
            "The scale card was not seen well enough: too few of its markers were placed.",
            {"markers_used": n, "span_mm": round(span, 3)},
        )

    ratios = []
    for i, j in combinations(range(n), 2):
        on_card = float(np.linalg.norm(card[i] - card[j]))
        rebuilt = float(np.linalg.norm(point[i] - point[j]))
        if on_card >= MIN_PAIR_MM and rebuilt > 0:
            ratios.append(on_card / rebuilt)
    r = np.array(ratios)
    median = float(np.median(r))
    spread = float(np.median(np.abs(r - median)) / median * 100.0)
    scale_error = abs(median - 1.0) * 100.0

    centred = point - point.mean(axis=0)
    smallest = float(np.linalg.svd(centred, compute_uv=False)[-1])
    plane_rms = smallest / float(np.sqrt(n))

    worst = max(spread, scale_error)
    for band in BANDS:
        if n >= band.min_markers and worst <= band.max_spread_pct and plane_rms <= band.max_plane_rms_mm:
            return ScaleReport(markers.mm_per_unit, n, spread, scale_error, plane_rms, band.confidence)
    raise ScaleError(
        models.WorkerErrorCode.scale_inconsistent,
        "The scale card's markers disagree: the card seems to have moved or bent.",
        {"markers_used": n, "pair_spread_pct": round(spread, 4), "scale_error_pct": round(scale_error, 4),
         "plane_rms_mm": round(plane_rms, 4)},
    )
