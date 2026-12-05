"""The scale card's PDF, version 1 (``photos-to-cad.md``, "The PDF").

One layout (``..card``), two page sizes, ``a4`` and ``letter``, the frame
centred. Each marker is drawn as CCTag's own generator draws it: a black
disc of the outer radius, then five discs, white and black in turn, of the
radii ``cctag3.txt`` gives its ID (out of 100). Below the frame: the 100 mm
check bar and the words; above it a grey line crediting the markers; a light
grey dashed outline marks the free area. Nothing else on the page is black.

The PDF is written directly (vector circles, the standard Helvetica font, no
compression, no dates), so the same layout always gives the same bytes and a
test can read the drawing back. Standard library only.

    python -m refab_workers.photogrammetry.scale_card [--out <folder>]

writes ``scale-card-v1-a4.pdf`` and ``scale-card-v1-letter.pdf`` (by default
beside this file, where they are committed and the server embeds them).
``cctag3.txt`` is CCTag's (MPL-2.0, ``LICENSE-MPL2-CCTag.md``).
"""

from __future__ import annotations

from pathlib import Path

from .. import card

HERE = Path(__file__).resolve().parent

PAPERS: dict[str, tuple[float, float]] = {"a4": (210.0, 297.0), "letter": (215.9, 279.4)}
"""Page sizes, mm."""

MIN_MARGIN_MM = 10.0
BAR_GAP_MM = 4.0
BAR_HEIGHT_MM = 4.0
TEXT_PT = 7.0
CREDIT_PT = 5.5
WORDS = ("Refab scale card v1. Print at 100 % (actual size).", "This bar must measure 100 mm.")
CREDIT = ("Markers: CCTag cctag3, MPL-2.0 (github.com/alicevision/CCTag). "
          "Put the object in the dashed area; keep the card flat and still.")

KAPPA = 0.5522847498307936
"""A quarter circle as one cubic Bezier curve."""

PT_PER_MM = 72.0 / 25.4


def file_name(paper: str) -> str:
    return f"scale-card-{card.CARD}-{paper}.pdf"


def bank(path: Path = HERE / "cctag3.txt") -> list[tuple[int, ...]]:
    """CCTag's cctag3 bank: the five inner radii (of 100) for each marker ID."""
    rows = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.strip() and not line.startswith("#"):
            rows.append(tuple(int(v) for v in line.split()))
    return rows


def frame_origin(paper: str) -> tuple[float, float]:
    """The frame's bottom-left corner on the page, mm: the frame centred."""
    w, h = PAPERS[paper]
    return (w - card.FRAME_MM[0]) / 2, (h - card.FRAME_MM[1]) / 2


def _n(v: float) -> str:
    text = f"{v:.3f}".rstrip("0").rstrip(".")
    return "0" if text in ("-0", "") else text


def _disc(cx: float, cy: float, r: float) -> str:
    """A full circle path (pt), counter-clockwise from its rightmost point."""
    k = KAPPA * r
    return (
        f"{_n(cx + r)} {_n(cy)} m "
        f"{_n(cx + r)} {_n(cy + k)} {_n(cx + k)} {_n(cy + r)} {_n(cx)} {_n(cy + r)} c "
        f"{_n(cx - k)} {_n(cy + r)} {_n(cx - r)} {_n(cy + k)} {_n(cx - r)} {_n(cy)} c "
        f"{_n(cx - r)} {_n(cy - k)} {_n(cx - k)} {_n(cy - r)} {_n(cx)} {_n(cy - r)} c "
        f"{_n(cx + k)} {_n(cy - r)} {_n(cx + r)} {_n(cy - k)} {_n(cx + r)} {_n(cy)} c h f\n"
    )


def _text(x: float, y: float, size: float, text: str) -> str:
    escaped = text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
    return f"BT /F1 {_n(size)} Tf {_n(x)} {_n(y)} Td ({escaped}) Tj ET\n"


def content(paper: str) -> str:
    """The page's drawing (PDF operators, in points)."""
    ox, oy = frame_origin(paper)
    fw, fh = card.FRAME_MM

    def pt(x_mm: float, y_mm: float) -> tuple[float, float]:
        return (ox + x_mm) * PT_PER_MM, (oy + y_mm) * PT_PER_MM

    radii = bank()
    out = []
    # The free area: a light grey dashed outline.
    (ax, ay), (bx, by) = card.FREE_AREA_MM
    x0, y0 = pt(ax, ay)
    x1, y1 = pt(bx, by)
    out.append(f"0.75 G 0.6 w [4 4] 0 d {_n(x0)} {_n(y0)} {_n(x1 - x0)} {_n(y1 - y0)} re S [] 0 d\n")
    # The credit above the frame, grey.
    cx, cy = pt(0, fh + 3)
    out.append("0.5 g\n" + _text(cx, cy, CREDIT_PT, CREDIT))
    # The markers.
    r_out = card.MARKER_DIAMETER_MM / 2
    for marker, (mx, my) in sorted(card.MARKERS.items()):
        x, y = pt(mx, my)
        out.append(f"% marker {marker}\n0 g\n" + _disc(x, y, r_out * PT_PER_MM))
        white = True
        for r in radii[marker]:
            out.append(("1 g\n" if white else "0 g\n") + _disc(x, y, r_out * r / 100 * PT_PER_MM))
            white = not white
    # The check bar, then the words to its right.
    bx0, by0 = pt(0, -BAR_GAP_MM - BAR_HEIGHT_MM)
    out.append(f"% check bar\n0 g {_n(bx0)} {_n(by0)} {_n(card.CHECK_BAR_MM * PT_PER_MM)} "
               f"{_n(BAR_HEIGHT_MM * PT_PER_MM)} re f\n")
    tx, ty = pt(card.CHECK_BAR_MM + 4, -BAR_GAP_MM - 2.4)
    out.append("0 g\n" + _text(tx, ty, TEXT_PT, WORDS[0]))
    out.append(_text(tx, ty - TEXT_PT * 1.25, TEXT_PT, WORDS[1]))
    return "".join(out)


def render(paper: str) -> bytes:
    """The PDF for one page size."""
    w, h = PAPERS[paper]
    stream = content(paper).encode("latin-1")
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        (f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {_n(w * PT_PER_MM)} {_n(h * PT_PER_MM)}] "
         f"/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>").encode(),
        b"<< /Length " + str(len(stream)).encode() + b" >>\nstream\n" + stream + b"endstream",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        (f"<< /Title (Refab scale card {card.CARD}, {paper}) /Producer (refab_workers.photogrammetry.scale_card) "
         f"/Creator (CCTag cctag3 markers, MPL-2.0) >>").encode(),
    ]
    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for i, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f"{i} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode()
    for off in offsets:
        out += f"{off:010d} 00000 n \n".encode()
    out += (f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R /Info 6 0 R >>\n"
            f"startxref\n{xref}\n%%EOF\n").encode()
    return bytes(out)


def write(folder: Path = HERE) -> list[Path]:
    paths = []
    for paper in PAPERS:
        path = folder / file_name(paper)
        path.write_bytes(render(paper))
        paths.append(path)
    return paths
