-- Routing (M2-05; ADR-0046; job-lifecycle spec, "Routing (M2)"; jobs-api
-- spec, "Routing (M2)"). Times are Unix seconds (UTC). Nothing here is a
-- secret.
--
-- A job names its printer (`routing` 'fixed') or asked for the best one
-- ('best'). `routed_*` is the last time the router placed or moved it:
-- when, from which printer, and why ('picked' or a re-route reason).
-- `waiting_for` is 'printer' while a job to re-route finds no other
-- printer. `slice_profile_sha256` is the slicer profile Refab made for a
-- job it slices (none for uploaded G-code).
--
-- The approval is bound to a printer and a G-code: `approved_printer_id`
-- and `approved_gcode_sha256` are the printer and G-code hash a person's
-- approval (or the standing decision) was for. The token is minted only
-- while the job's printer and G-code are those.
ALTER TABLE jobs ADD COLUMN routing TEXT NOT NULL DEFAULT 'fixed'
    CHECK (routing IN ('fixed', 'best'));
ALTER TABLE jobs ADD COLUMN routed_at INTEGER;
ALTER TABLE jobs ADD COLUMN routed_from TEXT;
ALTER TABLE jobs ADD COLUMN routed_reason TEXT CHECK (routed_reason IS NULL OR routed_reason IN (
    'picked', 'moved', 'printer_removed', 'printer_disabled', 'printer_offline', 'printer_error',
    'needs_person', 'not_accepting'));
ALTER TABLE jobs ADD COLUMN waiting_for TEXT CHECK (waiting_for IS NULL OR waiting_for = 'printer');
ALTER TABLE jobs ADD COLUMN slice_profile_sha256 TEXT
    CHECK (slice_profile_sha256 IS NULL OR length(slice_profile_sha256) = 64);
ALTER TABLE jobs ADD COLUMN approved_printer_id TEXT;
ALTER TABLE jobs ADD COLUMN approved_gcode_sha256 TEXT
    CHECK (approved_gcode_sha256 IS NULL OR length(approved_gcode_sha256) = 64);

-- What an approval request approves: this G-code on this printer. `routed`:
-- the router chose the printer. `expired_reason` says why a request
-- expired ('rerouted' when its job moved).
ALTER TABLE approval_requests ADD COLUMN printer_id TEXT;
ALTER TABLE approval_requests ADD COLUMN gcode_sha256 TEXT
    CHECK (gcode_sha256 IS NULL OR length(gcode_sha256) = 64);
ALTER TABLE approval_requests ADD COLUMN routed INTEGER NOT NULL DEFAULT 0 CHECK (routed IN (0, 1));
ALTER TABLE approval_requests ADD COLUMN expired_reason TEXT;

-- Backfill: a job approved before this migration was approved on the
-- printer and G-code it has now (nothing moved a job before routing).
UPDATE jobs SET approved_printer_id = printer_id, approved_gcode_sha256 = gcode_sha256
 WHERE state NOT IN ('draft', 'slicing', 'ready', 'awaiting_approval');
UPDATE approval_requests SET
    printer_id = (SELECT j.printer_id FROM jobs j WHERE j.job_id = approval_requests.job_id),
    gcode_sha256 = (SELECT j.gcode_sha256 FROM jobs j WHERE j.job_id = approval_requests.job_id);
