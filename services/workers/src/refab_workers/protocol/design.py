"""Checking a design document: the parse and schema stages.

``docs/specs/design-document.md``, "Checking and refusal". The models in
``models.py`` are generated from the Rust types (``just schema``); this module
adds what a pydantic model alone does not do, so a document is accepted here
exactly when the spec's JSON Schema accepts it:

- the parse stage: at most 256 KiB, UTF-8, JSON without ``NaN`` or lone
  surrogates, an object, no duplicate key, nested at most 64 deep;
- ``schema_version``: a number other than 1 is ``unsupported_version``;
- strict types (no ``"12"`` for 12), and ``null`` nowhere (no field of the
  schema accepts it); ``2.0`` is the integer 2, as in JSON Schema;
- the two rules the models cannot hold: a selector has at least one filter,
  and a split gives ``planes`` exactly when its mode is ``planes``.

Nothing in a document is evaluated: arithmetic is a JSON tree. The semantic
checks (stage 3) and the kernel's (stage 4) are the CAD worker's (P1-08).
"""

from __future__ import annotations

import json
import math
from typing import Any

from pydantic import BaseModel, ValidationError

from . import models
from .models import DesignDocument, DesignError, DesignErrorCode, DesignInvalid

MAX_DOCUMENT_BYTES = 256 * 1024
"""The largest document, as UTF-8 JSON."""

MAX_DEPTH = 64
"""The deepest nesting of arrays and objects (the document itself is 1)."""

MAX_ERRORS = 20
"""At most this many errors are reported from the stage that failed."""


class DesignDocumentInvalid(ValueError):
    """A design document was refused; ``errors`` says why and where."""

    def __init__(self, errors: list[DesignError]) -> None:
        self.errors = errors
        super().__init__(
            "design document refused; "
            + "; ".join(f"{e.code.value} at {e.path!r}: {e.message}" for e in errors)
        )

    @property
    def detail(self) -> DesignInvalid:
        """As the ``detail`` of a worker's ``design_invalid`` error."""
        return DesignInvalid(errors=self.errors)


def _error(code: DesignErrorCode, path: str, message: str, feature_id: str | None = None) -> DesignError:
    return DesignError(code=code, path=path, message=message, feature_id=feature_id)


def _refuse(code: DesignErrorCode, path: str, message: str) -> DesignDocumentInvalid:
    return DesignDocumentInvalid([_error(code, path, message)])


def _escape(segment: str | int) -> str:
    return str(segment).replace("~", "~0").replace("/", "~1")


def _pointer(path: list[str | int]) -> str:
    return "".join(f"/{_escape(s)}" for s in path)


class _Duplicates(dict[str, Any]):
    """An object that repeated a key: its pairs, in order, and where."""

    def __init__(self, pairs: list[tuple[str, Any]], index: int) -> None:
        super().__init__(pairs)
        self.pairs = pairs
        self.index = index


def _object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    seen: set[str] = set()
    for index, (key, _) in enumerate(pairs):
        if key in seen:
            return _Duplicates(pairs, index)
        seen.add(key)
    return dict(pairs)


def _no_constant(name: str) -> Any:
    raise ValueError(f"{name} is not JSON")


def _has_surrogate(text: str) -> bool:
    return any("\ud800" <= c <= "\udfff" for c in text)


SCHEMA_INVALID = DesignErrorCode.schema_invalid


def _walk(value: Any, path: list[str | int]) -> None:
    """Refuses, in document order, a duplicate key, nesting deeper than
    ``MAX_DEPTH``, a lone surrogate and a number JSON cannot hold."""
    if isinstance(value, (dict, list)) and len(path) >= MAX_DEPTH:
        raise _refuse(SCHEMA_INVALID, _pointer(path), "The document is nested too deeply.")
    if isinstance(value, _Duplicates):
        for index, (key, child) in enumerate(value.pairs):
            if index == value.index:
                raise _refuse(SCHEMA_INVALID, _pointer(path), "This object repeats a key.")
            _walk_key(key)
            _walk(child, [*path, key])
    elif isinstance(value, dict):
        for key, child in value.items():
            _walk_key(key)
            _walk(child, [*path, key])
    elif isinstance(value, list):
        for index, child in enumerate(value):
            _walk(child, [*path, index])
    elif isinstance(value, str):
        _walk_key(value)
    elif isinstance(value, float) and not math.isfinite(value):
        raise _refuse(SCHEMA_INVALID, "", "The document is not valid JSON.")


def _walk_key(text: str) -> None:
    if _has_surrogate(text):
        raise _refuse(SCHEMA_INVALID, "", "The document is not valid JSON.")


def _find_null(value: Any, path: list[str | int]) -> str | None:
    if value is None:
        return _pointer(path)
    children = value.items() if isinstance(value, dict) else enumerate(value) if isinstance(value, list) else ()
    for key, child in children:
        found = _find_null(child, [*path, key])
        if found is not None:
            return found
    return None


def _whole_numbers(value: Any) -> Any:
    """``2.0`` as ``2``: JSON Schema's ``integer`` accepts it, and a whole
    number is the same value for a ``number`` field."""
    if isinstance(value, float) and value.is_integer():
        return int(value)
    if isinstance(value, dict):
        return {k: _whole_numbers(v) for k, v in value.items()}
    if isinstance(value, list):
        return [_whole_numbers(v) for v in value]
    return value


