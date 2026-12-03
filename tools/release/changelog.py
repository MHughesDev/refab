"""CHANGELOG.md: a version's section becomes the release notes.

Sections are `## Unreleased` and `## X.Y.Z` (optionally followed by a date,
`## X.Y.Z (2026-12-03)`). `just release X.Y.Z` moves the Unreleased notes
under a new `## X.Y.Z (date)` heading and leaves an empty Unreleased section.
"""

from __future__ import annotations

import re

UNRELEASED = "Unreleased"
NOTES_LINES = 5  # latest.json carries the first lines of the notes


class ChangelogError(Exception):
    pass


def _heading(name: str) -> re.Pattern[str]:
    return re.compile(r"^## " + re.escape(name) + r"(?:[ \t]+\([^)\n]*\))?[ \t]*$", re.M)


def _span(text: str, name: str) -> tuple[int, int, int] | None:
    """(heading start, body start, body end) of a section, or None."""
    m = _heading(name).search(text)
    if not m:
        return None
    nxt = re.compile(r"^## ", re.M).search(text, m.end())
    end = nxt.start() if nxt else len(text)
    return m.start(), m.end(), end


def section(text: str, name: str) -> str:
    """The body of section `name`, stripped; raises if missing or empty."""
    span = _span(text, name)
    if span is None:
        raise ChangelogError(f"CHANGELOG.md has no section '## {name}'")
    body = text[span[1]:span[2]].strip()
    if not body:
        raise ChangelogError(f"CHANGELOG.md section '## {name}' is empty")
    return body


def has_section(text: str, name: str) -> bool:
    return _span(text, name) is not None


def roll(text: str, version: str, date: str) -> str:
    """Move the Unreleased notes under `## version (date)`.

    If a section for `version` already exists, the text is returned as is
    (the notes were written there by hand). Otherwise Unreleased must have
    notes, which move under the new heading.
    """
    if has_section(text, version):
        section(text, version)  # must not be empty
        return text
    span = _span(text, UNRELEASED)
    if span is None:
        raise ChangelogError(f"CHANGELOG.md has neither '## {version}' nor '## {UNRELEASED}'")
    body = text[span[1]:span[2]].strip()
    if not body:
        raise ChangelogError(
            f"CHANGELOG.md: '## {UNRELEASED}' is empty; write the notes for {version} there first"
        )
    new = f"## {UNRELEASED}\n\n## {version} ({date})\n\n{body}\n"
    rest = text[span[2]:]
    return text[: span[0]] + new + ("\n" + rest if rest else "")


def short_notes(body: str, lines: int = NOTES_LINES) -> str:
    """The first non-empty lines of the notes, for latest.json."""
    kept = [line.rstrip() for line in body.splitlines() if line.strip()]
    return "\n".join(kept[:lines])
