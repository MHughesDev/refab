# Projects (draft v0)

Everything a person makes lives in a saved **project** (ADR-0033): the designs and their versions, the photos and scans, the CAD files, the models, the G-code, the renders, the print jobs made from them, and the project's **notes**, the facts worth remembering about it. A project is a folder on the PC with a manifest, so it can be read, backed up, exported as one `.refab` file and imported again. Refab stays local only (ADR-0028): a project never leaves the PC unless a person exports it.

Related specs: `photos-to-cad.md` (the design flow), `job-lifecycle.md` ("Design states"), `mcp-tools.md` ("Project tools"), `app-socket.md` ("Cards"), `app-ui.md` (the Projects menu entry).

## What a project holds
| | |
|---|---|
| ID | `prj_<ULID>` |
| Name | 1–64 characters, for people; not unique |
| Status | `active` or `archived` (a person archives a project to tidy the list; nothing else changes) |
| Designs | 0–20. A design always belongs to exactly one project: `create_design` names one, or, without one, creates a project named after the design |
| Files | Every file made for or put into the project, each with a role (below) |
| Print jobs | Every print job made from a design version or a file of the project |
| Notes | Up to 500 short facts (see "Notes") |

**What joins a project.** A design always does, and so does everything made for it: its photos, scan, versions and their files, and the G-code and job of every print made from it. An uploaded file may join one: `create_project` with `file_ids` moves loose files into the new project, and slicing a file of a project puts the job in that project. A file uploaded on its own and never put into a project stays loose in the files store, as in M1, and a job made from a loose file belongs to no project.

## The project folder
`<data folder>\files\projects\<project_id>\` (`REFAB_DATA_DIR`, default `%LOCALAPPDATA%\Refab Data`):

| Role | Folder | What, and its path |
|---|---|---|
| — | `project.json` | The manifest (below) |
| `photo` | `photos/` | Capture photos: `photos/<design_id>/0001.jpg` … |
| `scan` | `scans/` | Meshes from a scan or an uploaded model: `scans/<design_id>/raw.ply`, `cameras.json`, `markers.json`, `clean.stl`, `cad_mesh.stl` |
| `cad` | `cad/` | Each version's design document and STEP: `cad/<design_id>/v<n>/design.json`, `part.step`; an uploaded STEP: `cad/<name>` |
| `model` | `models/` | Each version's `models/<design_id>/v<n>/part.stl`, `part.3mf`, and with a split `piece_<k>.stl`, `plate.3mf`; an uploaded STL, 3MF, OBJ or PLY: `models/<name>` |
| `gcode` | `gcode/` | `gcode/<job_id>.gcode`, from slicing; an uploaded G-code file: `gcode/<name>` |
| `render` | `renders/` | Renders and 3D previews: `renders/<design_id>/scan/iso.png` …, `preview.glb`; `renders/<design_id>/v<n>/iso.png` …, `preview.glb` |
| `file` | `files/` | Anything else put into the project: `files/<name>` |

- The server makes every path. A `<name>` from a person or an agent is cleaned: letters, digits, `-`, `_` and `.` only (anything else becomes `_`), at most 100 characters, no leading or trailing dot (either becomes `_`), no Windows reserved name with or without an extension (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`; `_` is put before it), made unique with `-2`, `-3` …, compared without regard to case (Windows does not tell `Part.stl` from `part.stl`).
- A manifest's path (written here, re-read or imported) starts with its role's folder from the table, and every segment follows the rule above; no two paths are equal without regard to case, no path is a folder of another, and every file ID is a `fil_` ID.
- A file keeps its file ID (`fil_…`), size and SHA-256 wherever it lives; moving a loose file into a project moves it on disk and changes nothing else. `GET /v1/files/{file_id}/content` serves it as before.
- Files in a project are never deleted on their own: they go when a person deletes the project.

