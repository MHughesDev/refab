-- Automatic upkeep (W-11; ADR-0060; docs/specs/desktop-app.md "Automatic
-- upkeep", docs/specs/configuration.md "First run").
--
-- One row. Install state, never a settings layer key, never sent to a
-- bridge, never written by an agent:
-- - `backups_auto`: the switch `backups.auto` (on by default), written only
--   by `PUT /v1/backups/auto` from the tray;
-- - `last_backup_at`: when the last automatic back-up was made (Unix
--   seconds), so a restart does not make another one the same day;
-- - `last_version`: the Refab version the server last started as, so the
--   first start after an update logs `app.updated` once.
CREATE TABLE upkeep (
    id             INTEGER PRIMARY KEY CHECK (id = 1),
    backups_auto   INTEGER NOT NULL DEFAULT 1 CHECK (backups_auto IN (0, 1)),
    last_backup_at INTEGER,
    last_version   TEXT,
    changed_at     INTEGER
) STRICT;
INSERT INTO upkeep (id) VALUES (1);
