"""latest.json (the Tauri updater's static manifest) and SHA256SUMS.

latest.json, as tauri-plugin-updater reads it:

  {
    "version": "X.Y.Z",
    "notes": "...",
    "pub_date": "2026-12-03T12:00:00Z",
    "platforms": {
      "windows-x86_64": {"signature": "<the .sig file's text>", "url": "https://..."}
    },
    "engine_pack": {"file": "Refab_X.Y.Z_engine-pack.zip", "url": "https://...", "size": 1,
                    "sha256": "...", "version": "3.3.7"}
  }

`engine_pack` (ADR-0043) is there when the release has the photogrammetry
engine pack; the updater ignores keys it does not know, and the tray trusts
the values built into it, not this entry.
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


def engine_pack_name(version: str) -> str:
    return f"Refab_{version}_engine-pack.zip"


OCCT_SOURCE = re.compile(r"occt-\d+\.\d+\.\d+-source\.tar\.gz")
ENGINE_PACK_KEYS = {"file", "url", "size", "sha256", "version"}


def release_url(repository: str, version: str, name: str) -> str:
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ManifestError(f"not an owner/repo: {repository!r}")
    return f"https://github.com/{repository}/releases/download/v{version}/{name}"


def installer_url(repository: str, version: str) -> str:
    return release_url(repository, version, installer_name(version))


def engine_pack_entry(repository: str, version: str, record: dict) -> dict:
    """latest.json's engine_pack from engine-pack.json (tools/release/engine_pack.py)."""
    if record.get("file") != engine_pack_name(version):
        raise ManifestError(f"engine-pack.json names {record.get('file')!r}, expected {engine_pack_name(version)}")
    return {"file": record["file"], "url": release_url(repository, version, record["file"]),
            "size": record.get("size"), "sha256": record.get("sha256"), "version": record.get("version")}


def build(version: str, notes: str, pub_date: str, url: str, signature: str,
          engine_pack: dict | None = None) -> dict:
    manifest = {
        "version": version,
        "notes": notes,
        "pub_date": pub_date,
        "platforms": {PLATFORM: {"signature": signature.strip(), "url": url}},
    }
    if engine_pack is not None:
        manifest["engine_pack"] = engine_pack
    validate(manifest)
    return manifest


def dumps(manifest: dict) -> str:
    return json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"


def validate(manifest: object) -> None:
    """Raise ManifestError unless `manifest` has the Tauri static-JSON shape."""
    if not isinstance(manifest, dict):
        raise ManifestError("latest.json is not an object")
    extra = set(manifest) - {"version", "notes", "pub_date", "platforms", "engine_pack"}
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
    if "engine_pack" in manifest:
        _validate_engine_pack(manifest["engine_pack"], version)


def _validate_engine_pack(pack: object, version: str) -> None:
    if not isinstance(pack, dict) or set(pack) != ENGINE_PACK_KEYS:
        raise ManifestError(f"latest.json: engine_pack must hold {', '.join(sorted(ENGINE_PACK_KEYS))}")
    if pack["file"] != engine_pack_name(version):
        raise ManifestError(f"latest.json: engine_pack.file must be {engine_pack_name(version)}")
    if not isinstance(pack["url"], str) or not pack["url"].startswith("https://") \
            or not pack["url"].endswith("/" + pack["file"]):
        raise ManifestError(f"latest.json: engine_pack.url must be https and point at {pack['file']}")
    if not isinstance(pack["size"], int) or isinstance(pack["size"], bool) or pack["size"] <= 0:
        raise ManifestError("latest.json: engine_pack.size must be a positive integer")
    if not isinstance(pack["sha256"], str) or not re.fullmatch(r"[0-9a-f]{64}", pack["sha256"]):
        raise ManifestError("latest.json: engine_pack.sha256 must be a SHA-256 in hex")
    if not isinstance(pack["version"], str) or not re.fullmatch(r"\d+\.\d+\.\d+", pack["version"]):
        raise ManifestError("latest.json: engine_pack.version must be X.Y.Z")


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

def verify_release(directory: Path, version: str, public_key: str, repository: str | None = None,
                   release: bool = False) -> list[str]:
    """Check a folder of release files; returns what was checked, one line each.

    - latest.json has the Tauri shape, is for `version`, and its signature is
      the installer's .sig text;
    - the installer's signature verifies against `public_key`, and its trusted
      comment names the installer and `version`;
    - latest.json's engine_pack, if any, matches the pack's file (size and
      SHA-256), and a pack file is not there without it;
    - for a release (`release`), the engine pack and Open CASCADE's source
      (occt-<version>-source.tar.gz) are there (ADR-0043);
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
    zip_path = directory / engine_pack_name(version)
    pack = manifest.get("engine_pack")
    if pack is None:
        if zip_path.is_file():
            raise ManifestError(f"{zip_path.name} is here but latest.json has no engine_pack")
        if release:
            raise ManifestError(f"missing {zip_path.name}: a release has the engine pack (ADR-0043)")
    else:
        if not zip_path.is_file():
            raise ManifestError(f"latest.json names {zip_path.name}, which is missing")
        if zip_path.stat().st_size != pack["size"] or sha256(zip_path) != pack["sha256"]:
            raise ManifestError(f"{zip_path.name} does not match latest.json's engine_pack size and SHA-256")
        if repository is not None and pack["url"] != release_url(repository, version, zip_path.name):
            raise ManifestError(f"latest.json's engine_pack.url is {pack['url']}")
        report.append(f"{zip_path.name}: matches latest.json's engine_pack ({pack['size']} bytes)")
    sources = sorted(p.name for p in directory.iterdir() if p.is_file() and OCCT_SOURCE.fullmatch(p.name))
    if release and len(sources) != 1:
        raise ManifestError(f"a release has exactly one occt-<version>-source.tar.gz, Open CASCADE's source "
                            f"(ADR-0043); found {sources or 'none'}")
    if sources:
        report.append(f"{', '.join(sources)}: Open CASCADE's source is here")
    names = verify_sums(directory)
    report.append(f"SHA256SUMS: {len(names)} files match")
    return report
