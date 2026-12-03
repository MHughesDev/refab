"""The scale card's PDF (``photos-to-cad.md``, "The PDF"; P1-06).

The PDF is read back independently of the code that wrote it: the page size
from ``MediaBox``, and every filled path and its grey level from the content
stream. The black discs' centres must equal the layout table, in the card's
frame with the frame centred on the page.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest

from refab_workers.photogrammetry import card
from refab_workers.photogrammetry import scale_card as sc

MM = 25.4 / 72.0
TABLE = {0: (15, 15), 1: (65, 15), 2: (115, 15), 3: (165, 15), 4: (15, 225), 5: (65, 225), 6: (115, 225),
         7: (165, 225), 8: (15, 85), 9: (15, 155), 10: (165, 85), 11: (165, 155)}
"""The layout table, copied from the spec (not from ``card``)."""


def _read(pdf: bytes) -> tuple[tuple[float, float], list[dict], list[tuple[float, str]]]:
    """Page size (mm), filled shapes ({gray, kind, bbox} in mm) and text runs (gray, text)."""
    box = re.search(rb"/MediaBox \[0 0 ([\d.]+) ([\d.]+)\]", pdf)
    assert box
    page = (float(box[1]) * MM, float(box[2]) * MM)
    stream = re.search(rb"stream\n(.*?)endstream", pdf, re.S)
    assert stream
    gray, points, kind = 1.0, [], None
    shapes, texts = [], []
    for line in stream[1].decode("latin-1").splitlines():
        if line.startswith("%"):
            continue
        if line.startswith("BT"):
            raw = re.search(r"\((.*)\) Tj", line)[1]
            texts.append((gray, re.sub(r"\\(.)", r"\1", raw)))
            continue
        tokens = line.split()
        stack: list[str] = []
        for tok in tokens:
            if tok == "g":
                gray = float(stack[-1])
            elif tok in ("m", "c"):
                nums = [float(v) for v in stack]
                points += list(zip(nums[::2], nums[1::2]))
                kind = "circle"
            elif tok == "re":
                x, y, w, h = (float(v) for v in stack[-4:])
                points += [(x, y), (x + w, y + h)]
                kind = "rect"
            elif tok == "f":
                xs, ys = [p[0] * MM for p in points], [p[1] * MM for p in points]
                shapes.append({"gray": gray, "kind": kind, "bbox": (min(xs), min(ys), max(xs), max(ys))})
                points, kind = [], None
            elif tok == "S":
                points, kind = [], None
            if tok.isalpha() or tok in ("h",):
                stack = []
            else:
                stack.append(tok)
    return page, shapes, texts


@pytest.mark.parametrize("paper", ["a4", "letter"])
def test_the_pdf_marker_centres_equal_the_layout_table(paper: str) -> None:
    pdf = (sc.HERE / sc.file_name(paper)).read_bytes()
    assert pdf == sc.render(paper), "the committed PDF is not the build of the script: run the script"
    (pw, ph), shapes, texts = _read(pdf)
    assert (pw, ph) == pytest.approx(sc.PAPERS[paper], abs=0.01)
    ox, oy = (pw - 180) / 2, (ph - 240) / 2  # the frame centred
    assert min(ox, oy) >= 10  # at least 10 mm from every edge

    def centre(s: dict) -> tuple[float, float]:
        x0, y0, x1, y1 = s["bbox"]
        return ((x0 + x1) / 2 - ox, (y0 + y1) / 2 - oy)

    def radius(s: dict) -> float:
        return (s["bbox"][2] - s["bbox"][0]) / 2

    circles = [s for s in shapes if s["kind"] == "circle"]
    outer = [s for s in circles if s["gray"] == 0 and radius(s) == pytest.approx(15, abs=0.01)]
    assert len(outer) == 12
    centres = sorted(centre(s) for s in outer)
    assert [c for xy in centres for c in xy] == pytest.approx(
        [c for xy in sorted(TABLE.values()) for c in xy], abs=0.01)

    # Each marker's rings are CCTag's cctag3 radii for its ID, white and black in turn.
    radii = sc.bank()
    for marker, (x, y) in TABLE.items():
        rings = [s for s in circles if centre(s) == pytest.approx((x, y), abs=0.01)]
        assert [round(radius(s), 2) for s in rings] == [15.0] + [round(15 * r / 100, 2) for r in radii[marker]]
        assert [s["gray"] for s in rings] == [0, 1, 0, 1, 0, 1]

    # The check bar: black, 100 mm long, below the frame from its left edge.
    [bar] = [s for s in shapes if s["kind"] == "rect"]
    x0, y0, x1, y1 = bar["bbox"]
    assert bar["gray"] == 0
    assert x1 - x0 == pytest.approx(100.0, abs=0.01)
    assert x0 - ox == pytest.approx(0, abs=0.01) and y1 - oy < 0 and y0 >= 10
    # Nothing else is black: only the markers' black rings, the bar and the words.
    black = [s for s in shapes if s["gray"] == 0]
    assert len(black) == 1 + 12 * 3
    assert [t for g, t in texts if g == 0] == list(sc.WORDS)
    assert " ".join(sc.WORDS) == "Refab scale card v1. Print at 100 % (actual size). This bar must measure 100 mm."
    assert all(g > 0.3 for g, t in texts if t not in sc.WORDS)  # the credit is grey
    assert any("MPL-2.0" in t and "CCTag" in t for _, t in texts)


def test_the_bank_is_cctags_and_its_licence_is_kept() -> None:
    radii = sc.bank()
    assert len(radii) == 32 and all(len(r) == 5 for r in radii)
    assert radii[0] == (90, 80, 70, 60, 50) and radii[31] == (85, 70, 55, 40, 25)
    assert "Mozilla Public License" in (sc.HERE / "LICENSE-MPL2-CCTag.md").read_text(encoding="utf-8")
    assert "http://mozilla.org/MPL/2.0/" in (sc.HERE / "cctag3.txt").read_text(encoding="utf-8")
    assert card.MARKERS == {k: (float(x), float(y)) for k, (x, y) in TABLE.items()}


def test_the_script_writes_both_pages(tmp_path: Path) -> None:
    paths = sc.write(tmp_path)
    assert sorted(p.name for p in paths) == ["scale-card-v1-a4.pdf", "scale-card-v1-letter.pdf"]
    for p in paths:
        assert p.read_bytes().startswith(b"%PDF-1.4") and p.read_bytes().rstrip().endswith(b"%%EOF")
