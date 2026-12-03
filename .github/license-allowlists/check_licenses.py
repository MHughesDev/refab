#!/usr/bin/env python3
"""Check dependency licences against docs/licensing.md "Policy" (ADR-0013).

    python3 check_licenses.py npm -- pnpm --filter A --filter B licenses list --json
    python3 check_licenses.py python -- <command printing `pip-licenses --format=json --from=all`>
    python3 check_licenses.py native <workers folder> [--out <licence list .md>]
    python3 check_licenses.py deny-sync deny.toml
    python3 check_licenses.py gradle [--notices FILE | --write-notices FILE] -- <command printing maven-poms.init.gradle's lines>
    python3 check_licenses.py --self-test

`npm` and `python` run the command after `--`, fail if it fails, and check every
package it reports:
  - npm (apps/mobile, apps/bridge/ui; distributed): every licence in permissive.txt,
    except that a package named in npm-build-only.txt (a build tool, never in the
    app's bundle) may also carry the licence listed for it there.
  - python (services/workers; distributed in the Windows install): every licence in
    permissive.txt, except that a package named in workers-copyleft.txt, which may
    name only Open CASCADE's packages, may also be LGPL. GPL and AGPL never, even
    when listed. A package whose metadata says UNKNOWN takes the licence reviewed
    for its exact version in services/workers/packaging/reviewed-licences.toml.
`native` lists every DLL, .pyd, EXE and shared object under the workers folder and
fails unless each matches a reviewed rule in that file with a licence ADR-0034
allows there (docs/licensing.md item 6): permissive.txt, the notice-only licences,
EPL-1.0, ADR-0041's Qhull, BSD-3-Clause-LBNL and Apache-2.0 WITH LLVM-exception
(SciPy's modules), and by file name only Open CASCADE's LGPL, the GCC runtime exception in
OpenBLAS and the Microsoft C++ runtime. A file a wheel installed must be reviewed
for that package and version.
`deny-sync` fails unless deny.toml [licenses].allow equals permissive.txt.
`gradle` (the Android APK's Java and Kotlin dependencies; distributed in the
app) runs the command after `--`, which prints, through maven-poms.init.gradle,
every Maven module in the app's release runtime classpath and its POM with
their parent POMs, and checks the licence each POM (or its nearest parent that
names one) states against permissive.txt: GPL, LGPL, AGPL and anything it
cannot name fail. Several licences in one POM must all pass. A module whose
POMs name no licence, or a licence it cannot name (never one it names and
refuses), takes the one reviewed for its exact version in
android-reviewed.txt; a module with no POM, or a dependency that did not
resolve, fails.
With `--notices FILE` it also fails unless FILE (apps/mobile/src/notices/maven.json,
the Maven half of the phone's notices screen, docs/licensing.md item 7) lists
exactly those modules, versions and licences; `--write-notices FILE` writes it.

Licences are SPDX expressions: `A OR B` passes if either side passes, `A AND B`
only if both do, and `A WITH exception` as A unless the pair itself is allowed by
name. Anything that is not a known SPDX id
in the lists, including "UNKNOWN", "SEE LICENSE IN ..." and "UNLICENSED", fails:
docs/licensing.md item 4 forbids unknown licences. Standard library only.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
import tomllib
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
PERMISSIVE_FILE = HERE / "permissive.txt"
COPYLEFT_FILE = HERE / "workers-copyleft.txt"
# The workers' reviewed licences: native files ([[file]]) and Python packages
# whose metadata says UNKNOWN ([python.<name>]); ADR-0034.
WORKERS_REVIEWED_FILE = REPO / "services" / "workers" / "packaging" / "reviewed-licences.toml"
BUILD_ONLY_FILE = HERE / "npm-build-only.txt"
# Android (Maven) modules whose POMs name no licence, reviewed by exact version.
ANDROID_REVIEWED_FILE = HERE / "android-reviewed.txt"

# The only licences npm-build-only.txt may name (docs/licensing.md, item 6).
BUILD_ONLY_LICENCES = ("BlueOak-1.0.0", "CC-BY-4.0", "0BSD", "Unlicense", "Python-2.0")


def read_list(path: Path) -> list[str]:
    """First word of every non-comment line."""
    out = []
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            out.append(line.split()[0])
    return out


def read_build_only(path: Path) -> dict[str, str]:
    """npm-build-only.txt: {package name: its licence}. Fails on a licence outside
    BUILD_ONLY_LICENCES, a line without a licence, or a name listed twice."""
    out: dict[str, str] = {}
    allowed = {lid.lower(): lid for lid in BUILD_ONLY_LICENCES}
    for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        words = line.split()
        if len(words) < 2:
            raise ValueError(f"{path.name}:{n}: expected '<package> <licence> <why>'")
        name, licence = words[0], words[1]
        if licence.lower() not in allowed:
            raise ValueError(f"{path.name}:{n}: {name}: {licence} may not be listed (only {', '.join(BUILD_ONLY_LICENCES)})")
        if name in out:
            raise ValueError(f"{path.name}:{n}: {name} is listed twice")
        out[name] = allowed[licence.lower()]
    return out


# --- SPDX expressions ---------------------------------------------------------

TOKEN = re.compile(r"\s*(\(|\)|[A-Za-z0-9.+:-]+)")


class BadExpression(ValueError):
    pass


def tokenize(text: str) -> list[str]:
    pos, out = 0, []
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
    """True when the SPDX expression `text` can be satisfied with ids for which allowed(id) is true."""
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
        if op("WITH"):
            take()
            if peek() is None:
                raise BadExpression(f"licence {text!r} ends after WITH")
            exception = take()
            # The pair may be allowed by name (the GCC runtime exception in
            # native code); otherwise an exception only grants more
            # permissions, so the licence alone decides.
            return bool(allowed(f"{t} WITH {exception}") or allowed(t))
        return bool(allowed(t))

    value = expr()
    if pos != len(tokens):
        raise BadExpression(f"licence {text!r} has extra text")
    return value


def permissive_predicate(permissive: list[str]):
    ids = {i.lower() for i in permissive}
    return lambda lid: lid.lower() in ids


def is_gpl_or_lgpl(lid: str) -> bool:
    """GPL or LGPL in any version or variant; never AGPL."""
    lid = lid.upper()
    return lid.startswith("GPL-") or lid.startswith("LGPL-")


def is_agpl(lid: str) -> bool:
    return lid.upper().startswith("AGPL-")


def is_lgpl(lid: str) -> bool:
    """LGPL in any version, alone or with an exception."""
    return lid.upper().startswith("LGPL-")


def licence_ok(text: str, allowed) -> tuple[bool, str]:
    try:
        return evaluate(text, allowed), ""
    except BadExpression as e:
        return False, str(e)


# --- npm ------------------------------------------------------------------------


def check_npm(report: dict, permissive: list[str], build_only: dict[str, str] | None = None) -> list[str]:
    """`pnpm licenses list --json`: {licence: [{name, versions, ...}]}. A package
    named in `build_only` may also carry the one licence listed for it."""
    allowed = permissive_predicate(permissive)
    build_only = build_only or {}
    problems = []
    for licence, pkgs in report.items():
        ok, why = licence_ok(licence, allowed)
        if ok:
            continue
        for p in pkgs:
            if p["name"].startswith("@refab/"):
                continue
            listed = build_only.get(p["name"])
            if listed is not None and not why:
                named = lambda lid, listed=listed: allowed(lid) or lid.lower() == listed.lower()  # noqa: E731
                if licence_ok(licence, named)[0]:
                    continue
            versions = ",".join(p.get("versions", []))
            where = "in apps/ (build tools only by name in npm-build-only.txt)"
            problems.append(f"{p['name']}@{versions}: {licence} is not allowed {where} {why}".rstrip())
    return problems


def parse_pnpm_output(text: str) -> dict:
    text = text.strip()
    if text.startswith("No licenses in packages found"):
        return {}
    return json.loads(text)


# --- Python ---------------------------------------------------------------------

# Trove classifiers (the part after "License :: ... :: ") as SPDX ids.
CLASSIFIERS = {
    "mit license": "MIT",
    "apache software license": "Apache-2.0",
    "bsd license": "BSD-3-Clause",
    "isc license (iscl)": "ISC",
    "zlib/libpng license": "Zlib",
    "mozilla public license 2.0 (mpl 2.0)": "MPL-2.0",
    "the unlicense (unlicense)": "Unlicense",
    "cc0 1.0 universal (cc0 1.0) public domain dedication": "CC0-1.0",
    "gnu general public license (gpl)": "GPL-2.0-or-later",
    "gnu general public license v2 (gplv2)": "GPL-2.0-only",
    "gnu general public license v2 or later (gplv2+)": "GPL-2.0-or-later",
    "gnu general public license v3 (gplv3)": "GPL-3.0-only",
    "gnu general public license v3 or later (gplv3+)": "GPL-3.0-or-later",
    "gnu library or lesser general public license (lgpl)": "LGPL-2.0-or-later",
    "gnu lesser general public license v2 (lgplv2)": "LGPL-2.0-only",
    "gnu lesser general public license v2 or later (lgplv2+)": "LGPL-2.0-or-later",
    "gnu lesser general public license v3 (lgplv3)": "LGPL-3.0-only",
    "gnu lesser general public license v3 or later (lgplv3+)": "LGPL-3.0-or-later",
    "gnu affero general public license v3": "AGPL-3.0-only",
    "gnu affero general public license v3 or later (agplv3+)": "AGPL-3.0-or-later",
}


def normalize_name(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


# Licence texts the P1 audit found in package metadata, as SPDX ids (ADR-0034:
# "the Python checker learns the licence spellings the audit found").
SPELLINGS = {
    "apache 2.0": "Apache-2.0",
    "apache-2": "Apache-2.0",
    "apache license 2.0": "Apache-2.0",
    "apache license, version 2.0": "Apache-2.0",
    "apache software license 2.0": "Apache-2.0",
    "mit license": "MIT",
}

# The only packages workers-copyleft.txt may name: Open CASCADE's (OCCT), inside
# CadQuery's OCP bindings (docs/licensing.md item 2, ADR-0032, ADR-0034).
OCCT_PACKAGES = ("cadquery-ocp", "cadquery-ocp-novtk")


def python_licence(pkg: dict) -> str:
    """One SPDX expression for a `pip-licenses --from=all` entry: the License-Expression
    if there is one, else the classifiers (all must pass), else the License field."""
    expr = pkg.get("License-Expression", "UNKNOWN")
    if expr and expr != "UNKNOWN":
        return SPELLINGS.get(expr.strip().lower(), expr)
    classifiers = pkg.get("License-Classifier", "UNKNOWN")
    if classifiers and classifiers != "UNKNOWN":
        ids = [CLASSIFIERS.get(c.strip().lower(), "UNKNOWN-CLASSIFIER") for c in classifiers.split(";")]
        return " AND ".join(ids)
    meta = (pkg.get("License-Metadata") or "UNKNOWN").strip()
    return CLASSIFIERS.get(meta.lower()) or SPELLINGS.get(meta.lower(), meta)


def read_copyleft(path: Path) -> dict[str, str]:
    """workers-copyleft.txt: {package: its LGPL licence}. Each line is
    `<package> <licence> <why>`. Fails unless the package is one of Open
    CASCADE's (OCCT_PACKAGES) and the licence an LGPL: a GPL or AGPL licence,
    another package or a name listed twice fails (docs/licensing.md item 6)."""
    out: dict[str, str] = {}
    allowed = {normalize_name(n) for n in OCCT_PACKAGES}
    for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        words = line.split()
        if len(words) < 3:
            raise ValueError(f"{path.name}:{n}: expected '<package> <licence> <why>'")
        name, licence = normalize_name(words[0]), words[1]
        if name not in allowed:
            raise ValueError(
                f"{path.name}:{n}: {words[0]} may not be listed (only Open CASCADE's packages: {', '.join(OCCT_PACKAGES)})"
            )
        if not is_lgpl(licence):
            raise ValueError(f"{path.name}:{n}: {words[0]}: {licence} may not be listed (LGPL only; GPL and AGPL never)")
        if name in out:
            raise ValueError(f"{path.name}:{n}: {words[0]} is listed twice")
        out[name] = licence
    return out


def read_reviewed_python(path: Path | None) -> dict[str, dict]:
    """[python.<package>] of the workers' reviewed list: the licence a person read
    in the files of a package whose metadata says UNKNOWN, for one version."""
    if path is None or not path.is_file():
        return {}
    data = tomllib.loads(path.read_text(encoding="utf-8")).get("python", {})
    out = {}
    for name, entry in data.items():
        for key in ("version", "licence", "file"):
            if key not in entry:
                raise ValueError(f"{path.name}: [python.{name}] has no {key}")
        out[normalize_name(name)] = entry
    return out


def workspace_python_names() -> set[str]:
    """Our own uv workspace members (skipped: they are ours, MIT; ADR-0030)."""
    root = tomllib.loads((REPO / "pyproject.toml").read_text(encoding="utf-8"))
    names = set()
    for member in root.get("tool", {}).get("uv", {}).get("workspace", {}).get("members", []):
        for folder in REPO.glob(member):
            pp = folder / "pyproject.toml"
            if pp.is_file():
                names.add(normalize_name(tomllib.loads(pp.read_text(encoding="utf-8"))["project"]["name"]))
    return names


def check_python(report: list[dict], permissive: list[str], copyleft, ours: set[str],
                 reviewed: dict[str, dict] | None = None) -> list[str]:
    """Every package's licence in `permissive` or a notice-only licence
    (ADR-0039). A package named in
    workers-copyleft.txt may also be LGPL; GPL and AGPL never, named or not.
    A package whose metadata says UNKNOWN takes the licence reviewed for its
    exact version, if there is one (still checked like any other)."""
    # ADR-0039: the notice-only licences ADR-0034 allows in native code are
    # allowed for the workers' Python packages too (NumPy's 0BSD, Pillow's
    # MIT-CMU); their notices ship with the install.
    plain = permissive_predicate(list(permissive) + list(NOTICE_ONLY))
    named = {normalize_name(n) for n in copyleft}
    reviewed = reviewed or {}
    problems = []
    for pkg in report:
        name = normalize_name(pkg["Name"])
        if name in ours:
            continue
        licence = python_licence(pkg)
        entry = reviewed.get(name)
        if licence.upper() == "UNKNOWN" and entry is not None and str(entry["version"]) == pkg.get("Version"):
            licence = entry["licence"]
        if name in named:
            allowed = lambda lid: plain(lid) or is_lgpl(lid)  # noqa: E731
            where = "for a package in workers-copyleft.txt (LGPL only, never GPL)"
        else:
            allowed = plain
            where = "in services/workers (LGPL only by name in workers-copyleft.txt; GPL never)"
        ok, why = licence_ok(licence, allowed)
        if not ok:
            problems.append(f"{pkg['Name']}=={pkg.get('Version', '?')}: {licence} is not allowed {where} {why}".rstrip())
    return problems


# --- native files in the workers' folder (ADR-0034) -------------------------------

NATIVE_SUFFIXES = (".dll", ".pyd", ".exe", ".so", ".dylib")

# Licences ADR-0034 allows in native code inside the Windows install, on top of
# permissive.txt; the same list as tools/engine-pack/licences.py.
NOTICE_ONLY = ("BSL-1.0", "IJG", "libpng-2.0", "libtiff", "bzip2-1.0.6", "0BSD", "FTL", "MIT-CMU")

NATIVE_ALLOWED = NOTICE_ONLY + (
    "EPL-1.0",  # like MPL-2.0: unmodified, changes published
    # netlib LAPACK inside OpenBLAS (NumPy, SciPy): BSD-3-Clause with Open MPI's
    # header lines. No ADR names it yet; allowed pending confirmation, as in the
    # engine pack (docs/licensing.md, "LAPACK").
    "BSD-3-Clause-Open-MPI",
    "LicenseRef-Public-Domain",  # docs/licensing.md item 1 (SQLite, liblzma)
)

# ADR-0041: notice-only licences of the code SciPy builds into its modules,
# allowed in the workers' native files only (not in permissive.txt, and not in
# the engine pack's list, which has no need of them): Qhull in scipy/spatial,
# and xsf's qd (BSD-3-Clause-LBNL) and kokkos mdspan (the LLVM exception) in
# scipy/special. Their notices ship in the workers' licenses folder.
WORKERS_NATIVE_ALLOWED = ("Qhull", "BSD-3-Clause-LBNL", "Apache-2.0 WITH LLVM-exception")

# Licences ADR-0032 and ADR-0034 allow only for named files (patterns on the path
# relative to the workers folder). Any other GPL, LGPL or AGPL fails.
NATIVE_RESTRICTED = {
    # Open CASCADE: its own DLLs, real names, own folder (ADR-0032).
    "LGPL-2.1-only WITH OCCT-exception-1.0": ("**/OCP/occt/TK*.dll",),
    # The GCC runtime compiled into OpenBLAS in NumPy and SciPy, and nothing else.
    "GPL-3.0-or-later WITH GCC-exception-3.1": (
        "**/numpy.libs/libscipy_openblas*.dll",
        "**/scipy.libs/libscipy_openblas*.dll",
    ),
    # The Microsoft C++ runtime, under Visual Studio's redistribution terms.
    "LicenseRef-MSVC-Redist": ("**/vcruntime140*.dll", "**/msvcp140*.dll", "**/vcomp140.dll", "**/concrt140.dll"),
}


def is_native(rel: str) -> bool:
    base = rel.rsplit("/", 1)[-1].lower()
    return base.endswith(NATIVE_SUFFIXES) or ".so." in base


def glob_regex(pattern: str) -> re.Pattern:
    """A path glob: `*` and `?` stay within one folder, `**/` is any number of
    folders, `[...]` a set of characters. Case-insensitive."""
    out, i = [], 0
    while i < len(pattern):
        if pattern.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif pattern.startswith("**", i):
            out.append(".*")
            i += 2
        elif pattern[i] == "*":
            out.append("[^/]*")
            i += 1
        elif pattern[i] == "?":
            out.append("[^/]")
            i += 1
        elif pattern[i] == "[" and "]" in pattern[i + 1 :]:
            j = pattern.index("]", i + 1)
            body = pattern[i + 1 : j]
            body = body.replace("\\", "\\\\")
            out.append("[" + ("^" + body[1:] if body.startswith("!") else body) + "]")
            i = j + 1
        else:
            out.append(re.escape(pattern[i]))
            i += 1
    return re.compile("".join(out) + r"\Z", re.I)


def path_matches(rel: str, patterns) -> bool:
    return any(glob_regex(p).match(rel) for p in patterns)


def native_licence_ok(text: str, rel: str, permissive: list[str]) -> tuple[bool, str]:
    base = {i.lower() for i in (*permissive, *NATIVE_ALLOWED, *WORKERS_NATIVE_ALLOWED)}
    restricted = {k.lower(): v for k, v in NATIVE_RESTRICTED.items()}

    def allowed(lid: str) -> bool:
        if lid.lower() in restricted:
            return path_matches(rel, restricted[lid.lower()])
        if is_gpl_or_lgpl(lid) or is_agpl(lid):
            return False
        return lid.lower() in base

    return licence_ok(text, allowed)


def read_native_rules(path: Path) -> list[dict]:
    """[[file]] of the workers' reviewed list: pattern, licence, source, and for a
    file a Python package installed, that package and its exact version."""
    rules = []
    for n, entry in enumerate(tomllib.loads(path.read_text(encoding="utf-8")).get("file", []), 1):
        for key in ("pattern", "licence", "source"):
            if key not in entry:
                raise ValueError(f"{path.name}: [[file]] #{n} has no {key}")
        if ("package" in entry) != ("version" in entry):
            raise ValueError(f"{path.name}: [[file]] #{n} needs both package and version, or neither")
        rules.append(entry)
    return rules


def installed_owners(root: Path) -> dict[str, tuple[str, str]]:
    """Path (relative to `root`, posix) of every file a wheel installed ->
    (package, version), from each *.dist-info/RECORD."""
    owners = {}
    top = root.resolve()
    for record in root.rglob("*.dist-info/RECORD"):
        name, _, version = record.parent.name[: -len(".dist-info")].partition("-")
        site = record.parent.parent
        for line in record.read_text(encoding="utf-8").splitlines():
            entry = line.split(",", 1)[0].strip()
            if not entry:
                continue
            try:
                rel = (site / entry).resolve().relative_to(top).as_posix()
            except ValueError:
                continue
            owners[rel] = (normalize_name(name), version)
    return owners


def check_native(root: Path, rules: list[dict], permissive: list[str]) -> tuple[list[tuple[str, str, str]], list[str]]:
    """Every native file under `root` (DLL, .pyd, EXE, shared object) maps to the
    first reviewed rule its path matches, with a licence ADR-0034 allows there. A
    file a package installed needs a rule naming that package and its exact
    version, so an upgrade is reviewed again. Returns (rows, problems)."""
    owners = installed_owners(root)
    rows, problems = [], []
    files = sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file())
    for rel in files:
        if not is_native(rel):
            continue
        owner = owners.get(rel)
        rule = next((r for r in rules if path_matches(rel, [r["pattern"]])), None)
        if rule is None:
            problems.append(f"{rel}: no reviewed licence (read its licence, then add a [[file]] rule)")
            continue
        if "package" in rule:
            want = (normalize_name(rule["package"]), str(rule["version"]))
            if owner != want:
                found = f"{owner[0]} {owner[1]}" if owner else "no package"
                problems.append(f"{rel}: reviewed for {want[0]} {want[1]}, found {found}: review it again")
                continue
        elif owner is not None:
            problems.append(f"{rel}: installed by {owner[0]} {owner[1]}; its rule must name that package and version")
            continue
        ok, why = native_licence_ok(rule["licence"], rel, permissive)
        if not ok:
            problems.append(f"{rel}: {rule['licence']} is not allowed here (ADR-0034) {why}".rstrip())
            continue
        rows.append((rel, rule["licence"], rule["source"]))
    if not rows and not problems:
        problems.append(f"{root}: no native files found; is this the workers folder?")
    return rows, problems


def render_native(rows: list[tuple[str, str, str]]) -> str:
    out = ["# Native files in the workers folder", "",
           "Generated by .github/license-allowlists/check_licenses.py (P1-05, ADR-0034).", "",
           "| File | Licence | From |", "|---|---|---|"]
    out += [f"| `{rel}` | {lic} | {src} |" for rel, lic, src in rows]
    return "\n".join(out) + "\n"


# --- Gradle (the Android APK's Maven dependencies) ------------------------------

# How POMs name licences: their URL (without scheme, `www.`, a trailing `/` or a
# `.txt`/`.html`/`.php` ending) or their name (lower case, single spaces), as
# SPDX ids. Anything else is unknown, and fails.
POM_LICENCE_URLS = {
    "apache.org/licenses/license-2.0": "Apache-2.0",
    "opensource.org/licenses/apache-2.0": "Apache-2.0",
    "opensource.org/licenses/mit": "MIT",
    "opensource.org/licenses/mit-license": "MIT",
    "opensource.org/licenses/bsd-license": "BSD-3-Clause",
    "opensource.org/licenses/bsd-3-clause": "BSD-3-Clause",
    "opensource.org/licenses/bsd-2-clause": "BSD-2-Clause",
    "opensource.org/licenses/isc": "ISC",
    "mozilla.org/mpl/2.0": "MPL-2.0",
    "creativecommons.org/publicdomain/zero/1.0": "CC0-1.0",
    "unlicense.org": "Unlicense",
}
POM_LICENCE_NAMES = {
    "apache 2": "Apache-2.0",
    "apache 2.0": "Apache-2.0",
    "apache-2": "Apache-2.0",  # SoLoader, fbjni and others: "Apache-2" / "APACHE-2"
    "apache license 2.0": "Apache-2.0",
    "apache license v2.0": "Apache-2.0",
    "apache license, version 2.0": "Apache-2.0",
    "apache software license - version 2.0": "Apache-2.0",
    "apache-2.0": "Apache-2.0",
    "asl 2.0": "Apache-2.0",
    "the apache license, version 2.0": "Apache-2.0",
    "the apache software license, version 2.0": "Apache-2.0",
    "mit": "MIT",
    "mit license": "MIT",
    "the mit license": "MIT",
    "bsd-3-clause": "BSD-3-Clause",
    "bsd 3-clause": "BSD-3-Clause",
    "new bsd license": "BSD-3-Clause",
    "the 3-clause bsd license": "BSD-3-Clause",
    "bsd-2-clause": "BSD-2-Clause",
    "the 2-clause bsd license": "BSD-2-Clause",
    "isc": "ISC",
    "mozilla public license 2.0": "MPL-2.0",
    "mozilla public license, version 2.0": "MPL-2.0",
    "cc0": "CC0-1.0",
    "cc0-1.0": "CC0-1.0",
    "the unlicense": "Unlicense",
}


def pom_url_key(url: str) -> str:
    key = re.sub(r"^[a-z]+://", "", url.strip().lower())
    key = re.sub(r"^www\.", "", key).rstrip("/")
    return re.sub(r"\.(txt|html?|php)$", "", key)


def pom_licence(name: str, url: str) -> str | None:
    """One POM <license> as an SPDX id, or None when it cannot be named. A
    GPL-family licence is always named as one, whatever its URL says."""
    words = " ".join(name.lower().split())
    if re.fullmatch(r"(a|l)?gpl-[0-9.]+(-only|-or-later)?", words):
        return name.strip()
    if "affero" in words or re.search(r"\bagpl", words):
        return "AGPL-3.0-only"
    if "lesser" in words or "library general" in words or re.search(r"\blgpl", words):
        return "LGPL-2.1-only"
    if "general public license" in words or re.search(r"\bgpl", words):
        return "GPL-2.0-only"
    if words in POM_LICENCE_NAMES:
        return POM_LICENCE_NAMES[words]
    if url and pom_url_key(url) in POM_LICENCE_URLS:
        return POM_LICENCE_URLS[pom_url_key(url)]
    return None


def read_pom(path: Path) -> tuple[str | None, list[tuple[str, str]]]:
    """A POM's parent ("group:name:version" or None) and its <license> (name, url) pairs."""
    import xml.etree.ElementTree as ET
    root = ET.parse(path).getroot()
    for el in root.iter():
        if isinstance(el.tag, str) and "}" in el.tag:
            el.tag = el.tag.split("}", 1)[1]
    text = lambda el, tag: (el.findtext(tag) or "").strip()  # noqa: E731
    parent = root.find("parent")
    parent_id = None
    if parent is not None:
        parent_id = f"{text(parent, 'groupId')}:{text(parent, 'artifactId')}:{text(parent, 'version')}"
    licences = [(text(lic, "name"), text(lic, "url")) for lic in root.findall("licenses/license")]
    return parent_id, licences


