"""The design document in Python: ``parse_design_document``.

The cases are shared with the Rust tests
(``packages/protocol/src/design/testdata/cases.json``): each is accepted, or
refused with its code at its path, by both readers. Every case that is a
document is also checked against the spec's JSON Schema, so the two readers
and the schema agree.
"""

from __future__ import annotations

import copy
import json
from pathlib import Path
from typing import Any

import jsonschema
import pytest

from refab_workers.protocol import models
from refab_workers.protocol.design import (
    MAX_DOCUMENT_BYTES,
    DesignDocumentInvalid,
    parse_design_document,
)

ROOT = Path(__file__).resolve().parents[3]
SPEC = (ROOT / "docs/specs/design-document.md").read_text("utf-8")
CASES = json.loads((ROOT / "packages/protocol/src/design/testdata/cases.json").read_text("utf-8"))
EXPORT = json.loads((ROOT / "packages/protocol/schema/design-document.schema.json").read_text("utf-8"))


def spec_fence_text(heading: str) -> str:
    rest = SPEC[SPEC.index(heading) :]
    start = rest.index("```json\n") + len("```json\n")
    return rest[start : rest.index("\n```", start)]


SPEC_SCHEMA = json.loads(spec_fence_text("## JSON Schema"))
EXAMPLES = {"l_bracket": "### L-bracket", "knob": "### Knob"}


def expand(value: Any) -> Any:
    if isinstance(value, dict):
        if set(value) == {"$text"}:
            text, n = value["$text"]
            return text * n
        if set(value) == {"$list"}:
            item, n = value["$list"]
            return [expand(item) for _ in range(n)]
        if set(value) == {"$object"}:
            prefix, n, item = value["$object"]
            return {f"{prefix}{i}": expand(item) for i in range(n)}
        return {k: expand(v) for k, v in value.items()}
    if isinstance(value, list):
        return [expand(v) for v in value]
    return value


def apply(document: Any, op: dict[str, Any]) -> None:
    parent_path, _, last = op["path"].rpartition("/")
    last = last.replace("~1", "/").replace("~0", "~")
    parent = document
    for part in parent_path.split("/")[1:]:
        part = part.replace("~1", "/").replace("~0", "~")
        parent = parent[int(part)] if isinstance(parent, list) else parent[part]
    kind = op["op"]
    if isinstance(parent, dict):
        if kind in ("add", "replace"):
            parent[last] = expand(op["value"])
        elif kind == "remove":
            del parent[last]
        else:
            raise AssertionError(kind)
    elif kind == "add" and last == "-":
        parent.append(expand(op["value"]))
    elif kind == "add":
        parent.insert(int(last), expand(op["value"]))
    elif kind == "replace":
        parent[int(last)] = expand(op["value"])
    elif kind == "remove":
        del parent[int(last)]
    else:
        raise AssertionError(kind)


def base(name: str) -> Any:
    if name in EXAMPLES:
        return json.loads(spec_fence_text(EXAMPLES[name]))
    return copy.deepcopy(CASES["bases"][name])


def build(case: dict[str, Any]) -> tuple[bytes, Any]:
    """The case's bytes, and its document (``None`` for a text case)."""
    if "text" in case:
        return case["text"].encode("utf-8"), None
    document = base(case["base"])
    for op in case["ops"]:
        apply(document, op)
    return json.dumps(document).encode("utf-8"), document


ALL_CASES = CASES["cases"]
IDS = [c["name"] for c in ALL_CASES]
DOCUMENT_CASES = [c for c in ALL_CASES if "text" not in c]


@pytest.mark.parametrize("case", ALL_CASES, ids=IDS)
def test_each_case_is_accepted_or_refused_with_its_code(case: dict[str, Any]) -> None:
    data, _ = build(case)
    expect = case["expect"]
    if expect is None:
        parse_design_document(data)
        return
    with pytest.raises(DesignDocumentInvalid) as refused:
        parse_design_document(data)
    errors = refused.value.errors
    assert errors, case["name"]
    first = errors[0]
    assert first.code.value == expect["code"], refused.value
    assert first.path.startswith(expect["path"]), refused.value
    for error in errors:
        for word in ["colour", "loft", "eval", "import os", "glue", "ellipse", "C:", "https", "formula", "script", "Width"]:
            assert word not in error.message, error.message


