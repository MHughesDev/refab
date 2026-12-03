"""The semantic checks of a design document (stage 3), before the kernel runs.

``design-document.md``, "Checking and refusal". Stages 1 and 2 (parse and
schema) are ``protocol.design.parse_design_document``; this module runs on
the document they accepted and refuses, with every error it finds (at most
20): ``duplicate_id``, ``unknown_reference``, ``wrong_reference_kind``,
``expression_invalid``, ``value_out_of_range``, ``limit_exceeded``,
``empty_part`` and ``conflicting_options``.

It imports nothing of the CAD kernel, so a refused document never loads it.
Values are evaluated here as JSON trees of four arithmetic operations: no
text is parsed and nothing is looked up by a name from the document except
in the document's own ``parameters``.
"""

from __future__ import annotations

import json
import math
from dataclasses import dataclass, field
from typing import Any

from ..protocol.design import DesignDocumentInvalid, parse_design_document
from ..protocol.models import DesignError
from .errors import MAX_ERRORS, Code, error

MAX_LENGTH_MM = 1000.0
MIN_LENGTH_MM = 0.01
MAX_COORDINATE_MM = 1000.0
MAX_SHAPE_ANGLE = 360.0
MAX_EXPRESSION_DEPTH = 8
MAX_EXPRESSION_NODES = 1000
MAX_POLYGON_POINTS = 5000
MAX_SOLID_INSTANCES = 2000
COUNT_MIN, COUNT_MAX = 2, 100

SOLID_TYPES = frozenset({"box", "cylinder", "cone", "sphere", "extrude", "revolve", "import"})
PATTERN_TYPES = frozenset({"linear_pattern", "circular_pattern", "mirror"})
EDIT_TYPES = frozenset({"hole", "fillet", "chamfer", "shell"})

# What a value may be, once evaluated: (low, high, low inclusive), and the message.
RANGES: dict[str, tuple[float, float, bool, str]] = {
    "length": (MIN_LENGTH_MM, MAX_LENGTH_MM, True, "A length must be at least 0.01 mm and at most 1000 mm."),
    "length0": (0.0, MAX_LENGTH_MM, True, "A diameter must be 0, or at least 0.01 mm, and at most 1000 mm."),
    "coord": (-MAX_COORDINATE_MM, MAX_COORDINATE_MM, True, "A coordinate must lie between -1000 and 1000 mm."),
    "turn": (0.0, 360.0, False, "The angle must be more than 0 and at most 360 degrees."),
    "sink": (60.0, 120.0, True, "A countersink's angle must be from 60 to 120 degrees."),
    "shape_angle": (-MAX_SHAPE_ANGLE, MAX_SHAPE_ANGLE, True, "A shape's angle must lie between -360 and 360 degrees."),
    "joint_diameter": (1.0, 20.0, True, "A joint's diameter must be from 1 to 20 mm."),
    "joint_length": (2.0, 40.0, True, "A joint's length must be from 2 to 40 mm."),
    "clearance": (0.0, 1.0, True, "A joint's clearance must be from 0 to 1 mm."),
}


class EvaluationError(Exception):
    """An expression that cannot be evaluated (used by ``Values.get`` in the kernel)."""


def evaluate(value: Any, params: dict[str, float]) -> float:
    """A value of a checked document as a number (the kernel's view; no errors expected)."""
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        return float(value)
    if isinstance(value, dict) and "param" in value:
        return params[value["param"]]
    if isinstance(value, dict) and "op" in value:
        a, b = (evaluate(v, params) for v in value["args"])
        result = _apply(value["op"], a, b)
        if result is None:
            raise EvaluationError("an expression could not be evaluated")
        return result
    raise EvaluationError("not a value")


def _apply(op: str, a: float, b: float) -> float | None:
    if op == "add":
        r = a + b
    elif op == "sub":
        r = a - b
    elif op == "mul":
        r = a * b
    elif op == "div":
        if b == 0:
            return None
        r = a / b
    else:
        return None
    return r if math.isfinite(r) else None


@dataclass
class Checked:
    """A document that passed every check before the kernel."""

    document: dict[str, Any]
    params: dict[str, float]
    units: dict[str, str]
    instances: int