def parse_maven_poms(text: str) -> tuple[list[str], dict[str, Path], list[str]]:
    """maven-poms.init.gradle's lines: (modules, POMs by module, problems). Any
    other line (Gradle's own output) is ignored."""
    modules: list[str] = []
    poms: dict[str, Path] = {}
    problems: list[str] = []
    for line in text.splitlines():
        parts = line.rstrip("\r").split("\t")
        if parts[0] == "module" and len(parts) == 2:
            modules.append(parts[1])
        elif parts[0] == "pom" and len(parts) == 3:
            poms[parts[1]] = Path(parts[2])
        elif parts[0] == "failed" and len(parts) == 2:
            problems.append(f"{parts[1]}: did not resolve, so its licence is unknown")
    return sorted(set(modules)), poms, problems


def read_android_reviewed(path: Path) -> dict[str, str]:
    """`group:name version SPDX reason`: {"group:name:version": SPDX}."""
    reviewed = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        fields = line.split()
        if len(fields) < 4 or fields[0].count(":") != 1:
            raise ValueError(f"{path.name}: needs `group:name version licence reason`: {line}")
        reviewed[f"{fields[0]}:{fields[1]}"] = fields[2]
    return reviewed


def check_gradle(modules: list[str], poms: dict[str, Path], permissive: list[str],
                 reviewed: dict[str, str] | None = None,
                 found: dict[str, str] | None = None) -> list[str]:
    """The problems; `found` (when given) gets each module's licence as checked."""
    allowed = permissive_predicate(permissive)
    reviewed = reviewed or {}
    found = {} if found is None else found
    problems = []
    for module in modules:
        if module not in poms:
            problems.append(f"{module}: no POM, so its licence is unknown")
            continue
        stated: list[tuple[str, str]] = []
        seen, current = set(), module
        while current and current in poms and current not in seen:
            seen.add(current)
            parent, stated = read_pom(poms[current])
            if stated:
                break
            current = parent
        if not stated:
            if module in reviewed:
                problems += reviewed_problems(module, reviewed[module], allowed)
                found[module] = reviewed[module]
                continue
            problems.append(f"{module}: its POMs name no licence (review it in {ANDROID_REVIEWED_FILE.name})")
            continue
        unknown = []
        named = []
        for name, url in stated:
            lid = pom_licence(name, url)
            if lid is not None:
                named.append(lid)
            if lid is None:
                unknown.append(f"{module}: unknown licence {name or '(no name)'!r} {url}".rstrip())
            elif not allowed(lid):
                problems.append(f"{module}: {lid} ({name}) is not allowed in the app")
        # A licence the POM states but the mapper cannot name (such as "BSD
        # License") takes the one a person read in the module's files, for
        # this exact version; a named licence that fails is never overridden.
        if unknown and module in reviewed:
            problems += reviewed_problems(module, reviewed[module], allowed)
            found[module] = reviewed[module]
        else:
            problems += unknown
            found[module] = " AND ".join(sorted(set(named))) or "unknown"
    return problems


