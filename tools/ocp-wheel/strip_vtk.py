#!/usr/bin/env python3
"""Take VTK out of OCP's generated sources, for a wheel with no VTK.

    python3 strip_vtk.py <OCP source folder>

P1-15 (ADR-0032). CadQuery/OCP publishes its generated pybind11 sources
(OCP_src_stubs_Windows.zip) with VTK bindings. Refab's wheel has no VTK, as
the PyPI cadquery-ocp-novtk wheel, so this does what CadQuery's own build
(ocp-build-system, Apache-2.0) does for that variant, written fresh:
  - CMakeLists.txt: drop find_package(VTK ...), its status message and the
    VTK:: link targets, and link fmt header-only (no fmt DLL ships);
  - delete the IVtk* binding sources;
  - delete every source line that includes an IVtk header or registers an
    IVtk module or an NCollection template on an IVtk type.
Each CMake edit must apply exactly once, so a new OCP release whose text moved
fails here instead of building something else.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

FIND_VTK = re.compile(r"^find_package\(\s*VTK\b.*?^\)\s*\n", re.M | re.S)
VTK_MESSAGE = re.compile(r"^message\(\s*STATUS\s+\"VTK .*?found\"\s*\)\s*\n", re.M)
VTK_TARGET = re.compile(r"[ \t]*\bVTK::\w+")
FMT_TARGET = re.compile(r"\bfmt::fmt\b(?!-)")

# Source lines that need VTK: IVtk headers, IVtk module registration (and its
# forward declarations), NCollection templates on IVtk types.
VTK_LINE = re.compile(r"#include\s*<IVtk_\w*\.hxx>|register_IVtk|register_template_NCollection_\w*<IVtk_")


class StripError(RuntimeError):
    pass


def strip_cmake(text: str) -> str:
    out, n = FIND_VTK.subn("", text)
    if n != 1:
        raise StripError(f"CMakeLists.txt: expected one find_package(VTK ...), found {n}")
    out, n = VTK_MESSAGE.subn("", out)
    if n > 1:
        raise StripError(f"CMakeLists.txt: {n} VTK status messages")
    out, n = VTK_TARGET.subn("", out)
    if n == 0:
        raise StripError("CMakeLists.txt: no VTK:: link targets")
    out, n = FMT_TARGET.subn("fmt::fmt-header-only", out)
    if n != 1:
        raise StripError(f"CMakeLists.txt: expected fmt::fmt once, found it {n} times")
    if "VTK" in out:
        raise StripError("CMakeLists.txt: VTK is still named after stripping")
    return out


def strip_source(text: str) -> tuple[str, int]:
    kept, dropped = [], 0
    for line in text.splitlines(keepends=True):
        if VTK_LINE.search(line):
            dropped += 1
        else:
            kept.append(line)
    return "".join(kept), dropped


def strip(src: Path) -> dict:
    cmake = src / "CMakeLists.txt"
    cmake.write_text(strip_cmake(cmake.read_text(encoding="utf-8")), encoding="utf-8")
    removed = sorted(p.name for p in src.glob("IVtk*") if p.is_file())
    if not removed:
        raise StripError("no IVtk* sources: is this OCP's source folder?")
    for name in removed:
        (src / name).unlink()
    lines = 0
    for path in sorted(src.glob("*.cpp")):
        text = path.read_text(encoding="utf-8")
        new, dropped = strip_source(text)
        if dropped:
            path.write_text(new, encoding="utf-8")
            lines += dropped
    for path in sorted(src.glob("*.cpp")):
        if "IVtk" in path.read_text(encoding="utf-8"):
            raise StripError(f"{path.name} still names IVtk")
    return {"files_removed": removed, "lines_removed": lines}


def main(argv: list[str]) -> int:
    if len(argv) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        result = strip(Path(argv[0]))
    except StripError as e:
        print(f"strip_vtk: {e}", file=sys.stderr)
        return 1
    print(f"strip_vtk: removed {len(result['files_removed'])} IVtk files and {result['lines_removed']} lines")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
