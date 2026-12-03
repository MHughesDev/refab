"""Refab Python workers (ADR-0014, ADR-0031).

Photogrammetry, mesh cleanup and CAD, run by the server one task per process
through the worker protocol (docs/specs/worker-protocol.md):
``python -I -B -X utf8 -m refab_workers`` in the attempt's run folder.

- ``runtime``: the protocol loop (hello, run, progress, result or error, cancel);
- ``tasks``: the command for each task, and which this build holds;
- ``sandbox``: the audit hook (no network, no process, writes only in out/ and tmp/);
- ``noop``: ``noop.echo``, the test task;
- ``protocol``: the generated message models and the framing.

Standard library only here: ``__main__`` takes standard output before any
library is imported.
"""

__version__ = "0.0.0"