def maven_notices(found: dict[str, str]) -> str:
    """The phone's Maven notices (apps/mobile/src/notices/maven.json): one
    entry per module, sorted, as JSON."""
    rows = []
    for module in found:
        group, name, version = module.split(":", 2)
        rows.append({"module": f"{group}:{name}", "version": version, "licence": found[module]})
    rows.sort(key=lambda r: (r["module"], r["version"]))
    return json.dumps(rows, indent=2) + "\n"


def notices_problems(path: Path, expected: str) -> list[str]:
    have = path.read_text(encoding="utf-8").replace("\r\n", "\n") if path.exists() else None
    if have == expected:
        return []
    return [f"{path} does not list the APK's Maven modules as they are; run `just android-notices` "
            "(or write the list below to it), then `pnpm --filter @refab/mobile run notices`:\n" + expected]


def reviewed_problems(module: str, licence: str, allowed) -> list[str]:
    ok, why = licence_ok(licence, allowed)
    return [] if ok else [f"{module}: reviewed as {licence}, which is not allowed in the app {why}".rstrip()]


# --- deny.toml ------------------------------------------------------------------


def check_deny_sync(deny_toml: Path, permissive: list[str]) -> list[str]:
    allow = tomllib.loads(deny_toml.read_text(encoding="utf-8")).get("licenses", {}).get("allow", [])
    problems = []
    for lid in sorted(set(allow) - set(permissive)):
        problems.append(f"deny.toml allows {lid}, which permissive.txt does not")
    for lid in sorted(set(permissive) - set(allow)):
        problems.append(f"permissive.txt allows {lid}, which deny.toml does not")
    return problems


