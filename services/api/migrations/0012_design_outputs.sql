-- Design outputs (P1-24; photos-to-cad spec, "Approval of a design
-- version"; safety policy, "Designs (P1)"). Every model file a design
-- version produced (its STEP, STL, 3MF, each piece's STL and the plate) is
-- linked here to its version by file ID, so slicing it by `file_id` needs
-- that version's approval like slicing it by design. Rows are written by
-- the design service whenever it stores a version, and never removed: a
-- design output can never pass for a plain upload. Nothing here is a secret.
--
-- `output` is the name the approval records it under (`step`, `stl`,
-- `threemf`, `plate`, `piece_<n>`). `built_sha256` is the hash the build
-- made the file with; `approved_sha256` the hash the person's approval
-- recorded for it (none: not approved, or not recorded, so not sliceable).
CREATE TABLE design_outputs (
    file_id          TEXT PRIMARY KEY,
    version_id       TEXT NOT NULL,
    design_id        TEXT NOT NULL,
    output           TEXT NOT NULL CHECK (output IN ('step', 'stl', 'threemf', 'plate')
                                          OR (output GLOB 'piece_[1-9]*' AND length(output) <= 8)),
    built_sha256     TEXT CHECK (built_sha256 IS NULL OR length(built_sha256) = 64),
    approved_sha256  TEXT CHECK (approved_sha256 IS NULL OR length(approved_sha256) = 64)
) STRICT;
CREATE INDEX design_outputs_by_version ON design_outputs (version_id);
CREATE INDEX design_outputs_by_built ON design_outputs (built_sha256);
CREATE INDEX design_outputs_by_approved ON design_outputs (approved_sha256);

-- Backfill: every output of every version stored before this migration.
-- `run_sha` is the hash the build's worker run made the file with, if the
-- run is still kept; `file_sha` the file's record now (none if gone);
-- `recorded` the hash the approval recorded, if any.
CREATE TEMP TABLE outs_0012 (
    file_id     TEXT NOT NULL,
    version_id  TEXT NOT NULL,
    design_id   TEXT NOT NULL,
    output      TEXT NOT NULL,
    state       TEXT NOT NULL,
    run_id      TEXT,
    recorded    TEXT,
    run_sha     TEXT,
    file_sha    TEXT,
    ok          INTEGER NOT NULL DEFAULT 0
);

INSERT INTO outs_0012 (file_id, version_id, design_id, output, state, run_id)
SELECT json_extract(data, '$.files.step'), version_id, design_id, 'step', state, json_extract(data, '$.run_id')
  FROM design_versions WHERE json_type(data, '$.files.step') = 'text'
UNION ALL
SELECT json_extract(data, '$.files.stl'), version_id, design_id, 'stl', state, json_extract(data, '$.run_id')
  FROM design_versions WHERE json_type(data, '$.files.stl') = 'text'
UNION ALL
SELECT json_extract(data, '$.files.threemf'), version_id, design_id, 'threemf', state, json_extract(data, '$.run_id')
  FROM design_versions WHERE json_type(data, '$.files.threemf') = 'text'
UNION ALL
SELECT json_extract(data, '$.files.plate'), version_id, design_id, 'plate', state, json_extract(data, '$.run_id')
  FROM design_versions WHERE json_type(data, '$.files.plate') = 'text'
UNION ALL
SELECT json_extract(p.value, '$.file_id'), v.version_id, v.design_id,
       'piece_' || json_extract(p.value, '$.index'), v.state, json_extract(v.data, '$.run_id')
  FROM design_versions v, json_each(v.data, '$.pieces') p
 WHERE json_type(p.value, '$.file_id') = 'text'
   AND json_type(p.value, '$.index') = 'integer'
   AND json_extract(p.value, '$.index') BETWEEN 1 AND 99;

UPDATE outs_0012 SET
    recorded = (SELECT json_extract(v.data, '$.approved.hashes."' || outs_0012.output || '"')
                  FROM design_versions v WHERE v.version_id = outs_0012.version_id),
    run_sha = (SELECT json_extract(o.value, '$.sha256')
                 FROM worker_runs w,
                      json_each(CASE WHEN json_valid(w.result) THEN w.result ELSE '{}' END, '$.outputs') o
                WHERE w.run_id = outs_0012.run_id
                  AND w.state = 'succeeded'
                  AND json_extract(o.value, '$.file_id') = outs_0012.file_id
                LIMIT 1),
    file_sha = (SELECT f.sha256 FROM files f
                 WHERE f.file_id = outs_0012.file_id AND f.deleted_at IS NULL);

-- An approved version's output is carried over only if its file is still
-- there and unchanged: the hash the approval recorded, or where it
-- recorded none (the plate, the STEP), the hash the build made.
UPDATE outs_0012 SET ok = 1
 WHERE state = 'approved'
   AND file_sha IS NOT NULL
   AND file_sha = coalesce(recorded, run_sha);

INSERT OR IGNORE INTO design_outputs (file_id, version_id, design_id, output, built_sha256, approved_sha256)
SELECT file_id, version_id, design_id, output,
       CASE WHEN length(coalesce(run_sha, file_sha)) = 64 THEN coalesce(run_sha, file_sha) END,
       CASE WHEN ok = 1 THEN file_sha END
  FROM outs_0012;

-- The approved versions that cannot be carried over: any output not
-- carried. They need the person's approval again.
CREATE TEMP TABLE reset_0012 AS
SELECT DISTINCT o.version_id, o.design_id
  FROM outs_0012 o
 WHERE o.state = 'approved' AND o.ok = 0;

UPDATE design_outputs SET approved_sha256 = NULL
 WHERE version_id IN (SELECT version_id FROM reset_0012);

UPDATE design_versions
   SET state = 'built',
       data = json_set(data, '$.approved', json('null'))
 WHERE version_id IN (SELECT version_id FROM reset_0012);

UPDATE project_versions
   SET state = 'built', approved_by = NULL, approved_at = NULL
 WHERE version_id IN (SELECT version_id FROM reset_0012);

INSERT INTO activity (activity_id, at, actor_kind, actor_id, action, printer_id, subject, result, detail)
SELECT 'act_0' || substr(hex(randomblob(13)), 1, 25), unixepoch(), 'system', NULL,
       'design.approval_reset', NULL, r.design_id, 'ok',
       json_object('version', v.version, 'version_id', r.version_id, 'reason', 'reapproval_needed')
  FROM reset_0012 r JOIN design_versions v ON v.version_id = r.version_id;

-- A design left in `approved` with no approved version goes back to
-- `review` (job-lifecycle spec: system, only this migration).
CREATE TEMP TABLE review_0012 AS
SELECT d.design_id
  FROM designs d
 WHERE d.state = 'approved'
   AND d.design_id IN (SELECT design_id FROM reset_0012)
   AND NOT EXISTS (SELECT 1 FROM design_versions v
                    WHERE v.design_id = d.design_id AND v.state = 'approved');

INSERT INTO design_transitions (design_id, seq, from_state, to_state, actor_kind, actor_id, reason, at)
SELECT r.design_id,
       (SELECT coalesce(max(seq), 0) + 1 FROM design_transitions t WHERE t.design_id = r.design_id),
       'approved', 'review', 'system', NULL, 'reapproval_needed', unixepoch()
  FROM review_0012 r;

INSERT INTO activity (activity_id, at, actor_kind, actor_id, action, printer_id, subject, result, detail)
SELECT 'act_0' || substr(hex(randomblob(13)), 1, 25), unixepoch(), 'system', NULL,
       'design.state_changed', NULL, r.design_id, 'ok',
       json_object('from', 'approved', 'to', 'review', 'reason', 'reapproval_needed')
  FROM review_0012 r;

UPDATE designs
   SET state = 'review',
       data = json_set(data, '$.state_reason',
                       json_object('code', 'reapproval_needed',
                                   'message', 'A person approves the version again: its approval did not record every model file.')),
       updated_at = unixepoch()
 WHERE design_id IN (SELECT design_id FROM review_0012);

-- The project's manifest still says `approved`: make the next start read
-- the folder again, which drops an approval the index no longer holds
-- (projects spec, "The manifest").
-- The same for a project with design versions the design service does not
-- hold (an imported project): re-reading it links its versions' model
-- files from the manifest, so they are design outputs too (never approved).
UPDATE projects SET manifest_sha256 = '0000000000000000000000000000000000000000000000000000000000000000'
 WHERE project_id IN (SELECT d.project_id FROM designs d
                       WHERE d.design_id IN (SELECT design_id FROM reset_0012))
    OR project_id IN (SELECT pv.project_id FROM project_versions pv
                       WHERE pv.version_id NOT IN (SELECT version_id FROM design_versions));

DROP TABLE review_0012;
DROP TABLE reset_0012;
DROP TABLE outs_0012;
