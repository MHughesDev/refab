"""The photogrammetry engine pack as a release file (ADR-0043, docs/specs/releases.md step 3a).

engine-pack.yml (job "Engine pack") builds the pack folder and keeps it as the
artifact `refab-engine-pack-alicevision-<tag>-cuda-<version>` for 30 days.
The release takes the newest unexpired one from a run on `main` of this
repository (ci_artifacts.py), checks it, and zips it as
`Refab_X.Y.Z_engine-pack.zip` with the pack folder's files at the top, so it
unpacks as `<install>\\engines\\alicevision\\`. `engine-pack.json` records the
file, its size and SHA-256 and the AliceVision version; the Windows build gets
the same values (the tray's built-in trust anchor) and `latest.json` an
`engine_pack` entry. Standard library only.
"""

from __future__ import annotations

import hashlib
import json
import sys
import tomllib
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import ci_artifacts  # noqa: E402

ROOT = ci_artifacts.ROOT
PACK_SPEC = ROOT / "tools" / "engine-pack" / "pack.toml"
ARTIFACT_TEMPLATE = "refab-engine-pack-alicevision-${{ env.ALICEVISION_TAG }}-cuda-${{ env.CUDA_VERSION }}"
JSON_NAME = "engine-pack.json"
FORMAT = 1
# GitHub keeps release files under 2 GiB (ADR-0036).
MAX_SIZE = 2 * 1024**3
# A fixed time for every zip entry, so the same pack gives the same file.
ZIP_TIME = (1980, 1, 1, 0, 0, 0)


class PackError(Exception):
    pass


def file_name(version: str) -> str:
    return f"Refab_{version}_engine-pack.zip"


def artifact_name(workflow: Path = ci_artifacts.ENGINE_PACK) -> str:
    return ci_artifacts.artifact_name(ARTIFACT_TEMPLATE, workflow)


def programs(spec: Path = PACK_SPEC) -> set[str]:
    """The programs pack.toml lists (the firewall rules cover these)."""
    with spec.open("rb") as f:
        return set(tomllib.load(f)["programs"])


def check(pack: Path, allowed: set[str]) -> dict:
    """Check a pack folder; returns its engine.json."""
    try:
        engine = json.loads((pack / "engine.json").read_text(encoding="utf-8"))
        listing = json.loads((pack / "licences.json").read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise PackError(f"{pack}: cannot read engine.json and licences.json ({e})") from None
    problems = []
    if engine.get("build") != "refab":
        problems.append(f"engine.json says build {engine.get('build')!r}: not Refab's build (ADR-0034)")
    if not isinstance(engine.get("version"), str) or not engine["version"]:
        problems.append("engine.json has no version")
    if listing.get("problems"):
        problems.append(f"licences.json lists {len(listing['problems'])} problem(s): the pack may not ship")
    bin_dir = pack / str(engine.get("programs_dir", "bin"))
    exes = sorted(p for p in bin_dir.glob("*") if p.is_file() and p.suffix.lower() == ".exe")
    if not exes:
        problems.append(f"{bin_dir.name}\\ holds no programs")
    for exe in exes:
        if exe.stem not in allowed:
            problems.append(f"{bin_dir.name}\\{exe.name} is not a program tools/engine-pack/pack.toml lists "
                            "(the firewall rules would not cover it)")
    if problems:
        raise PackError("the engine pack may not ship:\n  " + "\n  ".join(problems))
    return engine


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def write_zip(pack: Path, out: Path) -> int:
    """Zip the pack folder's files at the top of `out`, in a fixed order and
    time; returns the number of files."""
    files = sorted((p for p in pack.rglob("*") if p.is_file()), key=lambda p: p.relative_to(pack).as_posix())
    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9, allowZip64=True) as z:
        for p in files:
            info = zipfile.ZipInfo(p.relative_to(pack).as_posix(), date_time=ZIP_TIME)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            with p.open("rb") as src, z.open(info, "w", force_zip64=True) as dst:
                for chunk in iter(lambda: src.read(1 << 20), b""):
                    dst.write(chunk)
    return len(files)


def make(pack: Path, version: str, out: Path, allowed: set[str] | None = None, max_size: int = MAX_SIZE) -> dict:
    """Check `pack` and write the release file and engine-pack.json into `out`."""
    engine = check(pack, programs() if allowed is None else allowed)
    out.mkdir(parents=True, exist_ok=True)
    archive = out / file_name(version)
    count = write_zip(pack, archive)
    size = archive.stat().st_size
    if size >= max_size:
        archive.unlink()
        raise PackError(f"{archive.name} is {size} bytes: GitHub keeps release files under 2 GiB (ADR-0043)")
    record = {"format": FORMAT, "file": archive.name, "size": size, "sha256": sha256_file(archive),
              "version": engine["version"], "files": count}
    (out / JSON_NAME).write_text(json.dumps(record, indent=1) + "\n", encoding="utf-8", newline="\n")
    return record


def read_record(path: Path) -> dict:
    try:
        record = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise PackError(f"cannot read {path} ({e})") from None
    if record.get("format") != FORMAT:
        raise PackError(f"{path.name}: format {record.get('format')!r}, expected {FORMAT}")
    return record


def fetch(dest: Path, repo: str, run=ci_artifacts.gh) -> tuple[Path, int] | None:
    """Download the newest pack from engine-pack.yml on main into `dest`: (the folder, the run's ID), or None."""
    name = artifact_name()
    found = ci_artifacts.find(repo, name, run)
    if found is None:
        return None
    run_id = ci_artifacts.download(found, dest, repo, run)
    if not (dest / "engine.json").is_file():
        raise PackError(f"{name} from run {run_id} has no engine.json at its top")
    print(f"engine-pack: {name} from engine-pack run {run_id} ({ci_artifacts.BRANCH})", file=sys.stderr)
    return dest, run_id
