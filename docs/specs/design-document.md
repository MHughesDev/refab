# Design document (draft v0)

The part the Refab Assistant designs, as data (ADR-0031). The model never writes code that runs: its design tools (`mcp-tools.md`, "Design tools") take a **design document**, a JSON feature tree in this schema, and the CAD worker (`worker-protocol.md`, task `cad.build`) builds it with build123d on Open CASCADE (ADR-0032). Anything outside the schema or over its limits is refused before the CAD kernel runs. The document grows by schema versions, never by running code.

This is **schema version 1**. P1-03 types it in `packages/protocol` (Rust, then JSON Schema, TypeScript and Python); P1-08 builds it; P1-09 stores it and its revisions. The JSON Schema below is normative: the types must accept exactly the documents it accepts, and the semantic checks in "Checking and refusal" come on top.

## The document
| Field | Type | Meaning |
|---|---|---|
| `schema_version` | `1` | This schema. A worker refuses a version it does not know (`unsupported_version`). |
| `units` | `"mm"` | Every length is in millimetres, every angle in degrees. There is no other unit in v1. |
| `name` | string, 1–64 | The part's name, for people. |
| `description` | string, ≤ 2000 | Optional. What it is for, for people. |
| `parameters` | object | Optional. Named numbers the rest of the document refers to (see "Values and parameters"). |
| `references` | array | Optional. Meshes or STEP models the document imports (see "References"). |
| `sketches` | array | Optional. Named 2D profiles on a plane (see "Sketches"). |
| `features` | array, 1–200 | The feature tree: run in order, each changing the part (see "Features"). |
| `split` | object | Optional. Cut the finished part into pieces that fit the target printer, with joints (see "Split"). |

