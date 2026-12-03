"""THIRD-PARTY-NOTICES.txt for a release (docs/licensing.md item 7).

Lists every third-party package Refab ships, with its version and licence,
then each distinct licence text once with the packages that carry it:
- the Rust crates built into refab-bridge and refab-api for Windows: the
  normal-dependency closure in `cargo metadata --filter-platform
  x86_64-pc-windows-msvc` (build and dev dependencies never ship);
- the npm production packages of the tray window (@refab/bridge-ui) and the
  phone app (@refab/mobile), from `pnpm licenses list --prod --json`, without
  our own packages and the build-only packages named in
  .github/license-allowlists/npm-build-only.txt;
- vendored code (A2UI in the phone app) and the NSIS installer stub;
- the workers folder (<install>\\workers, services/workers/packaging/package.py):
  the embeddable CPython, every Python package installed in it, Refab's OCP
  wheel with Open CASCADE (ADR-0032), the notices package.py writes to
  licenses/ (Qhull and SciPy's bundled sources, ADR-0041) and the CCTag
  marker bank in refab_workers. Read on the Windows build from the folder that
  goes into the installer (`release.py workers-notices`), as JSON, because the
  OCP wheel's files are known only there; then rendered here;
- the photogrammetry engine pack: its own list when the build includes it,
  otherwise a pointer to the notices inside the pack's folder.

The licence checks (`just licenses`) are what keep every one of these on the
allow-list; this file only reports them. It fails, rather than leave a
package out, when a workers package has no licence it can name.
"""

from __future__ import annotations

import json
import re
import sys
from dataclasses import dataclass, field
from email.parser import Parser
from pathlib import Path

RUST_ROOTS = ("refab-bridge", "refab-api")
WINDOWS_TARGET = "x86_64-pc-windows-msvc"
NPM_APPS = (("@refab/bridge-ui", "tray window"), ("@refab/mobile", "phone app"))
LICENCE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
VENDORED = (("A2UI (vendored in the phone app)", "apps/mobile/src/a2ui/vendor/a2ui"),)
OTHER = (
    "NSIS, the Nullsoft Scriptable Install System: the installer stub of "
    "Refab_X.Y.Z_x64-setup.exe. zlib/libpng licence; see https://nsis.sourceforge.io/License.",
)


@dataclass
class Package:
    group: str
    name: str
    version: str
    licence: str
    texts: list[str] = field(default_factory=list)
    note: str = ""


def _licence_files(directory: Path, extra: str | None = None) -> list[str]:
    if not directory.is_dir():
        return []
    paths = sorted(
        p for p in directory.iterdir()
        if p.is_file() and p.name.upper().startswith(LICENCE_PREFIXES)
    )
    if extra:
        ex = (directory / extra).resolve()
        if ex.is_file() and ex not in [p.resolve() for p in paths]:
            paths.append(ex)
    return [p.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip() for p in paths]


def rust_packages(metadata: dict, roots: tuple[str, ...] = RUST_ROOTS) -> list[Package]:
    """Third-party crates in the normal-dependency closure of `roots`."""
    pkgs = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    members = set(metadata.get("workspace_members", []))
    start = [i for i, p in pkgs.items() if p["name"] in roots and i in members]
    missing = set(roots) - {pkgs[i]["name"] for i in start}
    if missing:
        raise ValueError(f"cargo metadata has no workspace crate {sorted(missing)}")
    seen: set[str] = set()
    todo = list(start)
    while todo:
        cur = todo.pop()
        if cur in seen:
            continue
        seen.add(cur)
        for dep in nodes.get(cur, {}).get("deps", []):
            kinds = dep.get("dep_kinds") or [{"kind": None}]
            if any(k.get("kind") is None for k in kinds):
                todo.append(dep["pkg"])
    out: list[Package] = []
    for i in seen:
        p = pkgs[i]
        if i in members or p.get("source") is None:
            continue  # our own crates: MIT, Refab's LICENSE
        manifest = Path(p["manifest_path"])
        out.append(Package(
            group="Rust crates in the Windows app and the server",
            name=p["name"],
            version=p["version"],
            licence=p.get("license") or ("see " + p["license_file"] if p.get("license_file") else "UNKNOWN"),
            texts=_licence_files(manifest.parent, p.get("license_file")),
        ))
    return out


