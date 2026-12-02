-- The server's data on the control PC (ADR-0028): one install, one data set,
-- no accounts. Times are Unix seconds (UTC). JSON is stored as text and
-- checked with json_valid. Tables are STRICT so SQLite keeps column types.
--
-- `settings_versions` and `activity` are append-only: triggers refuse any
-- UPDATE or DELETE, so history cannot be rewritten through the server.

-- The install itself: exactly one row, written once at first start.
-- `install_id` is the fixed ID the protocol's `account_id` token field
-- carries (ADR-0028). `person_id` is the ID refab-config's `Actor::User`
-- and the bed-clear acknowledgment name until that crate drops users: every
-- person (the tray, a paired phone) acts as it.
CREATE TABLE install (
    singleton    INTEGER PRIMARY KEY CHECK (singleton = 1),
    install_id   TEXT NOT NULL,
    person_id    TEXT NOT NULL,
    created_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE agent_grants (
    agent_id            TEXT PRIMARY KEY,
    kind                TEXT NOT NULL CHECK (kind IN ('assistant', 'mcp')),
    name                TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    scopes              TEXT NOT NULL CHECK (json_valid(scopes)),
    printers            TEXT CHECK (printers IS NULL OR json_valid(printers)),
    monthly_credit_cap  INTEGER CHECK (monthly_credit_cap >= 0),
    revoked             INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
    suspended           INTEGER NOT NULL DEFAULT 0 CHECK (suspended IN (0, 1)),
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;
-- One Refab Assistant per install.
CREATE UNIQUE INDEX agent_grants_one_assistant ON agent_grants (kind) WHERE kind = 'assistant';

-- Bridges (one on this PC in v1, more allowed).
CREATE TABLE devices (
    device_id       TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    public_key      TEXT,
    config_version  INTEGER NOT NULL DEFAULT 0,
    online          INTEGER NOT NULL DEFAULT 0 CHECK (online IN (0, 1)),
    last_seen_at    INTEGER,
    revoked_at      INTEGER,
    created_at      INTEGER NOT NULL
) STRICT;

-- Printers. A printer's access code is never stored here (or anywhere in
-- the server): it is relayed once to the bridge in `printer.add`.
CREATE TABLE printers (
    printer_id      TEXT PRIMARY KEY,
    device_id       TEXT NOT NULL REFERENCES devices (device_id),
    name            TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    driver          TEXT NOT NULL,
    connection      TEXT NOT NULL CHECK (json_valid(connection)),
    discovery_key   TEXT,
    created_at      INTEGER NOT NULL,
    removed_at      INTEGER
) STRICT;

-- The last state the bridge reported for each printer.
CREATE TABLE printer_shadow (
    printer_id      TEXT PRIMARY KEY REFERENCES printers (printer_id),
    state           TEXT NOT NULL CHECK (json_valid(state)),
    local_settings  TEXT NOT NULL CHECK (json_valid(local_settings)),
    telemetry       TEXT CHECK (telemetry IS NULL OR json_valid(telemetry)),
    job_id          TEXT,
    updated_at      INTEGER NOT NULL
) STRICT;

-- Settings layers (configuration spec). Scope `install` is refab-config's
-- account layer.
CREATE TABLE settings_layers (
    scope       TEXT NOT NULL CHECK (scope IN ('install', 'location', 'bridge', 'printer', 'job')),
    scope_id    TEXT NOT NULL,
    settings    TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(settings)),
    version     INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (scope, scope_id)
) STRICT;

CREATE TABLE settings_versions (
    scope            TEXT NOT NULL,
    scope_id         TEXT NOT NULL,
    version          INTEGER NOT NULL CHECK (version >= 1),
    settings         TEXT NOT NULL CHECK (json_valid(settings)),
    writes           TEXT NOT NULL CHECK (json_valid(writes)),
    actor_kind       TEXT NOT NULL CHECK (actor_kind IN ('person', 'agent', 'detection', 'system')),
    actor_id         TEXT,
    reverts_version  INTEGER,
    created_at       INTEGER NOT NULL,
    PRIMARY KEY (scope, scope_id, version),
    FOREIGN KEY (scope, scope_id) REFERENCES settings_layers (scope, scope_id)
) STRICT;

-- Files in the files folder next to the database. `sha256` is the hex
-- digest of the stored bytes, which the bridge checks after download.
CREATE TABLE files (
    file_id          TEXT PRIMARY KEY,
    kind             TEXT NOT NULL CHECK (kind IN ('photo', 'scan', 'mesh', 'cad', 'gcode', 'render', 'other')),
    name             TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 255),
    content_type     TEXT,
    size_bytes       INTEGER NOT NULL CHECK (size_bytes >= 0),
    sha256           TEXT NOT NULL CHECK (length(sha256) = 64),
    created_by_kind  TEXT NOT NULL CHECK (created_by_kind IN ('person', 'agent', 'system')),
    created_by_id    TEXT,
    created_at       INTEGER NOT NULL
) STRICT;

-- The activity log. `seq` orders entries in the order they were written.
CREATE TABLE activity (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    activity_id  TEXT NOT NULL UNIQUE,
    at           INTEGER NOT NULL,
    actor_kind   TEXT NOT NULL CHECK (actor_kind IN ('person', 'agent', 'bridge', 'system')),
    actor_id     TEXT,
    action       TEXT NOT NULL,
    printer_id   TEXT,
    subject      TEXT,
    result       TEXT NOT NULL CHECK (result IN ('ok', 'refused', 'error')),
    detail       TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(detail))
) STRICT;

CREATE TRIGGER settings_versions_no_update BEFORE UPDATE ON settings_versions
BEGIN SELECT RAISE(ABORT, 'settings_versions is append-only'); END;
CREATE TRIGGER settings_versions_no_delete BEFORE DELETE ON settings_versions
BEGIN SELECT RAISE(ABORT, 'settings_versions is append-only'); END;
CREATE TRIGGER activity_no_update BEFORE UPDATE ON activity
BEGIN SELECT RAISE(ABORT, 'activity is append-only'); END;
CREATE TRIGGER activity_no_delete BEFORE DELETE ON activity
BEGIN SELECT RAISE(ABORT, 'activity is append-only'); END;
