#!/usr/bin/env python3
"""Assemble the engine pack from an AliceVision install, vcpkg's tree and the CUDA toolkit.

    python3 assemble.py --pack-spec pack.toml --alicevision <install prefix> \
        --alicevision-src <source checkout> --vcpkg-installed <dir> --triplet <triplet> \
        [--cuda <CUDA_PATH>] --out <pack folder> [--meta KEY=VALUE ...]

P1-15 (ADR-0034). Copies the programs named in pack.toml to <out>/bin, follows
their import tables (pe_imports.py) and copies exactly the DLLs they load, from
the AliceVision install, vcpkg's bin folder or the CUDA toolkit, in that order.
Windows DLLs and the Visual C++ runtime stay out (the installer provides the
official VC++ Redistributable). A DLL found nowhere fails the build. Then it
copies the data files, every notice (vcpkg's copyright file of each port that
ships, AliceVision's, NVIDIA's EULA when a CUDA DLL ships) and writes
manifest.json: versions, programs, every DLL and where it came from.

It also writes engine.json, the manifest the server and the photogrammetry
worker read (worker-protocol.md): name, version, build "refab", build_id,
programs_dir, the pipelines per tier, the CUDA minimums and licences_dir.
`assemble.py engine-json --pack-spec ... --out <dir> --meta ...` writes only it.
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import sys
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import licences  # noqa: E402
import pe_imports  # noqa: E402


def load_spec(path: Path) -> dict:
    spec = tomllib.loads(path.read_text(encoding="utf-8"))
    for key in ("programs", "data", "alicevision_notices"):
        if not isinstance(spec.get(key), list):
            raise ValueError(f"{path.name}: '{key}' must be a list")
    return spec


MAJOR_MINOR = re.compile(r"^\d+\.\d+$")


def engine_manifest(spec: dict, meta: dict) -> dict:
    """engine.json, the manifest the server and the photogrammetry worker read
    (worker-protocol.md, "The engine pack and compute tier inputs").

    From pack.toml's [engine] table and the build's --meta values:
    `alicevision` (the tag, e.g. v3.3.7) gives `version`; `built_by` (the CI
    run) gives `build_id`; `cuda` (the toolkit, e.g. 12.9.1), when the pack
    was built with CUDA, adds the `full` pipeline on the `cuda` tier and
    `min_driver_cuda` (the toolkit's major.minor: the driver must support the
    CUDA version the programs were built with). `draft` runs on `cpu` always.
    """
    eng = spec.get("engine")
    if not isinstance(eng, dict):
        raise ValueError("pack.toml: an [engine] table is required (engine.json)")
    tag = meta.get("alicevision", "")
    version = tag[1:] if tag.startswith("v") else tag
    if not re.match(r"^\d+\.\d+\.\d+$", version):
        raise ValueError(f"--meta alicevision={tag!r} is not a vX.Y.Z tag (engine.json version)")
    manifest = {
        "name": eng["name"],
        "version": version,
        "build": "refab",
        "build_id": meta.get("built_by", "local"),
        "programs_dir": "bin",
        "pipelines": {"draft": {"tiers": ["cpu"]}},
        "licences_dir": eng["licences_dir"],
    }
    if "cuda" in meta:
        driver = ".".join(meta["cuda"].split(".")[:2])
        compute = str(eng.get("min_compute_capability", ""))
        if not MAJOR_MINOR.match(driver) or not MAJOR_MINOR.match(compute):
            raise ValueError("engine.json: the CUDA version and min_compute_capability must be X.Y")
        manifest["pipelines"] = {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}}
        manifest["cuda"] = {"min_compute_capability": compute, "min_driver_cuda": driver}
    return manifest


def write_engine_json(out: Path, engine: dict) -> None:
    (out / "engine.json").write_text(json.dumps(engine, indent=2) + "\n", encoding="utf-8")


def is_cuda_dll(path: Path, cuda: Path | None) -> bool:
    return cuda is not None and cuda.resolve() in path.resolve().parents


def assemble(args) -> int:
    spec = load_spec(Path(args.pack_spec))
    av = Path(args.alicevision)
    out = Path(args.out)
    cuda = Path(args.cuda) if args.cuda else None
    triplet_dir = Path(args.vcpkg_installed) / args.triplet
    if out.exists():
        shutil.rmtree(out)
    (out / "bin").mkdir(parents=True)
    problems = []

    exes = []
    for name in spec["programs"]:
        exe = av / "bin" / f"{name}.exe"
        if not exe.is_file():
            problems.append(f"program {name}: {exe} was not built")
            continue
        exes.append(exe)

    search = [av / "bin", triplet_dir / "bin"]
    if cuda is not None:
        search += [cuda / "bin", cuda / "bin" / "x64"]
    system_dirs = [Path(d) for d in args.system_dir]
    deps = pe_imports.closure(exes, search, system_dirs)
    for name, parent in sorted(deps.missing.items()):
        problems.append(f"{name} (imported by {parent}) is not in {', '.join(str(s) for s in search)}")
    if deps.python:
        problems.append(f"a program imports Python ({', '.join(sorted(deps.python))}): the pack holds no Python")
    if problems:
        for p in problems:
            print(f"assemble: {p}", file=sys.stderr)
        return 1

    for exe in exes:
        shutil.copy2(exe, out / "bin" / exe.name)
    for path in deps.found.values():
        shutil.copy2(path, out / "bin" / path.name)

    for rel in spec["data"]:
        src = av / rel
        dst = out / rel
        if src.is_dir():
            shutil.copytree(src, dst)
        elif src.is_file():
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
        else:
            problems.append(f"data {rel}: {src} is missing")

    # Notices.
    ports = licences.read_vcpkg(Path(args.vcpkg_installed), args.triplet)
    owners = licences.binary_owners(ports)
    notices = out / "licenses"
    notices.mkdir()
    dll_rows = []
    for low, path in sorted(deps.found.items()):
        owner = owners.get(low)
        if owner:
            port = ports[owner]
            if port.copyright is None:
                problems.append(f"{path.name}: port {port.name} has no copyright file")
            else:
                (notices / f"{port.name}.txt").write_text(port.copyright, encoding="utf-8")
            dll_rows.append({"file": path.name, "from": f"vcpkg:{port.name}", "version": port.version})
        elif is_cuda_dll(path, cuda):
            dll_rows.append({"file": path.name, "from": "cuda-toolkit"})
        else:
            dll_rows.append({"file": path.name, "from": "alicevision"})
    av_notices = notices / "aliceVision"
    av_notices.mkdir()
    for rel in spec["alicevision_notices"]:
        src = Path(args.alicevision_src) / rel
        if not src.is_file():
            problems.append(f"notice {rel}: {src} is missing")
            continue
        shutil.copy2(src, av_notices / Path(rel).name)
    if any(r["from"] == "cuda-toolkit" for r in dll_rows):
        eula = cuda / "EULA.txt"
        if not eula.is_file():
            problems.append(f"a CUDA DLL ships but {eula} is missing")
        else:
            (notices / "cuda").mkdir()
            shutil.copy2(eula, notices / "cuda" / "EULA.txt")

    meta = dict(kv.split("=", 1) for kv in args.meta)
    try:
        engine = engine_manifest(spec, meta)
    except ValueError as e:
        problems.append(str(e))
        engine = None
    if engine is not None and engine["licences_dir"] != notices.name:
        problems.append(f"engine.json names licences_dir {engine['licences_dir']!r}, the notices are in {notices.name!r}")
    if any(r["from"] == "cuda-toolkit" for r in dll_rows) != ("cuda" in meta):
        problems.append("a CUDA DLL ships exactly when --meta cuda=<version> is given (engine.json's cuda tier)")
    if engine is not None:
        write_engine_json(out, engine)
    manifest = {
        "name": "refab-engine-pack",
        **meta,
        "programs": [e.name for e in exes],
        "dlls": dll_rows,
        "system_dlls": sorted(deps.system),
        "data": spec["data"],
    }
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    for p in problems:
        print(f"assemble: {p}", file=sys.stderr)
    if problems:
        return 1
    print(f"assemble: {len(exes)} programs, {len(dll_rows)} DLLs -> {out}")
    return 0


def engine_json_only(argv) -> int:
    """`assemble.py engine-json --pack-spec pack.toml --out <dir> --meta ...`:
    only engine.json, as the full assembly writes it (for the server's test
    that reads what the pack writes)."""
    ap = argparse.ArgumentParser(prog="assemble.py engine-json")
    ap.add_argument("--pack-spec", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--meta", action="append", default=[])
    args = ap.parse_args(argv)
    try:
        engine = engine_manifest(load_spec(Path(args.pack_spec)), dict(kv.split("=", 1) for kv in args.meta))
    except ValueError as e:
        print(f"assemble: {e}", file=sys.stderr)
        return 1
    Path(args.out).mkdir(parents=True, exist_ok=True)
    write_engine_json(Path(args.out), engine)
    return 0


def main(argv=None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    if argv[:1] == ["engine-json"]:
        return engine_json_only(argv[1:])
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--pack-spec", required=True)
    ap.add_argument("--alicevision", required=True, help="AliceVision install prefix")
    ap.add_argument("--alicevision-src", required=True, help="AliceVision source checkout (notices)")
    ap.add_argument("--vcpkg-installed", required=True)
    ap.add_argument("--triplet", default="x64-windows-refab")
    ap.add_argument("--cuda", help="CUDA toolkit root (CUDA_PATH)")
    ap.add_argument("--system-dir", action="append", default=[], help="where Windows' own DLLs are (System32)")
    ap.add_argument("--out", required=True)
    ap.add_argument("--meta", action="append", default=[], help="KEY=VALUE recorded in manifest.json")
    return assemble(ap.parse_args(argv))


if __name__ == "__main__":
    sys.exit(main())
