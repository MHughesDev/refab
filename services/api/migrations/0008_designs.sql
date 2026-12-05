-- Designs (P1-09; job-lifecycle spec, "Design states"; photos-to-cad spec).
-- A design belongs to one project, whose folder holds its files and a copy
-- of its state and versions (projects spec, "The manifest"); these tables
-- hold what the design service needs besides: the intake answers, the
-- scan's numbers, the run in progress and each version's build results.
-- Times are Unix seconds (UTC). `data` is JSON the service writes; nothing
-- in it is a secret, and no photo, render or mesh is kept here, only file
-- IDs and numbers.

CREATE TABLE designs (
    design_id   TEXT PRIMARY KEY,
    project_id  TEXT NOT NULL,
    state       TEXT NOT NULL CHECK (state IN ('created', 'capturing', 'reconstructing', 'cleaning', 'intake',
                                               'modeling', 'review', 'approved', 'failed', 'abandoned')),
    data        TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX designs_by_project ON designs (project_id);
CREATE INDEX designs_by_state ON designs (state, created_at);

-- One row per version: immutable once built, but for its approval. The
-- document is kept whole in `data` (and as `design.json` in the project).
CREATE TABLE design_versions (
    version_id  TEXT PRIMARY KEY,
    design_id   TEXT NOT NULL REFERENCES designs (design_id) ON DELETE CASCADE,
    version     INTEGER NOT NULL CHECK (version BETWEEN 1 AND 200),
    state       TEXT NOT NULL CHECK (state IN ('building', 'built', 'build_failed', 'approved')),
    data        TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    UNIQUE (design_id, version)
) STRICT;

-- Every transition of a design, with its actor (job-lifecycle spec): the
-- activity log has the same as `design.state_changed`.
CREATE TABLE design_transitions (
    design_id   TEXT NOT NULL REFERENCES designs (design_id) ON DELETE CASCADE,
    seq         INTEGER NOT NULL CHECK (seq >= 1),
    from_state  TEXT,
    to_state    TEXT NOT NULL,
    actor_kind  TEXT NOT NULL CHECK (actor_kind IN ('person', 'agent', 'system')),
    actor_id    TEXT,
    reason      TEXT,
    at          INTEGER NOT NULL,
    PRIMARY KEY (design_id, seq)
) STRICT;

-- A design's capture photos, in order (`POST /v1/designs/{id}/photos`).
CREATE TABLE design_photos (
    design_id   TEXT NOT NULL REFERENCES designs (design_id) ON DELETE CASCADE,
    file_id     TEXT NOT NULL,
    idx         INTEGER NOT NULL CHECK (idx >= 1),
    sha256      TEXT NOT NULL CHECK (length(sha256) = 64),
    bytes       INTEGER NOT NULL CHECK (bytes >= 0),
    width_px    INTEGER NOT NULL,
    height_px   INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (design_id, file_id)
) STRICT;
CREATE INDEX design_photos_by_sha ON design_photos (design_id, sha256);
