"""Keep standard output for protocol lines only.

``docs/specs/worker-protocol.md``, "Framing": the worker writes nothing but
protocol lines to standard output, so anything a library prints goes to
standard error. ``take_stdout`` runs before any library is imported: it keeps
a private copy of the real standard output for the protocol and points file
descriptor 1 (and ``sys.stdout``) at standard error, so even a C library that
writes to descriptor 1 lands in the log.

Standard library only: it runs before anything else is imported.
"""

from __future__ import annotations

import io
import os
import sys


def take_stdout() -> io.RawIOBase:
    """The real standard output, as an unbuffered binary file for protocol
    lines; descriptor 1 and ``sys.stdout`` go to standard error from now on."""
    sys.stdout.flush()
    fd = os.dup(1)
    os.dup2(2, 1)
    if sys.platform == "win32":
        import msvcrt

        msvcrt.setmode(fd, os.O_BINARY)  # no \r before \n (a reader ignores one anyway)
    sys.stdout = sys.stderr
    return os.fdopen(fd, "wb", buffering=0)
