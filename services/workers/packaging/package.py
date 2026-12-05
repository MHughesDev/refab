#!/usr/bin/env python3
"""Build the workers folder of the Windows install (P1-05, ADR-0032).

    python package.py [--out target/workers] [--cache target/workers-cache] [--ocp-wheel <ours.whl>]
    python package.py --wheels-only --out target/workers-wheels [--ocp-wheel <ours.whl>]

The folder ships as ``<install>\\workers`` (``tauri.conf.json`` bundles
``target/workers``) and holds:

    python\\                 the Windows embeddable CPython (runtime.toml), checked
      python.exe …           by its pinned SHA-256 or, until one is pinned, by
                             Sigstore against the release manager's identity
      python3NN._pth         our path file: the zipped standard library, this
                             folder and Lib\\site-packages, nothing else (no site,
                             never the working folder)
      Lib\\site-packages\\    refab_workers and its dependencies: the win_amd64
                             wheels pinned with their hashes in uv.lock,
                             installed with uv for Windows from any OS; with
                             Refab's own OCP wheel (P1-15), that wheel and the
                             CAD worker's build123d with what it needs (from
                             the workers' dev group, the rest of which never
                             ships); never the PyPI cadquery-ocp(-novtk) wheel,
                             which bundles FreeImage and LibRaw (ADR-0032,
                             ADR-0034, ADR-0039); never Pillow's _avif
                             module (AV1 codecs; Refab reads no AVIF)
    licenses\\               with SciPy: Qhull's COPYING.txt and where its
                             source is, and the bundled-licence texts SciPy's
                             wheel leaves out (ADR-0041)

The server starts ``python\\python.exe -I -B -X utf8 -m refab_workers``
(``docs/specs/worker-protocol.md``). ``--wheels-only`` builds only
``python\\Lib\\site-packages``, without downloading the runtime: what
``just licenses`` checks on Linux. The native-file licence check
(``check_licenses.py native``) runs on the result in the ``just`` recipes.

Our OCP wheel comes from ``.github/workflows/engine-pack.yml`` (job "OCP
wheel"): ``--ocp-wheel`` or ``REFAB_OCP_WHEEL``. Without it the CAD worker's
packages are left out too, so it cannot build a part; the build says so
(``--require-ocp-wheel``, or ``REFAB_REQUIRE_OCP_WHEEL=1``, makes it fail
instead: the release build).

Needs ``uv`` on PATH; standard library otherwise. Runs on Linux and Windows.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
RUNTIME_FILE = HERE / "runtime.toml"
PLATFORM = "x86_64-pc-windows-msvc"
PACKAGE = "refab-workers"
WORKERS_PYPROJECT = REPO / "services" / "workers" / "pyproject.toml"

# The CAD worker's packages ship from the workers' dev group (P1-08 keeps them
# there so a plain `uv export --no-dev` never pulls the PyPI OCP wheel).
SHIPPED_FROM_DEV = ("build123d",)
# Open CASCADE's Python bindings: only ever Refab's own wheel (P1-15).
PYPI_OCP = ("cadquery-ocp", "cadquery-ocp-novtk")
# Refab's OCP wheel, as tools/ocp-wheel/make_wheel.py names it.
OCP_WHEEL_NAME = re.compile(
    r"^cadquery_ocp_novtk-(?P<version>\d+(\.\d+)*\+refab\.\d+)-cp313-cp313-win_amd64\.whl$"
)
# What our wheel must hold, and what it never may (FreeImage, LibRaw).
OCP_REQUIRED = "OCP/occt/TKernel.dll"
OCP_FORBIDDEN = re.compile(r"freeimage|libraw", re.I)

# Pillow's AVIF module statically holds libavif and AV1 codecs its wheel's
# licence does not name. Refab never reads or writes AVIF, so it never ships;
# Pillow's AvifImagePlugin runs without it (docs/licensing.md, "The CAD
# worker's packages"). Pillow 13's wheel has no .libs DLL that only it uses.
PILLOW_AVIF = ("PIL/_avif.*.pyd", "PIL/_avif.pyd", "PIL/_avif.*.so", "PIL/_avif.so")

# Notices SciPy carries only in its source (ADR-0041), copied into licenses/.
# Reviewed for this version; another version fails until they are read again.
SCIPY_NOTICES_VERSION = "1.18.1"
SCIPY_NOTICES = HERE / "notices" / f"scipy-{SCIPY_NOTICES_VERSION}"
QHULL_COPYING = "scipy/spatial/qhull_src/COPYING_QHULL.txt"
QHULL_SOURCE = """\
Qhull, Copyright (c) 1993-2020 C.B. Barber and The Geometry Center (University
of Minnesota), is built into SciPy {version}'s scipy.spatial modules, unmodified,
as SciPy builds it. Its licence is COPYING.txt in this folder.

