#!/usr/bin/env python3
"""Open CASCADE's exact source, as Refab built it, reproducibly (ADR-0043).

    python occt_source.py make --repo <clone> --commit <40 hex> --version 8.0.1 --tag V8_0_1 \
        --out <dir> [--tar-sha256 <pin>]
    python occt_source.py verify --dir <dir> --version 8.0.1 --tar-sha256 <pin>

The OCP wheel job (.github/workflows/engine-pack.yml) builds Open CASCADE from
a clone of its tag. LGPL-2.1 section 6 (ADR-0032) asks for the exact source
beside the libraries, so `make`:
  1. checks the clone: HEAD is exactly the pinned commit and no tracked file
     is changed (the build reads the working tree). A git commit ID is a hash
     over the whole tree, so this is the integrity check of the source;
  2. writes occt-<version>-source.tar.gz: every file of that commit, in git's
     tree order, under OCCT-<tag>/, with fixed owners, modes and times, plus
     REFAB-SOURCE.txt (where it came from, no patches, how Refab builds it).
     The contents are `git archive`'s with core.autocrlf off: the bytes a
     checkout with core.autocrlf=false gives (the repository's own
     .gitattributes line endings, e.g. CRLF for its .bat files), which is how
     build-ocp.ps1 clones it, on any platform. A commit whose .gitattributes
     use export-ignore or export-subst is refused, and the file count must
     match the commit's. The uncompressed tar is the same bytes on every
     platform; its SHA-256 is pinned in the workflow (OCCT_SRC_TAR_SHA256),
     so a different source fails the job. The gzip's own SHA-256 (which a
     zlib version may change) is recorded beside it;
  3. writes occt-source.json: version, tag, commit, repository, the file's
     name and SHA-256, and the tar's SHA-256.
`verify` (the release, tools/release/ocp_wheel.py) checks a fetched folder:
the file against its recorded SHA-256, the uncompressed tar against the pin,
and the version.
Standard library only; `git` on PATH for `make`.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import re
import subprocess
import sys
import tarfile
from pathlib import Path

REPOSITORY = "https://github.com/Open-Cascade-SAS/OCCT"
FORMAT = 1
JSON_NAME = "occt-source.json"
NOTE_NAME = "REFAB-SOURCE.txt"
COMMIT = re.compile(r"^[0-9a-f]{40}$")
SHA256 = re.compile(r"^[0-9a-f]{64}$")

NOTE = """Open CASCADE Technology {version}: the exact source of Refab's build
{rule}

OCCT-{tag}/ holds Open CASCADE Technology {version}, unmodified: every file of
{repository} at tag {tag}, commit {commit}, as
`git -c core.autocrlf=false clone` checks it out. Refab applies no patches to it.

