#!/usr/bin/env python3
"""List every shipped native file with its licence, and fail on anything not allowed.

    python3 licences.py --kind engine-pack --reviewed reviewed-licences.toml \
        --root <pack folder> --vcpkg-installed <vcpkg installed dir> --triplet <triplet> \
        --out <licence list, .md> [--json <same, .json>]

P1-15 (ADR-0034, docs/licensing.md). The check, in order:
  1. Every port vcpkg installed for the triplet has a reviewed entry in the reviewed
     list: an SPDX licence read from its `share/<port>/copyright` file by a person.
     A port reviewed as "none" (a metaport) may install no binaries. A copyright
     file that names the GPL, LGPL or AGPL needs a `copyleft_note` saying why the
     port is still allowed (for example "dual licence, we take BSD").
  2. Every file under --root is accounted for: a DLL, EXE or PYD installed by a
     vcpkg port takes that port's licence; anything else must match a [[file]]
     rule of the reviewed list. Unmatched files fail ("unknown licence").
  3. Each licence must be allowed for this kind of artefact (ALLOWED below);
     GPL, LGPL, AGPL and unknown licences always fail, except the one named
     restricted case per kind (NVIDIA's Attachment A DLLs in the engine pack,
     Open CASCADE's DLLs in the OCP wheel).
  4. No binary contains a marker string of a library we must not ship
     ([markers] in the reviewed list: CHOLMOD, LibRaw, FreeImage, FFmpeg, ...).
     A [[marker_exception]] lets one named file contain one marker, with the
     reason a person found (for example a symbol name kept only for an optional
     runtime lookup), and only while the file's import table names no DLL
     containing its `not_imported` text.
  5. Every port that owns a shipped file has its notice, <notices>/<port>.txt
     (--notices, "licenses" by default; "OCP/licenses" in the OCP wheel).

Standard library only (Python 3.11+), so it runs on Linux in `just check` and on
the Windows CI runner. Licence expressions are SPDX: `A OR B` passes if either
side passes, `A AND B` if both do; `A WITH e` passes if the pair is allowed, or
if A is allowed (an exception only adds permissions).
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import re
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pe_imports import NotPE, imports  # noqa: E402

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
PERMISSIVE_FILE = REPO / ".github" / "license-allowlists" / "permissive.txt"

BINARY_SUFFIXES = (".dll", ".exe", ".pyd")

# Notice-only and file-level licences ADR-0034 allows in shipped native code,
# on top of permissive.txt. Their notices ship with the install.
NATIVE_ALLOWED = (
    "BSL-1.0",
    "IJG",
    "libpng-2.0",
    "libtiff",
    "bzip2-1.0.6",
    "0BSD",
    "FTL",
    "MIT-CMU",
    "EPL-1.0",  # like MPL-2.0: unmodified, changes published (Coin-OR)
    # netlib LAPACK inside OpenBLAS: the BSD-3-Clause text with Open MPI's extra
    # header lines, the same LAPACK NumPy's and SciPy's OpenBLAS carry. A
    # permissive BSD variant, but no ADR names it yet: to be confirmed (P1-15).
    "BSD-3-Clause-Open-MPI",
    "LicenseRef-Public-Domain",  # docs/licensing.md item 1 (SQLite and the like)
)

# Licences allowed only for named files, per artefact kind (ADR-0032, ADR-0034).
# (licence id or "id WITH exception", file patterns on the path inside the artefact)
RESTRICTED = {
    "engine-pack": {
        # CUDA EULA Attachment A, Windows, as listed in the P1 audit (section 2).
        "LicenseRef-NVIDIA-CUDA-EULA": (
            "bin/cudart64_*.dll",
            "bin/cublas64_*.dll",
            "bin/cublasLt64_*.dll",
            "bin/cufft64_*.dll",
            "bin/cufftw64_*.dll",
            "bin/cusparse64_*.dll",
            "bin/cusolver64_*.dll",
            "bin/curand64_*.dll",
            "bin/nvblas64_*.dll",
            "bin/npp*64_*.dll",
            "bin/nvrtc64_*.dll",
            "bin/nvrtc-builtins64_*.dll",
        ),
    },
    "ocp-wheel": {
        # Open CASCADE: its own DLLs, real names, own folder (ADR-0032).
        "LGPL-2.1-only WITH OCCT-exception-1.0": ("OCP/occt/TK*.dll",),
    },
}

# Never allowed in any form, even inside an OR (a dual licence is fine only when
# the other side is allowed, which evaluate() handles).
COPYLEFT = re.compile(r"^(A?GPL|LGPL)-", re.I)

# A copyright text that names a GNU licence needs a person's note.
COPYLEFT_TEXT = re.compile(r"GNU (?:Library |Lesser |Affero )?General Public Licen[cs]e|\b[AL]?GPL(?:v?\d|\b)", re.I)

# Files a pack may carry without a licence rule: the notices and our own lists.
UNLISTED_OK = ("licences.md", "licences.json", "manifest.json", "engine.json")


class BadExpression(ValueError):
    pass


TOKEN = re.compile(r"\s*(\(|\)|[A-Za-z0-9.+:-]+)")


def tokenize(text: str) -> list[str]:
    out, pos = [], 0
    text = text.strip()
    while pos < len(text):
        m = TOKEN.match(text, pos)
        if not m:
            raise BadExpression(f"cannot read licence {text!r}")
        out.append(m.group(1))
        pos = m.end()
        while pos < len(text) and text[pos].isspace():
            pos += 1
    if not out:
        raise BadExpression("empty licence")
    return out


def evaluate(text: str, allowed) -> bool:
    """True when SPDX expression `text` can be satisfied; allowed(id, exception) decides each term."""
    tokens = tokenize(text)
    pos = 0

    def peek():
        return tokens[pos] if pos < len(tokens) else None

    def take():
        nonlocal pos
        pos += 1
        return tokens[pos - 1]

    def op(word):
        t = peek()
        return t is not None and t.upper() == word

    def expr():
        value = conj()
        while op("OR"):
            take()
            value = conj() or value
        return value

    def conj():
        value = atom()
        while op("AND"):
            take()
            right = atom()
            value = value and right
        return value

    def atom():
        t = peek()
        if t is None:
            raise BadExpression(f"licence {text!r} ends early")
        if t == "(":
            take()
            value = expr()
            if peek() != ")":
                raise BadExpression(f"licence {text!r} has an unclosed '('")
            take()
            return value
        if t == ")" or t.upper() in ("AND", "OR", "WITH"):
            raise BadExpression(f"licence {text!r} has {t!r} where a licence id belongs")
        take()
        exception = None
        if op("WITH"):
            take()
            if peek() is None:
                raise BadExpression(f"licence {text!r} ends after WITH")
            exception = take()
        return bool(allowed(t, exception))

    value = expr()
    if pos != len(tokens):
        raise BadExpression(f"licence {text!r} has extra text")
    return value


def read_permissive(path: Path = PERMISSIVE_FILE) -> list[str]:
    out = []
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            out.append(line.split()[0])
    return out


def match(path: str, patterns) -> bool:
    p = path.lower()
    return any(fnmatch.fnmatchcase(p, pat.lower()) for pat in patterns)


def licence_allowed(text: str, kind: str, path: str | None, permissive: list[str]) -> tuple[bool, str]:
    """Is licence expression `text` allowed for the file at `path` (None: a whole port)?"""
    base = {i.lower() for i in permissive} | {i.lower() for i in NATIVE_ALLOWED}
    restricted = RESTRICTED.get(kind, {})

    def allowed(lid: str, exception: str | None) -> bool:
        full = f"{lid} WITH {exception}" if exception else lid
        for rid, patterns in restricted.items():
            if full.lower() == rid.lower():
                return path is not None and match(path, patterns)
        if COPYLEFT.match(lid):
            return False
        return lid.lower() in base

    try:
        return evaluate(text, allowed), ""
    except BadExpression as e:
        return False, str(e)


# --- the reviewed list -----------------------------------------------------------


@dataclass
class Rule:
    pattern: str
    licence: str
    source: str
    note: str = ""


@dataclass
class Reviewed:
    ports: dict[str, dict] = field(default_factory=dict)
    files: list[Rule] = field(default_factory=list)
    markers: dict[str, str] = field(default_factory=dict)
    marker_exceptions: list[dict] = field(default_factory=list)


def load_reviewed(path: Path) -> Reviewed:
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    ports = {}
    for name, entry in data.get("ports", {}).items():
        if "licence" not in entry:
            raise ValueError(f"{path.name}: port {name} has no licence")
        ports[name.lower()] = entry
    files = []
    for n, entry in enumerate(data.get("file", []), 1):
        for key in ("pattern", "licence", "source"):
            if key not in entry:
                raise ValueError(f"{path.name}: [[file]] #{n} has no {key}")
        files.append(Rule(entry["pattern"], entry["licence"], entry["source"], entry.get("note", "")))
    exceptions = []
    for n, entry in enumerate(data.get("marker_exception", []), 1):
        for key in ("file", "marker", "not_imported", "reason"):
            if not entry.get(key):
                raise ValueError(f"{path.name}: [[marker_exception]] #{n} has no {key}")
        exceptions.append(entry)
    return Reviewed(ports, files, dict(data.get("markers", {})), exceptions)


def marker_problem(rel: str, data: bytes, marker: str, what: str, reviewed: Reviewed) -> str:
    """Why `rel` may not contain `marker`, or "" when a reviewed exception covers it."""
    for entry in reviewed.marker_exceptions:
        if entry["marker"] != marker or not match(rel, [entry["file"]]):
            continue
        try:
            dlls = imports(data)
        except NotPE:
            return f"contains {marker!r} ({what}); its exception needs a PE file"
        banned = entry["not_imported"].lower()
        linked = [d for d in dlls if banned in d.lower()]
        if linked:
            return f"contains {marker!r} ({what}) and imports {linked[0]}"
        return ""
    return f"contains {marker!r} ({what})"



# --- vcpkg's installed tree ------------------------------------------------------


@dataclass
class Port:
    name: str
    version: str
    files: list[str]
    copyright: str | None


def read_vcpkg(installed: Path, triplet: str) -> dict[str, Port]:
    """Ports installed for `triplet`, from installed/vcpkg/info/<port>_<version>_<triplet>.list."""
    out = {}
    info = installed / "vcpkg" / "info"
    for lst in sorted(info.glob(f"*_{triplet}.list")):
        stem = lst.name[: -len(".list")]
        name, rest = stem.split("_", 1)
        version = rest[: -len(triplet) - 1]
        files = [line.strip() for line in lst.read_text(encoding="utf-8").splitlines() if line.strip()]
        cfile = installed / triplet / "share" / name / "copyright"
        text = cfile.read_text(encoding="utf-8", errors="replace") if cfile.is_file() else None
        out[name.lower()] = Port(name, version, files, text)
    return out


def binary_owners(ports: dict[str, Port]) -> dict[str, str]:
    """Lower-case binary file name -> owning port."""
    owners = {}
    for port in ports.values():
        for f in port.files:
            base = f.rsplit("/", 1)[-1].lower()
            if base.endswith(BINARY_SUFFIXES):
                owners[base] = port.name.lower()
    return owners


# --- the check -------------------------------------------------------------------


@dataclass
class Row:
    path: str
    source: str
    licence: str
    note: str = ""
    problem: str = ""


def check_ports(ports: dict[str, Port], reviewed: Reviewed, kind: str, permissive: list[str]) -> tuple[list[Row], list[str]]:
    rows, problems = [], []
    for key in sorted(ports):
        port = ports[key]
        entry = reviewed.ports.get(key)
        where = f"{port.name} {port.version}"
        if entry is None:
            problems.append(f"port {where}: not in the reviewed list (read share/{port.name}/copyright and add it)")
            rows.append(Row(port.name, where, "UNKNOWN", problem="not reviewed"))
            continue
        lic = entry["licence"]
        note = entry.get("note", "")
        problem = ""
        if lic == "none":
            bins = [f for f in port.files if f.lower().endswith(BINARY_SUFFIXES + (".lib",))]
            if bins:
                problem = f"reviewed as 'none' (metaport) but installs {bins[0]}"
        else:
            ok, why = licence_allowed(lic, kind, None, permissive)
            if not ok:
                problem = f"{lic} is not allowed in the {kind} {why}".rstrip()
            elif port.copyright is None:
                problem = "no share/<port>/copyright file"
            elif COPYLEFT_TEXT.search(port.copyright) and not entry.get("copyleft_note"):
                problem = "copyright text names a GNU licence: review it and add a copyleft_note"
        if problem:
            problems.append(f"port {where}: {problem}")
        rows.append(Row(port.name, where, lic, note or entry.get("copyleft_note", ""), problem))
    return rows, problems


def walk(root: Path) -> list[str]:
    return sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file())


def check_files(
    root: Path,
    ports: dict[str, Port],
    reviewed: Reviewed,
    kind: str,
    permissive: list[str],
    notices: str = "licenses",
) -> tuple[list[Row], list[str], set[str]]:
    rows, problems, used_ports = [], [], set()
    owners = binary_owners(ports)
    unlisted = (*UNLISTED_OK, f"{notices}/*")
    for rel in walk(root):
        if match(rel, unlisted):
            continue
        base = rel.rsplit("/", 1)[-1].lower()
        row = None
        if base.endswith(BINARY_SUFFIXES) and base in owners:
            key = owners[base]
            entry = reviewed.ports.get(key)
            port = ports[key]
            lic = entry["licence"] if entry else "UNKNOWN"
            row = Row(rel, f"vcpkg: {port.name} {port.version}", lic, entry.get("note", "") if entry else "")
            used_ports.add(key)
        else:
            for rule in reviewed.files:
                if match(rel, [rule.pattern]):
                    row = Row(rel, rule.source, rule.licence, rule.note)
                    break
        if row is None:
            row = Row(rel, "?", "UNKNOWN", problem="no vcpkg port and no [[file]] rule: unknown licence")
        elif row.licence != "UNKNOWN":
            ok, why = licence_allowed(row.licence, kind, rel, permissive)
            if not ok:
                row.problem = f"{row.licence} is not allowed here {why}".rstrip()
        else:
            row.problem = "unknown licence"
        if not row.problem and base.endswith(BINARY_SUFFIXES):
            data = (root / rel).read_bytes()
            for marker, what in reviewed.markers.items():
                if marker.encode("latin-1") in data:
                    row.problem = marker_problem(rel, data, marker, what, reviewed)
                    if row.problem:
                        break
        if row.problem:
            problems.append(f"{rel}: {row.problem}")
        rows.append(row)
    for key in sorted(used_ports):
        name = ports[key].name
        if not (root / notices / f"{name}.txt").is_file():
            problems.append(f"{notices}/{name}.txt: the notice of {name}, which ships, is missing")
    return rows, problems, used_ports


def render_markdown(kind: str, file_rows: list[Row], port_rows: list[Row], problems: list[str]) -> str:
    def esc(s: str) -> str:
        return s.replace("|", "\\|")

    out = [f"# Licence list: {kind}", "", "Generated by tools/engine-pack/licences.py (P1-15, ADR-0034).", ""]
    out += ["## Shipped files", "", "| File | From | Licence | Note |", "|---|---|---|---|"]
    out += [f"| `{r.path}` | {esc(r.source)} | {esc(r.licence)} | {esc(r.problem or r.note)} |" for r in file_rows]
    if port_rows:
        out += ["", "## vcpkg ports built", "", "| Port | Version | Licence | Note |", "|---|---|---|---|"]
        for r in port_rows:
            out.append(f"| {r.path} | {esc(r.source.split(' ', 1)[-1])} | {esc(r.licence)} | {esc(r.problem or r.note)} |")
    out += ["", "## Result", ""]
    out += [f"- FAIL: {p}" for p in problems] or ["- OK: every file has an allowed licence."]
    return "\n".join(out) + "\n"


def run(args) -> int:
    reviewed = load_reviewed(Path(args.reviewed))
    permissive = read_permissive()
    ports = read_vcpkg(Path(args.vcpkg_installed), args.triplet) if args.vcpkg_installed else {}
    if args.vcpkg_installed and not ports:
        print(f"no ports for triplet {args.triplet} under {args.vcpkg_installed}", file=sys.stderr)
        return 1
    port_rows, port_problems = check_ports(ports, reviewed, args.kind, permissive)
    file_rows, file_problems, _ = check_files(Path(args.root), ports, reviewed, args.kind, permissive, args.notices)
    problems = port_problems + file_problems
    md = render_markdown(args.kind, file_rows, port_rows, problems)
    if args.out:
        Path(args.out).write_text(md, encoding="utf-8")
    if args.json:
        Path(args.json).write_text(
            json.dumps(
                {
                    "kind": args.kind,
                    "files": [r.__dict__ for r in file_rows],
                    "ports": [r.__dict__ for r in port_rows],
                    "problems": problems,
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )
    print(md)
    if problems:
        print(f"licences: {len(problems)} problem(s)", file=sys.stderr)
        return 1
    print(f"licences: OK, {len(file_rows)} files")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--kind", required=True, choices=sorted(RESTRICTED))
    ap.add_argument("--reviewed", required=True, help="the reviewed licence list (TOML)")
    ap.add_argument("--root", required=True, help="the folder that ships")
    ap.add_argument("--vcpkg-installed", help="vcpkg's installed folder")
    ap.add_argument("--triplet", default="x64-windows-refab")
    ap.add_argument("--notices", default="licenses", help="the notices folder, relative to --root")
    ap.add_argument("--out", help="write the list as Markdown")
    ap.add_argument("--json", help="write the list as JSON")
    return run(ap.parse_args(argv))


if __name__ == "__main__":
    sys.exit(main())