Qhull's original source code may be obtained from www.qhull.org
(http://www.qhull.org). The copy SciPy builds is in SciPy's source,
https://github.com/scipy/scipy/releases/tag/v{version} (subprojects/qhull_r).
"""


class PackagingError(Exception):
    pass


def load_runtime(path: Path = RUNTIME_FILE) -> dict:
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    python, sigstore = data["python"], data["sigstore"]
    version = python["version"]
    parts = version.split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        raise PackagingError(f"runtime.toml: version {version!r} is not an exact X.Y.Z")
    return {
        "version": version,
        "tag": parts[0] + parts[1],
        "minor": f"{parts[0]}.{parts[1]}",
        "url": python["url"].format(version=version),
        "sha256": python.get("sha256", "").strip().lower(),
        "identity": sigstore["identity"],
        "issuer": sigstore["issuer"],
        "tool": sigstore["tool"],
    }


def pth_text(tag: str) -> str:
    """The path file: the standard library zip, the runtime folder and
    site-packages. Relative to the file; no ``import site``, so no ``.pth``
    file runs, and never the working folder (the run folder)."""
    return f"python{tag}.zip\r\n.\r\nLib\\site-packages\r\n"


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url: str, dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    part = dest.with_suffix(dest.suffix + ".part")
    print(f"download {url}", file=sys.stderr)
    with urllib.request.urlopen(url, timeout=120) as response, open(part, "wb") as f:  # noqa: S310 - https, pinned
        shutil.copyfileobj(response, f)
    part.replace(dest)


def verify(zip_path: Path, runtime: dict, cache: Path, run=subprocess.run) -> str:
    """The SHA-256 of a checked download. Pinned: it must match. Not pinned:
    Sigstore verification must pass, and the hash is printed to pin."""
    actual = sha256_of(zip_path)
    if runtime["sha256"]:
        if actual != runtime["sha256"]:
            raise PackagingError(f"{zip_path.name}: SHA-256 {actual} is not the pinned {runtime['sha256']}")
        return actual
    bundle = cache / (zip_path.name + ".sigstore")
    if not bundle.is_file():
        download(runtime["url"] + ".sigstore", bundle)
    cmd = ["uvx", "--from", runtime["tool"], "sigstore", "verify", "identity",
           "--bundle", str(bundle), "--cert-identity", runtime["identity"],
           "--cert-oidc-issuer", runtime["issuer"], str(zip_path)]
    if run(cmd).returncode != 0:
        raise PackagingError(f"{zip_path.name}: Sigstore verification failed")
    print(f"{zip_path.name}: Sigstore OK; pin it in runtime.toml: sha256 = \"{actual}\"", file=sys.stderr)
    return actual


def add_runtime(out: Path, runtime: dict, cache: Path) -> None:
    zip_path = cache / runtime["url"].rsplit("/", 1)[-1]
    if not zip_path.is_file():
        download(runtime["url"], zip_path)
    verify(zip_path, runtime, cache)
    python = out / "python"
    with zipfile.ZipFile(zip_path) as z:
        for name in z.namelist():
            if name.startswith(("/", "\\")) or ".." in Path(name).parts:
                raise PackagingError(f"{zip_path.name}: unsafe member {name!r}")
        z.extractall(python)
    (python / "pythonw.exe").unlink(missing_ok=True)  # the workers have no window
    (python / f"python{runtime['tag']}._pth").write_text(pth_text(runtime["tag"]), encoding="utf-8", newline="")
    if not (python / "python.exe").is_file() or not (python / f"python{runtime['tag']}.zip").is_file():
        raise PackagingError(f"{zip_path.name}: not an embeddable CPython {runtime['minor']}")


def uv(*args: str) -> None:
    cmd = ["uv", *args]
    print("+ " + " ".join(cmd), file=sys.stderr)
    res = subprocess.run(cmd, cwd=REPO)
    if res.returncode != 0:
        raise PackagingError(f"failed ({res.returncode}): {' '.join(cmd)}")


def dev_group(pyproject: Path = WORKERS_PYPROJECT) -> list[str]:
    """The names in the workers' dev dependency group."""
    data = tomllib.loads(pyproject.read_text(encoding="utf-8"))
    names = []
    for spec in data.get("dependency-groups", {}).get("dev", []):
        m = re.match(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)", spec)
        if m:
            names.append(m.group(1).lower().replace("_", "-"))
    return names


def export_args(dev: list[str], cad: bool = True) -> list[str]:
    """`uv export` for the pack: the workers' dependencies and, with `cad`,
    build123d's, with every other dev package and the PyPI OCP wheels pruned
    (a pruned package's own dependencies go too, unless something shipped
    needs them). Without `cad` (no OCP wheel) build123d is pruned as well: it
    cannot run without OCP, and its packages are not all reviewed for
    shipping yet (docs/licensing.md, "The CAD worker's packages")."""
    keep = SHIPPED_FROM_DEV if cad else ()
    prune = sorted({n for n in dev if n not in keep} | set(PYPI_OCP))
    args = ["export", "--locked", "--package", PACKAGE, "--group", "dev", "--no-emit-workspace",
            "--format", "requirements.txt", "--quiet"]
    for name in prune:
        args += ["--prune", name]
    return args


def requirement_names(text: str) -> list[str]:
    """The package names a requirements.txt pins (`name==version ...`)."""
    names = []
    for line in text.splitlines():
        m = re.match(r"^([A-Za-z0-9][A-Za-z0-9._-]*)==", line)
        if m:
            names.append(m.group(1).lower().replace("_", "-"))
    return names


def check_requirements(text: str, cad: bool = True) -> None:
    """The pack's requirements: build123d in exactly when `cad`, the PyPI OCP
    wheels never."""
    names = requirement_names(text)
    for name in SHIPPED_FROM_DEV:
        if cad and name not in names:
            raise PackagingError(f"the pack's requirements lack {name} (the CAD worker)")
        if not cad and name in names:
            raise PackagingError(f"the pack's requirements name {name} without the OCP wheel")
    bad = sorted(set(names) & set(PYPI_OCP))
    if bad:
        raise PackagingError(f"the pack's requirements name the PyPI OCP wheel ({', '.join(bad)}); "
                             "only Refab's own OCP wheel ships (--ocp-wheel)")


def check_ocp_wheel(path: Path) -> str:
    """Refab's OCP wheel (P1-15), checked by name and content; its version."""
    m = OCP_WHEEL_NAME.match(path.name)
    if not m:
        raise PackagingError(f"{path.name} is not Refab's OCP wheel "
                             "(cadquery_ocp_novtk-<version>+refab.<n>-cp313-cp313-win_amd64.whl)")
    try:
        with zipfile.ZipFile(path) as z:
            names = z.namelist()
    except (OSError, zipfile.BadZipFile) as e:
        raise PackagingError(f"{path.name}: not a readable wheel ({e})") from None
    if OCP_REQUIRED not in names:
        raise PackagingError(f"{path.name} lacks {OCP_REQUIRED}: not our build (OCCT under its real names)")
    bad = [n for n in names if OCP_FORBIDDEN.search(n.rsplit("/", 1)[-1])]
    if bad:
        raise PackagingError(f"{path.name} holds {', '.join(sorted(bad))}: FreeImage and LibRaw never ship")
    return m.group("version")


def add_wheels(out: Path, minor: str, ocp_wheel: Path | None = None) -> None:
    """refab_workers and its locked dependencies, win_amd64 wheels only; with
    Refab's OCP wheel, that wheel and build123d's packages too."""
    site = out / "python" / "Lib" / "site-packages"
    site.mkdir(parents=True, exist_ok=True)
    target = ["--target", str(site), "--python-platform", PLATFORM, "--python-version", minor,
              "--only-binary", ":all:", "--no-deps", "--compile-bytecode"]
    if ocp_wheel is not None:
        check_ocp_wheel(ocp_wheel)
    with tempfile.TemporaryDirectory() as tmp:
        requirements = Path(tmp) / "requirements.txt"
        cad = ocp_wheel is not None
        uv(*export_args(dev_group(), cad), "--output-file", str(requirements))
        check_requirements(requirements.read_text(encoding="utf-8"), cad)
        uv("pip", "install", *target, "--require-hashes", "--requirement", str(requirements))
        if ocp_wheel is not None:
            uv("pip", "install", *target, str(ocp_wheel))
        uv("build", "--package", PACKAGE, "--wheel", "--quiet", "--out-dir", tmp)
        [wheel] = Path(tmp).glob("refab_workers-*.whl")
        uv("pip", "install", *target, str(wheel))
    shutil.rmtree(site / "bin", ignore_errors=True)  # console scripts: not used
    (site / ".lock").unlink(missing_ok=True)  # uv's own lock file
    prune_pillow_avif(site)
    add_notices(out, site)
    if not (site / "refab_workers" / "__main__.py").is_file():
        raise PackagingError("refab_workers is missing from site-packages")


def prune_pillow_avif(site: Path) -> list[str]:
    """Delete Pillow's _avif module and its RECORD lines; returns the paths
    removed, relative to site-packages."""
    removed = sorted({p.relative_to(site).as_posix() for pattern in PILLOW_AVIF for p in site.glob(pattern)})
    for rel in removed:
        (site / rel).unlink()
    if removed:
        for record in site.glob("pillow-*.dist-info/RECORD"):
            lines = record.read_text(encoding="utf-8").splitlines(keepends=True)
            kept = [line for line in lines if line.split(",", 1)[0] not in removed]
            record.write_text("".join(kept), encoding="utf-8", newline="")
        print(f"package: left out Pillow's AVIF module ({', '.join(removed)})", file=sys.stderr)
    return removed


def installed_version(site: Path, name: str) -> str | None:
    """The version of an installed distribution, from its dist-info folder."""
    found = sorted(site.glob(f"{name}-*.dist-info"))
    return found[0].name[len(name) + 1 : -len(".dist-info")] if found else None


def add_notices(out: Path, site: Path) -> None:
    """``licenses/`` next to ``python/``: with SciPy, Qhull's COPYING.txt (from
    SciPy's wheel) and where Qhull's source is, and the bundled-licence texts
    SciPy's wheel leaves out (ADR-0041)."""
    version = installed_version(site, "scipy")
    if version is None:
        return
    if version != SCIPY_NOTICES_VERSION:
        raise PackagingError(f"SciPy {version}: its bundled licences were reviewed for {SCIPY_NOTICES_VERSION}; "
                             "read its LICENSES_bundled.txt and xsf's licence again, then update "
                             "packaging/notices and reviewed-licences.toml (ADR-0041)")
    copying = site / QHULL_COPYING
    if not copying.is_file():
        raise PackagingError(f"SciPy {version} lacks {QHULL_COPYING}: Qhull's licence must ship with it (ADR-0041)")
    qhull = out / "licenses" / "qhull"
    qhull.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(copying, qhull / "COPYING.txt")
    (qhull / "SOURCE.txt").write_text(QHULL_SOURCE.format(version=version), encoding="utf-8")
    scipy = out / "licenses" / "scipy"
    scipy.mkdir(parents=True, exist_ok=True)
    for text in sorted(SCIPY_NOTICES.iterdir()):
        shutil.copyfile(text, scipy / text.name)


def build(out: Path, cache: Path, wheels_only: bool, ocp_wheel: Path | None = None,
          require_ocp: bool = False) -> None:
    runtime = load_runtime()
    if ocp_wheel is None:
        if require_ocp:
            raise PackagingError("no OCP wheel: pass --ocp-wheel or set REFAB_OCP_WHEEL")
        # A warning only for a folder meant to ship; --wheels-only (the licence
        # check in `just licenses`) just says what it left out.
        level = "note:" if wheels_only else "WARNING"
        print(f"package: {level} no OCP wheel (--ocp-wheel, REFAB_OCP_WHEEL): the CAD worker's "
              "packages (build123d) are left out, so it cannot build a part from this folder", file=sys.stderr)
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    if not wheels_only:
        add_runtime(out, runtime, cache)
    add_wheels(out, runtime["minor"], ocp_wheel)
    print(f"workers folder: {out}", file=sys.stderr)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", default=str(REPO / "target" / "workers"))
    ap.add_argument("--cache", default=str(REPO / "target" / "workers-cache"))
    ap.add_argument("--wheels-only", action="store_true", help="only Lib/site-packages, no runtime download")
    ap.add_argument("--ocp-wheel", default=os.environ.get("REFAB_OCP_WHEEL") or None,
                    help="Refab's OCP wheel (engine-pack.yml, job OCP wheel); default $REFAB_OCP_WHEEL")
    ap.add_argument("--require-ocp-wheel", action="store_true",
                    default=os.environ.get("REFAB_REQUIRE_OCP_WHEEL", "") not in ("", "0"),
                    help="fail without the OCP wheel; default on when $REFAB_REQUIRE_OCP_WHEEL is set (not 0)")
    args = ap.parse_args(argv)
    try:
        ocp = Path(args.ocp_wheel).resolve() if args.ocp_wheel else None
        build(Path(args.out).resolve(), Path(args.cache).resolve(), args.wheels_only, ocp, args.require_ocp_wheel)
    except PackagingError as e:
        print(f"package: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
