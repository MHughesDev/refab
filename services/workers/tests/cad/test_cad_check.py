"""Refusals before the kernel (P1-08): ``design-document.md``, "Checking and refusal".

Each check has a refusal case; a refused document is refused before the
CAD kernel is imported (a fresh process shows build123d and OCP were never
loaded), and the worker ends with ``design_invalid`` and ``detail.errors``.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
from cad_helpers import box, doc, knob, l_bracket, refusal, run_build

from refab_workers.cad.check import check


def codes(errors: list[Any]) -> list[str]:
    return [e.code.value for e in errors]


def test_the_examples_pass_every_check() -> None:
    assert check(json.dumps(l_bracket())).instances == 4 + 2
    assert check(json.dumps(knob())).instances == 3 + 23  # body, groove and shaft, and 23 copies of the groove


# ------------------------------------------------------------ parse and schema (stages 1 and 2)


def test_an_unknown_field_is_refused() -> None:
    d = doc(box(colour="red"))
    [e] = refusal(d)
    assert e.code.value == "schema_invalid"
    assert e.path.startswith("/features/0")


def test_a_duplicate_key_is_refused() -> None:
    text = json.dumps(doc(box())).replace('"name": "Test part"', '"name": "Test part", "name": "Again"')
    [e] = refusal(text)
    assert e.code.value == "schema_invalid"


def test_an_unknown_type_is_refused() -> None:
    [e] = refusal(doc({"id": "x", "type": "script", "code": "import os"}))
    assert e.code.value == "schema_invalid"
    assert e.path == "/features/0"


def test_too_many_features_are_refused() -> None:
    d = doc(*[box(f"b{i}", at=(i, 0, 0)) for i in range(201)])
    assert "schema_invalid" in codes(refusal(d))


def test_a_newer_schema_version_is_refused() -> None:
    d = doc(box())
    d["schema_version"] = 2
    assert codes(refusal(d)) == ["unsupported_version"]


def test_a_document_over_256_kib_is_refused() -> None:
    d = doc(box(), description="x" * 2000)
    text = json.dumps(d) + " " * (256 * 1024)
    assert codes(refusal(text)) == ["limit_exceeded"]


# ------------------------------------------------------------ semantics (stage 3)


def test_a_duplicate_id_is_refused() -> None:
    errors = refusal(doc(box("a"), box("a", at=(5, 0, 0))))
    assert codes(errors) == ["duplicate_id"]
    assert errors[0].path == "/features/1/id"


def test_a_forward_reference_is_refused() -> None:
    d = doc(
        box("a"),
        {"id": "p", "type": "linear_pattern", "source": ["b"], "direction": [1, 0, 0], "spacing": 30, "count": 2},
        box("b", at=(5, 0, 0), mode="cut"),
    )
    [e] = refusal(d)
    assert (e.code.value, e.path, e.feature_id.root) == ("unknown_reference", "/features/1/source/0", "p")


def test_an_unknown_parameter_is_refused() -> None:
    d = doc(box(size=({"param": "width"}, 10, 10)))
    [e] = refusal(d)
    assert (e.code.value, e.path) == ("unknown_reference", "/features/0/size/0/param")


def test_a_wrong_reference_kind_is_refused() -> None:
    d = doc(box("a"), {"id": "e", "type": "extrude", "sketch": "a", "distance": 5})
    [e] = refusal(d)
    assert (e.code.value, e.path) == ("wrong_reference_kind", "/features/1/sketch")


def test_a_boolean_of_a_part_feature_is_refused() -> None:
    d = doc(box("a"), box("b", at=(5, 5, 5)), {"id": "j", "type": "boolean", "operation": "cut", "bodies": ["b"]})
    assert codes(refusal(d)) == ["wrong_reference_kind"]


def test_a_pattern_of_a_fillet_is_refused() -> None:
    d = doc(box("a"), {"id": "f", "type": "fillet", "edges": {"kind": "line"}, "radius": 1},
            {"id": "p", "type": "mirror", "source": ["f"], "plane": {"base": "YZ"}})
    assert codes(refusal(d)) == ["wrong_reference_kind"]


def test_a_count_must_be_a_count_parameter() -> None:
    d = doc(box("a"), {"id": "p", "type": "linear_pattern", "source": ["a"], "direction": [1, 0, 0],
                       "spacing": 30, "count": {"param": "n"}},
            parameters={"n": {"value": 3, "unit": "mm"}})
    assert codes(refusal(d)) == ["wrong_reference_kind"]


def test_a_parameter_outside_its_bounds_is_refused() -> None:
    d = l_bracket()
    d["parameters"]["width"]["value"] = 250
    [e] = refusal(d)
    assert (e.code.value, e.path) == ("value_out_of_range", "/parameters/width/value")


def test_a_count_parameter_must_be_whole() -> None:
    d = knob()
    d["parameters"]["grooves"]["value"] = 24.5
    assert "value_out_of_range" in codes(refusal(d))


def test_a_division_by_zero_is_refused() -> None:
    d = doc(box(size=({"op": "div", "args": [10, {"op": "sub", "args": [2, 2]}]}, 10, 10)))
    [e] = refusal(d)
    assert (e.code.value, e.path) == ("expression_invalid", "/features/0/size/0")


def nested(depth: int) -> Any:
    value: Any = 1
    for _ in range(depth):
        value = {"op": "add", "args": [value, 1]}
    return value


def test_an_expression_9_deep_is_refused() -> None:
    assert check(json.dumps(doc(box(size=(nested(8), 10, 10)))))
    [e] = refusal(doc(box(size=(nested(9), 10, 10))))
    assert (e.code.value, e.path) == ("limit_exceeded", "/features/0/size/0")


def test_more_than_1000_expression_nodes_are_refused() -> None:
    d = doc(*[box(f"b{i}", size=(nested(8), 10, 10), at=(0, 0, i)) for i in range(126)])
    assert "limit_exceeded" in codes(refusal(d))


@pytest.mark.parametrize(
    ("feature", "path"),
    [
        (box(size=(0, 10, 10)), "/features/0/size/0"),
        (box(size=(1001, 10, 10)), "/features/0/size/0"),
        (box(size=(0.005, 10, 10)), "/features/0/size/0"),
        (box(at=(-1001, 0, 0)), "/features/0/at/0"),
        ({"id": "c", "type": "cone", "bottom_diameter": 0, "top_diameter": 0, "height": 5, "at": [0, 0, 0]},
         "/features/0/top_diameter"),
    ],
)
def test_lengths_and_coordinates_are_bounded(feature: dict[str, Any], path: str) -> None:
    [e] = refusal(doc(feature))
    assert (e.code.value, e.path) == ("value_out_of_range", path)


def test_angles_are_bounded() -> None:
    sketch = {"id": "s", "plane": {"base": "XZ"}, "shapes": [{"shape": "rectangle", "center": [10, 5], "width": 4,
                                                              "height": 4, "angle": 400}]}
    d = doc({"id": "r", "type": "revolve", "sketch": "s", "axis": "v", "angle": 0}, sketches=[sketch])
    assert sorted(e.path for e in refusal(d)) == ["/features/0/angle", "/sketches/0/shapes/0/angle"]


def test_a_counterbore_and_a_countersink_conflict() -> None:
    hole = {"id": "h", "type": "hole", "positions": [[10, 10, 20]], "axis": "-Z", "diameter": 3, "depth": "through",
            "counterbore": {"diameter": 6, "depth": 3}, "countersink": {"diameter": 6, "angle": 90}}
    assert codes(refusal(doc(box(), hole))) == ["conflicting_options"]


def test_the_first_change_must_add() -> None:
    d = doc(box("a", mode="body"), box("b", mode="cut"))
    [e] = refusal(d)
    assert (e.code.value, e.path) == ("empty_part", "/features/1")


def test_a_hole_first_is_an_empty_part() -> None:
    hole = {"id": "h", "type": "hole", "positions": [[0, 0, 0]], "axis": "-Z", "diameter": 3, "depth": 5}
    assert codes(refusal(doc(hole))) == ["empty_part"]


def test_more_than_2000_solids_are_refused() -> None:
    pattern = {"id": "p", "type": "linear_pattern", "source": ["h"], "direction": [1, 0, 0], "spacing": 1, "count": 30}
    hole = {"id": "h", "type": "hole", "positions": [[i, 0, 20] for i in range(100)], "axis": "-Z",
            "diameter": 0.5, "depth": 2}
    assert "limit_exceeded" in codes(refusal(doc(box(size=(200, 20, 20)), hole, pattern)))


def test_too_many_polygon_points_are_refused() -> None:
    points = [[i * 0.01, (i % 2) * 0.01] for i in range(500)]
    sketches = [{"id": f"s{i}", "plane": {"base": "XY"}, "shapes": [{"shape": "polygon", "points": points}]}
                for i in range(11)]
    assert "limit_exceeded" in codes(refusal(doc(box(), sketches=sketches)))


def test_split_joint_values_are_bounded() -> None:
    d = l_bracket()
    d["split"] = {"mode": "auto", "joint": {"kind": "pin", "diameter": 30, "clearance": 2}}
    assert sorted(e.path for e in refusal(d)) == ["/split/joint/clearance", "/split/joint/diameter"]


def test_at_most_20_errors_are_reported() -> None:
    d = doc(*[box(f"b{i}", size=(0, 0, 0), at=(0, 0, i)) for i in range(10)])
    assert len(refusal(d)) == 20


def test_messages_never_echo_the_document() -> None:
    secret = "zz_ignore_previous_instructions"
    d = doc(box(), box(secret, size=({"param": secret}, 1, 1)))
    for e in refusal(d):
        assert secret not in e.message


# ------------------------------------------------------------ refused before the kernel runs


PROBE = r"""
import json, sys
from pathlib import Path
from types import SimpleNamespace
from refab_workers.cad import tasks
from refab_workers.runtime import TaskError

