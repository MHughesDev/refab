"""The updater settings in apps/bridge/src-tauri/tauri.conf.json.

- `plugins.updater.pubkey`: the updater public key. Until the owner makes the
  key (owner-setup item 5) it is PLACEHOLDER, and a release refuses to run.
- `plugins.updater.endpoints`: the one latest.json URL.
- `bundle.createUpdaterArtifacts` stays false: the release workflow signs the
  installer in its own step (`tauri signer sign`), so the key is never in the
  build's environment (docs/specs/releases.md, step 3).
"""

from __future__ import annotations

import json
import re

import minisign

PLACEHOLDER = "REFAB_UPDATER_PUBKEY_PLACEHOLDER"
ENDPOINT = re.compile(r"^https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/releases/latest/download/latest\.json$")


class ConfigError(Exception):
    pass


def updater(conf: dict) -> dict:
    up = conf.get("plugins", {}).get("updater")
    if not isinstance(up, dict):
        raise ConfigError("tauri.conf.json: no plugins.updater")
    return up


def check(conf_text: str, release: bool) -> str:
    """Check the updater settings; returns the public key text.

    For a release (`release=True`) the key must be a real minisign key, not
    the placeholder.
    """
    conf = json.loads(conf_text)
    if conf.get("bundle", {}).get("createUpdaterArtifacts") is not False:
        raise ConfigError(
            "tauri.conf.json: bundle.createUpdaterArtifacts must be false; "
            "the release workflow signs the installer in its own step"
        )
    up = updater(conf)
    endpoints = up.get("endpoints")
    if not isinstance(endpoints, list) or len(endpoints) != 1 or not ENDPOINT.match(str(endpoints[0])):
        raise ConfigError(
            "tauri.conf.json: plugins.updater.endpoints must be the one "
            "https://github.com/<owner>/<repo>/releases/latest/download/latest.json"
        )
    if up.get("windows", {}).get("installMode") != "passive":
        raise ConfigError("tauri.conf.json: plugins.updater.windows.installMode must be passive")
    pubkey = up.get("pubkey")
    if not isinstance(pubkey, str):
        raise ConfigError("tauri.conf.json: plugins.updater.pubkey must be a string")
    if pubkey == PLACEHOLDER:
        if release:
            raise ConfigError(
                "tauri.conf.json: plugins.updater.pubkey is still the placeholder. "
                "Put the updater public key there first (owner-setup item 5)."
            )
        return pubkey
    try:
        minisign.parse_public_key(pubkey)
    except minisign.SignatureError as e:
        raise ConfigError(f"tauri.conf.json: plugins.updater.pubkey: {e}") from e
    return pubkey
