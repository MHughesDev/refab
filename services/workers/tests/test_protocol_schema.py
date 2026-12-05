"""The pydantic models equal the JSON Schema exported from Rust.

``models.py`` is generated from ``packages/protocol/schema/protocol.schema.json``
(``just schema``). These tests compare the JSON Schema pydantic derives from
the models with the one Rust exported, for every worker protocol message and
task type and for the design document, after normalising what differs only
in form (see ``normalize``). They also check that the Rust export of the
design document equals the spec's JSON Schema (as the Rust tests do).
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from pydantic import BaseModel

from refab_workers.protocol import models

ROOT = Path(__file__).resolve().parents[3]
BUNDLE = json.loads((ROOT / "packages/protocol/schema/protocol.schema.json").read_text("utf-8"))
DESIGN_EXPORT = json.loads((ROOT / "packages/protocol/schema/design-document.schema.json").read_text("utf-8"))
DESIGN_SPEC = (ROOT / "docs/specs/design-document.md").read_text("utf-8")


def spec_fence(text: str, heading: str) -> str:
    """The first ```json fence after ``heading``."""
    rest = text[text.index(heading) :]
    start = rest.index("```json\n") + len("```json\n")
    return rest[start : rest.index("\n```", start)]


SPEC_SCHEMA = json.loads(spec_fence(DESIGN_SPEC, "## JSON Schema"))

ANNOTATIONS = {"$schema", "$id", "title", "description", "default", "examples", "format"}
RECURSIVE = "Value"


def _canonical_name(ref: str) -> str:
    name = ref.rsplit("/", 1)[-1]
    return name.removeprefix("Design") if name.startswith("Design") else name


def _sorted(values: list[Any]) -> list[Any]:
    return sorted(values, key=lambda v: json.dumps(v, sort_keys=True))


def _number(value: Any) -> Any:
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, list):
        return [_number(v) for v in value]
    if isinstance(value, dict):
        return {k: _number(v) for k, v in value.items()}
    return value


def _is_null(schema: Any) -> bool:
    return schema == {"type": "null"}


def _merge(base: dict[str, Any], extra: dict[str, Any]) -> dict[str, Any]:
    """``allOf: [base]`` beside ``extra`` keywords, as one object schema."""
    out = dict(base)
    for key, value in extra.items():
        if key == "properties":
            out["properties"] = {**out.get("properties", {}), **value}
        elif key == "required":
            out["required"] = _sorted(list({json.dumps(v): v for v in [*out.get("required", []), *value]}.values()))
        elif key in out and out[key] != value:
            raise AssertionError(f"cannot merge {key}: {out[key]} != {value}")
        else:
            out[key] = value
    return out


def normalize(node: Any, defs: dict[str, Any]) -> Any:
    """The schema in a canonical form, so two schemas that accept the same
    documents by the same rules compare equal:

    - every ``$ref`` inlined, except to ``Value`` (recursive), whatever the
      definition is called (``Design`` prefixes dropped);
    - annotations dropped (titles, descriptions, defaults, formats);
    - ``allOf`` of one schema merged with the keywords beside it;
    - ``oneOf`` read as ``anyOf`` (every union here has disjoint members:
      different types, or different tags);
    - ``null`` dropped from unions and type lists: pydantic writes an
      optional field as nullable. The design document accepts ``null``
      nowhere and ``parse_design_document`` refuses it anywhere; in the
      messages both sides accept it;
    - a union of constants as one ``enum``, an ``enum`` of one value as
      ``const``, and ``type`` dropped beside
      ``const`` or ``enum``; ``type: string`` dropped from ``propertyNames``;
    - ``required`` and ``enum`` sorted, numbers as floats;
    - one ``patternProperties`` entry and nothing else allowed (pydantic's
      ``dict`` with a constrained key, which refuses any other key) as
      ``propertyNames`` with that pattern and ``additionalProperties``.
    """
    if isinstance(node, list):
        return [normalize(v, defs) for v in node]
    if not isinstance(node, dict):
        return _number(node)
    if "$ref" in node:
        name = node["$ref"].rsplit("/", 1)[-1]
        if _canonical_name(name) == RECURSIVE:
            return {"$ref": RECURSIVE}
        return normalize(defs[name], defs)
    node = {k: v for k, v in node.items() if k not in ANNOTATIONS and k not in ("$defs", "definitions")}
    if "allOf" in node and len(node["allOf"]) == 1:
        base = normalize(node.pop("allOf")[0], defs)
        return _merge(base, normalize(node, defs)) if node else base
    patterns = node.get("patternProperties")
    if isinstance(patterns, dict) and len(patterns) == 1 and "additionalProperties" not in node:
        node = {k: v for k, v in node.items() if k != "patternProperties"}
        [(pattern, values)] = patterns.items()
        node["propertyNames"] = {"pattern": pattern}
        node["additionalProperties"] = values
    out: dict[str, Any] = {}
    for key, value in node.items():
        if key == "properties":
            out[key] = {k: normalize(v, defs) for k, v in value.items()}
        elif key in ("items", "additionalProperties", "propertyNames", "if", "then", "else", "not"):
            out[key] = normalize(value, defs)
        elif key in ("oneOf", "anyOf"):
            members = [normalize(v, defs) for v in value if not _is_null(v)]
            out["anyOf"] = members
        elif key in ("required", "enum"):
            out[key] = _sorted(_number(value))
        elif key == "type" and isinstance(value, list):
            types = [t for t in value if t != "null"]
            out[key] = types[0] if len(types) == 1 else types
        else:
            out[key] = _number(value)
    if "anyOf" in out and len(out["anyOf"]) == 1:
        rest = {k: v for k, v in out.items() if k != "anyOf"}
        out = _merge(out["anyOf"][0], rest) if rest else out["anyOf"][0]
    if "anyOf" in out and all(isinstance(m, dict) and set(m) <= {"const"} and m for m in out["anyOf"]):
        out["enum"] = _sorted([m["const"] for m in out.pop("anyOf")])
    if isinstance(out.get("enum"), list) and len(out["enum"]) == 1:
        out["const"] = out.pop("enum")[0]
    if "const" in out or "enum" in out:
        out.pop("type", None)
    if isinstance(out.get("propertyNames"), dict) and out["propertyNames"].get("type") == "string":
        out["propertyNames"] = {k: v for k, v in out["propertyNames"].items() if k != "type"}
    return out


