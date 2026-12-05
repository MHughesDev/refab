#!/usr/bin/env python3
"""Make the vcpkg overlay-ports folder for the engine pack build.

    python3 prepare_overlays.py --vcpkg <vcpkg checkout> --alicevision-src <AliceVision checkout> --out <dir>

P1-15. The overlay folder holds, in this order of precedence:
  1. Refab's own ports (tools/engine-pack/overlay-ports): `lapack` from OpenBLAS.
  2. Upstream vcpkg ports, copied from the pinned vcpkg checkout and changed by
     the exact text replacements in PATCHES below, so the change is visible here
     and a vcpkg bump that moves the text fails loudly instead of silently:
       - openblas: build OpenBLAS's C translation of LAPACK (no Fortran, no GCC
         runtime) and ship the LAPACK licence with it;
       - geogram: leave out the bundled TetGen, Triangle and HLBFGS (each "for
         non-commercial use" only, docs/licensing.md item 4) and Lua; and give
         its bundled PoissonRecon <unordered_map> where it asks for <hash_map>,
         which current MSVC no longer has.
       - kubazip: fetch an exact commit instead of the tag. Upstream moved the
         v0.3.6 tag to 02f1934 ("Fix Arbitrary File Write Vulnerability",
         kuba--/zip#388), so the tag's archive no longer matched the pinned
         hash. A commit cannot move; the hash below is of that commit's archive.
  3. AliceVision's own overlay ports (vcpkg/overlay_ports in its v3.3.7 tag):
     cctag and popsift unchanged; liblemon takes a local archive
     instead of its download (LIBLEMON_DOWNLOAD below): Mercurial's web server
     builds that zip on each request, so its pinned SHA512 stopped matching.
     CI clones the changeset, checks its ID and archives it reproducibly
     (lemon_source.py); the port checks the file's SHA512, given here.
opencv4 is not taken from AliceVision's overlay (4.11.0#4, whose `contrib`
feature pulls in HDF5 and Tesseract): it comes from the vcpkg registry at
4.11.0#9 (vcpkg.json's override), where those are features of their own that
stay off (ADR-0054).
Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import re
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
OWN_PORTS = HERE / "overlay-ports"
ALICEVISION_PORTS = ("cctag", "popsift", "liblemon")

# geogram 1.9.3's bundled PoissonRecon includes <hash_map> on Windows, which
# current MSVC no longer has (error C1083). Before configuring, its Hash.h gets
# <unordered_map> and a `stdext::hash_map` alias over it; the port stops if the
# include is not where it was, so a geogram bump that fixes it is noticed.
GEOGRAM_HASH_MAP_FIX = """# Refab: current MSVC has no <hash_map> (PoissonRecon's Hash.h)
set(_refab_hash "${SOURCE_PATH}/src/lib/geogram/third_party/PoissonRecon/Hash.h")
file(READ "${_refab_hash}" _refab_hash_text)
string(FIND "${_refab_hash_text}" "#include <hash_map>" _refab_at)
if(_refab_at EQUAL -1)
    message(FATAL_ERROR "Refab: PoissonRecon/Hash.h no longer includes <hash_map>; drop the fix in prepare_overlays.py")
endif()
string(REPLACE "#include <hash_map>" "#include <unordered_map>\nnamespace stdext { template <class K, class V, class H = std::hash<K>, class E = std::equal_to<K>, class A = std::allocator<std::pair<const K, V>>> using hash_map = std::unordered_map<K, V, H, E, A>; }" _refab_hash_text "${_refab_hash_text}")
file(WRITE "${_refab_hash}" "${_refab_hash_text}")

