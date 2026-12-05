-- Print jobs, approval requests, notifications and the kill switch (M1-10;
-- job-lifecycle spec, jobs-api spec, ADR-0007, ADR-0015, ADR-0023). Times
-- are Unix seconds (UTC). Nothing here holds a secret: never a token, a
-- signed URL or an access code.

-- One row per print job. `state` is a print job state (job-lifecycle spec);
-- every change is also appended to `job_transitions` with its actor.
-- `queue_seq` orders a printer's queue (set once, when the job is first
-- queued). The human approval and the per-print bed-clear confirmation are
-- the person's `usr_…` ID and time, as the token carries them; `command_id`
-- is the job's one open `job.prepare` or `job.start`, so an ack for any
-- other command is never acted on.
CREATE TABLE jobs (
    job_id               TEXT PRIMARY KEY,
    printer_id           TEXT NOT NULL REFERENCES printers (printer_id),
    file_id              TEXT NOT NULL REFERENCES files (file_id),
    name                 TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 255),
    state                TEXT NOT NULL CHECK (state IN (
                             'draft', 'slicing', 'ready', 'awaiting_approval', 'queued',
                             'delivering', 'awaiting_bed_clear', 'starting', 'printing',
                             'paused', 'completed', 'failed', 'cancelled', 'not_delivered')),
    pause_reason         TEXT,
    reason               TEXT,
    held                 INTEGER NOT NULL DEFAULT 0 CHECK (held IN (0, 1)),
    queue_seq            INTEGER,
    gcode_sha256         TEXT NOT NULL CHECK (length(gcode_sha256) = 64),
    facts                TEXT NOT NULL CHECK (json_valid(facts)),
    approval_code        TEXT,
    approval_message     TEXT,
    queued_by_kind       TEXT NOT NULL CHECK (queued_by_kind IN ('person', 'agent', 'system')),
    queued_by_id         TEXT,
    requested_by_kind    TEXT CHECK (requested_by_kind IS NULL OR requested_by_kind IN ('person', 'agent')),
    requested_by_id      TEXT,
    approved_by_user     TEXT,
    approved_by_id       TEXT,
    approved_at          INTEGER,
    bed_clear_by_user    TEXT,
    bed_clear_at         INTEGER,
    command_id           TEXT,
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
) STRICT;
CREATE INDEX jobs_printer_queue ON jobs (printer_id, state, queue_seq);
CREATE INDEX jobs_command ON jobs (command_id);

-- Every state change of every job, with its actor. Append-only.
CREATE TABLE job_transitions (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id       TEXT NOT NULL REFERENCES jobs (job_id),
    from_state   TEXT,
    to_state     TEXT NOT NULL,
    event        TEXT NOT NULL,
    actor_kind   TEXT NOT NULL CHECK (actor_kind IN ('person', 'agent', 'bridge', 'system')),
    actor_id     TEXT,
    reason       TEXT,
    command_id   TEXT,
    at           INTEGER NOT NULL
) STRICT;
CREATE INDEX job_transitions_job ON job_transitions (job_id, seq);

CREATE TRIGGER job_transitions_no_update BEFORE UPDATE ON job_transitions
BEGIN SELECT RAISE(ABORT, 'job_transitions is append-only'); END;
CREATE TRIGGER job_transitions_no_delete BEFORE DELETE ON job_transitions
BEGIN SELECT RAISE(ABORT, 'job_transitions is append-only'); END;

-- Approval requests: one each time a job moves to `awaiting_approval`.
CREATE TABLE approval_requests (
    approval_request_id  TEXT PRIMARY KEY,
    job_id               TEXT NOT NULL REFERENCES jobs (job_id),
    status               TEXT NOT NULL DEFAULT 'pending'
                         CHECK (status IN ('pending', 'approved', 'denied', 'expired')),
    reason_code          TEXT NOT NULL,
    reason_message       TEXT NOT NULL,
    requested_by_kind    TEXT NOT NULL CHECK (requested_by_kind IN ('person', 'agent')),
    requested_by_name    TEXT NOT NULL,
    decided_by_id        TEXT,
    decided_at           INTEGER,
    created_at           INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX approval_requests_one_pending ON approval_requests (job_id) WHERE status = 'pending';

-- Events shown in the app (`GET /v1/notifications`) and on the PC. `seq`
-- orders them; the server keeps the newest 1000.
CREATE TABLE notifications (
    seq                  INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id             TEXT NOT NULL UNIQUE,
    at                   INTEGER NOT NULL,
    kind                 TEXT NOT NULL,
    title                TEXT NOT NULL,
    detail               TEXT,
    job_id               TEXT,
    printer_id           TEXT,
    approval_request_id  TEXT
) STRICT;

-- The kill switch: one row. `suspended_grants` lists the grants it
-- suspended (JSON array), which releasing it restores.
CREATE TABLE kill_switch (
    singleton         INTEGER PRIMARY KEY CHECK (singleton = 1),
    engaged           INTEGER NOT NULL DEFAULT 0 CHECK (engaged IN (0, 1)),
    engaged_at        INTEGER,
    engaged_by        TEXT,
    released_at       INTEGER,
    released_by       TEXT,
    suspended_grants  TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(suspended_grants))
) STRICT;
INSERT INTO kill_switch (singleton, engaged) VALUES (1, 0);
