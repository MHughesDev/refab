"""``python -I -B -X utf8 -m refab_workers``: one worker run.

Standard output is taken for protocol lines before anything else is
imported (``_stdio``); then the protocol loop runs in the working folder,
the attempt's run folder (``runtime``).
"""

import os
import sys

from refab_workers._stdio import take_stdout

_protocol_out = take_stdout()


def _main() -> int:
    import logging
    from pathlib import Path

    logging.basicConfig(stream=sys.stderr, level=logging.INFO, format="%(asctime)s %(levelname)s %(message)s")
    from refab_workers.runtime import main

    return main(_protocol_out, sys.stdin.buffer, Path(os.getcwd()))


if __name__ == "__main__":
    code = _main()
    sys.stderr.flush()
    # Daemon threads (a task that ignored its cancel, the stdin reader) must
    # not hold the process: the last message is already written.
    os._exit(code)
