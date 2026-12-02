-- The Device Hub (M1-08; bridge-hub protocol, "Delivery rules"). Times are
-- Unix seconds (UTC). Pairing codes, challenges and session tokens are never
-- stored: they live only in the hub's memory.

-- Every command the hub wrote to a bridge's session, once. Never the body:
-- a command may carry a secret (`printer.add`'s access code, a signed URL),
-- and nothing here is ever read back to send again (ADR-0003).
-- `status` is `sent` until the first ack, or `not_delivered` when no ack came
-- by `expires_at`; an ack that arrives later still records what the bridge
-- did (`not_delivered_at` keeps the earlier verdict).
CREATE TABLE hub_commands (
    command_id        TEXT PRIMARY KEY,
    device_id         TEXT NOT NULL REFERENCES devices (device_id),
    printer_id        TEXT,
    type              TEXT NOT NULL,
    ts                INTEGER NOT NULL,
    expires_at        INTEGER NOT NULL CHECK (expires_at > ts AND expires_at - ts <= 600),
    status            TEXT NOT NULL DEFAULT 'sent'
                      CHECK (status IN ('sent', 'accepted', 'expired', 'duplicate', 'rejected', 'not_delivered')),
    reason            TEXT CHECK ((status = 'rejected') = (reason IS NOT NULL)),
    acked_at          INTEGER,
    not_delivered_at  INTEGER,
    result            TEXT CHECK (result IS NULL OR result IN ('ok', 'error')),
    result_code       TEXT,
    finished_at       INTEGER
) STRICT;
CREATE INDEX hub_commands_open ON hub_commands (status, expires_at);

-- Bridge message IDs already handled, per device, for dedupe (events are
-- at-least-once). Kept 24 h.
CREATE TABLE hub_events (
    device_id    TEXT NOT NULL,
    event_id     TEXT NOT NULL,
    received_at  INTEGER NOT NULL,
    PRIMARY KEY (device_id, event_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX hub_events_age ON hub_events (received_at);