Text fields (`name`, `description`, a parameter's `description`) are for people. They are never interpreted: no field of the document is code, a path, a URL, a module name or a command.

**Coordinates.** Right-handed, Z up. The XY plane is the print bed's plane, but the slicer places and orients the part, so the origin is only the document's own reference. Points are `[x, y, z]`; 2D sketch points are `[u, v]` in the sketch plane's axes.

## Values and parameters
Wherever this spec says **value**, a JSON value of one of these forms is accepted:
- a number, `12.5`;
- a parameter reference, `{"param": "thickness"}`;
- an expression, `{"op": "add" | "sub" | "mul" | "div", "args": [value, value]}`, nested at most 8 deep.

Expressions are a JSON tree of four arithmetic operations and nothing else: no text is parsed, no function is called, and a division by zero or a non-finite result is refused (`expression_invalid`). They let one parameter drive several features, so a revision can change `width` and the holes move with it.

**Parameters** are an object of up to 64 entries, keyed by a name (`^[a-z][a-z0-9_]{0,31}$`):

| Field | Type | Meaning |
|---|---|---|
| `value` | number | The parameter's value: a plain number, never an expression, so parameters cannot depend on each other. |
| `unit` | `mm` \| `deg` \| `count` \| `ratio` | `count` values must be whole numbers. |
| `min`, `max` | number | Optional bounds; `value` must lie inside them (`value_out_of_range`). The person's and the Assistant's guard for a revision. |
| `key` | bool | Optional. A key dimension: shown with the 3D preview and the renders (`photos-to-cad.md`, "Review"). |
| `description` | string, ≤ 200 | Optional, for people. |

## References
A document may import up to 4 models:

| Field | Type | Meaning |
|---|---|---|
| `id` | name | How features refer to it. |
| `kind` | `mesh` \| `step` | A triangle mesh (STL, 3MF, PLY) or a STEP solid. |
| `source` | `design_scan` \| `design_model` \| `fil_…` | The design's cleaned, scaled scan; the model the design started from; or another file on this install, by its ID. |

The server resolves each source to a file and copies it into the worker's run folder (`worker-protocol.md`); the document never holds a path. A mesh imported into a CAD build is the scan's decimated copy, at most 20 000 triangles and watertight (`reference_invalid` otherwise). P1-08 confirmed the limit: making a 20 000-triangle mesh a solid takes about 20 s, and each boolean on it about 5 s, inside `cad.build`'s 5 minutes. A reference is used only by an `import` feature.

## Sketches
A sketch is a closed 2D profile on a plane, used by `extrude` and `revolve`.

| Field | Type | Meaning |
|---|---|---|
| `id` | name | |
| `plane` | plane | `{base, offset?}`: `base` is `XY`, `XZ` or `YZ`; `offset` (value, default 0) moves it along its normal. |
| `shapes` | array, 1–100 | Combined in order into one profile: each shape is added to it, or with `"op": "subtract"` cut from it. |

The planes' axes (a sketch point `[u, v]` lies at origin + u·U + v·V):

| `base` | U | V | Normal |
|---|---|---|---|
| `XY` | +X | +Y | +Z |
| `XZ` | +X | +Z | −Y |
| `YZ` | +Y | +Z | +X |

Shapes (`shape` names the kind; every length and point is a value):

| `shape` | Fields | Meaning |
|---|---|---|
| `rectangle` | `center`, `width` (along U), `height` (along V), `angle?`, `corner_radius?` | |
| `circle` | `center`, `diameter` | |
| `slot` | `center`, `length` (between the end centres), `width`, `angle?` | A stadium. |
| `regular_polygon` | `center`, `sides` (3–64), `diameter` (across corners), `angle?` | |
| `polygon` | `points` (3–500) | Closed, straight edges, not self-intersecting (`geometry_failed`). |

`angle` turns the shape counter-clockwise about its centre, in the sketch plane.

## Features
Features run in order. Each has a unique `id` and a `type`. The **part** starts empty; the first feature that changes it must add to it (`empty_part`).

### Solids
Solid features make a solid and combine it with the part by their `mode` (default `add`):
- `add`: union with the part; `cut`: subtract from it; `intersect`: keep only the common volume;
- `body`: keep it aside as a named body, used later by `boolean` or a pattern. A body is never printed by itself.

| `type` | Fields | Placement |
|---|---|---|
| `box` | `size` (point), `at` (point), `anchor?` | `anchor` is `min` (default: `at` is the box's lowest corner), `center`, or `bottom_center` (the centre of its lowest face). |
| `cylinder` | `diameter`, `height`, `at`, `axis?` | `at` is the centre of its base; it grows along `axis` (`X`, `Y` or `Z`, default `Z`), in the positive direction. |
| `cone` | `bottom_diameter`, `top_diameter`, `height`, `at`, `axis?` | As `cylinder`. One diameter may be 0. |
| `sphere` | `diameter`, `at` | `at` is its centre. |
| `extrude` | `sketch`, `distance`, `direction?` | `direction`: `normal` (default, along the sketch plane's normal), `reverse`, or `both` (half the distance each side). |
| `revolve` | `sketch`, `axis`, `angle?` | Turns the profile about the sketch's own `u` or `v` axis through its origin, by `angle` (0 < angle ≤ 360, default 360). The profile must not cross the axis. |
| `import` | `reference` | The referenced mesh or STEP solid, as it is (no transform in v1). |

### Holes
`hole` drills one or more holes into the part:

| Field | Type | Meaning |
|---|---|---|
| `positions` | array of points, 1–100 | Where each hole starts, on or above the surface. |
| `axis` | `+X` \| `-X` \| `+Y` \| `-Y` \| `+Z` \| `-Z` | The drilling direction from each position. |
| `diameter` | value | |
| `depth` | value \| `"through"` | A blind depth, or through everything beyond the start along the axis. |
| `counterbore` | `{diameter, depth}` | Optional. |
| `countersink` | `{diameter, angle}` | Optional; `angle` 60–120. Not with `counterbore` (`conflicting_options`). |

### Edges and faces
| `type` | Fields | Meaning |
|---|---|---|
| `fillet` | `edges` (edge selector), `radius` | Rounds the selected edges. |
| `chamfer` | `edges`, `distance` | Bevels them, equal distance on both faces. |
| `shell` | `open_faces` (face selector), `thickness` | Hollows the part inwards to a wall of `thickness`, removing the selected faces (an open box from a solid one). |

**Selectors** pick edges or faces of the part as it is at that feature, by geometry, never by an internal index (which changes when an earlier feature changes). A selector is an object with at least one filter; an edge or face is selected only if it passes every filter given:

| Filter | Edges | Faces | Meaning |
|---|---|---|---|
| `created_by` | yes | yes | Only those the named earlier feature added to the part (present after it, not before it). |
| `kind` | `line`, `circle`, `any` | `plane`, `cylinder`, `any` | `circle` includes arcs. |
| `parallel_to` | yes | | A straight edge parallel to `X`, `Y` or `Z`. |
| `normal` | | yes | A planar face whose outward normal is `+X`, `-X`, `+Y`, `-Y`, `+Z` or `-Z`. |
| `extreme` | yes | yes | `{axis, side}`: lying entirely at the part's lowest (`min`) or highest (`max`) extent along `X`, `Y` or `Z`, within 0.01 mm. |
| `within` | yes | yes | `{min, max}` (points): lying entirely inside this axis-aligned box. |

A selector that matches nothing is refused (`selection_empty`), and so is one that matches more than 500 (`selection_too_large`), naming the feature.

### Patterns and mirrors
Patterns repeat earlier solid features (`box`, `cylinder`, `cone`, `sphere`, `extrude`, `revolve`, `import`, `hole`, and other patterns of them) named in `source` (1–20). Each copy is applied with its source's mode, so a pattern of a `cut` cylinder makes a ring of cuts. A pattern whose sources are all `body` features makes a body named by the pattern's `id`: the originals and every copy.

| `type` | Fields | Meaning |
|---|---|---|
| `linear_pattern` | `source`, `direction` (a point used as a vector), `spacing`, `count` (2–100) | `count` includes the original. |
| `circular_pattern` | `source`, `axis` (`{origin, direction}`: a point and `X`, `Y` or `Z`), `count` (2–100), `angle?` | Copies spread over `angle` (default 360): at 360 they are evenly spaced around the full circle; otherwise from 0 to `angle` inclusive. |
| `mirror` | `source`, `plane` | Adds the mirror image of the sources in the plane (`base` and `offset`, as for sketches); the originals stay. |

`count` may be a parameter reference to a `count` parameter.

### Booleans
`boolean` applies bodies kept aside (`mode: body`, or a pattern of them) to the part: `{"type": "boolean", "operation": "add" | "cut" | "intersect", "bodies": [ids]}`. The bodies are joined first, then combined with the part.

## Split
A part larger than the target printer's build volume is printed in pieces (`photos-to-cad.md`, "The target printer"). `split` runs once, after every feature, on the finished part:

| Field | Type | Meaning |
|---|---|---|
| `mode` | `auto` \| `planes` | `auto`: the worker chooses the cuts. `planes`: cut at the planes given. |
| `planes` | array of planes, 1–8 | For `planes` only: each `{base, offset}`, as for sketches (`XY` at `offset` cuts across Z, and so on). |
| `joint` | object | How the pieces join across each cut: `{kind, diameter?, length?, count?, clearance?}`. |

**Joints** (`kind`):
- `pin`: `count` (1–8, default 2) round pins of `diameter` (default 5) and `length` (default 8) on one face of each cut, and matching holes on the other, larger by `clearance`, as deep as the pin plus 0.5 mm;
- `dowel`: holes on both faces (`diameter` plus `clearance`, each `length / 2` plus 0.5 mm deep) and separate printed dowels, `count` per cut, which come out as one more piece;
- `dovetail`: one dovetail key across each cut face, along the face's longer extent through its middle: a tail on one face, `diameter` wide at the face and `length / 2` high, its flanks flaring outwards at 15°, and a socket larger by `clearance` on the other, open at the face's sides so the pieces slide together;
- `none`: flat faces, to glue.

`clearance` (a value, 0–1 mm) defaults to the target printer's saved hole clearance for the material (`save_calibration`), else 0.2 mm; the server passes the target to the build (`worker-protocol.md`, `cad.build`). Joints sit inside each cut face, their centres (a key's centre line) at least twice their diameter (or key width) from its edges; one that does not fit is left out with a warning (`joint_not_placed`).

**What the worker does.** With `auto`, it chooses up to 15 cuts on planes parallel to `XY`, `XZ` or `YZ`, so that each piece fits the target's build volume less a 5 mm margin on each axis in some orientation turned by multiples of 90°, preferring fewer pieces, then cuts through smaller cross-sections. It then adds the joints, turns each piece to print (a flat face down, preferring a cut face without pins and the largest flat face), and exports each piece on its own and all of them laid out together. At most 16 pieces, the dowels counting as one (`split_impossible` when that is not enough; `split_no_target` for `auto` when no build volume is known). A `planes` split whose pieces do not fit the target is built, with a warning (`piece_too_large`) on each such piece.

```json
{ "mode": "auto", "joint": { "kind": "pin", "diameter": 5, "length": 8, "count": 2 } }
```

## Order and references
- `id`s are unique across sketches, references and features (`duplicate_id`).
- A feature may name sketches and references anywhere in the document, and only features **before** it (`unknown_reference`), so the tree has no cycles.
- A name must refer to the right kind of thing: a pattern's sources are solid features or patterns of them, a boolean's bodies are `body` features or patterns of them, `extrude` and `revolve` name sketches, `import` a reference (`wrong_reference_kind`).
- Every `{"param": …}` names a parameter in `parameters` (`unknown_reference`).

## Limits
Checked before the kernel runs, unless marked "kernel". Each refusal is `limit_exceeded` or `value_out_of_range`, with the path.

| What | Limit |
|---|---|
| The document, as UTF-8 JSON | ≤ 256 KiB |
| Features · sketches · references · parameters | ≤ 200 · ≤ 50 · ≤ 4 · ≤ 64 |
| Shapes per sketch · points per polygon · polygon points in the document | ≤ 100 · ≤ 500 · ≤ 5000 |
| Hole positions per `hole` · sources per pattern · bodies per boolean | ≤ 100 · ≤ 20 · ≤ 20 |
| Solid instances after every pattern is expanded (a `hole` counts one per position) | ≤ 2000 |
| Expression depth · expression nodes in the document | ≤ 8 · ≤ 1000 |
| A length (size, diameter, height, distance, depth, spacing, radius, thickness), once evaluated | > 0 (≥ 0.01) and ≤ 1000 mm; a cone diameter may be 0 |
| A coordinate, once evaluated | −1000 to 1000 mm |
| Angles | `revolve` and `circular_pattern` 0 < a ≤ 360; `countersink` 60–120; shape `angle` −360 to 360 |
| Edges or faces a selector matches (kernel) | 1–500 |
| The built part (kernel) | 1–16 closed, valid solids; bounding box ≤ 1000 mm on each axis; more than one solid is a warning (`multiple_solids`) |
| `split` (kernel) | ≤ 8 planes; ≤ 15 cuts; ≤ 16 pieces; joint `count` 1–8, `diameter` 1–20 mm, `length` 2–40 mm, `clearance` 0–1 mm |
| Build time (kernel) | The `cad.build` run's time limit (`worker-protocol.md`) |

## Revisions
A design keeps every version of its document (`job-lifecycle.md`, "Design states"). A version is immutable and complete: it stores the whole document, never a diff. `update_design` (`mcp-tools.md`) expresses a revision against a **base version** (the design's latest version, `0` before the first; another base is `version_conflict`) in exactly one of three ways:
- `document`: a whole new document;
- `parameters`: `{name: number}`, new values for existing parameters, merged into the base version's document (an unknown name is `unknown_reference`);
- `patch`: a JSON Patch (RFC 6902; `add`, `remove`, `replace`, `move`, `copy`, `test`; 1–100 operations) applied to the base version's document. A failed `test` or a path that does not exist refuses the revision (`patch_failed`).

Each carries a `change_summary` (1–500 characters, for people: "Deeper grip grooves"). The server applies the change, then checks the resulting document as a whole, exactly as a new one; nothing is stored if it fails. For example, "more grip grooves" on the knob below is `{"parameters": {"grooves": 30}}`, and "deeper grooves" is `{"patch": [{"op": "replace", "path": "/parameters/groove_d/value", "value": 3.5}]}`.

## Checking and refusal
A document is checked twice, the same way: by the server when a revision is submitted (`update_design` answers `design_invalid` and stores nothing), and by the CAD worker before it imports the CAD kernel's modelling code for it (the run fails with `design_invalid`). The checks, in order, stop at the first stage that fails and report up to 20 errors from it:
1. **Parse:** UTF-8 JSON (no `NaN`, no lone surrogate), at most 256 KiB (`limit_exceeded`), an object, nested at most 64 deep (arrays and objects; the document itself is 1); a duplicate key in any object is refused (`schema_invalid`), so two readers cannot see different documents.
2. **Schema:** the JSON Schema below (`schema_invalid`). A `schema_version` that is a number other than 1 is `unsupported_version`, checked before the rest of the schema, so a newer document is told apart from a broken one; a missing or non-numeric one is `schema_invalid`. Every object allows no other field, so a field the schema does not name is refused. As in JSON Schema, `1.0` is the integer 1.
3. **Semantics:** `duplicate_id`, `unknown_reference`, `wrong_reference_kind`, `expression_invalid`, `value_out_of_range`, `limit_exceeded`, `empty_part`, `conflicting_options`, `patch_failed`.
4. **Kernel** (worker only): `geometry_failed` (a feature the kernel could not build, e.g. a fillet too large for its edge, with its `feature_id`), `selection_empty`, `selection_too_large`, `reference_invalid`, `result_not_solid`, `result_too_large`, `split_impossible`, `split_no_target`.

**The same checks on both sides.** The server's stage 3 is the worker's, rule for rule and in the same order: it evaluates every value as the worker does (the four operations on numbers and parameters, a division by zero or a non-finite result `expression_invalid` where it happens, each evaluated value against its range in "Limits", a `count` against its `count` parameter), so a document the worker would refuse before the kernel is never stored. The server also refuses a reference whose `source` the design does not have (`unknown_reference`). A shared set of cases (`services/workers/tests/fixtures/cad/semantic_cases.json`) runs through both checks and must give the same codes, paths and features, in the same order.

Each error is `{code, path, feature_id?, message}`: `path` is a JSON Pointer into the document (`/features/3/radius`), `""` for the whole document; `message` is one plain sentence the Assistant can act on. Messages never echo text from the document. For `schema_invalid`, `path` names the refused value, or an object that holds it (a reader may stop at the feature or shape whose `type` it dispatched on, `/features/3`, and name the field in `message`); `feature_id` is the feature's `id` when the path is inside one and its `id` is a valid name.

**What the worker never does.** It maps each `type` and `shape` to a fixed function in its own dispatch table; it never looks up a name taken from the document (no `getattr`, `eval`, `exec`, `compile` or import driven by data), never opens a path from the document, never starts a process for it, and never passes document text to the kernel. A test in P1-08 checks the worker's source for these.

## JSON Schema
Draft 2020-12. The fence below is the schema, word for word; P1-03's exported schema must accept and refuse the same documents (its tests run the examples below and refusal cases against both).

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://refab.ai/schemas/design-document/v1.json",
  "title": "Refab design document, schema version 1",
  "type": "object",
  "properties": {
    "schema_version": { "const": 1 },
    "units": { "const": "mm" },
    "name": { "type": "string", "minLength": 1, "maxLength": 64 },
    "description": { "type": "string", "maxLength": 2000 },
    "parameters": {
      "type": "object",
      "maxProperties": 64,
      "propertyNames": { "$ref": "#/$defs/Name" },
      "additionalProperties": { "$ref": "#/$defs/Parameter" }
    },
    "references": { "type": "array", "maxItems": 4, "items": { "$ref": "#/$defs/Reference" } },
    "sketches": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/Sketch" } },
    "features": { "type": "array", "minItems": 1, "maxItems": 200, "items": { "$ref": "#/$defs/Feature" } },
    "split": { "$ref": "#/$defs/Split" }
  },
  "required": ["schema_version", "units", "name", "features"],
  "additionalProperties": false,
  "$defs": {
    "Name": { "type": "string", "pattern": "^[a-z][a-z0-9_]{0,31}$" },
    "Names": { "type": "array", "minItems": 1, "maxItems": 20, "items": { "$ref": "#/$defs/Name" } },
    "Number": { "type": "number", "minimum": -10000, "maximum": 10000 },
    "ParamRef": {
      "type": "object",
      "properties": { "param": { "$ref": "#/$defs/Name" } },
      "required": ["param"],
      "additionalProperties": false
    },
    "Expr": {
      "type": "object",
      "properties": {
        "op": { "enum": ["add", "sub", "mul", "div"] },
        "args": { "type": "array", "minItems": 2, "maxItems": 2, "items": { "$ref": "#/$defs/Value" } }
      },
      "required": ["op", "args"],
      "additionalProperties": false
    },
    "Value": {
      "oneOf": [
        { "$ref": "#/$defs/Number" },
        { "$ref": "#/$defs/ParamRef" },
        { "$ref": "#/$defs/Expr" }
      ]
    },
    "Count": {
      "oneOf": [
        { "type": "integer", "minimum": 2, "maximum": 100 },
        { "$ref": "#/$defs/ParamRef" }
      ]
    },
    "Point2": { "type": "array", "minItems": 2, "maxItems": 2, "items": { "$ref": "#/$defs/Value" } },
    "Point3": { "type": "array", "minItems": 3, "maxItems": 3, "items": { "$ref": "#/$defs/Value" } },
    "Axis": { "enum": ["X", "Y", "Z"] },
    "Direction": { "enum": ["+X", "-X", "+Y", "-Y", "+Z", "-Z"] },
    "Parameter": {
      "type": "object",
      "properties": {
        "value": { "$ref": "#/$defs/Number" },
        "unit": { "enum": ["mm", "deg", "count", "ratio"] },
        "min": { "$ref": "#/$defs/Number" },
        "max": { "$ref": "#/$defs/Number" },
        "key": { "type": "boolean" },
        "description": { "type": "string", "maxLength": 200 }
      },
      "required": ["value", "unit"],
      "additionalProperties": false
    },
    "Reference": {
      "type": "object",
      "properties": {
        "id": { "$ref": "#/$defs/Name" },
        "kind": { "enum": ["mesh", "step"] },
        "source": {
          "oneOf": [
            { "enum": ["design_scan", "design_model"] },
            { "type": "string", "pattern": "^fil_[0-7][0-9A-HJKMNP-TV-Z]{25}$" }
          ]
        }
      },
      "required": ["id", "kind", "source"],
      "additionalProperties": false
    },
    "Plane": {
      "type": "object",
      "properties": {
        "base": { "enum": ["XY", "XZ", "YZ"] },
        "offset": { "$ref": "#/$defs/Value" }
      },
      "required": ["base"],
      "additionalProperties": false
    },
    "Split": {
      "type": "object",
      "properties": {
        "mode": { "enum": ["auto", "planes"] },
        "planes": { "type": "array", "minItems": 1, "maxItems": 8, "items": { "$ref": "#/$defs/Plane" } },
        "joint": {
          "type": "object",
          "properties": {
            "kind": { "enum": ["pin", "dowel", "dovetail", "none"] },
            "diameter": { "$ref": "#/$defs/Value" },
            "length": { "$ref": "#/$defs/Value" },
            "count": { "type": "integer", "minimum": 1, "maximum": 8 },
            "clearance": { "$ref": "#/$defs/Value" }
          },
          "required": ["kind"],
          "additionalProperties": false
        }
      },
      "required": ["mode", "joint"],
      "additionalProperties": false,
      "if": { "properties": { "mode": { "const": "planes" } } },
      "then": { "required": ["planes"] },
      "else": { "not": { "required": ["planes"] } }
    },
    "ShapeOp": { "enum": ["add", "subtract"] },
    "Shape": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "shape": { "const": "rectangle" },
            "op": { "$ref": "#/$defs/ShapeOp" },
            "center": { "$ref": "#/$defs/Point2" },
            "width": { "$ref": "#/$defs/Value" },
            "height": { "$ref": "#/$defs/Value" },
            "angle": { "$ref": "#/$defs/Value" },
            "corner_radius": { "$ref": "#/$defs/Value" }
          },
          "required": ["shape", "center", "width", "height"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "shape": { "const": "circle" },
            "op": { "$ref": "#/$defs/ShapeOp" },
            "center": { "$ref": "#/$defs/Point2" },
            "diameter": { "$ref": "#/$defs/Value" }
          },
          "required": ["shape", "center", "diameter"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "shape": { "const": "slot" },
            "op": { "$ref": "#/$defs/ShapeOp" },
            "center": { "$ref": "#/$defs/Point2" },
            "length": { "$ref": "#/$defs/Value" },
            "width": { "$ref": "#/$defs/Value" },
            "angle": { "$ref": "#/$defs/Value" }
          },
          "required": ["shape", "center", "length", "width"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "shape": { "const": "regular_polygon" },
            "op": { "$ref": "#/$defs/ShapeOp" },
            "center": { "$ref": "#/$defs/Point2" },
            "sides": { "type": "integer", "minimum": 3, "maximum": 64 },
            "diameter": { "$ref": "#/$defs/Value" },
            "angle": { "$ref": "#/$defs/Value" }
          },
          "required": ["shape", "center", "sides", "diameter"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "shape": { "const": "polygon" },
            "op": { "$ref": "#/$defs/ShapeOp" },
            "points": { "type": "array", "minItems": 3, "maxItems": 500, "items": { "$ref": "#/$defs/Point2" } }
          },
          "required": ["shape", "points"],
          "additionalProperties": false
        }
      ]
    },
    "Sketch": {
      "type": "object",
      "properties": {
        "id": { "$ref": "#/$defs/Name" },
        "plane": { "$ref": "#/$defs/Plane" },
        "shapes": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "$ref": "#/$defs/Shape" } }
      },
      "required": ["id", "plane", "shapes"],
      "additionalProperties": false
    },
    "Mode": { "enum": ["add", "cut", "intersect", "body"] },
    "Extreme": {
      "type": "object",
      "properties": {
        "axis": { "$ref": "#/$defs/Axis" },
        "side": { "enum": ["min", "max"] }
      },
      "required": ["axis", "side"],
      "additionalProperties": false
    },
    "Box": {
      "type": "object",
      "properties": {
        "min": { "$ref": "#/$defs/Point3" },
        "max": { "$ref": "#/$defs/Point3" }
      },
      "required": ["min", "max"],
      "additionalProperties": false
    },
    "EdgeSelector": {
      "type": "object",
      "properties": {
        "created_by": { "$ref": "#/$defs/Name" },
        "kind": { "enum": ["line", "circle", "any"] },
        "parallel_to": { "$ref": "#/$defs/Axis" },
        "extreme": { "$ref": "#/$defs/Extreme" },
        "within": { "$ref": "#/$defs/Box" }
      },
      "minProperties": 1,
      "additionalProperties": false
    },
    "FaceSelector": {
      "type": "object",
      "properties": {
        "created_by": { "$ref": "#/$defs/Name" },
        "kind": { "enum": ["plane", "cylinder", "any"] },
        "normal": { "$ref": "#/$defs/Direction" },
        "extreme": { "$ref": "#/$defs/Extreme" },
        "within": { "$ref": "#/$defs/Box" }
      },
      "minProperties": 1,
      "additionalProperties": false
    },
    "Feature": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "box" },
            "mode": { "$ref": "#/$defs/Mode" },
            "size": { "$ref": "#/$defs/Point3" },
            "at": { "$ref": "#/$defs/Point3" },
            "anchor": { "enum": ["min", "center", "bottom_center"] }
          },
          "required": ["id", "type", "size", "at"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "cylinder" },
            "mode": { "$ref": "#/$defs/Mode" },
            "diameter": { "$ref": "#/$defs/Value" },
            "height": { "$ref": "#/$defs/Value" },
            "at": { "$ref": "#/$defs/Point3" },
            "axis": { "$ref": "#/$defs/Axis" }
          },
          "required": ["id", "type", "diameter", "height", "at"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "cone" },
            "mode": { "$ref": "#/$defs/Mode" },
            "bottom_diameter": { "$ref": "#/$defs/Value" },
            "top_diameter": { "$ref": "#/$defs/Value" },
            "height": { "$ref": "#/$defs/Value" },
            "at": { "$ref": "#/$defs/Point3" },
            "axis": { "$ref": "#/$defs/Axis" }
          },
          "required": ["id", "type", "bottom_diameter", "top_diameter", "height", "at"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "sphere" },
            "mode": { "$ref": "#/$defs/Mode" },
            "diameter": { "$ref": "#/$defs/Value" },
            "at": { "$ref": "#/$defs/Point3" }
          },
          "required": ["id", "type", "diameter", "at"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "extrude" },
            "mode": { "$ref": "#/$defs/Mode" },
            "sketch": { "$ref": "#/$defs/Name" },
            "distance": { "$ref": "#/$defs/Value" },
            "direction": { "enum": ["normal", "reverse", "both"] }
          },
          "required": ["id", "type", "sketch", "distance"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "revolve" },
            "mode": { "$ref": "#/$defs/Mode" },
            "sketch": { "$ref": "#/$defs/Name" },
            "axis": { "enum": ["u", "v"] },
            "angle": { "$ref": "#/$defs/Value" }
          },
          "required": ["id", "type", "sketch", "axis"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "import" },
            "mode": { "$ref": "#/$defs/Mode" },
            "reference": { "$ref": "#/$defs/Name" }
          },
          "required": ["id", "type", "reference"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "hole" },
            "positions": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "$ref": "#/$defs/Point3" } },
            "axis": { "$ref": "#/$defs/Direction" },
            "diameter": { "$ref": "#/$defs/Value" },
            "depth": { "oneOf": [{ "$ref": "#/$defs/Value" }, { "const": "through" }] },
            "counterbore": {
              "type": "object",
              "properties": {
                "diameter": { "$ref": "#/$defs/Value" },
                "depth": { "$ref": "#/$defs/Value" }
              },
              "required": ["diameter", "depth"],
              "additionalProperties": false
            },
            "countersink": {
              "type": "object",
              "properties": {
                "diameter": { "$ref": "#/$defs/Value" },
                "angle": { "$ref": "#/$defs/Value" }
              },
              "required": ["diameter", "angle"],
              "additionalProperties": false
            }
          },
          "required": ["id", "type", "positions", "axis", "diameter", "depth"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "fillet" },
            "edges": { "$ref": "#/$defs/EdgeSelector" },
            "radius": { "$ref": "#/$defs/Value" }
          },
          "required": ["id", "type", "edges", "radius"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "chamfer" },
            "edges": { "$ref": "#/$defs/EdgeSelector" },
            "distance": { "$ref": "#/$defs/Value" }
          },
          "required": ["id", "type", "edges", "distance"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "shell" },
            "open_faces": { "$ref": "#/$defs/FaceSelector" },
            "thickness": { "$ref": "#/$defs/Value" }
          },
          "required": ["id", "type", "open_faces", "thickness"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "linear_pattern" },
            "source": { "$ref": "#/$defs/Names" },
            "direction": { "$ref": "#/$defs/Point3" },
            "spacing": { "$ref": "#/$defs/Value" },
            "count": { "$ref": "#/$defs/Count" }
          },
          "required": ["id", "type", "source", "direction", "spacing", "count"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "circular_pattern" },
            "source": { "$ref": "#/$defs/Names" },
            "axis": {
              "type": "object",
              "properties": {
                "origin": { "$ref": "#/$defs/Point3" },
                "direction": { "$ref": "#/$defs/Axis" }
              },
              "required": ["origin", "direction"],
              "additionalProperties": false
            },
            "count": { "$ref": "#/$defs/Count" },
            "angle": { "$ref": "#/$defs/Value" }
          },
          "required": ["id", "type", "source", "axis", "count"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "mirror" },
            "source": { "$ref": "#/$defs/Names" },
            "plane": { "$ref": "#/$defs/Plane" }
          },
          "required": ["id", "type", "source", "plane"],
          "additionalProperties": false
        },
        {
          "type": "object",
          "properties": {
            "id": { "$ref": "#/$defs/Name" },
            "type": { "const": "boolean" },
            "operation": { "enum": ["add", "cut", "intersect"] },
            "bodies": { "$ref": "#/$defs/Names" }
          },
          "required": ["id", "type", "operation", "bodies"],
          "additionalProperties": false
        }
      ]
    }
  }
}
```

## Examples
Both examples validate against the schema above and pass the semantic checks; P1-08 builds them in its tests and checks their volume and bounding box.

### L-bracket
A 60 × 40 × 40 mm bracket, 5 mm thick, with a rounded inner corner and two M5 clearance holes in each leg. Changing `width`, `depth`, `height` or `thickness` moves the holes and the fillet with it. Bounding box 60 × 40 × 40 mm.

```json
{
  "schema_version": 1,
  "units": "mm",
  "name": "L-bracket",
  "description": "A 90-degree bracket with two holes in each leg.",
  "parameters": {
    "width": { "value": 60, "unit": "mm", "min": 20, "max": 200, "key": true, "description": "Along X." },
    "depth": { "value": 40, "unit": "mm", "min": 15, "max": 150, "key": true, "description": "The base leg, along Y." },
    "height": { "value": 40, "unit": "mm", "min": 15, "max": 150, "key": true, "description": "The wall leg, along Z." },
    "thickness": { "value": 5, "unit": "mm", "min": 2, "max": 15, "key": true },
    "hole_d": { "value": 5.5, "unit": "mm", "min": 2, "max": 12, "key": true, "description": "M5 clearance." },
    "hole_inset": { "value": 12, "unit": "mm", "min": 5, "max": 50, "description": "From each end, along X." },
    "inner_fillet": { "value": 4, "unit": "mm", "min": 0.5, "max": 10 }
  },
  "features": [
    {
      "id": "base",
      "type": "box",
      "size": [{ "param": "width" }, { "param": "depth" }, { "param": "thickness" }],
      "at": [0, 0, 0]
    },
    {
      "id": "wall",
      "type": "box",
      "size": [{ "param": "width" }, { "param": "thickness" }, { "param": "height" }],
      "at": [0, 0, 0]
    },
    {
      "id": "inner_round",
      "type": "fillet",
      "radius": { "param": "inner_fillet" },
      "edges": {
        "kind": "line",
        "parallel_to": "X",
        "within": {
          "min": [-1, { "op": "sub", "args": [{ "param": "thickness" }, 0.01] }, { "op": "sub", "args": [{ "param": "thickness" }, 0.01] }],
          "max": [
            { "op": "add", "args": [{ "param": "width" }, 1] },
            { "op": "add", "args": [{ "param": "thickness" }, 0.01] },
            { "op": "add", "args": [{ "param": "thickness" }, 0.01] }
          ]
        }
      }
    },
    {
      "id": "base_holes",
      "type": "hole",
      "axis": "-Z",
      "diameter": { "param": "hole_d" },
      "depth": "through",
      "positions": [
        [
          { "param": "hole_inset" },
          { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "depth" }] }, 2] },
          { "param": "thickness" }
        ],
        [
          { "op": "sub", "args": [{ "param": "width" }, { "param": "hole_inset" }] },
          { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "depth" }] }, 2] },
          { "param": "thickness" }
        ]
      ]
    },
    {
      "id": "wall_holes",
      "type": "hole",
      "axis": "+Y",
      "diameter": { "param": "hole_d" },
      "depth": "through",
      "positions": [
        [
          { "param": "hole_inset" },
          0,
          { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "height" }] }, 2] }
        ],
        [
          { "op": "sub", "args": [{ "param": "width" }, { "param": "hole_inset" }] },
          0,
          { "op": "div", "args": [{ "op": "add", "args": [{ "param": "thickness" }, { "param": "height" }] }, 2] }
        ]
      ]
    }
  ]
}
```

### Knob
A 30 mm knob, 15 mm high, for a 6 mm D-shaft: a revolved body with a bevelled top, a chamfered bottom edge, 24 grip grooves round the rim and a D-shaped bore. Bounding box 30 × 30 × 15 mm.

```json
{
  "schema_version": 1,
  "units": "mm",
  "name": "Control knob",
  "description": "A knob for a 6 mm D-shaft, with grip grooves.",
  "parameters": {
    "knob_d": { "value": 30, "unit": "mm", "min": 15, "max": 80, "key": true },
    "height": { "value": 15, "unit": "mm", "min": 8, "max": 40, "key": true },
    "shaft_d": { "value": 6.2, "unit": "mm", "min": 3, "max": 12, "key": true, "description": "A 6 mm D-shaft with 0.2 mm clearance." },
    "shaft_flat": { "value": 1.6, "unit": "mm", "min": 0.5, "max": 5, "description": "From the shaft's centre to its flat, with clearance." },
    "shaft_depth": { "value": 12, "unit": "mm", "min": 4, "max": 35 },
    "grooves": { "value": 24, "unit": "count", "min": 6, "max": 60, "key": true },
    "groove_d": { "value": 3, "unit": "mm", "min": 1, "max": 6 }
  },
  "sketches": [
    {
      "id": "profile",
      "plane": { "base": "XZ" },
      "shapes": [
        {
          "shape": "polygon",
          "points": [
            [0, 0],
            [{ "op": "div", "args": [{ "param": "knob_d" }, 2] }, 0],
            [{ "op": "div", "args": [{ "param": "knob_d" }, 2] }, { "op": "sub", "args": [{ "param": "height" }, 3] }],
            [{ "op": "sub", "args": [{ "op": "div", "args": [{ "param": "knob_d" }, 2] }, 2] }, { "param": "height" }],
            [0, { "param": "height" }]
          ]
        }
      ]
    },
    {
      "id": "d_shaft",
      "plane": { "base": "XY" },
      "shapes": [
        { "shape": "circle", "center": [0, 0], "diameter": { "param": "shaft_d" } },
        {
          "shape": "rectangle",
          "op": "subtract",
          "center": [0, { "op": "add", "args": [{ "param": "shaft_flat" }, 5] }],
          "width": 20,
          "height": 10
        }
      ]
    }
  ],
  "features": [
    { "id": "body", "type": "revolve", "sketch": "profile", "axis": "v", "angle": 360 },
    {
      "id": "bottom_edge",
      "type": "chamfer",
      "distance": 0.6,
      "edges": { "kind": "circle", "extreme": { "axis": "Z", "side": "min" } }
    },
    {
      "id": "groove",
      "type": "cylinder",
      "mode": "cut",
      "diameter": { "param": "groove_d" },
      "height": { "op": "sub", "args": [{ "param": "height" }, 6] },
      "at": [{ "op": "add", "args": [{ "op": "div", "args": [{ "param": "knob_d" }, 2] }, 0.8] }, 0, 3]
    },
    {
      "id": "grip",
      "type": "circular_pattern",
      "source": ["groove"],
      "axis": { "origin": [0, 0, 0], "direction": "Z" },
      "count": { "param": "grooves" }
    },
    { "id": "shaft", "type": "extrude", "mode": "cut", "sketch": "d_shaft", "distance": { "param": "shaft_depth" } }
  ]
}
```

## Mapping to the CAD kernel (informative)
For P1-08: each feature is one build123d operation on the part in algebra mode (`part += solid`, `part -= solid`, `part &= solid`); `body` solids are kept in a dictionary by `id`; sketches become `Sketch` objects on the plane given by the table above (P1-08 checks each `base` against build123d's own `Plane` orientation and maps it explicitly); selectors filter `part.edges()` or `part.faces()` by geometry; `created_by` is the difference between the part's edges or faces after and before that feature, compared by geometry. A document whose only feature is one `import` of a mesh in `add` mode (a scan printed as it is) is built on the mesh path without the CAD kernel, and has no STEP export (`photos-to-cad.md`, "Modeling"). A `split` runs on the finished part's tessellation with manifold3d on both paths (cuts by plane, joints as booleans), so pieces are meshes: an STL each and the `plate` 3MF, never STEP.

## Tests
- P1-03: both examples parse in Rust and Python and match the JSON Schema; each refusal case below is refused with its code.
- P1-08: both examples build, with the bounding boxes above and their expected volumes; every feature `type` and `shape` has its own test; each check of "Checking and refusal" has a refusal case (at least: an unknown field, a duplicate key, an unknown `type`, a forward reference, a parameter outside its bounds, a division by zero, an expression 9 deep, 201 features, a fillet too large, a selector that matches nothing) that fails before or in the kernel as stated; and the source check under "What the worker never does". Split: the L-bracket with `width` 300 and `thickness` 15, with 3 mm pins, against a 220 × 220 × 250 mm target splits `auto` into two pieces that each fit, with pins and holes `clearance` apart (the example's 5 mm legs leave no room for a joint twice its diameter inside the cut face: there, `joint_not_placed`); each joint kind; a `planes` split; `split_impossible` and `split_no_target`.
- P1-09: `update_design` with each of the three revision forms; a stale `base_version` is `version_conflict`; an invalid result stores nothing.
- P1-21: the shared semantic cases give the same errors from the server's check (Rust) and the worker's (Python), a division by zero among them; `update_design` refuses such a document, or a `parameters` revision that makes one, and stores nothing.
