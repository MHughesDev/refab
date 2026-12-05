-- The worker host (P1-04; worker-protocol spec, "A run's life"; photos-to-cad
-- spec, "Compute tiers"). Times are Unix seconds (UTC). Nothing here is a
-- secret, and no input's content is kept: only its file ID and hash.

-- One row per worker run: one task on one set of inputs. `request` is what
-- was asked (task, inputs by file ID, params, design, tier), so a run queued
-- or interrupted when the server stopped is started again at the next start.
-- `result` holds the stored outputs (file IDs), the task's data and the
-- warnings of a succeeded run.
CREATE TABLE worker_runs (
    run_id           TEXT PRIMARY KEY,
    task             TEXT NOT NULL,
    design_id        TEXT,
    tier             TEXT NOT NULL CHECK (tier IN ('cuda', 'other_gpu', 'cpu')),
    input_hash       TEXT NOT NULL CHECK (length(input_hash) = 64),
    state            TEXT NOT NULL CHECK (state IN ('queued', 'starting', 'running', 'succeeded', 'failed', 'cancelled')),
    outcome          TEXT,
    message          TEXT,
    attempts         INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    worker_version   TEXT,
    request          TEXT NOT NULL,
    result           TEXT,
    fallback_of      TEXT,
    fallback_run_id  TEXT,
    created_at       INTEGER NOT NULL,
    started_at       INTEGER,
    finished_at      INTEGER
) STRICT;
CREATE INDEX worker_runs_by_hash ON worker_runs (input_hash, state);
CREATE INDEX worker_runs_by_state ON worker_runs (state, created_at);
CREATE INDEX worker_runs_by_design ON worker_runs (design_id);

-- One row per attempt: one process for a run.
CREATE TABLE worker_attempts (
    run_id          TEXT NOT NULL REFERENCES worker_runs (run_id) ON DELETE CASCADE,
    attempt         INTEGER NOT NULL CHECK (attempt >= 1),
    tier            TEXT NOT NULL CHECK (tier IN ('cuda', 'other_gpu', 'cpu')),
    outcome         TEXT,
    worker_version  TEXT,
    started_at      INTEGER NOT NULL,
    finished_at     INTEGER,
    PRIMARY KEY (run_id, attempt)
) STRICT;

-- The worker host's own settings: a person's tier pin (a ceiling; not a
-- safety setting) and the workers' version the last `hello` reported (part
-- of every input hash).
CREATE TABLE worker_host (
    singleton       INTEGER PRIMARY KEY CHECK (singleton = 1),
    pinned_tier     TEXT CHECK (pinned_tier IS NULL OR pinned_tier IN ('other_gpu', 'cpu')),
    worker_version  TEXT NOT NULL DEFAULT ''
) STRICT;
INSERT INTO worker_host (singleton) VALUES (1);
