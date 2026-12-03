"""The audit hook (``refab_workers.sandbox``): a socket, a write outside the
run folder and a process are refused (``worker-protocol.md``, "No network").

An audit hook cannot be removed, so each case runs in its own interpreter.
"""

from __future__ import annotations

import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

PRELUDE = """
import os, socket, subprocess, sys
from pathlib import Path
from refab_workers import sandbox
run = Path(sys.argv[1])
fence = sandbox.install(run)
def refused(f):
    try:
        f()
    except PermissionError as e:
        assert "refab worker" in str(e), e
        return
    raise SystemExit("NOT REFUSED")
"""


def check(run: Path, body: str) -> None:
    script = PRELUDE + textwrap.dedent(body)
    res = subprocess.run([sys.executable, "-I", "-B", "-c", script, str(run)], capture_output=True, text=True, timeout=60)
    assert res.returncode == 0, res.stdout + res.stderr


@pytest.fixture
def run(tmp_path: Path) -> Path:
    folder = tmp_path / "run"
    for sub in ("in", "out", "tmp"):
        (folder / sub).mkdir(parents=True)
    (folder / "in/document.json").write_text("{}")
    return folder


def test_sockets_are_refused(run: Path) -> None:
    check(run, """
        refused(lambda: socket.create_connection(("127.0.0.1", 9), timeout=2))
        refused(lambda: socket.create_connection(("192.0.2.10", 80), timeout=2))
        refused(lambda: socket.getaddrinfo("example.com", 443))
        refused(lambda: socket.gethostbyname("example.com"))
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        refused(lambda: s.bind(("127.0.0.1", 0)))
        refused(lambda: s.sendto(b"x", ("127.0.0.1", 9)))
    """)


def test_writes_outside_out_and_tmp_are_refused(run: Path, tmp_path: Path) -> None:
    check(run, f"""
        outside = {str(tmp_path / "outside.txt")!r}
        refused(lambda: open(outside, "w"))
        refused(lambda: open(outside, "ab"))
        refused(lambda: os.open(outside, os.O_WRONLY | os.O_CREAT))
        refused(lambda: open(run / "in/document.json", "r+"))
        refused(lambda: open(run / "run.json", "x"))
        refused(lambda: open(run / "out/../in/x", "w"))
        refused(lambda: os.remove(run / "in/document.json"))
        refused(lambda: os.rename(run / "in/document.json", run / "out/d.json"))
        refused(lambda: os.mkdir(run / "in/new"))
        open(run / "out/part.stl", "wb").write(b"solid")
        open(run / "tmp/scratch", "w").write("x")
        os.mkdir(run / "tmp/sub")
        os.rename(run / "tmp/scratch", run / "out/scratch")
        assert open(run / "in/document.json").read() == "{{}}"
        import shutil; shutil.copyfile(run / "in/document.json", run / "out/copy.json")
    """)


def test_a_link_out_of_out_is_refused(run: Path, tmp_path: Path) -> None:
    (run / "out/escape").symlink_to(tmp_path)
    check(run, """
        refused(lambda: open(run / "out/escape/x.txt", "w"))
    """)


def test_processes_are_refused_except_the_engine_packs(run: Path, tmp_path: Path) -> None:
    programs = tmp_path / "engine/bin"
    programs.mkdir(parents=True)
    tool = programs / "tool"
    tool.write_text("#!/bin/sh\nexit 0\n")
    tool.chmod(0o755)
    check(run, f"""
        refused(lambda: subprocess.run([sys.executable, "-c", "pass"]))
        refused(lambda: os.system("true"))
        refused(lambda: subprocess.run([{str(tool)!r}]))
        fence.allow_programs_under(Path({str(programs)!r}))
        refused(lambda: subprocess.run([sys.executable, "-c", "pass"]))
        refused(lambda: subprocess.run(["tool"]))  # only an absolute path
        if sys.platform != "win32":
            assert subprocess.run([{str(tool)!r}]).returncode == 0
    """)


def test_install_once_only(run: Path) -> None:
    check(run, """
        try:
            sandbox.install(run)
        except RuntimeError:
            pass
        else:
            raise SystemExit("installed twice")
    """)
