#!/usr/bin/env python3
"""Check the installed OCP wheel on Windows (CI).

    python check_import.py ocp    import OCP; list every DLL the process loaded
    python check_import.py box    build123d makes a 1 x 2 x 3 box with this OCP

P1-15, "done when": `import OCP` loads no FreeImage and no LibRaw, the Open
CASCADE DLLs load under their real names from OCP/occt, and build123d works.
The DLL list comes from Windows itself (EnumProcessModules), not from the
wheel's contents, so a DLL found elsewhere on PATH would show here too.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

# A loaded DLL whose file name matches fails the check.
FORBIDDEN = re.compile(r"freeimage|libraw|^raw[-_.\d]|ffmpeg|avcodec|avformat|tbb|vtk", re.I)
# Upstream's delvewheel adds a hash: TKernel-22276bdc460e4975765c5c5b537e52a1.dll.
MANGLED = re.compile(r"^TK\w+-[0-9a-f]{32}\.dll$", re.I)


def loaded_modules() -> list[str]:
    import ctypes
    from ctypes import wintypes

    psapi = ctypes.WinDLL("psapi", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    # Declare every signature: without argtypes, ctypes passes a handle as a
    # C int, and the current-process pseudo-handle (-1 as a 64-bit pointer)
    # overflows it.
    kernel32.GetCurrentProcess.restype = wintypes.HANDLE
    kernel32.GetCurrentProcess.argtypes = []
    psapi.EnumProcessModules.restype = wintypes.BOOL
    psapi.EnumProcessModules.argtypes = [
        wintypes.HANDLE,
        ctypes.POINTER(wintypes.HMODULE),
        wintypes.DWORD,
        ctypes.POINTER(wintypes.DWORD),
    ]
    psapi.GetModuleFileNameExW.restype = wintypes.DWORD
    psapi.GetModuleFileNameExW.argtypes = [wintypes.HANDLE, wintypes.HMODULE, wintypes.LPWSTR, wintypes.DWORD]
    process = kernel32.GetCurrentProcess()
    needed = wintypes.DWORD()
    handles = (wintypes.HMODULE * 4096)()
    if not psapi.EnumProcessModules(process, handles, ctypes.sizeof(handles), ctypes.byref(needed)):
        raise OSError(ctypes.get_last_error(), "EnumProcessModules failed")
    count = needed.value // ctypes.sizeof(wintypes.HMODULE)
    out = []
    buf = ctypes.create_unicode_buffer(1024)
    for h in handles[:count]:
        if not h:
            continue
        psapi.GetModuleFileNameExW(process, h, buf, len(buf))
        out.append(buf.value)
    return out


def problems(paths: list[str], package: Path) -> list[str]:
    """What is wrong with this list of loaded DLL paths, for OCP installed at `package`."""
    found = []
    occt = [Path(p) for p in paths if Path(p).name.lower().startswith("tk") and Path(p).suffix.lower() == ".dll"]
    for p in paths:
        name = Path(p).name
        if FORBIDDEN.search(name):
            found.append(f"loaded {p}")
        if MANGLED.match(name):
            found.append(f"OCCT DLL with a mangled name: {p}")
    if not any(p.name.lower() == "tkernel.dll" for p in occt):
        found.append("TKernel.dll is not loaded under its real name")
    for p in occt:
        if p.parent.resolve() != (package / "occt").resolve():
            found.append(f"OCCT DLL loaded from outside OCP/occt: {p}")
    return found


def check_ocp() -> int:
    import OCP

    package = Path(OCP.__file__).resolve().parent
    from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox  # a submodule import, as build123d does

    BRepPrimAPI_MakeBox(1.0, 2.0, 3.0).Shape()
    paths = sorted(loaded_modules(), key=str.lower)
    print(f"OCP {OCP.__version__} from {package}; {len(paths)} modules loaded:")
    for p in paths:
        print(f"  {p}")
    bad = problems(paths, package)
    for b in bad:
        print(f"check_import: FAIL {b}", file=sys.stderr)
    return 1 if bad else 0


def check_box() -> int:
    from build123d import Box

    box = Box(1, 2, 3)
    volume = box.volume
    print(f"build123d Box(1, 2, 3).volume = {volume}")
    if abs(volume - 6.0) > 1e-9:
        print("check_import: FAIL wrong volume", file=sys.stderr)
        return 1
    return 0


def main(argv: list[str]) -> int:
    if argv == ["ocp"]:
        return check_ocp()
    if argv == ["box"]:
        return check_box()
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
