-- The install's local grant, "Claude on this PC" (W-08; ADR-0057;
-- docs/specs/configuration.md "Agent grants"). At most one row: which
-- agent grant it is. Written only by the tray-only routes
-- `POST /v1/grants/local` and `DELETE /v1/grants/local` (and revoking that
-- grant). Its token is a secret, never here: the server keeps it with DPAPI
-- as `local-grant-token`.
CREATE TABLE local_grant (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    agent_id   TEXT NOT NULL UNIQUE REFERENCES agent_grants (agent_id),
    created_at INTEGER NOT NULL
) STRICT;
