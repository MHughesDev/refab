"""latest.json (the Tauri updater's static manifest) and SHA256SUMS.

latest.json, as tauri-plugin-updater reads it:

  {
    "version": "X.Y.Z",
    "notes": "...",
    "pub_date": "2026-12-03T12:00:00Z",
    "platforms": {
      "windows-x86_64": {"signature": "<the .sig file's text>", "url": "https://..."}
    }
  }
"""

from __future__ import annotations

import hashlib
import json
import re
from datetime import datetime
from pathlib import Path

import minisign
import versions

PLATFORM = "windows-x86_64"
MANIFEST = "latest.json"
SUMS = "SHA256SUMS"


class ManifestError(Exception):
    pass


def installer_name(version: str) -> str:
    return f"Refab_{version}_x64-setup.exe"


def apk_name(version: str) -> str:
    return f"Refab_{version}.apk"


def installer_url(repository: str, version: str) -> str:
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ManifestError(f"not an owner/repo: {repository!r}")
    return f"https://github.com/{repository}/releases/download/v{version}/{installer_name(version)}"


def build(version: str, notes: str, pub_date: str, url: str, signature: str) -> dict:
    manifest = {
        "version": version,
        "notes": notes,
        "pub_date": pub_date,
        "platforms": {PLATFORM: {"signature": signature.strip(), "url": url}},
    }
    validate(manifest)
    return manifest


def dumps(manifest: dict) -> str:
    return json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"


def validate(manifest: object) -> None:
    """Raise ManifestError unless `manifest` has the Tauri static-JSON shape."""
    if not isinstance(manifest, dict):
        raise ManifestError("latest.json is not an object")
    extra = set(manifest) - {"version", "notes", "pub_date", "platforms"}
    if extra:
        raise ManifestError(f"latest.json has unknown keys: {sorted(extra)}")
    version = manifest.get("version")
    if not isinstance(version, str):
        raise ManifestError("latest.json: version must be a string")
    try:
        versions.parse(version)
    except versions.VersionError as e:
        raise ManifestError(f"latest.json: {e}") from e
    if not isinstance(manifest.get("notes"), str):
        raise ManifestError("latest.json: notes must be a string")
    pub_date = manifest.get("pub_date")
    if not isinstance(pub_date, str) or not re.fullmatch(
        r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})", pub_date
    ):
        raise ManifestError("latest.json: pub_date must be RFC 3339")
    datetime.fromisoformat(pub_date.replace("Z", "+00:00"))
    platforms = manifest.get("platforms")
    if not isinstance(platforms, dict) or set(platforms) != {PLATFORM}:
        raise ManifestError(f"latest.json: platforms must hold exactly {PLATFORM}")
    entry = platforms[PLATFORM]
    if not isinstance(entry, dict) or set(entry) != {"signature", "url"}:
        raise ManifestError(f"latest.json: {PLATFORM} must hold signature and url")
    if not isinstance(entry["url"], str) or not entry["url"].startswith("https://"):
        raise ManifestError("latest.json: url must be https")
    if not entry["url"].endswith("/" + installer_name(version)):
        raise ManifestError(f"latest.json: url must point at {installer_name(version)}")
    if not isinstance(entry["signature"], str):
        raise ManifestError("latest.json: signature must be a string")
    try:
        minisign.parse_signature(entry["signature"])
    except minisign.SignatureError as e:
        raise ManifestError(f"latest.json: {e}") from e


# --- SHA256SUMS -------------------------------------------------------------

def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def write_sums(directory: Path) -> str:
    """Write SHA256SUMS (sha256sum format) over every other file in `directory`."""
    files = sorted(p for p in directory.iterdir() if p.is_file() and p.name != SUMS)
    if not files:
        raise ManifestError(f"{directory}: no files to sum")
    text = "".join(f"{sha256(p)}  {p.name}\n" for p in files)
    (directory / SUMS).write_text(text, encoding="utf-8", newline="\n")
    return text


def verify_sums(directory: Path) -> list[str]:
    """Check SHA256SUMS covers every file in `directory` exactly; returns the names."""
    sums = directory / SUMS
    if not sums.is_file():
        raise ManifestError(f"{directory}: no {SUMS}")
    listed: dict[str, str] = {}
    for line in sums.read_text(encoding="utf-8").splitlines():
        m = re.fullmatch(r"([0-9a-f]{64})  ([^/\\]+)", line)
        if not m:
            raise ManifestError(f"{SUMS}: bad line {line!r}")
        listed[m.group(2)] = m.group(1)
    present = {p.name for p in directory.iterdir() if p.is_file() and p.name != SUMS}
    if set(listed) != present:
        raise ManifestError(
            f"{SUMS} lists {sorted(listed)} but the folder holds {sorted(present)}"
        )
    for name, digest in listed.items():
        if sha256(directory / name) != digest:
            raise ManifestError(f"{SUMS}: {name} does not match")
    return sorted(listed)


# --- The whole release folder -----------------------------------------------

def verify_release(directory: Path, version: str, public_key: str, repository: str | None = None) -> list[str]:
    """Check a folder of release files; returns what was checked, one line each.

    - latest.json has the Tauri shape, is for `version`, and its signature is
      the installer's .sig text;
    - the installer's signature verifies against `public_key`, and its trusted
      comment names the installer and `version`;
    - SHA256SUMS covers every file and matches.
    """
    report: list[str] = []
    exe = directory / installer_name(version)
    sig = directory / (installer_name(version) + ".sig")
    for p in (exe, sig, directory / MANIFEST):
        if not p.is_file():
            raise ManifestError(f"missing {p.name}")
    manifest = json.loads((directory / MANIFEST).read_text(encoding="utf-8"))
    validate(manifest)
    if manifest["version"] != version:
        raise ManifestError(f"latest.json is for {manifest['version']}, expected {version}")
    entry = manifest["platforms"][PLATFORM]
    if entry["signature"] != sig.read_text(encoding="utf-8").strip():
        raise ManifestError("latest.json's signature is not the installer's .sig")
    if repository is not None and entry["url"] != installer_url(repository, version):
        raise ManifestError(f"latest.json's url is {entry['url']}, expected {installer_url(repository, version)}")
    report.append(f"latest.json: Tauri format, version {version}, url {entry['url']}")
    try:
        signed = minisign.verify_file(exe, entry["signature"], public_key)
    except minisign.SignatureError as e:
        raise ManifestError(str(e)) from e
    fields = signed.fields()
    if fields.get("file") != exe.name:
        raise ManifestError(f"the signature names {fields.get('file')!r}, not {exe.name}")
    if fields.get("version") not in (None, version):
        raise ManifestError(f"the signature is bound to version {fields['version']}, not {version}")
    report.append(f"{exe.name}: updater signature verifies (key {signed.key_id[::-1].hex().upper()})")
    names = verify_sums(directory)
    report.append(f"SHA256SUMS: {len(names)} files match")
    return report
