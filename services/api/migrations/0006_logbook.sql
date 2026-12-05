-- Set-up changes by agents, proposals and the printer logbook (ADR-0037;
-- configuration spec "Classes: set-up and safety", printers-api spec
-- "Set-up changes, Undo, confirming and proposals" and "Logbook",
-- printer-logbook spec). Built by M1-26.
--
-- `settings_versions` stays append-only: what a version adds (an agent's
-- reason, its logbook entry, the proposal a person saved with it, and the
-- version that undid it) lives beside it, keyed by the version.

-- What a settings version adds. `actor_name` is the agent's grant name at
-- the time (the Assistant's is `Assistant`).
CREATE TABLE settings_version_notes (
    scope        TEXT NOT NULL,
    scope_id     TEXT NOT NULL,
    version      INTEGER NOT NULL,
    reason       TEXT CHECK (reason IS NULL OR length(reason) BETWEEN 1 AND 500),
    entry_id     TEXT,
    proposal_id  TEXT,
    actor_name   TEXT,
    PRIMARY KEY (scope, scope_id, version)
) STRICT;
CREATE INDEX settings_version_notes_entry ON settings_version_notes (entry_id);

-- An Undo: version `version` of the layer was undone by `undone_by`.
CREATE TABLE settings_undos (
    scope        TEXT NOT NULL,
    scope_id     TEXT NOT NULL,
    version      INTEGER NOT NULL,
    undone_by    INTEGER NOT NULL,
    PRIMARY KEY (scope, scope_id, version)
) STRICT;

-- A person's confirmation of an agent's value: the key as written by
-- `version` (the mark's version). A later write of the key is a new mark,
-- so it is unconfirmed again.
CREATE TABLE settings_confirmations (
    printer_id   TEXT NOT NULL,
    key          TEXT NOT NULL,
    version      INTEGER NOT NULL,
    by_id        TEXT NOT NULL,
    at           INTEGER NOT NULL,
    PRIMARY KEY (printer_id, key, version)
) STRICT;

-- Proposals (`request_settings_change`): never applied by themselves. Only
-- a person's change naming the proposal saves it. Never a secret, a
-- `local` field or a grant field.
CREATE TABLE settings_proposals (
    proposal_id   TEXT PRIMARY KEY,
    scope         TEXT NOT NULL CHECK (scope IN ('install', 'bridge', 'printer')),
    scope_id      TEXT NOT NULL,
    base_version  INTEGER NOT NULL,
    items         TEXT NOT NULL CHECK (json_valid(items)),
    reason        TEXT NOT NULL CHECK (length(reason) <= 500),
    by_id         TEXT NOT NULL,
    by_name       TEXT NOT NULL,
    state         TEXT NOT NULL CHECK (state IN ('waiting', 'saved', 'dismissed', 'superseded', 'expired')),
    created_at    INTEGER NOT NULL,
    closed_at     INTEGER
) STRICT;
CREATE INDEX settings_proposals_layer ON settings_proposals (scope, scope_id, state, created_at);

-- The printer logbook. `text` is data, never an instruction. A removed
-- printer's logbook stays readable by its ID.
CREATE TABLE printer_log (
    entry_id          TEXT PRIMARY KEY,
    printer_id        TEXT NOT NULL,
    at                INTEGER NOT NULL,
    recorded_at       INTEGER NOT NULL,
    kind              TEXT NOT NULL CHECK (kind IN (
                          'levelled', 'nozzle_changed', 'part_replaced', 'filament_loaded',
                          'filament_unloaded', 'bed_surface_changed', 'cleaned', 'calibrated',
                          'firmware_updated', 'moved', 'problem', 'maintenance', 'note',
                          'setup_changed')),
    text              TEXT NOT NULL CHECK (length(text) <= 500),
    source            TEXT NOT NULL CHECK (source IN ('person', 'told', 'detected', 'suggested')),
    author            TEXT NOT NULL CHECK (json_valid(author)),
    detected          TEXT CHECK (detected IS NULL OR json_valid(detected)),
    question          TEXT CHECK (question IS NULL OR json_valid(question)),
    answer            TEXT CHECK (answer IS NULL OR json_valid(answer)),
    edited            TEXT CHECK (edited IS NULL OR json_valid(edited))
) STRICT;
CREATE INDEX printer_log_printer ON printer_log (printer_id, at, entry_id);
