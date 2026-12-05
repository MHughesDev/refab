"""The scale check on recorded markers with known positions (``worker-protocol.md``, "Tests", P1-07).

Each confidence band, ``scale_inconsistent`` (a bent card, a wrong scale)
and fewer than 4 markers, from the fixtures, and the band limits exactly
from markers built here.
"""

from __future__ import annotations

from pathlib import Path

import numpy as np
import pytest

from refab_workers.mesh.scale import ScaleError, check_scale
from refab_workers.protocol import models

C = models.WorkerConfidence
E = models.WorkerErrorCode

CARD_V1 = {
    0: (15, 15), 1: (65, 15), 2: (115, 15), 3: (165, 15),
    4: (15, 225), 5: (65, 225), 6: (115, 225), 7: (165, 225),
    8: (15, 85), 9: (15, 155), 10: (165, 85), 11: (165, 155),
}


def load(fixtures: Path, name: str) -> models.WorkerMarkers:
    return models.WorkerMarkers.model_validate_json((fixtures / f"markers_{name}.json").read_bytes())


def build(points: dict[int, tuple[float, float, float]]) -> models.WorkerMarkers:
    return models.WorkerMarkers.model_validate({
        "card": "v1", "scale_bar_mm": 100, "mm_per_unit": 12.5,
        "markers": [{"marker_id": i, "card": list(CARD_V1[i]), "point": list(p), "views": 10}
                    for i, p in points.items()],
    })


def exact(ids=CARD_V1) -> dict[int, tuple[float, float, float]]:
    return {i: (CARD_V1[i][0], CARD_V1[i][1], 0.0) for i in ids}


@pytest.mark.parametrize("name, confidence", [("high", C.high), ("medium", C.medium), ("low", C.low)])
def test_scale_check_each_confidence_band(fixtures: Path, name: str, confidence: models.WorkerConfidence) -> None:
    report = check_scale(load(fixtures, name))
    assert report.confidence == confidence
    check = report.check()
    assert check.mm_per_unit == 41.7
    assert check.markers_used == len(load(fixtures, name).markers)


def test_scale_check_high_band_numbers(fixtures: Path) -> None:
    report = check_scale(load(fixtures, "high"))
    assert report.markers_used == 12
    assert report.pair_spread_pct < 0.5
    assert report.plane_rms_mm < 0.3


@pytest.mark.parametrize("name", ["inconsistent", "off_scale"])
def test_scale_check_scale_inconsistent(fixtures: Path, name: str) -> None:
    with pytest.raises(ScaleError) as e:
        check_scale(load(fixtures, name))
    assert e.value.code == E.scale_inconsistent
    assert set(e.value.detail) == {"markers_used", "pair_spread_pct", "scale_error_pct", "plane_rms_mm"}


def test_scale_check_fewer_than_4_markers(fixtures: Path) -> None:
    with pytest.raises(ScaleError) as e:
        check_scale(load(fixtures, "too_few"))
    assert e.value.code == E.scale_card_not_found
    assert e.value.detail["markers_used"] == 3


def test_scale_check_4_markers_spanning_under_100_mm() -> None:
    # A card printed at half size (scale_bar_mm 50): markers 0, 1, 8, 9 span 74.3 mm.
    half = {i: (CARD_V1[i][0] / 2, CARD_V1[i][1] / 2) for i in (0, 1, 8, 9)}
    markers = models.WorkerMarkers.model_validate({
        "card": "v1", "scale_bar_mm": 50, "mm_per_unit": 1.0,
        "markers": [{"marker_id": i, "card": list(c), "point": [c[0], c[1], 0.0], "views": 9}
                    for i, c in half.items()],
    })
    with pytest.raises(ScaleError) as e:
        check_scale(markers)
    assert e.value.code == E.scale_card_not_found
    assert e.value.detail == {"markers_used": 4, "span_mm": pytest.approx(74.33, abs=0.01)}


def test_scale_check_exact_markers_are_high() -> None:
    report = check_scale(build(exact()))
    assert report.confidence == C.high
    assert report.pair_spread_pct == pytest.approx(0)
    assert report.scale_error_pct == pytest.approx(0)
    assert report.plane_rms_mm == pytest.approx(0, abs=1e-9)


def test_scale_check_eight_markers_needed_for_high() -> None:
    assert check_scale(build(exact([0, 3, 4, 7, 8, 9, 10]))).confidence == C.medium
    assert check_scale(build(exact([0, 3, 4, 7, 8, 9, 10, 11]))).confidence == C.high


@pytest.mark.parametrize("tilt_mm, confidence", [(0.2, C.high), (0.8, C.medium), (1.8, C.low)])
def test_scale_check_plane_rms_limits(tilt_mm: float, confidence: models.WorkerConfidence) -> None:
    # Alternate markers up and down by tilt_mm: the RMS from the best plane is about tilt_mm.
    points = {i: (x, y, tilt_mm if k % 2 else -tilt_mm) for k, (i, (x, y, _)) in enumerate(exact().items())}
    report = check_scale(build(points))
    assert report.confidence == confidence, report


def test_scale_check_plane_rms_over_2_mm_is_refused() -> None:
    points = {i: (x, y, 2.5 if k % 2 else -2.5) for k, (i, (x, y, _)) in enumerate(exact().items())}
    with pytest.raises(ScaleError) as e:
        check_scale(build(points))
    assert e.value.code == E.scale_inconsistent


@pytest.mark.parametrize("factor, confidence", [(1.004, C.high), (1.012, C.medium), (1.025, C.low)])
def test_scale_check_a_uniform_scale_error_counts_like_spread(factor: float, confidence) -> None:
    points = {i: (x * factor, y * factor, 0.0) for i, (x, y, _) in exact().items()}
    assert check_scale(build(points)).confidence == confidence


def test_scale_check_a_marker_named_twice_is_invalid() -> None:
    markers = build(exact())
    markers.markers.append(markers.markers[0])
    with pytest.raises(ScaleError) as e:
        check_scale(markers)
    assert e.value.code == E.input_invalid


def test_scale_check_pair_spread_is_the_median_absolute_deviation() -> None:
    # One marker pulled 3 mm off: few pairs change, so the median deviation stays small.
    points = exact()
    x, y, z = points[5]
    points[5] = (x + 3.0, y, z)
    report = check_scale(build(points))
    ratios = []
    ids = list(points)
    for a in range(len(ids)):
        for b in range(a + 1, len(ids)):
            card = np.hypot(*np.subtract(CARD_V1[ids[a]], CARD_V1[ids[b]]))
            rebuilt = np.linalg.norm(np.subtract(points[ids[a]], points[ids[b]]))
            if card >= 40:
                ratios.append(card / rebuilt)
    med = np.median(ratios)
    assert report.pair_spread_pct == pytest.approx(np.median(np.abs(np.array(ratios) - med)) / med * 100)