def build_only_names(path: Path) -> set[str]:
    names: set[str] = set()
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            names.add(line.split()[0])
    return names


def npm_packages(report: dict, group: str, skip: set[str]) -> list[Package]:
    """Packages from `pnpm licenses list --prod --json`."""
    out: list[Package] = []
    for licence, entries in report.items():
        for e in entries:
            name = e["name"]
            if name.startswith("@refab/") or name in skip:
                continue
            texts: list[str] = []
            for path in e.get("paths", []):
                for t in _licence_files(Path(path)):
                    if t not in texts:
                        texts.append(t)
            out.append(Package(
                group=f"npm packages in the {group}",
                name=name,
                version=", ".join(sorted(e.get("versions", []))),
                licence=e.get("license") or licence,
                texts=texts,
            ))
    return out


def vendored(root: Path) -> list[Package]:
    out: list[Package] = []
    for name, rel in VENDORED:
        texts = _licence_files(root / rel)
        if texts:
            out.append(Package(group="Vendored code", name=name, version="", licence="see below", texts=texts))
    return out


# --- the workers folder (<install>\workers) ----------------------------------

ROOT = Path(__file__).resolve().parents[2]
LICENSE_ALLOWLISTS = ROOT / ".github" / "license-allowlists"
WORKERS_GROUP = "Python workers (<install>\\workers)"
SITE = ("python", "Lib", "site-packages")
SITE_IN_INSTALL = "<install>\\workers\\python\\Lib\\site-packages"
INVENTORY_FORMAT = 1
OURS = ("refab-workers",)  # our own: MIT, Refab's LICENSE
OCP_DIST = "cadquery-ocp-novtk"  # only ever Refab's own OCP wheel (package.py)
RUNTIME_NAME = "CPython, the Windows embeddable package"
RUNTIME_LICENCE = "PSF-2.0 (with the bundled libraries its LICENSE.txt names)"
# Besides dist-info/licenses/, top-level dist-info files whose names start so.
_DIST_PREFIXES = LICENCE_PREFIXES + ("AUTHORS",)
# What each folder package.py writes under <workers>/licenses/ is (ADR-0041).
# An unknown folder fails: a new notice needs a line here.
WORKERS_NOTICES = {
    "qhull": (
        "Qhull, built into SciPy's scipy.spatial modules (ADR-0041)",
        "Qhull",
        "Original source: www.qhull.org (http://www.qhull.org); see SOURCE.txt below.",
    ),
    "scipy": (
        "SciPy's bundled sources: xsf in scipy.special, and the others its LICENSES_bundled.txt names (ADR-0041)",
        "xsf: BSD-3-Clause AND MIT AND BSD-3-Clause-LBNL AND Apache-2.0 WITH LLVM-exception; others as named",
        "",
    ),
}
# The CCTag marker bank in refab_workers (docs/licensing.md, P1-06).
CCTAG_DIR = ("refab_workers", "photogrammetry", "scale_card")
CCTAG_BANK = "cctag3.txt"
CCTAG_LICENCE = "LICENSE-MPL2-CCTag.md"
_CCTAG_ORIGIN = re.compile(r"CCTag v(?P<version>\S+) \((?P<repo>https://\S+), commit (?P<commit>[0-9a-f]{7,40})\)")
_OCCT_README = re.compile(
    r"Open CASCADE Technology (?P<version>\S+), unmodified, built from (?P<repo>https://\S+) at tag (?P<tag>\S+) "
    r"(?:\(commit (?P<commit>[0-9a-f]{40})\) )?"
)
OCCT_TEXTS = ("OCCT/LICENSE_LGPL_21.txt", "OCCT/OCCT_LGPL_EXCEPTION.txt", "README.txt")