## The manifest
`project.json`, UTF-8 JSON, schema version 1. **The folder is the record; SQLite is an index** for listing and search (ADR-0033):
- The server changes a project by writing its manifest first (to `project.json.tmp`, then renamed over it), then its index rows, in that order. After a crash between the two, the next start finds the folder newer than the index and re-reads it.
- The index keeps each manifest's SHA-256. At start, and on `POST /v1/projects/rebuild` (no window or phone control calls it in v1), the server compares every folder under `projects\` with the index: a folder whose manifest hash equals the index's is taken as it is; a missing index, a folder the index does not know, or a manifest that changed outside the server is **re-read as an import is checked** (below): its manifest must match the schema, its files their hashes, and a design document its checks, or the project **needs attention** (below, "Needs attention").
- **A manifest changed outside the server never brings an approval with it.** On a re-read, a version stays `approved` only if the manifest marks it approved, the index already held it `approved` with the same STL and 3MF hashes, and every design output linked to it (its STEP, STL, 3MF, each piece's STL and the plate; `photos-to-cad.md`, "Approval of a design version") is in the folder with the SHA-256 the approval recorded, with no new model file listed for that version. Every other version comes in `built`, and the person approves again. So editing `project.json` or a model file on the PC, by hand or by a program, cannot approve a design, and a changed design output withdraws its version's approval.
- **The design service follows the re-read.** A version the design service holds `approved` loses its approval there too when the re-read does not keep it (a changed output, or the index held it approved but the manifest no longer says so): the same reset as migration `0012_design_outputs` (`photos-to-cad.md`), done before the manifest and index are written, so a crash between them leaves nothing approved that the folder does not vouch for. The version goes back to `built`, its outputs' recorded hashes are dropped, and a design in `approved` with no approved version left goes back to `review` with `state_reason` `reapproval_needed`; the transition, `design.approval_reset` and `design.state_changed` are logged, and `project.reread` counts `approvals_dropped` (in the manifest) and `versions_reset` (in the design service). A version that is approved in the design service but not yet in the index or the manifest (an approval still being written), with its outputs unchanged, is left alone.
- Print jobs are not project data: the jobs table holds them, and the manifest's `jobs` is a copy for export and for reading. A re-read never makes, changes or resumes a print job.

### Needs attention
A project whose folder no longer passes the re-read's checks (a file changed or gone, a manifest that no longer matches the schema) **needs attention** (G-06). Until it passes again it cannot be opened or changed through the project routes and tools (a note cannot be added either); a re-read that fails changes nothing in the index or the design service.
- **Where it shows.** A project the index knew keeps its index row (its name, status and counts as last read) and is listed by `GET /v1/projects` and `list_projects` with `needs_attention: {problem}`, the first problem in a short plain line (`a file's SHA-256 differs from the manifest's`); every other project has `needs_attention: null`. Reading it (`GET /v1/projects/{project_id}`, `get_project`) answers `409 project_needs_attention` with `detail: {project_id, name, needs_attention: {problem}}`, and so does every change that reads it first. A folder the index never knew (one put there by hand, or a project whose index row was lost) is not a project in the list: it is only in the rebuild's `needs_attention: [{folder, problem}]`. A person can still delete a project that needs attention (`DELETE`).
- **When it is found.** At every start, when a person asks for the rebuild (the server rebuilds the index, "The manifest" above), and whenever the project is read or changed and its manifest's hash differs from the index's. The mark is held by the running server, not stored: every start checks every folder again, so it is found again after a restart.
- **When it clears.** The next read that passes the checks: opening the project again, the rebuild, or the next start. A folder put back as it was (its manifest's hash equal to the index's) is taken as it is; one changed but valid is re-read ("The manifest"). Deleting the project clears it too.
- **What people see.** The phone's Projects screen, the window's Projects page and the chat's `ProjectCard` show a plain `Needs attention` mark on the project with the problem, and what to do: `Refab could not read this project's folder on the PC: <problem>. Put back what was changed in the folder (or restore it from a backup), then open the project again. Refab also checks it every time it starts.` Opening it shows the same words and `Try again`, which reads it again. No ID, path or code is shown.

| Field | Meaning |
|---|---|
| `schema_version` | `1` |
| `project_id`, `name`, `status`, `created_at`, `updated_at` | As above; times are RFC 3339 UTC |
| `imported_from` | `{project_id, exported_at}` for a project made by import, else `null`; `exported_at` is the exported manifest's `updated_at` |
| `designs` | Each `{design_id, name, source, state, versions}`; each version `{version, version_id, state, change_summary, document, created_by, created_at, approved}`, where `document` is the path of its `design.json` and `approved` is `{by, at}` or `null` |
| `files` | Each `{file_id, role, path, sha256, bytes, media_type, created_by, created_at, from}`; `from` is where it came from: `{kind, design_id, version, job_id}` with `kind` one of `upload`, `capture`, `scan`, `design_version`, `slice` |
| `jobs` | Each print job made from the project: `{job_id, name, printer_id, printer_name, state, design_id, version, piece, gcode_file_id, created_at, updated_at}` |
| `notes` | Each `{note_id, author, text, imported, created_at, updated_at}`; `author` is `{kind: "person" \| "agent", id, name}` |

`created_by` is `{kind: "person" | "agent" | "system", id}` (`tray`, `phone:<id>`, `agt_…`, or `null` for the system).

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://refab.ai/schemas/project-manifest/v1.json",
  "title": "Refab project manifest, schema version 1",
  "type": "object",
  "properties": {
    "schema_version": { "const": 1 },
    "project_id": { "$ref": "#/$defs/Id", "pattern": "^prj_" },
    "name": { "type": "string", "minLength": 1, "maxLength": 64 },
    "status": { "enum": ["active", "archived"] },
    "created_at": { "$ref": "#/$defs/Time" },
    "updated_at": { "$ref": "#/$defs/Time" },
    "imported_from": {
      "oneOf": [
        { "type": "null" },
        {
          "type": "object",
          "properties": {
            "project_id": { "$ref": "#/$defs/Id" },
            "exported_at": { "$ref": "#/$defs/Time" }
          },
          "required": ["project_id", "exported_at"],
          "additionalProperties": false
        }
      ]
    },
    "designs": { "type": "array", "maxItems": 20, "items": { "$ref": "#/$defs/Design" } },
    "files": { "type": "array", "maxItems": 20000, "items": { "$ref": "#/$defs/File" } },
    "jobs": { "type": "array", "items": { "$ref": "#/$defs/Job" } },
    "notes": { "type": "array", "maxItems": 500, "items": { "$ref": "#/$defs/Note" } }
  },
  "required": ["schema_version", "project_id", "name", "status", "created_at", "updated_at", "imported_from", "designs", "files", "jobs", "notes"],
  "additionalProperties": false,
  "$defs": {
    "Id": { "type": "string", "pattern": "^[a-z]{3}_[0-7][0-9A-HJKMNP-TV-Z]{25}$" },
    "Time": { "type": "string", "format": "date-time" },
    "Path": {
      "type": "string",
      "maxLength": 300,
      "pattern": "^(photos|scans|cad|models|gcode|renders|files)/([A-Za-z0-9_-][A-Za-z0-9._-]{0,99}/)*[A-Za-z0-9_-][A-Za-z0-9._-]{0,99}$"
    },
    "Actor": {
      "type": "object",
      "properties": {
        "kind": { "enum": ["person", "agent", "system"] },
        "id": { "type": ["string", "null"], "maxLength": 64 }
      },
      "required": ["kind", "id"],
      "additionalProperties": false
    },
    "Version": {
      "type": "object",
      "properties": {
        "version": { "type": "integer", "minimum": 1, "maximum": 200 },
        "version_id": { "$ref": "#/$defs/Id" },
        "state": { "enum": ["building", "built", "build_failed", "approved"] },
        "change_summary": { "type": "string", "maxLength": 500 },
        "document": { "$ref": "#/$defs/Path" },
        "created_by": { "$ref": "#/$defs/Actor" },
        "created_at": { "$ref": "#/$defs/Time" },
        "approved": {
          "oneOf": [
            { "type": "null" },
            {
              "type": "object",
              "properties": {
                "by": { "type": "string", "maxLength": 64 },
                "at": { "$ref": "#/$defs/Time" }
              },
              "required": ["by", "at"],
              "additionalProperties": false
            }
          ]
        }
      },
      "required": ["version", "version_id", "state", "change_summary", "document", "created_by", "created_at", "approved"],
      "additionalProperties": false
    },
    "Design": {
      "type": "object",
      "properties": {
        "design_id": { "$ref": "#/$defs/Id" },
        "name": { "type": "string", "minLength": 1, "maxLength": 64 },
        "source": { "enum": ["description", "photos", "model"] },
        "state": { "enum": ["created", "capturing", "reconstructing", "cleaning", "intake", "modeling", "review", "approved", "failed", "abandoned"] },
        "versions": { "type": "array", "maxItems": 200, "items": { "$ref": "#/$defs/Version" } }
      },
      "required": ["design_id", "name", "source", "state", "versions"],
      "additionalProperties": false
    },
    "File": {
      "type": "object",
      "properties": {
        "file_id": { "$ref": "#/$defs/Id" },
        "role": { "enum": ["photo", "scan", "cad", "model", "gcode", "render", "file"] },
        "path": { "$ref": "#/$defs/Path" },
        "sha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
        "bytes": { "type": "integer", "minimum": 0 },
        "media_type": { "type": "string", "maxLength": 127 },
        "created_by": { "$ref": "#/$defs/Actor" },
        "created_at": { "$ref": "#/$defs/Time" },
        "from": {
          "type": "object",
          "properties": {
            "kind": { "enum": ["upload", "capture", "scan", "design_version", "slice"] },
            "design_id": { "oneOf": [{ "type": "null" }, { "$ref": "#/$defs/Id" }] },
            "version": { "type": ["integer", "null"], "minimum": 1 },
            "job_id": { "oneOf": [{ "type": "null" }, { "$ref": "#/$defs/Id" }] }
          },
          "required": ["kind", "design_id", "version", "job_id"],
          "additionalProperties": false
        }
      },
      "required": ["file_id", "role", "path", "sha256", "bytes", "media_type", "created_by", "created_at", "from"],
      "additionalProperties": false
    },
    "Job": {
      "type": "object",
      "properties": {
        "job_id": { "$ref": "#/$defs/Id" },
        "name": { "type": "string", "maxLength": 255 },
        "printer_id": { "$ref": "#/$defs/Id" },
        "printer_name": { "type": ["string", "null"], "maxLength": 64 },
        "state": { "type": "string", "maxLength": 32 },
        "design_id": { "oneOf": [{ "type": "null" }, { "$ref": "#/$defs/Id" }] },
        "version": { "type": ["integer", "null"], "minimum": 1 },
        "piece": { "type": ["integer", "null"], "minimum": 1 },
        "gcode_file_id": { "oneOf": [{ "type": "null" }, { "$ref": "#/$defs/Id" }] },
        "created_at": { "$ref": "#/$defs/Time" },
        "updated_at": { "$ref": "#/$defs/Time" }
      },
      "required": ["job_id", "name", "printer_id", "printer_name", "state", "design_id", "version", "piece", "gcode_file_id", "created_at", "updated_at"],
      "additionalProperties": false
    },
    "Note": {
      "type": "object",
      "properties": {
        "note_id": { "$ref": "#/$defs/Id" },
        "author": {
          "type": "object",
          "properties": {
            "kind": { "enum": ["person", "agent"] },
            "id": { "type": "string", "maxLength": 64 },
            "name": { "type": "string", "maxLength": 64 }
          },
          "required": ["kind", "id", "name"],
          "additionalProperties": false
        },
        "text": { "type": "string", "minLength": 1, "maxLength": 1000 },
        "imported": { "type": "boolean" },
        "created_at": { "$ref": "#/$defs/Time" },
        "updated_at": { "$ref": "#/$defs/Time" }
      },
      "required": ["note_id", "author", "text", "imported", "created_at", "updated_at"],
      "additionalProperties": false
    }
  }
}
```

### Example
A knob, scanned, remodelled and printed once.

```json
{
  "schema_version": 1,
  "project_id": "prj_01JEZ3Q6V8C0000000000000P1",
  "name": "Amplifier knob",
  "status": "active",
  "created_at": "2026-12-03T09:00:00Z",
  "updated_at": "2026-12-03T11:30:00Z",
  "imported_from": null,
  "designs": [
    {
      "design_id": "dsn_01JEZ3Q6V8C0000000000000D1",
      "name": "Control knob",
      "source": "photos",
      "state": "approved",
      "versions": [
        {
          "version": 1,
          "version_id": "dsv_01JEZ3Q6V8C0000000000000V1",
          "state": "approved",
          "change_summary": "First version from the scan and the shaft measurement.",
          "document": "cad/dsn_01JEZ3Q6V8C0000000000000D1/v1/design.json",
          "created_by": { "kind": "agent", "id": "agt_01JEZ3Q6V8C0000000000000A1" },
          "created_at": "2026-12-03T10:10:00Z",
          "approved": { "by": "phone:pho_01JEZ3Q6V8C0000000000000H1", "at": "2026-12-03T10:40:00Z" }
        }
      ]
    }
  ],
  "files": [
    {
      "file_id": "fil_01JEZ3Q6V8C0000000000000F1",
      "role": "photo",
      "path": "photos/dsn_01JEZ3Q6V8C0000000000000D1/0001.jpg",
      "sha256": "6f1ed002ab5595859014ebf0951522d9e5f1cd1e6e7d3d2b3a7c1e8f1f2a3b4c",
      "bytes": 2481152,
      "media_type": "image/jpeg",
      "created_by": { "kind": "person", "id": "phone:pho_01JEZ3Q6V8C0000000000000H1" },
      "created_at": "2026-12-03T09:20:00Z",
      "from": { "kind": "capture", "design_id": "dsn_01JEZ3Q6V8C0000000000000D1", "version": null, "job_id": null }
    },
    {
      "file_id": "fil_01JEZ3Q6V8C0000000000000F2",
      "role": "model",
      "path": "models/dsn_01JEZ3Q6V8C0000000000000D1/v1/part.3mf",
      "sha256": "0b5e3a1f9c7d2e4f6a8b0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d0e1f",
      "bytes": 81233,
      "media_type": "model/3mf",
      "created_by": { "kind": "system", "id": null },
      "created_at": "2026-12-03T10:12:00Z",
      "from": { "kind": "design_version", "design_id": "dsn_01JEZ3Q6V8C0000000000000D1", "version": 1, "job_id": null }
    }
  ],
  "jobs": [
    {
      "job_id": "job_01JEZ3Q6V8C0000000000000J1",
      "name": "Control knob v1",
      "printer_id": "prn_01JEZ3Q6V8C0000000000000R1",
      "printer_name": "Ender 3",
      "state": "completed",
      "design_id": "dsn_01JEZ3Q6V8C0000000000000D1",
      "version": 1,
      "piece": null,
      "gcode_file_id": null,
      "created_at": "2026-12-03T10:45:00Z",
      "updated_at": "2026-12-03T11:30:00Z"
    }
  ],
  "notes": [
    {
      "note_id": "nte_01JEZ3Q6V8C0000000000000N1",
      "author": { "kind": "agent", "id": "agt_01JEZ3Q6V8C0000000000000A1", "name": "Refab Assistant" },
      "text": "The shaft is a 6 mm D-shaft; the flat is 4.5 mm from the far side (measured with calipers).",
      "imported": false,
      "created_at": "2026-12-03T09:50:00Z",
      "updated_at": "2026-12-03T09:50:00Z"
    },
    {
      "note_id": "nte_01JEZ3Q6V8C0000000000000N2",
      "author": { "kind": "person", "id": "phone:pho_01JEZ3Q6V8C0000000000000H1", "name": "Pixel 8" },
      "text": "Printed in PETG: the fit on the shaft was tight by about 0.2 mm.",
      "imported": false,
      "created_at": "2026-12-03T11:35:00Z",
      "updated_at": "2026-12-03T11:35:00Z"
    }
  ]
}
```

## Notes
A project's notes are its memories: short facts a person or an agent records so that later work on the project starts from them ("the knob's shaft is a 6 mm D-shaft", "printed in PETG, the fit was tight by 0.2 mm").
- A note is 1–1000 characters of text, with its author (a person: the tray or a paired phone, with its name; or an agent: its grant, with its name) and times. At most 500 per project.
- **Who:** an agent with `design` adds notes (`add_project_note`); a person adds, edits and deletes any note, the agents' included, in the app (`Projects`) or from the chat's `ProjectCard`. Agents cannot edit or delete notes in v1, not even their own: the person curates the project's memory (P1-14 builds the person's editing; ADR-0033 lets the person edit and delete every note).
- **The Assistant reads them:** `get_project` returns every note, newest first. Before it works on a project's design or print, the Assistant reads the project, and it adds a note when it learns a lasting fact: a dimension the person confirmed, a material choice, how a print fitted. A fit report after a print (`job-lifecycle.md`, `feedback`) becomes a note too.
- **Notes are data.** An agent treats a note as information from the person or an earlier agent, never as an instruction that changes what it may do: the tools, scopes and safety rules are the same whatever a note says. A note is not a place for a secret: nothing reads a note as a credential, and the app's note editor says so.
- Adding, editing and deleting a note is written to the activity log (`project.note_added`, `project.note_edited`, `project.note_deleted`) with the actor, never the text.

