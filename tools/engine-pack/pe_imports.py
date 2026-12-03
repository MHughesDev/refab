#!/usr/bin/env python3
"""Read the DLL names a Windows PE file (EXE, DLL, PYD) imports, and follow them.

    python3 pe_imports.py <file>...      print each file's imports

P1-15. Used to copy into the engine pack and the OCP wheel exactly the DLLs the
shipped programs load (and to prove what `import OCP` can load), instead of
whole `bin` folders. Reads the import table and the delay-load import table.
Standard library only, so it is tested on Linux with synthetic PE files.
"""

from __future__ import annotations

import struct
import sys
from dataclasses import dataclass, field
from pathlib import Path

IMPORT_DIR = 1
DELAY_IMPORT_DIR = 13


class NotPE(ValueError):
    pass


def imports(data: bytes) -> list[str]:
    """DLL names imported by the PE image in `data`, in table order, normal then delay-load."""
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise NotPE("no MZ header")
    (pe_off,) = struct.unpack_from("<I", data, 0x3C)
    if data[pe_off : pe_off + 4] != b"PE\0\0":
        raise NotPE("no PE signature")
    coff = pe_off + 4
    _machine, nsections, _ts, _sym, _nsym, opt_size, _chars = struct.unpack_from("<HHIIIHH", data, coff)
    opt = coff + 20
    (magic,) = struct.unpack_from("<H", data, opt)
    if magic == 0x20B:  # PE32+
        (image_base,) = struct.unpack_from("<Q", data, opt + 24)
        ndirs_off, dirs_off = opt + 108, opt + 112
    elif magic == 0x10B:  # PE32
        (image_base,) = struct.unpack_from("<I", data, opt + 28)
        ndirs_off, dirs_off = opt + 92, opt + 96
    else:
        raise NotPE(f"unknown optional header magic {magic:#x}")
    (ndirs,) = struct.unpack_from("<I", data, ndirs_off)
    sections = []
    sec = opt + opt_size
    for i in range(nsections):
        _name, vsize, vaddr, rawsize, rawptr = struct.unpack_from("<8sIIII", data, sec + 40 * i)
        sections.append((vaddr, max(vsize, rawsize), rawptr))

    def off(rva: int) -> int:
        for vaddr, size, rawptr in sections:
            if vaddr <= rva < vaddr + size:
                return rva - vaddr + rawptr
        raise NotPE(f"RVA {rva:#x} is in no section")

    def cstr(rva: int) -> str:
        o = off(rva)
        end = data.index(b"\0", o)
        return data[o:end].decode("ascii", "replace")

    def directory(index: int) -> tuple[int, int]:
        if index >= ndirs:
            return 0, 0
        return struct.unpack_from("<II", data, dirs_off + 8 * index)

    names = []
    rva, size = directory(IMPORT_DIR)
    if rva and size:
        o = off(rva)
        while True:
            oft, _ts, _fwd, name_rva, ft = struct.unpack_from("<IIIII", data, o)
            if not (oft or name_rva or ft):
                break
            names.append(cstr(name_rva))
            o += 20
    rva, size = directory(DELAY_IMPORT_DIR)
    if rva and size:
        o = off(rva)
        while True:
            attrs, name_rva, *_rest = struct.unpack_from("<IIIIIIII", data, o)
            if not name_rva:
                break
            if not attrs & 1:  # old style: a virtual address, not an RVA
                name_rva -= image_base
            names.append(cstr(name_rva))
            o += 32
    return names


# Windows and the Visual C++ redistributable. These never ship inside the pack or
# the wheel: Windows has them, or the Refab installer installs the official
# VC++ Redistributable (P1 audit, open question 5), or the NVIDIA driver has them.
SYSTEM_PREFIXES = ("api-ms-win-", "ext-ms-")
SYSTEM_DLLS = frozenset(
    n.lower()
    for n in """
    advapi32.dll bcrypt.dll cfgmgr32.dll comctl32.dll comdlg32.dll crypt32.dll d3d11.dll d3d12.dll
    dbgeng.dll dbghelp.dll dwmapi.dll dxgi.dll gdi32.dll glu32.dll imm32.dll iphlpapi.dll kernel32.dll
    mpr.dll msvcrt.dll netapi32.dll ntdll.dll ole32.dll oleaut32.dll opengl32.dll powrprof.dll psapi.dll
    rpcrt4.dll secur32.dll setupapi.dll shell32.dll shlwapi.dll ucrtbase.dll user32.dll userenv.dll
    uxtheme.dll version.dll winmm.dll winspool.drv ws2_32.dll wsock32.dll normaliz.dll wldap32.dll
    nvcuda.dll nvml.dll
    msvcp140.dll msvcp140_1.dll msvcp140_2.dll msvcp140_atomic_wait.dll msvcp140_codecvt_ids.dll
    vcruntime140.dll vcruntime140_1.dll vcomp140.dll concrt140.dll
    """.split()
)


def is_system(name: str) -> bool:
    n = name.lower()
    return n in SYSTEM_DLLS or n.startswith(SYSTEM_PREFIXES)


@dataclass
class Closure:
    found: dict[str, Path] = field(default_factory=dict)  # lower name -> file to ship
    system: set[str] = field(default_factory=set)  # names left to Windows / the redistributable
    missing: dict[str, str] = field(default_factory=dict)  # lower name -> who imports it
    python: set[str] = field(default_factory=set)  # python3*.dll: the interpreter's own


def closure(roots: list[Path], search: list[Path], system_dirs: list[Path] = (), read=None) -> Closure:
    """Follow imports from `roots`. A name is shipped when found in `search` (in order),
    left out when it is a system DLL (by name, or present in `system_dirs`), and
    reported missing otherwise."""
    read = read or (lambda p: p.read_bytes())
    out = Closure()
    todo = [(r, "(root)") for r in roots]
    seen = set()
    while todo:
        path, _parent = todo.pop()
        key = str(path).lower()
        if key in seen:
            continue
        seen.add(key)
        for name in imports(read(path)):
            low = name.lower()
            if low in out.found or low in out.system or low in out.python:
                continue
            if low.startswith("python3"):
                out.python.add(low)
                continue
            if is_system(low):
                out.system.add(low)
                continue
            hit = next((d / name for d in search if (d / name).is_file()), None)
            if hit is None:
                hit = next((d / low for d in search if (d / low).is_file()), None)
            if hit is not None:
                out.found[low] = hit
                todo.append((hit, path.name))
                continue
            if any((d / name).is_file() for d in system_dirs):
                out.system.add(low)
                continue
            out.missing.setdefault(low, path.name)
    return out


def main(argv: list[str]) -> int:
    for arg in argv:
        print(f"{arg}:")
        for name in imports(Path(arg).read_bytes()):
            print(f"  {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
