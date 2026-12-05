-- Slicing with the slicer the user installed (P1-10; job-lifecycle spec,
-- "Slicing"; mcp-tools spec, `slice` and `get_slice`). One row per job made
-- from a model: what was sliced, with which slicer and settings, and what
-- slicing made. Times are Unix seconds (UTC). Nothing here is a secret.
--
-- `plan` is the slicer profile and arguments Refab made for the job (JSON),
-- kept so a retry or a slice restarted after a server restart runs the
-- same thing. `model_file_id` is the model; once done, `gcode_file_id` is
-- the G-code the job prints.
CREATE TABLE slices (
    job_id           TEXT PRIMARY KEY REFERENCES jobs (job_id),
    state            TEXT NOT NULL CHECK (state IN ('slicing', 'done', 'failed')),
    source_kind      TEXT NOT NULL CHECK (source_kind IN ('design_version', 'file')),
    design_id        TEXT,
    version          INTEGER,
    piece            INTEGER,
    model_file_id    TEXT NOT NULL REFERENCES files (file_id),
    model_sha256     TEXT NOT NULL CHECK (length(model_sha256) = 64),
    slicer_name      TEXT CHECK (slicer_name IS NULL OR slicer_name IN ('orcaslicer', 'prusaslicer')),
    slicer_version   TEXT,
    profile          TEXT,
    material         TEXT,
    quality          TEXT,
    plan             TEXT NOT NULL CHECK (json_valid(plan)),
    print_time_s     INTEGER,
    filament_g       REAL,
    filament_mm      REAL,
    nozzle_c         REAL,
    bed_c            REAL,
    layer_height_mm  REAL,
    gcode_file_id    TEXT REFERENCES files (file_id),
    warnings         TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(warnings)),
    error_code       TEXT,
    error_message    TEXT,
    attempts         INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
) STRICT;
CREATE INDEX slices_state ON slices (state);
