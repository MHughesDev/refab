"""The semantic checks the server and the worker share (``design-document.md``,
"Checking and refusal": a document is checked twice, the same way).

The cases are ``tests/fixtures/cad/semantic_cases.json``; the server's
Rust check (``services/api``, ``designs::semantics``) runs the same file and
must give the same errors, in the same order, with the same paths.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from cad_helpers import knob, l_bracket

from refab_workers.cad.check import check
from refab_workers.protocol.design import DesignDocumentInvalid

FIXTURE = Path(__file__).resolve().parent.parent / "fixtures" / "cad" / "semantic_cases.json"
CASES = json.loads(FIXTURE.read_text("utf-8"))["cases"]
BASES = {"l_bracket": l_bracket, "knob": knob}


def _step(parent: Any, part: str) -> Any:
    part = part.replace("~1", "/").replace("~0", "~")
    return parent[int(part)] if isinstance(parent, list) else parent[part]


def apply(document: Any, op: dict[str, Any]) -> None:
    """One JSON Patch ``add``, ``replace`` or ``remove``."""
    parent_path, _, last = op["path"].rpartition("/")
    last = last.replace("~1", "/").replace("~0", "~")
    parent = document
    for part in parent_path.split("/")[1:]:
        parent = _step(parent, part)
    kind = op["op"]
    if isinstance(parent, dict):
        if kind in ("add", "replace"):
            parent[last] = op["value"]
        elif kind == "remove":
            del parent[last]
        else:
            raise AssertionError(kind)
    elif kind == "add":
        parent.insert(len(parent) if last == "-" else int(last), op["value"])
    elif kind == "replace":
        parent[int(last)] = op["value"]
    elif kind == "remove":
        del parent[int(last)]
    else:
        raise AssertionError(kind)


def errors_of(case: dict[str, Any]) -> list[dict[str, Any]]:
    document = BASES[case["base"]]()
    for op in case["ops"]:
        apply(document, op)
    try:
        check(json.dumps(document))
    except DesignDocumentInvalid as e:
        dumped = [x.model_dump(mode="json") for x in e.errors]
        return [{"code": x["code"], "path": x["path"], "feature_id": x.get("feature_id")} for x in dumped]
    return []


def test_there_are_enough_cases() -> None:
    assert len(CASES) >= 20
    codes = {e["code"] for c in CASES for e in c["errors"]}
    assert {"expression_invalid", "value_out_of_range", "unknown_reference", "wrong_reference_kind",
            "duplicate_id", "limit_exceeded", "empty_part", "conflicting_options"} <= codes


@pytest.mark.parametrize("case", CASES, ids=[c["name"] for c in CASES])
def test_each_shared_case(case: dict[str, Any]) -> None:
    want = [{"code": e["code"], "path": e["path"], "feature_id": e.get("feature_id")} for e in case["errors"]]
    assert errors_of(case) == want