def parse_design_document(data: bytes | str) -> DesignDocument:
    """Parses and checks a design document (parse and schema stages).

    Raises ``DesignDocumentInvalid`` with the errors of the stage that failed:
    ``limit_exceeded`` for a document over 256 KiB, ``unsupported_version``
    for a ``schema_version`` other than 1, else ``schema_invalid``, each with
    its JSON Pointer.
    """
    raw = data.encode("utf-8", "surrogatepass") if isinstance(data, str) else bytes(data)
    if len(raw) > MAX_DOCUMENT_BYTES:
        raise _refuse(DesignErrorCode.limit_exceeded, "", "The document is larger than 256 KiB.")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise _refuse(SCHEMA_INVALID, "", "The document is not valid UTF-8.") from None
    try:
        document = json.loads(text, object_pairs_hook=_object, parse_constant=_no_constant)
    except (ValueError, RecursionError):
        raise _refuse(SCHEMA_INVALID, "", "The document is not valid JSON.") from None
    _walk(document, [])
    if not isinstance(document, dict):
        raise _refuse(SCHEMA_INVALID, "", "The document must be a JSON object.")

    version = document.get("schema_version")
    if isinstance(version, (int, float)) and not isinstance(version, bool) and version != 1:
        raise _refuse(
            DesignErrorCode.unsupported_version,
            "/schema_version",
            "This schema version is not supported; use schema_version 1.",
        )

    null = _find_null(document, [])
    if null is not None:
        raise _refuse(SCHEMA_INVALID, null, "The value has the wrong type.")
    document = _whole_numbers(document)
    try:
        parsed = DesignDocument.model_validate_json(json.dumps(document), strict=True)
    except ValidationError as e:
        raise DesignDocumentInvalid(_schema_errors(e, document)) from None
    _check_rules(document)
    return parsed


def _check_rules(document: dict[str, Any]) -> None:
    """The schema's ``minProperties`` and ``if``/``then``/``else``."""
    for index, feature in enumerate(document["features"]):
        for selector in ("edges", "open_faces"):
            if selector in feature and not feature[selector]:
                raise DesignDocumentInvalid(
                    [
                        _error(
                            SCHEMA_INVALID,
                            f"/features/{index}/{selector}",
                            "The value must have at least one filter.",
                            feature.get("id"),
                        )
                    ]
                )
    split = document.get("split")
    if split is not None and ("planes" in split) != (split["mode"] == "planes"):
        raise _refuse(SCHEMA_INVALID, "/split", "The value must give planes exactly when mode is planes.")


# ----------------------------------------------------------- schema errors

_MESSAGES = {
    "extra_forbidden": "This field is not allowed here.",
    "literal_error": "The value is not one of the allowed values.",
    "enum": "The value is not one of the allowed values.",
    "string_pattern_mismatch": "The value does not have the required form.",
    "string_too_short": "The text is too short.",
    "string_too_long": "The text is too long.",
    "too_short": "The list or object has too few items.",
    "too_long": "The list or object has too many items.",
    "greater_than_equal": "The value is below its minimum.",
    "less_than_equal": "The value is above its maximum.",
    "int_from_float": "The value must be a whole number.",
}


def _tag_matches(model_name: str, node: Any) -> bool:
    """Whether a union member of a tagged union is the one ``node`` names by
    its ``type`` or ``shape`` (errors of the other members are noise)."""
    model = getattr(models, model_name, None)
    if not (isinstance(model, type) and issubclass(model, BaseModel)) or not isinstance(node, dict):
        return True
    for tag in ("type", "shape"):
        field = model.model_fields.get(tag)
        if field is not None:
            allowed = getattr(field.annotation, "__args__", ())
            return node.get(tag) in allowed
    return True


def _locate(loc: tuple[str | int, ...], document: Any) -> tuple[list[str | int], bool]:
    """The document path of a pydantic error location, skipping the
    segments that name types, not fields; and whether the error belongs to
    the union member the document chose."""
    path: list[str | int] = []
    node = document
    for segment in loc:
        if isinstance(node, dict) and isinstance(segment, str) and segment in node:
            node = node[segment]
            path.append(segment)
        elif isinstance(node, list) and isinstance(segment, int) and 0 <= segment < len(node):
            node = node[segment]
            path.append(segment)
        elif isinstance(segment, str) and not _tag_matches(segment, node):
            return path, False
        elif isinstance(segment, str) and segment == loc[-1] and isinstance(node, dict):
            # A field the document lacks: the error is about the object.
            break
    return path, True


def _schema_errors(error: ValidationError, document: dict[str, Any]) -> list[DesignError]:
    found: list[DesignError] = []
    seen: set[str] = set()
    fallback: DesignError | None = None
    for detail in error.errors():
        loc = tuple(detail["loc"])
        path, chosen = _locate(loc, document)
        kind = detail["type"]
        if kind == "missing":
            message = f"The required field `{loc[-1]}` is missing."
        elif kind.endswith("_type") or kind in ("model_attributes_type", "dict_type", "list_type"):
            message = "The value has the wrong type."
        else:
            message = _MESSAGES.get(kind, "The value does not match the schema.")
        feature_id = None
        if len(path) >= 2 and path[0] == "features":
            candidate = document["features"][path[1]].get("id")
            try:
                feature_id = models.DesignName.model_validate(candidate, strict=True).root
            except ValidationError:
                feature_id = None
        pointer = _pointer(path)
        entry = _error(SCHEMA_INVALID, pointer, message, feature_id)
        if not chosen:
            # The object names no member (an unknown type): keep one error at it.
            if fallback is None:
                fallback = _error(
                    SCHEMA_INVALID, pointer, "The value is not one of the allowed values.", feature_id
                )
            continue
        if pointer in seen:
            continue
        seen.add(pointer)
        found.append(entry)
        if len(found) == MAX_ERRORS:
            break
    if not found:
        found.append(fallback or _error(SCHEMA_INVALID, "", "The document does not match the schema."))
    return found