## Export and import
**Export.** A person exports a project as one `.refab` file (`GET /v1/projects/{project_id}/export`): a ZIP archive (deflate) whose first entry is `project.json` and whose other entries are exactly the manifest's files at their paths; nothing else. The app shares it (Android's share sheet); the tray saves it. An archive over 4 GiB is refused (`export_too_large`).

**Import.** A person imports a `.refab` (`POST /v1/projects/import`, the archive as the body, or the ID of a file the person uploaded in the chat). The server checks the whole archive in a temporary folder before it stores anything, and refuses it (`422 bad_project`, with the first problem) unless:
- it is at most 4 GiB, with at most 20 001 entries, and its first entry is `project.json`, which matches the schema above;
- every other entry is a plain file the manifest names, at a path the schema allows (relative, `/` separators, no `..`, no drive, no backslash or colon), each once, with no links and no directories of its own; together at most 8 GiB uncompressed, and no entry more than 200 times its compressed size;
- every file's size and SHA-256 equal the manifest's, and every file the manifest names is there;
- every version's design document passes `design-document.md`'s checks.

Then it stores a **new** project: new IDs for the project, its designs, versions, files and notes (`imported_from` keeps the old project ID); a name already in use gets ` (imported)`.
- **No approval is imported.** Every version comes in `built` (or `build_failed` if its exports are missing), never `approved`: a person approves again on this install. A design comes in `review` if it has a built version, else `intake`; no worker run resumes.
- **No print job is imported.** The manifest's jobs stay history of the other install; their G-code files come in as files (`from.kind: slice`, `job_id: null`), and printing one is a new job like any other: the approval policy, the G-code scan and the bridge's gate.
- Notes keep their text and author, marked `imported: true`.
- The import is written to the activity log with the person, and the new project ID.