# --- command line ---------------------------------------------------------------


def run(cmd: list[str]) -> str:
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        sys.stderr.write(res.stdout + res.stderr)
        raise SystemExit(f"licences: command failed ({res.returncode}): {' '.join(cmd)}")
    return res.stdout


def finish(what: str, checked: str, problems: list[str]) -> int:
    if problems:
        print(f"licences {what}: {len(problems)} not allowed (docs/licensing.md, Policy)")
        for p in problems:
            print("  " + p)
        return 1
    print(f"licences {what} ok: {checked}")
    return 0


def main(argv: list[str]) -> int:
    if argv[1:] == ["--self-test"]:
        result = unittest.main(module=__name__, argv=[argv[0]], exit=False).result
        return 0 if result.wasSuccessful() else 1
    permissive = read_list(PERMISSIVE_FILE)
    if len(argv) >= 4 and argv[1] == "npm" and argv[2] == "--":
        report = parse_pnpm_output(run(argv[3:]))
        count = sum(len(v) for v in report.values())
        problems = check_npm(report, permissive, read_build_only(BUILD_ONLY_FILE))
        return finish("npm (apps/mobile, apps/bridge/ui)", f"{count} package(s) checked", problems)
    if len(argv) >= 4 and argv[1] == "python" and argv[2] == "--":
        report = json.loads(run(argv[3:]))
        problems = check_python(report, permissive, read_copyleft(COPYLEFT_FILE), workspace_python_names(),
                                read_reviewed_python(WORKERS_REVIEWED_FILE))
        return finish("python (services/workers)", f"{len(report)} package(s) checked", problems)
    if len(argv) in (3, 5) and argv[1] == "native" and (len(argv) == 3 or argv[3] == "--out"):
        root = Path(argv[2])
        if not root.is_dir():
            raise SystemExit(f"licences: {root} is not a folder")
        rows, problems = check_native(root, read_native_rules(WORKERS_REVIEWED_FILE), permissive)
        if len(argv) == 5:
            Path(argv[4]).write_text(render_native(rows), encoding="utf-8")
        return finish(f"native files ({root})", f"{len(rows)} file(s) checked", problems)
    if len(argv) >= 4 and argv[1] == "gradle" and "--" in argv[2:]:
        split = argv.index("--", 2)
        opts, cmd = argv[2:split], argv[split + 1:]
        if not cmd or (opts and (len(opts) != 2 or opts[0] not in ("--notices", "--write-notices"))):
            print(__doc__)
            return 2
        modules, poms, problems = parse_maven_poms(run(cmd))
        if not modules and not problems:
            problems = ["the command listed no Maven modules (is it maven-poms.init.gradle's task?)"]
        found: dict[str, str] = {}
        problems += check_gradle(modules, poms, permissive, read_android_reviewed(ANDROID_REVIEWED_FILE), found)
        if opts and opts[0] == "--write-notices":
            Path(opts[1]).write_text(maven_notices(found), encoding="utf-8")
        elif opts:
            problems += notices_problems(Path(opts[1]), maven_notices(found))
        return finish("gradle (apps/mobile APK)", f"{len(modules)} Maven module(s) checked", problems)
    if len(argv) == 3 and argv[1] == "deny-sync":
        return finish("deny.toml", f"its allow-list equals {PERMISSIVE_FILE.name}", check_deny_sync(Path(argv[2]), permissive))
    print(__doc__)
    return 2


# --- unit tests -----------------------------------------------------------------

POLICY = ["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "MPL-2.0",
          "Unicode-3.0", "Unicode-DFS-2016", "CC0-1.0", "Unlicense",
          "PSF-2.0", "Python-2.0"]  # ADR-0026


def npm_report(**licences):
    return {lic: [{"name": name, "versions": ["1.0.0"]}] for name, lic in licences.items()}


