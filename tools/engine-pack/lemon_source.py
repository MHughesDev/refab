#!/usr/bin/env python3
"""Make liblemon's source archive from a Mercurial clone, reproducibly.

    hg clone -r ed2c21cbd6ef http://lemon.cs.elte.hu/hg/lemon <clone>
    python3 lemon_source.py --repo <clone> --rev ed2c21cbd6ef --out <dir>/lemon-ed2c21cbd6ef.zip

AliceVision's liblemon port downloads lemon.cs.elte.hu/hg/lemon/archive/<rev>.zip,
which Mercurial's web server builds anew on each request, so its bytes (and the
SHA512 the port pins) change while the source does not. Instead CI clones the
changeset and this script:
  1. checks that `hg id -i` in the clone is exactly the pinned changeset, with
     no "+" (no local change). A changeset ID is a hash over the whole tree
     and its history, so this is the integrity check of the source;
  2. writes the files `hg files` lists, sorted, stored (no compression, so no
     zlib version can change the bytes), with fixed times and modes, under one
     top folder `lemon-<rev>/` as the web archive had them;
  3. prints the archive's SHA512, which build-deps.ps1 passes to
     prepare_overlays.py: the patched port checks the file against it.
Standard library only; `hg` (Mercurial, a CI tool, never shipped) on PATH.
"""

from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import sys
import zipfile
from pathlib import Path

FIXED_TIME = (1980, 1, 1, 0, 0, 0)  # the earliest time a zip can hold
REV = re.compile(r"^[0-9a-f]{12}$")


class SourceError(RuntimeError):
    pass


def hg(repo: Path, *args: str) -> str:
    # From inside the clone: `hg files` prints paths relative to the current
    # folder, so run anywhere else they gain a prefix (`../clone/...`).
    res = subprocess.run(
        ["hg", "--repository", str(repo), *args], capture_output=True, text=True, encoding="utf-8", cwd=str(repo)
    )
    if res.returncode != 0:
        raise SourceError(f"hg {' '.join(args)} failed: {res.stderr.strip()}")
    return res.stdout


def tracked_files(repo: Path, rev: str, run=hg) -> list[str]:
    """The clone's files at `rev`, after checking it is exactly that changeset."""
    if not REV.match(rev):
        raise SourceError(f"{rev!r} is not a 12-digit changeset ID")
    found = run(repo, "id", "-i").strip()
    if found != rev:
        raise SourceError(f"the clone is at {found!r}, expected exactly {rev!r} (a '+' means local changes)")
    names = [n for n in run(repo, "files", "-r", rev, "--print0").split("\0") if n]
    if not names:
        raise SourceError("the changeset lists no files")
    names = sorted(n.replace("\\", "/") for n in names)
    if "CMakeLists.txt" not in names:
        raise SourceError("the changeset has no top-level CMakeLists.txt; are the paths relative to the clone?")
    return names


def write_archive(repo: Path, rev: str, names: list[str], out: Path) -> str:
    """The deterministic zip; returns its SHA512 (hex)."""
    out.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as z:
        for name in names:
            if name.startswith("/") or ".." in name.split("/"):
                raise SourceError(f"unsafe path in the changeset: {name!r}")
            info = zipfile.ZipInfo(f"lemon-{rev}/{name}", FIXED_TIME)
            info.external_attr = 0o100644 << 16
            info.create_system = 3  # Unix, so the mode means the same everywhere
            z.writestr(info, (repo / name).read_bytes())
    return hashlib.sha512(out.read_bytes()).hexdigest()


def main(argv=None, run=hg) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--repo", required=True, help="the Mercurial clone, updated to --rev")
    ap.add_argument("--rev", required=True, help="the 12-digit changeset ID the port pins")
    ap.add_argument("--out", required=True, help="the zip to write")
    args = ap.parse_args(argv)
    try:
        names = tracked_files(Path(args.repo), args.rev, run)
        sha512 = write_archive(Path(args.repo), args.rev, names, Path(args.out))
    except (SourceError, OSError) as e:
        print(f"lemon_source: {e}", file=sys.stderr)
        return 1
    print(sha512)
    return 0


if __name__ == "__main__":
    sys.exit(main())
