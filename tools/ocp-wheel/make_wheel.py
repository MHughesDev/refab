#!/usr/bin/env python3
"""Lay out and pack Refab's OCP wheel (cadquery-ocp-novtk built without FreeImage).

    python make_wheel.py stage --pyd <OCP.cp313-win_amd64.pyd> --occt-bin <OCCT bin> \
        --vcpkg-installed <dir> --triplet <triplet> --notice NAME=FILE ... --out <stage>
    python make_wheel.py tree --stage <stage>          (Windows: imports the module)
    python make_wheel.py pack --stage <stage> --version <v> --python-tag cp313 --out <dist>

P1-15 (ADR-0032). The wheel holds the package `OCP`:
    OCP/__init__.py               adds occt/ and libs/ to the DLL search path, then
                                  `from OCP.OCP import *`, as the upstream wheel does
    OCP/OCP.cp313-win_amd64.pyd   the bindings
    OCP/occt/TK*.dll              Open CASCADE, under their real names, on their own,
                                  so a user can replace them (LGPL-2.1, ADR-0032)
    OCP/libs/*.dll                the other DLLs they import (FreeType)
    OCP/licenses/                 every notice; README.txt says how to replace OCCT
    OCP/<module>/__init__.py      one per binding module (`tree`), so that
                                  `from OCP.gp import gp_Pnt` works
The DLLs are exactly those the .pyd reaches through its import tables
(tools/engine-pack/pe_imports.py); Windows and the VC++ runtime stay out.
Standard library only.
"""

from __future__ import annotations

import argparse
import base64
import csv
import hashlib
import inspect
import io
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "engine-pack"))

import licences  # noqa: E402
import pe_imports  # noqa: E402

DIST_NAME = "cadquery-ocp-novtk"

INIT = '''"""OCP: Python bindings for Open CASCADE Technology (Refab's build, P1-15).

Open CASCADE's DLLs are in occt/ under their own names and can be replaced by
builds of the same version (see licenses/README.txt).
"""

import os as _os

_here = _os.path.dirname(__file__)
_dll_dirs = [_os.add_dll_directory(_os.path.join(_here, _d)) for _d in ("occt", "libs") if _os.path.isdir(_os.path.join(_here, _d))]

from OCP.OCP import *  # noqa: E402,F403
from OCP.OCP import __version__  # noqa: E402,F401
'''

REPLACE_README = """Open CASCADE Technology in this package
=======================================

The DLLs in OCP/occt are Open CASCADE Technology {occt}, unmodified, built from
https://github.com/Open-Cascade-SAS/OCCT at tag {occt_tag} {occt_commit}
without FreeImage, FFmpeg, TBB, VTK or OpenVR. They are licensed under the GNU LGPL 2.1 with the
Open CASCADE exception (OCCT/LICENSE_LGPL_21.txt, OCCT/OCCT_LGPL_EXCEPTION.txt).

You may replace them with your own build of the same OCCT version: put DLLs with
the same names in OCP/occt. The build settings are in Refab's repository,
tools/ocp-wheel/build-ocp.ps1.

The exact source they were built from, that commit's files with no patches, is
occt-{occt}-source.tar.gz: a file on each Refab release on GitHub, beside the
installer (ADR-0043), made by the same build as this package.

The other files: OCP.*.pyd is CadQuery/OCP {ocp} (Apache-2.0, OCP/LICENSE),
compiled with pybind11 (BSD-3-Clause) and fmt (MIT); OCP/libs holds FreeType
(FreeType License). The list of every file in this package with its licence,
licences.md, is kept beside the package in its build's files; a Refab install
lists every native file of its workers in workers/licences-native.md.
"""


def readme(occt: str, occt_tag: str, ocp: str, occt_commit: str = "") -> str:
    """OCP/licenses/README.txt."""
    return REPLACE_README.format(occt=occt, occt_tag=occt_tag, ocp=ocp,
                                 occt_commit=f"(commit {occt_commit})" if occt_commit else "")


def stage(args) -> int:
    out = Path(args.out)
    pyd = Path(args.pyd)
    occt_bin = Path(args.occt_bin)
    vbin = Path(args.vcpkg_installed) / args.triplet / "bin"
    if out.exists():
        shutil.rmtree(out)
    pkg = out / "OCP"
    for d in ("occt", "libs", "licenses"):
        (pkg / d).mkdir(parents=True)
    deps = pe_imports.closure([pyd], [occt_bin, vbin], [Path(d) for d in args.system_dir])
    problems = [f"{n} (imported by {p}) is in neither {occt_bin} nor {vbin}" for n, p in sorted(deps.missing.items())]
    python = {n for n in deps.python if n != f"python{args.python_tag[2:]}.dll"}
    problems += [f"imports a different Python: {n}" for n in sorted(python)]
    if problems:
        for p in problems:
            print(f"make_wheel: {p}", file=sys.stderr)
        return 1
    shutil.copy2(pyd, pkg / pyd.name)
    (pkg / "__init__.py").write_text(INIT, encoding="utf-8")
    ports = licences.read_vcpkg(Path(args.vcpkg_installed), args.triplet)
    owners = licences.binary_owners(ports)
    for low, path in sorted(deps.found.items()):
        if path.parent.resolve() == occt_bin.resolve() and low.startswith("tk"):
            shutil.copy2(path, pkg / "occt" / path.name)
            continue
        shutil.copy2(path, pkg / "libs" / path.name)
        owner = owners.get(low)
        if owner and ports[owner].copyright is not None:
            (pkg / "licenses" / f"{ports[owner].name}.txt").write_text(ports[owner].copyright, encoding="utf-8")
    for spec in args.notice:
        name, src = spec.split("=", 1)
        dst = pkg / "licenses" / name
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
    (pkg / "licenses" / "README.txt").write_text(
        readme(args.occt_version, args.occt_tag, args.ocp_version, args.occt_commit), encoding="utf-8"
    )
    print(f"make_wheel: staged {len(deps.found)} DLLs ({sum(1 for _ in (pkg / 'occt').iterdir())} OCCT) in {out}")
    return 0