def canonical(schema: dict[str, Any], root: Any = None) -> tuple[Any, Any]:
    """``root`` (default: the schema itself) and the ``Value`` definition,
    normalised."""
    defs = schema.get("$defs") or schema.get("definitions") or {}
    value = next((d for n, d in defs.items() if _canonical_name(n) == RECURSIVE), None)
    return normalize(schema if root is None else root, defs), (
        normalize(value, defs) if value is not None else None
    )


def pydantic_schema(model: type[BaseModel]) -> dict[str, Any]:
    return model.model_json_schema(mode="validation")


# ------------------------------------------------------------ design document


def test_the_rust_export_equals_the_spec_schema() -> None:
    assert canonical(DESIGN_EXPORT) == canonical(SPEC_SCHEMA)
    for key in ("$schema", "$id", "title"):
        assert DESIGN_EXPORT[key] == SPEC_SCHEMA[key]


def test_the_bundle_holds_the_same_design_document() -> None:
    root = {"$ref": "#/definitions/DesignDocument"}
    assert canonical(BUNDLE, root) == canonical(DESIGN_EXPORT)


# The two rules of the design document's schema that pydantic models cannot
# hold. parse_design_document enforces them (design.py, _check_rules), and the
# shared cases test each: "a fillet of every edge", "a shell of no faces",
# "an auto split with planes", "a planes split without planes".
NOT_IN_THE_MODELS = {"minProperties", "if", "then", "else"}


def _without(node: Any, keys: set[str]) -> Any:
    if isinstance(node, dict):
        return {k: _without(v, keys) for k, v in node.items() if k not in keys}
    if isinstance(node, list):
        return [_without(v, keys) for v in node]
    return node


def test_the_design_document_model_equals_the_export() -> None:
    ours, ours_value = canonical(pydantic_schema(models.DesignDocument))
    export, export_value = canonical(DESIGN_EXPORT)
    assert ours_value == _without(export_value, NOT_IN_THE_MODELS)
    assert ours == _without(export, NOT_IN_THE_MODELS)
    # And nothing else was set aside.
    assert ours != export


# ------------------------------------------------------------ worker protocol

WORKER_TYPES = [
    "WorkerMessage",
    "WorkerHostMessage",
    "WorkerHello",
    "WorkerRun",
    "WorkerCancel",
    "WorkerProgress",
    "WorkerResult",
    "WorkerError",
    "WorkerEchoParams",
    "WorkerReconstructParams",
    "WorkerReconstructData",
    "WorkerMarkers",
    "WorkerCleanScaleParams",
    "WorkerCleanScaleData",
    "WorkerRenderParams",
    "WorkerInspectData",
    "WorkerMeasureParams",
    "WorkerMeasureData",
    "WorkerBuildParams",
    "WorkerBuildData",
    "DesignInvalid",
]


@pytest.mark.parametrize("name", WORKER_TYPES)
def test_each_worker_model_equals_the_export(name: str) -> None:
    model = getattr(models, name)
    root = {"$ref": f"#/definitions/{name}"}
    assert canonical(pydantic_schema(model))[0] == canonical(BUNDLE, root)[0]


def test_every_worker_definition_has_a_model() -> None:
    for name in BUNDLE["definitions"]:
        if name.startswith(("Worker", "Design")):
            assert hasattr(models, name), name


# ------------------------------------------------------------ the normaliser


@pytest.mark.parametrize(
    ("pointer", "replacement"),
    [
        ("/properties/features/maxItems", 201),
        ("/$defs/Name/pattern", "^[a-z]+$"),
        ("/$defs/Split/else", True),
        ("/$defs/EdgeSelector/minProperties", 0),
        ("/$defs/Number/maximum", 10001),
        ("/$defs/Expr/properties/args/maxItems", 3),
    ],
)
def test_normalising_keeps_every_rule(pointer: str, replacement: Any) -> None:
    changed = json.loads(json.dumps(SPEC_SCHEMA))
    *parents, last = pointer.strip("/").split("/")
    node = changed
    for part in parents:
        node = node[part]
    node[last] = replacement
    assert canonical(changed) != canonical(SPEC_SCHEMA)
