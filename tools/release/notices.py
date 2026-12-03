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
- vendored code (A2UI in the phone app) and the NSIS installer stub.

The licence checks (`just licenses`) are what keep every one of these on the
allow-list; this file only reports them.
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field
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


def render(version: str, packages: list[Package]) -> str:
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
        lines.append("")
    lines += ["Other components", "----------------"]
    lines += [f"  {o}" for o in OTHER]
    lines.append("")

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