"""

# port -> file -> [(exact old text, new text)]; each old text must occur exactly once.
PATCHES: dict[str, dict[str, list[tuple[str, str]]]] = {
    "openblas": {
        "portfile.cmake": [
            (
                "-DBUILD_WITHOUT_LAPACK=ON",
                "-DBUILD_WITHOUT_LAPACK=OFF\n        -DC_LAPACK=ON  # Refab: LAPACK from C sources, no gfortran",
            ),
            (
                'vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/LICENSE")',
                'vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/LICENSE" "${SOURCE_PATH}/lapack-netlib/LICENSE")',
            ),
        ],
    },
    "kubazip": {
        "portfile.cmake": [
            ('REF "v${VERSION}"', 'REF 02f1934838db8de56aaf78f13080981fbd564d2b  # Refab: the v0.3.6 tag moved; pin the commit'),
            (
                "SHA512 4686b2b7e626fc68e8715559b08981823e43141f61a3814d5075dc5257c51056d2259e5358ad8477e2a73c7d4b43c6bdc2cb11111d10c86ba4d832b6bccb330d",
                "SHA512 05d5d1c7756171bf0b2204cbf090892f7aa0fcc561e87f220fc7cf59f61bd1df8584d06e24d2c933a5acd3af6b6e31b406161cb68e23455ab789791ab757fe03",
            ),
        ],
    },
    "geogram": {
        "portfile.cmake": [
            (
                "-DGEOGRAM_WITH_VORPALINE=OFF",
                "-DGEOGRAM_WITH_VORPALINE=OFF\n"
                "        # Refab: no non-commercial third-party code in geogram.dll\n"
                "        -DGEOGRAM_WITH_TETGEN=OFF\n"
                "        -DGEOGRAM_WITH_TRIANGLE=OFF\n"
                "        -DGEOGRAM_WITH_HLBFGS=OFF\n"
                "        -DGEOGRAM_WITH_LUA=OFF",
            ),
            (
                "vcpkg_cmake_configure(",
                GEOGRAM_HASH_MAP_FIX + "vcpkg_cmake_configure(",
            ),
        ],
    },
}


# AliceVision v3.3.7's liblemon port: the download it makes, exactly. The
# replacement takes the archive lemon_source.py wrote from the checked
# changeset, and fails the build unless the file has the SHA512 it was given.
LIBLEMON_DOWNLOAD = """vcpkg_download_distfile(ARCHIVE
    URLS "http://lemon.cs.elte.hu/hg/lemon/archive/${VERSION}.zip"
    FILENAME "lemon-${VERSION}.zip"
    SHA512 029640e4f791a18068cb2e2b4e794d09822d9d56fb957eb3e2cceae3a30065c0041a31c465637cfcadf7b2473564070b34adc88513439cdf9046831854e2aa70
)"""

LIBLEMON_LOCAL = """# Refab: Mercurial rebuilds the web archive on each request, so its SHA512 moves.
# CI cloned changeset ${{VERSION}}, checked `hg id -i`, and archived it
# reproducibly (tools/engine-pack/lemon_source.py). Only that file, unchanged.
set(ARCHIVE "{archive}")
file(SHA512 "${{ARCHIVE}}" _refab_lemon_sha512)
if(NOT _refab_lemon_sha512 STREQUAL "{sha512}")
    message(FATAL_ERROR "Refab: ${{ARCHIVE}} has SHA512 ${{_refab_lemon_sha512}}, expected {sha512}")
endif()"""

SHA512_HEX = re.compile(r"^[0-9a-f]{128}$")


class PatchError(RuntimeError):
    pass


def liblemon_patches(archive: Path, sha512: str) -> dict[str, list[tuple[str, str]]]:
    """The liblemon port's edit: the local archive with its SHA512, checked here too."""
    sha512 = sha512.strip().lower()
    if not SHA512_HEX.match(sha512):
        raise PatchError("--liblemon-sha512 must be 128 hex digits")
    if not archive.is_absolute() or not archive.is_file():
        raise PatchError(f"--liblemon-archive {archive} must be an existing file, by absolute path")
    if hashlib.sha512(archive.read_bytes()).hexdigest() != sha512:
        raise PatchError(f"{archive} does not have the SHA512 given")
    local = LIBLEMON_LOCAL.format(archive=archive.as_posix(), sha512=sha512)
    return {"portfile.cmake": [(LIBLEMON_DOWNLOAD, local)]}


def apply_patches(port_dir: Path, patches: dict[str, list[tuple[str, str]]]) -> None:
    for name, edits in patches.items():
        path = port_dir / name
        text = path.read_text(encoding="utf-8")
        for old, new in edits:
            count = text.count(old)
            if count != 1:
                raise PatchError(f"{port_dir.name}/{name}: expected {old!r} once, found it {count} times")
            text = text.replace(old, new)
        path.write_text(text, encoding="utf-8")


def prepare(vcpkg: Path, alicevision_src: Path, out: Path, liblemon_archive: Path, liblemon_sha512: str) -> list[str]:
    lemon = liblemon_patches(liblemon_archive, liblemon_sha512)
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    made = []
    for port in sorted(p for p in OWN_PORTS.iterdir() if p.is_dir()):
        shutil.copytree(port, out / port.name)
        made.append(f"{port.name}: Refab")
    for name, patches in PATCHES.items():
        if (out / name).exists():
            raise PatchError(f"{name} is both a Refab port and a patched port")
        src = vcpkg / "ports" / name
        if not src.is_dir():
            raise PatchError(f"{src} is missing")
        shutil.copytree(src, out / name)
        apply_patches(out / name, patches)
        made.append(f"{name}: vcpkg, patched")
    for name in ALICEVISION_PORTS:
        if (out / name).exists():
            raise PatchError(f"{name} would shadow a Refab or patched port")
        src = alicevision_src / "vcpkg" / "overlay_ports" / name
        if not src.is_dir():
            raise PatchError(f"{src} is missing")
        shutil.copytree(src, out / name)
        if name == "liblemon":
            apply_patches(out / name, lemon)
            made.append(f"{name}: AliceVision, local archive")
        else:
            made.append(f"{name}: AliceVision")
    return made


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--vcpkg", required=True, help="the pinned vcpkg checkout")
    ap.add_argument("--alicevision-src", required=True, help="the AliceVision checkout at the pinned tag")
    ap.add_argument("--out", required=True)
    ap.add_argument("--liblemon-archive", required=True, help="lemon_source.py's zip (absolute path)")
    ap.add_argument("--liblemon-sha512", required=True, help="the SHA512 lemon_source.py printed")
    args = ap.parse_args(argv)
    try:
        made = prepare(Path(args.vcpkg), Path(args.alicevision_src), Path(args.out),
                       Path(args.liblemon_archive), args.liblemon_sha512)
        for line in made:
            print(f"overlay {line}")
    except PatchError as e:
        print(f"prepare_overlays: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