def py_pkg(name, expression="UNKNOWN", classifier="UNKNOWN", metadata="UNKNOWN"):
    return {"Name": name, "Version": "1.0", "License-Expression": expression,
            "License-Classifier": classifier, "License-Metadata": metadata}


class Expressions(unittest.TestCase):
    ok = staticmethod(permissive_predicate(POLICY))

    def test_single_id(self):
        self.assertTrue(evaluate("MIT", self.ok))
        self.assertFalse(evaluate("GPL-3.0-only", self.ok))

    def test_ids_are_case_insensitive(self):
        self.assertTrue(evaluate("mit", self.ok))

    def test_or_needs_one_side(self):
        self.assertTrue(evaluate("(BSD-3-Clause OR GPL-2.0)", self.ok))
        self.assertTrue(evaluate("MIT OR Apache-2.0", self.ok))

    def test_and_needs_both_sides(self):
        self.assertFalse(evaluate("MIT AND GPL-3.0-only", self.ok))
        self.assertTrue(evaluate("MIT AND Unicode-3.0", self.ok))

    def test_and_binds_tighter_than_or(self):
        self.assertTrue(evaluate("GPL-3.0-only AND MIT OR Apache-2.0", self.ok))
        self.assertFalse(evaluate("GPL-3.0-only AND (MIT OR Apache-2.0)", self.ok))

    def test_with_exception_is_judged_by_its_licence(self):
        self.assertTrue(evaluate("Apache-2.0 WITH LLVM-exception", self.ok))
        self.assertFalse(evaluate("GPL-2.0-only WITH Classpath-exception-2.0", self.ok))

    def test_unknown_strings_fail(self):
        for text in ("UNKNOWN", "UNLICENSED", "SEE LICENSE IN LICENSE.md", "MIT*", "BSD", "Proprietary"):
            with self.subTest(text=text):
                self.assertFalse(licence_ok(text, self.ok)[0])

    def test_malformed_expressions_fail(self):
        for text in ("", "(MIT", "MIT OR", "AND MIT", "MIT WITH", "MIT )"):
            with self.subTest(text=text):
                self.assertFalse(licence_ok(text, self.ok)[0])


class Npm(unittest.TestCase):
    def test_permissive_packages_pass(self):
        report = npm_report(**{"ms": "MIT", "a": "(MIT OR Apache-2.0)", "b": "ISC", "c": "MPL-2.0", "d": "CC0-1.0"})
        self.assertEqual(check_npm(report, POLICY), [])

    def test_gpl_fails(self):
        problems = check_npm(npm_report(**{"ffmpeg-static": "GPL-3.0-or-later"}), POLICY)
        self.assertEqual(len(problems), 1)
        self.assertIn("ffmpeg-static@1.0.0: GPL-3.0-or-later", problems[0])

    def test_agpl_and_lgpl_fail(self):
        self.assertEqual(len(check_npm(npm_report(a="AGPL-3.0-only", b="LGPL-2.1-or-later"), POLICY)), 2)

    def test_non_commercial_fails(self):
        self.assertEqual(len(check_npm(npm_report(a="CC-BY-NC-4.0"), POLICY)), 1)

    def test_dual_licence_with_permissive_side_passes(self):
        self.assertEqual(check_npm(npm_report(**{"node-forge": "(BSD-3-Clause OR GPL-2.0)"}), POLICY), [])

    def test_our_own_packages_are_skipped(self):
        self.assertEqual(check_npm(npm_report(**{"@refab/protocol": "UNLICENSED"}), POLICY), [])

    def test_empty_pnpm_output(self):
        self.assertEqual(parse_pnpm_output("No licenses in packages found\n"), {})

    def test_build_only_licence_fails_unless_named(self):
        report = npm_report(**{"caniuse-lite": "CC-BY-4.0", "sax": "BlueOak-1.0.0"})
        self.assertEqual(len(check_npm(report, POLICY)), 2)
        self.assertEqual(check_npm(report, POLICY, {"caniuse-lite": "CC-BY-4.0", "sax": "BlueOak-1.0.0"}), [])

    def test_naming_one_package_does_not_allow_its_licence_in_another(self):
        report = npm_report(**{"sax": "BlueOak-1.0.0", "sneaky": "BlueOak-1.0.0"})
        problems = check_npm(report, POLICY, {"sax": "BlueOak-1.0.0"})
        self.assertEqual(len(problems), 1)
        self.assertIn("sneaky", problems[0])

    def test_named_package_may_carry_only_its_listed_licence(self):
        listed = {"jsc-safe-url": "0BSD"}
        self.assertEqual(len(check_npm(npm_report(**{"jsc-safe-url": "CC-BY-4.0"}), POLICY, listed)), 1)
        self.assertEqual(len(check_npm(npm_report(**{"jsc-safe-url": "GPL-3.0-only"}), POLICY, listed)), 1)
        self.assertEqual(len(check_npm(npm_report(**{"jsc-safe-url": "0BSD AND GPL-2.0-only"}), POLICY, listed)), 1)
        self.assertEqual(check_npm(npm_report(**{"jsc-safe-url": "0BSD OR MIT"}), POLICY, listed), [])

    def test_named_package_with_unknown_licence_fails(self):
        self.assertEqual(len(check_npm(npm_report(**{"sax": "UNKNOWN"}), POLICY, {"sax": "BlueOak-1.0.0"})), 1)


class Python(unittest.TestCase):
    def check(self, pkgs, copyleft=(), reviewed=None):
        return check_python(pkgs, POLICY, list(copyleft), {"refab-workers"}, reviewed)

    def test_expression_classifier_and_metadata_sources(self):
        pkgs = [py_pkg("pytest", expression="MIT"),
                py_pkg("packaging", expression="Apache-2.0 OR BSD-2-Clause"),
                py_pkg("pluggy", classifier="MIT License", metadata="MIT"),
                py_pkg("old", metadata="BSD License")]
        self.assertEqual(self.check(pkgs), [])

    def test_every_classifier_must_pass(self):
        pkgs = [py_pkg("mixed", classifier="MIT License; GNU General Public License v3 (GPLv3)")]
        self.assertEqual(len(self.check(pkgs)), 1)

    def test_unknown_licence_fails(self):
        self.assertEqual(len(self.check([py_pkg("mystery")])), 1)
        self.assertEqual(len(self.check([py_pkg("odd", classifier="Other/Proprietary License")])), 1)

    def test_gpl_is_refused_even_when_listed(self):
        """docs/licensing.md item 6: GPL never, named in workers-copyleft.txt or not."""
        for pkg in (py_pkg("cadquery-ocp", expression="GPL-3.0-only"),
                    py_pkg("cadquery-ocp", expression="GPL-2.0-or-later WITH Classpath-exception-2.0"),
                    py_pkg("cadquery-ocp", expression="LGPL-2.1-only AND GPL-3.0-only"),
                    py_pkg("cadquery-ocp", classifier="GNU General Public License v3 (GPLv3)"),
                    py_pkg("cadquery-ocp", classifier="GNU General Public License (GPL)")):
            with self.subTest(pkg=pkg):
                self.assertEqual(len(self.check([pkg])), 1)
                self.assertEqual(len(self.check([pkg], copyleft=["cadquery-ocp"])), 1)

    def test_lgpl_only_for_listed_packages(self):
        """LGPL passes for a package named in workers-copyleft.txt, and only for it."""
        ocp = py_pkg("cadquery-ocp-novtk", expression="LGPL-2.1-only WITH OCCT-exception-1.0")
        self.assertEqual(len(self.check([ocp])), 1)
        self.assertEqual(self.check([ocp], copyleft=["cadquery-ocp-novtk"]), [])
        classifier = py_pkg("cadquery_ocp", classifier="GNU Lesser General Public License v2 (LGPLv2)")
        self.assertEqual(self.check([classifier], copyleft=["cadquery-ocp"]), [])
        sneaky = py_pkg("sneaky", expression="LGPL-3.0-only")
        problems = self.check([ocp, sneaky], copyleft=["cadquery-ocp-novtk"])
        self.assertEqual(len(problems), 1)
        self.assertIn("sneaky", problems[0])

    def test_notice_only_licences_pass_for_python_packages(self):
        """ADR-0039: NumPy's 0BSD part and Pillow's MIT-CMU pass; an unknown
        or non-commercial licence still fails."""
        numpy = py_pkg("numpy", expression="BSD-3-Clause AND 0BSD AND MIT AND Zlib AND CC0-1.0")
        pillow = py_pkg("pillow", expression="MIT-CMU")
        self.assertEqual(self.check([numpy, pillow]), [])
        self.assertEqual(len(self.check([py_pkg("nc", expression="CC-BY-NC-4.0")])), 1)
        self.assertEqual(len(self.check([py_pkg("gpl", expression="GPL-3.0-only AND 0BSD")])), 1)

    def test_agpl_fails_even_when_named(self):
        pkgs = [py_pkg("cadquery-ocp", expression="AGPL-3.0-or-later"),
                py_pkg("cadquery-ocp-novtk", classifier="GNU Affero General Public License v3")]
        self.assertEqual(len(self.check(pkgs, copyleft=["cadquery-ocp", "cadquery-ocp-novtk"])), 2)

    def test_names_are_normalized(self):
        pkg = py_pkg("CadQuery_OCP.NoVTK", expression="LGPL-2.1-only")
        self.assertEqual(self.check([pkg], copyleft=["cadquery-ocp-novtk"]), [])

    def test_our_workspace_packages_are_skipped(self):
        self.assertEqual(self.check([py_pkg("refab_workers", expression="LicenseRef-Proprietary")]), [])

    def test_audit_spellings_are_read(self):
        """ADR-0034: the spellings the P1 audit found (asttokens' "Apache 2.0")."""
        pkgs = [py_pkg("asttokens", metadata="Apache 2.0"), py_pkg("x", expression="Apache License 2.0")]
        self.assertEqual(self.check(pkgs), [])

    def test_unknown_metadata_takes_the_reviewed_licence_for_its_version(self):
        reviewed = {"ocpsvg": {"version": "1.0", "licence": "Apache-2.0", "file": "LICENSE"}}
        self.assertEqual(self.check([py_pkg("ocpsvg")], reviewed=reviewed), [])
        other = dict(py_pkg("ocpsvg"), Version="1.1")
        self.assertEqual(len(self.check([other], reviewed=reviewed)), 1)  # a new version is reviewed again

    def test_a_reviewed_licence_never_overrides_stated_metadata(self):
        reviewed = {"pymeshlab": {"version": "1.0", "licence": "MIT", "file": "LICENSE"}}
        self.assertEqual(len(self.check([py_pkg("pymeshlab", expression="GPL-3.0-only")], reviewed=reviewed)), 1)

    def test_a_reviewed_licence_is_still_checked(self):
        reviewed = {"odd": {"version": "1.0", "licence": "GPL-2.0-only", "file": "COPYING"}}
        self.assertEqual(len(self.check([py_pkg("odd")], reviewed=reviewed)), 1)


