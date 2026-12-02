#!/usr/bin/env python3
"""Check dependency licences against docs/licensing.md "Policy" (ADR-0013).

    python3 check_licenses.py npm -- pnpm --filter A --filter B licenses list --json
    python3 check_licenses.py python -- <command printing `pip-licenses --format=json --from=all`>
    python3 check_licenses.py deny-sync deny.toml
    python3 check_licenses.py --self-test

`npm` and `python` run the command after `--`, fail if it fails, and check every
package it reports:
  - npm (apps/mobile, apps/bridge/ui; distributed): every licence in permissive.txt,
    except that a package named in npm-build-only.txt (a build tool, never in the
    app's bundle) may also carry the licence listed for it there.
  - python (services/workers; cloud): every licence in permissive.txt, except that a
    package named in workers-copyleft.txt may also be GPL or LGPL. AGPL never.
`deny-sync` fails unless deny.toml [licenses].allow equals permissive.txt.

Licences are SPDX expressions: `A OR B` passes if either side passes, `A AND B`
only if both do, and `A WITH exception` as A. Anything that is not a known SPDX id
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
BUILD_ONLY_FILE = HERE / "npm-build-only.txt"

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
        if op("WITH"):  # an exception only grants more permissions
            take()
            if peek() is None:
                raise BadExpression(f"licence {text!r} ends after WITH")
            take()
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


def python_licence(pkg: dict) -> str:
    """One SPDX expression for a `pip-licenses --from=all` entry: the License-Expression
    if there is one, else the classifiers (all must pass), else the License field."""
    expr = pkg.get("License-Expression", "UNKNOWN")
    if expr and expr != "UNKNOWN":
        return expr
    classifiers = pkg.get("License-Classifier", "UNKNOWN")
    if classifiers and classifiers != "UNKNOWN":
        ids = [CLASSIFIERS.get(c.strip().lower(), "UNKNOWN-CLASSIFIER") for c in classifiers.split(";")]
        return " AND ".join(ids)
    meta = (pkg.get("License-Metadata") or "UNKNOWN").strip()
    return CLASSIFIERS.get(meta.lower(), meta)


def workspace_python_names() -> set[str]:
    """Our own uv workspace members (skipped: they are LicenseRef-Proprietary)."""
    root = tomllib.loads((REPO / "pyproject.toml").read_text(encoding="utf-8"))
    names = set()
    for member in root.get("tool", {}).get("uv", {}).get("workspace", {}).get("members", []):
        for folder in REPO.glob(member):
            pp = folder / "pyproject.toml"
            if pp.is_file():
                names.add(normalize_name(tomllib.loads(pp.read_text(encoding="utf-8"))["project"]["name"]))
    return names


def check_python(report: list[dict], permissive: list[str], copyleft: list[str], ours: set[str]) -> list[str]:
    plain = permissive_predicate(permissive)
    named = {normalize_name(n) for n in copyleft}
    problems = []
    for pkg in report:
        name = normalize_name(pkg["Name"])
        if name in ours:
            continue
        licence = python_licence(pkg)
        if name in named:
            allowed = lambda lid: plain(lid) or (is_gpl_or_lgpl(lid) and not is_agpl(lid))  # noqa: E731
            where = "for a package in workers-copyleft.txt"
        else:
            allowed = plain
            where = "in services/workers (GPL/LGPL only by name in workers-copyleft.txt)"
        ok, why = licence_ok(licence, allowed)
        if not ok:
            problems.append(f"{pkg['Name']}=={pkg.get('Version', '?')}: {licence} is not allowed {where} {why}".rstrip())
    return problems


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
        problems = check_python(report, permissive, read_list(COPYLEFT_FILE), workspace_python_names())
        return finish("python (services/workers)", f"{len(report)} package(s) checked", problems)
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
    def check(self, pkgs, copyleft=()):
        return check_python(pkgs, POLICY, list(copyleft), {"refab-workers"})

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

    def test_gpl_fails_unless_named(self):
        pkg = py_pkg("PyMeshLab", expression="GPL-3.0-only")
        self.assertEqual(len(self.check([pkg])), 1)
        self.assertEqual(self.check([pkg], copyleft=["pymeshlab"]), [])

    def test_named_package_may_be_lgpl_or_classifier_gpl(self):
        pkgs = [py_pkg("pymeshfix", classifier="GNU General Public License v3 (GPLv3)"),
                py_pkg("cadquery-ocp", expression="LGPL-2.1-only")]
        self.assertEqual(self.check(pkgs, copyleft=["pymeshfix", "cadquery_ocp"]), [])

    def test_agpl_fails_even_when_named(self):
        pkgs = [py_pkg("someagpl", expression="AGPL-3.0-or-later"),
                py_pkg("other", classifier="GNU Affero General Public License v3")]
        self.assertEqual(len(self.check(pkgs, copyleft=["someagpl", "other"])), 2)

    def test_naming_one_package_does_not_allow_gpl_in_another(self):
        pkgs = [py_pkg("pymeshlab", expression="GPL-3.0-only"), py_pkg("sneaky", expression="GPL-2.0-only")]
        problems = self.check(pkgs, copyleft=["pymeshlab"])
        self.assertEqual(len(problems), 1)
        self.assertIn("sneaky", problems[0])

    def test_names_are_normalized(self):
        self.assertEqual(self.check([py_pkg("Py_Mesh.Lab", expression="GPL-3.0-only")], copyleft=["py-mesh-lab"]), [])

    def test_our_workspace_packages_are_skipped(self):
        self.assertEqual(self.check([py_pkg("refab_workers", expression="LicenseRef-Proprietary")]), [])


class Files(unittest.TestCase):
    def test_permissive_file_is_the_policy(self):
        self.assertEqual(sorted(read_list(PERMISSIVE_FILE)), sorted(POLICY))

    def test_copyleft_file_has_no_agpl(self):
        text = COPYLEFT_FILE.read_text(encoding="utf-8")
        for line in text.splitlines():
            if not line.lstrip().startswith("#"):
                self.assertNotIn("AGPL", line.upper())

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
