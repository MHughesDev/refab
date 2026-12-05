#!/usr/bin/env python3
"""Check the Google Play listing text in docs/store/play-listing.md (M4-01).

    python3 docs/store/check_listing.py              # check the listing (`just store-check`)
    python3 docs/store/check_listing.py --self-test  # unit tests for every rule

Rules, each reported with its id:
  S1 missing-block   each of "App name", "Short description" and "Full description" has
                     exactly one ```text block under its heading
  S2 too-long        the app name is at most 30 characters, the short description at most
                     80, the full description at most 4,000 (Play's limits, counted as
                     Python counts characters)
  S3 not-plain       the full description has no Markdown emphasis, headings or links
                     (Play shows text as it is)
  S4 promise         the full description says what the app needs and what it is not:
                     it names the Windows PC, the local network, "no account" and "not a
                     cloud service" (the listing must be honest, ADR-0028)
  S5 privacy-url     the page names the privacy policy's address, the same one the apps
                     link to

Standard library only, so it runs with plain `python3` (3.11+).
"""

from __future__ import annotations

import re
import sys
import unittest
from pathlib import Path

LISTING = Path(__file__).with_name("play-listing.md")
PRIVACY_URL = "https://github.com/MHughesDev/refab/blob/main/docs/privacy.md"
LIMITS = {"App name": 30, "Short description": 80, "Full description": 4000}
PROMISES = [
    ("the Windows PC", re.compile(r"Windows PC", re.I)),
    ("the local network", re.compile(r"local network", re.I)),
    ("no account", re.compile(r"no account", re.I)),
    ("not a cloud service", re.compile(r"not a cloud service", re.I)),
]


def blocks(text: str) -> dict[str, list[str]]:
    """Each `## heading` and the ```text blocks under it."""
    out: dict[str, list[str]] = {}
    current = None
    lines = text.replace("\r\n", "\n").split("\n")
    i = 0
    while i < len(lines):
        line = lines[i]
        if line.startswith("## "):
            current = line[3:].strip()
            out.setdefault(current, [])
        elif line.strip() == "```text" and current is not None:
            body = []
            i += 1
            while i < len(lines) and lines[i].strip() != "```":
                body.append(lines[i])
                i += 1
            out[current].append("\n".join(body).strip("\n"))
        i += 1
    return out


def check(text: str) -> list[str]:
    problems = []
    found = blocks(text)
    values = {}
    for heading, limit in LIMITS.items():
        got = found.get(heading, [])
        if len(got) != 1:
            problems.append(f"S1 missing-block: '{heading}' needs exactly one ```text block (has {len(got)})")
            continue
        values[heading] = got[0]
        if not got[0].strip():
            problems.append(f"S1 missing-block: '{heading}' is empty")
        if len(got[0]) > limit:
            problems.append(f"S2 too-long: '{heading}' is {len(got[0])} characters; Play allows {limit}")
    full = values.get("Full description", "")
    if full:
        if re.search(r"\*\*|__|^#|\]\(", full, re.M):
            problems.append("S3 not-plain: the full description has Markdown (Play shows it as it is)")
        for name, pattern in PROMISES:
            if not pattern.search(full):
                problems.append(f"S4 promise: the full description does not say {name}")
    if PRIVACY_URL not in text:
        problems.append(f"S5 privacy-url: the page does not name {PRIVACY_URL}")
    return problems


GOOD = """# Listing
## App name
```text
Refab
```
## Short description
```text
Run your 3D printers from your phone.
```
## Full description
```text
Refab is not a cloud service: it needs the Refab app on your Windows PC, on your local network. There is no account.
```
Privacy: https://github.com/MHughesDev/refab/blob/main/docs/privacy.md
"""


class Tests(unittest.TestCase):
    def test_good(self) -> None:
        self.assertEqual(check(GOOD), [])

    def test_s1_missing(self) -> None:
        self.assertTrue(any(p.startswith("S1") for p in check(GOOD.replace("## App name", "## Name"))))

    def test_s2_too_long(self) -> None:
        long = GOOD.replace("Run your 3D printers from your phone.", "x" * 81)
        self.assertTrue(any(p.startswith("S2") for p in check(long)))
        full = GOOD.replace("There is no account.", "There is no account. " + "y" * 4000)
        self.assertTrue(any(p.startswith("S2") and "Full" in p for p in check(full)))
        self.assertEqual(check(GOOD.replace("Run your 3D printers from your phone.", "x" * 80)), [])

    def test_s3_markdown(self) -> None:
        self.assertTrue(any(p.startswith("S3") for p in check(GOOD.replace("There is no account.", "There is **no account**."))))

    def test_s4_promise(self) -> None:
        self.assertTrue(any("no account" in p for p in check(GOOD.replace("There is no account.", ""))))
        self.assertTrue(any("cloud" in p for p in check(GOOD.replace("is not a cloud service", "is great"))))

    def test_s5_privacy(self) -> None:
        self.assertTrue(any(p.startswith("S5") for p in check(GOOD.replace("docs/privacy.md", "x"))))


def main(argv: list[str]) -> int:
    if "--self-test" in argv:
        result = unittest.main(argv=[argv[0]], exit=False, verbosity=1).result
        return 0 if result.wasSuccessful() else 1
    text = LISTING.read_text(encoding="utf-8")
    problems = check(text)
    for p in problems:
        print(f"{LISTING}: {p}", file=sys.stderr)
    if problems:
        return 1
    found = blocks(text)
    sizes = ", ".join(f"{h} {len(found[h][0])}/{n}" for h, n in LIMITS.items())
    print(f"store-check ok: {sizes} characters")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