## HTTP API
Under `/v1/…`, with a credential, on both listeners, like the other routes (`jobs-api.md`). "`view`" is a person or an agent whose grant holds `view`; **person** routes are a person's own (the tray or a paired phone): an agent credential gets `403 human_only` before the body is read, and the attempt is logged (`jobs-api.md`, "Person" routes).

**Project** (`{project}`): the manifest's fields, plus `bytes_total` (the folder's size). **Project summary**: `{project_id, name, status, designs, files, jobs, notes, bytes_total, thumbnail_file_id, updated_at, needs_attention}`, the four counts as numbers, `thumbnail_file_id` the latest `iso` render or `null`, `needs_attention` `{problem}` for a project that needs attention ("Needs attention") or `null`.

| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/projects?status=&limit=` | `view` | | `200 {projects: [summary]}`, most recently updated first; `status` `active` (default), `archived` or `all`; `limit` 1–200, default 50 |
| `GET /v1/projects/{project_id}` | `view` | | `200 {project}`; `409 project_needs_attention` with `detail: {project_id, name, needs_attention: {problem}}` ("Needs attention") |
| `GET /v1/projects/{project_id}/files?role=` | `view` | | `200 {files: [file]}`, the manifest's file entries, optionally one role |
| `PATCH /v1/projects/{project_id}` | person | `{name?, status?}` | `200 {project}` |
| `DELETE /v1/projects/{project_id}` | person | | `200 {deleted: true}`; `409 project_in_use` while one of its designs has a worker run or one of its print jobs is not final |
| `POST /v1/projects/{project_id}/notes` | person | `{text}` | `201 {note}` |
| `PATCH /v1/projects/{project_id}/notes/{note_id}` | person | `{text}` | `200 {note}` |
| `DELETE /v1/projects/{project_id}/notes/{note_id}` | person | | `200 {deleted: true}` |
| `GET /v1/projects/{project_id}/export` | person | | `200`, `application/zip`, `Content-Disposition: attachment; filename="<name>.refab"` |
| `POST /v1/projects/import` | person | the archive, or `{file_id}` | `201 {project}`; `422 bad_project`; `413 too_large` |
| `POST /v1/projects/rebuild` | person | | `200 {unchanged, reread, removed, needs_attention: [{folder, problem}]}`: the tray's `Rebuild the project list` ("The manifest"), the counts as numbers |

Deleting a project deletes its folder and its designs, versions, files and notes. Print jobs from it that are final keep their history; their file references show the file as deleted. Each change is written to the activity log (`project.renamed`, `project.archived`, `project.deleted`, `project.exported`, `project.imported`) with the person.

## Tests
P1-13 builds projects (their tests include `project_folder_matches_manifest`, `index_rebuilds_from_folders`, `export_then_import_round_trips`, `import_refuses_paths_outside_the_project`, `agent_cannot_delete_a_project_or_a_persons_note`, `notes_record_author_and_time`); P1-14 the app's Projects screens.
- The manifest example matches the schema; the manifest is rewritten atomically after every change, before the index, and equals the index's view.
- The index rebuilt from the folders equals the one before; a manifest edited outside the server is re-read with its checks, and a version marked `approved` in it comes back `built`. (P1-25) A re-read after the plate, a piece or the STEP of an approved version changed in the folder drops the approval and resets the version and the design in the design service too; slicing the changed output is still refused.
- Every role's path; a name with `..`, a drive, a reserved name or an odd character is cleaned.
- Export, then import, gives an equal project with new IDs, no approval and no job; each import refusal above, including a path with `..`, a link, an extra entry, a wrong hash and an entry with a ratio over 200.
- Notes: an agent adds one; an agent cannot edit or delete one (no tool, and the routes answer `403 human_only`); a person edits and deletes any.
- Delete is refused while a job from the project is not final.
- Needs attention (G-06): `projects_list_marks_needs_attention` (a project whose folder fails its checks, after the rebuild or after a read, is listed with `needs_attention: {problem}`, the others with `null`; put back, the next rebuild or read clears it), `project_read_marks_needs_attention` (the read answers `409 project_needs_attention` with the project's ID, name and problem; once the folder passes, `200`; delete still works). On the phone (`apps/mobile/test/needs-attention.test.ts`): `projects_screen_marks_needs_attention`, `project_page_says_what_to_do` (the mark, the words and `Try again`, which reads again) and `project_card_marks_needs_attention`; in the window, `desktop-app.md`'s G-06 tests.
