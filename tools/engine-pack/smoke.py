#!/usr/bin/env python3
"""Run the engine pack's programs from the pack itself (Windows, CI).

    python smoke.py <pack folder>

P1-15. Every program is started once with `--help` from <pack>/bin, with PATH
reduced to Windows' own folders, so a DLL missing from the pack fails here
(Windows' loader exits with STATUS_DLL_NOT_FOUND and the like). Then
aliceVision_hardwareResources runs for real and must exit 0 (with an option:
AliceVision's command line prints its help and fails when given no argument at all): on a runner with no
GPU it reports no CUDA device and the system memory.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

# NTSTATUS codes the Windows loader returns when a program cannot start.
LOADER_ERRORS = {
    0xC0000135: "STATUS_DLL_NOT_FOUND",
    0xC0000139: "STATUS_ENTRYPOINT_NOT_FOUND",
    0xC000007B: "STATUS_INVALID_IMAGE_FORMAT",
    0xC0000142: "STATUS_DLL_INIT_FAILED",
    0xC0000005: "STATUS_ACCESS_VIOLATION",
    0xC0000409: "STATUS_STACK_BUFFER_OVERRUN",
}


def classify(returncode: int) -> str | None:
    """None when the program started and ran its command-line parser."""
    code = returncode & 0xFFFFFFFF
    if code in LOADER_ERRORS:
        return LOADER_ERRORS[code]
    if code in (0, 1):  # --help prints and exits 0 or 1 depending on the program
        return None
    return f"exit code {code:#x}"


def clean_env(pack: Path) -> dict:
    env = dict(os.environ)
    root = env.get("SystemRoot", r"C:\Windows")
    env["PATH"] = os.pathsep.join([str(pack / "bin"), rf"{root}\System32", root])
    env["ALICEVISION_ROOT"] = str(pack)
    return env


def main(argv: list[str]) -> int:
    pack = Path(argv[0]).resolve()
    manifest = json.loads((pack / "manifest.json").read_text(encoding="utf-8"))
    env = clean_env(pack)
    failed = []
    for exe in manifest["programs"]:
        r = subprocess.run([str(pack / "bin" / exe), "--help"], env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        why = classify(r.returncode)
        print(f"{exe} --help: {'OK' if why is None else why}")
        if why:
            failed.append(f"{exe}: {why}\n{r.stdout[-2000:]}{r.stderr[-2000:]}")
    probe = pack / "bin" / "aliceVision_hardwareResources.exe"
    r = subprocess.run([str(probe), "--verboseLevel", "info"], env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=300)
    print("aliceVision_hardwareResources:")
    print(r.stdout)
    print(r.stderr, file=sys.stderr)
    if r.returncode != 0:
        failed.append(f"aliceVision_hardwareResources exited {r.returncode & 0xFFFFFFFF:#x}")
    for f in failed:
        print(f"smoke: FAIL {f}", file=sys.stderr)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
