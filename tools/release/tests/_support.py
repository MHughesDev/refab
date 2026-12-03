"""Shared test helpers: puts tools/release on the import path.

The fixtures are public test material made with the real `tauri signer`
(@tauri-apps/cli 2.12.5) and a throwaway key whose private half was never
kept:
- updater-test.pub: the throwaway public key, as tauri.conf.json holds one;
- Refab_0.1.0_x64-setup.exe: a few bytes standing in for the installer;
- Refab_0.1.0_x64-setup.exe.sig: `tauri signer sign --app-version 0.1.0` of it;
- other-test.pub: a second throwaway public key (the wrong key).
"""

from __future__ import annotations

import sys
from pathlib import Path

RELEASE = Path(__file__).resolve().parents[1]
ROOT = RELEASE.parents[1]
FIXTURES = Path(__file__).resolve().parent / "fixtures"
INSTALLER = "Refab_0.1.0_x64-setup.exe"

if str(RELEASE) not in sys.path:
    sys.path.insert(0, str(RELEASE))