def write_tree(module, dest: Path) -> list[str]:
    """One package per binding submodule, re-exporting it (as upstream's ocp-tree.py).

    `module` is the imported extension (or a stand-in in the tests); each member
    module whose name starts with the parent's name gets dest/<attr>/__init__.py
    with `from ..<qualified name> import *`, recursively."""
    written = []
    for name, obj in inspect.getmembers(module):
        if inspect.ismodule(obj) and obj.__name__.startswith(module.__name__ + "."):
            sub = dest / name
            sub.mkdir(exist_ok=True)
            (sub / "__init__.py").write_text(f"from ..{obj.__name__} import *\n", encoding="utf-8")
            written.append(sub.as_posix())
            written += write_tree(obj, sub)
    return written


TREE_SCRIPT = """
import os, sys
stage, tmp = sys.argv[1], sys.argv[2]
for d in ("occt", "libs"):
    os.add_dll_directory(os.path.join(stage, "OCP", d))
sys.path.insert(0, tmp)
sys.path.insert(0, sys.argv[3])
import OCP
import make_wheel
from pathlib import Path
print(len(make_wheel.write_tree(OCP, Path(stage) / "OCP")), "modules")
"""


def tree(args) -> int:
    """Import the bare extension (as upstream does) and write the module tree."""
    st = Path(args.stage)
    pyds = list((st / "OCP").glob("OCP.*.pyd"))
    if len(pyds) != 1:
        print(f"make_wheel: expected one OCP.*.pyd in {st / 'OCP'}", file=sys.stderr)
        return 1
    tmp = st.parent / "_ocp_tree"
    if tmp.exists():
        shutil.rmtree(tmp)
    tmp.mkdir()
    shutil.copy2(pyds[0], tmp / pyds[0].name)
    try:
        r = subprocess.run([sys.executable, "-I", "-c", TREE_SCRIPT, str(st), str(tmp), str(HERE)], check=False)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return r.returncode


def record_line(arc: str, data: bytes) -> list[str]:
    digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
    return [arc, f"sha256={digest}", str(len(data))]


def pack(args) -> int:
    st = Path(args.stage)
    tag = f"{args.python_tag}-{args.python_tag}-{args.platform}"
    norm = DIST_NAME.replace("-", "_")
    info = f"{norm}-{args.version}.dist-info"
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    wheel = out / f"{norm}-{args.version}-{tag}.whl"
    metadata = "\n".join(
        [
            "Metadata-Version: 2.1",
            f"Name: {DIST_NAME}",
            f"Version: {args.version}",
            "Summary: OCP, Python bindings for Open CASCADE, built by Refab without VTK and FreeImage",
            "License: Apache-2.0 AND LGPL-2.1-only WITH OCCT-exception-1.0 AND BSD-3-Clause AND MIT AND FTL",
            f"Requires-Python: >=3.{args.python_tag[3:]},<3.{int(args.python_tag[3:]) + 1}",
            "",
            "Refab's build of CadQuery/OCP (P1-15). See OCP/licenses/README.txt.",
            "",
        ]
    )
    wheel_meta = "\n".join(
        ["Wheel-Version: 1.0", "Generator: refab-make-wheel", "Root-Is-Purelib: false", f"Tag: {tag}", ""]
    )
    files = sorted(p for p in st.rglob("*") if p.is_file() and "__pycache__" not in p.parts)
    records = []
    with zipfile.ZipFile(wheel, "w", zipfile.ZIP_DEFLATED) as z:
        for p in files:
            arc = p.relative_to(st).as_posix()
            data = p.read_bytes()
            z.writestr(arc, data)
            records.append(record_line(arc, data))
        for name, text in (("METADATA", metadata), ("WHEEL", wheel_meta), ("top_level.txt", "OCP\n")):
            data = text.encode("utf-8")
            z.writestr(f"{info}/{name}", data)
            records.append(record_line(f"{info}/{name}", data))
        buf = io.StringIO()
        w = csv.writer(buf, lineterminator="\n")
        w.writerows(records)
        w.writerow([f"{info}/RECORD", "", ""])
        z.writestr(f"{info}/RECORD", buf.getvalue())
    print(f"make_wheel: {wheel}")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("stage")
    s.add_argument("--pyd", required=True)
    s.add_argument("--occt-bin", required=True, help="the folder of OCCT's installed DLLs")
    s.add_argument("--vcpkg-installed", required=True)
    s.add_argument("--triplet", default="x64-windows-refab")
    s.add_argument("--system-dir", action="append", default=[])
    s.add_argument("--notice", action="append", default=[], help="NAME=FILE copied to OCP/licenses/NAME")
    s.add_argument("--python-tag", default="cp313")
    s.add_argument("--occt-version", required=True)
    s.add_argument("--occt-tag", required=True)
    s.add_argument("--occt-commit", default="", help="the commit the tag points at (occt_source.py checked it)")
    s.add_argument("--ocp-version", required=True)
    s.add_argument("--out", required=True)
    t = sub.add_parser("tree")
    t.add_argument("--stage", required=True)
    p = sub.add_parser("pack")
    p.add_argument("--stage", required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--python-tag", default="cp313")
    p.add_argument("--platform", default="win_amd64")
    p.add_argument("--out", required=True)
    args = ap.parse_args(argv)
    return {"stage": stage, "tree": tree, "pack": pack}[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())