Refab builds it (tools/ocp-wheel/build-ocp.ps1 in Refab's source) with CMake as
shared libraries, without FreeImage, FFmpeg, TBB, VTK, OpenVR, Draco, Eigen,
Tcl/Tk or Draw, with FreeType and RapidJSON, and ships the libraries (TK*.dll)
under their own names in <install>\\workers\\python\\Lib\\site-packages\\OCP\\occt\\.
You may replace them with your own build of this version from this source.

Open CASCADE Technology is licensed under the GNU Lesser General Public License
version 2.1 with the Open CASCADE Exception version 1.0: OCCT-{tag}/LICENSE_LGPL_21.txt
and OCCT-{tag}/OCCT_LGPL_EXCEPTION.txt.
"""


class SourceError(RuntimeError):
    pass


def file_name(version: str) -> str:
    return f"occt-{version}-source.tar.gz"


def git(repo: Path, *args: str) -> bytes:
    res = subprocess.run(["git", "-C", str(repo), *args], capture_output=True)
    if res.returncode != 0:
        raise SourceError(f"git {' '.join(args)} failed: {res.stderr.decode(errors='replace').strip()}")
    return res.stdout


def check_clone(repo: Path, commit: str, run=git) -> None:
    """HEAD is exactly `commit`, and no tracked file is changed."""
    if not COMMIT.match(commit):
        raise SourceError(f"{commit!r} is not a full 40-digit commit ID")
    head = run(repo, "rev-parse", "HEAD").decode().strip()
    if head != commit:
        raise SourceError(f"the clone is at {head}, expected exactly {commit}")
    changed = run(repo, "status", "--porcelain", "--untracked-files=no").decode().strip()
    if changed:
        raise SourceError("the clone has changed tracked files, so it is not the pinned source:\n" + changed[:2000])


def tree(repo: Path, commit: str, run=git) -> list[tuple[str, str, str]]:
    """(mode, blob id, path) of every file of `commit`, sorted by path."""
    out = []
    for entry in run(repo, "ls-tree", "-r", "-z", "--full-tree", commit).split(b"\0"):
        if not entry:
            continue
        meta, _, path = entry.partition(b"\t")
        mode, kind, oid = meta.decode().split()
        name = path.decode("utf-8")
        if kind != "blob":
            raise SourceError(f"{name} is a {kind}, not a file (a submodule is not part of the archive)")
        if name.startswith("/") or ".." in name.split("/"):
            raise SourceError(f"unsafe path in the commit: {name!r}")
        out.append((mode, oid, name))
    if not out:
        raise SourceError(f"commit {commit} lists no files")
    return sorted(out, key=lambda e: e[2].encode("utf-8"))


GIT_ARCHIVE = ("-c", "core.autocrlf=false", "-c", "core.eol=lf")


def archive_members(repo: Path, commit: str):
    """(path, git mode, bytes) of every file, from `git archive --format=tar`
    with core.autocrlf off, in its order (git's tree order)."""
    proc = subprocess.Popen(["git", *GIT_ARCHIVE, "-C", str(repo), "archive", "--format=tar", commit],
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert proc.stdout
    try:
        with tarfile.open(fileobj=proc.stdout, mode="r|") as tar:
            for m in tar:
                if m.isdir() or m.type in (tarfile.XGLTYPE, tarfile.XHDTYPE):
                    continue
                if m.issym():
                    yield m.name, "120000", m.linkname.encode("utf-8")
                elif m.isfile():
                    f = tar.extractfile(m)
                    data = f.read() if f else b""
                    yield m.name, "100755" if m.mode & 0o111 else "100644", data
                else:
                    raise SourceError(f"{m.name}: unexpected entry type {m.type!r} in git archive")
    finally:
        proc.stdout.close()
        err = proc.stderr.read().decode(errors="replace") if proc.stderr else ""
        if proc.stderr:
            proc.stderr.close()
        if proc.wait() != 0:
            raise SourceError(f"git archive failed: {err.strip()}")


class _Sink(io.RawIOBase):
    """Hashes the tar bytes and passes them on to the gzip stream."""

    def __init__(self, out):
        self.out = out
        self.sha = hashlib.sha256()

    def writable(self) -> bool:
        return True

    def write(self, b) -> int:
        self.sha.update(b)
        self.out.write(b)
        return len(b)


def _info(name: str, size: int, mtime: int, mode: int) -> tarfile.TarInfo:
    info = tarfile.TarInfo(name)
    info.size, info.mtime, info.mode = size, mtime, mode
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    return info


def write_archive(out: Path, members, tag: str, mtime: int, note: str) -> tuple[str, int]:
    """Write the .tar.gz from (path, git mode, bytes); returns the SHA-256 of
    the uncompressed tar and the number of files."""
    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, compresslevel=9, mtime=0) as gz:
        sink = _Sink(gz)
        with tarfile.open(fileobj=sink, mode="w|", format=tarfile.PAX_FORMAT) as tar:
            data = note.encode("utf-8")
            tar.addfile(_info(NOTE_NAME, len(data), mtime, 0o644), io.BytesIO(data))
            count = 0
            for path, mode, content in members:
                if path.startswith("/") or ".." in path.split("/"):
                    raise SourceError(f"unsafe path in the archive: {path!r}")
                count += 1
                name = f"OCCT-{tag}/{path}"
                if mode == "120000":
                    info = _info(name, 0, mtime, 0o777)
                    info.type, info.linkname = tarfile.SYMTYPE, content.decode("utf-8")
                    tar.addfile(info)
                elif mode in ("100644", "100755"):
                    tar.addfile(_info(name, len(content), mtime, 0o755 if mode == "100755" else 0o644), io.BytesIO(content))
                else:
                    raise SourceError(f"{path}: unexpected git mode {mode}")
    return sink.sha.hexdigest(), count


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def tar_sha256(path: Path) -> str:
    """The SHA-256 of the uncompressed tar inside a .tar.gz."""
    h = hashlib.sha256()
    with gzip.open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def check_attributes(repo: Path, commit: str, entries, run=git) -> None:
    """`git archive` honours export-ignore and export-subst: refuse a commit
    that uses them, so the archive is the commit's files as they are."""
    for _, oid, path in entries:
        if path == ".gitattributes" or path.endswith("/.gitattributes"):
            text = run(repo, "cat-file", "blob", oid).decode("utf-8", errors="replace")
            if "export-ignore" in text or "export-subst" in text:
                raise SourceError(f"{path} uses export-ignore or export-subst; the archive would not hold the commit as it is")


def make(repo: Path, commit: str, version: str, tag: str, out: Path, pin: str | None = None,
         run=git, members=archive_members) -> dict:
    if pin is not None and not SHA256.match(pin):
        raise SourceError(f"--tar-sha256 {pin!r} is not a SHA-256")
    check_clone(repo, commit, run)
    entries = tree(repo, commit, run)
    mtime = int(run(repo, "show", "-s", "--format=%ct", commit).decode().strip())
    note = NOTE.format(version=version, tag=tag, commit=commit, repository=REPOSITORY,
                       rule="=" * len(f"Open CASCADE Technology {version}: the exact source of Refab's build"))
    check_attributes(repo, commit, entries, run)
    archive = out / file_name(version)
    tar_digest, count = write_archive(archive, members(repo, commit), tag, mtime, note)
    if count != len(entries):
        archive.unlink()
        raise SourceError(f"git archive gave {count} files, the commit has {len(entries)}")
    if pin is not None and tar_digest != pin:
        archive.unlink()
        raise SourceError(f"the source's tar is {tar_digest}, the workflow pins {pin}: not the pinned source")
    record = {
        "format": FORMAT,
        "version": version,
        "tag": tag,
        "commit": commit,
        "repository": REPOSITORY,
        "file": archive.name,
        "sha256": sha256_file(archive),
        "tar_sha256": tar_digest,
        "files": len(entries),
    }
    (out / JSON_NAME).write_text(json.dumps(record, indent=1) + "\n", encoding="utf-8", newline="\n")
    return record


def verify(folder: Path, version: str, pin: str) -> dict:
    """Check a folder `make` wrote (as the release fetches it)."""
    try:
        record = json.loads((folder / JSON_NAME).read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise SourceError(f"{folder}: cannot read {JSON_NAME} ({e})") from None
    if record.get("format") != FORMAT:
        raise SourceError(f"{JSON_NAME}: format {record.get('format')!r}, expected {FORMAT}")
    if record.get("version") != version:
        raise SourceError(f"the source is OCCT {record.get('version')}, the wheel is built from {version}")
    archive = folder / file_name(version)
    if record.get("file") != archive.name or not archive.is_file():
        raise SourceError(f"{folder} has no {archive.name}")
    if sha256_file(archive) != record.get("sha256"):
        raise SourceError(f"{archive.name} does not match the SHA-256 in {JSON_NAME}")
    found = tar_sha256(archive)
    if found != pin or record.get("tar_sha256") != pin:
        raise SourceError(f"{archive.name}'s tar is {found}, the workflow pins {pin}")
    return record


def main(argv=None, run=git) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    m = sub.add_parser("make")
    m.add_argument("--repo", required=True, help="the clone of OCCT, checked out at --commit")
    m.add_argument("--commit", required=True)
    m.add_argument("--version", required=True)
    m.add_argument("--tag", required=True)
    m.add_argument("--out", required=True)
    m.add_argument("--tar-sha256", help="the pinned SHA-256 of the uncompressed tar")
    v = sub.add_parser("verify")
    v.add_argument("--dir", required=True)
    v.add_argument("--version", required=True)
    v.add_argument("--tar-sha256", required=True)
    args = ap.parse_args(argv)
    try:
        if args.cmd == "make":
            record = make(Path(args.repo), args.commit, args.version, args.tag, Path(args.out), args.tar_sha256, run)
        else:
            record = verify(Path(args.dir), args.version, args.tar_sha256)
    except (SourceError, OSError) as e:
        print(f"occt_source: {e}", file=sys.stderr)
        return 1
    print(json.dumps(record))
    return 0


if __name__ == "__main__":
    sys.exit(main())