class Gradle(unittest.TestCase):
    """The APK's Maven dependencies: what each POM, or its parent, states."""

    def setUp(self):
        import tempfile
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.poms: dict[str, Path] = {}

    def pom(self, module, licences=(), parent=None):
        group, name, version = module.split(":")
        parent_xml = ""
        if parent:
            pg, pn, pv = parent.split(":")
            parent_xml = f"<parent><groupId>{pg}</groupId><artifactId>{pn}</artifactId><version>{pv}</version></parent>"
        lic_xml = "".join(f"<license><name>{n}</name><url>{u}</url></license>" for n, u in licences)
        lic_xml = f"<licenses>{lic_xml}</licenses>" if licences else ""
        path = Path(self.dir.name) / f"{name}-{version}.pom"
        path.write_text(
            '<?xml version="1.0"?><project xmlns="http://maven.apache.org/POM/4.0.0">'
            f"{parent_xml}<groupId>{group}</groupId><artifactId>{name}</artifactId>"
            f"<version>{version}</version>{lic_xml}</project>", encoding="utf-8")
        self.poms[module] = path

    def check(self, modules, reviewed=None):
        return check_gradle(modules, self.poms, POLICY, reviewed)

    def test_permissive_poms_pass(self):
        self.pom("com.squareup.okhttp3:okhttp:4.9.2",
                 [("The Apache Software License, Version 2.0", "http://www.apache.org/licenses/LICENSE-2.0.txt")])
        self.pom("com.facebook.react:react-android:0.79.2", [("MIT License", "https://opensource.org/licenses/MIT")])
        self.pom("x:by-url:1", [("Some words", "https://www.apache.org/licenses/LICENSE-2.0.html")])
        self.assertEqual(self.check(list(self.poms)), [])

    def test_gpl_lgpl_and_agpl_fail(self):
        for name, url in (("GNU General Public License, version 2", "https://www.gnu.org/licenses/gpl-2.0.html"),
                          ("GPL2 w/ CPE", "https://openjdk.org/legal/gplv2+ce.html"),
                          ("GNU Lesser General Public License", "https://www.gnu.org/licenses/lgpl.html"),
                          ("LGPL-2.1-only", ""),
                          ("GNU Affero General Public License v3", "https://www.gnu.org/licenses/agpl-3.0.html"),
                          # A GPL name is GPL whatever URL it gives.
                          ("GNU General Public License", "http://www.apache.org/licenses/LICENSE-2.0.txt")):
            with self.subTest(name=name):
                self.pom("x:copyleft:1", [(name, url)])
                problems = self.check(["x:copyleft:1"])
                self.assertEqual(len(problems), 1)
                self.assertIn("is not allowed", problems[0])

    def test_unknown_licence_fails(self):
        for name, url in (("Android Software Development Kit License", "https://developer.android.com/studio/terms.html"),
                          ("Eclipse Public License 1.0", "http://www.eclipse.org/legal/epl-v10.html"),
                          ("", ""), ("BSD", "")):
            with self.subTest(name=name):
                self.pom("x:odd:1", [(name, url)])
                self.assertEqual(len(self.check(["x:odd:1"])), 1)

    def test_apache_2_spellings_pass(self):
        # SoLoader's and fbjni's POMs: "Apache-2" with the project's LICENSE URL; others "APACHE-2".
        self.pom("com.facebook.soloader:soloader:0.12.1", [("Apache-2", "https://github.com/facebook/soloader/blob/main/LICENSE")])
        self.pom("x:upper:1", [("APACHE-2", "https://www.apache.org/licenses/LICENSE-2.0")])
        self.pom("x:upper-own-url:1", [("APACHE-2", "https://example.org/upper/LICENSE")])
        self.assertEqual(self.check(list(self.poms)), [])
        # Close spellings that are not Apache-2.0 still fail.
        for name in ("Apache", "Apache-1.1", "Apache-22"):
            with self.subTest(name=name):
                self.pom("x:not-quite:1", [(name, "https://example.org/y/LICENSE")])
                self.assertEqual(len(self.check(["x:not-quite:1"])), 1)

    def test_an_unnamed_pom_licence_takes_the_reviewed_one_for_its_version(self):
        # bolts-tasks 1.4.0: "BSD License" with the project's LICENSE URL, which
        # was the 3-clause BSD text at its tag (android-reviewed.txt).
        bolts = [("BSD License", "https://example.org/Bolts-Android/blob/master/LICENSE")]
        self.pom("com.parse.bolts:bolts-tasks:1.4.0", bolts)
        self.pom("com.parse.bolts:bolts-tasks:1.5.0", bolts)
        reviewed = {"com.parse.bolts:bolts-tasks:1.4.0": "BSD-3-Clause"}
        self.assertEqual(self.check(["com.parse.bolts:bolts-tasks:1.4.0"], reviewed), [])
        # Without a review, or for another version, it is unknown and fails.
        self.assertEqual(len(self.check(["com.parse.bolts:bolts-tasks:1.4.0"])), 1)
        self.assertEqual(len(self.check(["com.parse.bolts:bolts-tasks:1.5.0"], reviewed)), 1)
        # A reviewed licence must itself pass.
        self.assertEqual(len(self.check(["com.parse.bolts:bolts-tasks:1.4.0"],
                                        {"com.parse.bolts:bolts-tasks:1.4.0": "LicenseRef-Proprietary"})), 1)
        # The Android SDK License is unknown by name and URL; a review that names it still fails.
        self.pom("x:sdk:1", [("Android Software Development Kit License", "https://developer.android.com/studio/terms.html")])
        self.assertEqual(len(self.check(["x:sdk:1"], {"x:sdk:1": "LicenseRef-Android-SDK"})), 1)
        # A review never overrides a licence the POM names and refuses, even beside an unknown one.
        self.pom("x:gpl-and-odd:1", [("GPL-2.0-only", ""), ("BSD License", "")])
        self.assertEqual(len(self.check(["x:gpl-and-odd:1"], {"x:gpl-and-odd:1": "MIT"})), 1)

    def test_every_licence_in_a_pom_must_pass(self):
        self.pom("x:dual:1", [("Apache-2.0", ""), ("GNU General Public License", "")])
        self.assertEqual(len(self.check(["x:dual:1"])), 1)

    def test_the_nearest_parent_that_names_a_licence_counts(self):
        self.pom("org.hamcrest:hamcrest-parent:1.3", [("New BSD License", "http://www.opensource.org/licenses/bsd-license.php")])
        self.pom("org.hamcrest:hamcrest-core:1.3", parent="org.hamcrest:hamcrest-parent:1.3")
        self.assertEqual(self.check(["org.hamcrest:hamcrest-core:1.3"]), [])
        self.pom("x:gpl-parent:1", [("GPL-3.0-only", "")])
        self.pom("x:child:1", parent="x:gpl-parent:1")
        self.assertEqual(len(self.check(["x:child:1"])), 1)
        # The child's own licence wins over its parent's.
        self.pom("x:mit-child:1", [("MIT", "")], parent="x:gpl-parent:1")
        self.assertEqual(self.check(["x:mit-child:1"]), [])

    def test_no_pom_or_no_licence_fails(self):
        self.assertEqual(len(self.check(["x:missing:1"])), 1)
        self.pom("x:silent:1", parent="x:absent-parent:1")
        self.assertEqual(len(self.check(["x:silent:1"])), 1)

    def test_a_reviewed_licence_is_for_its_version_and_still_checked(self):
        self.pom("x:silent:1")
        self.pom("x:silent:2")
        self.assertEqual(self.check(["x:silent:1"], {"x:silent:1": "MIT"}), [])
        self.assertEqual(len(self.check(["x:silent:2"], {"x:silent:1": "MIT"})), 1)
        self.assertEqual(len(self.check(["x:silent:1"], {"x:silent:1": "GPL-2.0-only"})), 1)
        # A reviewed licence never overrides one the POM states.
        self.pom("x:stated:1", [("GPL-3.0-only", "")])
        self.assertEqual(len(self.check(["x:stated:1"], {"x:stated:1": "MIT"})), 1)

    def test_the_init_scripts_lines_are_read(self):
        text = ("Picked up JAVA_TOOL_OPTIONS: ...\n"
                "module\tcom.squareup.okio:okio:2.8.0\n"
                "module\tcom.squareup.okio:okio:2.8.0\n"
                "pom\tcom.squareup.okio:okio:2.8.0\t/cache/okio-2.8.0.pom\n"
                "nopom\tx:y:1\n"
                "failed\tcom.example:gone:1.0\n")
        modules, poms, problems = parse_maven_poms(text)
        self.assertEqual(modules, ["com.squareup.okio:okio:2.8.0"])
        self.assertEqual(poms, {"com.squareup.okio:okio:2.8.0": Path("/cache/okio-2.8.0.pom")})
        self.assertEqual(len(problems), 1)
        self.assertIn("com.example:gone:1.0", problems[0])

    def test_the_notices_list_each_module_with_its_licence(self):
        self.pom("com.google.zxing:core:3.5.4", [("The Apache Software License, Version 2.0", "")])
        self.pom("x:silent:1")
        found: dict[str, str] = {}
        self.assertEqual(check_gradle(["com.google.zxing:core:3.5.4", "x:silent:1"], self.poms, POLICY,
                                      {"x:silent:1": "MIT"}, found), [])
        text = maven_notices(found)
        self.assertEqual(json.loads(text), [
            {"module": "com.google.zxing:core", "version": "3.5.4", "licence": "Apache-2.0"},
            {"module": "x:silent", "version": "1", "licence": "MIT"},
        ])
        path = Path(self.dir.name) / "maven.json"
        self.assertEqual(len(notices_problems(path, text)), 1)  # missing
        path.write_text(text, encoding="utf-8")
        self.assertEqual(notices_problems(path, text), [])
        path.write_text(text.replace("3.5.4", "3.5.3"), encoding="utf-8")
        self.assertEqual(len(notices_problems(path, text)), 1)  # out of date

    def test_the_committed_notices_file_reads(self):
        rows = json.loads((HERE.parent.parent / "apps/mobile/src/notices/maven.json").read_text(encoding="utf-8"))
        self.assertEqual(rows, sorted(rows, key=lambda r: (r["module"], r["version"])))
        allowed = permissive_predicate(read_list(PERMISSIVE_FILE))
        for r in rows:
            self.assertEqual(set(r), {"module", "version", "licence"})
            self.assertTrue(licence_ok(r["licence"], allowed)[0], r)

    def test_the_committed_reviewed_file_reads(self):
        for module, licence in read_android_reviewed(ANDROID_REVIEWED_FILE).items():
            self.assertEqual(module.count(":"), 2)
            self.assertTrue(licence_ok(licence, permissive_predicate(read_list(PERMISSIVE_FILE)))[0], module)