@dataclass
class _Checker:
    document: dict[str, Any]
    errors: list[DesignError] = field(default_factory=list)
    params: dict[str, float] = field(default_factory=dict)
    units: dict[str, str] = field(default_factory=dict)
    nodes: int = 0
    feature_id: str | None = None

    # ------------------------------------------------------------ reporting

    def add(self, code: Code, path: list[str | int], message: str) -> None:
        e = error(code, path, message, self.feature_id)
        if all((x.code, x.path) != (e.code, e.path) for x in self.errors):
            self.errors.append(e)

    # ------------------------------------------------------------ values

    def depth(self, value: Any) -> int:
        if isinstance(value, dict) and "op" in value:
            self.nodes += 1
            return 1 + max(self.depth(v) for v in value["args"])
        return 0

    def value(self, value: Any, path: list[str | int], kind: str | None) -> float | None:
        """The value evaluated and checked against ``kind``'s range; None after an error."""
        if self.depth(value) > MAX_EXPRESSION_DEPTH:
            self.add(Code.limit_exceeded, path, "An expression is nested more than 8 deep.")
            return None
        result = self._eval(value, path)
        if result is None or kind is None:
            return result
        low, high, inclusive, message = RANGES[kind]
        ok = (low <= result if inclusive else low < result) and result <= high
        if kind == "length0":
            ok = ok and (result == 0 or result >= MIN_LENGTH_MM)
        if not ok:
            self.add(Code.value_out_of_range, path, message)
            return None
        return result

    def _eval(self, value: Any, path: list[str | int]) -> float | None:
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            return float(value)
        if "param" in value:
            name = value["param"]
            if name not in self.params:
                self.add(Code.unknown_reference, [*path, "param"], "This parameter is not defined.")
                return None
            return self.params[name]
        args = [self._eval(v, [*path, "args", i]) for i, v in enumerate(value["args"])]
        if args[0] is None or args[1] is None:
            return None
        result = _apply(value["op"], args[0], args[1])
        if result is None:
            self.add(Code.expression_invalid, path, "This expression divides by zero or is not a finite number.")
        return result

    def point(self, values: list[Any], path: list[str | int], kind: str) -> list[float | None]:
        return [self.value(v, [*path, i], kind) for i, v in enumerate(values)]

    def optional(self, obj: dict[str, Any], key: str, path: list[str | int], kind: str) -> float | None:
        return self.value(obj[key], [*path, key], kind) if key in obj else None

    def plane(self, plane: dict[str, Any], path: list[str | int]) -> None:
        self.optional(plane, "offset", path, "coord")

    # ------------------------------------------------------------ the document

    def run(self) -> int:
        doc = self.document
        self.parameters(doc.get("parameters", {}))
        kinds = self.ids(doc)
        polygon_points = 0
        for i, sketch in enumerate(doc.get("sketches", [])):
            path: list[str | int] = ["sketches", i]
            self.plane(sketch["plane"], [*path, "plane"])
            for j, shape in enumerate(sketch["shapes"]):
                polygon_points += self.shape(shape, [*path, "shapes", j])
        if polygon_points > MAX_POLYGON_POINTS:
            self.add(Code.limit_exceeded, ["sketches"], "The document's polygons have more than 5000 points in all.")
        instances = self.features(doc["features"], kinds)
        self.feature_id = None
        if "split" in doc:
            self.split(doc["split"])
        if self.nodes > MAX_EXPRESSION_NODES:
            self.add(Code.limit_exceeded, [], "The document has more than 1000 expression nodes.")
        return instances

    def parameters(self, parameters: dict[str, Any]) -> None:
        for name, p in parameters.items():
            path: list[str | int] = ["parameters", name]
            value = float(p["value"])
            self.params[name] = value
            self.units[name] = p["unit"]
            low, high = p.get("min"), p.get("max")
            if (low is not None and value < low) or (high is not None and value > high):
                self.add(Code.value_out_of_range, [*path, "value"], "The parameter's value lies outside its min and max.")
            if p["unit"] == "count" and not float(value).is_integer():
                self.add(Code.value_out_of_range, [*path, "value"], "A count parameter must be a whole number.")

    def ids(self, doc: dict[str, Any]) -> dict[str, str]:
        """Every id and what it names (sketch, reference, feature); refuses duplicates."""
        kinds: dict[str, str] = {}
        for section, kind in (("sketches", "sketch"), ("references", "reference"), ("features", "feature")):
            for i, item in enumerate(doc.get(section, [])):
                if item["id"] in kinds:
                    self.feature_id = item["id"] if kind == "feature" else None
                    self.add(Code.duplicate_id, [section, i, "id"], "This id is already used in the document.")
                    self.feature_id = None
                else:
                    kinds[item["id"]] = kind
        return kinds

    def shape(self, shape: dict[str, Any], path: list[str | int]) -> int:
        kind = shape["shape"]
        if kind == "polygon":
            for j, p in enumerate(shape["points"]):
                self.point(p, [*path, "points", j], "coord")
            return len(shape["points"])
        self.point(shape["center"], [*path, "center"], "coord")
        self.optional(shape, "angle", path, "shape_angle")
        if kind == "rectangle":
            self.value(shape["width"], [*path, "width"], "length")
            self.value(shape["height"], [*path, "height"], "length")
            self.optional(shape, "corner_radius", path, "length")
        elif kind == "circle":
            self.value(shape["diameter"], [*path, "diameter"], "length")
        elif kind == "slot":
            self.value(shape["length"], [*path, "length"], "length")
            self.value(shape["width"], [*path, "width"], "length")
        elif kind == "regular_polygon":
            self.value(shape["diameter"], [*path, "diameter"], "length")
        return 0

    def count(self, count: Any, path: list[str | int]) -> int | None:
        if isinstance(count, int):
            return count
        name = count["param"]
        if name not in self.params:
            self.add(Code.unknown_reference, [*path, "param"], "This parameter is not defined.")
            return None
        if self.units[name] != "count":
            self.add(Code.wrong_reference_kind, [*path, "param"], "A count must refer to a count parameter.")
            return None
        value = self.params[name]
        if not value.is_integer() or not COUNT_MIN <= value <= COUNT_MAX:
            self.add(Code.value_out_of_range, path, "A count must be a whole number from 2 to 100.")
            return None
        return int(value)

    def refer(self, name: str, path: list[str | int], kinds: dict[str, str], earlier: dict[str, dict[str, Any]],
              want: str) -> dict[str, Any] | None:
        """The earlier feature (or check the sketch or reference) a name refers to."""
        kind = kinds.get(name)
        if want in ("sketch", "reference"):
            if kind is None:
                self.add(Code.unknown_reference, path, f"This name refers to no {want} in the document.")
            elif kind != want:
                self.add(Code.wrong_reference_kind, path, f"This name must refer to a {want}.")
            return None
        if kind is None or (kind == "feature" and name not in earlier):
            self.add(Code.unknown_reference, path, "This name refers to no earlier feature.")
            return None
        if kind != "feature":
            self.add(Code.wrong_reference_kind, path, "This name must refer to a feature.")
            return None
        return earlier[name]

    def selector(self, selector: dict[str, Any], path: list[str | int], kinds: dict[str, str],
                 earlier: dict[str, dict[str, Any]]) -> None:
        if "created_by" in selector:
            self.refer(selector["created_by"], [*path, "created_by"], kinds, earlier, "feature")
        if "within" in selector:
            for corner in ("min", "max"):
                self.point(selector["within"][corner], [*path, "within", corner], "coord")

    def features(self, features: list[dict[str, Any]], kinds: dict[str, str]) -> int:
        earlier: dict[str, dict[str, Any]] = {}
        modes: dict[str, frozenset[str]] = {}  # the modes a solid, hole or pattern applies
        instances: dict[str, int] = {}
        total = 0
        started = False
        empty_reported = False
        for i, f in enumerate(features):
            path: list[str | int] = ["features", i]
            t = f["type"]
            self.feature_id = f["id"]
            changes: frozenset[str] = frozenset()
            new = 0
            if t in SOLID_TYPES:
                self.solid(f, path, kinds)
                changes = frozenset({f.get("mode", "add")})
                modes[f["id"]], instances[f["id"]] = changes, 1
                new = 1
            elif t == "hole":
                self.hole(f, path)
                changes = frozenset({"cut"})
                modes[f["id"]], instances[f["id"]] = changes, len(f["positions"])
                new = len(f["positions"])
            elif t in ("fillet", "chamfer", "shell"):
                key = {"fillet": "radius", "chamfer": "distance", "shell": "thickness"}[t]
                self.value(f[key], [*path, key], "length")
                sel = "open_faces" if t == "shell" else "edges"
                self.selector(f[sel], [*path, sel], kinds, earlier)
                changes = frozenset({"edit"})
            elif t in PATTERN_TYPES:
                copies = self.pattern(f, path)
                source_modes: set[str] = set()
                source_instances = 0
                for j, name in enumerate(f["source"]):
                    ref = self.refer(name, [*path, "source", j], kinds, earlier, "feature")
                    if ref is None:
                        continue
                    if name not in modes:
                        self.add(Code.wrong_reference_kind, [*path, "source", j],
                                 "A pattern's source must be a solid feature, a hole or a pattern of them.")
                        continue
                    source_modes |= modes[name]
                    source_instances += instances[name]
                changes = frozenset(source_modes)
                modes[f["id"]] = changes
                if copies is not None:
                    instances[f["id"]] = source_instances * copies
                    new = source_instances * (copies - 1)
            elif t == "boolean":
                for j, name in enumerate(f["bodies"]):
                    ref = self.refer(name, [*path, "bodies", j], kinds, earlier, "feature")
                    if ref is not None and modes.get(name) != frozenset({"body"}):
                        self.add(Code.wrong_reference_kind, [*path, "bodies", j],
                                 "A boolean's bodies must be body features or patterns of them.")
                changes = frozenset({f["operation"]})
            if changes - {"body"} and not started:
                if "add" not in changes and not empty_reported:
                    self.add(Code.empty_part, path, "The first feature that changes the part must add to it.")
                    empty_reported = True
                started = True
            total += new
            if total > MAX_SOLID_INSTANCES:
                self.add(Code.limit_exceeded, path, "The document makes more than 2000 solids once its patterns are expanded.")
                total = -10**9  # report once
            earlier[f["id"]] = f
        return max(total, 0)

    def solid(self, f: dict[str, Any], path: list[str | int], kinds: dict[str, str]) -> None:
        t = f["type"]
        if "at" in f:
            self.point(f["at"], [*path, "at"], "coord")
        if t == "box":
            self.point(f["size"], [*path, "size"], "length")
        elif t == "cylinder":
            self.value(f["diameter"], [*path, "diameter"], "length")
            self.value(f["height"], [*path, "height"], "length")
        elif t == "cone":
            bottom = self.value(f["bottom_diameter"], [*path, "bottom_diameter"], "length0")
            top = self.value(f["top_diameter"], [*path, "top_diameter"], "length0")
            self.value(f["height"], [*path, "height"], "length")
            if bottom == 0 and top == 0:
                self.add(Code.value_out_of_range, [*path, "top_diameter"], "Only one of a cone's diameters may be 0.")
        elif t == "sphere":
            self.value(f["diameter"], [*path, "diameter"], "length")
        elif t == "extrude":
            self.refer(f["sketch"], [*path, "sketch"], kinds, {}, "sketch")
            self.value(f["distance"], [*path, "distance"], "length")
        elif t == "revolve":
            self.refer(f["sketch"], [*path, "sketch"], kinds, {}, "sketch")
            self.optional(f, "angle", path, "turn")
        elif t == "import":
            self.refer(f["reference"], [*path, "reference"], kinds, {}, "reference")

    def hole(self, f: dict[str, Any], path: list[str | int]) -> None:
        for j, p in enumerate(f["positions"]):
            self.point(p, [*path, "positions", j], "coord")
        self.value(f["diameter"], [*path, "diameter"], "length")
        if f["depth"] != "through":
            self.value(f["depth"], [*path, "depth"], "length")
        if "counterbore" in f and "countersink" in f:
            self.add(Code.conflicting_options, [*path, "countersink"],
                     "A hole may have a counterbore or a countersink, not both.")
        for option in ("counterbore", "countersink"):
            if option not in f:
                continue
            o = f[option]
            self.value(o["diameter"], [*path, option, "diameter"], "length")
            if option == "counterbore":
                self.value(o["depth"], [*path, option, "depth"], "length")
            else:
                self.value(o["angle"], [*path, option, "angle"], "sink")

    def pattern(self, f: dict[str, Any], path: list[str | int]) -> int | None:
        """How many of each source the pattern holds (the original included)."""
        t = f["type"]
        if t == "mirror":
            self.plane(f["plane"], [*path, "plane"])
            return 2
        if t == "linear_pattern":
            self.point(f["direction"], [*path, "direction"], "coord")
            self.value(f["spacing"], [*path, "spacing"], "length")
        else:
            self.point(f["axis"]["origin"], [*path, "axis", "origin"], "coord")
            self.optional(f, "angle", path, "turn")
        return self.count(f["count"], [*path, "count"])

    def split(self, split: dict[str, Any]) -> None:
        path: list[str | int] = ["split"]
        for i, plane in enumerate(split.get("planes", [])):
            self.plane(plane, [*path, "planes", i])
        joint = split["joint"]
        jpath = [*path, "joint"]
        self.optional(joint, "diameter", jpath, "joint_diameter")
        self.optional(joint, "length", jpath, "joint_length")
        self.optional(joint, "clearance", jpath, "clearance")


def check_document(document: dict[str, Any]) -> Checked:
    """Stage 3 on a document stages 1 and 2 accepted. Raises ``DesignDocumentInvalid``."""
    checker = _Checker(document)
    instances = checker.run()
    if checker.errors:
        raise DesignDocumentInvalid(checker.errors[:MAX_ERRORS])
    return Checked(document=document, params=checker.params, units=checker.units, instances=instances)


def _whole_numbers(value: Any) -> Any:
    if isinstance(value, float) and value.is_integer():
        return int(value)
    if isinstance(value, dict):
        return {k: _whole_numbers(v) for k, v in value.items()}
    if isinstance(value, list):
        return [_whole_numbers(v) for v in value]
    return value


def check(data: bytes | str) -> Checked:
    """Stages 1 to 3: parse, schema and semantics. Raises ``DesignDocumentInvalid``."""
    parse_design_document(data)  # refuses what the schema refuses, duplicate keys included
    raw = data.decode("utf-8") if isinstance(data, bytes) else data
    return check_document(_whole_numbers(json.loads(raw)))