@pytest.mark.parametrize("case", DOCUMENT_CASES, ids=[c["name"] for c in DOCUMENT_CASES])
def test_the_spec_schema_agrees_with_each_case(case: dict[str, Any]) -> None:
    _, document = build(case)
    if case["expect"] is not None and case["expect"]["code"] != "schema_invalid":
        pytest.skip("refused before the schema stage")
    for schema in (SPEC_SCHEMA, EXPORT):
        valid = jsonschema.Draft202012Validator(schema).is_valid(document)
        assert valid == (case["expect"] is None), case["name"]


@pytest.mark.parametrize("case", [c for c in ALL_CASES if c["expect"] is None], ids=lambda c: c["name"])
def test_accepted_cases_round_trip(case: dict[str, Any]) -> None:
    data, document = build(case)
    parsed = parse_design_document(data)
    text = parsed.model_dump_json(exclude_none=True, by_alias=True)
    assert parse_design_document(text) == parsed
    if document is not None:
        assert json.loads(text) == document


def test_the_spec_examples_parse() -> None:
    for heading in EXAMPLES.values():
        text = spec_fence_text(heading)
        parsed = parse_design_document(text)
        assert jsonschema.Draft202012Validator(SPEC_SCHEMA).is_valid(json.loads(text))
        # Parameters keep the order the document gives them.
        assert list(parsed.model_dump(exclude_none=True)["parameters"]) == list(json.loads(text)["parameters"])


def test_every_feature_type_and_shape_is_in_the_cases() -> None:
    seen_types: set[str] = set()
    seen_shapes: set[str] = set()
    for case in DOCUMENT_CASES:
        _, document = build(case)
        if case["expect"] is not None or not isinstance(document, dict):
            continue
        seen_types.update(f["type"] for f in document["features"])
        for sketch in document.get("sketches", []):
            seen_shapes.update(s["shape"] for s in sketch["shapes"])
    feature_types = {b["properties"]["type"]["const"] for b in SPEC_SCHEMA["$defs"]["Feature"]["oneOf"]}
    shapes = {b["properties"]["shape"]["const"] for b in SPEC_SCHEMA["$defs"]["Shape"]["oneOf"]}
    assert len(feature_types) == 15
    assert feature_types <= seen_types
    assert shapes <= seen_shapes


def test_oversized_and_non_utf8_documents_are_refused() -> None:
    with pytest.raises(DesignDocumentInvalid) as refused:
        parse_design_document(b" " * (MAX_DOCUMENT_BYTES + 1))
    assert refused.value.errors[0].code == models.DesignErrorCode.limit_exceeded
    with pytest.raises(DesignDocumentInvalid) as refused:
        parse_design_document(b'{"schema_version": 1, "title": "\xff"}')
    assert refused.value.errors[0].code == models.DesignErrorCode.schema_invalid


def test_a_document_of_256_kib_is_accepted() -> None:
    document = json.loads(spec_fence_text("### L-bracket"))
    document.pop("description", None)
    text = json.dumps(document)
    padded = text[:-1] + " " * (MAX_DOCUMENT_BYTES - len(text)) + "}"
    assert len(padded.encode("utf-8")) == MAX_DOCUMENT_BYTES
    parse_design_document(padded)


def test_schema_errors_name_the_field_and_feature() -> None:
    document = json.loads(spec_fence_text("### L-bracket"))
    feature = document["features"][0]
    feature["colour"] = "red"
    with pytest.raises(DesignDocumentInvalid) as refused:
        parse_design_document(json.dumps(document))
    error = refused.value.errors[0]
    assert error.code == models.DesignErrorCode.schema_invalid
    assert error.path == "/features/0/colour"
    assert error.feature_id is not None
    assert error.feature_id.root == feature["id"]


def test_the_refusal_is_a_worker_error_detail() -> None:
    with pytest.raises(DesignDocumentInvalid) as refused:
        parse_design_document(b'{"schema_version": 2}')
    detail = json.loads(refused.value.detail.model_dump_json(exclude_none=True))
    assert detail == {
        "errors": [
            {
                "code": "unsupported_version",
                "path": "/schema_version",
                "message": "This schema version is not supported; use schema_version 1.",
            }
        ]
    }
    assert jsonschema.Draft7Validator(
        {**json.loads((ROOT / "packages/protocol/schema/protocol.schema.json").read_text("utf-8")),
         "$ref": "#/definitions/DesignInvalid"}
    ).is_valid(detail)