class CopyleftFile(unittest.TestCase):
    def read(self, text):
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "workers-copyleft.txt"
            p.write_text(text, encoding="utf-8")
            return read_copyleft(p)

    def test_the_committed_file_reads(self):
        for name in read_copyleft(COPYLEFT_FILE):
            self.assertIn(name, OCCT_PACKAGES)

    def test_open_cascade_with_lgpl_is_accepted(self):
        self.assertEqual(self.read("cadquery-ocp-novtk LGPL-2.1-only OCCT, ADR-0032\n"),
                         {"cadquery-ocp-novtk": "LGPL-2.1-only"})

    def test_only_open_cascade_and_only_lgpl(self):
        for bad in ("pymeshlab LGPL-2.1-only mesh", "cadquery-ocp GPL-3.0-only why",
                    "cadquery-ocp AGPL-3.0-only why", "cadquery-ocp MIT why", "cadquery-ocp",
                    "cadquery-ocp LGPL-2.1-only a\ncadquery_ocp LGPL-2.1-only b"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.read(bad + "\n")


# A fake workers folder: the runtime, a wheel with its RECORD, and native files.
RULES = [
    {"pattern": "python/python313.dll", "licence": "PSF-2.0 AND Zlib", "source": "CPython"},
    {"pattern": "python/_bz2.pyd", "licence": "PSF-2.0 AND bzip2-1.0.6", "source": "CPython"},
    {"pattern": "python/vcruntime140.dll", "licence": "LicenseRef-MSVC-Redist", "source": "MSVC"},
    {"pattern": "**/pydantic_core/*.pyd", "licence": "MIT", "source": "pydantic-core",
     "package": "pydantic-core", "version": "2.50.5"},
]


def make_workers(d: Path, files=("python/python313.dll", "python/_bz2.pyd", "python/vcruntime140.dll"),
                 wheel=("pydantic_core", "2.50.5", ["pydantic_core/_pydantic_core.cp313-win_amd64.pyd"])) -> Path:
    root = d / "workers"
    for rel in files:
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        (root / rel).write_bytes(b"MZ")
    if wheel:
        name, version, members = wheel
        site = root / "python/Lib/site-packages"
        info = site / f"{name}-{version}.dist-info"
        info.mkdir(parents=True)
        for rel in members:
            (site / rel).parent.mkdir(parents=True, exist_ok=True)
            (site / rel).write_bytes(b"MZ")
        (info / "RECORD").write_text("".join(f"{m},sha256=x,2\n" for m in members) + f"{info.name}/RECORD,,\n")
    return root


class Native(unittest.TestCase):
    def setUp(self):
        import tempfile
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def check(self, root, rules=RULES):
        return check_native(root, rules, POLICY)

    def test_reviewed_files_pass(self):
        rows, problems = self.check(make_workers(self.dir))
        self.assertEqual(problems, [])
        self.assertEqual(len(rows), 4)
        self.assertIn("| `python/_bz2.pyd` | PSF-2.0 AND bzip2-1.0.6 | CPython |", render_native(rows))

    def test_an_unreviewed_native_file_fails(self):
        root = make_workers(self.dir, files=("python/python313.dll", "python/mystery.dll"))
        _, problems = self.check(root)
        self.assertEqual(len(problems), 1)
        self.assertIn("python/mystery.dll: no reviewed licence", problems[0])

    def test_a_wheel_upgrade_is_reviewed_again(self):
        root = make_workers(self.dir, wheel=("pydantic_core", "2.51.0", ["pydantic_core/_pydantic_core.pyd"]))
        _, problems = self.check(root)
        self.assertEqual(len(problems), 1)
        self.assertIn("reviewed for pydantic-core 2.50.5, found pydantic-core 2.51.0", problems[0])

    def test_a_wheels_file_needs_a_rule_naming_the_package(self):
        root = make_workers(self.dir, wheel=("evil", "1.0", ["python313.dll"]))
        rules = [{"pattern": "**/python313.dll", "licence": "PSF-2.0", "source": "x"}] + RULES
        _, problems = self.check(root, rules)
        self.assertTrue(any("installed by evil 1.0" in p for p in problems), problems)

    def test_gpl_and_lgpl_fail_in_native_code(self):
        for licence in ("GPL-3.0-only", "LGPL-2.1-only", "AGPL-3.0-only", "GPL-2.0-only WITH Classpath-exception-2.0",
                        "MIT AND LGPL-3.0-or-later", "UNKNOWN", "LicenseRef-NVIDIA-CUDA-EULA"):
            with self.subTest(licence=licence):
                rules = [{"pattern": "python/python313.dll", "licence": licence, "source": "x"}] + RULES
                _, problems = self.check(make_workers(self.dir / licence.replace(" ", "_")), rules)
                self.assertEqual(len(problems), 1, problems)

    def test_adr_0034_licences_pass_in_native_code(self):
        for licence in ("BSL-1.0", "IJG", "libpng-2.0", "libtiff", "bzip2-1.0.6", "0BSD", "FTL", "MIT-CMU",
                        "EPL-1.0", "LicenseRef-Public-Domain", "BSD-3-Clause-Open-MPI"):
            with self.subTest(licence=licence):
                rules = [{"pattern": "python/python313.dll", "licence": licence, "source": "x"}] + RULES
                self.assertEqual(self.check(make_workers(self.dir / licence), rules)[1], [])

    def test_scipys_modules_pass_by_adr_0041(self):
        """SciPy 1.18.1's modules pass with the committed rule (Qhull, xsf);
        an unknown licence, GPL or another SciPy version still fails."""
        rules = read_native_rules(WORKERS_REVIEWED_FILE)
        modules = ["scipy/spatial/_qhull.cp313-win_amd64.pyd", "scipy/special/_ufuncs.cp313-win_amd64.pyd",
                   "scipy/_cyutility.cp313-win_amd64.pyd"]
        root = make_workers(self.dir / "ok", files=(), wheel=("scipy", "1.18.1", modules))
        rows, problems = self.check(root, rules)
        self.assertEqual(problems, [])
        self.assertEqual(len(rows), 3)
        self.assertTrue(all("Qhull" in lic and "BSD-3-Clause-LBNL" in lic for _, lic, _ in rows))
        for licence in ("Qhull", "BSD-3-Clause-LBNL", "Apache-2.0 WITH LLVM-exception",
                        "BSD-3-Clause AND MIT AND BSD-3-Clause-LBNL AND Apache-2.0 WITH LLVM-exception"):
            with self.subTest(licence=licence):
                self.assertTrue(native_licence_ok(licence, "python/Lib/site-packages/scipy/x.pyd", POLICY)[0])
        for licence in ("Qhull AND GPL-3.0-only", "Qhull AND LicenseRef-Unknown", "UNKNOWN",
                        "BSD-3-Clause-LBNL AND AGPL-3.0-only", "GPL-2.0-only WITH LLVM-exception"):
            with self.subTest(licence=licence):
                bad = [{"pattern": "**/scipy/**/*.pyd", "licence": licence, "source": "x",
                        "package": "scipy", "version": "1.18.1"}]
                _, problems = self.check(make_workers(self.dir / licence.replace(" ", "_"), files=(),
                                                      wheel=("scipy", "1.18.1", modules[:1])), bad)
                self.assertEqual(len(problems), 1, problems)
        _, problems = self.check(make_workers(self.dir / "next", files=(), wheel=("scipy", "1.19.0", modules[:1])),
                                 rules)
        self.assertIn("reviewed for scipy 1.18.1, found scipy 1.19.0", problems[0])
        # Only the workers' native files: not the phone's, Rust's or the Python
        # packages' list. (Apache-2.0 WITH LLVM-exception passes there already,
        # as Apache-2.0: an exception only adds permissions.)
        for licence in ("Qhull", "BSD-3-Clause-LBNL"):
            with self.subTest(permissive=licence):
                self.assertFalse(evaluate(licence, permissive_predicate(read_list(PERMISSIVE_FILE) + list(NOTICE_ONLY))))

    def test_pillows_avif_module_has_no_rule(self):
        """package.py leaves _avif out; if it came back, the check fails."""
        rules = read_native_rules(WORKERS_REVIEWED_FILE)
        root = make_workers(self.dir, files=(), wheel=("pillow", "13.0.0", ["PIL/_avif.cp313-win_amd64.pyd",
                                                                           "PIL/_imaging.cp313-win_amd64.pyd"]))
        rows, problems = self.check(root, rules)
        self.assertEqual([r[0] for r in rows], ["python/Lib/site-packages/PIL/_imaging.cp313-win_amd64.pyd"])
        self.assertEqual(len(problems), 1)
        self.assertIn("PIL/_avif.cp313-win_amd64.pyd: no reviewed licence", problems[0])

    def test_restricted_licences_only_for_their_files(self):
        occt = "LGPL-2.1-only WITH OCCT-exception-1.0"
        gcc = "BSD-3-Clause AND GPL-3.0-or-later WITH GCC-exception-3.1"
        cases = [
            (occt, "python/Lib/site-packages/OCP/occt/TKernel.dll", True),
            (occt, "python/Lib/site-packages/OCP/libs/freetype.dll", False),
            (occt, "python/Lib/site-packages/other/TKernel.dll", False),
            (gcc, "python/Lib/site-packages/numpy.libs/libscipy_openblas64_-1234.dll", True),
            (gcc, "python/Lib/site-packages/other.libs/libgcc_s.dll", False),
            ("LicenseRef-MSVC-Redist", "python/vcruntime140_1.dll", True),
            ("LicenseRef-MSVC-Redist", "python/python3.dll", False),
        ]
        for licence, rel, ok in cases:
            with self.subTest(licence=licence, rel=rel):
                self.assertEqual(native_licence_ok(licence, rel, POLICY)[0], ok)

    def test_globs_keep_star_within_a_folder(self):
        self.assertTrue(path_matches("python/_bz2.pyd", ["python/*.pyd"]))
        self.assertFalse(path_matches("python/Lib/site-packages/x/y.pyd", ["python/*.pyd"]))
        self.assertTrue(path_matches("python/Lib/site-packages/OCP/occt/TKernel.dll", ["**/OCP/occt/TK*.dll"]))
        self.assertTrue(path_matches("OCP/occt/TKernel.dll", ["**/OCP/occt/TK*.dll"]))
        self.assertTrue(path_matches("python/python313.dll", ["python/python3[0-9][0-9].dll"]))
        self.assertFalse(path_matches("python/python3.dll", ["python/python3[0-9][0-9].dll"]))
        self.assertTrue(path_matches("PYTHON/VCRUNTIME140_1.DLL", ["**/vcruntime140*.dll"]))

    def test_an_empty_folder_fails(self):
        (self.dir / "empty").mkdir()
        self.assertEqual(len(self.check(self.dir / "empty")[1]), 1)

    def test_with_exception_pair_is_judged_by_name_first(self):
        allowed = {"gpl-3.0-or-later with gcc-exception-3.1"}
        self.assertTrue(evaluate("GPL-3.0-or-later WITH GCC-exception-3.1", lambda lid: lid.lower() in allowed))
        self.assertFalse(evaluate("GPL-3.0-or-later", lambda lid: lid.lower() in allowed))

    def test_the_committed_reviewed_list_reads(self):
        rules = read_native_rules(WORKERS_REVIEWED_FILE)
        self.assertTrue(rules)
        for rule in rules:
            with self.subTest(pattern=rule["pattern"]):
                self.assertTrue(native_licence_ok(rule["licence"], rule["pattern"], read_list(PERMISSIVE_FILE))[0]
                                or any(rule["licence"].lower() == k.lower() for k in NATIVE_RESTRICTED))
        read_reviewed_python(WORKERS_REVIEWED_FILE)


class Files(unittest.TestCase):
    def test_permissive_file_is_the_policy(self):
        self.assertEqual(sorted(read_list(PERMISSIVE_FILE)), sorted(POLICY))

    def test_copyleft_file_has_no_gpl_or_agpl(self):
        for licence in read_copyleft(COPYLEFT_FILE).values():
            self.assertTrue(is_lgpl(licence))

    def test_build_only_file_names_only_build_only_licences(self):
        listed = read_build_only(BUILD_ONLY_FILE)
        self.assertTrue(listed)
        for name, licence in listed.items():
            with self.subTest(name=name):
                self.assertIn(licence, BUILD_ONLY_LICENCES)

    def test_build_only_licences_are_never_copyleft(self):
        for lid in BUILD_ONLY_LICENCES:
            self.assertFalse(is_gpl_or_lgpl(lid) or is_agpl(lid))

    def test_build_only_file_refuses_other_licences(self):
        import tempfile
        for bad in ("left-pad GPL-3.0-only build", "left-pad MIT build", "left-pad", "a 0BSD x\na 0BSD y"):
            with self.subTest(bad=bad), tempfile.TemporaryDirectory() as d:
                p = Path(d) / "npm-build-only.txt"
                p.write_text(bad + "\n", encoding="utf-8")
                with self.assertRaises(ValueError):
                    read_build_only(p)

    def test_deny_toml_matches_permissive_file(self):
        self.assertEqual(check_deny_sync(REPO / "deny.toml", read_list(PERMISSIVE_FILE)), [])

    def test_deny_sync_reports_drift(self):
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "deny.toml"
            p.write_text('[licenses]\nallow = ["MIT", "GPL-3.0"]\n', encoding="utf-8")
            problems = check_deny_sync(p, ["MIT", "ISC"])
        self.assertEqual(problems, ["deny.toml allows GPL-3.0, which permissive.txt does not",
                                    "permissive.txt allows ISC, which deny.toml does not"])


if __name__ == "__main__":
    sys.exit(main(sys.argv))
