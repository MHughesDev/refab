"""The version files (docs/specs/releases.md, "Versions and tags").

One version covers the Windows app, the server, the bridge and the phone app.
It lives in:
- Cargo.toml, [workspace.package] version, and the workspace crates' entries
  in Cargo.lock (crates without a `source`);
- apps/bridge/src-tauri/tauri.conf.json, "version";
- apps/mobile/app.json, expo.version and expo.android.versionCode
  (X*10000 + Y*100 + Z).

Reading and writing are plain text edits, so a bump changes only the version
lines and keeps each file's formatting.
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass
from pathlib import Path

CARGO_TOML = "Cargo.toml"
CARGO_LOCK = "Cargo.lock"
TAURI_CONF = "apps/bridge/src-tauri/tauri.conf.json"
APP_JSON = "apps/mobile/app.json"

VERSION_FILES = (CARGO_TOML, CARGO_LOCK, TAURI_CONF, APP_JSON)

_SEMVER = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")


class VersionError(Exception):
    """A version file is missing, unreadable or disagrees."""


def parse(version: str) -> tuple[int, int, int]:
    """X.Y.Z with Y and Z below 100 (so versionCode stays unique)."""
    m = _SEMVER.match(version)
    if not m:
        raise VersionError(f"not a version X.Y.Z: {version!r}")
    x, y, z = (int(g) for g in m.groups())
    if y >= 100 or z >= 100:
        raise VersionError(f"{version}: minor and patch must be below 100 (versionCode = X*10000 + Y*100 + Z)")
    return x, y, z


def version_code(version: str) -> int:
    x, y, z = parse(version)
    return x * 10000 + y * 100 + z


# --- Cargo.toml -------------------------------------------------------------

_WS_SECTION = re.compile(r"^\[workspace\.package\][ \t]*$", re.M)
_SECTION = re.compile(r"^\[", re.M)
_VERSION_LINE = re.compile(r'^(version[ \t]*=[ \t]*")([^"]*)(")', re.M)


def _ws_package_span(text: str) -> tuple[int, int]:
    m = _WS_SECTION.search(text)
    if not m:
        raise VersionError(f"{CARGO_TOML}: no [workspace.package] section")
    end = _SECTION.search(text, m.end())
    return m.end(), end.start() if end else len(text)


def cargo_toml_version(text: str) -> str:
    start, end = _ws_package_span(text)
    found = list(_VERSION_LINE.finditer(text, start, end))
    if len(found) != 1:
        raise VersionError(f"{CARGO_TOML}: expected one version in [workspace.package], found {len(found)}")
    return found[0].group(2)


def set_cargo_toml_version(text: str, version: str) -> str:
    start, end = _ws_package_span(text)
    section = _VERSION_LINE.sub(lambda m: m.group(1) + version + m.group(3), text[start:end], count=1)
    return text[:start] + section + text[end:]


# --- Cargo.lock -------------------------------------------------------------

def _lock_blocks(text: str) -> list[tuple[int, int]]:
    starts = [m.start() for m in re.finditer(r"^\[\[package\]\]$", text, re.M)]
    return [(s, starts[i + 1] if i + 1 < len(starts) else len(text)) for i, s in enumerate(starts)]


def workspace_lock_versions(text: str, members: set[str]) -> dict[str, str]:
    """name -> version of the Cargo.lock entries that are workspace crates."""
    out: dict[str, str] = {}
    for s, e in _lock_blocks(text):
        block = text[s:e]
        if re.search(r"^source = ", block, re.M):
            continue
        name = re.search(r'^name = "([^"]+)"', block, re.M)
        ver = re.search(r'^version = "([^"]+)"', block, re.M)
        if name and ver and name.group(1) in members:
            out[name.group(1)] = ver.group(1)
    return out


def set_workspace_lock_versions(text: str, members: set[str], version: str) -> str:
    parts: list[str] = []
    last = 0
    for s, e in _lock_blocks(text):
        block = text[s:e]
        name = re.search(r'^name = "([^"]+)"', block, re.M)
        if name and name.group(1) in members and not re.search(r"^source = ", block, re.M):
            block = re.sub(r'^version = "[^"]+"', f'version = "{version}"', block, count=1, flags=re.M)
        parts.append(text[last:s])
        parts.append(block)
        last = e
    parts.append(text[last:])
    return "".join(parts)


def workspace_members(root: Path) -> set[str]:
    """Names of the crates that inherit the workspace version."""
    cargo = (root / CARGO_TOML).read_text(encoding="utf-8")
    m = re.search(r"^members\s*=\s*\[(.*?)\]", cargo, re.M | re.S)
    if not m:
        raise VersionError(f"{CARGO_TOML}: no workspace members")
    names: set[str] = set()
    for rel in re.findall(r'"([^"]+)"', m.group(1)):
        manifest = root / rel / "Cargo.toml"
        if not manifest.is_file():
            continue
        body = manifest.read_text(encoding="utf-8")
        name = re.search(r'^name\s*=\s*"([^"]+)"', body, re.M)
        if name and re.search(r"^version\.workspace\s*=\s*true", body, re.M):
            names.add(name.group(1))
    return names


# --- JSON files (text edits, checked by re-parsing) -------------------------

def _set_json_string(text: str, key: str, indent: int, value: str, where: str) -> str:
    pat = re.compile(r'^(' + " " * indent + r'"' + re.escape(key) + r'"\s*:\s*")([^"]*)(")', re.M)
    if len(pat.findall(text)) != 1:
        raise VersionError(f"{where}: expected one {key!r} at indent {indent}")
    return pat.sub(lambda m: m.group(1) + value + m.group(3), text, count=1)


def _set_json_int(text: str, key: str, value: int, where: str) -> str:
    pat = re.compile(r'("' + re.escape(key) + r'"\s*:\s*)(\d+)')
    if len(pat.findall(text)) != 1:
        raise VersionError(f"{where}: expected one {key!r}")
    return pat.sub(lambda m: m.group(1) + str(value), text, count=1)


def tauri_version(text: str) -> str:
    return json.loads(text)["version"]


def set_tauri_version(text: str, version: str) -> str:
    out = _set_json_string(text, "version", 2, version, TAURI_CONF)
    if tauri_version(out) != version:
        raise VersionError(f"{TAURI_CONF}: version edit did not land at the top level")
    return out


def app_versions(text: str) -> tuple[str, int]:
    expo = json.loads(text)["expo"]
    return expo["version"], expo["android"]["versionCode"]


def set_app_versions(text: str, version: str) -> str:
    out = _set_json_string(text, "version", 4, version, APP_JSON)
    out = _set_json_int(out, "versionCode", version_code(version), APP_JSON)
    if app_versions(out) != (version, version_code(version)):
        raise VersionError(f"{APP_JSON}: version edit did not land in expo")
    return out


# --- The whole set ----------------------------------------------------------

@dataclass
class Found:
    file: str
    what: str
    value: str


def read_all(root: Path) -> list[Found]:
    def read(rel: str) -> str:
        path = root / rel
        if not path.is_file():
            raise VersionError(f"{rel}: missing")
        return path.read_text(encoding="utf-8")

    found = [Found(CARGO_TOML, "[workspace.package] version", cargo_toml_version(read(CARGO_TOML)))]
    members = workspace_members(root)
    lock = workspace_lock_versions(read(CARGO_LOCK), members)
    for name in sorted(members):
        if name not in lock:
            raise VersionError(f"{CARGO_LOCK}: no entry for workspace crate {name}")
        found.append(Found(CARGO_LOCK, name, lock[name]))
    found.append(Found(TAURI_CONF, "version", tauri_version(read(TAURI_CONF))))
    app_version, code = app_versions(read(APP_JSON))
    found.append(Found(APP_JSON, "expo.version", app_version))
    found.append(Found(APP_JSON, "expo.android.versionCode", str(code)))
    return found


def check(root: Path, tag: str | None = None) -> str:
    """The version all files agree on; raises VersionError listing each disagreement."""
    found = read_all(root)
    version = found[0].value
    problems: list[str] = []
    try:
        expected_code = str(version_code(version))
    except VersionError as e:
        problems.append(str(e))
        expected_code = None
    for f in found:
        want = expected_code if f.what == "expo.android.versionCode" else version
        if want is not None and f.value != want:
            problems.append(f"{f.file} {f.what} is {f.value}, expected {want}")
    if tag is not None and tag != f"v{version}":
        problems.append(f"tag {tag} does not match the version files ({version}): expected v{version}")
    if problems:
        raise VersionError("version files disagree:\n  " + "\n  ".join(problems))
    return version


def bump(root: Path, version: str) -> list[str]:
    """Write `version` into every version file; returns the files changed."""
    parse(version)
    members = workspace_members(root)
    edits = {
        CARGO_TOML: lambda t: set_cargo_toml_version(t, version),
        CARGO_LOCK: lambda t: set_workspace_lock_versions(t, members, version),
        TAURI_CONF: lambda t: set_tauri_version(t, version),
        APP_JSON: lambda t: set_app_versions(t, version),
    }
    changed: list[str] = []
    new_texts: dict[str, str] = {}
    for rel, edit in edits.items():
        path = root / rel
        old = path.read_text(encoding="utf-8")
        new = edit(old)
        new_texts[rel] = new
        if new != old:
            changed.append(rel)
    # Write only once every edit succeeded, so a failure leaves nothing half-done.
    for rel in changed:
        (root / rel).write_text(new_texts[rel], encoding="utf-8", newline="")
    return changed
