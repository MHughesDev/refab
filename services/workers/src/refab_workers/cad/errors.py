"""Errors of a design document, as ``design-document.md``, "Checking and refusal", gives them.

Each error is ``{code, path, feature_id?, message}``. ``path`` is a JSON
Pointer into the document; ``message`` is one plain sentence that never
echoes text from the document.
"""

from __future__ import annotations

from ..protocol.models import DesignError, DesignErrorCode

MAX_ERRORS = 20
"""At most this many errors are reported from the stage that failed."""

Code = DesignErrorCode


def pointer(path: tuple[str | int, ...] | list[str | int]) -> str:
    return "".join("/" + str(s).replace("~", "~0").replace("/", "~1") for s in path)


def error(code: Code, path: tuple[str | int, ...] | list[str | int], message: str,
          feature_id: str | None = None) -> DesignError:
    return DesignError(code=code, path=pointer(path), message=message, feature_id=feature_id)


class KernelError(Exception):
    """A document the kernel could not build (stage 4): one error, with its feature."""

    def __init__(self, code: Code, path: tuple[str | int, ...] | list[str | int], message: str,
                 feature_id: str | None = None) -> None:
        super().__init__(message)
        self.error = error(code, path, message, feature_id)
