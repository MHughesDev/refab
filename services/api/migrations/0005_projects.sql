-- Saved projects (P1-13; projects spec, ADR-0033). A project is a folder
-- `files/projects/<project_id>/` with its `project.json` manifest: the
-- folder is the record, and these tables are only its index, for listing
-- and search. They are rebuilt from the folders at start and when a person
-- asks, so nothing here is the only copy of anything. Times are Unix
-- seconds (UTC). No note text is kept here: notes live in the manifest.

-- One row per project folder the server has read. `manifest_sha256` is the
-- SHA-256 of the `project.json` the server last wrote or read: a folder
-- whose manifest has another hash changed outside the server and is read
-- again, with every check an import gets (projects spec, "The manifest").
CREATE TABLE projects (
    project_id         TEXT PRIMARY KEY,
    name               TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    status             TEXT NOT NULL CHECK (status IN ('active', 'archived')),
    manifest_sha256    TEXT NOT NULL CHECK (length(manifest_sha256) = 64),
    designs            INTEGER NOT NULL CHECK (designs >= 0),
    files              INTEGER NOT NULL CHECK (files >= 0),
    notes              INTEGER NOT NULL CHECK (notes >= 0),
    bytes_total        INTEGER NOT NULL CHECK (bytes_total >= 0),
    thumbnail_file_id  TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL
) STRICT;
CREATE INDEX projects_by_update ON projects (status, updated_at);

-- Each design version of each project, as the server last held it. This is
-- what a re-read of a manifest changed outside the server is compared with:
-- a version comes back `approved` only if this table already held it
-- approved with the same STL and 3MF hashes (projects spec; safety policy,
-- "Designs (P1)"). So editing `project.json` can never approve a design.
CREATE TABLE project_versions (
    version_id      TEXT PRIMARY KEY,
    project_id      TEXT NOT NULL REFERENCES projects (project_id) ON DELETE CASCADE,
    design_id       TEXT NOT NULL,
    version         INTEGER NOT NULL CHECK (version BETWEEN 1 AND 200),
    state           TEXT NOT NULL CHECK (state IN ('building', 'built', 'build_failed', 'approved')),
    stl_sha256      TEXT CHECK (stl_sha256 IS NULL OR length(stl_sha256) = 64),
    threemf_sha256  TEXT CHECK (threemf_sha256 IS NULL OR length(threemf_sha256) = 64),
    approved_by     TEXT,
    approved_at     INTEGER
) STRICT;
CREATE INDEX project_versions_project ON project_versions (project_id);

-- Which project a file belongs to (none: a loose file, as in M1). A file of
-- a deleted project that a final print job still names keeps its row, with
-- `deleted_at` set and its bytes gone, so the job's history shows it as
-- deleted (projects spec, "HTTP API").
ALTER TABLE files ADD COLUMN project_id TEXT;
ALTER TABLE files ADD COLUMN deleted_at INTEGER;
CREATE INDEX files_project ON files (project_id);