class NoticesError(Exception):
    pass


def _text(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()


def _canon(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def _check_licenses():
    """.github/license-allowlists/check_licenses.py: the licence reading `just
    licenses` uses, so the notices name what the check passed."""
    if str(LICENSE_ALLOWLISTS) not in sys.path:
        sys.path.insert(0, str(LICENSE_ALLOWLISTS))
    import check_licenses  # noqa: PLC0415

    return check_licenses


def reviewed_python(path: Path) -> dict[str, dict]:
    """[python.<package>] of services/workers/packaging/reviewed-licences.toml."""
    return _check_licenses().read_reviewed_python(path)


def requirement_pins(text: str) -> dict[str, tuple[str, bool]]:
    """{name: (version, has an environment marker)} from `uv export`'s requirements.txt."""
    out = {}
    for line in text.splitlines():
        m = re.match(r"^([A-Za-z0-9][A-Za-z0-9._-]*)==([^\s;\\]+)\s*(;)?", line)
        if m:
            out[_canon(m.group(1))] = (m.group(2), m.group(3) is not None)
    return out


def dist_metadata(dist: Path) -> dict:
    """A dist-info folder's METADATA, in the keys check_licenses.python_licence
    reads (as `pip-licenses --from=all` gives them)."""
    msg = Parser().parsestr((dist / "METADATA").read_text(encoding="utf-8", errors="replace"), headersonly=True)
    classifiers = [
        c.split("::")[-1].strip() for c in msg.get_all("Classifier") or []
        if c.startswith("License ::") and c.split("::")[-1].strip() != "OSI Approved"
    ]
    return {
        "Name": (msg.get("Name") or dist.name.split("-", 1)[0]).strip(),
        "Version": (msg.get("Version") or "").strip(),
        "License-Expression": (msg.get("License-Expression") or "").strip() or "UNKNOWN",
        "License-Classifier": "; ".join(classifiers) or "UNKNOWN",
        "License-Metadata": (msg.get("License") or "").strip() or "UNKNOWN",
        "License-File": msg.get_all("License-File") or [],
    }


def dist_licence(meta: dict, reviewed: dict[str, dict]) -> str | None:
    """The package's SPDX licence expression as `just licenses` reads it (the
    reviewed licence for a package whose metadata says UNKNOWN), or None."""
    cl = _check_licenses()
    licence = cl.python_licence(meta)
    entry = reviewed.get(_canon(meta["Name"]))
    if licence.upper() == "UNKNOWN" and entry is not None and str(entry["version"]) == meta["Version"]:
        licence = entry["licence"]
    if licence.upper() == "UNKNOWN" or "UNKNOWN-CLASSIFIER" in licence or "\n" in licence:
        return None
    try:
        cl.tokenize(licence)
    except ValueError:
        return None
    return licence


def dist_texts(dist: Path, meta: dict, site: Path, reviewed_entry: dict | None = None) -> list[str]:
    """The licence texts a wheel installed: everything under dist-info/licenses
    (PEP 639), LICENSE/COPYING/NOTICE/AUTHORS files at the top of the dist-info
    folder, the License-File entries, and the file a person reviewed."""
    paths: list[Path] = []
    for p in sorted(dist.rglob("*")):
        rel = p.relative_to(dist)
        if p.is_file() and (rel.parts[0] == "licenses" or (len(rel.parts) == 1 and p.name.upper().startswith(_DIST_PREFIXES))):
            paths.append(p)
    for name in meta.get("License-File", []):
        for cand in (dist / name, dist / "licenses" / name):
            if cand.is_file():
                if cand not in paths:
                    paths.append(cand)
                break
    if reviewed_entry and reviewed_entry.get("file"):
        cand = site / reviewed_entry["file"]
        if cand.is_file() and cand not in paths:
            paths.append(cand)
    texts: list[str] = []
    for p in paths:
        t = _text(p)
        if t and t not in texts:
            texts.append(t)
    return texts


def occt_details(site: Path) -> dict:
    """Open CASCADE in Refab's OCP wheel (ADR-0032): its version, source and DLLs,
    from OCP/licenses/README.txt (tools/ocp-wheel/make_wheel.py) and OCP/occt."""
    licences = site / "OCP" / "licenses"
    missing = [t for t in OCCT_TEXTS if not (licences / t).is_file()]
    if missing:
        raise NoticesError("the OCP wheel lacks " + ", ".join(f"OCP/licenses/{t}" for t in missing)
                           + ": Open CASCADE's licence, exception and README must ship (ADR-0032)")
    readme = " ".join(_text(licences / "README.txt").split()) + " "
    m = _OCCT_README.search(readme)
    if not m:
        raise NoticesError("OCP/licenses/README.txt does not say which Open CASCADE version and tag it holds")
    dlls = sorted(p.name for p in (site / "OCP" / "occt").glob("*.dll"))
    if not dlls:
        raise NoticesError("the OCP wheel has no DLLs in OCP/occt: not Refab's build (ADR-0032)")
    return {"version": m.group("version"), "repository": m.group("repo"), "tag": m.group("tag"),
            "commit": m.group("commit") or "", "dlls": dlls}


def occt_source_file(version: str) -> str:
    """The release file with Open CASCADE's exact source (tools/ocp-wheel/occt_source.py, ADR-0043)."""
    return f"occt-{version}-source.tar.gz"


def release_page(repository: str, version: str) -> str:
    """The GitHub release page of Refab `version` (repository: owner/name)."""
    return f"https://github.com/{repository}/releases/tag/v{version}"


def cctag_notice(site: Path) -> dict | None:
    """The CCTag marker bank refab_workers carries (MPL-2.0), with its origin."""
    folder = site.joinpath(*CCTAG_DIR)
    bank = folder / CCTAG_BANK
    if not bank.is_file():
        return None
    licence = folder / CCTAG_LICENCE
    if not licence.is_file():
        raise NoticesError(f"{'/'.join(CCTAG_DIR)}/{CCTAG_BANK} ships without {CCTAG_LICENCE} (MPL-2.0)")
    header = " ".join(
        line.lstrip("#").strip() for line in bank.read_text(encoding="utf-8").splitlines() if line.startswith("#")
    )
    m = _CCTAG_ORIGIN.search(header)
    if not m:
        raise NoticesError(f"{CCTAG_BANK}'s comment lines no longer say which CCTag release and commit it is from")
    where = SITE_IN_INSTALL + "\\" + "\\".join(CCTAG_DIR)
    return {
        "name": f"CCTag marker bank {CCTAG_BANK} (the scale card's markers; data in refab_workers)",
        "version": m.group("version"),
        "licence": "MPL-2.0",
        "texts": [_text(licence)],
        "note": (f"Source: {m.group('repo')}, commit {m.group('commit')}, markersToPrint/generators/{CCTAG_BANK}; "
                 f"unmodified apart from its comment lines; in {where}."),
    }


def workers_inventory(folder: Path, requirements: str, runtime_version: str, reviewed: dict[str, dict],
                      require_ocp: bool = False) -> dict:
    """What the workers folder ships, with versions, licences and licence texts.

    `folder` is the workers folder as package.py built it; `requirements` is the
    uv.lock export package.py installed from (package.export_args): every
    package in the folder must be in it at that version, and every pin without
    an environment marker must be in the folder. A package with no licence it
    can name, or a notice folder this module does not know, fails the build."""
    site = folder.joinpath(*SITE)
    if not site.is_dir():
        raise NoticesError(f"{folder} is not a workers folder (no python/Lib/site-packages)")
    runtime_licence = folder / "python" / "LICENSE.txt"
    if not runtime_licence.is_file():
        raise NoticesError(f"{folder}: python/LICENSE.txt (the embeddable CPython's licence) is missing")
    pins = requirement_pins(requirements)
    problems: list[str] = []
    packages = [{"name": RUNTIME_NAME, "version": runtime_version, "licence": RUNTIME_LICENCE,
                 "texts": [_text(runtime_licence)], "note": "In <install>\\workers\\python."}]
    seen: set[str] = set()
    for dist in sorted(site.glob("*.dist-info")):
        meta = dist_metadata(dist)
        name, version = _canon(meta["Name"]), meta["Version"]
        seen.add(name)
        if name in OURS:
            continue
        if name == OCP_DIST:
            if "+refab." not in version:
                problems.append(f"{meta['Name']} {version} is not Refab's OCP wheel (ADR-0032)")
        elif name not in pins:
            problems.append(f"{meta['Name']} {version} is in the workers folder but not in the uv.lock export package.py installs")
        elif pins[name][0] != version:
            problems.append(f"{meta['Name']} {version} is in the workers folder; the uv.lock export pins {pins[name][0]}")
        licence = dist_licence(meta, reviewed)
        texts = dist_texts(dist, meta, site, reviewed.get(name))
        if name == OCP_DIST:
            for p in sorted((site / "OCP" / "licenses").rglob("*")):
                if p.is_file() and (t := _text(p)) and t not in texts:
                    texts.append(t)
        if licence is None:
            problems.append(f"{meta['Name']} {version}: no licence found (metadata: {meta['License-Expression']!r}, "
                            f"{meta['License-Classifier']!r}, {meta['License-Metadata'][:60]!r}); read its files and "
                            "review it in services/workers/packaging/reviewed-licences.toml")
            continue
        packages.append({"name": meta["Name"], "version": version, "licence": licence, "texts": texts, "note": ""})
    for name, (version, conditional) in sorted(pins.items()):
        if name not in seen and not conditional:
            problems.append(f"{name}=={version} from the uv.lock export is not in the workers folder")
    occt = None
    if OCP_DIST in seen:
        try:
            occt = occt_details(site)
        except NoticesError as e:
            problems.append(str(e))
    elif require_ocp:
        problems.append("no OCP wheel in the workers folder: a release ships the CAD worker (ADR-0032)")
    notices = []
    root = folder / "licenses"
    for sub in sorted(root.iterdir()) if root.is_dir() else []:
        if sub.name not in WORKERS_NOTICES:
            problems.append(f"licenses/{sub.name}: a notice folder notices.py does not know; add it to WORKERS_NOTICES")
            continue
        label, licence, note = WORKERS_NOTICES[sub.name]
        texts = [_text(p) for p in sorted(sub.rglob("*")) if p.is_file()]
        if not texts:
            problems.append(f"licenses/{sub.name} is empty")
        notices.append({"name": label, "version": "", "licence": licence, "texts": texts, "note": note})
    if "scipy" in seen and not all((root / n).is_dir() for n in ("qhull", "scipy")):
        problems.append("SciPy ships without licenses/qhull and licenses/scipy (ADR-0041)")
    try:
        cctag = cctag_notice(site)
    except NoticesError as e:
        problems.append(str(e))
        cctag = None
    if cctag:
        notices.append(cctag)
    if problems:
        raise NoticesError("the workers' notices are incomplete:\n  " + "\n  ".join(problems))
    return {
        "format": INVENTORY_FORMAT,
        "runtime": runtime_version,
        "packages": packages,
        "notices": notices,
        "occt": occt,
        "native_list": (folder / "licences-native.md").is_file(),
    }


def workers_packages(inventory: dict) -> list[Package]:
    if inventory.get("format") != INVENTORY_FORMAT:
        raise NoticesError(f"workers notices: format {inventory.get('format')!r}, expected {INVENTORY_FORMAT}")
    return [
        Package(group=WORKERS_GROUP, name=e["name"], version=e["version"], licence=e["licence"],
                texts=list(e["texts"]), note=e.get("note", ""))
        for e in inventory["packages"] + inventory["notices"]
    ]


def workers_sections(inventory: dict, release: tuple[str, str] | None = None) -> list[tuple[str, list[str]]]:
    """The paragraphs about the workers folder and Open CASCADE (ADR-0032).

    `release` is (owner/name, version) of the GitHub release these notices
    ship in, whose page holds Open CASCADE's exact source (ADR-0043); without
    it (a local build) the paragraph names the file without the page."""
    lines = [
        "The Python workers (Photos to CAD, ADR-0031) are in <install>\\workers: the",
        f"Windows embeddable CPython {inventory['runtime']} in python\\, the packages listed above in",
        "python\\Lib\\site-packages\\ (each with its licence files in its .dist-info",
        "folder), and the notices of Qhull and SciPy's bundled sources in licenses\\.",
    ]
    if inventory.get("native_list"):
        lines.append("licences-native.md there lists every DLL and .pyd with its licence.")
    out = [("The workers folder", lines)]
    occt = inventory.get("occt")
    if occt:
        dlls = occt["dlls"]
        repo = occt["repository"].rstrip("/")
        out.append(("Open CASCADE Technology (OCCT)", [
            f"Open CASCADE Technology {occt['version']} is licensed under the GNU Lesser General",
            "Public License version 2.1 with the Open CASCADE Exception version 1.0",
            "(LGPL-2.1-only WITH OCCT-exception-1.0). Refab ships it unmodified, as its own",
            "dynamic libraries, loaded only by the CAD worker (ADR-0032). The LGPL 2.1 text",
            "and the exception are below, under cadquery-ocp-novtk.",
            "",
            f"Where: {SITE_IN_INSTALL}\\OCP\\occt\\",
            f"({len(dlls)} DLLs under their real names: " + ", ".join(dlls) + ").",
            "",
            "You may replace them with your own build of the same OCCT version: put DLLs",
            "with the same names in that folder. OCP\\licenses\\README.txt there says the",
            "same; Refab's build settings are tools/ocp-wheel/build-ocp.ps1 in Refab's source.",
            "",
            f"Source: {repo}, tag {occt['tag']}" + (f", commit {occt['commit']}." if occt.get("commit") else "."),
            f"The exact source these DLLs were built from, with no patches, is the file",
            f"{occt_source_file(occt['version'])} on the same Refab release as this installer"
            + (":" if release else ","),
            *([release_page(*release)] if release else ["on Refab's releases page on GitHub."]),
            f"Upstream's archive of the tag: {repo}/archive/refs/tags/{occt['tag']}.tar.gz",
        ]))
    return out


# --- the photogrammetry engine pack -------------------------------------------

ENGINE_GROUP = "Photogrammetry engine pack (<install>\\engines\\alicevision)"
ENGINE_FOLDER = "<install>\\engines\\alicevision"


def engine_pack_in_installer(tauri_conf: dict) -> bool:
    """Does the installer bundle an engine pack (tauri.conf.json's resources)?"""
    resources = tauri_conf.get("bundle", {}).get("resources", {})
    targets = resources.values() if isinstance(resources, dict) else resources
    return any("engines" in str(t).replace("\\", "/").split("/") for t in targets)


def engine_pack_packages(pack: Path) -> list[Package]:
    """The pack's components from its own licence list (licences.json, written
    by tools/engine-pack/licences.py) and its notices folder (engine.json)."""
    try:
        engine = json.loads((pack / "engine.json").read_text(encoding="utf-8"))
        listing = json.loads((pack / "licences.json").read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise NoticesError(f"engine pack {pack}: cannot read engine.json and licences.json ({e})") from None
    if listing.get("problems"):
        raise NoticesError(f"engine pack {pack}: its licence list has problems; it may not ship")
    notices = pack / engine.get("licences_dir", "licenses")
    components: dict[tuple[str, str], list[str]] = {}
    for row in listing.get("files", []):
        components.setdefault((row["source"], row["licence"]), []).append(row["path"])
    out = []
    for (source, licence), files in sorted(components.items()):
        if source.startswith("vcpkg: "):
            name, _, version = source[len("vcpkg: "):].partition(" ")
            text_files = [notices / f"{name}.txt"]
        elif source.startswith("AliceVision"):
            name, version = source, ""
            text_files = sorted(p for p in (notices / "aliceVision").glob("*") if p.is_file())
        elif licence == "LicenseRef-NVIDIA-CUDA-EULA":
            name, version = "NVIDIA CUDA runtime libraries (EULA Attachment A)", ""
            text_files = [notices / "cuda" / "EULA.txt"]
        else:
            name, version, text_files = source, "", []
        texts = [_text(p) for p in text_files if p.is_file()]
        shown = sorted(files)
        out.append(Package(group=ENGINE_GROUP, name=name, version=version, licence=licence, texts=texts,
                           note="Files: " + ", ".join(shown[:8]) + (f" and {len(shown) - 8} more" if len(shown) > 8 else "")))
    return out


def engine_section(included: bool, version: str | None = None) -> tuple[str, list[str]]:
    lines = [
        "The scan engine (Refab's own build of AliceVision, ADR-0032, ADR-0034) is an",
        f"optional component, in {ENGINE_FOLDER}.",
    ]
    if included:
        lines.append("It is in this installer; its components are listed above.")
    else:
        lines += [
            "It is not in this installer: it is a separate file on the same release,",
            f"Refab_{version or '<version>'}_engine-pack.zip (ADR-0043), added from Settings > Scanning",
            "or unzipped into that folder, and carries its own notices.",
        ]
    lines += [
        "Inside the pack folder, licenses\\ holds every notice (AliceVision's MPL-2.0,",
        "the copyright file of each library built with it, and NVIDIA's CUDA EULA for",
        "the CUDA runtime DLLs it ships under the EULA's Attachment A), licences.md and",
        "licences.json list every file with its licence, and manifest.json says where",
        "each program and DLL came from.",
    ]
    return ("The photogrammetry engine pack", lines)


def render(version: str, packages: list[Package], sections: list[tuple[str, list[str]]] = ()) -> str:
    groups: dict[str, list[Package]] = {}
    for p in packages:
        groups.setdefault(p.group, []).append(p)
    lines = [
        f"Refab {version}: third-party notices",
        "",
        "Refab is open source under the MIT licence (LICENSE in the source).",
        "The Windows installer and the Android app include the third-party",
        "software below, each under its own licence. The licence texts follow",
        "the list, each once, with the packages that carry it.",
        "",
    ]
    for group in sorted(groups):
        lines += [group, "-" * len(group)]
        for p in sorted(groups[group], key=lambda p: (p.name.lower(), p.version)):
            ver = f" {p.version}" if p.version else ""
            lines.append(f"  {p.name}{ver}: {p.licence}")
            if p.note:
                lines.append(f"      {p.note}")
        lines.append("")
    lines += ["Other components", "----------------"]
    lines += [f"  {o}" for o in OTHER]
    lines.append("")
    for title, body in sections:
        lines += [title, "-" * len(title), *body, ""]

    by_text: dict[str, list[str]] = {}
    without: list[str] = []
    for p in packages:
        label = f"{p.name} {p.version}".strip()
        if not p.texts:
            without.append(f"{label} ({p.licence})")
        for t in p.texts:
            users = by_text.setdefault(t, [])
            if label not in users:
                users.append(label)
    lines += ["Licence texts", "=============", ""]
    for text, users in sorted(by_text.items(), key=lambda kv: (sorted(kv[1])[0].lower(), kv[0])):
        lines.append("Used by: " + ", ".join(sorted(users, key=str.lower)))
        lines.append("")
        lines.append(text)
        lines += ["", "-" * 72, ""]
    if without:
        lines.append("Packages that carry no licence file; their licence is the SPDX licence named:")
        lines += [f"  {w}" for w in sorted(set(without), key=str.lower)]
        lines.append("")
    return "\n".join(lines)