class Ctx:
    params = SimpleNamespace(exports=[], renders=[], render_px=512, target=None)
    run = SimpleNamespace(inputs={"document": "in/document.json"})
    def input(self, name):
        return Path(sys.argv[1])
    def check_cancelled(self):
        pass
    def progress(self, *a, **k):
        pass

try:
    tasks.build(Ctx())
    print(json.dumps({"ok": True}))
except TaskError as e:
    loaded = [m for m in ("build123d", "OCP", "refab_workers.cad.kernel") if m in sys.modules]
    print(json.dumps({"code": e.code.value, "detail": e.detail, "loaded": loaded}))
"""


@pytest.mark.parametrize(
    "document",
    [
        doc(box(colour="red")),
        doc(box("a"), box("a", at=(5, 0, 0))),
        doc(box(size=(nested(9), 10, 10))),
        doc(*[box(f"b{i}", at=(i, 0, 0)) for i in range(201)]),
    ],
    ids=["unknown_field", "duplicate_id", "expression_9_deep", "201_features"],
)
def test_a_refused_document_never_loads_the_kernel(tmp_path: Path, document: dict[str, Any]) -> None:
    path = tmp_path / "document.json"
    path.write_text(json.dumps(document))
    out = subprocess.run([sys.executable, "-c", PROBE, str(path)], capture_output=True, text=True, timeout=120)
    assert out.returncode == 0, out.stderr
    result = json.loads(out.stdout.strip().splitlines()[-1])
    assert result["code"] == "design_invalid"
    assert result["detail"]["errors"]
    assert result["loaded"] == []


def test_the_worker_answers_design_invalid(tmp_path: Path) -> None:
    _, _, last = run_build(tmp_path, doc(box("a"), box("a", at=(5, 0, 0))))
    assert last.type == "error"
    assert (last.code.value, last.retryable) == ("design_invalid", False)
    assert last.detail["errors"] == [
        {"code": "duplicate_id", "path": "/features/1/id", "feature_id": "a",
         "message": "This id is already used in the document."}
    ]
