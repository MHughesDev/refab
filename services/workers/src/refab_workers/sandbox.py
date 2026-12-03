"""The worker's audit hook: a second fence, not the sandbox.

``docs/specs/worker-protocol.md``, "No network" and "Files". At start the
worker installs a Python audit hook (PEP 578) that refuses:

- every socket ``connect``, ``bind``, name lookup (``getaddrinfo`` and the
  ``gethostby*`` family) and ``sendto``/``sendmsg``;
- every process it starts, except the engine pack's programs (allowed once
  the ``run`` message names the pack: ``allow_programs_under``);
- every file it opens or changes for writing outside the run folder's
  ``out/`` and ``tmp/`` (reading is not limited here).

A refused operation raises ``PermissionError``. An audit hook cannot be
removed once added, so nothing later in the process can undo this. The real
fences are the host's: the job object, the firewall rules and the folder
the worker runs in. Standard library only.
"""

from __future__ import annotations

import os
import sys
import threading
from collections.abc import Iterable
from pathlib import Path

NETWORK_EVENTS = frozenset(
    {
        "socket.connect",
        "socket.bind",
        "socket.getaddrinfo",
        "socket.gethostbyname",
        "socket.gethostbyaddr",
        "socket.getnameinfo",
        "socket.sendto",
        "socket.sendmsg",
    }
)
"""Every socket operation that reaches or names another host."""

PROCESS_EVENTS = frozenset(
    {
        "os.system",
        "os.exec",
        "os.posix_spawn",
        "os.spawn",
        "os.startfile",
        "os.fork",
        "os.forkpty",
        "pty.spawn",
    }
)
"""Ways to start a process other than ``subprocess.Popen``: always refused."""

# Events that change files, and which of their arguments name a path they
# change (a source that is only read, as in a copy, is not checked).
_CHANGES = {
    "os.remove": (0,), "os.rmdir": (0,), "os.mkdir": (0,), "os.truncate": (0,), "os.chmod": (0,),
    "os.chown": (0,), "os.utime": (0,), "os.chflags": (0,), "os.setxattr": (0,), "os.removexattr": (0,),
    "shutil.rmtree": (0,), "os.rename": (0, 1), "shutil.move": (0, 1), "os.link": (1,), "os.symlink": (1,),
    "shutil.copyfile": (1,), "shutil.copymode": (1,), "shutil.copystat": (1,),
}

_WRITE_FLAGS = os.O_WRONLY | os.O_RDWR | os.O_APPEND | os.O_CREAT | os.O_TRUNC


class Fence:
    """What the hook allows. One per process (``install``)."""

    def __init__(self, write_roots: Iterable[Path]) -> None:
        self.write_roots = [_real(Path(p)) for p in write_roots]
        self.program_roots: list[str] = []
        self._local = threading.local()

    # ------------------------------------------------------------ policy

    def allow_programs_under(self, folder: Path) -> None:
        """Programs under ``folder`` (the engine pack's programs folder) may
        be started. Called once the ``run`` message names the pack."""
        self.program_roots.append(_real(folder))

    def may_write(self, path: object) -> bool:
        if isinstance(path, int):
            return True  # an open descriptor: already checked when it was opened
        try:
            real = _real(Path(os.fsdecode(path)))  # type: ignore[arg-type]
        except (TypeError, ValueError):
            return False
        return any(_inside(real, root) for root in self.write_roots)

    def may_start(self, program: object) -> bool:
        if not self.program_roots or program is None:
            return False
        try:
            text = os.fsdecode(program)  # type: ignore[arg-type]
        except TypeError:
            return False
        if not os.path.isabs(text):
            return False
        real = _real(Path(text))
        return any(_inside(real, root) for root in self.program_roots)

    # ------------------------------------------------------------ the hook

    def hook(self, event: str, args: tuple) -> None:
        if getattr(self._local, "busy", False):
            return
        self._local.busy = True
        try:
            self._check(event, args)
        finally:
            self._local.busy = False

    def _check(self, event: str, args: tuple) -> None:
        if event in NETWORK_EVENTS:
            raise PermissionError(f"refab worker: the network is blocked ({event})")
        if event == "open":
            path, mode, flags = (tuple(args) + (None, None, 0))[:3]
            if _writes(mode, flags) and not self.may_write(path):
                raise PermissionError("refab worker: writing outside the run folder's out/ and tmp/ is blocked")
            return
        if event in _CHANGES:
            if not all(self.may_write(args[i]) for i in _CHANGES[event] if i < len(args)):
                raise PermissionError("refab worker: changing files outside the run folder's out/ and tmp/ is blocked")
            return
        if event == "subprocess.Popen":
            executable, popen_args = args[0], args[1]
            program = executable if executable is not None else _first_arg(popen_args)
            if not self.may_start(program):
                raise PermissionError("refab worker: starting a process is blocked (only the engine pack's programs)")
            self._local.popen_ok = True
            return
        if event == "_winapi.CreateProcess":
            # Windows: subprocess.Popen raises its own event first; anything
            # else creating a process is refused.
            if not getattr(self._local, "popen_ok", False):
                raise PermissionError("refab worker: starting a process is blocked")
            self._local.popen_ok = False
            return
        if event in PROCESS_EVENTS:
            raise PermissionError(f"refab worker: starting a process is blocked ({event})")


def _writes(mode: object, flags: object) -> bool:
    if isinstance(mode, str) and any(c in mode for c in "wax+"):
        return True
    return isinstance(flags, int) and bool(flags & _WRITE_FLAGS)


def _first_arg(args: object) -> object:
    if isinstance(args, (str, bytes, os.PathLike)):
        text = os.fsdecode(args)
        if text.startswith('"'):
            return text[1:].split('"', 1)[0]
        return text.split(" ", 1)[0]
    if isinstance(args, (list, tuple)) and args:
        return args[0]
    return None


def _real(path: Path) -> str:
    return os.path.normcase(os.path.realpath(os.path.abspath(path)))


def _inside(path: str, root: str) -> bool:
    try:
        return os.path.commonpath([path, root]) == root
    except ValueError:  # another drive
        return False


_installed: Fence | None = None


def install(run_dir: Path) -> Fence:
    """Adds the hook for this process: writes only under ``run_dir/out`` and
    ``run_dir/tmp``, no network, no process. Once only."""
    global _installed
    if _installed is not None:
        raise RuntimeError("the audit hook is already installed")
    fence = Fence([run_dir / "out", run_dir / "tmp"])
    sys.addaudithook(fence.hook)
    _installed = fence
    return fence
